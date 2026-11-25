//! Lightroom's root folders as this catalog's volumes and catalogued folders
//! (#227 step 5).
//!
//! A root whose folder is not on disk is either *missing* (its volume is
//! connected, so the photos are gone or moved) or *not connected* (it is on
//! a volume that is not mounted). The photos of a root that is not
//! connected are imported as offline photos, with no file identity, under
//! that volume: the first scan after it mounts indexes them and keeps their
//! ids. The volume is found from the path: a catalog volume whose mount
//! path contains it, or else the `/Volumes/<name>` it names, which the
//! import creates as a volume of unknown kind. Lightroom records no volume
//! identifier with its roots (Thomas's catalog: `AgLibraryRootFolder` has
//! only paths and names, and the `AgLibrary_volumeInfo` entry of
//! `Adobe_variablesTable` only a name, sizes and an offline flag per mount
//! path), so the volume monitor binds the
//! identity when the volume first mounts.

use std::path::{Path, PathBuf};

use catalog_sqlite::{
    CatalogError, ImportRoot, Library, VOLUMES_DIR, Volume, VolumeId, VolumeKind, VolumeState,
};

/// The volume a root folder that is not on disk is on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RootVolume {
    /// The catalog's volume; `None` for a `/Volumes/<name>` the import will
    /// create.
    pub id: Option<VolumeId>,
    /// As the UI names it.
    pub name: String,
    pub mount: PathBuf,
    /// Whether it is mounted (then the root's folder is missing).
    pub connected: bool,
}

impl RootVolume {
    fn of(volume: &Volume) -> Self {
        Self {
            id: Some(volume.id),
            name: volume.display_name(),
            mount: volume.mount_path.clone(),
            connected: volume.state == VolumeState::Online,
        }
    }
}

/// The volume of `folder`, a root folder not found on disk: `pinned` when
/// the dry run pointed the root at a volume, otherwise the catalog volume
/// whose mount path contains it, otherwise the `/Volumes/<name>` it names
/// (connected when something is mounted there). `None` on the system
/// volume, which is always connected.
pub fn volume_of(
    folder: &Path,
    library: &Library,
    pinned: Option<VolumeId>,
) -> Result<Option<RootVolume>, CatalogError> {
    if let Some(id) = pinned {
        let volume = library.volume(id)?.ok_or(CatalogError::UnknownVolume(id))?;
        return Ok(Some(RootVolume::of(&volume)));
    }
    if let Some((id, _)) = library.locate(folder)?
        && let Some(volume) = library.volume(id)?
        && volume.kind != VolumeKind::System
    {
        return Ok(Some(RootVolume::of(&volume)));
    }
    let Some(name) = volumes_dir_name(folder) else {
        return Ok(None);
    };
    let mount = Path::new(VOLUMES_DIR).join(name);
    // Without the mount table, assume it is mounted: then the photos are
    // reported missing rather than imported under a volume that is there.
    let connected = library_index::mount_table()
        .map(|mounts| mounts.iter().any(|mounted| mounted.path == mount))
        .unwrap_or(true);
    Ok(Some(RootVolume {
        id: None,
        name: name.to_owned(),
        mount,
        connected,
    }))
}

/// The `<name>` of a path under `/Volumes/<name>`.
fn volumes_dir_name(path: &Path) -> Option<&str> {
    let mut components = path.strip_prefix(VOLUMES_DIR).ok()?.components();
    components.next()?.as_os_str().to_str()
}

/// Where root `recorded` (Lightroom's path) is on `volume` when the dry run
/// points it there: the same path below the volume for a `/Volumes/<name>`
/// root, otherwise a folder of the root's name at the volume's top.
pub fn path_on_volume(recorded: &Path, volume: &Volume) -> PathBuf {
    let below = volumes_dir_name(recorded)
        .and_then(|name| {
            recorded
                .strip_prefix(Path::new(VOLUMES_DIR).join(name))
                .ok()
        })
        .map(Path::to_path_buf)
        .unwrap_or_else(|| recorded.file_name().map(PathBuf::from).unwrap_or_default());
    volume.mount_path.join(below)
}

/// The volumes a root can be pointed at with Choose… besides a folder:
/// those that are not connected (a connected one is chosen as a folder).
pub fn offline_volumes(library: &Library) -> Result<Vec<Volume>, CatalogError> {
    Ok(library
        .volumes()?
        .into_iter()
        .filter(|volume| volume.kind != VolumeKind::System && volume.state != VolumeState::Online)
        .collect())
}

/// The root to record as a catalogued folder for `folder`.
pub(crate) fn import_root(folder: &Path, found: bool, pinned: Option<VolumeId>) -> ImportRoot {
    let path = if found {
        std::fs::canonicalize(folder).unwrap_or_else(|_| folder.to_path_buf())
    } else {
        folder.to_path_buf()
    };
    ImportRoot {
        path,
        volume: pinned,
        reachable: found,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_volumes_path_names_its_volume() {
        assert_eq!(
            volumes_dir_name(Path::new("/Volumes/Photos/2019/")),
            Some("Photos")
        );
        assert_eq!(
            volumes_dir_name(Path::new("/Volumes/Photos")),
            Some("Photos")
        );
        assert_eq!(volumes_dir_name(Path::new("/Volumes")), None);
        assert_eq!(volumes_dir_name(Path::new("/Users/someone/Pictures")), None);
    }
}
