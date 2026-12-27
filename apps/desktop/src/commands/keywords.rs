//! The keyword tree (#228 step 2): `library.keyword.*`, with the KEYWORDS
//! sidebar section's, its context menu's and the keyword dialogs'
//! callbacks, which do what these commands do.
//!
//! Like B, the keyword commands apply to the photos culling applies to:
//! the grid selection, the active photo of a survey, the active side of a
//! comparison, or the photo in the Loupe or Develop. The sidebar's
//! checkboxes apply to the photos the Info panel edits.

use std::cell::RefCell;
use std::rc::Rc;

use catalog_sqlite::{KeywordEdit, KeywordId};
use photo_metadata::parse_keywords;
use slint::ComponentHandle;

use super::collections::{b_photos, finish, report, show_source};
use super::library::{Context, always};
use super::{CommandSpec, ParamKind, ParamSpec, Registry};
use crate::library::{LibraryController, Source};
use crate::{AppWindow, Editor, KeywordState};

fn keyword_param(doc: &'static str) -> ParamSpec {
    ParamSpec::required(
        "keyword",
        ParamKind::Integer {
            min: 1,
            max: i64::MAX,
        },
        doc,
    )
}

fn known(library: &RefCell<LibraryController>, id: Option<i64>) -> Result<KeywordId, String> {
    let id = id.ok_or("`keyword` names the keyword")?;
    library.borrow().known_keyword(id)
}

