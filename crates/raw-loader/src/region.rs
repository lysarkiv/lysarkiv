//! Regional development from a retained CFA mosaic.
//!
//! [`MosaicSource`] keeps the decoded `u16` mosaic and the as-shot calibration
//! after decode and develops any rectangle of the developed frame on demand.
//! A region is developed from the region plus a declared demosaic margin,
//! with the same scaling, interpolation, white balance and camera matrix as
//! [`crate::RawDeveloper::develop_as_shot`]. The result is bit-identical to the
//! matching crop of the whole-frame develop, so no whole-frame RGB buffer is
//! ever needed.
//!
//! - **Bayer** regions run the same demosaic as the whole-frame path (rawler's
//!   PPG) on the margin-expanded region. PPG reads at most 4 samples away from
//!   an output pixel outside its 3-sample border band, so
//!   [`BAYER_DEMOSAIC_MARGIN`] samples are enough. The margin is clipped to
//!   the interpolation rectangle (the sensor's active area), so near the
//!   active-area edge the region sees the same edge as the whole frame.
//! - **X-Trans** regions run the source's [`XTransDemosaic`]: the residual
//!   demosaic (process 3 and later) with
//!   [`crate::XTRANS_RESIDUAL_DEMOSAIC_MARGIN`]
//!   samples of margin for its dependency radius of 19, or nearest-shell
//!   interpolation (processes 1 and 2), whose search radius is 3, with
//!   [`XTRANS_DEMOSAIC_MARGIN`]. Their interpolation rectangle is the
//!   developed frame (the RAF crop), so samples outside the recorded image
//!   area are never read.

use std::fmt;
use std::sync::atomic::AtomicBool;

use rawler::imgop::sensor::bayer::Demosaic;
use rawler::imgop::sensor::bayer::ppg::PPGDemosaic;
use rawler::imgop::{Dim2, Point, Rect};
use rawler::pixarray::PixF32;
use rawler::rawimage::RawPhotometricInterpretation;

use image_domain::{Dimensions, DomainError, ProcessVersion, WorkingLinearRgb};

use crate::chromatic::ChromaticCorrection;
use crate::decoder::CameraRaw;
use crate::developer::{
    DevelopError, NeighborOffsets, WorkingCalibration, interpolate_xtrans_channel, is_xtrans,
    xtrans_neighbor_offsets,
};
use crate::dynamic_range::{BaselineExposure, DynamicRangeCompensation};
use crate::gain_map::{GainMapStage, GainTableMapping};
use crate::highlights::HighlightMode;
use crate::jxl::JpegXlDecoding;
use crate::lens::{DistortionCorrection, VignettingCorrection, VignettingGain};
use crate::linear::develop_linear;
use crate::metadata::{CameraMetadata, MakerNoteIso};
use crate::mosaic::{CfaMosaic, SensorRect};
use crate::options::DevelopOptions;
use crate::xtrans::{XTransDemosaic, develop_residual};

/// Mosaic samples read beyond a Bayer region on each side (where the
/// interpolation rectangle allows). PPG needs 4; 8 keeps headroom and whole
/// CFA periods.
pub const BAYER_DEMOSAIC_MARGIN: u32 = 8;

/// Mosaic samples read beyond an X-Trans region on each side (where the
/// interpolation rectangle allows) by [`XTransDemosaic::NearestShell`]. The
/// nearest-shell search radius is 3; 6 is one whole CFA period.
pub const XTRANS_DEMOSAIC_MARGIN: u32 = 6;

/// A half-open pixel rectangle. Each method that takes one says which
/// coordinate space it is in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PixelRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl PixelRect {
    pub const fn new(x: u32, y: u32, width: u32, height: u32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub const fn is_empty(self) -> bool {
        self.width == 0 || self.height == 0
    }

    /// Whether this rectangle is non-empty and lies inside a `width x height`
    /// image whose origin is `(0, 0)`.
    pub fn fits_in(self, width: u32, height: u32) -> bool {
        !self.is_empty()
            && self
                .x
                .checked_add(self.width)
                .is_some_and(|right| right <= width)
            && self
                .y
                .checked_add(self.height)
                .is_some_and(|bottom| bottom <= height)
    }
}

