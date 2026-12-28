//! Comparing two photos side by side (#57), a Library view (#106): the
//! *select* (left) and a *candidate* (right), both from the Library's
//! [`PhotoSequence`]. Nothing edits either photo while comparing; the
//! select stays open in the edit controller (read-only), so D or a swap
//! opens it in Develop without a decode.
//!
//! C starts a comparison: from the grid, of the first two selected versions
//! (or the selected one and the next), from Develop, of the open photo and
//! the next. While comparing, Left/Right bring in the next or previous
//! candidate (skipping the select), S swaps the sides, Shift+Left/Right
//! (or Tab) choose the active side, L links or unlinks zoom and pan,
//! culling keys cull the active side, and Return picks the active side
//! (flags it Picked), keeps the winner on the left and brings in the next
//! candidate. D opens the active side in Develop; Esc, G or C return to
//! the grid with the two photos selected.
//!
//! The rendering side is [`crate::develop::compare`].

use std::cell::RefCell;
use std::path::{Path, PathBuf};

use catalog_sqlite::{Flag, PhotoId, Version, VersionId};
use preview_service::develop::PhotoRequest;
use preview_service::standin::StandinRequest;
use slint::ComponentHandle;

use crate::browse;
use crate::develop::Surroundings;
use crate::develop::compare::CandidatePhoto;
use crate::library::LibraryController;
use crate::library::culling::CullCommand;
use crate::library::sequence::{PhotoSequence, SequenceEntry};
use crate::{AppWindow, Editor, LibraryState};

/// Shift+Left/Right: `side` (0 left, 1 right) becomes the active one;
/// Tab (`None`): the other side.
pub fn switch_side(editor: &Editor, side: Option<usize>) {
    if editor.comparing() {
        let pane = side.unwrap_or(1 - editor.develop.active_pane());
        editor.develop.set_active_pane(pane.min(1));
    }
}

/// L: links or unlinks the two views' zoom and pan (toggles without
/// `linked`).
pub fn link(editor: &Editor, linked: Option<bool>) {
    if editor.comparing() {
        let linked = linked.unwrap_or(!editor.develop.linked());
        editor.develop.set_linked(linked);
    }
}

/// C: starts a comparison (in the grid or Develop).
pub fn toggle(app: &AppWindow, library: &RefCell<LibraryController>, editor: &Editor) {
    if editor.comparing() {
        return;
    }
    let pair = if app.global::<LibraryState>().get_active() {
        grid_pair(library)
    } else {
        // The open photo, even when the filter hides it.
        editor
            .edits
            .borrow()
            .version()
            .cloned()
            .ok_or_else(|| "Compare needs a photo in the archive".to_owned())
            .and_then(|select| {
                let candidate = neighbour_version(library, &select.photo)?;
                Ok((select, candidate))
            })
    };
    if let Err(error) = pair
        .and_then(|(select, candidate)| start_versions(app, library, editor, &select, &candidate))
    {
        report(app, library, error);
    }
}

fn grid_pair(library: &RefCell<LibraryController>) -> Result<(Version, Version), String> {
    let grid = library.borrow();
    let sequence = grid.sequence();
    let mut selected = grid
        .selected_cell_ids()
        .into_iter()
        .filter(|(photo, _)| developable(&sequence, photo).is_some());
    let resolve = |(photo, version): (PhotoId, Option<VersionId>)| match version {
        Some(id) => grid
            .version(&id)?
            .ok_or_else(|| format!("version {id} is not in this archive")),
        None => grid.current_version(&photo),
    };
    let select = resolve(
        selected
            .next()
            .ok_or_else(|| "Compare needs a photo in the archive".to_owned())?,
    )?;
    let candidate = match selected.next() {
        Some(look) => resolve(look)?,
        None => neighbour_version(library, &select.photo)?,
    };
    Ok((select, candidate))
}

fn neighbour_version(
    library: &RefCell<LibraryController>,
    photo: &PhotoId,
) -> Result<Version, String> {
    let candidate =
        neighbour(library, photo).ok_or_else(|| "Nothing to compare with".to_owned())?;
    library.borrow().current_version(&candidate)
}

pub(crate) fn start_versions(
    app: &AppWindow,
    library: &RefCell<LibraryController>,
    editor: &Editor,
    select: &Version,
    candidate: &Version,
) -> Result<(), String> {
    if select.id == candidate.id {
        return Err("Choose two different versions to compare".to_owned());
    }
    let photo = library.borrow().version_photo(&candidate.id)?;
    if let Some(reason) = LibraryController::develop_blocker(&photo)
        .or_else(|| library.borrow().trash_blocker(&photo.id))
    {
        return Err(reason);
    }
    editor.version_edits(&candidate.id)?;
    editor.finish_crop();
    editor.finish_spots();
    editor.finish_masks();
    // From the Loupe, Compare replaces it; ending returns to the grid or
    // Develop (#190).
    app.global::<crate::LoupeState>().set_active(false);
    browse::show_version(app, library, editor, select)?;
    show_candidate(library, editor, candidate, photo.path)?;
    crate::layout::sync(app);
    Ok(())
}

