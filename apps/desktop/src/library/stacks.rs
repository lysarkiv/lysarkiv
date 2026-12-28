//! Stacks in the grid (#320 step 3). A photo with several versions shows
//! as one cell with a count badge: its current version, or in a
//! collection that does not hold that one, the first version it holds. S,
//! or a click on the badge, opens the stack: each version gets a cell of
//! its own, side by side and tinted, and S closes it again. Stacks never
//! nest.
//!
//! The grid is a list of cells. A cell is a row plus, for an open stack's
//! cells and a collection's non-current version, the exact version it
//! shows ([`Stacks::cells`], parallel to the grid). Selection stays by
//! photo, because culling and the description are shared; an open stack's
//! selected cells add their exact versions, which Delete, B, Develop and
//! Export use. A collection shows only the versions it holds, and a smart
//! collection with a rule on a look only the versions that match.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

use catalog_sqlite::{DeletedVersion, LibraryPhoto, PhotoId, Version, VersionId};

use super::{LibraryController, LibraryStep, Source};

#[derive(Default)]
pub(super) struct Stacks {
    /// Photos whose stacks are open.
    open: HashSet<PhotoId>,
    /// The versions a collection source shows, by photo; `None` (other
    /// sources) shows every version.
    scope: Option<HashMap<PhotoId, Vec<Version>>>,
    /// Every version of an open photo, read when its stack opens.
    versions: HashMap<PhotoId, Vec<Version>>,
    /// Parallel to the grid: the exact version each cell shows, `None` for
    /// the photo's current version in a closed stack.
    pub cells: Vec<Option<VersionId>>,
    /// An open stack's cells by version.
    pub positions: HashMap<VersionId, usize>,
    /// The versions cells show, by id.
    known: HashMap<VersionId, Version>,
    /// How many photos the grid shows (an open stack counts once).
    pub photos: usize,
    /// The current cell's version, when it is in an open stack.
    pub selected: Option<VersionId>,
    /// The selected cells of open stacks.
    pub selection: HashSet<VersionId>,
    /// Where a Shift range starts, when that is an open stack's cell.
    pub anchor: Option<VersionId>,
    /// The version open in Develop, which the filmstrip marks.
    pub develop: Option<VersionId>,
    /// Whether any cell shows a stack, open or closed.
    any: bool,
}

impl Stacks {
    /// Whether `photo`'s stack is open in the grid.
    pub fn is_open(&self, photo: &PhotoId) -> bool {
        self.open.contains(photo)
    }

    /// Forgets the versions read for `photo`, after they changed.
    pub fn forget(&mut self, photo: &PhotoId) {
        self.versions.remove(photo);
    }
}

/// A grid cell's stack, for its tile: the badge ("3", or "2/3" in an open
/// stack) and whether it is in an open stack.
pub(super) struct CellStack {
    pub badge: String,
    pub open: bool,
    pub version: Option<Version>,
}

impl LibraryController {
    /// Reads which versions the source shows: a collection's (#320 step 3).
    pub(super) fn reload_stack_scope(&mut self) {
        let scope = match (&self.source, &self.catalog) {
            (Some(Source::Collection(id)), Ok(catalog)) => match catalog.collection_versions(*id) {
                Ok(scope) => Some(scope),
                Err(error) => {
                    eprintln!("library: could not read the collection's versions: {error}");
                    None
                }
            },
            _ => None,
        };
        self.stacks.scope = scope;
        self.stacks.versions.clear();
    }

    /// How many versions `photo`'s stack has here.
    pub(super) fn stack_size(&self, photo: &super::Row) -> usize {
        match &self.stacks.scope {
            Some(scope) => scope.get(&photo.id).map_or(1, Vec::len),
            None => photo.version_count as usize,
        }
    }

