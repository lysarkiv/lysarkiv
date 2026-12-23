//! File ▸ Import Photos… (#305): `library.import.open` and the import
//! sheet's controls (Copy's destination, organise, rename and eject among
//! them), the import bar's Cancel and Dismiss, and its card offer.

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
             archive where they are or copied into a destination first. With `path`, lists \
             that folder at once; otherwise a connected card is listed, or the user chooses. \
             `ui.inspect` `library.import` has the sheet.",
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
        context.run_async(|_, library, _, _| async move {
            let start = library.borrow().import_source();
            let Some(folder) = crate::library::picker::pick_import_folder(start.as_deref()).await?
            else {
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
             every one. Add cannot check photos already in the archive; Check All leaves Copy's \
             already imported ones unchecked, though each can be checked.",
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
            "Add (add the photos to the archive where they are) or Copy (copy them into the destination, \
             verified, and add the copies to the archive). Remembered for the kind of source: Copy for \
             a card and Add otherwise at first.",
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
            "library.import.destination",
            "Choose Destination…",
            "Copy's destination: the folder `path`, or one chosen in the folder picker. \
             Remembered; it becomes the folder in the archive.",
        )
        .param(ParamSpec::optional(
            "path",
            ParamKind::Text,
            "An absolute folder path (made if missing when the import starts).",
        )),
        context.when(sheet_open),
        context.run_async(|_, library, _, params| async move {
            if let Some(path) = params.text("path") {
                return library.borrow_mut().set_import_destination(Path::new(path));
            }
            let start = library.borrow().import_destination();
            let Some(folder) =
                crate::library::picker::pick_import_destination(Some(&start)).await?
            else {
                return Ok(());
            };
            library.borrow_mut().set_import_destination(&folder)
        }),
    );
    registry.register(
        CommandSpec::new(
            "library.import.organise",
            "Organise",
            "Copy's folders under the destination: `preset` `date` (a template of the \
             export's tokens, `{YYYY}/{YYYY}-{MM}-{DD}` at first), `folder` (into one folder) \
             or `keep` (the source's folders); `text` is the date template or the folder's \
             name. Remembered.",
        )
        .param(ParamSpec::optional(
            "preset",
            ParamKind::choice(&["date", "folder", "keep"]),
            "The preset.",
        ))
        .param(ParamSpec::optional(
            "text",
            ParamKind::Text,
            "The date template or the folder's name.",
        )),
        context.when(sheet_open),
        context.run(|_, library, _, params| {
            library
                .borrow_mut()
                .set_import_organise(params.text("preset"), params.text("text"))
        }),
    );
    registry.register(
        CommandSpec::new(
            "library.import.rename",
            "Rename",
            "Copy's file names: `preset` `original` (keep them) or `template` (`text`, of the \
             export's tokens; `{date}-{original}` at first). The extension is kept. \
             Remembered.",
        )
        .param(ParamSpec::optional(
            "preset",
            ParamKind::choice(&["original", "template"]),
            "Keep the names or rename.",
        ))
        .param(ParamSpec::optional(
            "text",
            ParamKind::Text,
            "The template.",
        )),
        context.when(sheet_open),
        context.run(|_, library, _, params| {
            let mut library = library.borrow_mut();
            let rename = match params.text("preset") {
                Some(preset) => preset == "template",
                None => library.import_renames(),
            };
            library.set_import_rename(rename, params.text("text"))
        }),
    );
    registry.register(
        CommandSpec::new(
            "library.import.file_culling",
            "Use Ratings and Labels From Files",
            "Adopt file stars and colour labels at first index only; never replace archive culling.",
        )
        .param(ParamSpec::required("on", ParamKind::Bool, "Adopt file culling.")),
        context.when(sheet_open),
        context.run(|_, library, _, params| {
            library.borrow_mut().set_import_file_culling(params.bool("on").unwrap_or(true))
        }),
    );
    registry.register(
        CommandSpec::new(
            "library.import.eject",
            "Eject After Import",
            "Copy from a card: eject it once every photo was copied and verified. Off when \
             the sheet opens.",
        )
        .param(ParamSpec::required("on", ParamKind::Bool, "Eject.")),
        context.when(sheet_open),
        context.run(|_, library, _, params| {
            library
                .borrow_mut()
                .set_import_eject(params.bool("on").unwrap_or(false))
        }),
    );
    registry.register(
        CommandSpec::new(
            "library.import.offer",
            "Import From the Card",
            "The import bar's offer of a card mounted since (`EOS_DIGITAL connected`): \
             `import` opens the sheet on it, `dismiss` lets it go.",
        )
        .param(ParamSpec::required(
            "action",
            ParamKind::choice(&["import", "dismiss"]),
            "What to do.",
        )),
        context.when(|app| app.global::<ImportState>().get_offer_visible()),
        context.run(|_, library, _, params| {
            let mut library = library.borrow_mut();
            if params.text("action") == Some("dismiss") {
                library.dismiss_card_offer();
                return Ok(());
            }
            library.import_offered_card()
        }),
    );
    registry.register(
        CommandSpec::new(
            "library.import.start",
            "Import",
            "Imports the checked photos (Return): closes the sheet, shows ARCHIVE's Previous \
             Import as the photos arrive, and the import bar with its progress. Copy first \
             checks the destination has room; it says why not under Copy's choices.",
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
            "Stops the running import: the photos already taken in stay in the archive. Copy stops \
             at the next chunk; what is verified stays, and no unfinished copy is left.",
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
