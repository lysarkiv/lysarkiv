use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use catalog_sqlite::PhotoId;
use library_index::{
    HoldingJournal, Mount, Trashed, held_path, is_held, mount_of, original_path,
    prune_holding_parents, put_back, share_key,
};
use serde::{Deserialize, Serialize};

use super::{LibraryController, Moved, MovedPhoto, Target, Work, count_label, group_digits};

pub(super) struct HoldingBatch {
    ids: HashMap<PathBuf, PhotoId>,
    state: Mutex<(catalog_sqlite::Library, HashMap<PhotoId, HeldFiles>)>,
}

impl HoldingBatch {
    pub(super) fn open(path: &Path, targets: &[Target]) -> Result<Self, String> {
        let catalog = catalog_sqlite::Library::open(path).map_err(|error| error.to_string())?;
        let pending: HashSet<_> = catalog
            .pending_holding()
            .map_err(|error| error.to_string())?
            .into_iter()
            .map(|(id, _)| id)
            .collect();
        if targets.iter().any(|target| pending.contains(&target.id)) {
            return Err(
                "recover the interrupted move in Deleted Photos before trying again".to_owned(),
            );
        }
        Ok(Self {
            ids: targets
                .iter()
                .map(|target| (target.path.clone(), target.id.clone()))
                .collect(),
            state: Mutex::new((catalog, HashMap::new())),
        })
    }
}

