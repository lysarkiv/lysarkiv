//! Read-only, project-owned access to the decoded CFA mosaic and the exact
//! as-shot calibration that [`crate::RawDeveloper`] applies.
//!
//! This lets reduced-resolution experiments read the untouched `u16` mosaic,
//! black/white levels, CFA layout, developed-frame geometry, and calibration
//! without exposing `rawler` types or allocating a scaled f32 copy.

use rawler::imgop::Rect;
use rawler::rawimage::{RawImageData, RawPhotometricInterpretation};

use crate::decoder::CameraRaw;
use crate::developer::{
    DevelopError, WorkingCalibration, crop_fits_active_area, is_xtrans_raw, xtrans_frame,
    xtrans_frame_of,
};
use crate::highlights::HighlightMode;

/// A half-open rectangle in decoded sensor coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SensorRect {
    pub x: usize,
    pub y: usize,
    pub width: usize,
    pub height: usize,
}

impl SensorRect {
    /// Whether `other` lies inside this rectangle.
    pub(crate) fn contains(self, other: Self) -> bool {
        self.x <= other.x
            && self.y <= other.y
            && other.x + other.width <= self.x + self.width
            && other.y + other.height <= self.y + self.height
    }

    /// Whether this rectangle lies inside a `width x height` frame at the
    /// origin.
    pub(crate) fn fits_in(self, width: usize, height: usize) -> bool {
        self.x
            .checked_add(self.width)
            .is_some_and(|right| right <= width)
            && self
                .y
                .checked_add(self.height)
                .is_some_and(|bottom| bottom <= height)
    }
}

/// A borrowed view of one decoded single-component RGB CFA mosaic.
///
/// Colour indices are `0` red, `1` green, and `2` blue. Black and white
/// levels use the same 2x2 sensor-parity indexing (`(y & 1) * 2 + (x & 1)`)
/// as the scaling step used by [`crate::RawDeveloper`].
#[derive(Clone, Debug)]
pub struct CfaMosaic<'a> {
    samples: &'a [u16],
    width: usize,
    height: usize,
    pattern_width: usize,
    pattern_height: usize,
    pattern: Vec<u8>,
    black: [f32; 4],
    white: [f32; 4],
    developed: SensorRect,
    interpolated: SensorRect,
}

impl<'a> CfaMosaic<'a> {
    pub fn samples(&self) -> &'a [u16] {
        self.samples
    }

    pub fn width(&self) -> usize {
        self.width
    }

    pub fn height(&self) -> usize {
        self.height
    }

    /// The repeating CFA period as `(width, height)`: `(2, 2)` for Bayer and
    /// `(6, 6)` for X-Trans.
    pub fn pattern_size(&self) -> (usize, usize) {
        (self.pattern_width, self.pattern_height)
    }

    /// The colour index at sensor coordinate `(x, y)`.
    #[inline]
    pub fn color_at(&self, x: usize, y: usize) -> usize {
        usize::from(
            self.pattern[(y % self.pattern_height) * self.pattern_width + x % self.pattern_width],
        )
    }

    pub fn black_levels(&self) -> [f32; 4] {
        self.black
    }

    pub fn white_levels(&self) -> [f32; 4] {
        self.white
    }

    /// The sample at `(x, y)` scaled exactly as the developer's rescale step
    /// does: black-subtracted, negative results set to zero, then divided by
    /// `white - black`. Values above one are not clipped.
    #[inline]
    pub fn scaled(&self, x: usize, y: usize) -> f32 {
        let parity = (y & 1) * 2 + (x & 1);
        let value = f32::from(self.samples[y * self.width + x]) - self.black[parity];
        let value = if value.is_sign_negative() { 0.0 } else { value };
        value / (self.white[parity] - self.black[parity])
    }

    /// The sensor rectangle that [`crate::RawDeveloper::develop_as_shot`]
    /// returns, so developed pixel `(0, 0)` is sensor pixel `(x, y)`.
    pub fn developed_rect(&self) -> SensorRect {
        self.developed
    }

    /// The sensor rectangle that interpolation treats as the whole image:
    /// samples outside it never contribute to a developed pixel, and its edges
    /// are where demosaic border handling applies. It contains
    /// [`Self::developed_rect`]. A regional develop must clip its demosaic
    /// margin to this rectangle to reproduce the whole-frame result.
    pub fn interpolation_rect(&self) -> SensorRect {
        self.interpolated
    }
}

/// The as-shot white balance, highlight handling and camera-to-working-RGB
/// matrix applied by [`crate::RawDeveloper`] after interpolation. A
/// process 5 vignetting gain, which depends on position, follows it and is
/// not part of it.
#[derive(Clone, Debug)]
pub struct AsShotCalibration(pub(crate) WorkingCalibration);

impl AsShotCalibration {
    /// Maps scaled camera RGB to unbounded scene-linear working RGB.
    ///
    /// Highlight handling reads each channel's scaled value, so `camera_rgb`
    /// must be scaled mosaic values (saturation at `1.0`), not already
    /// white-balanced ones.
    #[inline]
    pub fn apply(&self, camera_rgb: [f32; 3]) -> [f32; 3] {
        self.0.apply(camera_rgb)
    }
}

