//! LinearRaw DNGs (#279): frames that are already demosaiced, such as Apple
//! ProRAW (three samples per pixel), or that have one channel, such as a
//! monochrome film scan.
//!
//! They have no colour filter array, so [`crate::CfaLayout::Linear`] has no
//! demosaic: a developed pixel is its own samples, scaled like a mosaic's
//! (black-subtracted, negative results set to zero, divided by
//! `white - black`) and then calibrated like any other developed pixel. A
//! single channel is replicated to grey. With no interpolation, regions,
//! the whole frame and binned levels all read the same samples, so they
//! agree bit for bit.
//!
//! Samples are 16-bit integers, or 32-bit floats (#285, an HDR merge):
//! a float frame's white is 1.0 and its values above it are scene
//! highlights, so none of its samples counts as clipped; a sample that is
//! not finite reads as zero.
//!
//! Only DNGs are read this way; a LinearRaw frame from another container
//! (Canon sRAW and mRAW, Nikon sNEF) stays unsupported
//! ([`crate::support`]).

use rawler::rawimage::{RawImageData, RawPhotometricInterpretation};

use crate::binning::CLIP_FRACTION;
use crate::decoder::CameraRaw;
use crate::developer::{DevelopError, WorkingCalibration};
use crate::mosaic::SensorRect;

/// A decoded LinearRaw frame's samples.
#[derive(Clone, Copy, Debug)]
enum Samples<'a> {
    Integer(&'a [u16]),
    Float(&'a [f32]),
}

impl Samples<'_> {
    fn len(self) -> usize {
        match self {
            Self::Integer(samples) => samples.len(),
            Self::Float(samples) => samples.len(),
        }
    }
}

/// A borrowed view of a decoded LinearRaw frame of one or three integer or
/// float samples per pixel.
#[derive(Clone, Debug)]
pub(crate) struct LinearImage<'a> {
    samples: Samples<'a>,
    width: usize,
    channels: usize,
    /// Black level per cell of the black level's repeat pattern and channel:
    /// `black[(cell_y * black_width + cell_x) * channels + channel]`.
    black: Vec<f32>,
    black_width: usize,
    black_height: usize,
    white: [f32; 3],
    developed: SensorRect,
}

impl<'a> LinearImage<'a> {
    pub(crate) fn developed_rect(&self) -> SensorRect {
        self.developed
    }

    /// The channel of the frame that feeds developed channel `channel`: the
    /// one channel of a monochrome frame feeds all three.
    #[inline]
    fn source_channel(&self, channel: usize) -> usize {
        if self.channels == 1 { 0 } else { channel }
    }

    /// The raw sample of `channel` at `(x, y)`; a float that is not finite
    /// reads as zero.
    #[inline]
    pub(crate) fn sample(&self, x: usize, y: usize, channel: usize) -> f32 {
        let index = (y * self.width + x) * self.channels + self.source_channel(channel);
        match self.samples {
            Samples::Integer(samples) => f32::from(samples[index]),
            Samples::Float(samples) => {
                let value = samples[index];
                if value.is_finite() { value } else { 0.0 }
            }
        }
    }

    #[inline]
    fn black(&self, x: usize, y: usize, channel: usize) -> f32 {
        let cell = (y % self.black_height) * self.black_width + x % self.black_width;
        self.black[cell * self.channels + self.source_channel(channel)]
    }

    /// Camera RGB at `(x, y)`, scaled as a mosaic sample is: black
    /// subtracted, negative results set to zero, then divided by
    /// `white - black`. Values above one are not clipped.
    #[inline]
    pub(crate) fn scaled(&self, x: usize, y: usize) -> [f32; 3] {
        std::array::from_fn(|channel| {
            let black = self.black(x, y, channel);
            let value = self.sample(x, y, channel) - black;
            let value = if value.is_sign_negative() { 0.0 } else { value };
            value / (self.white[self.source_channel(channel)] - black)
        })
    }

    /// Per developed channel, the lowest raw sample that counts as clipped:
    /// [`CLIP_FRACTION`] of the black-to-white range, as binning tests a
    /// mosaic's samples. Taken at the black level of the frame's first
    /// cell. Infinite for a float frame, which does not clip.
    pub(crate) fn clip_thresholds(&self) -> [f32; 3] {
        std::array::from_fn(|channel| {
            if matches!(self.samples, Samples::Float(_)) {
                return f32::INFINITY;
            }
            let black = self.black(0, 0, channel);
            let white = self.white[self.source_channel(channel)];
            f32::from(
                (black + CLIP_FRACTION * (white - black))
                    .ceil()
                    .clamp(0.0, f32::from(u16::MAX)) as u16,
            )
        })
    }
}

