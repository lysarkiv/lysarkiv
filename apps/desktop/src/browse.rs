//! Library ↔ Develop: connects the Library's callbacks to the controller
//! and switches the one window between the grid and Develop. Culling keys
//! and the Photo menu apply to the grid selection in the Library and to
//! the open photo in Develop. Develop steps through the Library's
//! [`PhotoSequence`] with [`step_to`]. While two photos are compared
//! (#57, [`crate::compare`]), stepping brings in another candidate and
//! culling applies to the active side.

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use catalog_sqlite::PhotoId;
use preview_service::develop::{PhotoRequest, PoolConfig, prefetch_offsets};
use slint::ComponentHandle;

use crate::develop::Surroundings;
use crate::develop::standins::STANDIN_NEIGHBOURS;
use crate::library::culling::CullCommand;
use crate::library::filter::FilterChange;
use crate::library::sequence::PhotoSequence;
use crate::library::{KeyAction, LibraryController, Undone, picker};
use crate::{AppWindow, CullState, DevelopInput, Editor, FilmstripState, LibraryState};
use preview_service::standin::StandinRequest;

pub fn install_callbacks(
    app: &AppWindow,
    library: &Rc<RefCell<LibraryController>>,
    editor: &Rc<Editor>,
) {
    let state = app.global::<LibraryState>();
    crate::compare::install(app, library, editor);

    let controller = Rc::downgrade(library);
    editor.set_framing_listener(move |photo, geometry| {
        let Some(library) = controller.upgrade() else {
            return;
        };
        // A Library action may be running (and committing a crop first);
        // the thumbnail can follow once it is done.
        if let Ok(mut library) = library.try_borrow_mut() {
            library.set_geometry(photo, geometry);
            return;
        }
        let photo = photo.clone();
        slint::Timer::single_shot(std::time::Duration::ZERO, move || {
            library.borrow_mut().set_geometry(&photo, geometry);
        });
    });

    let controller = Rc::clone(library);
    state.on_wake(move || controller.borrow_mut().drain());

    let controller = Rc::clone(library);
    state.on_viewport_changed(move |width, height, scroll| {
        controller
            .borrow_mut()
            .viewport_changed(width, height, scroll);
    });

    let controller = Rc::clone(library);
    state.on_tile_clicked(move |index, extend, toggle| {
        if let Ok(index) = usize::try_from(index) {
            controller.borrow_mut().click(index, extend, toggle);
        }
    });

    let controller = Rc::clone(library);
    state.on_select_all(move || controller.borrow_mut().select_all());

    let (weak, controller, develop) = (app.as_weak(), Rc::clone(library), Rc::clone(editor));
    state.on_tile_activated(move |index| {
        let Some(app) = weak.upgrade() else {
            return;
        };
        if let Ok(index) = usize::try_from(index) {
            controller.borrow_mut().select_index(index);
            show_selected(&app, &controller, &develop);
        }
    });

    let (weak, controller, develop) = (app.as_weak(), Rc::clone(library), Rc::clone(editor));
    state.on_grid_key(move |text, shift| {
        if slint::SharedString::from(slint::platform::Key::Escape) == text {
            return controller.borrow_mut().collapse_selection();
        }
        if CullCommand::from_key_text(&text).is_some() {
            cull_selection(&controller, &text, shift);
            return true;
        }
        if text.eq_ignore_ascii_case("c") {
            return weak
                .upgrade()
                .is_some_and(|app| crate::compare::key(&app, &controller, &develop, &text, shift));
        }
        let action = controller.borrow_mut().key(&text, shift);
        match action {
            KeyAction::Ignored => false,
            KeyAction::Handled => true,
            KeyAction::OpenDevelop => {
                if let Some(app) = weak.upgrade() {
                    show_selected(&app, &controller, &develop);
                }
                true
            }
        }
    });

    let controller = Rc::clone(library);
    state.on_filter_changed(move |kind, value| {
        if let Some(change) = FilterChange::from_ui(&kind, value) {
            controller.borrow_mut().change_filter(change);
        }
    });

    let filmstrip = app.global::<FilmstripState>();
    let controller = Rc::clone(library);
    filmstrip.on_viewport_changed(move |width, scroll| {
        controller
            .borrow_mut()
            .strip_viewport_changed(width, scroll);
    });

    let (weak, controller, develop) = (app.as_weak(), Rc::clone(library), Rc::clone(editor));
    filmstrip.on_clicked(move |index| {
        let (Some(app), Ok(index)) = (weak.upgrade(), usize::try_from(index)) else {
            return;
        };
        open_strip_photo(&app, &controller, &develop, index);
    });

    let culling = app.global::<CullState>();
    let (weak, controller, develop) = (app.as_weak(), Rc::clone(library), Rc::clone(editor));
    culling.on_key(move |text, shift| {
        if CullCommand::from_key_text(&text).is_none() {
            return false;
        }
        let Some(app) = weak.upgrade() else {
            return true;
        };
        if app.global::<LibraryState>().get_active() {
            cull_selection(&controller, &text, shift);
        } else {
            cull_develop_photo(&app, &controller, &develop, &text, shift);
        }
        true
    });

    // The Library's undo stack: culling, and settings pasted or synced
    // onto several photos (#58).
    let (weak, controller, develop) = (app.as_weak(), Rc::clone(library), Rc::clone(editor));
    culling.on_undo(move || {
        // An open crop commits first, so a group step skips its photo.
        develop.finish_crop();
        let undone = controller.borrow_mut().undo();
        report_library_step(&weak, &controller, &develop, undone, "Undid");
    });

    let (weak, controller, develop) = (app.as_weak(), Rc::clone(library), Rc::clone(editor));
    culling.on_redo(move || {
        // An open crop commits first, so a group step skips its photo.
        develop.finish_crop();
        let redone = controller.borrow_mut().redo();
        report_library_step(&weak, &controller, &develop, redone, "Redid");
    });

    let (weak, controller, develop) = (app.as_weak(), Rc::clone(library), Rc::clone(editor));
    app.global::<DevelopInput>().on_step(move |delta| {
        if let Some(app) = weak.upgrade() {
            step(&app, &controller, &develop, delta as isize);
        }
    });

    let (weak, controller, develop) = (app.as_weak(), Rc::clone(library), Rc::clone(editor));
    state.on_show_grid(move || {
        if let Some(app) = weak.upgrade() {
            develop.finish_crop();
            crate::compare::end(&controller, &develop);
            show_grid(&app, &controller);
        }
    });

    let (weak, controller, develop) = (app.as_weak(), Rc::clone(library), Rc::clone(editor));
    state.on_open_folder(move || {
        let Some(app) = weak.upgrade() else {
            return;
        };
        crate::compare::end(&controller, &develop);
        match picker::pick_folder() {
            Ok(Some(folder)) => open_folder(&app, &controller, &folder),
            Ok(None) => {}
            Err(error) => {
                eprintln!("photo-workflow warning: {error}");
                controller.borrow_mut().report(error);
                show_grid(&app, &controller);
            }
        }
    });

    let (weak, controller, develop) = (app.as_weak(), Rc::clone(library), Rc::clone(editor));
    state.on_open_recent(move |path| {
        if let Some(app) = weak.upgrade() {
            crate::compare::end(&controller, &develop);
            open_folder(&app, &controller, Path::new(path.as_str()));
        }
    });
}