/// Ends the comparison; the select stays open, for Develop.
pub fn end(library: &RefCell<LibraryController>, editor: &Editor) {
    if editor.candidate.borrow_mut().take().is_none() {
        return;
    }
    library.borrow_mut().set_compare_photo(None);
    let sequence = library.borrow().sequence();
    let prefetch = browse::open_index(&sequence, editor)
        .map(|index| browse::surroundings(&sequence, index, true, editor).prefetch)
        .unwrap_or_default();
    editor.develop.set_candidate(None, prefetch);
    if let Some(app) = editor.app.upgrade() {
        crate::layout::sync(&app);
    }
}

/// Esc, G or C: ends the comparison and returns to the grid with the two
/// photos (or versions) selected (the select current).
pub fn to_grid(app: &AppWindow, library: &RefCell<LibraryController>, editor: &Editor) {
    let pair: Vec<(PhotoId, VersionId)> = editor
        .edits
        .borrow()
        .version()
        .cloned()
        .into_iter()
        .chain(editor.candidate_version())
        .map(|version| (version.photo, version.id))
        .collect();
    end(library, editor);
    library.borrow_mut().select_looks(&pair);
    browse::show_grid(app, library);
}

/// D: ends the comparison and opens the active side in Develop (the
/// candidate swaps to the left first, without a decode).
pub fn develop(app: &AppWindow, library: &RefCell<LibraryController>, editor: &Editor) {
    if !editor.comparing() {
        return;
    }
    if editor.develop.active_pane() == 1 {
        swap(app, library, editor);
    }
    end(library, editor);
    if let Some(open) = open_photo(editor) {
        library.borrow_mut().select_id(&open);
    }
    app.invoke_focus_current();
}

/// Left/Right while comparing: the next or previous candidate.
pub fn advance(
    app: &AppWindow,
    library: &RefCell<LibraryController>,
    editor: &Editor,
    forward: bool,
) {
    let (Some(select), Some(candidate)) = (open_photo(editor), editor.candidate()) else {
        return;
    };
    match next_candidate(library, &select, &candidate, forward) {
        Some(next) => bring_in(library, editor, &next),
        None => report(
            app,
            library,
            format!(
                "No {} photo to compare",
                if forward { "later" } else { "earlier" }
            ),
        ),
    }
}

/// S: the candidate becomes the open photo (for editing) and the open
/// photo the candidate. Both views move as they are, with no decode.
pub fn swap(app: &AppWindow, library: &RefCell<LibraryController>, editor: &Editor) {
    let (Some(select), Some(candidate)) = (
        editor.edits.borrow().version().cloned(),
        editor.candidate_version(),
    ) else {
        return;
    };
    let (Some(select_path), Some(candidate_path)) =
        (editor.photo(), editor.develop.candidate_path())
    else {
        return;
    };
    let pane = editor.develop.active_pane();
    *editor.candidate.borrow_mut() = Some(select.clone());
    let mut around = surroundings(library, editor, &candidate.photo, (&select, &select_path));
    library.borrow_mut().select_id(&candidate.photo);
    around.set_thumbnail(browse::version_thumbnail(
        library,
        &candidate.photo,
        Some(&candidate),
    ));
    around.offline = is_offline(library, &candidate.photo).then(|| candidate.photo.clone());
    around.version = Some(candidate);
    browse::develop(app, library, editor, &candidate_path, around);
    if let Err(error) = show_candidate(library, editor, &select, select_path) {
        end(library, editor);
        report(app, library, error);
        return;
    }
    editor.develop.set_active_pane(1 - pane);
}

/// Return: flags the active side Picked, keeps it on the left and brings
/// in the next candidate after both.
pub fn pick(app: &AppWindow, library: &RefCell<LibraryController>, editor: &Editor) {
    let (Some(select), Some(candidate)) = (open_photo(editor), editor.candidate()) else {
        return;
    };
    let candidate_won = editor.develop.active_pane() == 1;
    let winner = if candidate_won { &candidate } else { &select };
    // Look ahead first: a filter may hide the pair once culled.
    let sequence = library.borrow().sequence();
    let furthest = [&select, &candidate]
        .into_iter()
        .max_by_key(|id| sequence.position(id))
        .cloned()
        .unwrap_or_else(|| candidate.clone());
    let next = next_candidate(library, &select, &furthest, true).filter(|next| next != &candidate);
    // Picked even if it already was: Return never toggles a pick off (#314).
    let culled = library.borrow_mut().cull(
        std::slice::from_ref(winner),
        CullCommand::SetFlag(Flag::Picked),
        false,
    );
    if let Err(error) = culled {
        eprintln!("lysarkiv warning: {error}");
        app.set_status_label(error.into());
        return;
    }
    if candidate_won {
        swap(app, library, editor);
    }
    match next {
        Some(next) => bring_in(library, editor, &next),
        None => report(app, library, "Picked; no later photo to compare".to_owned()),
    }
    editor.develop.set_active_pane(0);
}

