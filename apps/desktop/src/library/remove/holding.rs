use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use catalog_sqlite::PhotoId;
use library_index::{
    Mount, Trashed, held_path, is_held, mount_of, original_path, prune_holding_parents, put_back,
    share_key,
};
use serde::{Deserialize, Serialize};

use super::{LibraryController, Moved, MovedPhoto, Work, count_label, group_digits};

#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
pub(super) struct HeldFiles {
    share: String,
    last_mount: PathBuf,
    original: Option<PathBuf>,
    files: Vec<Trashed>,
}

impl HeldFiles {
    pub fn recorded(photo: &MovedPhoto, mounts: &[Mount]) -> Result<Option<Self>, String> {
        if !photo.files.iter().any(|file| is_held(&file.trashed)) {
            return Ok(None);
        }
        let mount = mount_of(mounts, &photo.target.path)
            .filter(|mount| mount.is_network())
            .ok_or("the share could not be identified")?;
        let relative = |path: &Path| {
            path.strip_prefix(&mount.path)
                .map(Path::to_path_buf)
                .map_err(|_| format!("{} is not on the same share", path.display()))
        };
        let mut files = Vec::new();
        for file in photo.files.iter().filter(|file| is_held(&file.trashed)) {
            files.push(Trashed {
                original: relative(&file.original)?,
                trashed: relative(&file.trashed)?,
                stamp: file.stamp.clone(),
            });
        }
        Ok(Some(Self {
            share: share_key(mount),
            last_mount: mount.path.clone(),
            original: photo
                .files
                .first()
                .filter(|file| is_held(&file.trashed))
                .map(|file| relative(&file.trashed))
                .transpose()?,
            files,
        }))
    }

    pub fn include_remaining(&mut self, older: &Self) -> Result<(), String> {
        if self.share != older.share || older.original.is_some() {
            return Err(
                "the photo still has an older holding record; review Deleted Photos first"
                    .to_owned(),
            );
        }
        self.files.extend(older.files.iter().cloned());
        Ok(())
    }

    pub fn encode(&self) -> Result<String, String> {
        serde_json::to_string(self)
            .map_err(|error| format!("could not save holding record: {error}"))
    }

    fn mount<'a>(&self, mounts: &'a [Mount]) -> Result<&'a Mount, String> {
        let mut matching = mounts
            .iter()
            .filter(|mount| mount.is_network() && self.share == share_key(mount));
        let mount = matching.next().ok_or("the share is offline")?;
        if matching.next().is_some() {
            return Err("the same share is mounted more than once".to_owned());
        }
        if mount.read_only {
            return Err("the share is read-only".to_owned());
        }
        Ok(mount)
    }

    fn paths(&self, root: &Path, file: &Trashed) -> io::Result<Trashed> {
        Ok(Trashed {
            original: original_path(root, &file.original)?,
            trashed: held_path(root, &file.trashed)?,
            stamp: file.stamp.clone(),
        })
    }

    fn remaining(&self, successful: &HashSet<&Path>) -> Self {
        let mut remaining = self.clone();
        remaining
            .files
            .retain(|file| !successful.contains(file.trashed.as_path()));
        if self
            .original
            .as_deref()
            .is_some_and(|path| successful.contains(path))
        {
            remaining.original = None;
        }
        remaining
    }
}

#[derive(Clone)]
pub(super) struct Entry {
    pub id: PhotoId,
    pub held: HeldFiles,
}

#[derive(Default)]
pub(super) struct Holding {
    pub entries: Vec<Entry>,
    pub error: Option<String>,
    pub dialog: Option<Sheet>,
}

pub(super) enum Sheet {
    Review,
    Confirm(Vec<Entry>),
    Report(Vec<String>),
}

impl Holding {
    pub fn can_manage(&self, mounts: &[Mount]) -> bool {
        self.error.is_none()
            && self
                .entries
                .iter()
                .any(|entry| entry.held.mount(mounts).is_ok())
    }

