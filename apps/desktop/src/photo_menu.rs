//! The menu a right-click on a photo opens (#385). The photo becomes the
//! one the commands apply to, as a click would make it, unless they apply
//! to it already (to that exact version, in an open stack): a grid tile outside the selection is selected alone (as
//! in Finder; one inside keeps the whole selection), a filmstrip photo
//! opens (or, in Compare, its side becomes the active one), a survey photo
//! becomes active, and the press on a side of a comparison has already
//! made that side active. When the photo cannot become the target (it is
//! missing, say), no menu opens: the status line says why. The menu's
//! items run the Photo menu's commands (`ui/photo-menu.slint`).

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use catalog_sqlite::{PhotoId, Version, VersionId};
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
    let look = match view {
        "survey" => library
            .borrow()
            .survey_photos()
            .get(index)
            .map(|photo| (photo.clone(), None)),
        _ => library
            .borrow()
            .sequence()
            .get(index)
            .map(|entry| (entry.id.clone(), entry.version.clone())),
    };
    let Some(look) = look else {
        return false;
    };
    if targeted(app, library, editor, view, index, &look) {
        return true;
    }
    let made = match view {
        "grid" => {
            library.borrow_mut().click(index, false, false);
            Ok(())
        }
        // A compared look's side becomes the active one, without a swap.
        "strip" if compared_side(editor, &look).is_some() => Ok(()),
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
    if view == "strip"
        && let Some(side) = compared_side(editor, &look)
    {
        crate::compare::switch_side(editor, Some(side));
    }
    refresh(app);
    targeted(app, library, editor, view, index, &look)
}

/// A photo as one cell shows it: with the exact version of an open
/// stack's (or a collection's) cell, `None` for the photo shown once.
type Look = (PhotoId, Option<VersionId>);

/// Whether the commands apply to `look`, the cell at `index` of `view`.
/// Versions count: another version of the same photo is another target.
fn targeted(
    app: &AppWindow,
    library: &RefCell<LibraryController>,
    editor: &Editor,
    view: &str,
    index: usize,
    look: &Look,
) -> bool {
    match view {
        "grid" => library.borrow().cell_selected(index),
        "strip" => match compared_side(editor, look) {
            Some(side) => editor.develop.active_pane() == side,
            None => editor
                .edits
                .borrow()
                .version()
                .is_some_and(|version| shows(look, version)),
        },
        _ => b_photos(app, library, editor).contains(&look.0),
    }
}

/// Whether `look` shows `version`: a cell shown once shows its photo's
/// version open in Develop, as the filmstrip marks it.
fn shows((photo, cell): &Look, version: &Version) -> bool {
    version.photo == *photo && cell.as_ref().is_none_or(|cell| *cell == version.id)
}

/// The side of the comparison showing `look`: 0 the select, 1 the
/// candidate. In Compare Versions both sides are the same photo, so a
/// cell's exact version decides.
fn compared_side(editor: &Editor, look: &Look) -> Option<usize> {
    if !editor.comparing() {
        return None;
    }
    let select = editor.edits.borrow().version().cloned();
    let sides = [select, editor.candidate_version()];
    let exact = |side: &Option<Version>| {
        side.as_ref()
            .is_some_and(|version| look.1.as_ref() == Some(&version.id))
    };
    sides.iter().position(exact).or_else(|| {
        sides
            .iter()
            .position(|side| side.as_ref().is_some_and(|version| shows(look, version)))
    })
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
