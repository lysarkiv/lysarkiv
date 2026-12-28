//! FOLDERS (#227 step 2): the Archive sidebar's section of volumes and
//! their catalogued folders, the volume and folder sources, Include
//! Subfolders, adding a folder to the catalog and background synchronisation.
//!
//! The tree is built from the catalog alone (one grouped count query and
//! the catalogued folders), never from the file system, so a share that
//! does not answer cannot hold up the sidebar. It is cached and rebuilt
//! when scans register photos (at most once a second while a background
//! synchronisation runs), when volumes come and go and when folders are
//! added. Only the open levels become rows (`collections.rs` flattens the
//! sections), so a share with thousands of folders costs the rows on
//! screen.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use catalog_sqlite::ScanOutcome;
use catalog_sqlite::{
    CataloguedFolder, FolderCount, LibraryPhoto, OfflineMark, PhotoFilter, Volume, VolumeId,
    VolumeKind, VolumeState, compare_names, relative_within,
};
use library_index::{IndexEvent, SyncChange};
use serde_json::{Value, json};
use slint::ComponentHandle;

use super::collections::RowKey;
use super::{LibraryController, ScanStatus, Source, group_digits};
use crate::{CollectionState, LibraryState, SidebarRow};

/// While a background synchronisation registers photos, the tree's counts
/// are read again at most this often.
const RECOUNT_EVERY: Duration = Duration::from_secs(1);

/// A folder of the tree: a catalogued folder, a folder with photos below
/// one, or a folder between them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct FolderNode {
    pub volume: VolumeId,
    /// From the volume's mount path; `""` for its top.
    pub relative: String,
    pub name: String,
    /// Derived from the volume's mount path (no file-system call).
    pub path: PathBuf,
    /// The catalog's `folders` row, if it has one.
    pub folder_id: Option<i64>,
    /// Its photos and its subfolders'.
    pub photos: u64,
    /// Of them, those the last scan did not find.
    pub missing: u64,
    /// The folder itself was gone when it was last scanned.
    pub folder_missing: bool,
    /// A catalogued folder not inside another: the top level under its
    /// volume, open unless closed.
    pub root: bool,
    parent: Option<usize>,
    pub children: Vec<usize>,
}

/// A volume holding catalogued folders.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct VolumeNode {
    pub volume: Volume,
    pub photos: u64,
    pub missing: u64,
    pub roots: Vec<usize>,
}

/// FOLDERS' tree, by volume.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct FolderTree {
    pub volumes: Vec<VolumeNode>,
    pub nodes: Vec<FolderNode>,
    by_place: HashMap<(VolumeId, String), usize>,
    by_path: HashMap<PathBuf, usize>,
    by_id: HashMap<i64, usize>,
}

impl FolderTree {
    /// Builds the tree of `roots` (the catalogued folders) on `volumes`
    /// with `counts` (every `folders` row with its own photos). Volumes
    /// without a catalogued folder are left out; This Mac comes first, the
    /// others by name. Folders without photos anywhere below are left out,
    /// except catalogued ones.
    pub fn build(volumes: &[Volume], roots: &[CataloguedFolder], counts: &[FolderCount]) -> Self {
        let mut tree = Self::default();
        let mut outermost: HashMap<VolumeId, Vec<&CataloguedFolder>> = HashMap::new();
        let mut sorted: Vec<&CataloguedFolder> = roots.iter().collect();
        sorted.sort_by_key(|folder| folder.relative.len());
        for folder in sorted {
            let kept = outermost.entry(folder.root.volume).or_default();
            if !kept
                .iter()
                .any(|outer| relative_within(&folder.relative, &outer.relative))
            {
                kept.push(folder);
            }
        }
        let mut shown: Vec<&Volume> = volumes
            .iter()
            .filter(|volume| outermost.contains_key(&volume.id))
            .collect();
        shown.sort_by(|a, b| {
            (a.kind != VolumeKind::System)
                .cmp(&(b.kind != VolumeKind::System))
                .then_with(|| compare_names(&a.display_name(), &b.display_name()))
                .then(a.id.value().cmp(&b.id.value()))
        });
        for volume in shown {
            let mut node = VolumeNode {
                volume: volume.clone(),
                photos: 0,
                missing: 0,
                roots: Vec::new(),
            };
            for folder in &outermost[&volume.id] {
                let name = if folder.relative.is_empty() {
                    volume.display_name()
                } else {
                    last_component(&folder.relative).to_owned()
                };
                let index = tree.push(FolderNode {
                    volume: volume.id,
                    relative: folder.relative.clone(),
                    name,
                    path: folder.root.path.clone(),
                    folder_id: None,
                    photos: 0,
                    missing: 0,
                    folder_missing: false,
                    root: true,
                    parent: None,
                    children: Vec::new(),
                });
                node.roots.push(index);
            }
            tree.volumes.push(node);
        }
        for count in counts {
            let Some(roots) = outermost.get(&count.volume) else {
                continue;
            };
            let Some(root) = roots
                .iter()
                .find(|root| relative_within(&count.relative, &root.relative))
            else {
                continue;
            };
            let index = tree.ensure(count.volume, &count.relative, &root.relative);
            let node = &mut tree.nodes[index];
            node.photos += count.photos;
            node.missing += count.missing;
            node.folder_missing |= count.folder_missing;
            node.folder_id = Some(count.id);
            node.path.clone_from(&count.path);
            tree.by_id.insert(count.id, index);
        }
        // Children come after their parents, so one backward pass sums
        // every subtree.
        for index in (0..tree.nodes.len()).rev() {
            if let Some(parent) = tree.nodes[index].parent {
                let (photos, missing) = (tree.nodes[index].photos, tree.nodes[index].missing);
                tree.nodes[parent].photos += photos;
                tree.nodes[parent].missing += missing;
            }
        }
        let nodes = &tree.nodes;
        let mut children: Vec<Vec<usize>> = nodes
            .iter()
            .map(|node| {
                let mut kept: Vec<usize> = node
                    .children
                    .iter()
                    .copied()
                    .filter(|&child| nodes[child].photos > 0 || nodes[child].folder_missing)
                    .collect();
                kept.sort_by(|&a, &b| compare_names(&nodes[a].name, &nodes[b].name));
                kept
            })
            .collect();
        for (node, kept) in tree.nodes.iter_mut().zip(children.iter_mut()) {
            node.children = std::mem::take(kept);
        }
        for volume in &mut tree.volumes {
            volume
                .roots
                .sort_by(|&a, &b| compare_names(&tree.nodes[a].relative, &tree.nodes[b].relative));
            volume.photos = volume
                .roots
                .iter()
                .map(|&root| tree.nodes[root].photos)
                .sum();
            volume.missing = volume
                .roots
                .iter()
                .map(|&root| tree.nodes[root].missing)
                .sum();
        }
        tree.by_path = tree
            .nodes
            .iter()
            .enumerate()
            .map(|(index, node)| (node.path.clone(), index))
            .collect();
        tree
    }