    pub fn summary(&self) -> String {
        if self.error.is_some() {
            return "Deleted Photos: holding records unavailable".to_owned();
        }
        let (count, bytes) = totals(&self.entries);
        if count == 0 {
            String::new()
        } else {
            format!(
                "{} held on shares ({})",
                count_label(count, "deleted file"),
                size_label(bytes)
            )
        }
    }

    pub fn details(&self, mounts: &[Mount]) -> Vec<String> {
        match &self.dialog {
            Some(Sheet::Report(lines)) => return lines.clone(),
            None => return Vec::new(),
            _ => {}
        }
        if let Some(error) = &self.error {
            return vec![error.clone()];
        }
        let mut shares = BTreeMap::<&str, Vec<&Entry>>::new();
        let entries = if let Some(Sheet::Confirm(entries)) = &self.dialog {
            entries
        } else {
            &self.entries
        };
        for entry in entries {
            shares.entry(&entry.held.share).or_default().push(entry);
        }
        shares
            .values()
            .map(|entries| {
                let (count, bytes) = totals(entries.iter().copied());
                let held = &entries[0].held;
                let (mount, note) = match held.mount(mounts) {
                    Ok(mount) => (&mount.path, String::new()),
                    Err(error) => (&held.last_mount, format!(" — {error}")),
                };
                format!(
                    "{} — {} ({}){note}",
                    mount.display(),
                    count_label(count, "file"),
                    size_label(bytes)
                )
            })
            .collect()
    }
}

fn totals<'a>(entries: impl IntoIterator<Item = &'a Entry>) -> (usize, u64) {
    entries
        .into_iter()
        .flat_map(|entry| &entry.held.files)
        .fold((0, 0_u64), |(count, bytes), file| {
            (
                count + 1,
                bytes.saturating_add(file.stamp.as_ref().map_or(0, |stamp| stamp.bytes())),
            )
        })
}

fn size_label(bytes: u64) -> String {
    if bytes < 1024 {
        format!(
            "{} bytes",
            group_digits(usize::try_from(bytes).unwrap_or(usize::MAX))
        )
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KiB", bytes as f64 / 1024.0)
    } else if bytes < 1024 * 1024 * 1024 {
        format!("{:.1} MiB", bytes as f64 / (1024.0 * 1024.0))
    } else {
        format!("{:.1} GiB", bytes as f64 / (1024.0 * 1024.0 * 1024.0))
    }
}

impl LibraryController {
    pub(in super::super) fn refresh_held_photos(&mut self) {
        let entries = self
            .catalog
            .as_ref()
            .map_err(|error| error.clone())
            .and_then(|catalog| catalog.held_photos().map_err(|error| error.to_string()))
            .and_then(|rows| {
                rows.into_iter()
                    .map(|(id, data)| {
                        let held = serde_json::from_str(&data)
                            .map_err(|error| format!("could not read holding record: {error}"))?;
                        Ok(Entry { id, held })
                    })
                    .collect()
            });
        match entries {
            Ok(entries) => {
                self.removing.holding.entries = entries;
                self.removing.holding.error = None;
            }
            Err(error) => {
                eprintln!("library: {error}");
                self.removing.holding.error = Some(error);
            }
        }
    }

    pub fn deleted_photos(&mut self, answer: Option<&str>) -> Result<String, String> {
        self.trash_idle()?;
        let holding = &mut self.removing.holding;
        match (answer, &holding.dialog) {
            (None, _) => {
                self.removing.dialog = None;
                self.refresh_held_photos();
                self.removing.holding.dialog = Some(Sheet::Review);
            }
            (Some("cancel"), Some(_)) => holding.dialog = None,
            (Some("empty"), Some(Sheet::Review)) if holding.error.is_none() => {
                let entries = holding.entries.clone();
                let mounts = self.deletion_mounts()?;
                let entries = entries
                    .into_iter()
                    .filter(|entry| entry.held.mount(&mounts).is_ok())
                    .collect::<Vec<_>>();
                if entries.is_empty() {
                    return Err("no holding folder is on a connected, writable share".to_owned());
                }
                self.removing.holding.dialog = Some(Sheet::Confirm(entries));
            }
            (Some("back"), Some(Sheet::Confirm(_))) => holding.dialog = Some(Sheet::Review),
            (Some("confirm-empty"), Some(Sheet::Confirm(entries))) => {
                let entries = entries.clone();
                return self.start_holding(entries, false);
            }
            (Some("restore"), Some(Sheet::Review))
                if holding.error.is_none() && !holding.entries.is_empty() =>
            {
                let entries = holding.entries.clone();
                return self.start_holding(entries, true);
            }
            _ => return Err("that choice is not available in Deleted Photos".to_owned()),
        }
        self.update_ui();
        Ok(String::new())
    }

