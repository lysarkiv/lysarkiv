//! The dry-run relink plan (#227, step 4): where each missing photo of a
//! folder (or a Locate… selection) is under a folder the user picked, and
//! whether that file is the same photo.
//!
//! The plan reads the destination and never writes anything. It walks the
//! chosen folder once with [`list`] (one bulk call per directory), then
//! checks each candidate cheapest first: the size, the content fingerprint
//! (reused from the catalog when the file is catalogued with the same
//! identity) and the capture time. Checks run on a few threads, report
//! progress and can be cancelled. Applying the plan is
//! [`catalog_sqlite::Library::relink`].

use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use catalog_sqlite::{DestinationRow, FileIdentity, PhotoId, RelinkSubject, RelinkTarget};
use raw_loader::{InspectOptions, RawDecoder};

use crate::discover::fingerprint;
use crate::listing::{EntryKind, list};
use crate::service::photo_metadata;

/// Threads checking candidates. Each check is a few small reads, so a
/// handful hides a network share's latency without flooding it.
pub const PLAN_WORKERS: usize = 4;

/// Shared between the planning thread and whoever shows its progress.
#[derive(Debug, Default)]
pub struct PlanProgress {
    /// Files listed while walking the destination.
    pub listed: AtomicUsize,
    /// Subjects checked so far.
    pub checked: AtomicUsize,
    /// Set to stop planning; [`plan_relink`] then returns `Interrupted`.
    pub cancel: AtomicBool,
}

impl PlanProgress {
    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
}

/// How a missing photo's file was found.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Found {
    /// At the expected path: the chosen folder plus its relative path.
    InPlace,
    /// Elsewhere under the chosen folder, the only file of that name.
    ByName,
}

/// Why a candidate file is not relinked.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Mismatch {
    Size,
    Content,
    CaptureTime,
    /// More than one file of that name, and none at the expected path.
    Several,
    /// The file could not be read.
    Unreadable(String),
}

impl Mismatch {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Size => "size",
            Self::Content => "content",
            Self::CaptureTime => "capture time",
            Self::Several => "several matches",
            Self::Unreadable(_) => "unreadable",
        }
    }
}

/// A catalogued photo already at the found path (the destination was
/// scanned before the relink).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Duplicate {
    pub id: PhotoId,
    /// It carries work of its own: merging it would lose that work, so it
    /// is a conflict.
    pub has_work: bool,
}

/// A missing photo and the file it will point at.
#[derive(Clone, Debug, PartialEq)]
pub struct PlanItem {
    pub photo: PhotoId,
    pub file_name: String,
    pub path: PathBuf,
    pub identity: FileIdentity,
    /// The verified fingerprint, when one was read or reused.
    pub fingerprint: Option<String>,
    pub found: Found,
    pub duplicate: Option<Duplicate>,
}

impl PlanItem {
    pub fn is_conflict(&self) -> bool {
        self.duplicate
            .as_ref()
            .is_some_and(|duplicate| duplicate.has_work)
    }
}

/// What a relink would do. Nothing has changed yet.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RelinkPlan {
    pub destination: PathBuf,
    pub items: Vec<PlanItem>,
    /// Missing photos with no file of their name (file names).
    pub not_found: Vec<String>,
    /// File names and why their candidate was rejected.
    pub differs: Vec<(String, Mismatch)>,
    /// Files listed under the destination.
    pub listed: usize,
    pub elapsed: Duration,
}

impl RelinkPlan {
    pub fn in_place(&self) -> usize {
        self.items
            .iter()
            .filter(|item| item.found == Found::InPlace && !item.is_conflict())
            .count()
    }

    pub fn by_name(&self) -> usize {
        self.items
            .iter()
            .filter(|item| item.found == Found::ByName && !item.is_conflict())
            .count()
    }

    pub fn conflicts(&self) -> usize {
        self.items.iter().filter(|item| item.is_conflict()).count()
    }

    pub fn merges(&self, keep_older: bool) -> usize {
        self.items
            .iter()
            .filter(|item| item.duplicate.is_some() && (keep_older || !item.is_conflict()))
            .count()
    }

    /// The photos a relink would move: every match, plus conflicts when
    /// `keep_older` (their new rows' work is dropped for the older photo's).
    pub fn targets(&self, keep_older: bool) -> Vec<RelinkTarget> {
        self.items
            .iter()
            .filter(|item| keep_older || !item.is_conflict())
            .map(|item| RelinkTarget {
                id: item.photo.clone(),
                path: item.path.clone(),
                identity: item.identity.clone(),
                fingerprint: item.fingerprint.clone(),
                merge: item
                    .duplicate
                    .as_ref()
                    .map(|duplicate| duplicate.id.clone()),
            })
            .collect()
    }