    /// The versions `photo`'s open stack shows, read once.
    fn stack_versions(&mut self, photo: &PhotoId) -> Vec<Version> {
        if let Some(scope) = &self.stacks.scope {
            return scope.get(photo).cloned().unwrap_or_default();
        }
        if let Some(versions) = self.stacks.versions.get(photo) {
            return versions.clone();
        }
        let versions = self.versions(photo).unwrap_or_else(|error| {
            eprintln!("library: could not read the versions of {photo}: {error}");
            Vec::new()
        });
        self.stacks.versions.insert(photo.clone(), versions.clone());
        versions
    }

    /// The version a closed stack shows when it is not the current one: in
    /// a collection that does not hold the current version, the first one
    /// it holds.
    fn closed_version(&self, photo: &PhotoId) -> Option<Version> {
        let shown = self.stacks.scope.as_ref()?.get(photo)?;
        if shown.iter().any(|version| version.current) {
            return None;
        }
        shown.first().cloned()
    }

    /// Lays out the grid's cells for `rows`, the rows that pass the filter
    /// in order: one per photo, or one per version of an open stack.
    pub(super) fn build_cells(&mut self, rows: Vec<usize>) {
        let mut grid = Vec::with_capacity(rows.len());
        let mut cells = Vec::with_capacity(rows.len());
        let mut positions = HashMap::with_capacity(rows.len());
        let mut open_positions = HashMap::new();
        let mut known = HashMap::new();
        for row in rows {
            let id = self.rows[row].id.clone();
            positions.entry(id.clone()).or_insert(grid.len());
            if self.stacks.open.contains(&id) && self.stack_size(&self.rows[row]) > 1 {
                let versions = self.stack_versions(&id);
                if versions.len() > 1 {
                    for version in versions {
                        open_positions.insert(version.id.clone(), grid.len());
                        grid.push(row);
                        cells.push(Some(version.id.clone()));
                        known.insert(version.id.clone(), version);
                    }
                    continue;
                }
            }
            let closed = self.closed_version(&id);
            grid.push(row);
            cells.push(closed.as_ref().map(|version| version.id.clone()));
            if let Some(version) = closed {
                known.insert(version.id.clone(), version);
            }
        }
        // A stack left with one version is closed, so a new version does
        // not open it again by surprise.
        let open_photos: HashSet<PhotoId> = open_positions
            .values()
            .map(|&at: &usize| self.rows[grid[at]].id.clone())
            .collect();
        self.stacks
            .open
            .retain(|id| open_photos.contains(id) || !positions.contains_key(id));
        self.stacks.photos = positions.len();
        self.stacks.any = !open_positions.is_empty()
            || positions
                .keys()
                .filter_map(|id| self.row(id))
                .any(|photo| self.stack_size(photo) > 1);
        self.grid = grid;
        self.positions = positions;
        self.stacks.cells = cells;
        self.stacks.positions = open_positions;
        self.stacks.known = known;
        self.stacks
            .selection
            .retain(|version| self.stacks.positions.contains_key(version));
        for slot in [&mut self.stacks.selected, &mut self.stacks.anchor] {
            if slot
                .as_ref()
                .is_some_and(|version| !self.stacks.positions.contains_key(version))
            {
                *slot = None;
            }
        }
    }

    /// The version of the cell at `index` when it is an open stack's.
    pub(super) fn open_version(&self, index: usize) -> Option<&VersionId> {
        self.stacks
            .cells
            .get(index)?
            .as_ref()
            .filter(|version| self.stacks.positions.get(*version) == Some(&index))
    }

    /// Whether the cell at `index` is selected: its photo, and in an open
    /// stack its version.
    pub(crate) fn cell_selected(&self, index: usize) -> bool {
        let Some(&row) = self.grid.get(index) else {
            return false;
        };
        self.selection.contains(&self.rows[row].id)
            && self
                .open_version(index)
                .is_none_or(|version| self.stacks.selection.contains(version))
    }

