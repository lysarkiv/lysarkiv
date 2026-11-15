//! Library commands: culling, the Library's undo stack, grid selection and
//! navigation, stepping through photos in Develop, folders, the filmstrip
//! and comparing.

use std::cell::RefCell;
use std::path::Path;
use std::rc::{Rc, Weak};

use catalog_sqlite::{ColorLabel, Flag};
use slint::{ComponentHandle, Model};

use super::{CommandSpec, ParamKind, ParamSpec, Params, Registry};
use crate::library::culling::{CullCommand, label_name};
use crate::library::{LibraryController, NavKey};
use crate::{AppWindow, CompareState, CullState, Editor, FilmstripState, LibraryState, browse};

/// What a library handler gets: the window, the Library and the editor.
struct Context {
    app: slint::Weak<AppWindow>,
    library: Rc<RefCell<LibraryController>>,
    editor: Weak<Editor>,
}

type Action =
    dyn Fn(&AppWindow, &RefCell<LibraryController>, &Editor, &Params) -> Result<(), String>;

impl Context {
    fn run(
        &self,
        action: impl Fn(&AppWindow, &RefCell<LibraryController>, &Editor, &Params) -> Result<(), String>
        + 'static,
    ) -> impl Fn(&Registry, &Params) -> Result<(), String> + 'static {
        let (app, library, editor) = (
            self.app.clone(),
            Rc::clone(&self.library),
            self.editor.clone(),
        );
        let action: Box<Action> = Box::new(action);
        move |_, params| match (app.upgrade(), editor.upgrade()) {
            (Some(app), Some(editor)) => action(&app, &library, &editor, params),
            _ => Ok(()),
        }
    }

    fn when(
        &self,
        predicate: impl Fn(&AppWindow) -> bool + 'static,
    ) -> impl Fn() -> bool + 'static {
        let app = self.app.clone();
        move || app.upgrade().is_some_and(|app| predicate(&app))
    }
}

fn in_grid(app: &AppWindow) -> bool {
    app.global::<LibraryState>().get_active()
}

fn has_folder(app: &AppWindow) -> bool {
    app.global::<LibraryState>().get_has_folder()
}

fn comparing(app: &AppWindow) -> bool {
    app.global::<CompareState>().get_active()
}

fn always(_: &AppWindow) -> bool {
    true
}

/// The `cull.*` command `id` with `params` as a culling decision.
pub fn cull_command(id: &str, params: &Params) -> Option<CullCommand> {
    Some(match id {
        "cull.flag" => CullCommand::Flag(match params.text("flag")? {
            "pick" => Flag::Picked,
            "reject" => Flag::Rejected,
            "none" => Flag::Unflagged,
            _ => return None,
        }),
        "cull.rate" => CullCommand::Rating(u8::try_from(params.integer("stars")?).ok()?.min(5)),
        "cull.label" => {
            let name = params.text("label")?;
            let label = ColorLabel::ALL
                .into_iter()
                .filter(|label| *label != ColorLabel::None)
                .find(|label| label_name(*label).eq_ignore_ascii_case(name))?;
            CullCommand::Label(label)
        }
        _ => return None,
    })
}

fn advance_param() -> ParamSpec {
    ParamSpec::optional(
        "advance",
        ParamKind::Bool,
        "Move on to the next photo afterwards (as Shift does).",
    )
}

pub fn register(
    registry: &Registry,
    app: &AppWindow,
    library: &Rc<RefCell<LibraryController>>,
    editor: &Rc<Editor>,
) {
    let context = Context {
        app: app.as_weak(),
        library: Rc::clone(library),
        editor: Rc::downgrade(editor),
    };
    register_culling(registry, &context);
    register_grid(registry, &context);
    register_compare(registry, &context);
}