    /// The folder to catalogue if it is not catalogued yet: the deepest
    /// folder holding every relinked file, never above the chosen one.
    pub fn catalogue_folder(&self) -> PathBuf {
        let mut parents = self.items.iter().filter_map(|item| item.path.parent());
        let Some(first) = parents.next() else {
            return self.destination.clone();
        };
        let mut common = first.to_path_buf();
        for parent in parents {
            while !parent.starts_with(&common) {
                if !common.pop() {
                    break;
                }
            }
        }
        if common.starts_with(&self.destination) {
            common
        } else {
            self.destination.clone()
        }
    }
}

/// A supported file under the destination.
struct Listed {
    path: PathBuf,
    identity: Option<FileIdentity>,
}

/// Plans relinking `subjects` (missing photos, relative to their missing
/// folder) to `destination`. `rows` are the catalogued photos under the
/// destination, by path ([`catalog_sqlite::Library::rows_under`]).
pub fn plan_relink(
    subjects: &[RelinkSubject],
    destination: &Path,
    rows: &HashMap<PathBuf, DestinationRow>,
    progress: &PlanProgress,
) -> io::Result<RelinkPlan> {
    let started = Instant::now();
    let files = walk(destination, progress)?;
    let mut by_path: HashMap<String, usize> = HashMap::with_capacity(files.len());
    let mut by_lower_path: HashMap<String, usize> = HashMap::with_capacity(files.len());
    let mut by_name: HashMap<String, Vec<usize>> = HashMap::with_capacity(files.len());
    for (index, file) in files.iter().enumerate() {
        let relative = relative_key(file.path.strip_prefix(destination).unwrap_or(&file.path));
        by_lower_path.insert(relative.to_lowercase(), index);
        by_path.insert(relative, index);
        if let Some(name) = file.path.file_name() {
            by_name.entry(name_key(name)).or_default().push(index);
        }
    }

    enum Pick {
        File(usize, Found),
        None,
        Several,
    }
    let mut claimed = HashSet::new();
    let mut picks: Vec<Pick> = subjects
        .iter()
        .map(|subject| {
            match by_path
                .get(&subject.relative_path())
                .or_else(|| by_lower_path.get(&subject.relative_path().to_lowercase()))
            {
                Some(&index) => {
                    claimed.insert(index);
                    Pick::File(index, Found::InPlace)
                }
                None => Pick::None,
            }
        })
        .collect();
    let mut wanted: HashMap<usize, usize> = HashMap::new();
    for (subject, pick) in subjects.iter().zip(picks.iter_mut()) {
        // A match on nothing but the name is too weak.
        if !matches!(pick, Pick::None)
            || (subject.byte_size.is_none() && subject.fingerprint.is_none())
        {
            continue;
        }
        let candidates: Vec<usize> = by_name
            .get(&subject.file_name.to_lowercase())
            .into_iter()
            .flatten()
            .copied()
            .filter(|index| !claimed.contains(index))
            .collect();
        *pick = match candidates.as_slice() {
            [] => Pick::None,
            [index] => {
                *wanted.entry(*index).or_default() += 1;
                Pick::File(*index, Found::ByName)
            }
            _ => Pick::Several,
        };
    }
    // Two missing photos of one name wanting the same file: neither gets it.
    for pick in &mut picks {
        if let Pick::File(index, Found::ByName) = pick
            && wanted.get(index).copied().unwrap_or(0) > 1
        {
            *pick = Pick::Several;
        }
    }

    let mut plan = RelinkPlan {
        destination: destination.to_path_buf(),
        listed: files.len(),
        ..RelinkPlan::default()
    };
    let mut checks = Vec::new();
    for (subject, pick) in subjects.iter().zip(picks) {
        match pick {
            Pick::File(index, found) => checks.push((subject, index, found)),
            Pick::None => {
                plan.not_found.push(subject.file_name.clone());
                progress.checked.fetch_add(1, Ordering::Relaxed);
            }
            Pick::Several => {
                plan.differs
                    .push((subject.file_name.clone(), Mismatch::Several));
                progress.checked.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    let next = AtomicUsize::new(0);
    let results: Mutex<Vec<Option<Result<PlanItem, Mismatch>>>> =
        Mutex::new(vec![None; checks.len()]);
    let workers = PLAN_WORKERS.min(checks.len()).max(1);
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                let decoder = RawDecoder;
                loop {
                    if progress.cancelled() {
                        break;
                    }
                    let at = next.fetch_add(1, Ordering::Relaxed);
                    let Some(&(subject, index, found)) = checks.get(at) else {
                        break;
                    };
                    let file = &files[index];
                    let result = check(&decoder, subject, file, found, rows.get(&file.path));
                    results.lock().expect("plan results")[at] = Some(result);
                    progress.checked.fetch_add(1, Ordering::Relaxed);
                }
            });
        }
    });
    if progress.cancelled() {
        return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
    }
    for ((subject, _, _), result) in checks
        .iter()
        .zip(results.into_inner().expect("plan results"))
    {
        match result {
            Some(Ok(item)) => plan.items.push(item),
            Some(Err(mismatch)) => plan.differs.push((subject.file_name.clone(), mismatch)),
            None => {}
        }
    }
    plan.not_found.sort();
    plan.differs.sort_by(|a, b| a.0.cmp(&b.0));
    plan.elapsed = started.elapsed();
    Ok(plan)
}