impl HoldingJournal for HoldingBatch {
    fn before_move(&self, mount: &Mount, original: &Path, file: Trashed) -> io::Result<()> {
        let id = self
            .ids
            .get(original)
            .ok_or_else(|| io::Error::other("photo not in the move"))?;
        let (catalog, records) = &mut *self
            .state
            .lock()
            .map_err(|_| io::Error::other("holding journal stopped unexpectedly"))?;
        let previous = records.get(id);
        let mut held = previous.cloned().unwrap_or_else(|| HeldFiles {
            share: share_key(mount),
            last_mount: mount.path.clone(),
            original: None,
            files: Vec::new(),
        });
        if held.last_mount != mount.path || held.share != share_key(mount) {
            return Err(io::Error::other(
                "the photo's files are on different shares",
            ));
        }
        if mount.path.join(&file.original) == original {
            held.original = Some(file.trashed.clone());
        }
        held.files.push(file);
        catalog
            .record_holding_intent(
                id,
                &held.encode().map_err(io::Error::other)?,
                previous.is_none(),
            )
            .map_err(io::Error::other)?;
        records.insert(id.clone(), held);
        Ok(())
    }
}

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
    /// Problems from the recovery that ran as the review opened.
    pub notes: Vec<String>,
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
        let notes = match &self.dialog {
            Some(Sheet::Review) => self.notes.clone(),
            _ => Vec::new(),
        };
        let mut shares = BTreeMap::<&str, Vec<&Entry>>::new();
        let entries = if let Some(Sheet::Confirm(entries)) = &self.dialog {
            entries
        } else {
            &self.entries
        };
        for entry in entries {
            shares.entry(&entry.held.share).or_default().push(entry);
        }
        let lines = shares.values().map(|entries| {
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
        });
        notes.into_iter().chain(lines).collect()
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
    /// Rolls back interrupted moves on connected shares. With `review`, the
    /// Deleted Photos review opens when it finishes.
    pub(in super::super) fn recover_holding(&mut self, review: bool) -> Result<bool, String> {
        let Ok(catalog) = &self.catalog else {
            return Ok(false);
        };
        let pending = catalog
            .pending_holding()
            .map_err(|error| error.to_string())?;
        if pending.is_empty() {
            return Ok(false);
        }
        let mounts = self.deletion_mounts()?;
        let entries = pending
            .into_iter()
            .map(|(id, files)| {
                serde_json::from_str::<HeldFiles>(&files)
                    .map(|held| Entry { id, held })
                    .map_err(|error| format!("could not read interrupted move: {error}"))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let entries: Vec<_> = entries
            .into_iter()
            .filter(|entry| entry.held.mount(&mounts).is_ok())
            .collect();
        if entries.is_empty() {
            return Ok(false);
        }
        let path = self
            .catalog_path()
            .ok_or("no catalog location")?
            .to_path_buf();
        self.spawn_job(
            Work::Holding,
            HashSet::new(),
            totals(&entries).0,
            "Putting back files from interrupted moves…".to_owned(),
            move |_| Moved::Holding(rollback_pending(&path, entries, &mounts, review)),
        )?;
        Ok(true)
    }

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
                self.removing.holding.notes.clear();
                match self.recover_holding(true) {
                    Ok(true) => return Ok("Putting back files from interrupted moves…".to_owned()),
                    Ok(false) => {}
                    Err(error) => self.removing.holding.notes.push(error),
                }
                self.refresh_held_photos();
                self.removing.holding.dialog = Some(Sheet::Review);
            }
            (Some("cancel"), Some(_)) => {
                holding.dialog = None;
                holding.notes.clear();
            }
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
            review,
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
        if review {
            self.removing.holding.notes = report;
            self.removing.holding.dialog = Some(Sheet::Review);
            self.update_ui();
        } else if !report.is_empty() {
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
            // Keep the original and snapshot recoverable if catalog restoration
            // failed, even when the files already went back.
            let catalog_restored = catalog
                .photo(&entry.id)
                .map_err(|error| error.to_string())?
                .is_some();
            let successful: HashSet<_> = photo
                .files
                .iter()
                .filter(|file| !failures.contains(file.original.as_path()))
                .filter_map(|file| file.trashed.strip_prefix(&entry.held.last_mount).ok())
                .filter(|path| catalog_restored || Some(*path) != entry.held.original.as_deref())
                .collect();
            let remaining = entry.held.remaining(&successful);
            let data = (!remaining.files.is_empty())
                .then(|| remaining.encode())
                .transpose()?;
            catalog
                .finish_held_photo(&entry.id, data.as_deref(), false, false)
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
    /// Open the Deleted Photos review afterwards, with `report` as notes.
    review: bool,
}

fn share_paths(
    held: &HeldFiles,
    mounts: &[Mount],
    mount: &Mount,
    file: &Trashed,
) -> io::Result<Trashed> {
    let file = held.paths(&mount.path, file)?;
    if [&file.original, &file.trashed]
        .into_iter()
        .any(|path| mount_of(mounts, path).is_none_or(|actual| actual.key() != mount.key()))
    {
        return Err(io::Error::other(
            "a different volume is mounted at this path",
        ));
    }
    Ok(file)
}

fn rollback_pending(
    catalog_path: &Path,
    entries: Vec<Entry>,
    mounts: &[Mount],
    review: bool,
) -> Result<HoldingRun, String> {
    match resolve_pending(catalog_path, entries, mounts, review) {
        // The review still opens; the problem shows at its top.
        Err(error) if review => Ok(HoldingRun {
            status: error.clone(),
            report: vec![error],
            restored: true,
            review,
        }),
        result => result,
    }
}

fn resolve_pending(
    catalog_path: &Path,
    entries: Vec<Entry>,
    mounts: &[Mount],
    review: bool,
) -> Result<HoldingRun, String> {
    let mut catalog =
        catalog_sqlite::Library::open(catalog_path).map_err(|error| error.to_string())?;
    let mut report = Vec::new();
    let mut recovered = 0;
    let mut kept = 0;
    for Entry { id, held } in entries {
        let mount = held.mount(mounts)?;
        let mut done = HashSet::new();
        let mut prunable = Vec::new();
        for file in &held.files {
            let outcome = share_paths(&held, mounts, mount, file).and_then(|paths| {
                match fs::symlink_metadata(&paths.trashed) {
                    // Missing from the holding folder: it never moved, or it
                    // is already back. Nothing is left to recover.
                    Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
                    Err(error) => Err(error),
                    Ok(_) if still_in_place(&paths)? => clear_partial_move(&paths),
                    Ok(_) => put_back(&paths).map(|()| None),
                }
                .map(|note| (paths.trashed, note))
            });
            match outcome {
                Ok((path, note)) => {
                    if let Some(note) = note {
                        report.push(format!(
                            "{}: {note}",
                            mount.path.join(&file.original).display()
                        ));
                    }
                    done.insert(file.trashed.as_path());
                    prunable.push(path);
                }
                Err(error) => report.push(format!(
                    "{}: {error}; kept in Deleted Photos",
                    mount.path.join(&file.original).display()
                )),
            }
        }
        let stuck = held.remaining(&done);
        let data = if stuck.files.is_empty() {
            None
        } else {
            let mut merged = stuck.clone();
            if let Some((_, older)) = catalog
                .held_photos()
                .map_err(|error| error.to_string())?
                .into_iter()
                .find(|(older, _)| older == &id)
            {
                let older: HeldFiles = serde_json::from_str(&older)
                    .map_err(|error| format!("could not read holding record: {error}"))?;
                merged.files.extend(older.files);
                merged.original = merged.original.or(older.original);
            }
            Some(merged.encode()?)
        };
        catalog
            .resolve_holding_intent(&id, data.as_deref(), stuck.original.is_some())
            .map_err(|error| format!("could not update holding records: {error}"))?;
        if stuck.files.is_empty() {
            recovered += 1;
        } else {
            kept += 1;
        }
        for path in prunable {
            prune_holding_parents(&mount.path, &path);
        }
    }
    let mut status = format!(
        "Recovered {} from interrupted moves",
        count_label(recovered, "photo")
    );
    if kept > 0 {
        status.push_str(&format!(
            "; {} kept in Deleted Photos",
            count_label(kept, "photo")
        ));
    }
    Ok(HoldingRun {
        status,
        report,
        restored: true,
        review,
    })
}

/// Whether the recorded file is still at its original path, so the
/// interrupted move never took it away.
fn still_in_place(paths: &Trashed) -> io::Result<bool> {
    let Some(stamp) = &paths.stamp else {
        return Ok(false);
    };
    match stamp.matches_on_share(&paths.original) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        result => result,
    }
}

