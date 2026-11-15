//! Library ↔ Develop: connects the Library's callbacks to the controller
//! and switches the one window between the grid and Develop.

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use slint::ComponentHandle;

use crate::library::{KeyAction, LibraryController, picker};
use crate::{AppWindow, Editor, LibraryState};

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
    state.on_tile_clicked(move |index| {
        if let Ok(index) = usize::try_from(index) {
            controller.borrow_mut().select_index(index);
        }
    });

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
    state.on_grid_key(move |text| {
        let action = controller.borrow_mut().key(&text);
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
    show_photo(app, editor, &photo.path);
}

/// Shows `path` in Develop. Returning to a photo that is still open keeps
/// its worker and rendered frame instead of decoding it again.
pub fn show_photo(app: &AppWindow, editor: &Editor, path: &Path) {
    app.global::<LibraryState>().set_active(false);
    if editor.photo().as_deref() != Some(path) {
        editor.open_photo(path);
    }
    app.invoke_focus_current();
    crate::window_chrome::check(app, "develop");
}
