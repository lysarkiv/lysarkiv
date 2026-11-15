//! Multi-photo develop settings in the Library (#58, #26): paste and sync
//! onto the selection as **one** step of the Library's undo stack. Each
//! photo also gets the step in its own persisted develop history, so it
//! can be undone photo by photo in Develop, even after a restart.
//!
//! The catalog applies and undoes the step atomically across photos
//! ([`EditCatalog::apply_group`]). A photo edited after the step keeps
//! those later edits when the group is undone.

use catalog_sqlite::{EditCatalog, GroupMember, PhotoId};
use develop_settings::{DevelopSettings, SettingsTransfer};

use super::{LibraryController, LibraryStep};

/// A paste or sync across photos.
#[derive(Clone, Debug, PartialEq)]
pub struct SettingsStep {
    pub label: String,
    pub members: Vec<GroupMember>,
}

/// What a paste or sync did.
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
        if targets.is_empty() {
            return Err("no photo selected".to_owned());
        }
        let members = self
            .edit_catalog()?
            .apply_group(targets, |document| document.paste(transfer, verb))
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
        self.read_framings(&photos);
        self.history.record(LibraryStep::Settings(SettingsStep {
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
        self.read_framings(&photos);
        Ok(photos)
    }

    pub(super) fn redo_settings(&mut self, step: &SettingsStep) -> Result<Vec<PhotoId>, String> {
        let photos = self
            .edit_catalog()?
            .redo_group(&step.members)
            .map_err(|error| format!("could not save settings: {error}"))?;
        self.read_framings(&photos);
        Ok(photos)
    }

    pub(super) fn edit_catalog(&mut self) -> Result<&mut EditCatalog, String> {
        if self.edit_catalog.is_none() {
            let path = self
                .catalog_path
                .as_deref()
                .ok_or("develop settings are unavailable: no catalog location")?;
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