    fn start_holding(&mut self, entries: Vec<Entry>, restore: bool) -> Result<String, String> {
        let mounts = self.deletion_mounts()?;
        let path = self
            .catalog_path()
            .ok_or("no catalog location")?
            .to_path_buf();
        let count = totals(&entries).0;
        let status = if restore {
            "Putting back files held on shares…"
        } else {
            "Emptying Deleted Photos…"
        };
        self.removing.holding.dialog = None;
        self.spawn_job(
            Work::Holding,
            HashSet::new(),
            count,
            status.to_owned(),
            move |_| Moved::Holding(run_holding(&path, entries, &mounts, restore)),
        )
    }

    pub(super) fn finish_holding(&mut self, result: Result<HoldingRun, String>) -> String {
        self.refresh_held_photos();
        let HoldingRun {
            status,
            report,
            restored,
        } = match result {
            Ok(run) => run,
            Err(error) => {
                self.catalog_changed();
                return error;
            }
        };
        if restored {
            self.catalog_changed();
            self.previews_changed();
        }
        if !report.is_empty() {
            let mut details = vec![status.clone()];
            details.extend(report);
            self.removing.holding.dialog = Some(Sheet::Report(details));
        }
        status
    }

    pub(super) fn finish_holding_undo(
        &mut self,
        moved: &[MovedPhoto],
        problems: &[(PathBuf, io::Error)],
    ) -> Result<(), String> {
        if !moved
            .iter()
            .flat_map(|photo| &photo.files)
            .any(|file| is_held(&file.trashed))
        {
            return Ok(());
        }
        let failures: HashSet<_> = problems.iter().map(|(path, _)| path.as_path()).collect();
        let catalog = self
            .catalog
            .as_mut()
            .map_err(|error| format!("the Library is unavailable: {error}"))?;
        for photo in moved {
            let Some(entry) = self
                .removing
                .holding
                .entries
                .iter()
                .find(|entry| entry.id == photo.target.id)
            else {
                continue;
            };
            let successful: HashSet<_> = photo
                .files
                .iter()
                .filter(|file| !failures.contains(file.original.as_path()))
                .filter_map(|file| file.trashed.strip_prefix(&entry.held.last_mount).ok())
                .collect();
            let remaining = entry.held.remaining(&successful);
            let data = (!remaining.files.is_empty())
                .then(|| remaining.encode())
                .transpose()?;
            catalog
                .finish_held_photo(&entry.id, data.as_deref(), false)
                .map_err(|error| format!("could not update holding records: {error}"))?;
            for file in &entry.held.files {
                if successful.contains(file.trashed.as_path())
                    && let Ok(path) = held_path(&entry.held.last_mount, &file.trashed)
                {
                    prune_holding_parents(&entry.held.last_mount, &path);
                }
            }
        }
        self.refresh_held_photos();
        Ok(())
    }
}

pub(super) struct HoldingRun {
    status: String,
    report: Vec<String>,
    restored: bool,
}