fn register_culling(registry: &Registry, context: &Context) {
    let labels: Vec<String> = ColorLabel::ALL
        .into_iter()
        .filter(|label| *label != ColorLabel::None)
        .map(|label| label_name(label).to_lowercase())
        .collect();
    let specs = [
        CommandSpec::new(
            "cull.flag",
            "Flag",
            "Picks, rejects or unflags the grid selection, the photo in Develop, or the \
             active side of a comparison.",
        )
        .menu("Photo")
        .param(ParamSpec::required(
            "flag",
            ParamKind::choice(&["pick", "reject", "none"]),
            "Flag.",
        )),
        CommandSpec::new(
            "cull.rate",
            "Rating",
            "Sets the star rating (0 clears it) of the photos culling applies to.",
        )
        .menu("Photo > Rating")
        .param(ParamSpec::required(
            "stars",
            ParamKind::Integer { min: 0, max: 5 },
            "Stars.",
        )),
        CommandSpec::new(
            "cull.label",
            "Colour Label",
            "Sets a colour label on the photos culling applies to, or clears it when \
             every one already has it.",
        )
        .menu("Photo > Colour Label")
        .param(ParamSpec::required(
            "label",
            ParamKind::Choice(labels),
            "Label.",
        )),
    ];
    for spec in specs {
        let id = spec.id;
        registry.register(
            spec.param(advance_param()),
            context.when(always),
            context.run(move |app, library, editor, params| {
                let command = cull_command(id, params).ok_or("invalid culling parameters")?;
                browse::cull(
                    app,
                    library,
                    editor,
                    command,
                    params.bool("advance").unwrap_or(false),
                );
                Ok(())
            }),
        );
    }
    registry.register(
        CommandSpec::new(
            "cull.auto_advance",
            "Auto Advance",
            "Turns auto-advance after culling on or off (toggles without `on`).",
        )
        .menu("Photo")
        .param(ParamSpec::optional("on", ParamKind::Bool, "On or off.")),
        context.when(always),
        context.run(|app, _, _, params| {
            let state = app.global::<CullState>();
            state.set_auto_advance(params.bool("on").unwrap_or(!state.get_auto_advance()));
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "library.undo",
            "Undo Library Step",
            "Undoes the Library's last step: culling, or settings pasted or synced onto \
             several photos.",
        )
        .menu("Photo"),
        context.when(|app| app.global::<CullState>().get_can_undo()),
        context.run(|app, library, editor, _| {
            browse::library_undo(app, library, editor, false);
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "library.redo",
            "Redo Library Step",
            "Redoes the Library's next step.",
        )
        .menu("Photo"),
        context.when(|app| app.global::<CullState>().get_can_redo()),
        context.run(|app, library, editor, _| {
            browse::library_undo(app, library, editor, true);
            Ok(())
        }),
    );
}

fn register_grid(registry: &Registry, context: &Context) {
    let moves: Vec<&str> = NavKey::ALL.iter().map(|key| key.name()).collect();
    registry.register(
        CommandSpec::new(
            "library.move",
            "Move Selection",
            "Moves the grid selection as the arrow, Home/End and paging keys do.",
        )
        .param(ParamSpec::required(
            "to",
            ParamKind::choice(&moves),
            "Direction.",
        ))
        .param(ParamSpec::optional(
            "extend",
            ParamKind::Bool,
            "Extend the selection from its anchor (as Shift does).",
        )),
        context.when(|app| in_grid(app) && has_folder(app)),
        context.run(|_, library, _, params| {
            let to = params.text("to").unwrap_or_default();
            let key = NavKey::from_name(to).ok_or_else(|| format!("unknown direction {to}"))?;
            library
                .borrow_mut()
                .navigate(key, params.bool("extend").unwrap_or(false));
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "library.select",
            "Select Photo",
            "Selects the grid photo at `index` as a click does: `extend` as with Shift, \
             `toggle` as with Cmd.",
        )
        .param(ParamSpec::required(
            "index",
            ParamKind::Integer {
                min: 0,
                max: i64::MAX,
            },
            "Grid index.",
        ))
        .param(ParamSpec::optional(
            "extend",
            ParamKind::Bool,
            "Extend the range.",
        ))
        .param(ParamSpec::optional(
            "toggle",
            ParamKind::Bool,
            "Add or remove.",
        )),
        context.when(has_folder),
        context.run(|_, library, _, params| {
            let index = usize::try_from(params.integer("index").unwrap_or_default())
                .map_err(|error| error.to_string())?;
            library.borrow_mut().click(
                index,
                params.bool("extend").unwrap_or(false),
                params.bool("toggle").unwrap_or(false),
            );
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "library.select_all",
            "Select All",
            "Selects every photo in the grid.",
        )
        .menu("Edit"),
        context.when(|app| in_grid(app) && has_folder(app)),
        context.run(|_, library, _, _| {
            library.borrow_mut().select_all();
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "library.collapse",
            "Collapse Selection",
            "Reduces a multiple selection to the current photo.",
        ),
        {
            let library = Rc::clone(&context.library);
            context.when(move |app| {
                in_grid(app)
                    && library
                        .try_borrow()
                        .is_ok_and(|library| library.selection_ids().len() > 1)
            })
        },
        context.run(|_, library, _, _| {
            library.borrow_mut().collapse_selection();
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "library.open",
            "Open in Develop",
            "Opens the selected grid photo in Develop.",
        ),
        {
            let library = Rc::clone(&context.library);
            context.when(move |app| {
                in_grid(app)
                    && library
                        .try_borrow()
                        .is_ok_and(|library| library.selected_photo().is_some())
            })
        },
        context.run(|app, library, editor, _| {
            browse::show_selected(app, library, editor);
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "library.open_folder",
            "Open Folder…",
            "Opens a folder in the Library: `path`, or one chosen in the folder picker.",
        )
        .menu("File")
        .param(ParamSpec::optional("path", ParamKind::Text, "Folder path.")),
        context.when(always),
        context.run(|app, _, _, params| {
            let state = app.global::<LibraryState>();
            match params.text("path") {
                Some(path) if !Path::new(path).is_dir() => {
                    return Err(format!("{path} is not a folder"));
                }
                Some(path) => state.invoke_open_recent(path.into()),
                None => state.invoke_open_folder(),
            }
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "library.open_recent",
            "Open Recent",
            "Opens the recent folder at `index` (File > Open Recent, newest first).",
        )
        .menu("File > Open Recent")
        .param(ParamSpec::required(
            "index",
            ParamKind::Integer {
                min: 0,
                max: i64::MAX,
            },
            "Index.",
        )),
        context.when(|app| {
            app.global::<LibraryState>()
                .get_recent_folders()
                .row_count()
                > 0
        }),
        context.run(|app, _, _, params| {
            let state = app.global::<LibraryState>();
            let folder = usize::try_from(params.integer("index").unwrap_or_default())
                .ok()
                .and_then(|index| state.get_recent_folders().row_data(index))
                .ok_or("no such recent folder")?;
            state.invoke_open_recent(folder.path);
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "nav.step",
            "Step",
            "In Develop, opens the previous (-1) or next (1) developable photo of the \
             Library; while comparing, brings in another candidate.",
        )
        .param(ParamSpec::required(
            "delta",
            ParamKind::Integer { min: -1, max: 1 },
            "Direction.",
        )),
        context.when(|app| !in_grid(app)),
        context.run(|app, library, editor, params| {
            let delta = params.integer("delta").unwrap_or_default();
            if delta != 0 {
                browse::step(app, library, editor, delta.signum() as isize);
            }
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "nav.open",
            "Open Photo",
            "Opens the photo at `index` of the Library's sequence (the filmstrip) in Develop.",
        )
        .param(ParamSpec::required(
            "index",
            ParamKind::Integer {
                min: 0,
                max: i64::MAX,
            },
            "Sequence index.",
        )),
        context.when(has_folder),
        context.run(|app, library, editor, params| {
            let index = usize::try_from(params.integer("index").unwrap_or_default())
                .map_err(|error| error.to_string())?;
            browse::open_strip_photo(app, library, editor, index);
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "view.grid",
            "Library Grid",
            "Returns to the grid (ending any comparison).",
        )
        .menu("View"),
        context.when(|app| !in_grid(app)),
        context.run(|app, _, _, _| {
            app.global::<LibraryState>().invoke_show_grid();
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "view.filmstrip",
            "Show Filmstrip",
            "Shows or hides Develop's filmstrip (toggles without `shown`).",
        )
        .menu("View")
        .param(ParamSpec::optional("shown", ParamKind::Bool, "Shown.")),
        context.when(always),
        context.run(|app, _, _, params| {
            let state = app.global::<FilmstripState>();
            state.set_shown(params.bool("shown").unwrap_or(!state.get_shown()));
            Ok(())
        }),
    );
}

fn register_compare(registry: &Registry, context: &Context) {
    registry.register(
        CommandSpec::new(
            "compare.toggle",
            "Compare Side by Side",
            "Starts comparing (the two selected photos, or the open or selected photo and \
             the next), or ends the comparison.",
        )
        .menu("View"),
        context.when(|app| has_folder(app) || comparing(app)),
        context.run(|app, library, editor, _| {
            crate::compare::toggle(app, library, editor);
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new("compare.end", "End Compare", "Ends the comparison."),
        context.when(comparing),
        context.run(|_, library, editor, _| {
            crate::compare::end(library, editor);
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "compare.swap",
            "Swap Compare Sides",
            "Swaps the sides: the candidate opens for editing.",
        )
        .menu("View"),
        context.when(comparing),
        context.run(|app, library, editor, _| {
            crate::compare::swap(app, library, editor);
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "compare.switch",
            "Switch Active Side",
            "Makes the other side active; culling applies to the active side.",
        ),
        context.when(comparing),
        context.run(|_, _, editor, _| {
            crate::compare::switch_side(editor);
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "compare.pick",
            "Pick Active Side",
            "Flags the active side Picked, keeps it on the left and brings in the next \
             candidate.",
        ),
        context.when(comparing),
        context.run(|app, library, editor, _| {
            crate::compare::pick(app, library, editor);
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "compare.link",
            "Link Compare Zoom",
            "Links or unlinks the two sides' zoom and pan (toggles without `linked`).",
        )
        .menu("View")
        .param(ParamSpec::optional("linked", ParamKind::Bool, "Linked.")),
        context.when(comparing),
        context.run(|_, _, editor, params| {
            crate::compare::link(editor, params.bool("linked"));
            Ok(())
        }),
    );
}

#[cfg(test)]
mod tests {
    use catalog_sqlite::{ColorLabel, Flag};
    use serde_json::json;

    use super::*;
    use crate::commands::KEYMAP;

    /// The culling keys keep their Lightroom-like meaning in both scopes.
    #[test]
    fn culling_keys_map_to_culling_commands() {
        let expected = [
            ("P", CullCommand::Flag(Flag::Picked)),
            ("X", CullCommand::Flag(Flag::Rejected)),
            ("U", CullCommand::Flag(Flag::Unflagged)),
            ("0", CullCommand::Rating(0)),
            ("3", CullCommand::Rating(3)),
            ("5", CullCommand::Rating(5)),
            ("6", CullCommand::Label(ColorLabel::Red)),
            ("7", CullCommand::Label(ColorLabel::Yellow)),
            ("8", CullCommand::Label(ColorLabel::Green)),
            ("9", CullCommand::Label(ColorLabel::Blue)),
        ];
        for scope in ["library", "develop"] {
            for (key, command) in expected {
                let binding = KEYMAP
                    .iter()
                    .find(|binding| binding.scope == scope && binding.key == key)
                    .unwrap_or_else(|| panic!("{scope} {key}"));
                let params: serde_json::Value = serde_json::from_str(binding.params).unwrap();
                let params = Params::from_object(params);
                assert_eq!(
                    cull_command(binding.command, &params),
                    Some(command),
                    "{key}"
                );
            }
        }
        let purple = Params::from_object(json!({"label": "purple"}));
        assert_eq!(
            cull_command("cull.label", &purple),
            Some(CullCommand::Label(ColorLabel::Purple))
        );
    }
}
