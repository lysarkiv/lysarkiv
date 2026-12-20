//! The menu a right-click on a photo opens (#385). The photo becomes the
//! one the commands apply to, as a click would make it, unless they apply
//! to it already: a grid tile outside the selection is selected alone (as
//! in Finder; one inside keeps the whole selection), a filmstrip photo
//! opens, a survey photo becomes active, and the press on a side of a
//! comparison has already made that side active. The menu's items run the
//! Photo menu's commands (`ui/photo-menu.slint`).

use std::cell::RefCell;
use std::rc::Rc;

use slint::ComponentHandle;

use crate::library::LibraryController;
use crate::{AppWindow, Commands, Editor, PhotoMenuState, browse};

/// Routes `PhotoMenuState.open` to [`open`].
pub fn install(app: &AppWindow, library: &Rc<RefCell<LibraryController>>, editor: &Rc<Editor>) {
    let (weak, library, editor) = (app.as_weak(), Rc::clone(library), Rc::downgrade(editor));
    app.global::<PhotoMenuState>()
        .on_open(move |view, index, chosen, x, y| {
            if let (Some(app), Some(editor)) = (weak.upgrade(), editor.upgrade()) {
                open(&app, &library, &editor, &view, index, chosen);
                app.invoke_show_photo_menu(x, y);
            }
        });
}

/// Makes the photo at `index` of `view` the one the commands apply to,
/// unless it is `chosen` already, and refreshes the items' enabled states.
pub fn open(
    app: &AppWindow,
    library: &RefCell<LibraryController>,
    editor: &Editor,
    view: &str,
    index: i32,
    chosen: bool,
) {
    if let (false, Ok(index)) = (chosen, usize::try_from(index)) {
        match view {
            "grid" => library.borrow_mut().click(index, false, false),
            // A photo that cannot open says why in the status line, and
            // the menu applies to the open photo.
            "strip" => {
                let _ = browse::open_strip_photo(app, library, editor, index);
            }
            "survey" => {
                let params = serde_json::json!({ "index": index });
                if let Err(error) = editor.commands.execute("survey.activate", &params) {
                    eprintln!("photo-workflow warning: {error}");
                }
            }
            _ => {}
        }
    }
    // The items' `enabled` bindings depend on the revision only.
    let commands = app.global::<Commands>();
    commands.set_revision(commands.get_revision().wrapping_add(1));
}