/// Culls the grid selection; a failure goes to the status line.
fn cull_selection(library: &RefCell<LibraryController>, text: &str, shift: bool) {
    let culled = library.borrow_mut().cull_key(text, shift);
    if let Err(error) = culled {
        eprintln!("photo-workflow warning: {error}");
        library.borrow_mut().report(error);
    }
}

/// Culls the photo open in Develop and, with auto-advance, opens the next
/// developable photo of the Library's sequence.
fn cull_develop_photo(
    app: &AppWindow,
    library: &RefCell<LibraryController>,
    editor: &Editor,
    text: &str,
    shift: bool,
) {
    let Some(command) = CullCommand::from_key_text(text) else {
        return;
    };
    if editor.comparing() {
        crate::compare::cull(app, library, editor, command);
        return;
    }
    let photo = editor.edits.borrow().photo_id().cloned();
    let Some(photo) = photo else {
        app.set_status_label("Culling is unavailable: this photo is not in the catalog".into());
        return;
    };
    // Look ahead first: the photo may leave a filtered sequence.
    let next = next_in_sequence(library, &photo, true);
    let culled = library
        .borrow_mut()
        .cull(std::slice::from_ref(&photo), command, shift);
    match culled {
        Ok(culled) if culled.advance => {
            if let Some(next) = next {
                step_to(app, library, editor, &next);
            }
        }
        Ok(_) => {}
        Err(error) => {
            eprintln!("photo-workflow warning: {error}");
            app.set_status_label(error.into());
        }
    }
}

