//! Survey (#132), the grid's selection N-up: starting and ending it, D,
//! removing photos and culling the active one. The view and its previews
//! are [`crate::library::survey`]; the commands are in
//! [`crate::commands::library`].

use std::cell::RefCell;
use std::rc::Rc;

use slint::ComponentHandle;

use crate::library::LibraryController;
use crate::library::culling::CullCommand;
use crate::{AppWindow, Editor, SurveyState, browse};

/// Sizes the survey to its stage.
pub fn install(app: &AppWindow, library: &Rc<RefCell<LibraryController>>) {
    let controller = Rc::clone(library);
    app.global::<SurveyState>()
        .on_viewport_changed(move |width, height, gap| {
            controller
                .borrow_mut()
                .survey_viewport_changed(width, height, gap);
        });
}

/// Whether the survey shows.
pub fn active(app: &AppWindow) -> bool {
    app.global::<SurveyState>().get_active()
}

/// N in the grid: surveys the selection. With nothing selected it says
/// so in the status line.
pub fn start(app: &AppWindow, library: &RefCell<LibraryController>) -> Result<(), String> {
    let started = library.borrow_mut().start_survey();
    match started {
        Ok(_) => {
            // Takes the keys and sizes the survey to its stage.
            app.invoke_focus_current();
            Ok(())
        }
        Err(error) => {
            library.borrow_mut().report(error.clone());
            Err(error)
        }
    }
}

/// G, Esc or N: back to the grid with the selection it had and the active
/// photo current.
pub fn to_grid(app: &AppWindow, library: &RefCell<LibraryController>) {
    library.borrow_mut().end_survey();
    app.invoke_focus_current();
}

/// D: ends the survey and opens the active photo in Develop; the
/// surveyed selection stays selected.
pub fn develop(
    app: &AppWindow,
    library: &RefCell<LibraryController>,
    editor: &Editor,
) -> Result<(), String> {
    let Some(active) = library.borrow().survey_active() else {
        return Err("nothing is surveyed".to_owned());
    };
    let sequence = library.borrow().sequence();
    let blocker = match sequence.position(&active) {
        None => Some("the filter hides that photo".to_owned()),
        Some(index) if !sequence.entries()[index].developable => {
            library.borrow().develop_blocker_at(index)
        }
        Some(_) => None,
    };
    if let Some(blocker) = blocker {
        library.borrow_mut().report(blocker.clone());
        return Err(blocker);
    }
    library.borrow_mut().end_survey();
    let selection = library.borrow().selection_ids();
    browse::step_to(app, library, editor, &active);
    library.borrow_mut().select_ids(&selection, &active);
    Ok(())
}

/// `/` or a tile's ×: takes the photo at `index` (the active one by
/// default) out of the survey; it stays selected. Removing the last
/// photo returns to the grid.
pub fn remove(
    app: &AppWindow,
    library: &RefCell<LibraryController>,
    index: Option<usize>,
) -> Result<(), String> {
    let left = library.borrow_mut().survey_remove(index)?;
    if left == 0 {
        to_grid(app, library);
    }
    Ok(())
}

/// A culling key: culls the active photo; a failure goes to the status
/// line.
pub fn cull(library: &RefCell<LibraryController>, command: CullCommand, advance: bool) {
    let culled = library.borrow_mut().survey_cull(command, advance);
    if let Err(error) = culled {
        eprintln!("photo-workflow warning: {error}");
        library.borrow_mut().report(error);
    }
}
