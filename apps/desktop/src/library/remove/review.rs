use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use catalog_sqlite::{Availability, FileIdentity, LibraryPhoto, PhotoId, Volume, VolumeKind};
use library_index::{
    Mount, MountKey, PROBE_DEADLINE, PhotoFiles, Trash, file_identity, is_held, mount_of,
    photo_files, share_key, touch_volume,
};

#[derive(Clone)]
pub(super) struct CheckedFile {
    pub path: PathBuf,
    identity: FileIdentity,
}

impl CheckedFile {
    fn read(path: &Path) -> io::Result<Self> {
        let metadata = fs::symlink_metadata(path)?;
        if !metadata.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "not a regular file",
            ));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if metadata.nlink() > 1 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "shared by more than one name on disk",
                ));
            }
        }
        Ok(Self {
            path: path.to_path_buf(),
            identity: file_identity(&metadata),
        })
    }

    fn delete(&self) -> io::Result<()> {
        writable_parent(&self.path)?;
        if Self::read(&self.path)?.identity != self.identity {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "changed since review",
            ));
        }
        fs::remove_file(&self.path)
    }
}

fn writable_parent(path: &Path) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("no parent folder"))?;
    let metadata = fs::metadata(parent)?;
    if metadata.permissions().readonly() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "the folder is read-only",
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let parent = std::ffi::CString::new(parent.as_os_str().as_bytes())?;
        // SAFETY: parent is a NUL-terminated path.
        if unsafe { libc::access(parent.as_ptr(), libc::W_OK | libc::X_OK) } != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

pub(super) struct ReviewPhoto {
    pub id: PhotoId,
    pub path: PathBuf,
    pub hidden: bool,
    pub include: bool,
    pub share: bool,
    mount: Option<MountKey>,
    pub blocker: Option<String>,
    pub has_trash: Option<bool>,
    pub files: Vec<CheckedFile>,
    pub unapproved: Vec<(PathBuf, String)>,
}

impl ReviewPhoto {
    pub fn new(photo: &LibraryPhoto, hidden: bool, mount: Result<Option<&Mount>, String>) -> Self {
        let blocker = match photo.availability {
            Availability::Offline => Some("Offline".to_owned()),
            Availability::Missing => Some("File not found".to_owned()),
            Availability::Online if photo.version_count > 1 => {
                Some("Other versions share this original".to_owned())
            }
            Availability::Online
                if mount
                    .as_ref()
                    .is_ok_and(|mount| mount.is_some_and(Mount::known_read_only)) =>
            {
                Some("The volume is read-only".to_owned())
            }
            _ if is_held(&photo.path) => {
                Some("This file is already in a holding folder".to_owned())
            }
            _ => mount.as_ref().err().cloned(),
        };
        let mount = mount.ok().flatten();
        Self {
            id: photo.id.clone(),
            path: photo.path.clone(),
            hidden,
            include: true,
            share: mount.is_some_and(Mount::is_network),
            mount: mount.map(Mount::key),
            blocker,
            has_trash: None,
            files: Vec::new(),
            unapproved: Vec::new(),
        }
    }

    pub fn eligible(&self) -> bool {
        self.include && self.blocker.is_none() && !self.files.is_empty()
    }

    pub fn trashable(&self) -> bool {
        self.eligible() && (self.share || self.has_trash != Some(false))
    }
}

pub(super) fn photo_mount<'a>(
    photo: &LibraryPhoto,
    volume: Option<&Volume>,
    mounts: &'a [Mount],
) -> Result<Option<&'a Mount>, String> {
    let mount = mount_of(mounts, &photo.path);
    if let Some(volume) = volume
        && matches!(volume.kind, VolumeKind::Network | VolumeKind::External)
        && mount.is_none_or(|actual| {
            actual.path != volume.mount_path
                || (volume.kind == VolumeKind::Network
                    && (!actual.is_network()
                        || (volume.share_url.is_some() && !volume.answers_to(&share_key(actual)))))
        })
    {
        return Err("the volume in the archive is offline".to_owned());
    }
    Ok(mount)
}

pub(super) fn probe(mut rows: Vec<ReviewPhoto>, trash: &Arc<dyn Trash>) -> Vec<ReviewPhoto> {
    let mut remote = HashMap::<MountKey, Vec<(usize, ReviewPhoto)>>::new();
    for (index, row) in rows.iter_mut().enumerate() {
        if row.share
            && row.blocker.is_none()
            && let Some(key) = row.mount.clone()
        {
            remote
                .entry(key)
                .or_default()
                .push((index, row.clone_for_probe()));
        }
    }
    check_paths(rows.iter_mut().filter(|row| !row.share), trash.as_ref());
    for (key, group) in remote {
        let indices = group.iter().map(|(index, _)| *index).collect::<Vec<_>>();
        let trash = Arc::clone(trash);
        match touch_volume(&key, PROBE_DEADLINE, move || {
            let mut group = group;
            check_paths(group.iter_mut().map(|(_, row)| row), trash.as_ref());
            group
        }) {
            Some(group) => {
                for (index, row) in group {
                    rows[index] = row;
                }
            }
            None => {
                for index in indices {
                    rows[index].blocker = Some("The share is not responding".to_owned());
                }
            }
        }
    }
    rows
}

impl ReviewPhoto {
    pub fn clone_for_probe(&self) -> Self {
        Self {
            id: self.id.clone(),
            path: self.path.clone(),
            hidden: self.hidden,
            include: self.include,
            share: self.share,
            mount: self.mount.clone(),
            blocker: self.blocker.clone(),
            has_trash: None,
            files: Vec::new(),
            unapproved: Vec::new(),
        }
    }
}