impl CameraRaw {
    /// Borrows the decoded integer CFA mosaic and its development geometry.
    pub fn cfa_mosaic(&self) -> Result<CfaMosaic<'_>, DevelopError> {
        let RawPhotometricInterpretation::Cfa(config) = &self.raw.photometric else {
            return Err(DevelopError::UnsupportedComponents);
        };
        if self.raw.cpp != 1 || !config.cfa.is_rgb() {
            return Err(DevelopError::UnsupportedComponents);
        }
        let RawImageData::Integer(samples) = &self.raw.data else {
            return Err(DevelopError::Development(
                "CFA mosaic is not integer sample data".into(),
            ));
        };
        let (width, height) = (self.raw.width, self.raw.height);
        if samples.len() != width * height {
            return Err(DevelopError::Development(format!(
                "mosaic has {} samples for {width}x{height}",
                samples.len()
            )));
        }
        // The scaling step processes row pairs and leaves an odd final row
        // unscaled, which a reader could not reproduce consistently.
        if height % 2 != 0 {
            return Err(DevelopError::Development(format!(
                "mosaic height {height} is odd"
            )));
        }
        let (pattern_width, pattern_height) = (config.cfa.width, config.cfa.height);
        let mut pattern = Vec::with_capacity(pattern_width * pattern_height);
        for row in 0..pattern_height {
            for col in 0..pattern_width {
                let color = config.cfa.color_at(row, col);
                if color > 2 {
                    return Err(DevelopError::UnsupportedComponents);
                }
                pattern.push(color as u8);
            }
        }
        Ok(CfaMosaic {
            samples,
            width,
            height,
            pattern_width,
            pattern_height,
            pattern,
            black: self.raw.blacklevel.as_bayer_array(),
            white: self.raw.whitelevel.as_bayer_array(),
            developed: developed_rect(self),
            interpolated: interpolation_rect(self),
        })
    }

    /// The developed rectangle of a CFA mosaic or a LinearRaw frame.
    pub(crate) fn developed_sensor_rect(&self) -> Result<SensorRect, DevelopError> {
        if self.is_linear() {
            Ok(self.linear_image()?.developed_rect())
        } else {
            Ok(self.cfa_mosaic()?.developed_rect())
        }
    }

    /// The exact calibration [`crate::RawDeveloper::develop_as_shot`] uses.
    pub fn as_shot_calibration(&self) -> Result<AsShotCalibration, DevelopError> {
        self.as_shot_calibration_with(HighlightMode::LATEST)
    }

    /// The exact calibration [`crate::RawDeveloper::develop_as_shot_with`]
    /// uses for `options`.
    pub fn as_shot_calibration_for(
        &self,
        options: crate::DevelopOptions,
    ) -> Result<AsShotCalibration, DevelopError> {
        let (highlights, colour) = (options.highlights, options.camera_colour);
        if self.is_linear() {
            WorkingCalibration::for_linear(self, highlights, colour).map(AsShotCalibration)
        } else if crate::developer::is_xtrans(self) {
            WorkingCalibration::for_xtrans(self, highlights, colour).map(AsShotCalibration)
        } else {
            WorkingCalibration::for_bayer(self, highlights, colour).map(AsShotCalibration)
        }
    }

    /// The exact calibration [`crate::RawDeveloper::develop_as_shot_with`]
    /// uses for `highlights`.
    pub fn as_shot_calibration_with(
        &self,
        highlights: HighlightMode,
    ) -> Result<AsShotCalibration, DevelopError> {
        self.as_shot_calibration_for(crate::DevelopOptions::with_highlights(highlights))
    }
}

fn interpolation_rect(camera: &CameraRaw) -> SensorRect {
    if crate::developer::is_xtrans(camera) {
        return sensor_rect(xtrans_frame(camera));
    }
    let raw = &camera.raw;
    sensor_rect(
        raw.active_area
            .unwrap_or_else(|| Rect::new(Default::default(), raw.dim())),
    )
}

fn developed_rect(camera: &CameraRaw) -> SensorRect {
    developed_rect_of(&camera.raw)
}

/// The rectangle of a CFA mosaic that develops into the image.
pub(crate) fn developed_rect_of(raw: &rawler::RawImage) -> SensorRect {
    if is_xtrans_raw(raw) {
        return sensor_rect(xtrans_frame_of(raw));
    }
    let full = Rect::new(Default::default(), raw.dim());
    let active = raw.active_area.unwrap_or(full);
    let rect = if !crop_fits_active_area(raw) {
        active
    } else {
        match (raw.crop_area, raw.active_area) {
            (Some(crop), Some(_)) => crop,
            // Without an active area the crop is adapted to itself and so
            // keeps its size but moves to the frame origin.
            (Some(crop), None) => Rect::new(Default::default(), crop.d),
            (None, _) => active,
        }
    };
    sensor_rect(rect)
}

fn sensor_rect(rect: Rect) -> SensorRect {
    SensorRect {
        x: rect.x(),
        y: rect.y(),
        width: rect.width(),
        height: rect.height(),
    }
}