impl CameraRaw {
    /// Whether this frame is a LinearRaw frame the developer reads (one or
    /// three channels of integer or float samples), rather than a CFA
    /// mosaic.
    pub(crate) fn is_linear(&self) -> bool {
        matches!(
            self.raw.photometric,
            RawPhotometricInterpretation::LinearRaw
        )
    }

    /// Borrows the decoded LinearRaw samples and their development
    /// geometry.
    pub(crate) fn linear_image(&self) -> Result<LinearImage<'_>, DevelopError> {
        if !self.is_linear() {
            return Err(DevelopError::UnsupportedComponents);
        }
        let channels = self.raw.cpp;
        if channels != 1 && channels != 3 {
            return Err(DevelopError::UnsupportedComponents);
        }
        let samples = match &self.raw.data {
            RawImageData::Integer(samples) => Samples::Integer(samples),
            RawImageData::Float(samples) => Samples::Float(samples),
        };
        let (width, height) = (self.raw.width, self.raw.height);
        if Some(samples.len())
            != width
                .checked_mul(height)
                .and_then(|n| n.checked_mul(channels))
        {
            return Err(DevelopError::Development(format!(
                "LinearRaw frame has {} samples for {width}x{height}x{channels}",
                samples.len()
            )));
        }
        let levels = &self.raw.blacklevel;
        let black = levels.as_vec();
        let (black_width, black_height) = (levels.width.max(1), levels.height.max(1));
        let black =
            if levels.cpp == channels && black.len() == black_width * black_height * channels {
                black
            } else if black.len() == 1 {
                vec![black[0]; channels]
            } else {
                return Err(DevelopError::Development(format!(
                    "LinearRaw black level has {} values for {channels} channels",
                    black.len()
                )));
            };
        let (black_width, black_height) = if black.len() == channels {
            (1, 1)
        } else {
            (black_width, black_height)
        };
        let white_levels = &self.raw.whitelevel.0;
        let white = std::array::from_fn(|channel| {
            let level = white_levels
                .get(channel.min(channels - 1))
                .or_else(|| white_levels.first())
                .copied()
                .unwrap_or(u32::from(u16::MAX));
            level as f32
        });
        let developed = developed_rect(self);
        if !developed.fits_in(width, height) || developed.width == 0 || developed.height == 0 {
            return Err(DevelopError::Development(format!(
                "LinearRaw developed rectangle {developed:?} is not inside the \
                 {width}x{height} frame"
            )));
        }
        Ok(LinearImage {
            samples,
            width,
            channels,
            black,
            black_width,
            black_height,
            white,
            developed,
        })
    }
}

/// The developed rectangle of a LinearRaw frame: the DNG default crop when
/// it lies in the active area, else the active area, else the whole frame.
/// Both coordinates are absolute, as `rawler` reports them.
fn developed_rect(camera: &CameraRaw) -> SensorRect {
    developed_rect_of(&camera.raw)
}

/// [`developed_rect`] of a bare frame.
pub(crate) fn developed_rect_of(raw: &rawler::RawImage) -> SensorRect {
    let whole = SensorRect {
        x: 0,
        y: 0,
        width: raw.width,
        height: raw.height,
    };
    let rect = |area: rawler::imgop::Rect| SensorRect {
        x: area.x(),
        y: area.y(),
        width: area.width(),
        height: area.height(),
    };
    let active = raw.active_area.map(rect).unwrap_or(whole);
    match raw.crop_area.map(rect) {
        Some(crop) if active.contains(crop) && crop.width > 0 && crop.height > 0 => crop,
        _ => active,
    }
}

/// Develops `output` (sensor coordinates inside the developed rectangle):
/// each pixel's own scaled samples through `calibration`.
pub(crate) fn develop_linear(
    image: &LinearImage<'_>,
    output: SensorRect,
    calibration: &WorkingCalibration,
) -> Vec<[f32; 3]> {
    let mut developed = Vec::with_capacity(output.width * output.height);
    for y in output.y..output.y + output.height {
        developed.extend(
            (output.x..output.x + output.width).map(|x| calibration.apply(image.scaled(x, y))),
        );
    }
    developed
}