/// The colour filter array family of a decoded mosaic.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CfaLayout {
    /// A 2x2 RGB Bayer pattern in any phase.
    Bayer,
    /// A 6x6 Fujifilm X-Trans pattern.
    XTrans,
    /// A LinearRaw DNG frame (#279), demosaiced already: one or three
    /// samples per pixel, read with no interpolation.
    Linear,
}

impl CfaLayout {
    /// Mosaic samples a region develop reads beyond the region on each side
    /// under [`DevelopOptions::LATEST`]; [`MosaicSource::demosaic_margin`] is
    /// the margin of a source's own options.
    pub const fn demosaic_margin(self) -> u32 {
        match self {
            Self::Bayer => BAYER_DEMOSAIC_MARGIN,
            Self::XTrans => XTransDemosaic::LATEST.margin(),
            Self::Linear => 0,
        }
    }

    /// Supported binning factors, finest first: Bayer and LinearRaw 2 and 4,
    /// X-Trans 3 and 6 (an X-Trans 2x2 block can miss a colour).
    pub const fn bin_factors(self) -> &'static [u32] {
        match self {
            Self::Bayer | Self::Linear => &[2, 4],
            Self::XTrans => &[3, 6],
        }
    }
}

impl fmt::Display for CfaLayout {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Bayer => "Bayer",
            Self::XTrans => "X-Trans",
            Self::Linear => "LinearRaw",
        })
    }
}

/// A decoded RAW frame that keeps only its `u16` CFA mosaic and calibration,
/// and develops regions of the developed frame on demand.
///
/// Developed-frame coordinates are those of
/// [`crate::RawDeveloper::develop_as_shot`]: pixel `(0, 0)` is the top-left of
/// the image that call returns, and [`Self::developed_dimensions`] is its
/// size. The whole-frame call is still available through [`Self::camera`] and
/// remains the reference that regions are tested against.
pub struct MosaicSource {
    camera: CameraRaw,
    layout: CfaLayout,
    calibration: WorkingCalibration,
    developed: SensorRect,
    interpolated: SensorRect,
    dimensions: Dimensions,
    xtrans_demosaic: XTransDemosaic,
    xtrans_offsets: Vec<NeighborOffsets>,
    vignetting_correction: VignettingCorrection,
    vignetting: Option<VignettingGain>,
    distortion_correction: DistortionCorrection,
    lens_distortion: Option<image_domain::LensDistortion>,
    dynamic_range_compensation: DynamicRangeCompensation,
    baseline: Option<BaselineExposure>,
    chromatic_correction: ChromaticCorrection,
    gain_table_mapping: GainTableMapping,
    /// The LinearRaw DNG gain table map applied (#284).
    gain_map: Option<GainMapStage>,
    /// How a JPEG XL compressed LinearRaw DNG's samples are decoded (#290).
    jpeg_xl: JpegXlDecoding,
    /// Whether a CRW's CIFF ISO is the metadata's ISO (#288).
    maker_note_iso: MakerNoteIso,
    /// Whether the file has a chromatic aberration profile usable for the
    /// developed frame.
    chromatic_profile: bool,
    /// The Auto white balance multipliers, estimated on first use.
    auto_white_balance: std::sync::OnceLock<Option<[f32; 3]>>,
}

impl fmt::Debug for MosaicSource {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("MosaicSource")
            .field("layout", &self.layout)
            .field("developed", &self.developed)
            .field("interpolated", &self.interpolated)
            .finish_non_exhaustive()
    }
}