    fn push(&mut self, node: FolderNode) -> usize {
        let index = self.nodes.len();
        self.by_place
            .insert((node.volume, node.relative.clone()), index);
        self.nodes.push(node);
        index
    }

    /// The node at `relative` (at or below the catalogued folder at
    /// `root`), with the folders between them.
    fn ensure(&mut self, volume: VolumeId, relative: &str, root: &str) -> usize {
        if let Some(&index) = self.by_place.get(&(volume, relative.to_owned())) {
            return index;
        }
        let parent_relative = relative.rsplit_once('/').map_or("", |(parent, _)| parent);
        let parent = if relative == root {
            None
        } else {
            Some(self.ensure(volume, parent_relative, root))
        };
        let name = last_component(relative).to_owned();
        let path = parent.map_or_else(PathBuf::new, |parent| self.nodes[parent].path.join(&name));
        let index = self.push(FolderNode {
            volume,
            relative: relative.to_owned(),
            name,
            path,
            folder_id: None,
            photos: 0,
            missing: 0,
            folder_missing: false,
            root: false,
            parent,
            children: Vec::new(),
        });
        if let Some(parent) = parent {
            self.nodes[parent].children.push(index);
        }
        index
    }

    pub fn volume(&self, id: VolumeId) -> Option<&VolumeNode> {
        self.volumes.iter().find(|node| node.volume.id == id)
    }

    pub fn node(&self, volume: VolumeId, relative: &str) -> Option<&FolderNode> {
        self.by_place
            .get(&(volume, relative.to_owned()))
            .map(|&index| &self.nodes[index])
    }

    pub fn node_at(&self, path: &Path) -> Option<&FolderNode> {
        self.by_path.get(path).map(|&index| &self.nodes[index])
    }

    pub fn node_by_id(&self, id: i64) -> Option<&FolderNode> {
        self.by_id.get(&id).map(|&index| &self.nodes[index])
    }

    /// The folders above `node`, outermost first.
    fn ancestors(&self, node: &FolderNode) -> Vec<&FolderNode> {
        let mut above = Vec::new();
        let mut parent = node.parent;
        while let Some(index) = parent {
            above.push(&self.nodes[index]);
            parent = self.nodes[index].parent;
        }
        above.reverse();
        above
    }
}

fn last_component(relative: &str) -> &str {
    relative.rsplit_once('/').map_or(relative, |(_, name)| name)
}

/// A row key's text must survive the layout file's comma-separated lists.
pub(super) fn escape_key(relative: &str) -> String {
    relative
        .replace('%', "%25")
        .replace(',', "%2C")
        .replace('\n', "%0A")
        .replace('\r', "%0D")
}

pub(super) fn unescape_key(text: &str) -> String {
    text.replace("%0D", "\r")
        .replace("%0A", "\n")
        .replace("%2C", ",")
        .replace("%25", "%")
}

/// Parses `volume.<id>` and `folder.<id>:<relative>`.
pub(super) fn parse_key(key: &str) -> Option<RowKey> {
    if let Some(id) = key.strip_prefix("volume.") {
        return Some(RowKey::Volume(VolumeId::from_catalog(id.parse().ok()?)));
    }
    let (volume, relative) = key.strip_prefix("folder.")?.split_once(':')?;
    Some(RowKey::Folder(
        VolumeId::from_catalog(volume.parse().ok()?),
        unescape_key(relative),
    ))
}

fn volume_kind(volume: &Volume) -> &'static str {
    match volume.kind {
        VolumeKind::System => "volume-system",
        VolumeKind::Internal | VolumeKind::External => "volume-disk",
        VolumeKind::Network => "volume-share",
        VolumeKind::Unknown => "volume-unknown",
    }
}

/// A sidebar row's `offline`: "pin", "exclude" or "".
pub(super) fn mark_name(mark: Option<OfflineMark>) -> &'static str {
    mark.map_or("", OfflineMark::as_str)
}

fn state_badge(state: VolumeState) -> &'static str {
    match state {
        VolumeState::Online => "",
        VolumeState::Offline => "offline",
        VolumeState::Unresponsive => "not responding",
        VolumeState::NoAccess => "no access",
    }
}

fn count_text(count: u64) -> String {
    group_digits(usize::try_from(count).unwrap_or(usize::MAX))
}

/// What a volume or folder row's action applies to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Place {
    Volume(VolumeId),
    Folder(VolumeId, String),
}

/// FOLDERS' state in the grid.
#[derive(Debug)]
pub(super) struct Folders {
    pub tree: FolderTree,
    /// The counts are out of date: read them again (`Some(true)`: now).
    stale: Option<bool>,
    read_at: Option<Instant>,
    /// Volumes a background synchronisation is walking or will walk.
    pub syncing: HashSet<VolumeId>,
    /// The folder each volume's synchronisation is walking.
    pub walking: HashMap<VolumeId, PathBuf>,
    /// Archive ▸ Include Subfolders, for the session.
    pub subfolders: bool,
    /// How long the last tree took to read and build.
    pub built_in: Duration,
    /// A spinner or a notice changed without the rows: publish at the
    /// next drain.
    pub dirty: bool,
    /// The status line's "Synchronising …", taken down when that volume's
    /// walks end.
    sync_notice: Option<(VolumeId, String)>,
    /// What each synchronised folder's walk last found left out by an Add
    /// import, so the status line says so once, not at every walk.
    left_out: HashMap<PathBuf, u64>,
}

impl Default for Folders {
    fn default() -> Self {
        Self {
            tree: FolderTree::default(),
            stale: None,
            read_at: None,
            syncing: HashSet::new(),
            walking: HashMap::new(),
            subfolders: true,
            built_in: Duration::ZERO,
            dirty: false,
            sync_notice: None,
            left_out: HashMap::new(),
        }
    }
}

