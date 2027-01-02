//! Headless end-to-end checks of the develop panel and the Develop view's
//! zoom input: real `AppWindow`, real edit controller and catalog, synthetic
//! pointer, wheel and key events through a software-rendered window. No GPU,
//! RAW decode, or OS automation is involved, so this runs anywhere
//! `cargo test` does. The view geometry behind the input is the real
//! [`ViewState`]; the GPU side is covered by the preview-service tests.
//! The one exception is the compare check on the develop pool (#103),
//! which decodes the RAW fixtures on a headless GPU adapter and passes
//! without one.
//!
//! Set `LYSARKIV_UI_SNAPSHOT=/path/prefix` to also write BMP snapshots
//! of the window after each stage.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use catalog_sqlite::{ColorLabel, Culling, Flag, PhotoId};
use develop::input::{ViewInput, ViewTarget};
use develop::{InputHost, install_input, publish_view};
use develop_pyramid::{ViewState, ZoomPreset};
use develop_settings::{ControlId, DevelopSettings};
use slint::platform::software_renderer::{
    MinimalSoftwareWindow, PremultipliedRgbaColor, RepaintBufferType,
};
use slint::platform::{Key, Platform, PointerEventButton, WindowAdapter, WindowEvent};
use slint::{ComponentHandle, LogicalPosition, Model, PhysicalSize};

use super::*;

include!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/raw_test_guard.rs"
));

// Keep existing fully qualified test names (including --exact callers).
// New checks can use a regular #[test] in their own area.
macro_rules! legacy_checks {
    ($area:ident; $($(#[$attr:meta])* $name:ident),+ $(,)?) => {
        macro_rules! register_legacy_checks {
            () => {
                $(
                    #[test]
                    $(#[$attr])*
                    fn $name() {
                        crate::assert_test_mode();
                        crate::ui_check::$area::$name();
                    }
                )+
            };
        }
        pub(super) use register_legacy_checks;
    };
}

mod about_checks;
mod accent_checks;
mod accessibility_checks;
mod appearance_checks;
mod archive_navigation_checks;
mod benchmark_checks;
mod catalog_checks;
mod clipping_checks;
mod collections_checks;
mod colour_grading_checks;
mod colour_mixer_checks;
mod command_checks;
mod compare_checks;
mod crop_checks;
mod culling_checks;
mod develop_panel_checks;
mod develop_spacing_checks;
mod develop_switch_checks;
mod develop_view_checks;
mod dropdown_checks;
mod effects_checks;
mod event_queue;
mod export_checks;
mod export_metadata_checks;
mod fake_mounts;
mod film_browser_checks;
mod film_checks;
mod flag_toggle_checks;
mod folder_checks;
mod folder_preview_checks;
mod folder_sync_checks;
mod generated_ui_checks;
mod grid_return_checks;
mod help_checks;
mod icon_checks;
mod import_checks;
mod info_overlay_checks;
mod info_overlay_size_checks;
mod keyword_checks;
mod large_offline_checks;
mod layout_checks;
mod lens_and_range_checks;
mod library_grid_checks;
mod library_session_checks;
mod lightroom_background_checks;
mod lightroom_checks;
mod lightroom_progress_checks;
mod look_migration_checks;
mod loupe_checks;
mod lut_preview_checks;
mod mask_checks;
mod mask_preset_checks;
mod messages_checks;
mod metadata_checks;
mod modifier_checks;
mod noise_reduction_checks;
mod offline_checks;
mod pane_limit_checks;
mod panel_layout_checks;
mod photo_menu_checks;
mod picker_checks;
mod preferences_checks;
mod preset_checks;
mod preview_settings_checks;
mod process_checks;
mod profile_checks;
mod raw_read_checks;
mod relink_checks;
mod remove_checks;
mod saved_preview_checks;
mod session_checks;
mod settings_sync_checks;
mod shortcut_focus_checks;
mod sidebar_checks;
mod sidecar_checks;
mod sliders_sections_checks;
mod smart_folder_checks;
mod snapshot_checks;
mod spot_checks;
mod stacks_checks;
mod status_chip_checks;
mod support;
mod survey_checks;
mod survey_return_checks;
mod text_undo_checks;
mod thumbnail_checks;
mod tone_curve_checks;
mod unsupported_checks;
mod versions_checks;
mod volume_checks;
mod zoom_controls_checks;

use support::*;

accessibility_checks::register_legacy_checks!();
appearance_checks::register_legacy_checks!();
benchmark_checks::register_legacy_checks!();
clipping_checks::register_legacy_checks!();
collections_checks::register_legacy_checks!();
command_checks::register_legacy_checks!();
compare_checks::register_legacy_checks!();
crop_checks::register_legacy_checks!();
culling_checks::register_legacy_checks!();
develop_panel_checks::register_legacy_checks!();
develop_view_checks::register_legacy_checks!();
dropdown_checks::register_legacy_checks!();
effects_checks::register_legacy_checks!();
export_checks::register_legacy_checks!();
keyword_checks::register_legacy_checks!();
layout_checks::register_legacy_checks!();
lens_and_range_checks::register_legacy_checks!();
library_grid_checks::register_legacy_checks!();
library_session_checks::register_legacy_checks!();
lightroom_checks::register_legacy_checks!();
loupe_checks::register_legacy_checks!();
mask_checks::register_legacy_checks!();
mask_preset_checks::register_legacy_checks!();
metadata_checks::register_legacy_checks!();
process_checks::register_legacy_checks!();
settings_sync_checks::register_legacy_checks!();
snapshot_checks::register_legacy_checks!();
spot_checks::register_legacy_checks!();
survey_checks::register_legacy_checks!();
thumbnail_checks::register_legacy_checks!();
