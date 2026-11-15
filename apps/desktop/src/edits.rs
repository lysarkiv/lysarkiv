//! Slint-free edit controller: one photo's [`EditDocument`] plus its catalog
//! persistence. The UI forwards control input here and renders whatever
//! [`EditController::edit_parameters`] reports.

use std::path::{Path, PathBuf};

use catalog_sqlite::{EditCatalog, PhotoId};
use develop_settings::{CONTROLS, ControlSpec, EditDocument, SettingsError, control};
use image_domain::{EditParameters, Geometry};

/// A display-ready view of one registry control.
#[derive(Clone, Debug, PartialEq)]
pub struct ControlView {
    pub id: &'static str,
    pub label: &'static str,
    pub section: &'static str,
    pub minimum: f32,
    pub maximum: f32,
    pub step: f32,
    pub default: f32,
    pub value: f32,
    pub display: String,
    pub is_default: bool,
}

/// What an action did to the edit state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    /// Nothing changed; no render or save is needed.
    None,
    /// The live preview changed; render it, nothing is recorded.
    Preview,
    /// A history step was committed, undone, or redone and persisted.
    Committed,
}

impl Change {
    pub const fn needs_render(self) -> bool {
        !matches!(self, Self::None)
    }
}

pub struct EditController {
    store: Option<(EditCatalog, PhotoId)>,
    document: EditDocument,
    warning: Option<String>,
}

impl EditController {
    /// Opens `source`'s persisted edits. A catalog that cannot be opened or
    /// read never blocks viewing: the photo opens neutral, edits stay
    /// in-memory for this session, and [`Self::warning`] says why.
    pub fn open(catalog_path: &Path, source: &Path) -> Self {
        match Self::try_open(catalog_path, source) {
            Ok((catalog, photo, document)) => Self {
                store: Some((catalog, photo)),
                document,
                warning: None,
            },
            Err(error) => Self {
                store: None,
                document: EditDocument::default(),
                warning: Some(format!("edits will not be saved: {error}")),
            },
        }
    }

    /// An editor whose edits live only for this session.
    pub fn unsaved(reason: impl Into<String>) -> Self {
        Self {
            store: None,
            document: EditDocument::default(),
            warning: Some(reason.into()),
        }
    }

    fn try_open(
        catalog_path: &Path,
        source: &Path,
    ) -> Result<(EditCatalog, PhotoId, EditDocument), catalog_sqlite::CatalogError> {
        if let Some(parent) = catalog_path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        let mut catalog = EditCatalog::open(catalog_path)?;
        let photo = catalog.photo_for_source(source)?;
        let document = catalog.load(&photo)?;
        Ok((catalog, photo, document))
    }

    pub fn document(&self) -> &EditDocument {
        &self.document
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn is_persistent(&self) -> bool {
        self.store.is_some()
    }

    /// The catalog id of the photo being edited, when edits are saved.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn photo_id(&self) -> Option<&PhotoId> {
        self.store.as_ref().map(|(_, photo)| photo)
    }

    /// The most recent persistence problem, if any.
    pub fn warning(&self) -> Option<&str> {
        self.warning.as_deref()
    }

    pub fn edit_parameters(&self) -> Result<EditParameters, SettingsError> {
        self.document.live().to_edit_parameters()
    }

    pub fn controls(&self) -> Vec<ControlView> {
        let adjustments = &self.document.live().adjustments;
        CONTROLS
            .iter()
            .map(|spec| {
                let value = spec.get(adjustments);
                ControlView {
                    id: spec.id.as_str(),
                    label: spec.label,
                    section: spec.section.label(),
                    minimum: spec.minimum,
                    maximum: spec.maximum,
                    step: spec.step,
                    default: spec.default,
                    value,
                    display: spec.format(value),
                    is_default: spec.is_default(adjustments),
                }
            })
            .collect()
    }

    /// A short description of the live settings for status text.
    pub fn summary(&self) -> String {
        let adjustments = &self.document.live().adjustments;
        CONTROLS
            .iter()
            .map(|spec| format!("{} {}", spec.label, spec.format(spec.get(adjustments))))
            .collect::<Vec<_>>()
            .join(" | ")
    }

    pub fn undo_label(&self) -> Option<&str> {
        self.document.history().undo_label()
    }

    pub fn redo_label(&self) -> Option<&str> {
        self.document.history().redo_label()
    }

    /// Live, unrecorded input from a control that is still being dragged.
    pub fn preview(&mut self, id: &str, value: f32) -> Result<Change, SettingsError> {
        let spec = lookup(id)?;
        let before = spec.get(&self.document.live().adjustments);
        let stored = self.document.preview(spec, value)?;
        Ok(if stored == before {
            Change::None
        } else {
            Change::Preview
        })
    }

    /// The interaction on `id` ended (pointer or key released): commit it as
    /// exactly one history step.
    pub fn release(&mut self, id: &str) -> Result<Change, SettingsError> {
        let spec = lookup(id)?;
        Ok(self.record(|document| document.commit_control(spec)))
    }