fn check_paths<'a>(rows: impl IntoIterator<Item = &'a mut ReviewPhoto>, trash: &dyn Trash) {
    let mut rows = rows.into_iter().collect::<Vec<_>>();
    for row in &mut rows {
        if row.blocker.is_none() {
            match writable_parent(&row.path).and_then(|()| CheckedFile::read(&row.path)) {
                Ok(file) => {
                    row.has_trash = trash.has_trash(&row.path);
                    row.files.push(file);
                }
                Err(error) => row.blocker = Some(error.to_string()),
            }
        }
    }
    let originals: Vec<PathBuf> = rows
        .iter()
        .filter(|row| row.eligible())
        .map(|row| row.path.clone())
        .collect();
    let mut sets = photo_files(&originals).into_iter();
    for row in rows.iter_mut().filter(|row| row.eligible()) {
        let Some(set) = sets.next() else { break };
        for path in set.companions {
            match writable_parent(&path).and_then(|()| CheckedFile::read(&path)) {
                Ok(file) => row.files.push(file),
                Err(error) => row.unapproved.push((path, error.to_string())),
            }
        }
    }
}

/// Do not take a stem-only companion if another photo of that stem was
/// left out in review or could not be deleted.
fn can_take_companion(companion: &Path, original: &Path, staying: &HashSet<&Path>) -> bool {
    let full_name_sidecar =
        companion
            .file_name()
            .zip(original.file_name())
            .is_some_and(|(c, o)| {
                let c = c.to_string_lossy();
                let o = o.to_string_lossy();
                c.strip_prefix(o.as_ref())
                    .is_some_and(|rest| rest.starts_with('.'))
            });
    full_name_sidecar
        || !staying.iter().any(|path| {
            path.parent() == original.parent() && path.file_stem() == original.file_stem()
        })
}

pub(super) fn scope(rows: &[ReviewPhoto]) -> Vec<DeletePhoto> {
    let staying = rows
        .iter()
        .filter(|row| !row.eligible())
        .map(|row| row.path.as_path())
        .collect();
    rows.iter()
        .filter(|row| row.eligible())
        .map(|row| DeletePhoto {
            id: row.id.clone(),
            hidden: row.hidden,
            share: row.share,
            mount: row.mount.clone(),
            original: row.files[0].clone(),
            companions: row.files[1..]
                .iter()
                .filter(|file| can_take_companion(&file.path, &row.path, &staying))
                .cloned()
                .collect(),
        })
        .collect()
}

pub(super) struct DeletePhoto {
    pub id: PhotoId,
    pub hidden: bool,
    pub share: bool,
    mount: Option<MountKey>,
    pub original: CheckedFile,
    pub companions: Vec<CheckedFile>,
}

impl DeletePhoto {
    pub fn paths(&self) -> PhotoFiles {
        PhotoFiles {
            original: self.original.path.clone(),
            companions: self
                .companions
                .iter()
                .map(|file| file.path.clone())
                .collect(),
        }
    }
}

#[derive(Default)]
pub(super) struct Deletion {
    pub photos: Vec<PhotoId>,
    pub deleted: Vec<PathBuf>,
    pub skipped: Vec<(PathBuf, String)>,
}

pub(super) fn delete(
    photos: Vec<DeletePhoto>,
    catalog: &catalog_sqlite::Library,
    mounts: &[Mount],
) -> Deletion {
    let mut result = Deletion::default();
    for photo in &photos {
        let original = &photo.original;
        let problem = match catalog.photo(&photo.id) {
            Ok(Some(current)) if current.version_count > 1 => {
                Some("other versions share this original".to_owned())
            }
            Ok(Some(current))
                if current.path == original.path
                    && current.availability == Availability::Online =>
            {
                if mount_of(mounts, &original.path).is_some_and(Mount::known_read_only)
                    || mount_of(mounts, &original.path).map(Mount::key) != photo.mount
                {
                    Some("the share is offline or read-only".to_owned())
                } else {
                    original.delete().err().map(|error| error.to_string())
                }
            }
            Ok(_) => Some("the photo is no longer online at the reviewed path".to_owned()),
            Err(error) => Some(error.to_string()),
        };
        if let Some(problem) = problem {
            result.skipped.push((original.path.clone(), problem));
        } else {
            result.photos.push(photo.id.clone());
            result.deleted.push(original.path.clone());
        }
    }
    let deleted: HashSet<_> = result.photos.iter().collect();
    let staying = photos
        .iter()
        .filter(|photo| !deleted.contains(&photo.id))
        .map(|photo| photo.original.path.as_path())
        .collect();
    let gone: Vec<_> = photos
        .iter()
        .filter(|photo| deleted.contains(&photo.id))
        .map(|photo| photo.original.path.clone())
        .collect();
    let allowed: HashSet<PathBuf> = photo_files(&gone)
        .into_iter()
        .flat_map(|set| set.companions)
        .collect();
    for photo in &photos {
        for file in &photo.companions {
            let problem = if !deleted.contains(&photo.id) {
                Some("its original was not deleted".to_owned())
            } else if photo.original.path.symlink_metadata().is_ok()
                || !can_take_companion(&file.path, &photo.original.path, &staying)
                || !allowed.contains(&file.path)
            {
                Some("no longer a companion of this photo".to_owned())
            } else {
                file.delete().err().map(|error| error.to_string())
            };
            if let Some(problem) = problem {
                result.skipped.push((file.path.clone(), problem));
            } else {
                result.deleted.push(file.path.clone());
            }
        }
    }
    result
}