/// Checks one candidate, cheapest first.
fn check(
    decoder: &RawDecoder,
    subject: &RelinkSubject,
    file: &Listed,
    found: Found,
    row: Option<&DestinationRow>,
) -> Result<PlanItem, Mismatch> {
    let identity = match &file.identity {
        Some(identity) => identity.clone(),
        None => std::fs::metadata(&file.path)
            .map(|metadata| crate::discover::file_identity(&metadata))
            .map_err(|error| Mismatch::Unreadable(error.to_string()))?,
    };
    if subject
        .byte_size
        .is_some_and(|size| size != identity.byte_size)
    {
        return Err(Mismatch::Size);
    }
    let known = row.filter(|row| row.identity.as_ref() == Some(&identity));
    let fingerprint = match (
        &subject.fingerprint,
        known.and_then(|row| row.fingerprint.clone()),
    ) {
        (None, reused) => reused,
        (Some(_), Some(reused)) => Some(reused),
        (Some(_), None) => {
            Some(fingerprint(&file.path).map_err(|error| Mismatch::Unreadable(error.to_string()))?)
        }
    };
    if let (Some(expected), Some(actual)) = (&subject.fingerprint, &fingerprint)
        && expected != actual
    {
        return Err(Mismatch::Content);
    }
    if let Some(expected) = &subject.capture_time {
        let actual = match known.and_then(|row| row.capture_time.clone()) {
            Some(time) => Some(time),
            None => decoder
                .inspect(
                    &file.path,
                    InspectOptions {
                        embedded_preview: false,
                    },
                )
                .ok()
                .and_then(|inspection| photo_metadata(inspection.capture).capture_time),
        };
        if actual.is_some_and(|actual| &actual != expected) {
            return Err(Mismatch::CaptureTime);
        }
    }
    Ok(PlanItem {
        photo: subject.id.clone(),
        file_name: subject.file_name.clone(),
        path: file.path.clone(),
        identity,
        fingerprint,
        found,
        duplicate: row.map(|row| Duplicate {
            id: row.id.clone(),
            has_work: row.has_work,
        }),
    })
}

/// Every supported file under `root`, hidden entries and links left out.
fn walk(root: &Path, progress: &PlanProgress) -> io::Result<Vec<Listed>> {
    let mut files = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    let mut first = true;
    while let Some(directory) = pending.pop() {
        if progress.cancelled() {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
        }
        let entries = match list(&directory) {
            Ok((entries, _)) => entries,
            // The chosen folder itself must be readable; a subfolder that
            // is not is skipped (its photos are then not found).
            Err(error) if first => return Err(error),
            Err(_) => continue,
        };
        first = false;
        for entry in entries {
            let path = directory.join(&entry.name);
            match entry.kind {
                EntryKind::Directory => pending.push(path),
                EntryKind::Photo(identity) => {
                    files.push(Listed {
                        path,
                        identity: identity.ok(),
                    });
                    progress.listed.fetch_add(1, Ordering::Relaxed);
                }
            }
        }
    }
    Ok(files)
}

/// A relative path as `RelinkSubject::relative_path` spells it.
fn relative_key(relative: &Path) -> String {
    relative
        .components()
        .map(|component| component.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

fn name_key(name: &OsStr) -> String {
    name.to_string_lossy().to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_catalogue_folder_is_the_deepest_one_holding_every_file() {
        let item = |path: &str| PlanItem {
            photo: PhotoId::from_catalog("p"),
            file_name: String::new(),
            path: PathBuf::from(path),
            identity: FileIdentity {
                byte_size: 0,
                modified_ns: 0,
                change_token: String::new(),
            },
            fingerprint: None,
            found: Found::InPlace,
            duplicate: None,
        };
        let mut plan = RelinkPlan {
            destination: PathBuf::from("/nas"),
            items: vec![
                item("/nas/2024/Rome/a.raf"),
                item("/nas/2024/Rome/Day 2/b.raf"),
            ],
            ..RelinkPlan::default()
        };
        assert_eq!(plan.catalogue_folder(), Path::new("/nas/2024/Rome"));
        plan.items.push(item("/nas/2023/c.raf"));
        assert_eq!(plan.catalogue_folder(), Path::new("/nas"));
        plan.items.clear();
        assert_eq!(plan.catalogue_folder(), Path::new("/nas"));
    }
}
