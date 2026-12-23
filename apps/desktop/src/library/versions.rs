//! Library actions on one exact look, and what undo needs to reverse them.

use catalog_sqlite::{
    DeletedVersion, Library, LibraryPhoto, NewVersion, PhotoId, Version, VersionId,
};

use super::{LibraryController, LibraryStep};

#[derive(Clone, Debug, PartialEq)]
pub(super) struct VersionStep {
    pub label: String,
    photo: PhotoId,
    action: Action,
}

#[derive(Clone, Debug, PartialEq)]
enum Action {
    New(NewVersion, Option<Box<DeletedVersion>>),
    Rename(VersionId, String, String),
    Current(VersionId, VersionId),
    Delete(Box<DeletedVersion>),
    /// Delete in an open stack (#320 step 3): several versions, maybe of
    /// several photos, in the order they were deleted.
    DeleteMany(Vec<DeletedVersion>),
}

impl VersionStep {
    /// The step for versions deleted together, in that order.
    pub(super) fn deleted(label: String, deleted: Vec<DeletedVersion>) -> Self {
        Self {
            label,
            photo: deleted
                .first()
                .map(|gone| gone.version.photo.clone())
                .unwrap_or_else(|| PhotoId::from_catalog("")),
            action: Action::DeleteMany(deleted),
        }
    }
}

impl LibraryController {
    pub fn set_version_settings(
        &mut self,
        version: &Version,
        settings: develop_settings::DevelopSettings,
        mosaic: Option<std::sync::Arc<raw_loader::MosaicSource>>,
    ) {
        // A commit scheduled during another Library action may run after
        // that action changed which version the grid is showing.
        match self.version(&version.id) {
            Ok(Some(version)) if version.current => {
                self.set_settings(&version.photo, settings, mosaic)
            }
            Ok(Some(version)) => {
                // An open stack's cell (#320 step 3) shows it.
                if self
                    .looks
                    .set_version_settings(&version.id, settings.clone())
                {
                    self.update_tiles();
                }
                if let Some(renderer) = &self.renderer {
                    match self.version_photo(&version.id) {
                        Ok(photo) => self.looks.render_version(
                            &photo,
                            &version.id,
                            &settings,
                            renderer,
                            super::DEVELOP_DEBOUNCE,
                            mosaic,
                        ),
                        Err(error) => eprintln!("library: {error}"),
                    }
                }
            }
            Ok(None) => {}
            Err(error) => eprintln!("library: {error}"),
        }
    }

    pub fn versions(&self, photo: &PhotoId) -> Result<Vec<Version>, String> {
        self.version_catalog()?
            .versions(photo)
            .map_err(|error| error.to_string())
    }

    pub fn version(&self, id: &VersionId) -> Result<Option<Version>, String> {
        self.version_catalog()?
            .version(id)
            .map_err(|error| error.to_string())
    }

    pub fn current_version(&self, photo: &PhotoId) -> Result<Version, String> {
        let id = self
            .version_catalog()?
            .current_version(photo)
            .map_err(|error| error.to_string())?;
        self.version(&id)?
            .ok_or_else(|| format!("version {id} is not in this archive"))
    }

    pub fn version_at_path(&self, path: &std::path::Path) -> Result<Option<Version>, String> {
        let catalog = self.version_catalog()?;
        let Some(photo) = catalog
            .photo_at_path(path)
            .map_err(|error| error.to_string())?
        else {
            return Ok(None);
        };
        self.current_version(&photo.id).map(Some)
    }

    pub fn version_photo(&self, version: &VersionId) -> Result<LibraryPhoto, String> {
        self.version_catalog()?
            .version_photo(version)
            .map_err(|error| error.to_string())?
            .ok_or_else(|| format!("version {version} is not in this archive"))
    }

    pub fn new_version(
        &mut self,
        source: &VersionId,
        name: Option<&str>,
    ) -> Result<Version, String> {
        self.trash_idle()?;
        let created = self
            .edit_versions()?
            .create_version(source, name)
            .map_err(|error| error.to_string())?;
        let version = created.version.clone();
        self.version_step(&version, "New Version", Action::New(created, None));
        Ok(version)
    }

    pub fn rename_version(&mut self, version: &Version, name: &str) -> Result<(), String> {
        let old = self
            .edit_versions()?
            .rename_version(&version.id, name)
            .map_err(|error| error.to_string())?;
        let renamed = self
            .version(&version.id)?
            .ok_or("the renamed version disappeared")?;
        if old != renamed.name {
            self.version_step(
                version,
                "Rename Version",
                Action::Rename(version.id.clone(), old, renamed.name),
            );
        }
        Ok(())
    }

    pub fn make_version_current(&mut self, version: &Version) -> Result<(), String> {
        let old = self
            .edit_versions()?
            .make_current(&version.id)
            .map_err(|error| error.to_string())?;
        if old != version.id {
            self.version_step(
                version,
                "Make Current",
                Action::Current(old, version.id.clone()),
            );
        }
        Ok(())
    }

