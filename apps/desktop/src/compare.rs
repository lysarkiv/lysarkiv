//! Comparing two photos side by side (#57): the photo open in Develop (the
//! *select*, left) and a *candidate* (right), both from the Library's
//! [`PhotoSequence`].
//!
//! C starts a comparison: from the grid, of the first two selected photos
//! (or the selected one and the next), from Develop, of the open photo and
//! the next. While comparing, Left/Right bring in the next or previous
//! candidate (skipping the select), S swaps the sides (the candidate opens
//! for editing), Tab switches the active side, L links or unlinks zoom
//! and pan, culling keys cull the active side, and Return picks the active
//! side (flags it Picked), keeps the winner on the left and brings in the
//! next candidate. C or Esc ends the comparison; G returns to the grid.
//!
//! The rendering side is [`crate::develop::compare`].

use std::cell::RefCell;
use std::path::{Path, PathBuf};

use catalog_sqlite::{Flag, PhotoId};
use image_domain::EditParameters;
use preview_service::develop::PhotoRequest;
use preview_service::standin::StandinRequest;
use slint::ComponentHandle;

use crate::browse;
use crate::develop::Surroundings;
use crate::develop::compare::CandidatePhoto;
use crate::edits::EditController;
use crate::library::LibraryController;
use crate::library::culling::CullCommand;
use crate::library::sequence::{PhotoSequence, SequenceEntry};
use crate::{AppWindow, Editor, LibraryState};

/// Tab: the other side becomes the active one.
pub fn switch_side(editor: &Editor) {
    if editor.comparing() {
        let pane = editor.develop.active_pane();
        editor.develop.set_active_pane(1 - pane);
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

/// C: starts or ends a comparison.
pub fn toggle(app: &AppWindow, library: &RefCell<LibraryController>, editor: &Editor) {
    if editor.comparing() {
        end(library, editor);
        return;
    }
    let in_grid = app.global::<LibraryState>().get_active();
    let pair = if in_grid {
        let sequence = library.borrow().sequence();
        let selected: Vec<PhotoId> = library
            .borrow()
            .selection_ids()
            .into_iter()
            .filter(|id| developable(&sequence, id).is_some())
            .collect();
        match selected.as_slice() {
            [first, second, ..] => Some((first.clone(), Some(second.clone()))),
            [only] => Some((only.clone(), neighbour(library, only))),
            [] => None,
        }
    } else {
        // The open photo, even when the filter hides it.
        open_photo(editor).map(|open| {
            let candidate = neighbour(library, &open);
            (open, candidate)
        })
    };
    match pair {
        Some((select, Some(candidate))) => start(app, library, editor, &select, &candidate),
        Some((_, None)) => report(app, library, "Nothing to compare with".to_owned()),
        None => report(
            app,
            library,
            "Compare needs a photo of the Library".to_owned(),
        ),
    }
}

/// Opens `select` in Develop (unless it is open) with `candidate` beside
/// it.
pub fn start(
    app: &AppWindow,
    library: &RefCell<LibraryController>,
    editor: &Editor,
    select: &PhotoId,
    candidate: &PhotoId,
) {
    let Some(path) = path_of(library, editor, candidate) else {
        return;
    };
    editor.finish_crop();
    *editor.candidate.borrow_mut() = Some(candidate.clone());
    if open_photo(editor).as_ref() != Some(select) {
        browse::step_to(app, library, editor, select);
    }
    show_candidate(library, editor, candidate, path);
}

/// Ends the comparison; the open photo stays in Develop.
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
    let (Some(select), Some(candidate)) = (open_photo(editor), editor.candidate()) else {
        return;
    };
    let (Some(select_path), Some(candidate_path)) =
        (editor.photo(), editor.develop.candidate_path())
    else {
        return;
    };
    let pane = editor.develop.active_pane();
    *editor.candidate.borrow_mut() = Some(select.clone());
    let mut around = surroundings(library, editor, &candidate, (&select, &select_path));
    library.borrow_mut().select_id(&candidate);
    around.set_thumbnail(library.borrow_mut().thumbnail(&candidate));
    browse::develop(app, library, editor, &candidate_path, around);
    show_candidate(library, editor, &select, select_path);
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
    let culled = library.borrow_mut().cull(
        std::slice::from_ref(winner),
        CullCommand::Flag(Flag::Picked),
        false,
    );
    if let Err(error) = culled {
        eprintln!("photo-workflow warning: {error}");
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
        eprintln!("photo-workflow warning: {error}");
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
    candidate: (&PhotoId, &Path),
) -> Surroundings {
    let mut photos = vec![(candidate.0.clone(), candidate.1.to_path_buf())];
    photos.extend(next_photos(library, editor, select, candidate.0));
    let prefetch: Vec<PhotoRequest> = photos
        .into_iter()
        .map(|(id, path)| PhotoRequest::new(path, edits_of(editor, &id)))
        .collect();
    Surroundings {
        standins: prefetch.iter().map(standin_of).collect(),
        prefetch,
        thumbnail: None,
        developed_thumbnail: false,
    }
}

/// A prefetched photo's stand-in, framed by its edits.
fn standin_of(request: &PhotoRequest) -> StandinRequest {
    StandinRequest::new(request.path.clone(), request.edits.geometry)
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
    if let Some(path) = path_of(library, editor, id) {
        show_candidate(library, editor, id, path);
    }
}

/// Shows `candidate` (`path`) in the compare pane and prefetches the next
/// ones.
fn show_candidate(
    library: &RefCell<LibraryController>,
    editor: &Editor,
    candidate: &PhotoId,
    path: PathBuf,
) {
    let Some(select) = open_photo(editor) else {
        return;
    };
    *editor.candidate.borrow_mut() = Some(candidate.clone());
    let prefetch: Vec<PhotoRequest> = next_photos(library, editor, &select, candidate)
        .into_iter()
        .map(|(id, path)| PhotoRequest::new(path, edits_of(editor, &id)))
        .collect();
    let thumbnail = library.borrow_mut().thumbnail(candidate);
    let photo = CandidatePhoto {
        path,
        edits: edits_of(editor, candidate),
        standins: prefetch.iter().map(standin_of).collect(),
        developed_thumbnail: thumbnail.as_ref().is_some_and(|thumbnail| thumbnail.1),
        thumbnail: thumbnail.map(|thumbnail| thumbnail.0),
    };
    library
        .borrow_mut()
        .set_compare_photo(Some(candidate.clone()));
    editor.develop.set_candidate(Some(photo), prefetch);
}

/// A photo's stored edits, or neutral ones when the catalog cannot be read.
fn edits_of(editor: &Editor, photo: &PhotoId) -> EditParameters {
    editor.stored_edits(photo).unwrap_or_else(|| {
        EditController::unsaved("")
            .edit_parameters()
            .expect("neutral develop settings are valid")
    })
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
                path: PathBuf::from(format!("/photos/{index}.raf")),
                developable: *developable,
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