impl LibraryController {
    /// Reads the catalogued folders and their counts and builds FOLDERS'
    /// tree.
    /// Reads FOLDERS' tree from the catalog. Returns whether it changed.
    pub(super) fn reload_folders(&mut self) -> bool {
        let started = Instant::now();
        let Ok(catalog) = &self.catalog else {
            return false;
        };
        let volumes = if self.volume_list.is_empty() {
            catalog.volumes()
        } else {
            Ok(self
                .volume_list
                .iter()
                .map(|status| status.volume.clone())
                .collect())
        };
        let read = volumes.and_then(|volumes| {
            Ok((
                volumes,
                catalog.catalogued_folders()?,
                catalog.folder_counts()?,
            ))
        });
        let changed = match read {
            Ok((volumes, roots, counts)) => {
                let tree = FolderTree::build(&volumes, &roots, &counts);
                let changed = tree != self.folders.tree;
                self.folders.tree = tree;
                changed
            }
            Err(error) => {
                eprintln!("library: could not read the folders: {error}");
                false
            }
        };
        self.folders.stale = None;
        self.folders.read_at = Some(Instant::now());
        self.folders.built_in = started.elapsed();
        changed
    }

    /// Marks the counts out of date; `now` reads them at the next drain,
    /// otherwise within [`RECOUNT_EVERY`].
    pub(super) fn folders_stale(&mut self, now: bool) {
        self.folders.stale = Some(self.folders.stale.unwrap_or(false) || now);
    }

    /// Reads the tree again if it is due. Returns whether it did.
    pub(super) fn refresh_folders_if_due(&mut self) -> bool {
        let due = match self.folders.stale {
            None => false,
            Some(true) => true,
            Some(false) => self
                .folders
                .read_at
                .is_none_or(|read| read.elapsed() >= RECOUNT_EVERY),
        };
        due && self.reload_folders()
    }

    /// FOLDERS' rows, open levels only, after its heading.
    pub(super) fn folder_rows(
        &self,
        current: Option<&RowKey>,
        is_open: &dyn Fn(&RowKey, bool) -> bool,
    ) -> Vec<(RowKey, SidebarRow)> {
        let tree = &self.folders.tree;
        let mut rows = Vec::new();
        let section = RowKey::Section("folders");
        let open = is_open(&section, true);
        rows.push((
            section.clone(),
            SidebarRow {
                kind: "section".into(),
                key: section.text().into(),
                name: "Folders".into(),
                expandable: true,
                expanded: open,
                addable: true,
                ..SidebarRow::default()
            },
        ));
        if !open {
            return rows;
        }
        let scanning = matches!(self.status, ScanStatus::Scanning)
            && matches!(self.source, Some(Source::Folder(_)));
        for volume in &tree.volumes {
            let id = volume.volume.id;
            let key = RowKey::Volume(id);
            let online = volume.volume.state == VolumeState::Online;
            let connectable = !online && volume.volume.share_url.is_some();
            let expanded = is_open(&key, true);
            rows.push((
                key.clone(),
                SidebarRow {
                    kind: volume_kind(&volume.volume).into(),
                    key: key.text().into(),
                    id: i32::try_from(id.value()).unwrap_or(0),
                    name: volume.volume.display_name().into(),
                    count: count_text(volume.photos).into(),
                    depth: 1,
                    expandable: !volume.roots.is_empty(),
                    expanded,
                    current: current == Some(&key),
                    badge: state_badge(volume.volume.state).into(),
                    hint: volume_hint(&volume.volume).into(),
                    dimmed: !online,
                    busy: self.folders.syncing.contains(&id)
                        || (scanning && self.root_volume == Some(id)),
                    online,
                    connectable,
                    offline: mark_name(self.place_mark(id, "")).into(),
                    offline_capable: volume.volume.kind.offline_capable(),
                    ..SidebarRow::default()
                },
            ));
            if !expanded {
                continue;
            }
            let mut stack: Vec<(usize, i32)> =
                volume.roots.iter().rev().map(|&root| (root, 2)).collect();
            while let Some((index, depth)) = stack.pop() {
                let node = &tree.nodes[index];
                let key = RowKey::Folder(id, node.relative.clone());
                let expandable = !node.children.is_empty();
                let expanded = expandable && is_open(&key, node.root);
                let badge = if node.folder_missing {
                    "missing folder".to_owned()
                } else if node.missing > 0 {
                    format!("{} missing", count_text(node.missing))
                } else {
                    String::new()
                };
                let hint = if node.root && node.relative.contains('/') {
                    node.relative.clone()
                } else {
                    String::new()
                };
                rows.push((
                    key.clone(),
                    SidebarRow {
                        kind: "folder".into(),
                        key: key.text().into(),
                        id: node
                            .folder_id
                            .and_then(|id| i32::try_from(id).ok())
                            .unwrap_or(0),
                        name: node.name.clone().into(),
                        count: count_text(node.photos).into(),
                        depth,
                        expandable,
                        expanded,
                        current: current == Some(&key),
                        badge: badge.into(),
                        hint: hint.into(),
                        dimmed: !online || node.folder_missing,
                        online: online && !node.folder_missing,
                        connectable,
                        offline: mark_name(self.place_mark(id, &node.relative)).into(),
                        offline_capable: volume.volume.kind.offline_capable(),
                        relinkable: node.folder_missing || node.missing > 0,
                        ..SidebarRow::default()
                    },
                ));
                if expanded {
                    stack.extend(node.children.iter().rev().map(|&child| (child, depth + 1)));
                }
            }
        }
        rows
    }

    /// The sidebar row of the current source, if it is a volume or folder.
    pub(super) fn current_place_key(&self) -> Option<RowKey> {
        match &self.source {
            Some(Source::Volume(id)) => Some(RowKey::Volume(*id)),
            Some(Source::Folder(path)) => self
                .folders
                .tree
                .node_at(path)
                .map(|node| RowKey::Folder(node.volume, node.relative.clone())),
            _ => None,
        }
    }

    /// Whether a level is open unless closed: volumes and catalogued
    /// folders are, like sections and sets; the folders below them and
    /// keywords (#228) are closed unless opened.
    pub(super) fn place_open_by_default(&self, key: &RowKey) -> bool {
        match key {
            RowKey::Keyword(_) => false,
            RowKey::Folder(volume, relative) => self
                .folders
                .tree
                .node(*volume, relative)
                .is_some_and(|node| node.root),
            _ => true,
        }
    }

    /// Whether `key` names a row FOLDERS has.
    pub(super) fn knows_place(&self, key: &RowKey) -> bool {
        match key {
            RowKey::Volume(id) => self.folders.tree.volume(*id).is_some(),
            RowKey::Folder(volume, relative) => self.folders.tree.node(*volume, relative).is_some(),
            _ => false,
        }
    }