pub(super) fn register(registry: &Registry, context: &Context) {
    registry.register(
        CommandSpec::new(
            "library.keyword.assign",
            "Add Keywords…",
            "Adds `keywords` (comma-separated names, `>` paths such as `Places > Denmark`, or \
             `#<id>`s; missing levels are created) to the photos B applies to, or with \
             `remove: true` removes them and the keywords below them. Without `keywords` it \
             opens Add Keywords… (Cmd-K). One undo step.",
        )
        .menu("Archive")
        .param(ParamSpec::optional(
            "keywords",
            ParamKind::Text,
            "The keywords, comma-separated.",
        ))
        .param(ParamSpec::optional(
            "remove",
            ParamKind::Bool,
            "Remove them instead.",
        )),
        context.when(always),
        context.run(|app, library, editor, params| {
            let photos = b_photos(app, library, editor);
            let Some(text) = params.text("keywords") else {
                return library.borrow_mut().open_add_keywords(photos);
            };
            let changed = if params.bool("remove").unwrap_or(false) {
                library.borrow_mut().remove_keywords(&photos, text)
            } else {
                library.borrow_mut().add_keywords(&photos, text)
            };
            finish(app, library, changed)
        }),
    );

    registry.register(
        CommandSpec::new(
            "library.keyword.new",
            "New Keyword…",
            "Makes the keyword `path` (a name, or a `>` path whose missing levels are made \
             too) inside the keyword `parent` (none: the top level). Without `path` it opens \
             the dialog. One undo step.",
        )
        .menu("Archive")
        .param(ParamSpec::optional(
            "path",
            ParamKind::Text,
            "Its name or path.",
        ))
        .param(ParamSpec::optional(
            "parent",
            ParamKind::Integer {
                min: 0,
                max: i64::MAX,
            },
            "The keyword it goes in; 0 for the top level.",
        )),
        context.when(always),
        context.run(|app, library, _, params| {
            let parent = params
                .integer("parent")
                .filter(|id| *id > 0)
                .map(|id| library.borrow().known_keyword(id))
                .transpose()?;
            let Some(path) = params.text("path") else {
                return library.borrow_mut().open_keyword_dialog("new", parent);
            };
            let made = library.borrow_mut().create_keyword(parent, path);
            finish(app, library, made.map(|(_, message)| message))
        }),
    );

    registry.register(
        CommandSpec::new(
            "library.keyword.edit",
            "Edit Keyword…",
            "Renames (`name`), moves (`parent`, 0 for the top level) or edits a keyword's \
             `synonyms` (comma-separated) and export flags. Names are unique among a \
             keyword's siblings, ignoring case. With only `keyword` it opens Edit Keyword…, \
             or with `dialog` Rename… or Move to…; the change is one undo step.",
        )
        .param(keyword_param("The keyword."))
        .param(ParamSpec::optional(
            "name",
            ParamKind::Text,
            "Its new name.",
        ))
        .param(ParamSpec::optional(
            "parent",
            ParamKind::Integer {
                min: 0,
                max: i64::MAX,
            },
            "The keyword it moves into; 0 for the top level.",
        ))
        .param(ParamSpec::optional(
            "synonyms",
            ParamKind::Text,
            "Its synonyms, comma-separated (empty: none).",
        ))
        .param(ParamSpec::optional(
            "export",
            ParamKind::Bool,
            "Include on export.",
        ))
        .param(ParamSpec::optional(
            "export_parents",
            ParamKind::Bool,
            "Export the keywords above it.",
        ))
        .param(ParamSpec::optional(
            "export_synonyms",
            ParamKind::Bool,
            "Export its synonyms.",
        ))
        .param(ParamSpec::optional(
            "dialog",
            ParamKind::choice(&["edit", "rename", "move"]),
            "The dialog to open instead.",
        )),
        context.when(always),
        context.run(|app, library, _, params| {
            let id = known(library, params.integer("keyword"))?;
            let parent = params
                .integer("parent")
                .map(|parent| {
                    (parent > 0)
                        .then(|| library.borrow().known_keyword(parent))
                        .transpose()
                })
                .transpose()?;
            let edit = KeywordEdit {
                name: params.text("name").map(str::to_owned),
                parent,
                synonyms: params.text("synonyms").map(parse_keywords),
                export: params.bool("export"),
                export_parents: params.bool("export_parents"),
                export_synonyms: params.bool("export_synonyms"),
            };
            let nothing = edit.name.is_none()
                && edit.parent.is_none()
                && edit.synonyms.is_none()
                && edit.export.is_none()
                && edit.export_parents.is_none()
                && edit.export_synonyms.is_none();
            if nothing || params.text("dialog").is_some() {
                let dialog = params.text("dialog").unwrap_or("edit");
                return library.borrow_mut().open_keyword_dialog(dialog, Some(id));
            }
            let edited = library.borrow_mut().edit_keyword(id, &edit);
            finish(app, library, edited)
        }),
    );

    registry.register(
        CommandSpec::new(
            "library.keyword.merge",
            "Merge Keyword…",
            "Merges `keyword` into `into`: its photos and the keywords below it move there, \
             and its name and synonyms become `into`'s synonyms. Without `into` it opens \
             Merge Into…; the merge is one undo step.",
        )
        .param(keyword_param("The keyword merged away."))
        .param(ParamSpec::optional(
            "into",
            ParamKind::Integer {
                min: 1,
                max: i64::MAX,
            },
            "The keyword it merges into.",
        )),
        context.when(always),
        context.run(|app, library, _, params| {
            let id = known(library, params.integer("keyword"))?;
            let Some(into) = params.integer("into") else {
                return library.borrow_mut().open_keyword_dialog("merge", Some(id));
            };
            let into = library.borrow().known_keyword(into)?;
            let merged = library.borrow_mut().merge_keyword(id, into);
            finish(app, library, merged)
        }),
    );

    registry.register(
        CommandSpec::new(
            "library.keyword.delete",
            "Delete Keyword…",
            "Deletes a keyword and the keywords below it, taking them off their photos (the \
             photos stay). The sidebar's Delete… asks first; `confirm: true` opens that \
             dialog. One undo step.",
        )
        .param(keyword_param("The keyword."))
        .param(ParamSpec::optional(
            "confirm",
            ParamKind::Bool,
            "Ask first, in the dialog.",
        )),
        context.when(always),
        context.run(|app, library, _, params| {
            let id = known(library, params.integer("keyword"))?;
            if params.bool("confirm").unwrap_or(false) {
                return library.borrow_mut().open_keyword_dialog("delete", Some(id));
            }
            let deleted = library.borrow_mut().delete_keyword(id);
            finish(app, library, deleted)
        }),
    );

    registry.register(
        CommandSpec::new(
            "library.keyword.purge",
            "Purge Unused Keywords",
            "Deletes every keyword that no photo has, directly or through a keyword below \
             it. One undo step.",
        )
        .menu("Archive"),
        context.when(always),
        context.run(|app, library, _, _| {
            let purged = library.borrow_mut().purge_keywords();
            finish(app, library, purged)
        }),
    );

    registry.register(
        CommandSpec::new(
            "library.keyword.filter",
            "Filter Keywords",
            "Shows the KEYWORDS section's filter field (the ⌕ button; toggles without \
             `shown`) and filters the tree to keywords whose name or synonym contains \
             `text`, with the levels above them. Hiding the field clears it.",
        )
        .param(ParamSpec::optional(
            "shown",
            ParamKind::Bool,
            "Shown; toggles without it.",
        ))
        .param(ParamSpec::optional(
            "text",
            ParamKind::Text,
            "The filter text.",
        )),
        context.when(always),
        context.run(|_, library, _, params| {
            let mut library = library.borrow_mut();
            match params.text("text") {
                Some(text) if params.bool("shown") != Some(false) => {
                    library.filter_keywords(text);
                }
                _ => library.toggle_keyword_filter(params.bool("shown")),
            }
            Ok(())
        }),
    );
}