/// Opens the filmstrip's photo at `index` (a sequence index) in Develop.
pub fn open_strip_photo(
    app: &AppWindow,
    library: &RefCell<LibraryController>,
    editor: &Editor,
    index: usize,
) {
    if let Some(blocker) = library.borrow().develop_blocker_at(index) {
        app.set_status_label(blocker.into());
        return;
    }
    let target = library
        .borrow()
        .sequence()
        .get(index)
        .map(|entry| entry.id.clone());
    if let Some(target) = target {
        step_to(app, library, editor, &target);
    }
}

fn report_library_step(
    app: &slint::Weak<AppWindow>,
    library: &RefCell<LibraryController>,
    editor: &Editor,
    outcome: Result<Option<Undone>, String>,
    verb: &str,
) {
    let message = match outcome {
        Ok(Some(step)) => {
            crate::settings_changed(library, editor, &step.settings_changed);
            format!("{verb} {}", step.label)
        }
        Ok(None) => return,
        Err(error) => {
            eprintln!("photo-workflow warning: {error}");
            error
        }
    };
    let Some(app) = app.upgrade() else {
        return;
    };
    if app.global::<LibraryState>().get_active() {
        library.borrow_mut().report(message);
    } else {
        app.set_status_label(message.into());
    }
}

fn open_folder(app: &AppWindow, library: &RefCell<LibraryController>, folder: &Path) {
    let opened = library.borrow_mut().open_folder(folder);
    if let Err(error) = opened {
        eprintln!("photo-workflow warning: {error}");
        library.borrow_mut().report(error);
    }
    show_grid(app, library);
}

/// Shows the grid as it was left: same scroll position and selection.
pub fn show_grid(app: &AppWindow, library: &RefCell<LibraryController>) {
    app.global::<LibraryState>().set_active(true);
    library.borrow_mut().refresh();
    app.invoke_focus_current();
    crate::window_chrome::check(app, "library");
}

/// Opens the selected photo in Develop, unless it cannot be developed.
fn show_selected(app: &AppWindow, library: &RefCell<LibraryController>, editor: &Editor) {
    let Some(photo) = library.borrow().selected_photo().cloned() else {
        return;
    };
    if let Some(blocker) = LibraryController::develop_blocker(&photo) {
        library.borrow_mut().report(blocker);
        return;
    }
    step_to(app, library, editor, &photo.id);
}

/// Shows `path` in Develop with nothing prefetched around it (a photo
/// from the command line). Returning to a photo that is still open keeps
/// its worker and rendered frame instead of decoding it again.
pub fn show_photo(
    app: &AppWindow,
    library: &RefCell<LibraryController>,
    editor: &Editor,
    path: &Path,
) {
    develop(app, library, editor, path, Surroundings::default());
}

pub(crate) fn develop(
    app: &AppWindow,
    library: &RefCell<LibraryController>,
    editor: &Editor,
    path: &Path,
    around: Surroundings,
) {
    app.global::<LibraryState>().set_active(false);
    if editor.photo().as_deref() != Some(path) {
        editor.open_photo(path, around);
    }
    let photo = editor.edits.borrow().photo_id().cloned();
    library.borrow_mut().set_develop_photo(photo);
    app.invoke_focus_current();
    crate::window_chrome::check(app, "develop");
}

/// Left/Right in Develop: the nearest developable photo `delta`'s way in
/// the Library's sequence. Nothing happens past either end, or when the
/// open photo is not in the Library. A photo the filter hides steps from
/// where it would sit.
fn step(app: &AppWindow, library: &RefCell<LibraryController>, editor: &Editor, delta: isize) {
    if editor.comparing() {
        crate::compare::advance(app, library, editor, delta > 0);
        return;
    }
    let sequence = library.borrow().sequence();
    let target = match open_index(&sequence, editor) {
        Some(from) => sequence
            .next_developable(&sequence.entries()[from].id, delta > 0)
            .map(|entry| entry.id.clone()),
        None => {
            let open = editor.edits.borrow().photo_id().cloned();
            open.and_then(|open| next_in_sequence(library, &open, delta > 0))
        }
    };
    if let Some(target) = target {
        step_to(app, library, editor, &target);
    }
}

