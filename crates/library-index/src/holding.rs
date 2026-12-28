//! Same-share storage for Move to Trash when the system has no Trash.

use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

use crate::copy::place;
use crate::{Mount, Trash, mount_of};

pub const HOLDING_FOLDER: &str = ".lysarkiv-deleted";
const LEGACY_HOLDING_FOLDER: &str = ".pwl-deleted";

pub struct ShareTrash<'a> {
    trash: &'a dyn Trash,
    mounts: &'a [Mount],
    batch: String,
    journal: &'a dyn HoldingJournal,
}

pub trait HoldingJournal: Sync {
    fn before_move(&self, mount: &Mount, original: &Path, file: crate::Trashed) -> io::Result<()>;
}

impl<'a> ShareTrash<'a> {
    pub fn new(trash: &'a dyn Trash, mounts: &'a [Mount], journal: &'a dyn HoldingJournal) -> Self {
        Self {
            trash,
            mounts,
            batch: uuid::Uuid::new_v4().to_string(),
            journal,
        }
    }
}

impl Trash for ShareTrash<'_> {
    fn trash(&self, path: &Path) -> io::Result<PathBuf> {
        self.trash_companion(path, path)
    }

    fn trash_companion(&self, original: &Path, path: &Path) -> io::Result<PathBuf> {
        let mount = mount_of(self.mounts, path);
        if mount.is_some_and(Mount::known_read_only) {
            return Err(io::Error::new(
                io::ErrorKind::ReadOnlyFilesystem,
                "the volume is read-only",
            ));
        }
        match self.trash.trash(path) {
            Err(error) if error.kind() == io::ErrorKind::Unsupported => {
                let Some(mount) = mount.filter(|mount| mount.is_network()) else {
                    return Err(error);
                };
                self.hold(mount, original, path).map_err(|error| {
                    io::Error::other(format!(
                        "could not move to the share's holding folder: {error}"
                    ))
                })
            }
            result => result,
        }
    }
}

impl ShareTrash<'_> {
    fn hold(&self, mount: &Mount, original: &Path, path: &Path) -> io::Result<PathBuf> {
        let relative = path.strip_prefix(&mount.path).map_err(io::Error::other)?;
        original_path(&mount.path, relative)?;
        let target = Path::new(HOLDING_FOLDER).join(&self.batch).join(relative);
        if mount_of(self.mounts, &mount.path.join(&target))
            .is_none_or(|actual| actual.key() != mount.key())
        {
            return Err(io::Error::other(
                "a different volume is mounted inside the holding folder",
            ));
        }
        parents(&mount.path, &target, true)?;
        let target = mount.path.join(target);
        let file = crate::Trashed::record(path.to_path_buf(), path.to_path_buf());
        let stamp = file
            .stamp
            .ok_or_else(|| io::Error::other("could not read the file identity"))?;
        self.journal.before_move(
            mount,
            original,
            crate::Trashed {
                original: relative.to_path_buf(),
                trashed: target
                    .strip_prefix(&mount.path)
                    .map_err(io::Error::other)?
                    .to_path_buf(),
                stamp: Some(stamp.clone()),
            },
        )?;
        if !stamp.matches(path)? {
            return Err(io::Error::other("the file changed before the move"));
        }
        match place(path, &target) {
            Ok(()) => Ok(target),
            Err(error) => {
                prune_holding_parents(&mount.path, &target);
                Err(error)
            }
        }
    }
}

pub fn is_held(path: &Path) -> bool {
    path.components().any(is_holding_folder)
}

fn is_holding_folder(part: Component<'_>) -> bool {
    let name = part.as_os_str();
    name == HOLDING_FOLDER || name == LEGACY_HOLDING_FOLDER
}

pub fn share_key(mount: &Mount) -> String {
    use sha2::{Digest, Sha256};
    crate::share_url_from_mount(mount).unwrap_or_else(|| {
        let input = format!("{}\0{}", mount.fs_type, mount.source);
        format!(
            "mount:{}",
            crate::discover::hex(&Sha256::digest(input.as_bytes()))
        )
    })
}

fn inside(path: &Path) -> bool {
    !path.as_os_str().is_empty()
        && path
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
}

/// Reject symlinked parents; never follow a replacement holding directory
/// to a different location when restoring or emptying.
pub fn held_path(root: &Path, relative: &Path) -> io::Result<PathBuf> {
    if !inside(relative) || !relative.components().next().is_some_and(is_holding_folder) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "not a holding-folder file",
        ));
    }
    parents(root, relative, false)?;
    Ok(root.join(relative))
}

pub fn original_path(root: &Path, relative: &Path) -> io::Result<PathBuf> {
    if !inside(relative) || is_held(relative) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "not an original on this share",
        ));
    }
    parents(root, relative, false)?;
    Ok(root.join(relative))
}

fn parents(root: &Path, relative: &Path, create: bool) -> io::Result<()> {
    let mut directory = root.to_path_buf();
    for part in relative.parent().into_iter().flat_map(Path::components) {
        directory.push(part);
        if create
            && let Err(error) = fs::create_dir(&directory)
            && error.kind() != io::ErrorKind::AlreadyExists
        {
            return Err(error);
        }
        let metadata = match fs::symlink_metadata(&directory) {
            Err(error) if !create && error.kind() == io::ErrorKind::NotFound => return Ok(()),
            result => result?,
        };
        if !metadata.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::NotADirectory,
                format!("{} is not a directory", directory.display()),
            ));
        }
    }
    Ok(())
}

/// Removes only empty directories left by a put back or empty operation.
pub fn prune_holding_parents(root: &Path, file: &Path) {
    let Ok(relative) = file.strip_prefix(root) else {
        return;
    };
    let Some(folder) = relative
        .components()
        .next()
        .filter(|part| is_holding_folder(*part))
    else {
        return;
    };
    let holding = root.join(folder);
    for dir in file
        .ancestors()
        .skip(1)
        .take_while(|dir| dir.starts_with(&holding))
    {
        match fs::remove_dir(dir) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) if error.kind() == io::ErrorKind::DirectoryNotEmpty => break,
            Err(error) => {
                eprintln!(
                    "library: could not remove empty folder {}: {error}",
                    dir.display()
                );
                break;
            }
        }
    }
}