    /// The source a volume or folder row shows.
    pub(super) fn place_source(&self, key: &RowKey) -> Option<Source> {
        match key {
            RowKey::Volume(id) => Some(Source::Volume(*id)),
            RowKey::Folder(volume, relative) => self
                .folders
                .tree
                .node(*volume, relative)
                .map(|node| Source::Folder(node.path.clone())),
            _ => None,
        }
    }

    /// The source the grid shows.
    pub fn source(&self) -> Option<&Source> {
        self.source.as_ref()
    }

    /// The source sidebar row `index` shows, if it is a volume or folder.
    pub fn row_source(&self, index: usize) -> Option<Source> {
        self.place_source(&self.sidebar_key(index)?)
    }

    /// The path of the folder with catalog id `id` (`ui.inspect`'s
    /// `folders[].id`).
    pub fn folder_path(&self, id: i64) -> Option<PathBuf> {
        self.folders
            .tree
            .node_by_id(id)
            .map(|node| node.path.clone())
    }

    /// The volume or folder sidebar row `index` names, if it names one.
    pub fn row_place(&self, index: usize) -> Option<Place> {
        match self.sidebar_key(index)? {
            RowKey::Volume(id) => Some(Place::Volume(id)),
            RowKey::Folder(volume, relative) => Some(Place::Folder(volume, relative)),
            _ => None,
        }
    }

    /// The volume and the path on it of `folder`, from the catalog and the
    /// tree only: a catalogued folder, a folder of the tree, or any path on
    /// a known volume.
    pub(super) fn place_of(&self, folder: &Path) -> Option<(VolumeId, String)> {
        if let Some(node) = self.folders.tree.node_at(folder) {
            return Some((node.volume, node.relative.clone()));
        }
        let catalog = self.catalog.as_ref().ok()?;
        if let Ok(Some(place)) = catalog.folder_at(folder) {
            return Some(place);
        }
        catalog.locate(folder).ok().flatten()
    }

    /// The photos of folder source `folder` the catalog already has, with
    /// or without its subfolders'. Reads no file.
    pub(super) fn catalog_folder_rows(&self, folder: &Path) -> Option<Vec<LibraryPhoto>> {
        let (volume, relative) = self.place_of(folder)?;
        let catalog = self.catalog.as_ref().ok()?;
        catalog
            .photos_in_folder(
                volume,
                &relative,
                self.folders.subfolders,
                &PhotoFilter::default(),
            )
            .map_err(|error| eprintln!("library: could not read {}: {error}", folder.display()))
            .ok()
    }

    /// Whether `folder` was added: a catalogued folder or one inside one
    /// (#399). A folder only holding catalogued folders, like Pictures
    /// above an added Pictures/2026, was not. From the catalog alone.
    pub(super) fn is_added_folder(&self, folder: &Path) -> bool {
        let (Some((volume, relative)), Ok(catalog)) = (self.place_of(folder), &self.catalog) else {
            return false;
        };
        catalog
            .root_holding(volume, &relative)
            .inspect_err(|error| {
                eprintln!("library: could not read the archive's folders: {error}")
            })
            .is_ok_and(|holding| holding.is_some())
    }

    /// The rest of opening a folder above the added ones (#399): its rows
    /// are the catalog's (`open_folder_as` read them) and nothing walks it,
    /// so nothing is added. The outermost catalogued folders below it are
    /// checked in the background, as a volume coming back is.
    pub(super) fn show_catalogued_below(&mut self, folder: &Path) {
        self.status = ScanStatus::Finished {
            outcome: ScanOutcome::Completed,
            message: None,
        };
        self.progress.walk_complete = true;
        let place = self.place_of(folder);
        self.root_volume = place.as_ref().map(|(volume, _)| *volume);
        let Some((volume, relative)) = place else {
            return;
        };
        let online = self
            .folders
            .tree
            .volume(volume)
            .is_some_and(|node| node.volume.state == VolumeState::Online);
        let (Some(index), Ok(catalog), true) = (&self.index, &self.catalog, online) else {
            return;
        };
        let below: Vec<CataloguedFolder> = catalog
            .catalogued_folders()
            .unwrap_or_default()
            .into_iter()
            .filter(|held| held.root.volume == volume && relative_within(&held.relative, &relative))
            .collect();
        let outermost = below.iter().filter(|held| {
            !below.iter().any(|other| {
                other.relative != held.relative && relative_within(&held.relative, &other.relative)
            })
        });
        let mut checking = false;
        for held in outermost {
            index.check_in_background(volume, Some(held.root.path.clone()));
            checking = true;
        }
        if checking {
            self.folders.syncing.insert(volume);
        }
    }

    /// Drops the photos of subfolders when a folder shows without them.
    pub(super) fn scoped(&self, mut photos: Vec<LibraryPhoto>) -> Vec<LibraryPhoto> {
        photos.retain(|photo| self.in_scope(&photo.path));
        photos
    }

    fn in_scope(&self, path: &Path) -> bool {
        match &self.source {
            Some(Source::Folder(folder)) if !self.folders.subfolders => {
                path.parent() == Some(folder.as_path())
            }
            _ => true,
        }
    }

    /// Whether a photo a background synchronisation registered belongs in
    /// the shown source.
    fn shows(&self, photo: &LibraryPhoto) -> bool {
        match &self.source {
            None => false,
            Some(Source::All) => true,
            Some(Source::Volume(volume)) => photo.volume == *volume,
            Some(Source::Folder(folder)) => {
                if self.folders.subfolders {
                    photo.path.starts_with(folder)
                } else {
                    photo.path.parent() == Some(folder.as_path())
                }
            }
            Some(Source::Collection(_) | Source::Keyword(_) | Source::Import(_)) => {
                self.row_of.contains_key(&photo.id)
            }
            Some(Source::Missing) => {
                photo.availability == catalog_sqlite::Availability::Missing
                    || self.row_of.contains_key(&photo.id)
            }
        }
    }

    /// The header's label for a volume or folder: "photo on nas ▸ 2024 ▸
    /// Rome".
    pub(super) fn place_label(&self, folder: &Path) -> Option<String> {
        let (volume, relative) = self.place_of(folder)?;
        let mut parts = vec![self.volume_name(volume)];
        // As FOLDERS shows it: from the catalogued folder down.
        let tree = &self.folders.tree;
        if let Some(node) = tree.node(volume, &relative) {
            parts.extend(
                tree.ancestors(node)
                    .into_iter()
                    .chain([node])
                    .filter(|node| !(node.root && node.relative.is_empty()))
                    .map(|node| node.name.clone()),
            );
            return Some(parts.join(" ▸ "));
        }
        let below = tree
            .volume(volume)
            .into_iter()
            .flat_map(|node| node.roots.iter().map(|&root| &tree.nodes[root]))
            .find(|root| relative_within(&relative, &root.relative))
            .map_or(relative.as_str(), |root| {
                let parent = root
                    .relative
                    .rsplit_once('/')
                    .map_or("", |(parent, _)| parent);
                relative[parent.len()..].trim_start_matches('/')
            });
        parts.extend(
            below
                .split('/')
                .filter(|part| !part.is_empty())
                .map(str::to_owned),
        );
        Some(parts.join(" ▸ "))
    }

