//! Library ↔ Develop: connects the Library's callbacks to the controller
//! and switches the one window between the grid and Develop. Culling keys
//! and the Photo menu apply to the grid selection in the Library and to
//! the open photo in Develop.

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use slint::ComponentHandle;

use crate::library::culling::CullCommand;
use crate::library::sequence::SequenceEntry;
use crate::library::{KeyAction, LibraryController, picker};
use crate::{AppWindow, CullState, Editor, LibraryState};

pub fn install_callbacks(
    app: &AppWindow,
    library: &Rc<RefCell<LibraryController>>,
    editor: &Rc<Editor>,
) {
    let state = app.global::<LibraryState>();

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

    let (weak, controller) = (app.as_weak(), Rc::clone(library));
    culling.on_undo(move || {
        let undone = controller.borrow_mut().undo_culling();
        report_culling(
            &weak,
            &controller,
            undone.map(|label| label.map(|l| format!("Undid {l}"))),
        );
    });

    let (weak, controller) = (app.as_weak(), Rc::clone(library));
    culling.on_redo(move || {
        let redone = controller.borrow_mut().redo_culling();
        report_culling(
            &weak,
            &controller,
            redone.map(|label| label.map(|l| format!("Redid {l}"))),
        );
    });

    let (weak, controller) = (app.as_weak(), Rc::clone(library));
    state.on_show_grid(move || {
        if let Some(app) = weak.upgrade() {
            show_grid(&app, &controller);
        }
    });

    let (weak, controller) = (app.as_weak(), Rc::clone(library));
    state.on_open_folder(move || {
        let Some(app) = weak.upgrade() else {
            return;
        };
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

    let (weak, controller) = (app.as_weak(), Rc::clone(library));
    state.on_open_recent(move |path| {
        if let Some(app) = weak.upgrade() {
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
    let photo = editor.edits.borrow().photo_id().cloned();
    let Some(photo) = photo else {
        app.set_status_label("Culling is unavailable: this photo is not in the catalog".into());
        return;
    };
    let culled = library
        .borrow_mut()
        .cull(std::slice::from_ref(&photo), command, shift);
    match culled {
        Ok(culled) if culled.advance => {
            let next = library
                .borrow()
                .sequence()
                .next_developable(&photo, true)
                .cloned();
            if let Some(next) = next {
                develop_entry(app, library, editor, &next);
            }
        }
        Ok(_) => {}
        Err(error) => {
            eprintln!("photo-workflow warning: {error}");
            app.set_status_label(error.into());
        }
    }
}

/// Moves Develop to another photo of the sequence, keeping the grid
/// selection on it. The one place a Develop step opens a photo, so the
/// stepping path from #52 can take over here.
fn develop_entry(
    app: &AppWindow,
    library: &RefCell<LibraryController>,
    editor: &Editor,
    entry: &SequenceEntry,
) {
    library.borrow_mut().select_id(&entry.id);
    show_photo(app, library, editor, &entry.path);
}

fn report_culling(
    app: &slint::Weak<AppWindow>,
    library: &RefCell<LibraryController>,
    outcome: Result<Option<String>, String>,
) {
    let message = match outcome {
        Ok(Some(message)) => message,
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
    show_photo(app, library, editor, &photo.path);
}

/// Shows `path` in Develop. Returning to a photo that is still open keeps
/// its worker and rendered frame instead of decoding it again.
pub fn show_photo(
    app: &AppWindow,
    library: &RefCell<LibraryController>,
    editor: &Editor,
    path: &Path,
) {
    app.global::<LibraryState>().set_active(false);
    if editor.photo().as_deref() != Some(path) {
        editor.open_photo(path);
    }
    let photo = editor.edits.borrow().photo_id().cloned();
    library.borrow_mut().set_develop_photo(photo);
    app.invoke_focus_current();
    crate::window_chrome::check(app, "develop");
}