/// A culling key while comparing: applies to the active side, without
/// auto-advance.
pub fn cull(
    app: &AppWindow,
    library: &RefCell<LibraryController>,
    editor: &Editor,
    command: CullCommand,
) {
    let target = if editor.develop.active_pane() == 1 {
        editor.candidate()
    } else {
        open_photo(editor)
    };
    let Some(target) = target else {
        return;
    };
    let culled = library
        .borrow_mut()
        .cull(std::slice::from_ref(&target), command, false);
    if let Err(error) = culled {
        eprintln!("lysarkiv warning: {error}");
        app.set_status_label(error.into());
    }
}

/// What Develop prepares around `select` while comparing it with
/// `candidate` (its id and file): the candidate (kept if it is
/// prefetched) and the next candidates either way.
pub fn surroundings(
    library: &RefCell<LibraryController>,
    editor: &Editor,
    select: &PhotoId,
    candidate: (&Version, &Path),
) -> Surroundings {
    let (mut prefetch, mut standins) = prepare(
        library,
        editor,
        next_photos(library, editor, select, &candidate.0.photo),
    );
    if let Ok(edits) = editor.version_edits(&candidate.0.id) {
        let request =
            PhotoRequest::new(candidate.1, edits).with_version(Some(candidate.0.id.as_str()));
        standins.insert(0, standin_of(&request));
        if !is_offline(library, &candidate.0.photo) {
            prefetch.insert(0, request);
        }
    }
    Surroundings {
        standins,
        prefetch,
        thumbnail: None,
        developed_thumbnail: false,
        offline: None,
        network: false,
        version: None,
        look: None,
        edited: false,
    }
}

/// What to prefetch of `photos` (those whose original is online) and the
/// stand-ins of all of them (an offline one's is its offline preview).
fn prepare(
    library: &RefCell<LibraryController>,
    editor: &Editor,
    photos: Vec<(PhotoId, PathBuf)>,
) -> (Vec<PhotoRequest>, Vec<StandinRequest>) {
    let mut prefetch = Vec::new();
    let mut standins = Vec::new();
    for (id, path) in photos {
        let Some((version, edits)) = editor.stored_look(&id) else {
            continue;
        };
        let request = PhotoRequest::new(path, edits).with_version(Some(version.id.as_str()));
        standins.push(standin_of(&request));
        if !is_offline(library, &id) {
            prefetch.push(request);
        }
    }
    (prefetch, standins)
}

/// Whether `id` shows read-only, never decoded: its original is offline
/// (#227, step 3) or unsupported (#282).
fn is_offline(library: &RefCell<LibraryController>, id: &PhotoId) -> bool {
    library
        .borrow()
        .row(id)
        .is_some_and(LibraryController::read_only)
}

/// A prefetched photo's stand-in, framed by its edits.
fn standin_of(request: &PhotoRequest) -> StandinRequest {
    StandinRequest::new(request.path.clone(), request.edits.geometry)
        .with_version(request.version.as_deref())
}

/// The candidates after and before `candidate`, with their files.
fn next_photos(
    library: &RefCell<LibraryController>,
    editor: &Editor,
    select: &PhotoId,
    candidate: &PhotoId,
) -> Vec<(PhotoId, PathBuf)> {
    [true, false]
        .into_iter()
        .filter_map(|forward| next_candidate(library, select, candidate, forward))
        .filter_map(|id| {
            let path = path_of(library, editor, &id)?;
            Some((id, path))
        })
        .collect()
}

/// Shows the candidate `id`.
pub fn bring_in(library: &RefCell<LibraryController>, editor: &Editor, id: &PhotoId) {
    let version = library.borrow().current_version(id);
    match version {
        Ok(version) => bring_in_version(library, editor, &version),
        Err(error) => {
            if let Some(app) = editor.app.upgrade() {
                report(&app, library, error);
            }
        }
    }
}

pub(crate) fn bring_in_version(
    library: &RefCell<LibraryController>,
    editor: &Editor,
    version: &Version,
) {
    if let Some(path) = path_of(library, editor, &version.photo)
        && let Err(error) = show_candidate(library, editor, version, path)
        && let Some(app) = editor.app.upgrade()
    {
        report(&app, library, error);
    }
}