impl MosaicSource {
    /// Takes ownership of a decoded frame. Nothing is developed or copied: the
    /// decoded mosaic is retained as is.
    ///
    /// Fails for anything other than a single-component RGB Bayer or X-Trans
    /// mosaic of integer samples, or a LinearRaw frame of one or three
    /// integer channels (#279). Develops and bins with
    /// [`DevelopOptions::LATEST`].
    pub fn new(camera: CameraRaw) -> Result<Self, DevelopError> {
        Self::with_options(camera, DevelopOptions::LATEST)
    }

    /// As [`Self::new`], developing and binning as `process` defines; regions
    /// are bit-identical to [`crate::RawDeveloper::develop_for_process`].
    pub fn for_process(camera: CameraRaw, process: ProcessVersion) -> Result<Self, DevelopError> {
        Self::with_options(camera, DevelopOptions::for_process(process))
    }

    /// As [`Self::new`], developing and binning with `highlights` and the
    /// latest X-Trans demosaic; regions are bit-identical to
    /// [`crate::RawDeveloper::develop_as_shot_with`] for the same mode.
    pub fn with_highlights(
        camera: CameraRaw,
        highlights: HighlightMode,
    ) -> Result<Self, DevelopError> {
        Self::with_options(camera, DevelopOptions::with_highlights(highlights))
    }

    /// As [`Self::new`], developing and binning with `options`; regions are
    /// bit-identical to [`crate::RawDeveloper::develop_as_shot_with_options`].
    ///
    /// With [`crate::ChromaticCorrection::Embedded`] and a usable embedded
    /// profile, the retained mosaic is corrected for lateral chromatic
    /// aberration here, once (#167), so every develop and bin reads the
    /// corrected samples. A `camera` that is already corrected is retained
    /// as is.
    pub fn with_options(camera: CameraRaw, options: DevelopOptions) -> Result<Self, DevelopError> {
        Self::with_options_cancellable(camera, options, None)
    }