    pub fn volume_name(&self, volume: VolumeId) -> String {
        if let Some(node) = self.folders.tree.volume(volume) {
            return node.volume.display_name();
        }
        self.volume_status(volume).map_or_else(
            || format!("volume {}", volume.value()),
            |status| status.volume.display_name(),
        )
    }

    /// The volume the current source is on.
    pub fn source_volume(&self) -> Option<VolumeId> {
        match &self.source {
            Some(Source::Volume(volume)) => Some(*volume),
            Some(Source::Folder(folder)) => self
                .root_volume
                .or_else(|| self.place_of(folder).map(|(volume, _)| volume)),
            _ => None,
        }
    }

    /// Archive ▸ Include Subfolders.
    pub fn include_subfolders(&self) -> bool {
        self.folders.subfolders
    }

    /// Turns Include Subfolders on or off for the session; a folder shown
    /// is read again from the catalog, without a scan.
    pub fn set_include_subfolders(&mut self, on: bool) {
        if self.folders.subfolders == on {
            return;
        }
        self.folders.subfolders = on;
        if let Some(Source::Folder(folder)) = self.source.clone()
            && !self.reload_folder_rows(&folder)
        {
            // The thumbnail checks of the photos that stay, as a new list
            // of rows has (#520): far ones are read from the catalog.
            let kept: Vec<catalog_sqlite::PhotoId> = self
                .rows
                .iter()
                .filter(|row| self.in_scope(&row.path))
                .map(|row| row.id.clone())
                .collect();
            let checks: Vec<_> = self
                .photos_of(&kept)
                .iter()
                .filter_map(|photo| library_index::ThumbnailRequest::of(photo))
                .collect();
            let mut rows = std::mem::take(&mut self.rows);
            rows.retain(|row| self.in_scope(&row.path));
            let index = std::mem::take(&mut self.metadata.index);
            self.replace_rows_indexed(rows, index);
            self.check_thumbnails(checks);
            self.refilter();
            self.set_scroll(self.scroll);
        }
        self.update_ui();
    }

    /// `library.folder.sync`. A folder's Sync Folder… (#399) shows the
    /// Import review on it and its subfolders, so its new photos come in
    /// only once Import is clicked. A volume's Check Photos, or a folder
    /// with `check`, checks the catalogued photos in the background now
    /// (changed, missing, back) and adds none.
    pub fn synchronize(&mut self, place: Place, check: bool) -> Result<String, String> {
        if self.index.is_none() {
            return Err("The archive can't be opened".to_owned());
        }
        let (volume, folder, name) = match &place {
            Place::Volume(volume) => {
                let node = self.folders.tree.volume(*volume).ok_or_else(|| {
                    format!("no folder in the archive on volume {}", volume.value())
                })?;
                (*volume, None, node.volume.display_name())
            }
            Place::Folder(volume, relative) => {
                let node =
                    self.folders.tree.node(*volume, relative).ok_or_else(|| {
                        format!("no folder {relative} on volume {}", volume.value())
                    })?;
                (*volume, Some(node.path.clone()), node.name.clone())
            }
        };
        let state = self
            .folders
            .tree
            .volume(volume)
            .map_or(VolumeState::Offline, |node| node.volume.state);
        if state != VolumeState::Online {
            return Err(format!(
                "{} is {}",
                self.volume_name(volume),
                state_badge(state)
            ));
        }
        if let (Some(folder), false) = (&folder, check) {
            return self.sync_folder(folder);
        }
        if let Some(index) = &self.index {
            index.check_in_background(volume, folder);
        }
        self.folders.syncing.insert(volume);
        self.update_ui();
        let notice = format!("Checking {name}");
        self.folders.sync_notice = Some((volume, notice.clone()));
        Ok(notice)
    }

    /// Sync Folder… on `folder`, a path (#399): the Import review on it
    /// and its subfolders. It needs no FOLDERS row, so a folder none of
    /// whose photos the catalog has yet can be synced too. A folder on a
    /// volume that is not online, or one that cannot be read, is refused.
    pub fn sync_folder(&mut self, folder: &Path) -> Result<String, String> {
        if self.index.is_none() {
            return Err("The archive can't be opened".to_owned());
        }
        if let Some((volume, _)) = self.place_of(folder)
            && let Some(node) = self.folders.tree.volume(volume)
            && node.volume.state != VolumeState::Online
        {
            return Err(format!(
                "{} is {}",
                self.volume_name(volume),
                state_badge(node.volume.state)
            ));
        }
        if !folder.is_dir() {
            return Err(format!("{} cannot be read", folder.display()));
        }
        self.open_sync_review(folder)?;
        Ok(String::new())
    }

    /// The place `folder` (a path) or `volume` names, or the current
    /// source's.
    pub fn place_for(
        &self,
        folder: Option<&Path>,
        volume: Option<VolumeId>,
    ) -> Result<Place, String> {
        if let Some(folder) = folder {
            let (volume, relative) = self
                .place_of(folder)
                .ok_or_else(|| format!("{} is not in the archive", folder.display()))?;
            if self.folders.tree.node(volume, &relative).is_none() {
                return Err(format!(
                    "{} is not a folder in the archive",
                    folder.display()
                ));
            }
            return Ok(Place::Folder(volume, relative));
        }
        if let Some(volume) = volume {
            return Ok(Place::Volume(volume));
        }
        match &self.source {
            Some(Source::Volume(volume)) => Ok(Place::Volume(*volume)),
            Some(Source::Folder(folder)) => self.place_for(Some(&folder.clone()), None),
            _ => Err("the source is not a folder or volume".to_owned()),
        }
    }

    /// The folder's or volume's path, for Show in Finder.
    pub fn place_path(&self, place: &Place) -> Option<PathBuf> {
        match place {
            Place::Volume(volume) => self
                .folders
                .tree
                .volume(*volume)
                .map(|node| node.volume.mount_path.clone()),
            Place::Folder(volume, relative) => self
                .folders
                .tree
                .node(*volume, relative)
                .map(|node| node.path.clone()),
        }
    }

