//! Multi-photo develop settings in the Library (#58, #26, #118, #140):
//! paste, sync, Reset All and Update to Current Process on the selection
//! as **one** step of the Library's undo stack. Each photo also gets the
//! step in its own persisted develop history, so it can be undone photo by
//! photo in Develop, even after a restart.
//!
//! The catalog applies and undoes the step atomically across photos
//! ([`EditCatalog::apply_group`]). A photo edited after the step keeps
//! those later edits when the group is undone.

use catalog_sqlite::{EditCatalog, GroupMember, PhotoId};
use develop_settings::presets::Preset;
use develop_settings::{DevelopSettings, EditDocument, SettingsTransfer};

use super::{LibraryController, LibraryStep};

/// The undo label of [`EditDocument::reset_all`], in each photo's history
/// and (with the photo count) the Library's.
pub const RESET_ALL: &str = "Reset All";

/// The undo label of [`EditDocument::update_to_latest_process`] (#140).
pub const UPDATE_PROCESS: &str = EditDocument::UPDATE_PROCESS;

/// The undo label of [`EditDocument::reset_geometry`] (#169); the Library
/// step resetting the selection's geometry (#169).
pub const RESET_GEOMETRY: &str = EditDocument::RESET_GEOMETRY;

/// A paste, sync or reset across photos.
#[derive(Clone, Debug, PartialEq)]
pub struct SettingsStep {
    pub label: String,
    pub members: Vec<GroupMember>,
}

/// What a paste, sync or reset did.
#[derive(Clone, Debug, PartialEq)]
pub struct Pasted {
    /// The undo step's label, e.g. "Paste Settings (3 Photos)", or `None`
    /// when every target already had these settings.
    pub label: Option<String>,
    /// The photos that changed.
    pub photos: Vec<PhotoId>,
}

impl LibraryController {
    /// Applies `transfer` to `targets` as one undo step labelled `verb`
    /// (with the photo count when there is more than one).
    pub fn paste_settings(
        &mut self,
        targets: &[PhotoId],
        transfer: &SettingsTransfer,
        verb: &str,
    ) -> Result<Pasted, String> {
        self.apply_settings(targets, verb, |document| document.paste(transfer, verb))
    }

    /// Applies `preset` to `targets` (#188) as one undo step labelled
    /// `label` (with the photo count when there is more than one), each
    /// photo keeping its process and every value the preset does not set.
    pub fn apply_preset(
        &mut self,
        targets: &[PhotoId],
        preset: &Preset,
        label: &str,
    ) -> Result<Pasted, String> {
        self.apply_settings(targets, label, |document| {
            document.cancel_preview();
            let adjustments = preset.apply_to(&document.committed().adjustments);
            document.apply_adjustments(adjustments, label)
        })
    }

    /// Resets every develop setting of `targets` to a never-edited photo's
    /// (#118), as one undo step.
    pub fn reset_settings(&mut self, targets: &[PhotoId]) -> Result<Pasted, String> {
        self.apply_settings(targets, RESET_ALL, EditDocument::reset_all)
    }

    /// Reset Geometry (#169) of `targets`: their framing back to as shot,
    /// keeping their turns, flips and every other setting, as one undo
    /// step. Photos whose geometry already is are left alone.
    pub fn reset_geometry(&mut self, targets: &[PhotoId]) -> Result<Pasted, String> {
        self.apply_settings(targets, RESET_GEOMETRY, EditDocument::reset_geometry)
    }

    /// Moves `targets` to the latest process (#140), keeping their
    /// adjustments, as one undo step. Photos already on it are left alone.
    pub fn update_process(&mut self, targets: &[PhotoId]) -> Result<Pasted, String> {
        self.apply_settings(
            targets,
            UPDATE_PROCESS,
            EditDocument::update_to_latest_process,
        )
    }

    /// Applies `edit` to each of `targets` as one undo step labelled
    /// `verb` (with the photo count when there is more than one).
    fn apply_settings(
        &mut self,
        targets: &[PhotoId],
        verb: &str,
        edit: impl FnMut(&mut EditDocument) -> bool,
    ) -> Result<Pasted, String> {
        if targets.is_empty() {
            return Err("no photo selected".to_owned());
        }
        let members = self
            .edit_catalog()?
            .apply_group(targets, edit)
            .map_err(|error| format!("could not save settings: {error}"))?;
        if members.is_empty() {
            return Ok(Pasted {
                label: None,
                photos: Vec::new(),
            });
        }
        let label = match members.len() {
            1 => verb.to_owned(),
            count => format!("{verb} ({count} Photos)"),
        };
        let photos: Vec<PhotoId> = members.iter().map(|member| member.photo.clone()).collect();
        self.settings_changed(&photos);
        self.record_step(LibraryStep::Settings(SettingsStep {
            label: label.clone(),
            members,
        }));
        self.update_ui();
        Ok(Pasted {
            label: Some(label),
            photos,
        })
    }

    /// A photo's committed develop settings, e.g. the source of a sync.
    pub fn settings_of(&mut self, photo: &PhotoId) -> Result<DevelopSettings, String> {
        let document = self
            .edit_catalog()?
            .load(photo)
            .map_err(|error| format!("could not read settings: {error}"))?;
        Ok(document.committed().clone())
    }

    pub(super) fn undo_settings(&mut self, step: &SettingsStep) -> Result<Vec<PhotoId>, String> {
        let photos = self
            .edit_catalog()?
            .undo_group(&step.members)
            .map_err(|error| format!("could not save settings: {error}"))?;
        self.settings_changed(&photos);
        Ok(photos)
    }

    pub(super) fn redo_settings(&mut self, step: &SettingsStep) -> Result<Vec<PhotoId>, String> {
        let photos = self
            .edit_catalog()?
            .redo_group(&step.members)
            .map_err(|error| format!("could not save settings: {error}"))?;
        self.settings_changed(&photos);
        Ok(photos)
    }

    pub(super) fn edit_catalog(&mut self) -> Result<&mut EditCatalog, String> {
        if self.edit_catalog.is_none() {
            let path = self
                .catalog_path
                .as_deref()
                .ok_or("develop settings are unavailable: no archive location")?;
            let catalog = EditCatalog::open(path)
                .map_err(|error| format!("develop settings are unavailable: {error}"))?;
            self.edit_catalog = Some(catalog);
        }
        Ok(self.edit_catalog.as_mut().expect("opened above"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_group_undo_reports_photos_edited_since_as_left_alone() {
        let step = LibraryStep::Settings(SettingsStep {
            label: "Paste Settings (3 Photos)".into(),
            members: ["a", "b", "c"]
                .into_iter()
                .map(|id| GroupMember {
                    photo: PhotoId::from_catalog(id),
                    version: catalog_sqlite::VersionId::from_catalog(id),
                    seq: 1,
                })
                .collect(),
        });
        assert_eq!(step.outcome_label(3), "Paste Settings (3 Photos)");
        assert_eq!(
            step.outcome_label(2),
            "Paste Settings (3 Photos) (1 photo edited since was left as is)"
        );
        assert_eq!(
            step.outcome_label(0),
            "Paste Settings (3 Photos) (3 photos edited since were left as is)"
        );
    }
}
