//! File ▸ Import Photos… (#305): `library.import.open` and the import
//! sheet's controls, the import bar's Cancel and Dismiss.

use std::path::Path;

use slint::ComponentHandle;

use super::library::{Context, always};
use super::{CommandSpec, ParamKind, ParamSpec, Registry};
use crate::{AppWindow, ImportState, browse};

fn sheet_open(app: &AppWindow) -> bool {
    app.global::<ImportState>().get_open()
}

pub(super) fn register(registry: &Registry, context: &Context) {
    registry.register(
        CommandSpec::new(
            "library.import.open",
            "Import Photos…",
            "Opens the import sheet (Shift-Cmd-I): photos from a card or folder, added to the \
             catalog where they are. With `path`, lists that folder at once; otherwise a \
             connected card is listed, or the user chooses. `ui.inspect` `library.import` has \
             the sheet.",
        )
        .menu("File")
        .param(ParamSpec::optional(
            "path",
            ParamKind::Text,
            "The folder or card to import from.",
        )),
        context.when(always),
        context.run(|_, library, _, params| {
            library
                .borrow_mut()
                .open_import(params.text("path").map(Path::new))
        }),
    );
    registry.register(
        CommandSpec::new(
            "library.import.source",
            "Import From",
            "Lists the photos of FROM's place `index` (the volumes, cards first, then the \
             recent sources, as `ui.inspect` `library.import.sheet.sources` lists them), or \
             of the folder `path`.",
        )
        .param(ParamSpec::optional(
            "index",
            ParamKind::Integer {
                min: 0,
                max: i64::from(i32::MAX),
            },
            "The place's index.",
        ))
        .param(ParamSpec::optional(
            "path",
            ParamKind::Text,
            "A folder or card.",
        )),
        context.when(sheet_open),
        context.run(|_, library, _, params| {
            let mut library = library.borrow_mut();
            if let Some(path) = params.text("path") {
                return library.choose_import_source(Path::new(path));
            }
            let index = params
                .integer("index")
                .and_then(|index| usize::try_from(index).ok())
                .ok_or("`index` or `path` names the source")?;
            library.choose_import_place(index)
        }),
    );
    registry.register(
        CommandSpec::new(
            "library.import.choose",
            "Choose Folder…",
            "Lists the photos of a folder chosen in the folder picker.",
        ),
        context.when(sheet_open),
        context.run(|_, library, _, _| {
            let start = library.borrow().import_source();
            let Some(folder) = crate::library::picker::pick_import_folder(start.as_deref())? else {
                return Ok(());
            };
            library.borrow_mut().choose_import_source(&folder)
        }),
    );
    registry.register(
        CommandSpec::new(
            "library.import.subfolders",
            "Include Subfolders",
            "Whether the source's subfolders are listed too (on when the sheet opens).",
        )
        .param(ParamSpec::required("on", ParamKind::Bool, "Include them.")),
        context.when(sheet_open),
        context.run(|_, library, _, params| {
            library
                .borrow_mut()
                .set_import_subfolders(params.bool("on").unwrap_or(true))
        }),
    );
    registry.register(
        CommandSpec::new(
            "library.import.check",
            "Check Photos",
            "Checks (`checked`, true by default) or unchecks candidate `index` (in listing \
             order, as `ui.inspect` gives it), or with `all` checks (true) or unchecks (false) \
             every one. Photos already in the catalog cannot be checked.",
        )
        .param(ParamSpec::optional(
            "index",
            ParamKind::Integer {
                min: 0,
                max: i64::from(i32::MAX),
            },
            "The candidate.",
        ))
        .param(ParamSpec::optional(
            "checked",
            ParamKind::Bool,
            "Check it (or uncheck it).",
        ))
        .param(ParamSpec::optional(
            "all",
            ParamKind::Bool,
            "Check All (true) or Uncheck All (false).",
        )),
        context.when(sheet_open),
        context.run(|_, library, _, params| {
            if let Some(all) = params.bool("all") {
                return library.borrow_mut().check_import(None, all);
            }
            let index = params
                .integer("index")
                .and_then(|index| usize::try_from(index).ok())
                .ok_or("`index` or `all` says what to check")?;
            library
                .borrow_mut()
                .check_import(Some(index), params.bool("checked").unwrap_or(true))
        }),
    );
    registry.register(
        CommandSpec::new(
            "library.import.mode",
            "Import Mode",
            "Add (catalogue the photos where they are) or Copy (not available yet).",
        )
        .param(ParamSpec::required(
            "mode",
            ParamKind::choice(&["add", "copy"]),
            "The mode.",
        )),
        context.when(sheet_open),
        context.run(|_, library, _, params| {
            library
                .borrow_mut()
                .set_import_mode(params.text("mode").unwrap_or("add"))
        }),
    );
    registry.register(
        CommandSpec::new(
            "library.import.start",
            "Import",
            "Imports the checked photos (Return): closes the sheet, shows CATALOG's Previous \
             Import as the photos arrive, and the import bar with its progress.",
        ),
        context.when(|app| app.global::<ImportState>().get_can_start()),
        context.run(|app, library, editor, _| {
            crate::compare::end(library, editor);
            library.borrow_mut().start_import()?;
            browse::show_grid(app, library);
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "library.import.cancel",
            "Cancel",
            "Closes the import sheet without importing (Esc).",
        ),
        context.when(sheet_open),
        context.run(|_, library, _, _| {
            library.borrow_mut().close_import();
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "library.import.stop",
            "Cancel Import",
            "Stops the running import: the photos already taken in stay catalogued.",
        ),
        context.when(|app| app.global::<ImportState>().get_running()),
        context.run(|_, library, _, _| library.borrow_mut().stop_import()),
    );
    registry.register(
        CommandSpec::new(
            "library.import.dismiss",
            "Dismiss",
            "Hides the import bar once the import has finished.",
        ),
        context.when(|app| {
            let state = app.global::<ImportState>();
            state.get_status_visible() && !state.get_running()
        }),
        context.run(|_, library, _, _| {
            library.borrow_mut().dismiss_import();
            Ok(())
        }),
    );
}