/// Shows `candidate` (`path`) in the compare pane and prefetches the next
/// ones.
fn show_candidate(
    library: &RefCell<LibraryController>,
    editor: &Editor,
    candidate: &Version,
    path: PathBuf,
) -> Result<(), String> {
    let Some(select) = open_photo(editor) else {
        return Err("Open a version before comparing".to_owned());
    };
    let settings = editor.version_settings(&candidate.id)?;
    let edits = settings
        .to_edit_parameters()
        .map_err(|error| error.to_string())?;
    *editor.candidate.borrow_mut() = Some(candidate.clone());
    let (prefetch, standins) = prepare(
        library,
        editor,
        next_photos(library, editor, &select, &candidate.photo),
    );
    let thumbnail = browse::version_thumbnail(library, &candidate.photo, Some(candidate));
    let offline = LibraryController::read_only(&library.borrow().version_photo(&candidate.id)?);
    let photo = CandidatePhoto {
        path,
        version: candidate.clone(),
        edits,
        offline,
        standins,
        developed_thumbnail: thumbnail.as_ref().is_some_and(|thumbnail| thumbnail.1),
        thumbnail: thumbnail.map(|thumbnail| thumbnail.0),
        edited: library_index::shows_develop_edits(&settings),
        look: Some(crate::develop::standins::look_of(&settings)),
    };
    library
        .borrow_mut()
        .set_compare_photo(Some(candidate.photo.clone()));
    editor.develop.set_candidate(Some(photo), prefetch);
    Ok(())
}

fn open_photo(editor: &Editor) -> Option<PhotoId> {
    editor.edits.borrow().photo_id().cloned()
}

/// The file of a photo of the sequence, or of the open photo or the
/// candidate when the filter hides them.
fn path_of(library: &RefCell<LibraryController>, editor: &Editor, id: &PhotoId) -> Option<PathBuf> {
    let sequence = library.borrow().sequence();
    if let Some(entry) = developable(&sequence, id) {
        return Some(entry.path.clone());
    }
    if open_photo(editor).as_ref() == Some(id) {
        return editor.photo();
    }
    if editor.candidate().as_ref() == Some(id) {
        return editor.develop.candidate_path();
    }
    None
}

fn developable<'a>(sequence: &'a PhotoSequence, id: &PhotoId) -> Option<&'a SequenceEntry> {
    sequence
        .get(sequence.position(id)?)
        .filter(|entry| entry.developable)
}

/// The photo to compare `id` with: the next developable one, or the
/// previous one at the end.
fn neighbour(library: &RefCell<LibraryController>, id: &PhotoId) -> Option<PhotoId> {
    browse::next_in_sequence(library, id, true)
        .or_else(|| browse::next_in_sequence(library, id, false))
}

/// The nearest developable photo after (`forward`) or before `from` that
/// is not `select`, whether or not the filter shows `from`.
fn next_candidate(
    library: &RefCell<LibraryController>,
    select: &PhotoId,
    from: &PhotoId,
    forward: bool,
) -> Option<PhotoId> {
    skip_select(select, from, |at| {
        browse::next_in_sequence(library, at, forward)
    })
}

/// Steps from `from` with `step` until a photo other than `select`.
fn skip_select(
    select: &PhotoId,
    from: &PhotoId,
    step: impl Fn(&PhotoId) -> Option<PhotoId>,
) -> Option<PhotoId> {
    let mut at = step(from)?;
    while &at == select {
        at = step(&at)?;
    }
    Some(at)
}

fn report(app: &AppWindow, library: &RefCell<LibraryController>, message: String) {
    if app.global::<LibraryState>().get_active() {
        library.borrow_mut().report(message);
    } else {
        app.set_status_label(message.into());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sequence(developable: &[bool]) -> PhotoSequence {
        let entries = developable
            .iter()
            .enumerate()
            .map(|(index, developable)| SequenceEntry {
                id: PhotoId::from_catalog(index.to_string()),
                version: None,
                path: PathBuf::from(format!("/photos/{index}.raf")),
                developable: *developable,
                offline: false,
                network: false,
            })
            .collect();
        PhotoSequence::new(entries, 1)
    }

    fn id(index: usize) -> PhotoId {
        PhotoId::from_catalog(index.to_string())
    }

    #[test]
    fn candidates_skip_the_select_and_photos_that_cannot_be_developed() {
        let photos = sequence(&[true, true, false, true, true]);
        let next = |select, from, forward| {
            skip_select(&id(select), &id(from), |at| {
                photos
                    .next_developable(at, forward)
                    .map(|entry| entry.id.clone())
            })
        };
        assert_eq!(next(0, 1, true), Some(id(3)), "2 is offline");
        assert_eq!(next(3, 1, true), Some(id(4)), "3 is the select");
        assert_eq!(next(0, 1, false), None, "0 is the select");
        assert_eq!(next(4, 3, true), None, "the end");
        assert_eq!(next(1, 0, true), Some(id(3)));
    }
}