    /// The selected cells in grid order, or just the current one.
    fn selected_cells(&self) -> Vec<usize> {
        let cells: Vec<usize> = (0..self.grid.len())
            .filter(|&index| self.cell_selected(index))
            .collect();
        if cells.is_empty() {
            self.selected_index().into_iter().collect()
        } else {
            cells
        }
    }

    /// The first cell after `index` that shows another photo: where culling
    /// and Shift-B move on to, past the rest of an open stack.
    pub(super) fn next_photo_cell(&self, index: usize) -> Option<usize> {
        let row = *self.grid.get(index)?;
        (index + 1..self.grid.len()).find(|&next| self.grid[next] != row)
    }

    /// Whether every selected cell is an open stack's: Delete then deletes
    /// those versions rather than asking about photos.
    pub fn only_open_cells_selected(&self) -> bool {
        let cells = self.selected_cells();
        !cells.is_empty()
            && cells
                .iter()
                .all(|&index| self.open_version(index).is_some())
    }

    /// Delete with open-stack cells and other photos selected: the photos
    /// Remove Photo… (#316) asks about, in grid order. Those are the
    /// selected photos shown once, and the open stacks with every version
    /// selected. An open stack with only some versions selected is left
    /// alone; its versions are deleted only when nothing else is selected.
    pub fn photos_to_remove_with_cells(&self) -> Result<Vec<PhotoId>, String> {
        let mut photos: Vec<PhotoId> = Vec::new();
        let mut versions: HashMap<PhotoId, usize> = HashMap::new();
        for index in self.selected_cells() {
            let Some(photo) = self.shown(index) else {
                continue;
            };
            if self.open_version(index).is_some() {
                *versions.entry(photo.id.clone()).or_default() += 1;
            }
            if !photos.contains(&photo.id) {
                photos.push(photo.id.clone());
            }
        }
        let mut kept = Vec::with_capacity(photos.len());
        for photo in photos {
            let whole = match versions.get(&photo) {
                None => true,
                Some(&count) => count >= self.versions(&photo)?.len(),
            };
            if whole {
                kept.push(photo);
            }
        }
        Ok(kept)
    }

    /// Makes the cell at `index` current and part of the selection, as a
    /// select or toggle does once its photo is in the selection.
    pub(super) fn adopt_cell(&mut self, index: usize) {
        let version = self.open_version(index).cloned();
        if let Some(version) = &version {
            self.stacks.selection.insert(version.clone());
        }
        self.stacks.selected = version.clone();
        self.stacks.anchor = version;
    }

    /// Clears the open stacks' part of the selection.
    pub(super) fn clear_cell_selection(&mut self) {
        self.stacks.selected = None;
        self.stacks.selection.clear();
        self.stacks.anchor = None;
    }

    /// The cell the Shift range starts from.
    pub(super) fn anchor_index(&self) -> Option<usize> {
        let anchor = self.anchor.as_ref()?;
        self.stacks
            .anchor
            .as_ref()
            .and_then(|version| self.stacks.positions.get(version))
            .or_else(|| self.positions.get(anchor))
            .copied()
    }

    /// Selects the cells `range` covers, as Shift does.
    pub(super) fn select_cells(&mut self, range: std::ops::RangeInclusive<usize>) {
        self.selection = self.grid[range.clone()]
            .iter()
            .map(|&row| self.rows[row].id.clone())
            .collect();
        self.stacks.selection = range
            .filter_map(|index| self.open_version(index).cloned())
            .collect();
    }