    /// [`Self::with_options`], returning [`DevelopError::Cancelled`] once
    /// `cancel` is set (#234): it is checked before and between the batches
    /// of the lateral chromatic aberration correction and the tiles of a
    /// JPEG XL re-decode, the long loops here.
    ///
    /// A JPEG XL compressed LinearRaw DNG's `camera` is decoded again here
    /// when it was decoded otherwise than `options.jpeg_xl` defines (#290),
    /// so a frame taken from a source opened for another process never
    /// develops with the other decoding.
    pub fn with_options_cancellable(
        mut camera: CameraRaw,
        options: DevelopOptions,
        cancel: Option<&AtomicBool>,
    ) -> Result<Self, DevelopError> {
        if crate::decoder::cancelled(cancel) {
            return Err(DevelopError::Cancelled);
        }
        let highlights = options.highlights;
        camera.denoise_by(options.maker_note_iso);
        if camera.is_linear() {
            camera.decode_jpeg_xl_as(options.jpeg_xl, cancel)?;
            return Self::linear(camera, options);
        }
        let mosaic = camera.cfa_mosaic()?;
        let layout = match mosaic.pattern_size() {
            (2, 2) => CfaLayout::Bayer,
            (6, 6) if is_xtrans(&camera) => CfaLayout::XTrans,
            _ => return Err(DevelopError::UnsupportedComponents),
        };
        let developed = mosaic.developed_rect();
        let interpolated = mosaic.interpolation_rect();
        let contains = interpolated.x <= developed.x
            && interpolated.y <= developed.y
            && developed.x + developed.width <= interpolated.x + interpolated.width
            && developed.y + developed.height <= interpolated.y + interpolated.height
            && interpolated.x + interpolated.width <= mosaic.width()
            && interpolated.y + interpolated.height <= mosaic.height();
        if !contains {
            return Err(DevelopError::Development(format!(
                "developed rectangle {developed:?} is not inside the interpolation \
                 rectangle {interpolated:?} of a {}x{} mosaic",
                mosaic.width(),
                mosaic.height()
            )));
        }
        let dimensions = Dimensions::new(
            u32::try_from(developed.width).map_err(|_| DomainError::DimensionsTooLarge)?,
            u32::try_from(developed.height).map_err(|_| DomainError::DimensionsTooLarge)?,
        )?;
        let lateral_chromatic = options
            .chromatic
            .model(&camera.metadata().embedded_lens, dimensions);
        let chromatic_profile = ChromaticCorrection::Embedded
            .model(&camera.metadata().embedded_lens, dimensions)
            .is_some();
        if let Some(shift) = &lateral_chromatic
            && !camera.chromatic_corrected
        {
            shift.apply(&mut camera, cancel)?;
        }
        let (calibration, xtrans_offsets) = match layout {
            CfaLayout::Bayer => (
                WorkingCalibration::for_bayer(&camera, highlights, options.camera_colour)?,
                Vec::new(),
            ),
            CfaLayout::XTrans => {
                let RawPhotometricInterpretation::Cfa(config) = &camera.raw.photometric else {
                    return Err(DevelopError::UnsupportedComponents);
                };
                (
                    WorkingCalibration::for_xtrans(&camera, highlights, options.camera_colour)?,
                    xtrans_neighbor_offsets(&config.cfa),
                )
            }
            CfaLayout::Linear => return Err(DevelopError::UnsupportedComponents),
        };
        let vignetting = options
            .vignetting
            .gain(&camera.metadata().embedded_lens, dimensions);
        let lens_distortion = options
            .distortion
            .model(&camera.metadata().embedded_lens, dimensions);
        let baseline = options.dynamic_range.baseline_for(camera.metadata());
        Ok(Self {
            camera,
            layout,
            calibration,
            developed,
            interpolated,
            dimensions,
            xtrans_demosaic: options.xtrans_demosaic,
            xtrans_offsets,
            vignetting_correction: options.vignetting,
            vignetting,
            distortion_correction: options.distortion,
            lens_distortion,
            dynamic_range_compensation: options.dynamic_range,
            baseline,
            chromatic_correction: options.chromatic,
            gain_table_mapping: options.gain_table_map,
            gain_map: None,
            jpeg_xl: options.jpeg_xl,
            maker_note_iso: options.maker_note_iso,
            chromatic_profile,
            auto_white_balance: std::sync::OnceLock::new(),
        })
    }

    /// A LinearRaw frame's source: no chromatic aberration correction (the
    /// frame is demosaiced already) and no interpolation margin.
    fn linear(camera: CameraRaw, options: DevelopOptions) -> Result<Self, DevelopError> {
        let developed = camera.linear_image()?.developed_rect();
        let dimensions = Dimensions::new(
            u32::try_from(developed.width).map_err(|_| DomainError::DimensionsTooLarge)?,
            u32::try_from(developed.height).map_err(|_| DomainError::DimensionsTooLarge)?,
        )?;
        let calibration =
            WorkingCalibration::for_linear(&camera, options.highlights, options.camera_colour)?;
        let vignetting = options
            .vignetting
            .gain(&camera.metadata().embedded_lens, dimensions);
        let lens_distortion = options
            .distortion
            .model(&camera.metadata().embedded_lens, dimensions);
        let gain_map = options.gain_table_map.stage(&camera, developed);
        let baseline = options
            .dynamic_range
            .baseline_for(camera.metadata())
            .map(|baseline| match gain_map {
                Some(_) => baseline.without_rolloff(),
                None => baseline,
            });
        Ok(Self {
            camera,
            layout: CfaLayout::Linear,
            calibration,
            developed,
            interpolated: developed,
            dimensions,
            xtrans_demosaic: options.xtrans_demosaic,
            xtrans_offsets: Vec::new(),
            vignetting_correction: options.vignetting,
            vignetting,
            distortion_correction: options.distortion,
            lens_distortion,
            dynamic_range_compensation: options.dynamic_range,
            baseline,
            chromatic_correction: options.chromatic,
            gain_table_mapping: options.gain_table_map,
            gain_map,
            jpeg_xl: options.jpeg_xl,
            maker_note_iso: options.maker_note_iso,
            chromatic_profile: false,
            auto_white_balance: std::sync::OnceLock::new(),
        })
    }

