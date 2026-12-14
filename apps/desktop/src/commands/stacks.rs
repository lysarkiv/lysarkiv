//! Grid stacks (#320 step 3): Photo ▸ Open Stack / Close Stack (S), a
//! click on a tile's count badge, and Delete on an open stack's cells.

use catalog_sqlite::PhotoId;
use slint::ComponentHandle;

use super::collections::finish;
use super::library::{Context, in_grid, in_grid_view};
use super::{CommandSpec, ParamKind, ParamSpec, Registry};
use crate::LibraryState;
use crate::browse;
use crate::library::remove::PhotosToRemove;

fn index_param(required: bool) -> ParamSpec {
    let kind = ParamKind::Integer {
        min: 0,
        max: i64::from(i32::MAX),
    };
    let description = "The grid cell (`ui.inspect` `library.cells[].index`).";
    if required {
        ParamSpec::required("index", kind, description)
    } else {
        ParamSpec::optional("index", kind, description)
    }
}

pub(super) fn register(registry: &Registry, context: &Context) {
    let library = std::rc::Rc::downgrade(&context.library);
    let app = context.app.clone();
    registry.register(
        CommandSpec::new(
            "library.stack.toggle",
            "Open Stack",
            "S: opens the current photo's stack of versions, each in a cell of its own, or \
             closes it again. `index` names another cell. Not an undo step.",
        )
        .menu("Photo")
        .param(index_param(false)),
        move || {
            let Some(app) = app.upgrade() else {
                return false;
            };
            // Menu bindings need to follow the selection.
            app.global::<LibraryState>().get_has_stack();
            in_grid(&app)
                && library.upgrade().is_some_and(|library| {
                    library
                        .try_borrow()
                        .is_ok_and(|library| library.stack_state().is_some())
                })
        },
        context.run(|app, library, _, params| {
            let index = params.integer("index").map(|index| index as usize);
            let toggled = library.borrow_mut().toggle_stack(index);
            finish(app, library, toggled)
        }),
    );

    let library = std::rc::Rc::downgrade(&context.library);
    let app = context.app.clone();
    registry.register(
        CommandSpec::new(
            "library.stack.toggle_at",
            "Open or Close Stack",
            "A click on a tile's count badge: opens or closes the stack of the cell at `index`.",
        )
        .param(index_param(true)),
        move || {
            app.upgrade().is_some_and(|app| in_grid(&app))
                && library.upgrade().is_some_and(|library| {
                    library
                        .try_borrow()
                        .is_ok_and(|library| library.has_stacks())
                })
        },
        context.run(|app, library, _, params| {
            let index = params.integer("index").map(|index| index as usize);
            let toggled = library.borrow_mut().toggle_stack(index);
            finish(app, library, toggled)
        }),
    );

    let library = std::rc::Rc::downgrade(&context.library);
    let app = context.app.clone();
    registry.register(
        CommandSpec::new(
            "library.stack.delete",
            "Delete Versions",
            "Delete or Backspace on an open stack's selected cells: removes those versions \
             from the catalog, never the file, as one undo step. A photo whose every version \
             is selected keeps them and goes to Remove Photo… (#316), which asks first. With \
             other photos selected too, Remove Photo… asks about those and the stacks with \
             every version selected, and deletes no version.",
        ),
        move || {
            app.upgrade().is_some_and(|app| in_grid_view(&app))
                && library.upgrade().is_some_and(|library| {
                    library
                        .try_borrow()
                        .is_ok_and(|library| !library.selected_open_versions().is_empty())
                })
        },
        context.run(|app, library, editor, _| {
            if !library.borrow().only_open_cells_selected() {
                // Other photos are selected too: nothing is deleted without
                // asking, so Remove Photo… asks about them.
                let photos = library.borrow().photos_to_remove_with_cells()?;
                if photos.is_empty() {
                    return finish(
                        app,
                        library,
                        Err("select only stack versions to delete them".to_owned()),
                    );
                }
                let opened = library
                    .borrow_mut()
                    .open_photo_removal(&PhotosToRemove::Photos(photos));
                return finish(app, library, opened.map(|()| String::new()));
            }
            let photos: Vec<PhotoId> = library.borrow().selection_ids();
            let deleted = library.borrow_mut().delete_selected_versions();
            let (message, whole) = match deleted {
                Ok(deleted) => deleted,
                Err(error) => return finish(app, library, Err(error)),
            };
            for photo in &photos {
                browse::sync_open_version(app, library, editor, photo)?;
            }
            if !whole.is_empty() {
                let opened = library
                    .borrow_mut()
                    .open_photo_removal(&PhotosToRemove::Photos(whole));
                if message.is_empty() {
                    return finish(app, library, opened.map(|()| String::new()));
                }
                opened?;
            }
            finish(app, library, Ok(message))
        }),
    );
}