    pub fn place_volume(place: &Place) -> VolumeId {
        match place {
            Place::Volume(volume) | Place::Folder(volume, _) => *volume,
        }
    }

    /// `library.folder.add` (no longer on a menu since #305): catalogues
    /// `folder` and synchronises it in the background, leaving the source
    /// as it is.
    pub fn add_folder(&mut self, folder: &Path) -> Result<(), String> {
        let index = self.index.as_ref().ok_or_else(|| {
            let reason = self.catalog.as_ref().err().cloned().unwrap_or_default();
            format!("The archive can't be opened: {reason}")
        })?;
        eprintln!("library: adding {} to the archive", folder.display());
        index.add_folder(folder);
        self.notice = Some(format!(
            "Adding {} to the archive…",
            super::folder_name(folder)
        ));
        self.update_ui();
        Ok(())
    }

    /// Opens the levels above the current source's row and puts the
    /// sidebar's keys on it, scrolled into view.
    pub fn reveal_source(&mut self) -> Result<(), String> {
        let key = match &self.source {
            None => return Err("no source".to_owned()),
            Some(Source::All) => RowKey::All,
            Some(Source::Collection(id)) => RowKey::Collection(*id),
            Some(Source::Missing) => RowKey::Missing,
            Some(Source::Import(_)) => RowKey::Import,
            Some(_) => self
                .current_place_key()
                .ok_or("the folder is not in the sidebar yet")?,
        };
        let mut opened = vec![RowKey::Section(match key {
            RowKey::All | RowKey::Missing | RowKey::Import => "catalog",
            RowKey::Collection(_) => "collections",
            _ => "folders",
        })];
        if let RowKey::Folder(volume, relative) = &key {
            opened.push(RowKey::Volume(*volume));
            if let Some(node) = self.folders.tree.node(*volume, relative) {
                opened.extend(
                    self.folders
                        .tree
                        .ancestors(node)
                        .into_iter()
                        .map(|above| RowKey::Folder(*volume, above.relative.clone())),
                );
            }
        }
        for above in opened {
            let default = self.place_open_by_default(&above);
            self.set_row_open(&above, default, true);
        }
        self.publish_sidebar();
        let index = self.sidebar_index(&key);
        if let Some(app) = self.app.upgrade()
            && let Some(index) = index
        {
            let state = app.global::<CollectionState>();
            state.set_highlighted(i32::try_from(index).unwrap_or(0));
            state.set_reveal_serial(state.get_reveal_serial().wrapping_add(1));
        }
        Ok(())
    }

    /// Applies a background synchronisation's or Add Folder's event.
    /// Returns whether the grid's rows changed.
    pub(super) fn apply_folder_event(&mut self, event: IndexEvent) -> bool {
        match event {
            IndexEvent::Background {
                volume,
                folder,
                change,
                ..
            } => match change {
                SyncChange::Started => {
                    eprintln!("library: synchronising {}", folder.display());
                    self.folders.syncing.insert(volume);
                    self.folders.walking.insert(volume, folder);
                    self.folders.dirty = true;
                    false
                }
                SyncChange::Updated { photos, .. } => {
                    let photos: Vec<LibraryPhoto> = photos
                        .into_iter()
                        .filter(|photo| self.shows(photo))
                        .collect();
                    self.folders_stale(false);
                    if photos.is_empty() {
                        return false;
                    }
                    self.upsert(photos);
                    true
                }
                SyncChange::Finished {
                    outcome,
                    progress,
                    message,
                    problems,
                } => {
                    self.scan_problems(&folder, outcome, message.as_deref(), problems);
                    eprintln!(
                        "library: synchronised {}: {outcome:?} ({} files, {} indexed{})",
                        folder.display(),
                        progress.discovered,
                        progress.indexed,
                        message
                            .map(|message| format!("; {message}"))
                            .unwrap_or_default()
                    );
                    self.folders.walking.remove(&volume);
                    self.folders.dirty = true;
                    let reported = self
                        .folders
                        .left_out
                        .insert(folder.clone(), progress.left_out);
                    if progress.left_out > 0 && reported != Some(progress.left_out) {
                        self.notice = Some(super::left_out_label(progress.left_out));
                    }
                    self.folders_stale(true);
                    self.recount_photos();
                    self.previews_changed();
                    // Photos it found gone are now missing.
                    outcome == ScanOutcome::Completed && self.reload_synchronised(volume, &folder)
                }
            },
            IndexEvent::SyncIdle { volume } => {
                self.folders.syncing.remove(&volume);
                self.folders.walking.remove(&volume);
                self.folders.dirty = true;
                if let Some((synced, notice)) = &self.folders.sync_notice
                    && *synced == volume
                {
                    if self.notice.as_ref() == Some(notice) {
                        self.notice = None;
                    }
                    self.folders.sync_notice = None;
                }
                false
            }
            IndexEvent::Added { path, result } => {
                match result {
                    Ok(root) => {
                        eprintln!("library: added {} to the archive", root.path.display());
                        self.notice = Some(format!(
                            "Added {} to the archive",
                            self.place_label(&root.path)
                                .unwrap_or_else(|| super::folder_name(&root.path))
                        ));
                        self.folders.syncing.insert(root.volume);
                    }
                    Err(error) => {
                        eprintln!("library: could not add {}: {error}", path.display());
                        self.notice = None;
                        self.add_problem(
                            format!("Couldn't add this folder to the archive: {error}"),
                            path.display().to_string(),
                            "Check that the folder still exists and that you can open it in Finder, then add it again.",
                        );
                    }
                }
                self.folders_stale(true);
                self.folders.dirty = true;
                false
            }
            _ => false,
        }
    }

    /// After a synchronisation of `folder` completed: the shown volume or
    /// folder it covers is read again, so photos it found gone show as
    /// missing.
    fn reload_synchronised(&mut self, volume: VolumeId, folder: &Path) -> bool {
        let covers = match &self.source {
            Some(Source::Volume(shown)) => *shown == volume,
            Some(Source::Folder(shown)) => {
                !matches!(self.status, ScanStatus::Scanning)
                    && (shown.starts_with(folder) || folder.starts_with(shown))
            }
            _ => false,
        };
        if !covers {
            return false;
        }
        if let Some(Source::Folder(shown)) = self.source.clone() {
            // Its first photos now, the rest from a worker that replaces
            // an older one (#518).
            return self.reload_folder_rows(&shown);
        }
        let Ok(rows) = self.source_rows() else {
            return false;
        };
        self.replace_rows(rows);
        true
    }