    pub fn layout(&self) -> CfaLayout {
        self.layout
    }

    /// The highlight handling this source develops and bins with.
    pub fn highlight_mode(&self) -> HighlightMode {
        self.calibration.highlights()
    }

    /// The X-Trans demosaic this source develops with (unused for Bayer).
    pub fn xtrans_demosaic(&self) -> XTransDemosaic {
        self.xtrans_demosaic
    }

    /// The development options this source develops and bins with.
    pub fn options(&self) -> DevelopOptions {
        DevelopOptions {
            highlights: self.highlight_mode(),
            xtrans_demosaic: self.xtrans_demosaic,
            vignetting: self.vignetting_correction,
            distortion: self.distortion_correction,
            dynamic_range: self.dynamic_range_compensation,
            chromatic: self.chromatic_correction,
            gain_table_map: self.gain_table_mapping,
            jpeg_xl: self.jpeg_xl,
            maker_note_iso: self.maker_note_iso,
            camera_colour: self.calibration.camera_colour(),
        }
    }

    /// Whether this source develops exactly as `options` define: its options
    /// equal them, except that the chromatic aberration correction may
    /// differ for a file without a usable profile, the JPEG XL decoding
    /// for a file that is not a JPEG XL LinearRaw DNG and the maker's ISO
    /// for a file without one (every file but a CRW), where they change
    /// nothing.
    /// Callers that reuse an open source for other options check this
    /// rather than [`Self::options`]. A source whose camera was corrected
    /// before it was opened develops corrected whatever its options.
    pub fn develops_as(&self, options: DevelopOptions) -> bool {
        let corrects = options.chromatic == ChromaticCorrection::Embedded && self.chromatic_profile;
        self.corrects_chromatic_aberration() == corrects
            && DevelopOptions {
                chromatic: options.chromatic,
                jpeg_xl: if self.camera.jpeg_xl_decoding().is_some() {
                    self.jpeg_xl
                } else {
                    options.jpeg_xl
                },
                maker_note_iso: if self.metadata().maker_note_iso.is_some() {
                    self.maker_note_iso
                } else {
                    options.maker_note_iso
                },
                ..self.options()
            } == options
    }

    /// Whether this source's mosaic is corrected for lateral chromatic
    /// aberration (#167): its options asked for it (or its camera was
    /// already corrected) and the file has a usable profile.
    pub fn corrects_chromatic_aberration(&self) -> bool {
        self.camera.chromatic_corrected
    }

    /// Whether the file has a lateral chromatic aberration profile usable
    /// for this frame, whether or not this source applies it.
    pub fn has_chromatic_profile(&self) -> bool {
        self.chromatic_profile
    }

    /// The baseline exposure this source applies: for the camera's dynamic
    /// range setting (#174) when its options ask for it and the file records
    /// DR 200 % or 400 %, or a LinearRaw DNG's own (#279).
    pub fn baseline_exposure(&self) -> Option<BaselineExposure> {
        self.baseline
    }

    /// The lens distortion warp framing applies to this source (#92): its
    /// options ask for one and the file has a usable profile. The developed
    /// pixels do not depend on it.
    pub fn lens_distortion(&self) -> Option<image_domain::LensDistortion> {
        self.lens_distortion
    }

    /// Whether this source applies a LinearRaw DNG's gain table map
    /// (#284): its options ask for it and the file records one.
    pub fn applies_gain_table_map(&self) -> bool {
        self.gain_map.is_some()
    }

    /// Whether this source applies a vignetting gain: its options ask for
    /// one and the file has a usable profile.
    pub fn corrects_vignetting(&self) -> bool {
        self.vignetting.is_some()
    }