    /// Cmd-click on the cell at `index`: adds it to the selection, or
    /// takes it out (unless it is the only one).
    pub(super) fn toggle_cell(&mut self, index: usize) {
        let Some(photo) = self.shown(index) else {
            return;
        };
        let id = photo.id.clone();
        let version = self.open_version(index).cloned();
        if self.cell_selected(index) && self.selected_cells().len() > 1 {
            match &version {
                Some(version) => {
                    self.stacks.selection.remove(version);
                    let others = self.stacks.positions.iter().any(|(other, &at)| {
                        self.grid[at] == self.grid[index] && self.stacks.selection.contains(other)
                    });
                    if !others {
                        self.selection.remove(&id);
                    }
                }
                None => {
                    self.selection.remove(&id);
                }
            }
            if self.selected_index() == Some(index) || self.selected_index().is_none() {
                let next = self.selected_cells().first().copied();
                self.selected = next.and_then(|at| self.shown(at)).map(|p| p.id.clone());
                self.stacks.selected = next.and_then(|at| self.open_version(at).cloned());
            }
        } else {
            self.selection.insert(id.clone());
            self.selected = Some(id.clone());
            self.adopt_cell(index);
        }
        self.anchor = Some(id);
        self.stacks.anchor = version;
    }

    /// Selects every cell, keeping the current one.
    pub(super) fn select_every_cell(&mut self) {
        self.selection = self.positions.keys().cloned().collect();
        self.stacks.selection = self.stacks.positions.keys().cloned().collect();
        if self.selected_index().is_none() {
            self.selected = self.shown(0).map(|photo| photo.id.clone());
            self.stacks.selected = self.open_version(0).cloned();
        }
    }

    /// The selected photos in grid order, each once.
    pub(super) fn selected_photo_ids(&self) -> Vec<PhotoId> {
        let mut seen = HashSet::new();
        self.selected_cells()
            .into_iter()
            .filter_map(|index| self.shown(index))
            .filter(|photo| seen.insert(photo.id.clone()))
            .map(|photo| photo.id.clone())
            .collect()
    }

    /// The selected cells' photos with the exact version each shows
    /// (`None`: the current one), in grid order. A photo whose stack is
    /// closed comes once.
    pub fn selected_looks(&self) -> Vec<(Cow<'_, LibraryPhoto>, Option<VersionId>)> {
        let mut seen = HashSet::new();
        let (ids, versions): (Vec<PhotoId>, Vec<Option<VersionId>>) = self
            .selected_cells()
            .into_iter()
            .filter_map(|index| {
                let photo = self.shown(index)?;
                let version = self.stacks.cells.get(index).cloned().flatten();
                seen.insert((photo.id.clone(), version.clone()))
                    .then_some((photo.id.clone(), version))
            })
            .unzip();
        self.photos_of(&ids).into_iter().zip(versions).collect()
    }

    /// The selected cells of open stacks, by version.
    pub fn selected_open_versions(&self) -> Vec<VersionId> {
        self.selected_cells()
            .into_iter()
            .filter_map(|index| self.open_version(index).cloned())
            .collect()
    }

    /// The exact version the current cell shows: the open stack's cell, a
    /// collection's version, or the photo's current version.
    pub fn selected_version(&self) -> Result<Option<Version>, String> {
        let Some(index) = self.selected_index() else {
            return Ok(None);
        };
        match self.stacks.cells.get(index).cloned().flatten() {
            Some(version) => self.version(&version),
            None => self
                .shown(index)
                .map(|photo| self.current_version(&photo.id))
                .transpose(),
        }
    }

    /// The cell showing `version` of `photo`, else the photo's first cell.
    pub fn cell_of(&self, photo: &PhotoId, version: Option<&VersionId>) -> Option<usize> {
        let first = *self.positions.get(photo)?;
        let Some(version) = version else {
            return Some(first);
        };
        if let Some(&at) = self.stacks.positions.get(version) {
            return Some(at);
        }
        Some(first)
    }

    /// Selects the cell showing `version` of `photo` (else its first cell)
    /// and scrolls to it, e.g. when Develop moves on to an exact version.
    pub fn select_look(&mut self, photo: &PhotoId, version: Option<&VersionId>) {
        if let Some(index) = self.cell_of(photo, version) {
            self.select_index(index);
        }
    }