    /// Volumes that came online with catalogued folders are checked in the
    /// background (decision 4): their catalogued photos show as back or
    /// missing, and nothing new is added (#399).
    pub(super) fn synchronise_came_online(&mut self, came_online: &[VolumeId]) {
        let Some(index) = self.index.as_ref() else {
            return;
        };
        for volume in came_online {
            if self.folders.tree.volume(*volume).is_some() {
                eprintln!(
                    "library: {} came online; checking its folders",
                    self.volume_name(*volume)
                );
                index.check_in_background(*volume, None);
                self.folders.syncing.insert(*volume);
            }
        }
    }

    /// Publishes what FOLDERS needs besides its rows: whether a spinner
    /// turns, Include Subfolders, and the header's folder toggle.
    pub(super) fn publish_folders(&self) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let state = app.global::<CollectionState>();
        let scanning = matches!(self.status, ScanStatus::Scanning)
            && matches!(self.source, Some(Source::Folder(_)));
        let busy = !self.folders.syncing.is_empty() || scanning;
        if state.get_busy() != busy {
            state.set_busy(busy);
        }
        state.set_include_subfolders(self.folders.subfolders);
        let library = app.global::<LibraryState>();
        library.set_folder_source(matches!(self.source, Some(Source::Folder(_))));
        library.set_place_source(matches!(
            self.source,
            Some(Source::Folder(_) | Source::Volume(_))
        ));
        library.set_include_subfolders(self.folders.subfolders);
    }

    /// `ui.inspect`'s FOLDERS: the tree by volume (`folders`) and the
    /// scans running or waiting (`scans`).
    pub fn inspect_folders(&self) -> Value {
        let tree = &self.folders.tree;
        fn node_json(tree: &FolderTree, index: usize) -> Value {
            let node = &tree.nodes[index];
            json!({
                "id": node.folder_id,
                "name": node.name,
                "relative": node.relative,
                "path": node.path.display().to_string(),
                "photos": node.photos,
                "missing": node.missing,
                "folder_missing": node.folder_missing,
                "catalogued": node.root,
                "children": node.children.iter().map(|&child| node_json(tree, child)).collect::<Vec<_>>(),
            })
        }
        let volumes: Vec<Value> = tree
            .volumes
            .iter()
            .map(|volume| {
                json!({
                    "id": volume.volume.id.value(),
                    "name": volume.volume.display_name(),
                    "state": volume.volume.state.as_str(),
                    "photos": volume.photos,
                    "busy": self.folders.syncing.contains(&volume.volume.id),
                    "folders": volume.roots.iter().map(|&root| node_json(tree, root)).collect::<Vec<_>>(),
                })
            })
            .collect();
        let mut scans = Vec::new();
        if matches!(self.status, ScanStatus::Scanning)
            && let Some(folder) = &self.folder
        {
            scans.push(json!({
                "volume": self.root_volume.map(VolumeId::value),
                "folder": folder.display().to_string(),
                "state": "walking",
                "foreground": true,
                "discovered": self.progress.discovered,
            }));
        }
        let paused = self
            .index
            .as_ref()
            .is_some_and(library_index::IndexService::background_paused);
        if let Some(index) = &self.index {
            // An added folder being filed, its walk not queued yet.
            if index.adding() {
                scans.push(json!({ "state": "adding", "foreground": false }));
            }
            for (volume, sync) in index.syncing() {
                if let Some(folder) = sync.running {
                    scans.push(json!({
                        "volume": volume.value(),
                        "folder": folder.display().to_string(),
                        "state": if paused { "paused" } else { "walking" },
                        "foreground": false,
                    }));
                }
                if sync.pending > 0 {
                    scans.push(json!({
                        "volume": volume.value(),
                        "state": "queued",
                        "requests": sync.pending,
                        "foreground": false,
                    }));
                }
            }
        }
        // `library.volumes` is #232's report of every volume, so FOLDERS'
        // tree sits under `folders`.
        json!({
            "folders": {
                "volumes": volumes,
                "subfolders": self.folders.subfolders,
                "tree_ms": self.folders.built_in.as_secs_f64() * 1000.0,
            },
            // How the folder source was opened (#399): add, add_explicitly,
            // check or catalog; null for other sources.
            "opened": self.folder_mode().map(|mode| match mode {
                super::FolderMode::Add => "add",
                super::FolderMode::AddExplicitly => "add_explicitly",
                super::FolderMode::Check => "check",
                super::FolderMode::Catalog => "catalog",
            }),
            "uncatalogued": self.progress.uncatalogued,
            "scans": scans,
        })
    }
}