    /// Mosaic samples a region develop reads beyond the region on each side.
    pub fn demosaic_margin(&self) -> u32 {
        match self.layout {
            CfaLayout::Bayer => BAYER_DEMOSAIC_MARGIN,
            CfaLayout::XTrans => self.xtrans_demosaic.margin(),
            CfaLayout::Linear => 0,
        }
    }

    /// The size of the developed frame (the whole-frame develop's size).
    pub fn developed_dimensions(&self) -> Dimensions {
        self.dimensions
    }

    pub fn metadata(&self) -> &CameraMetadata {
        self.camera.metadata()
    }

    /// The in-camera aspect crop in developed-frame pixels; see
    /// [`CameraRaw::in_camera_aspect_crop`].
    pub fn in_camera_aspect_crop(&self) -> Option<PixelRect> {
        self.metadata()
            .in_camera_aspect
            .map(|aspect| aspect.centred_crop(self.dimensions))
    }

    /// The retained decoded frame, for whole-frame development or the
    /// read-only mosaic view.
    pub fn camera(&self) -> &CameraRaw {
        &self.camera
    }

    pub fn into_camera(self) -> CameraRaw {
        self.camera
    }

    /// Bytes held by the retained `u16` mosaic (or LinearRaw frame, `f32`
    /// for a float one), the source's dominant cost.
    pub fn mosaic_bytes(&self) -> usize {
        let sample = match self.camera.raw.data {
            rawler::rawimage::RawImageData::Integer(_) => std::mem::size_of::<u16>(),
            rawler::rawimage::RawImageData::Float(_) => std::mem::size_of::<f32>(),
        };
        self.camera.raw.width * self.camera.raw.height * self.camera.raw.cpp.max(1) * sample
    }