    pub fn delete_version(&mut self, id: &VersionId) -> Result<(), String> {
        let deleted = self
            .edit_versions()?
            .delete_version(id)
            .map_err(|error| error.to_string())?;
        self.purge_version_previews(&deleted);
        self.version_step(
            &deleted.version.clone(),
            "Delete Version",
            Action::Delete(Box::new(deleted)),
        );
        Ok(())
    }

    fn version_catalog(&self) -> Result<&Library, String> {
        self.catalog
            .as_ref()
            .map_err(|error| format!("versions are unavailable: {error}"))
    }

    pub(super) fn edit_versions(&mut self) -> Result<&mut Library, String> {
        self.commit_pending()?;
        self.trash_idle()?;
        self.catalog
            .as_mut()
            .map_err(|error| format!("versions are unavailable: {error}"))
    }

    fn version_step(&mut self, version: &Version, label: &str, action: Action) {
        self.record_step(LibraryStep::Versions(VersionStep {
            label: format!("{label} ({})", version.name),
            photo: version.photo.clone(),
            action,
        }));
        self.refresh_versions(&version.photo);
        self.update_ui();
    }

    pub(super) fn replay_versions(
        &mut self,
        step: &mut VersionStep,
        redo: bool,
    ) -> Result<PhotoId, String> {
        let catalog = self.edit_versions()?;
        let mut purge = None;
        let mut photos = vec![step.photo.clone()];
        match (&mut step.action, redo) {
            (Action::New(created, snapshot), false) => {
                let deleted = catalog
                    .undo_create_version(created)
                    .map_err(|error| error.to_string())?;
                purge = Some(deleted.previews.clone());
                *snapshot = Some(Box::new(deleted));
            }
            (Action::New(_, snapshot), true) => {
                catalog
                    .restore_version(
                        snapshot
                            .as_deref()
                            .ok_or("missing new version's undo snapshot")?,
                    )
                    .map_err(|error| error.to_string())?;
            }
            (Action::Rename(id, before, after), _) => {
                catalog
                    .rename_version(id, if redo { after } else { before })
                    .map_err(|error| error.to_string())?;
            }
            (Action::Current(before, after), _) => {
                catalog
                    .make_current(if redo { after } else { before })
                    .map_err(|error| error.to_string())?;
            }
            (Action::Delete(deleted), false) => {
                catalog
                    .restore_version(deleted)
                    .map_err(|error| error.to_string())?;
            }
            (Action::Delete(deleted), true) => {
                let removed = catalog
                    .delete_version(&deleted.version.id)
                    .map_err(|error| error.to_string())?;
                purge = Some(removed.previews.clone());
                **deleted = removed;
            }
            (Action::DeleteMany(deleted), false) => {
                for gone in deleted.iter().rev() {
                    catalog
                        .restore_version(gone)
                        .map_err(|error| error.to_string())?;
                }
            }
            (Action::DeleteMany(deleted), true) => {
                let mut previews = Vec::new();
                for gone in deleted.iter_mut() {
                    let removed = catalog
                        .delete_version(&gone.version.id)
                        .map_err(|error| error.to_string())?;
                    previews.extend(removed.previews.iter().cloned());
                    *gone = removed;
                }
                purge = Some(previews);
            }
        }
        if let Action::DeleteMany(deleted) = &step.action {
            for gone in deleted {
                if !photos.contains(&gone.version.photo) {
                    photos.push(gone.version.photo.clone());
                }
            }
        }
        if let Some(previews) = purge {
            self.purge_previews(&previews);
        }
        for photo in &photos {
            self.refresh_versions(photo);
        }
        Ok(step.photo.clone())
    }

    pub(super) fn purge_deleted_previews(&self, deleted: &DeletedVersion) {
        self.purge_previews(&deleted.previews);
    }

    fn purge_version_previews(&self, deleted: &DeletedVersion) {
        self.purge_previews(&deleted.previews);
    }

    fn purge_previews(&self, entries: &[catalog_sqlite::CacheEntry]) {
        let Some(offline) = &self.offline else { return };
        for entry in entries {
            if let Err(error) = std::fs::remove_file(offline.store().entry_path(entry))
                && error.kind() != std::io::ErrorKind::NotFound
            {
                eprintln!(
                    "library: could not remove {:?} {}: {error}",
                    entry.kind, entry.cache_key
                );
            }
        }
    }

    pub(super) fn refresh_versions(&mut self, photo: &PhotoId) {
        self.stacks.forget(photo);
        self.looks.forget_versions();
        if self.row_of.contains_key(photo) {
            match self
                .version_catalog()
                .and_then(|catalog| catalog.photo(photo).map_err(|error| error.to_string()))
            {
                Ok(Some(row)) => self.upsert(vec![row]),
                Ok(None) => {}
                Err(error) => eprintln!("library: could not refresh photo {photo}: {error}"),
            }
            self.looks.forget_shown(photo);
            self.settings_changed(std::slice::from_ref(photo));
            self.refilter();
        }
        self.collections_changed();
        if let Some(offline) = &self.offline {
            offline.poke();
        }
    }
}