/// Removes what an interrupted move left in the holding folder while the
/// original stayed put: a second hard link to the original, or the empty
/// file that reserved the name. Anything else there is left alone.
fn clear_partial_move(paths: &Trashed) -> io::Result<Option<&'static str>> {
    let original = fs::symlink_metadata(&paths.original)?;
    let held = fs::symlink_metadata(&paths.trashed)?;
    let same_inode = file_id(&held).is_some() && file_id(&held) == file_id(&original);
    let reservation = held.is_file()
        && held.len() == 0
        && paths.stamp.as_ref().is_some_and(|stamp| stamp.bytes() > 0);
    if !held.is_file() || !(same_inode || reservation) {
        return Ok(Some(
            "the file never moved; something else in the holding folder was left alone",
        ));
    }
    // Look again right before removing, so only that same entry goes.
    let now = fs::symlink_metadata(&paths.trashed)?;
    if file_id(&now) != file_id(&held) || now.len() != held.len() {
        return Ok(Some(
            "the file never moved; the holding folder changed, so it was left alone",
        ));
    }
    fs::remove_file(&paths.trashed)?;
    Ok(None)
}

fn file_id(metadata: &fs::Metadata) -> Option<(u64, u64)> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Some((metadata.dev(), metadata.ino()))
    }
    #[cfg(not(unix))]
    {
        let _ = metadata;
        None
    }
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
        let mut original_restored = false;
        for file in &held.files {
            let outcome = share_paths(&held, mounts, mount, file).and_then(|paths| {
                let disposition = if restore {
                    put_back(&paths)?;
                    Disposition::PutBack
                } else {
                    empty_file(&paths)?
                };
                Ok((paths.trashed, disposition))
            });
            match outcome {
                Ok((path, disposition)) => {
                    original_restored |= disposition == Disposition::PutBack
                        && held.original.as_ref() == Some(&file.trashed);
                    if !restore && disposition != Disposition::Deleted {
                        let note = if disposition == Disposition::PutBack {
                            "the file was already back; not deleted"
                        } else {
                            "the held file was already gone"
                        };
                        report.push(format!(
                            "{}: {note}",
                            mount.path.join(&file.original).display()
                        ));
                    }
                    successful.insert(file.trashed.as_path());
                    files_done += 1;
                    prunable.push(path);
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
        let result = catalog
            .finish_held_photo(
                &id,
                data.as_deref(),
                original_restored,
                original_done && !original_restored,
            )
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
                    .map(|file| format!("{file}: could not restore the catalog entry")),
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
        review: false,
    })
}

#[derive(PartialEq, Eq)]
enum Disposition {
    Deleted,
    Gone,
    PutBack,
}

fn empty_file(file: &Trashed) -> io::Result<Disposition> {
    let stamp = file
        .stamp
        .as_ref()
        .ok_or_else(|| io::Error::other("its identity was not recorded"))?;
    let deleted = match stamp.matches_on_share(&file.trashed) {
        Ok(true) => fs::remove_file(&file.trashed),
        Ok(false) => {
            return Err(io::Error::other(
                "the held file changed; it was not deleted",
            ));
        }
        Err(error) => Err(error),
    };
    match deleted {
        Ok(()) => Ok(Disposition::Deleted),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            match stamp.matches_on_share(&file.original) {
                Ok(true) => Ok(Disposition::PutBack),
                Ok(false) => Err(io::Error::other("another file is at the original path")),
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Disposition::Gone),
                Err(error) => Err(error),
            }
        }
        Err(error) => Err(error),
    }
}
