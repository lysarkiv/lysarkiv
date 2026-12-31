//! Project-owned image domain types.
//!
//! This crate defines the pipeline-wide vocabulary for frame identity,
//! validated dimensions, exposure, white balance, framing geometry and its
//! perspective and distortion warp (and the guided-perspective solve), process
//! version, the base tone curve, the tone controls, black & white, the
//! Colour Mixer and Calibration (#249), the Tone Curve (#248), Colour
//! Grading (#267), 3D LUTs (#81), film grain (#265),
//! spot removal (#131), the spatial stage's detail
//! (default sharpening and chroma noise reduction, and the sharpening
//! controls), working-space pixels,
//! and the exact-current admission gate used to discard stale results. It has no
//! RAW decoding, GPU, or UI dependency: every other crate in the workspace
//! depends on this one, not the other way around.

mod admission;
mod black_white;
mod brush;
mod colour_grading;
mod colour_mixer;
mod curves;
mod defringe;
mod dimensions;
mod error;
mod exposure;
mod film;
mod frame_request;
mod frame_session;
mod geometry;
mod grain;
mod guides;
mod ids;
mod local;
mod local_contrast;
mod lut;
mod mask;
mod noise_reduction;
mod output_space;
mod process;
mod profile;
mod range;
mod spatial;
mod spots;
mod tone;
mod tone_adjustments;
mod vignette;
mod warp;
mod white_balance;
mod working_image;