/// Whether the sidebar's `action` is a keyword's.
pub(super) fn is_row_action(action: &str) -> bool {
    action.ends_with("-keyword") || action.ends_with("-keywords")
}

/// A keyword row's context menu, or KEYWORDS' header buttons.
pub(super) fn row_action(
    app: &AppWindow,
    library: &RefCell<LibraryController>,
    editor: &Editor,
    index: usize,
    action: &str,
) {
    let id = library.borrow().row_keyword(index);
    let dialog = |name: &str| {
        library
            .borrow_mut()
            .open_keyword_dialog(name, id)
            .map(|()| String::new())
    };
    let outcome = match (action, id) {
        ("new-keyword", _) => dialog("new"),
        ("purge-keywords", _) => library.borrow_mut().purge_keywords(),
        ("filter-keywords", _) => {
            library.borrow_mut().toggle_keyword_filter(None);
            Ok(String::new())
        }
        (_, None) => Ok(String::new()),
        ("assign-keyword" | "remove-keyword", Some(id)) => {
            let photos = b_photos(app, library, editor);
            library
                .borrow_mut()
                .toggle_keyword(id, &photos, Some(action == "assign-keyword"))
        }
        ("show-keyword", Some(id)) => {
            show_source(app, library, editor, Source::Keyword(id)).map(|()| String::new())
        }
        ("rename-keyword", _) => dialog("rename"),
        ("edit-keyword", _) => dialog("edit"),
        ("move-keyword", _) => dialog("move"),
        ("merge-keyword", _) => dialog("merge"),
        ("delete-keyword", _) => dialog("delete"),
        (other, _) => Err(format!("unknown sidebar action {other}")),
    };
    report(app, library, outcome);
}

/// The KEYWORDS section's and the keyword dialogs' callbacks.
pub fn install(app: &AppWindow, library: &Rc<RefCell<LibraryController>>) {
    let state = app.global::<KeywordState>();

    let (weak, controller) = (app.as_weak(), Rc::clone(library));
    state.on_check(move |index| {
        let Some(app) = weak.upgrade() else {
            return;
        };
        let Ok(index) = usize::try_from(index) else {
            return;
        };
        let outcome = controller.borrow_mut().check_keyword_row(index);
        report(&app, &controller, outcome);
    });

    let controller = Rc::clone(library);
    state.on_filter_edited(move |text| controller.borrow_mut().filter_keywords(&text));

    let (weak, controller) = (app.as_weak(), Rc::clone(library));
    state.on_dialog_confirm(move || {
        let Some(app) = weak.upgrade() else {
            return;
        };
        // A refusal shows in the dialog, which stays open.
        let confirmed = controller.borrow_mut().confirm_keyword_dialog();
        if let Ok(message) = confirmed {
            report(&app, &controller, Ok(message));
            app.invoke_focus_current();
        }
    });

    let (weak, controller) = (app.as_weak(), Rc::clone(library));
    state.on_dialog_cancel(move || {
        controller.borrow_mut().close_keyword_dialog();
        if let Some(app) = weak.upgrade() {
            app.invoke_focus_current();
        }
    });

    let controller = Rc::clone(library);
    state.on_pick_filter(move |text| controller.borrow_mut().filter_keyword_picks(&text));

    let (weak, controller) = (app.as_weak(), Rc::clone(library));
    state.on_pick_choose(move |index| {
        let Some(app) = weak.upgrade() else {
            return;
        };
        let chosen = controller
            .borrow_mut()
            .choose_keyword_pick(usize::try_from(index).unwrap_or(0));
        if let Ok(message) = chosen {
            report(&app, &controller, Ok(message));
            app.invoke_focus_current();
        }
    });

    let controller = Rc::clone(library);
    state.on_add_edited(move |text| controller.borrow_mut().stage_add_keywords(&text));

    let controller = Rc::clone(library);
    state.on_add_complete(move |keyword| controller.borrow_mut().complete_add_keyword(&keyword));
}