    /// Selects the cells showing `looks` (those in the grid), the first
    /// current, e.g. the two sides of a comparison when it ends: two
    /// versions of an open stack stay two cells.
    pub fn select_looks(&mut self, looks: &[(PhotoId, VersionId)]) {
        let cells: Vec<usize> = looks
            .iter()
            .filter_map(|(photo, version)| self.cell_of(photo, Some(version)))
            .collect();
        let Some((&current, others)) = cells.split_first() else {
            return;
        };
        self.select_index(current);
        for &index in others {
            if let Some(photo) = self.shown(index) {
                self.selection.insert(photo.id.clone());
            }
            if let Some(version) = self.open_version(index).cloned() {
                self.stacks.selection.insert(version);
            }
        }
        self.update_ui();
    }

    /// Reopens stacks needed to select the exact versions after resuming Compare.
    pub(crate) fn reveal_comparison_versions(&mut self, versions: &[Version]) {
        for version in versions {
            if (!version.current
                || versions
                    .iter()
                    .any(|other| other.photo == version.photo && other.id != version.id))
                && let Some(index) = self.cell_of(&version.photo, None)
                && !self.stacks.open.contains(&version.photo)
                && self
                    .shown(index)
                    .is_some_and(|photo| self.stack_size(photo) > 1)
                && let Err(error) = self.toggle_stack(Some(index))
            {
                eprintln!("session: {error}");
            }
        }
    }

    /// The version open in Develop, which the filmstrip marks.
    pub fn set_develop_version(&mut self, version: Option<VersionId>) {
        if self.stacks.develop != version {
            self.stacks.develop = version;
            self.reveal_in_strip();
            self.update_ui();
        }
    }

    /// The cell of the photo (and version) open in Develop.
    pub(super) fn develop_index(&self) -> Option<usize> {
        self.cell_of(self.develop_photo.as_ref()?, self.stacks.develop.as_ref())
    }

    /// The stack of the cell at `index`, for its tile.
    pub(super) fn cell_stack(&self, index: usize) -> CellStack {
        let Some(photo) = self.shown(index) else {
            return CellStack {
                badge: String::new(),
                open: false,
                version: None,
            };
        };
        let size = self.stack_size(photo);
        let version = self
            .stacks
            .cells
            .get(index)
            .and_then(Option::as_ref)
            .and_then(|version| self.stacks.known.get(version))
            .cloned();
        let open = self.open_version(index).is_some();
        let badge = match (open, size) {
            (true, size) => {
                let first = self.positions.get(&photo.id).copied().unwrap_or(index);
                format!("{}/{size}", index - first + 1)
            }
            (false, 0 | 1) => String::new(),
            (false, size) => size.to_string(),
        };
        CellStack {
            badge,
            open,
            version,
        }
    }

    /// Reads the settings of the versions the cells in `range` show, other
    /// than their photos' current ones, for their thumbnails.
    pub(super) fn read_version_settings(&mut self, range: std::ops::Range<usize>) {
        let wanted: Vec<VersionId> = range
            .filter_map(|index| self.stacks.cells.get(index)?.as_ref())
            .filter(|version| {
                self.stacks
                    .known
                    .get(*version)
                    .is_some_and(|known| !known.current)
                    && !self.looks.has_version_settings(version)
            })
            .cloned()
            .collect();
        if wanted.is_empty() {
            return;
        }
        let Ok(catalog) = self.edit_catalog() else {
            return;
        };
        let read: Vec<_> = wanted
            .into_iter()
            .map(|version| {
                let settings =
                    catalog
                        .committed_version_settings(&version)
                        .unwrap_or_else(|error| {
                            eprintln!(
                                "library: could not read version {version}'s settings: {error}"
                            );
                            None
                        });
                (version, settings)
            })
            .collect();
        for (version, settings) in read {
            self.looks.set_version_settings(&version, settings);
        }
    }