pub use admission::{AdmissionError, AdmissionGate};
pub use black_white::{
    BlackWhite, BlackWhiteFilter, HALF_STEP, MIX_CENTRES, MIX_HUES, MIX_LUMINANCE, MIX_RANGE_STOPS,
};
pub use brush::{
    BRUSH_CACHE_BYTES, BRUSH_POINT_SCALE, BRUSH_RASTER_LONG, BrushField, BrushPainter, BrushRaster,
    BrushStroke, BrushStrokes, LiveStroke, MAX_BRUSH_RADIUS, MAX_BRUSH_STROKES, MAX_STROKE_POINTS,
    MIN_BRUSH_RADIUS, RasterKey, brush_raster, cached_raster_bytes, interned_bytes, raster_size,
    rasterise,
};
pub use colour_grading::{
    ColourGrading, GRADE_BALANCE_REACH, GRADE_CHROMA, GRADE_DARK_FADE, GRADE_LIGHT_FADE,
    GRADE_LIGHTNESS, GRADE_MIDTONE_MAX, GRADE_MIDTONE_MIN, GRADE_PIVOT, GRADE_SPLIT_MAX,
    GRADE_SPLIT_MIN, GRADING_UNIFORM_LEN, GradeRange, PreparedGrading,
};
pub use colour_mixer::{
    CALIBRATION_HUE_DEGREES, CALIBRATION_SATURATION, CALIBRATION_UNIFORM_LEN,
    COLOUR_MIXER_UNIFORM_LEN, COLOUR_UNIFORM_LEN, Calibration, ColourMixer, HUE_RESTORE_LIMIT,
    MIXER_HUE_REACH, MIXER_LUMINANCE_CHROMA, MIXER_LUMINANCE_STOPS, MIXER_MIN_SEGMENT,
    SHADOWS_TINT_STOPS, colour_uniform,
};
pub use curves::{
    CURVE_TABLE_SIZE, CURVE_UNIFORM_LEN, CurveChannel, CurveTable, MAX_CURVE_POINTS,
    ParametricCurve, PointCurve, ToneCurves,
};
pub use defringe::{
    DEFRINGE_FLOOR, DEFRINGE_TAPS, DEFRINGE_UNIFORM_LEN, DefringeControls, DefringeKernel,
    DefringeRow, EDGE_GATE, EXCESS_GATE, HUE_FEATHER, MAX_BAND_RADIUS, MAX_DEFRINGE_RADIUS,
    MAX_PROTECT_RADIUS, NEUTRAL_PULL, OBJECT_GATE, PROTECT_TAPS, SATURATION_GATE,
};
pub use dimensions::Dimensions;
pub use error::DomainError;
pub use exposure::{EditParameters, ExposureEv};
pub use film::{FILM_LONG_EDGE_MM, FilmEdit, FilmField};
pub use frame_request::FrameRequest;
pub use frame_session::{FrameSession, FrameSessionError};
pub use geometry::{CropRect, Geometry};
pub use grain::{
    GRAIN_STRENGTH, GRAIN_UNIFORM_LEN, Grain, GrainField, GrainPlan, GrainPlans,
    MINIFIED_AMPLITUDE, MINIFIED_KNEE, SIZE_PER_OCTAVE, mix32,
};
pub use guides::{
    CONSISTENT_DEGREES, Guide, GuideAxis, GuideError, GuidedSolution, MAX_GUIDES_PER_AXIS,
    MIN_GUIDE_LENGTH, solve_guides,
};
pub use ids::{CounterOverflow, EditRevision, FrameIdentity, ImageId, Sequence};
pub use local::{
    BrushSlot, LMS_TO_RGB, LOCAL_COLOUR_MAX, LOCAL_EXPOSURE_MAX, LocalEdits, LocalMask, LocalMasks,
    LocalParts, LocalShape, MASK_FLOATS, MASK_PARTS_AT, MASK_UNIFORM_LEN, MAX_MASKS, MAX_PARTS,
    MaskField, MaskFields, MaskMode, MaskOverlay, OVERLAY_FLOATS, OverlayField, PART_FLOATS,
    PartFields, RGB_TO_LMS, RangeScene, ShapeField, TEMPERATURE_LOG2, TINT_LOG2, WHITE_LUMINANCE,
};
pub use local_contrast::{
    BASE_RANGE_STOPS, BASE_SPATIAL_SIGMA, CLARITY_CELLS_ACROSS, CLARITY_GUIDE_FLOOR, ClarityBase,
    ClarityLevel, ClarityPlacement,
};
pub use lut::{
    F_LOG, F_LOG2, LUT_MAX_SIZE, LUT_MIN_SIZE, LogCurve, LookLut, Lut3d, LutError, LutInput,
    MAX_CUBE_BYTES, MAX_CUBE_LINE, PreparedLut, REC709_TO_F_GAMUT, f_log, f_log2, log_input_gain,
};
pub use mask::{
    LOCAL_WHITE, LinearShape, LocalExposure, MIN_MASK_WIDTH, Mask, MaskShape, MaskedExposure,
    RadialMask, RadialShape, SPARE_FROM_STOPS,
};
pub use noise_reduction::{
    CHROMA_NOISE_RATIO, LuminanceNoiseReduction, MAX_NOISE_RADIUS, NOISE_FLOOR, NOISE_SIGMA,
    NOISE_TAPS, NOISE_UNIFORM_LEN, NoiseReductionControls, NoiseReductionKernel, NoiseRow,
};
pub use output_space::{
    GAMUT_KNEE_START, OutputSpace, REC709_TO_DISPLAY_P3, compress_display_gamut,
};
pub use process::ProcessVersion;
pub use profile::{
    CameraCalibrations, CameraProfile, HsvTable, IlluminantCalibration, Matrix3,
    PROFILE_CURVE_MAX_POINTS, PROFILE_TABLE_MAX_ENTRIES, PROFILE_TEXTURE_WIDTH,
    PROFILE_TONE_SAMPLES, PROFILE_UNIFORM_LEN, PROPHOTO_TO_WORKING, ProfileCalibration,
    ProfileChoice, ProfileError, ProfileParts, ProfileRef, ProfileStage, WORKING_TO_PROPHOTO,
    illuminant_temperature,
};
pub use range::{
    COLOUR_DARK, COLOUR_LIGHT, COLOUR_RADIUS_SCALE, COLOUR_RAMP_MIN, COLOUR_RAMP_SPAN,
    COLOUR_SATURATION_SCALE, ColourRange, LUMINANCE_RAMP_MIN, LUMINANCE_RAMP_SPAN, LuminanceRange,
    RangeField, chroma_ratio, hue_saturation, lightness, oklab,
};
pub use spatial::{
    ChromaNoiseReduction, Clarity, ClaritySampling, CoarseBand, DETAIL_MASK_FLOATS,
    DETAIL_PARTS_AT, DETAIL_SCENE_AT, DETAIL_UNIFORM_LEN, EdgeMask, HALF_COARSE_RADIUS,
    KERNEL_TAPS, LocalDetail, LocalTerms, MAX_KERNEL_RADIUS, MIN_MASK_LEVEL_SIGMA,
    PresenceControls, RICH_UNIFORM_LEN, SPATIAL_KEY_BITS, SPATIAL_UNIFORM_LEN, Sharpening,
    SharpeningControls, SpatialKernel, SpatialLook, SpatialPreview, SpatialRow, Texture,
    gaussian_taps, gaussian_taps_within, preview_linear,
};
pub use spots::{
    AUTO_SOURCE_DIRECTIONS, AUTO_SOURCE_DISTANCES, DEFAULT_SPOT_FEATHER, DEFAULT_SPOT_RADIUS,
    LevelSpot, MAX_RING_SAMPLES, MAX_SPOT_RADIUS, MAX_SPOTS, MEMBRANE_MIN_DISTANCE2,
    MIN_RING_SAMPLES, MIN_SPOT_RADIUS, PixelBounds, RING_MEMBRANE_OFFSET, RING_OFFSETS, Region,
    SPOT_CONTEXT_MARGIN, Spot, SpotMode, SpotPatch, Spots, find_source, spot_patch, spot_pixel,
    spot_ring,
};
pub use tone::{LUMINANCE, TONE_INPUT_MAX, ToneCurve};
pub use tone_adjustments::{
    BLACKS_REACH, CONTRAST_RANGE, HIGHLIGHTS, MID_GREY, PreparedTone, SHADOWS, ToneAdjustments,
    ToneRange, WHITES,
};
pub use vignette::{
    Falloff, FalloffPreview, LensVignetting, LensVignettingField, PostCropField, PostCropVignette,
    VignetteStyle, Vignettes,
};
pub use warp::{
    LensDistortion, MAX_LENS_DISPLACEMENT, MAX_RADIAL_K1, MAX_TILT_DEGREES, OUTSIDE, SourceMap,
    Tilt, Warp, radial_k1,
};
pub use white_balance::{
    Chromaticity, TEMPERATURE_MAX_K, TEMPERATURE_MIN_K, TINT_MAX, TINT_MIN, TINT_PER_DUV,
    TemperatureTint, WhiteBalance, WhiteBalancePreset, illuminant, planckian_uv,
};
pub use working_image::WorkingLinearRgb;