    /// Resets `id` to its registry default as one step.
    pub fn reset(&mut self, id: &str) -> Result<Change, SettingsError> {
        let spec = lookup(id)?;
        Ok(self.record(|document| {
            // A reset during a drag abandons that drag rather than recording it.
            document.cancel_preview();
            document.reset_control(spec)
        }))
    }

    /// The live framing (crop, straighten, quarter turns and flip).
    pub fn geometry(&self) -> Geometry {
        self.document.live().adjustments.geometry
    }

    /// Live, unrecorded framing from the crop tool.
    pub fn preview_geometry(&mut self, geometry: Geometry) -> Result<Change, SettingsError> {
        let before = self.geometry();
        let stored = self.document.preview_geometry(geometry)?;
        Ok(if stored == before {
            Change::None
        } else {
            Change::Preview
        })
    }

    /// Commits the live preview (the crop tool's result) as one step.
    pub fn commit(&mut self, label: &str) -> Change {
        self.record(|document| document.commit(label))
    }

    /// Drops the live preview, back to the committed settings.
    pub fn cancel_preview(&mut self) -> Change {
        if !self.document.has_uncommitted_preview() {
            return Change::None;
        }
        self.document.cancel_preview();
        Change::Preview
    }

    /// Turns the photo a quarter turn as one step.
    pub fn rotate(&mut self, clockwise: bool) -> Change {
        self.record(|document| document.rotate(clockwise))
    }

    /// Mirrors the photo left to right as one step.
    pub fn flip_horizontal(&mut self) -> Change {
        self.record(EditDocument::flip_horizontal)
    }

    pub fn undo(&mut self) -> Change {
        self.record(EditDocument::undo)
    }

    pub fn redo(&mut self) -> Change {
        self.record(EditDocument::redo)
    }

    fn record(&mut self, action: impl FnOnce(&mut EditDocument) -> bool) -> Change {
        let had_preview = self.document.has_uncommitted_preview();
        if !action(&mut self.document) {
            return if had_preview && !self.document.has_uncommitted_preview() {
                Change::Preview
            } else {
                Change::None
            };
        }
        if let Some((catalog, photo)) = self.store.as_mut() {
            match catalog.save(photo, &self.document) {
                Ok(()) => self.warning = None,
                Err(error) => {
                    self.warning = Some(format!("edit not saved: {error}"));
                }
            }
        }
        Change::Committed
    }
}

fn lookup(id: &str) -> Result<&'static ControlSpec, SettingsError> {
    control(id).ok_or_else(|| SettingsError::UnknownControl(id.to_owned()))
}