    /// The thumbnail for a cell showing the photo at `photo_row`: its exact
    /// version's look, or the photo's.
    pub(super) fn fetch_cell(
        &mut self,
        photo_row: usize,
        version: Option<&Version>,
        wanted: &mut HashSet<String>,
    ) -> (Option<slint::Image>, bool) {
        let Some(photo) = self.rows[photo_row].details() else {
            return (None, false);
        };
        let sources = super::looks::Sources {
            loader: self.loader.as_ref(),
            renderer: self.renderer.as_ref(),
        };
        match version {
            Some(version) if !version.current => {
                self.looks
                    .fetch_version(photo, &version.id, &sources, wanted)
            }
            _ => self.looks.fetch(photo, &sources, wanted),
        }
    }

    /// A cell's caption: the file name, after the version's name when the
    /// cell shows one version of a stack.
    pub(super) fn cell_name(photo: &super::Row, stack: &CellStack) -> String {
        match &stack.version {
            Some(version) if stack.open || !version.current => {
                format!("{}: {}", version.name, photo.file_name)
            }
            _ => photo.file_name.to_string(),
        }
    }

    /// Whether any cell shows a stack, open or closed.
    pub fn has_stacks(&self) -> bool {
        self.stacks.any
    }

    /// Whether the current cell's photo has a stack to open or close, and
    /// whether it is open: the Photo menu's item and its title.
    pub fn stack_state(&self) -> Option<bool> {
        let photo = self.selected_photo()?;
        (self.stack_size(photo) > 1).then(|| self.stacks.is_open(&photo.id))
    }

    /// S, or a click on a stack's badge: opens the stack of the cell at
    /// `index` (the current cell without it), or closes it. The photo
    /// stays selected, on the version it showed.
    pub fn toggle_stack(&mut self, index: Option<usize>) -> Result<String, String> {
        let index = index
            .or(self.selected_index())
            .ok_or("Select a photo first")?;
        let photo = self
            .shown(index)
            .ok_or_else(|| format!("no photo at index {index}"))?
            .clone();
        if self.stack_size(&photo) < 2 {
            return Err(format!("{} has no other versions here", photo.file_name));
        }
        let id = photo.id.clone();
        let shown = self.stacks.cells.get(index).cloned().flatten();
        let selected = self.selection.contains(&id);
        let current = self.selected.as_ref() == Some(&id);
        let message = if self.stacks.open.remove(&id) {
            let gone: Vec<VersionId> = self
                .stacks
                .positions
                .iter()
                .filter(|&(_, &at)| self.grid[at] == self.grid[index])
                .map(|(version, _)| version.clone())
                .collect();
            for version in &gone {
                self.stacks.selection.remove(version);
            }
            if current {
                self.stacks.selected = None;
            }
            if self.anchor.as_ref() == Some(&id) {
                self.stacks.anchor = None;
            }
            self.refilter();
            format!("Closed the stack of {}", photo.file_name)
        } else {
            self.stacks.open.insert(id.clone());
            self.refilter();
            let version = match shown {
                Some(version) => Some(version),
                None => self.current_version(&id).ok().map(|version| version.id),
            };
            if let Some(version) =
                version.filter(|version| self.stacks.positions.contains_key(version))
            {
                if selected {
                    self.stacks.selection.insert(version.clone());
                }
                if current {
                    self.stacks.selected = Some(version.clone());
                }
                if self.anchor.as_ref() == Some(&id) {
                    self.stacks.anchor = Some(version);
                }
            }
            let size = self.stack_size(&photo);
            format!("Opened the stack of {} ({size} versions)", photo.file_name)
        };
        self.set_scroll(self.scroll);
        self.reveal_selection();
        self.reveal_in_strip();
        Ok(message)
    }