fn run_holding(
    catalog_path: &Path,
    entries: Vec<Entry>,
    mounts: &[Mount],
    restore: bool,
) -> Result<HoldingRun, String> {
    let mut catalog = catalog_sqlite::Library::open(catalog_path)
        .map_err(|error| format!("could not open the catalog to check holding files: {error}"))?;
    let current: BTreeMap<_, HeldFiles> = catalog
        .held_photos()
        .map_err(|error| error.to_string())?
        .into_iter()
        .map(|(id, data)| serde_json::from_str(&data).map(|files| (id, files)))
        .collect::<Result<_, _>>()
        .map_err(|error| format!("could not read holding records: {error}"))?;
    let mut files_done = 0;
    let mut report = Vec::new();
    let mut restored = false;
    for Entry { id, held } in entries {
        if current.get(&id) != Some(&held) {
            report.push(format!(
                "{}: the holding record changed",
                held.last_mount.display()
            ));
            continue;
        }
        let mount = match held.mount(mounts) {
            Ok(mount) => mount,
            Err(error) => {
                report.push(format!("{}: {error}", held.last_mount.display()));
                continue;
            }
        };
        let mut successful = HashSet::new();
        let mut prunable = Vec::new();
        for file in &held.files {
            let outcome = if restore {
                held.paths(&mount.path, file).and_then(|file| {
                    // A nested mount must not turn a move into a change on another share.
                    if [&file.original, &file.trashed].into_iter().any(|path| {
                        mount_of(mounts, path).is_none_or(|actual| actual.key() != mount.key())
                    }) {
                        return Err(io::Error::other(
                            "a different volume is mounted at this path",
                        ));
                    }
                    put_back(&file)?;
                    Ok(file.trashed)
                })
            } else {
                empty_file(mounts, mount, file)
            };
            match outcome {
                Ok(path) => {
                    successful.insert(file.trashed.as_path());
                    files_done += 1;
                    prunable.push(path);
                }
                Err(error) if !restore && error.kind() == io::ErrorKind::NotFound => {
                    successful.insert(file.trashed.as_path());
                    report.push(format!(
                        "{}: the held file was already gone",
                        mount.path.join(&file.original).display()
                    ));
                }
                Err(error) => report.push(format!(
                    "{}: {error}",
                    mount.path.join(&file.original).display()
                )),
            }
        }
        let original_done = held
            .original
            .as_deref()
            .is_some_and(|path| successful.contains(path));
        let remaining = held.remaining(&successful);
        let data = (!remaining.files.is_empty())
            .then(|| remaining.encode())
            .transpose()?;
        if original_done && !restore {
            catalog
                .remove_photos_permanently(std::slice::from_ref(&id))
                .map_err(|error| {
                    format!("the file was deleted, but the catalog could not be updated: {error}")
                })?;
        }
        let result = catalog
            .finish_held_photo(&id, data.as_deref(), original_done && restore)
            .map_err(|error| format!("could not update holding records: {error}"))?;
        restored |= result.photos > 0;
        if result.conflicts.is_empty() {
            for path in prunable {
                prune_holding_parents(&mount.path, &path);
            }
        } else {
            report.extend(
                result
                    .conflicts
                    .into_iter()
                    .map(|file| format!("{file}: a photo is already catalogued there")),
            );
        }
    }
    let status = if restore {
        format!(
            "Put back {} from Deleted Photos",
            count_label(files_done, "file")
        )
    } else {
        format!(
            "Cleared {} from Deleted Photos",
            count_label(files_done, "file")
        )
    };
    Ok(HoldingRun {
        status,
        report,
        restored,
    })
}

fn empty_file(mounts: &[Mount], mount: &Mount, file: &Trashed) -> io::Result<PathBuf> {
    let path = held_path(&mount.path, &file.trashed)?;
    if mount_of(mounts, &path).is_none_or(|actual| actual.key() != mount.key()) {
        return Err(io::Error::other(
            "a different volume is mounted at this path",
        ));
    }
    let stamp = file
        .stamp
        .as_ref()
        .ok_or_else(|| io::Error::other("its identity was not recorded"))?;
    match stamp.matches(&path) {
        Ok(true) => {
            fs::remove_file(&path)?;
            Ok(path)
        }
        Ok(false) => Err(io::Error::other(
            "the held file changed; it was not deleted",
        )),
        Err(error) => Err(error),
    }
}