/// The next developable photo after `from` (or before it), whether or not
/// the filter shows `from` itself.
pub(crate) fn next_in_sequence(
    library: &RefCell<LibraryController>,
    from: &PhotoId,
    forward: bool,
) -> Option<PhotoId> {
    let library = library.borrow();
    let sequence = library.sequence();
    let entries = sequence.entries();
    let found = match library.sequence_gap(from) {
        None => sequence.next_developable(from, forward),
        Some(gap) if forward => entries[gap..].iter().find(|entry| entry.developable),
        Some(gap) => entries[..gap].iter().rev().find(|entry| entry.developable),
    };
    found.map(|entry| entry.id.clone())
}

/// Opens `target` of the Library's sequence in Develop and keeps the grid
/// selection on it: the one entry point for stepping (arrow keys, opening
/// from the grid, culling auto-advance, and later the filmstrip). It shows the
/// photo's stand-in at once and prefetches its neighbours in the direction
/// of travel first.
pub fn step_to(
    app: &AppWindow,
    library: &RefCell<LibraryController>,
    editor: &Editor,
    target: &PhotoId,
) {
    let sequence = library.borrow().sequence();
    let Some(index) = sequence.position(target) else {
        return;
    };
    let entry = &sequence.entries()[index];
    if !entry.developable {
        return;
    }
    let candidate = editor.candidate().zip(editor.develop.candidate_path());
    if let Some((candidate, path)) = &candidate {
        // Stepping onto the compare candidate swaps the sides.
        if candidate == target {
            crate::compare::swap(app, library, editor);
            return;
        }
        library.borrow_mut().select_id(target);
        let mut around = crate::compare::surroundings(library, editor, target, (candidate, path));
        around.thumbnail = library.borrow_mut().thumbnail(target);
        develop(app, library, editor, &entry.path, around);
        // Keep the candidate beside the new photo.
        crate::compare::bring_in(library, editor, candidate);
        return;
    }
    library.borrow_mut().select_id(target);
    let forward = open_index(&sequence, editor).is_none_or(|from| from <= index);
    let mut around = surroundings(&sequence, index, forward, editor);
    around.thumbnail = library.borrow_mut().thumbnail(target);
    develop(app, library, editor, &entry.path, around);
}

/// Where the photo open in Develop is in `sequence`: by catalog id, or by
/// path when its edits are not in the catalog.
pub(crate) fn open_index(sequence: &PhotoSequence, editor: &Editor) -> Option<usize> {
    let id = editor.edits.borrow().photo_id().cloned();
    id.and_then(|id| sequence.position(&id)).or_else(|| {
        let path = editor.photo()?;
        sequence
            .entries()
            .iter()
            .position(|entry| entry.path == path)
    })
}

/// The developable neighbours of `index` in prefetch order (the direction
/// of travel first): stand-ins for the nearest few, and RAW prefetch, under
/// their stored edits, for the nearest of those.
pub(crate) fn surroundings(
    sequence: &PhotoSequence,
    index: usize,
    forward: bool,
    editor: &Editor,
) -> Surroundings {
    let neighbours: Vec<_> = prefetch_offsets(STANDIN_NEIGHBOURS, forward)
        .into_iter()
        .filter_map(|offset| sequence.get(index.checked_add_signed(offset)?))
        .filter(|entry| entry.developable)
        .collect();
    let prefetch = neighbours
        .iter()
        .take(PoolConfig::default().neighbours)
        .filter_map(|entry| {
            let edits = editor.stored_edits(&entry.id)?;
            Some(PhotoRequest::new(entry.path.clone(), edits))
        })
        .collect();
    Surroundings {
        prefetch,
        standins: neighbours
            .iter()
            .map(|entry| {
                let geometry = editor.stored_geometry(&entry.id);
                StandinRequest::new(entry.path.clone(), geometry)
            })
            .collect(),
        thumbnail: None,
    }
}