fn volume_hint(volume: &Volume) -> String {
    if volume.kind == VolumeKind::System {
        return volume.name.clone();
    }
    volume.mount_path.display().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use catalog_sqlite::{LibraryRoot, RootId};

    fn volume(id: i64, kind: VolumeKind, name: &str, mount: &str) -> Volume {
        Volume {
            id: VolumeId::from_catalog(id),
            uuid: format!("v{id}"),
            kind,
            name: name.to_owned(),
            label: None,
            fs_type: None,
            volume_uuid: None,
            share_url: None,
            aliases: Vec::new(),
            refused: Vec::new(),
            mount_path: PathBuf::from(mount),
            state: VolumeState::Online,
            last_online_unix_ms: None,
            added_unix_ms: 0,
        }
    }

    fn root(id: i64, volume: i64, mount: &str, relative: &str) -> CataloguedFolder {
        CataloguedFolder {
            root: LibraryRoot {
                id: RootId::from_catalog(id),
                path: Path::new(mount).join(relative),
                last_opened_unix_ms: 0,
                volume: VolumeId::from_catalog(volume),
            },
            relative: relative.to_owned(),
        }
    }

    fn count(id: i64, volume: i64, mount: &str, relative: &str, photos: u64) -> FolderCount {
        FolderCount {
            id,
            volume: VolumeId::from_catalog(volume),
            relative: relative.to_owned(),
            path: Path::new(mount).join(relative),
            photos,
            missing: 0,
            folder_missing: false,
        }
    }

    /// Volumes in order (This Mac first), nested catalogued folders
    /// folded into the outer one, folders between created, empty ones
    /// left out, and counts that include subfolders.
    #[test]
    fn the_tree_groups_by_volume_and_counts_subfolders() {
        let volumes = [
            volume(2, VolumeKind::Network, "photo", "/Volumes/photo"),
            volume(1, VolumeKind::System, "Macintosh HD", "/"),
            volume(3, VolumeKind::External, "Empty", "/Volumes/Empty"),
        ];
        let roots = [
            root(1, 1, "/", "Users/someone/Pictures"),
            root(2, 2, "/Volumes/photo", ""),
            root(3, 2, "/Volumes/photo", "2024/Rome"),
        ];
        let counts = [
            count(10, 1, "/", "Users/someone/Pictures", 2),
            count(11, 2, "/Volumes/photo", "", 1),
            count(12, 2, "/Volumes/photo", "2024/Rome", 3),
            count(13, 2, "/Volumes/photo", "2024/Rome/day 2", 4),
            count(14, 2, "/Volumes/photo", "2024/Rome/day 10", 5),
            count(15, 2, "/Volumes/photo", "2019", 0),
        ];
        let tree = FolderTree::build(&volumes, &roots, &counts);
        let names: Vec<String> = tree
            .volumes
            .iter()
            .map(|volume| volume.volume.display_name())
            .collect();
        assert_eq!(names, ["This Mac", "photo"]);
        assert_eq!(tree.volumes[1].photos, 13);
        assert_eq!(tree.volumes[1].roots.len(), 1, "2024/Rome is inside photo");
        let top = &tree.nodes[tree.volumes[1].roots[0]];
        assert_eq!(top.name, "photo");
        assert!(top.root);
        let children: Vec<&str> = top
            .children
            .iter()
            .map(|&child| tree.nodes[child].name.as_str())
            .collect();
        assert_eq!(children, ["2024"], "2019 has no photos");
        let rome = tree
            .node(VolumeId::from_catalog(2), "2024/Rome")
            .expect("Rome");
        assert_eq!(rome.photos, 12);
        assert!(!rome.root, "inside another catalogued folder");
        let days: Vec<&str> = rome
            .children
            .iter()
            .map(|&child| tree.nodes[child].name.as_str())
            .collect();
        assert_eq!(days, ["day 2", "day 10"]);
        let between = tree.node(VolumeId::from_catalog(2), "2024").expect("2024");
        assert_eq!(between.folder_id, None);
        assert_eq!(between.path, Path::new("/Volumes/photo/2024"));
        assert_eq!(
            tree.node_at(Path::new("/Volumes/photo/2024/Rome/day 10"))
                .map(|node| node.photos),
            Some(5)
        );
        assert_eq!(
            tree.node_by_id(13).map(|node| node.name.as_str()),
            Some("day 2")
        );
        let pictures = &tree.nodes[tree.volumes[0].roots[0]];
        assert_eq!(pictures.name, "Pictures");
        assert_eq!(pictures.photos, 2);
    }

    #[test]
    fn row_keys_survive_the_layout_file() {
        for relative in ["", "2024/Rome", "a,b", "50% off", "x%2Cy"] {
            let key = RowKey::Folder(VolumeId::from_catalog(4), relative.to_owned());
            let text = key.text();
            assert!(!text.contains(','), "{text}");
            assert_eq!(parse_key(&text), Some(key), "{text}");
        }
        assert_eq!(
            parse_key("volume.3"),
            Some(RowKey::Volume(VolumeId::from_catalog(3)))
        );
        assert_eq!(parse_key("collection.3"), None);
    }

    /// The tree's cost on a large catalog (#227): 100,000 photos in 5,000
    /// folders under one catalogued folder, as `reload_folders` reads and
    /// builds it, and a folder's and the volume's photos as sources read
    /// them. Run with `cargo test --release -p lysarkiv --
    /// --ignored --nocapture measures_the_folder_tree`.
    #[test]
    #[ignore = "a measurement: about a minute to set up"]
    fn measures_the_folder_tree_on_a_large_catalog() {
        use catalog_sqlite::{FileIdentity, Library, PhotoFilter, ScanOutcome, SourceFile};

        let workspace =
            std::env::temp_dir().join(format!("lysarkiv227s2-tree-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&workspace);
        let photos = workspace.join("photos");
        std::fs::create_dir_all(&photos).expect("photos");
        let photos = std::fs::canonicalize(&photos).expect("canonical");
        let mut library = Library::open(&workspace.join("catalog.sqlite3")).expect("catalog");
        let root = library.open_root(&photos).expect("root");
        let scan = library.begin_scan(root.id).expect("scan");
        let started = Instant::now();
        for year in 0..20 {
            let files: Vec<SourceFile> = (0..250)
                .flat_map(|day| {
                    let folder = photos.join(format!("{}/{:03}", 2000 + year, day));
                    (0..20).map(move |photo| SourceFile {
                        path: folder.join(format!("IMG_{photo:04}.RAF")),
                        identity: FileIdentity {
                            byte_size: 1,
                            modified_ns: 1,
                            change_token: "c".to_owned(),
                        },
                    })
                })
                .collect();
            library.register(scan, &files).expect("register");
        }
        library
            .finish_scan(scan, ScanOutcome::Completed)
            .expect("finish");
        eprintln!("set up 100,000 photos in {:?}", started.elapsed());

        let mut best = [Duration::MAX; 5];
        let mut tree = FolderTree::default();
        for _ in 0..5 {
            let t = Instant::now();
            let volumes = library.volumes().expect("volumes");
            let roots = library.catalogued_folders().expect("roots");
            let t1 = Instant::now();
            let counts = library.folder_counts().expect("counts");
            let t2 = Instant::now();
            tree = FolderTree::build(&volumes, &roots, &counts);
            let t3 = Instant::now();
            let filter = PhotoFilter::default();
            let volume = root.volume;
            let relative = tree.nodes[tree.volumes[0].roots[0]].relative.clone();
            library
                .photos_in_folder(volume, &format!("{relative}/2010"), true, &filter)
                .expect("year");
            let t4 = Instant::now();
            library.photos_on_volume(volume, &filter).expect("volume");
            let t5 = Instant::now();
            for (slot, took) in best
                .iter_mut()
                .zip([t1 - t, t2 - t1, t3 - t2, t4 - t3, t5 - t4])
            {
                *slot = (*slot).min(took);
            }
        }
        assert_eq!(tree.volumes[0].photos, 100_000);
        assert_eq!(tree.nodes.len(), 1 + 20 + 5_000);
        eprintln!(
            "best of 5: volumes and roots {:?}, folder_counts {:?}, build {:?}; \
             a year (5,000 photos, subfolders) {:?}, the volume (100,000) {:?}",
            best[0], best[1], best[2], best[3], best[4]
        );
        let _ = std::fs::remove_dir_all(&workspace);
    }
}