    /// Delete in an open stack: removes the selected versions from the
    /// catalog as one undo step, never the file. A photo whose every
    /// version is selected keeps its last one; it is returned, for Remove
    /// Photo… (#316) to ask about.
    pub fn delete_selected_versions(&mut self) -> Result<(String, Vec<PhotoId>), String> {
        let selected = self.selected_open_versions();
        if selected.is_empty() {
            return Err("no version of an open stack is selected".to_owned());
        }
        let mut by_photo: Vec<(PhotoId, Vec<VersionId>)> = Vec::new();
        for version in selected {
            let Some(photo) = self.stacks.known.get(&version).map(|v| v.photo.clone()) else {
                continue;
            };
            match by_photo.iter_mut().find(|(id, _)| *id == photo) {
                Some((_, versions)) => versions.push(version),
                None => by_photo.push((photo, vec![version])),
            }
        }
        let mut deleting = Vec::new();
        let mut whole = Vec::new();
        for (photo, versions) in by_photo {
            let all = self.versions(&photo)?.len();
            if versions.len() >= all {
                whole.push(photo);
            } else {
                deleting.extend(versions);
            }
        }
        if deleting.is_empty() {
            return Ok((String::new(), whole));
        }
        let label = match deleting.len() {
            1 => {
                let name = self
                    .stacks
                    .known
                    .get(&deleting[0])
                    .map_or_else(String::new, |version| version.name.clone());
                format!("Delete Version ({name})")
            }
            count => format!("Delete {count} Versions"),
        };
        let mut deleted: Vec<DeletedVersion> = Vec::new();
        let mut photos = Vec::new();
        for version in &deleting {
            let outcome = self
                .edit_versions()?
                .delete_version(version)
                .map_err(|error| error.to_string());
            match outcome {
                Ok(gone) => {
                    if !photos.contains(&gone.version.photo) {
                        photos.push(gone.version.photo.clone());
                    }
                    deleted.push(gone);
                }
                Err(error) => {
                    // Put back what this Delete took, so nothing is half done.
                    for gone in deleted.iter().rev() {
                        if let Ok(catalog) = self.catalog.as_mut() {
                            let _ = catalog.restore_version(gone);
                        }
                    }
                    for photo in &photos {
                        self.refresh_versions(photo);
                    }
                    return Err(error);
                }
            }
        }
        for gone in &deleted {
            self.purge_deleted_previews(gone);
        }
        self.record_step(LibraryStep::Versions(
            super::versions::VersionStep::deleted(label.clone(), deleted),
        ));
        for photo in &photos {
            self.refresh_versions(photo);
        }
        self.update_ui();
        Ok((label, whole))
    }
}

impl LibraryController {
    /// The grid's stacks for `ui.inspect`: how many cells, the open stacks,
    /// each cell with a badge (at most 200), the current cell's version
    /// and the open stacks' selected versions.
    pub fn inspect_stacks(&self) -> serde_json::Value {
        let badges: Vec<serde_json::Value> = (0..self.grid.len())
            .filter_map(|index| {
                let stack = self.cell_stack(index);
                if stack.badge.is_empty() {
                    return None;
                }
                let photo = self.shown(index)?;
                Some(serde_json::json!({
                    "index": index,
                    "photo": photo.id.as_str(),
                    "file": photo.file_name,
                    "badge": stack.badge,
                    "open": stack.open,
                    "version": stack.version.as_ref().map(|version| version.id.as_str()),
                    "name": stack.version.as_ref().map(|version| version.name.as_str()),
                    "selected": self.cell_selected(index),
                    "in_target": self.cell_in_target(index, &photo.id),
                }))
            })
            .take(200)
            .collect();
        let mut open: Vec<&str> = self.stacks.open.iter().map(PhotoId::as_str).collect();
        open.sort_unstable();
        let mut selected: Vec<&str> = self
            .selected_open_versions()
            .iter()
            .filter_map(|version| self.stacks.known.get(version))
            .map(|version| version.id.as_str())
            .collect();
        selected.dedup();
        let current = self.selected_version().ok().flatten();
        serde_json::json!({
            "cells": self.grid.len(),
            "open": open,
            "badges": badges,
            "current_version": current.map(|version| serde_json::json!({
                "id": version.id.as_str(),
                "name": version.name,
                "current": version.current,
            })),
            "selected_versions": selected,
            "develop_cell": self.develop_index(),
        })
    }
}
