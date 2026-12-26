//! Persisted nondestructive develop settings and their edit model.
//!
//! This crate owns the typed per-photo develop settings, their versioned
//! serialized document, the declarative registry of numeric develop
//! controls, and the snapshot-based undo history. It has no SQLite, GPU, or
//! UI dependency: catalogs persist its documents and the desktop app drives
//! its controls, while rendering consumes the validated
//! [`image_domain::EditParameters`] projection.
//!
//! Two independent versions accompany every serialized document:
//!
//! - the **schema version** says how the settings are stored and is migrated
//!   forward on load;
//! - the **process version** ([`ProcessVersion`]) says how the pipeline
//!   interprets the values and is never changed implicitly.

mod document;
mod error;
pub mod files;
pub mod film;
mod film_keys;
mod guides;
mod history;
pub mod luts;
pub mod mask_presets;
mod masks;
pub mod presets;
mod registry;
mod section_switch;
mod settings;
mod tone_curve;
mod transfer;

pub use document::EditDocument;
pub use error::SettingsError;
pub use film::{FilmData, FilmLook, FilmModel, FilmStatus};
pub use film_keys::{film_key, film_look_for_key};
pub use guides::{GuideBase, PerspectiveGuide, PerspectiveGuides};
pub use history::{Amended, DEFAULT_HISTORY_CAPACITY, EditHistory, HistoryEntry};
pub use image_domain::{
    BlackWhiteFilter, CropRect, CurveChannel, Geometry, GuideAxis, LutInput, ProcessVersion, Spot,
    SpotMode,
};
pub use masks::{
    MASK_AMOUNT, MASK_EDITS, MASK_POINT_REACH, MAX_MASK_NAME, MAX_MASK_RADIUS, MIN_MASK_RADIUS,
    Mask, MaskComponent, MaskControlSpec, MaskEdits, MaskMode, MaskPoint, MaskShape, local_masks,
    mask_control,
};
pub use registry::{CONTROLS, ControlId, ControlKind, ControlSpec, Section, control, controls_in};
pub use section_switch::SectionSwitch;
pub use settings::{
    Adjustments, BlackWhiteAdjustments, ColorAdjustments, DetailAdjustments, DevelopSettings,
    EffectsAdjustments, LensAdjustments, LightAdjustments, LutAdjustments, ProfileAdjustments,
    RenderKey, SETTINGS_SCHEMA_VERSION, WhiteBalanceAdjustments, WhiteBalanceMode,
};
pub use tone_curve::{
    CurvePoints, IDENTITY_POINTS, ToneCurveAdjustments, format_curve_points, parse_curve_points,
    sanitized_points,
};
pub use transfer::SettingsTransfer;