    pub(crate) fn mosaic(&self) -> Result<CfaMosaic<'_>, DevelopError> {
        self.camera.cfa_mosaic()
    }

    pub(crate) fn developed_sensor_rect(&self) -> SensorRect {
        self.developed
    }

    pub(crate) fn interpolation_sensor_rect(&self) -> SensorRect {
        self.interpolated
    }

    pub(crate) fn auto_white_balance_cell(&self) -> &std::sync::OnceLock<Option<[f32; 3]>> {
        &self.auto_white_balance
    }

    pub(crate) fn calibration(&self) -> &WorkingCalibration {
        &self.calibration
    }

    pub(crate) fn vignetting(&self) -> Option<&VignettingGain> {
        self.vignetting.as_ref()
    }

    pub(crate) fn baseline(&self) -> Option<BaselineExposure> {
        self.baseline
    }

    pub(crate) fn gain_map(&self) -> Option<&GainMapStage> {
        self.gain_map.as_ref()
    }

    /// Develops `region`, given in developed-frame coordinates, at the as-shot
    /// white balance.
    ///
    /// The result is bit-identical to the same rectangle of
    /// [`crate::RawDeveloper::develop_as_shot`]. Work and memory are
    /// proportional to the region plus [`Self::demosaic_margin`] on each side;
    /// the largest buffer holds the margin-expanded region in RGB `f32`.
    pub fn develop_region(&self, region: PixelRect) -> Result<WorkingLinearRgb, DevelopError> {
        self.develop_region_calibrated(
            region,
            &self.calibration,
            self.gain_map.as_ref(),
            self.baseline,
        )
    }

    /// As [`Self::develop_region`] without the gain table map and the
    /// baseline exposure: the
    /// recorded levels, for measurements that test them against the sensor's
    /// clip.
    pub(crate) fn develop_region_without_baseline(
        &self,
        region: PixelRect,
    ) -> Result<WorkingLinearRgb, DevelopError> {
        self.develop_region_calibrated(region, &self.calibration, None, None)
    }

    /// As [`Self::develop_region`], with the white balance `multipliers`
    /// (red, green, blue on scaled camera RGB) in place of the as-shot ones
    /// (#59). The result is bit-identical to the same rectangle of
    /// [`crate::RawDeveloper::develop_with_white_balance`] with this
    /// source's options; the camera's as-shot multipliers reproduce
    /// [`Self::develop_region`] exactly.
    pub fn develop_region_with(
        &self,
        region: PixelRect,
        multipliers: [f32; 3],
    ) -> Result<WorkingLinearRgb, DevelopError> {
        let calibration = self.calibration.clone().with_multipliers(Some(multipliers));
        self.develop_region_calibrated(region, &calibration, self.gain_map.as_ref(), self.baseline)
    }

    fn develop_region_calibrated(
        &self,
        region: PixelRect,
        calibration: &WorkingCalibration,
        gain_map: Option<&GainMapStage>,
        baseline: Option<BaselineExposure>,
    ) -> Result<WorkingLinearRgb, DevelopError> {
        if !region.fits_in(self.dimensions.width(), self.dimensions.height()) {
            return Err(DevelopError::InvalidRegion {
                region,
                frame: self.dimensions,
            });
        }
        let output = SensorRect {
            x: self.developed.x + region.x as usize,
            y: self.developed.y + region.y as usize,
            width: region.width as usize,
            height: region.height as usize,
        };
        let dimensions = Dimensions::new(region.width, region.height)?;
        if self.layout == CfaLayout::Linear {
            let image = self.camera.linear_image()?;
            let mut pixels = develop_linear(&image, output, calibration);
            if let Some(vignetting) = &self.vignetting {
                vignetting.apply(&mut pixels, region);
            }
            if let Some(gain_map) = gain_map {
                gain_map.apply(&mut pixels, region);
            }
            if let Some(baseline) = baseline {
                baseline.apply(&mut pixels);
            }
            return WorkingLinearRgb::new(dimensions, pixels).map_err(DevelopError::InvalidDomain);
        }
        let mosaic = self.mosaic()?;
        if self.layout == CfaLayout::XTrans
            && self.xtrans_demosaic == XTransDemosaic::ResidualInterpolation
        {
            // Tiles read their own margin from the mosaic.
            let mut pixels = develop_residual(&mosaic, self.interpolated, output, calibration);
            if let Some(vignetting) = &self.vignetting {
                vignetting.apply(&mut pixels, region);
            }
            if let Some(baseline) = baseline {
                baseline.apply(&mut pixels);
            }
            return WorkingLinearRgb::new(dimensions, pixels).map_err(DevelopError::InvalidDomain);
        }
        let input = expand_within(output, self.demosaic_margin() as usize, self.interpolated);
        let mut samples = Vec::with_capacity(input.width * input.height);
        for y in input.y..input.y + input.height {
            samples.extend((input.x..input.x + input.width).map(|x| mosaic.scaled(x, y)));
        }
        let mut pixels = match self.layout {
            CfaLayout::Bayer => self.demosaic_bayer(samples, input, output, calibration)?,
            CfaLayout::XTrans => {
                self.interpolate_xtrans(&samples, input, output, &mosaic, calibration)?
            }
            CfaLayout::Linear => unreachable!("LinearRaw regions return above"),
        };
        if let Some(vignetting) = &self.vignetting {
            vignetting.apply(&mut pixels, region);
        }
        if let Some(baseline) = baseline {
            baseline.apply(&mut pixels);
        }
        WorkingLinearRgb::new(dimensions, pixels).map_err(DevelopError::InvalidDomain)
    }

    fn demosaic_bayer(
        &self,
        samples: Vec<f32>,
        input: SensorRect,
        output: SensorRect,
        calibration: &WorkingCalibration,
    ) -> Result<Vec<[f32; 3]>, DevelopError> {
        // PPG handles a 3-sample border band specially and needs room for its
        // interior passes.
        if input.width < 8 || input.height < 8 {
            return Err(DevelopError::Development(format!(
                "Bayer region input {}x{} is smaller than 8x8",
                input.width, input.height
            )));
        }
        let RawPhotometricInterpretation::Cfa(config) = &self.camera.raw.photometric else {
            return Err(DevelopError::UnsupportedComponents);
        };
        let cfa = config.cfa.shift(input.x, input.y);
        let pixels = PixF32::new_with(samples, input.width, input.height);
        let roi = Rect::new(Point::new(0, 0), Dim2::new(input.width, input.height));
        let rgb = PPGDemosaic::new().demosaic(&pixels, &cfa, &config.colors, roi);
        drop(pixels);
        let rgb = rgb.pixels();
        let mut developed = Vec::with_capacity(output.width * output.height);
        for y in output.y..output.y + output.height {
            let start = (y - input.y) * input.width + (output.x - input.x);
            developed.extend(
                rgb[start..start + output.width]
                    .iter()
                    .map(|&pixel| calibration.apply(pixel)),
            );
        }
        Ok(developed)
    }

    fn interpolate_xtrans(
        &self,
        samples: &[f32],
        input: SensorRect,
        output: SensorRect,
        mosaic: &CfaMosaic<'_>,
        calibration: &WorkingCalibration,
    ) -> Result<Vec<[f32; 3]>, DevelopError> {
        // Interpolation runs in input-local coordinates. The input is the
        // margin-expanded region clipped to the active area, and the margin
        // covers the search radius, so every active-area neighbour the whole
        // frame would read is present and nothing else is.
        let local = Rect::new(Point::new(0, 0), Dim2::new(input.width, input.height));
        let mut developed = Vec::with_capacity(output.width * output.height);
        for sensor_y in output.y..output.y + output.height {
            let local_y = sensor_y - input.y;
            for sensor_x in output.x..output.x + output.width {
                let local_x = sensor_x - input.x;
                let known = mosaic.color_at(sensor_x, sensor_y);
                let phase = (sensor_y % 6) * 6 + sensor_x % 6;
                let mut pixel = [0.0; 3];
                for (channel, value) in pixel.iter_mut().enumerate() {
                    *value = if channel == known {
                        samples[local_y * input.width + local_x]
                    } else {
                        interpolate_xtrans_channel(
                            samples,
                            input.width,
                            local,
                            local_y,
                            local_x,
                            &self.xtrans_offsets[phase][channel],
                        )?
                    };
                }
                developed.push(calibration.apply(pixel));
            }
        }
        Ok(developed)
    }
}

