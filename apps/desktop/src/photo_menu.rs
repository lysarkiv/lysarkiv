//! The menu a right-click on a photo opens (#385). The photo becomes the
//! one the commands apply to, as a click would make it, unless they apply
//! to it already: a grid tile outside the selection is selected alone (as
//! in Finder; one inside keeps the whole selection), a filmstrip photo
//! opens (or, in Compare, its side becomes the active one), a survey photo
//! becomes active, and the press on a side of a comparison has already
//! made that side active. When the photo cannot become the target (it is
//! missing, say), no menu opens: the status line says why. The menu's
//! items run the Photo menu's commands (`ui/photo-menu.slint`).

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use catalog_sqlite::PhotoId;
use i_slint_core::window::WindowInner;
use slint::platform::{PointerEventButton, WindowEvent};
use slint::{ComponentHandle, LogicalPosition};

use crate::commands::collections::b_photos;
use crate::library::LibraryController;
use crate::{AppWindow, Commands, Editor, PhotoMenuState, browse};

/// Routes `PhotoMenuState.open` to [`open`], then shows the menu.
pub fn install(app: &AppWindow, library: &Rc<RefCell<LibraryController>>, editor: &Rc<Editor>) {
    let (weak, library, editor) = (app.as_weak(), Rc::clone(library), Rc::downgrade(editor));
    app.global::<PhotoMenuState>()
        .on_open(move |view, index, x, y| {
            let (Some(app), Some(editor)) = (weak.upgrade(), editor.upgrade()) else {
                return;
            };
            if !open(&app, &library, &editor, &view, index) {
                return;
            }
            app.invoke_show_photo_menu(x, y);
            // macOS shows a native menu, whose modal loop takes the
            // right button's release: the photo's TouchArea, which grabbed
            // the pointer on the press, would keep it (no hover, and the
            // next click going to it). Slint's own menu, as in the checks,
            // is a popup that gets the release itself.
            if WindowInner::from_pub(app.window())
                .active_popups()
                .is_empty()
            {
                release_press(&app, x, y);
            }
        });
}

/// Makes the photo at `index` of `view` the one the commands apply to,
/// and refreshes the items' enabled states. Returns whether the commands
/// now apply to it.
pub fn open(
    app: &AppWindow,
    library: &RefCell<LibraryController>,
    editor: &Editor,
    view: &str,
    index: i32,
) -> bool {
    refresh(app);
    // The press on a side of the stage has made it the active one.
    if view == "stage" {
        return true;
    }
    let Ok(index) = usize::try_from(index) else {
        return false;
    };
    let photo = match view {
        "survey" => library.borrow().survey_photos().get(index).cloned(),
        _ => library
            .borrow()
            .sequence()
            .get(index)
            .map(|entry| entry.id.clone()),
    };
    let Some(photo) = photo else {
        return false;
    };
    if targeted(app, library, editor, &photo) {
        return true;
    }
    let made = match view {
        "grid" => {
            library.borrow_mut().click(index, false, false);
            Ok(())
        }
        // A compared photo's side becomes the active one, without a swap.
        "strip" if compared_side(editor, &photo).is_some() => Ok(()),
        "strip" => browse::open_strip_photo(app, library, editor, index),
        "survey" => editor
            .commands
            .execute("survey.activate", &serde_json::json!({ "index": index }))
            .map_err(|error| error.to_string()),
        _ => Err(format!("unknown view {view}")),
    };
    if let Err(error) = made {
        eprintln!("photo-workflow warning: {error}");
        return false;
    }
    if let Some(side) = compared_side(editor, &photo) {
        crate::compare::switch_side(editor, Some(side));
    }
    refresh(app);
    targeted(app, library, editor, &photo)
}

fn targeted(
    app: &AppWindow,
    library: &RefCell<LibraryController>,
    editor: &Editor,
    photo: &PhotoId,
) -> bool {
    b_photos(app, library, editor).contains(photo)
}

/// The side of the comparison showing `photo`: 0 the select, 1 the
/// candidate.
fn compared_side(editor: &Editor, photo: &PhotoId) -> Option<usize> {
    if !editor.comparing() {
        return None;
    }
    if editor.edits.borrow().photo_id() == Some(photo) {
        Some(0)
    } else if editor.candidate().as_ref() == Some(photo) {
        Some(1)
    } else {
        None
    }
}

/// The items' `enabled` bindings depend on the revision only.
fn refresh(app: &AppWindow) {
    let commands = app.global::<Commands>();
    commands.set_revision(commands.get_revision().wrapping_add(1));
}

/// Ends the right press at `x`, `y` once the current event is handled:
/// the release the native menu took, so the TouchArea gives up its grab.
pub fn release_press(app: &AppWindow, x: f32, y: f32) {
    let weak = app.as_weak();
    slint::Timer::single_shot(Duration::ZERO, move || {
        if let Some(app) = weak.upgrade() {
            app.window().dispatch_event(WindowEvent::PointerReleased {
                position: LogicalPosition::new(x, y),
                button: PointerEventButton::Right,
            });
        }
    });
}