/// The default catalog location for this platform.
pub fn default_catalog_path() -> Option<PathBuf> {
    const FILE: &str = "catalog.sqlite3";
    let env = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
    if cfg!(target_os = "macos") {
        env("HOME").map(|home| {
            PathBuf::from(home)
                .join("Library/Application Support/Photo Workflow Lab")
                .join(FILE)
        })
    } else if cfg!(windows) {
        env("APPDATA").map(|data| PathBuf::from(data).join("Photo Workflow Lab").join(FILE))
    } else {
        env("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| env("HOME").map(|home| PathBuf::from(home).join(".local/share")))
            .map(|data| data.join("photo-workflow-lab").join(FILE))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use develop_settings::{ControlId, DevelopSettings};
    use std::fs;
    use std::sync::atomic::{AtomicU32, Ordering};

    const EXPOSURE: &str = ControlId::EXPOSURE.as_str();

    struct Workspace(PathBuf);

    impl Workspace {
        fn new() -> Self {
            static COUNTER: AtomicU32 = AtomicU32::new(0);
            let path = std::env::temp_dir().join(format!(
                "desktop-edits-{}-{}",
                std::process::id(),
                COUNTER.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).expect("workspace");
            fs::write(path.join("photo.pef"), b"raw").expect("source");
            Self(path)
        }

        fn open(&self) -> EditController {
            EditController::open(
                &self.0.join("nested/catalog.sqlite3"),
                &self.0.join("photo.pef"),
            )
        }
    }

    impl Drop for Workspace {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn exposure(controller: &EditController) -> f32 {
        controller.document().live().adjustments.light.exposure_ev
    }

    #[test]
    fn a_drag_previews_live_and_commits_one_persisted_step_on_release() {
        let workspace = Workspace::new();
        let mut controller = workspace.open();
        assert!(controller.is_persistent(), "{:?}", controller.warning());
        for value in [0.2, 0.7, 1.333] {
            assert_eq!(
                controller.preview(EXPOSURE, value).expect("preview"),
                Change::Preview
            );
        }
        assert_eq!(
            controller.preview(EXPOSURE, 1.333).expect("same"),
            Change::None
        );
        assert_eq!(controller.document().history().len(), 0);
        assert_eq!(
            controller
                .edit_parameters()
                .expect("params")
                .exposure
                .stops(),
            1.33
        );
        assert_eq!(
            controller.release(EXPOSURE).expect("release"),
            Change::Committed
        );
        assert_eq!(controller.document().history().len(), 1);
        assert_eq!(controller.undo_label(), Some("Exposure"));
        assert_eq!(controller.controls()[0].display, "+1.33 EV");

        let reopened = workspace.open();
        assert_eq!(exposure(&reopened), 1.33);
        assert_eq!(reopened.document().history().len(), 1);
    }

    #[test]
    fn a_click_without_movement_records_nothing() {
        let workspace = Workspace::new();
        let mut controller = workspace.open();
        assert_eq!(controller.release(EXPOSURE).expect("release"), Change::None);
        assert!(controller.document().history().is_empty());
    }

    #[test]
    fn reset_is_one_step_and_undo_redo_survive_a_restart() {
        let workspace = Workspace::new();
        let mut controller = workspace.open();
        controller.preview(EXPOSURE, 2.0).expect("preview");
        controller.release(EXPOSURE).expect("release");
        assert_eq!(
            controller.reset(EXPOSURE).expect("reset"),
            Change::Committed
        );
        assert_eq!(controller.document().history().len(), 2);
        assert!(controller.controls()[0].is_default);
        assert_eq!(controller.reset(EXPOSURE).expect("noop"), Change::None);

        assert_eq!(controller.undo(), Change::Committed);
        assert_eq!(exposure(&controller), 2.0);
        drop(controller);

        let mut reopened = workspace.open();
        assert_eq!(exposure(&reopened), 2.0);
        assert_eq!(reopened.redo_label(), Some("Reset Exposure"));
        assert_eq!(reopened.redo(), Change::Committed);
        assert_eq!(reopened.document().live(), &DevelopSettings::default());
        assert_eq!(reopened.undo(), Change::Committed);
        assert_eq!(reopened.undo(), Change::Committed);
        assert_eq!(reopened.document().live(), &DevelopSettings::default());
        assert_eq!(reopened.undo(), Change::None);
    }

    #[test]
    fn a_reset_during_a_drag_abandons_the_drag() {
        let workspace = Workspace::new();
        let mut controller = workspace.open();
        controller.preview(EXPOSURE, 3.0).expect("preview");
        assert_eq!(controller.reset(EXPOSURE).expect("reset"), Change::Preview);
        assert!(controller.document().history().is_empty());
        assert_eq!(exposure(&controller), 0.0);
    }

    #[test]
    fn an_unusable_catalog_keeps_editing_in_memory_with_a_warning() {
        let workspace = Workspace::new();
        let blocked = workspace.0.join("not-a-directory");
        fs::write(&blocked, b"file").expect("blocker");
        let mut controller = EditController::open(
            &blocked.join("catalog.sqlite3"),
            &workspace.0.join("photo.pef"),
        );
        assert!(!controller.is_persistent());
        assert!(controller.warning().is_some());
        controller.preview(EXPOSURE, 1.0).expect("preview");
        assert_eq!(
            controller.release(EXPOSURE).expect("release"),
            Change::Committed
        );
        assert_eq!(controller.undo(), Change::Committed);
    }

    #[test]
    fn unknown_control_ids_are_rejected() {
        let workspace = Workspace::new();
        let mut controller = workspace.open();
        assert!(controller.preview("light.nope", 1.0).is_err());
        assert!(controller.release("light.nope").is_err());
        assert!(controller.reset("light.nope").is_err());
    }

    #[test]
    fn every_registry_control_is_exposed_to_the_ui() {
        let workspace = Workspace::new();
        let controller = workspace.open();
        let views = controller.controls();
        assert_eq!(views.len(), CONTROLS.len());
        for (view, spec) in views.iter().zip(CONTROLS) {
            assert_eq!(view.id, spec.id.as_str());
            assert_eq!(view.value, spec.default);
            assert!(view.is_default);
        }
    }

    #[test]
    fn a_crop_session_commits_one_persisted_step_and_cancel_drops_it() {
        use image_domain::CropRect;
        let workspace = Workspace::new();
        let mut controller = workspace.open();
        let cropped = Geometry {
            crop: Some(CropRect::new(0.1, 0.2, 0.5, 0.6)),
            straighten_degrees: -3.5,
            ..Geometry::default()
        };
        assert_eq!(
            controller.preview_geometry(cropped).expect("preview"),
            Change::Preview
        );
        assert_eq!(controller.cancel_preview(), Change::Preview);
        assert_eq!(controller.geometry(), Geometry::default());
        assert_eq!(controller.cancel_preview(), Change::None);

        controller.preview_geometry(cropped).expect("preview");
        assert_eq!(controller.commit("Crop"), Change::Committed);
        assert_eq!(controller.undo_label(), Some("Crop"));
        assert_eq!(controller.rotate(true), Change::Committed);
        assert_eq!(controller.flip_horizontal(), Change::Committed);
        let committed = controller.geometry();
        assert_eq!(committed.quarter_turns, 1);
        assert!(committed.flip_horizontal);
        assert_eq!(committed.straighten_degrees, 3.5);
        drop(controller);

        let mut reopened = workspace.open();
        assert_eq!(reopened.geometry(), committed);
        assert_eq!(reopened.document().history().len(), 3);
        reopened.undo();
        reopened.undo();
        assert_eq!(reopened.geometry(), cropped);
        assert_eq!(
            reopened.edit_parameters().expect("parameters").geometry,
            cropped
        );
    }
}