/// `rect` grown by `margin` on each side and clipped to `bounds`.
pub(crate) fn expand_within(rect: SensorRect, margin: usize, bounds: SensorRect) -> SensorRect {
    let x0 = rect.x.saturating_sub(margin).max(bounds.x);
    let y0 = rect.y.saturating_sub(margin).max(bounds.y);
    let x1 = (rect.x + rect.width + margin).min(bounds.x + bounds.width);
    let y1 = (rect.y + rect.height + margin).min(bounds.y + bounds.height);
    SensorRect {
        x: x0,
        y: y0,
        width: x1 - x0,
        height: y1 - y0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expansion_is_clipped_to_bounds() {
        let bounds = SensorRect {
            x: 4,
            y: 2,
            width: 100,
            height: 50,
        };
        let rect = SensorRect {
            x: 6,
            y: 40,
            width: 10,
            height: 12,
        };
        assert_eq!(
            expand_within(rect, 8, bounds),
            SensorRect {
                x: 4,
                y: 32,
                width: 20,
                height: 20,
            }
        );
    }

    #[test]
    fn pixel_rect_fit_checks_overflow_and_emptiness() {
        assert!(PixelRect::new(0, 0, 10, 10).fits_in(10, 10));
        assert!(!PixelRect::new(1, 0, 10, 10).fits_in(10, 10));
        assert!(!PixelRect::new(0, 0, 0, 10).fits_in(10, 10));
        assert!(!PixelRect::new(u32::MAX, 0, 2, 1).fits_in(10, 10));
    }
}
