//! Sources and collections (#228): `library.source`, `library.sidebar` and
//! `library.collection.*`, with the Archive sidebar's, the dialogs' and the
//! Info panel's callbacks, which do what these commands do.
//!
//! B and the collection commands apply to the photos culling applies to:
//! the grid selection, the active photo of a survey, the active side of a
//! comparison, or the photo in the Loupe or Develop.

use std::cell::RefCell;
use std::rc::Rc;

use catalog_sqlite::{CollectionId, CollectionKind, PhotoId};
use slint::ComponentHandle;

use super::library::{Context, always, in_grid, in_grid_view, surveying};
use super::{CommandSpec, ParamKind, ParamSpec, Params, Registry};
use crate::layout::LayoutHandle;
use crate::library::{LibraryController, Source};
use crate::{AppWindow, CollectionState, Editor, LibraryState, SmartState, browse};

fn id_param(name: &'static str, doc: &'static str) -> ParamSpec {
    ParamSpec::optional(
        name,
        ParamKind::Integer {
            min: 0,
            max: i64::MAX,
        },
        doc,
    )
}

/// The photos B applies to.
pub fn b_photos(
    app: &AppWindow,
    library: &RefCell<LibraryController>,
    editor: &Editor,
) -> Vec<PhotoId> {
    if surveying(app) {
        return library.borrow().survey_active().into_iter().collect();
    }
    if in_grid(app) {
        return library.borrow().selection_ids();
    }
    if editor.comparing() && editor.develop.active_pane() == 1 {
        return editor.candidate().into_iter().collect();
    }
    editor
        .edits
        .borrow()
        .photo_id()
        .cloned()
        .into_iter()
        .collect()
}

/// Says what a collection change did: in the grid's status line, or on
/// the stage with a toast.
pub(super) fn report(
    app: &AppWindow,
    library: &RefCell<LibraryController>,
    outcome: Result<String, String>,
) {
    let message = match outcome {
        Ok(message) if message.is_empty() => return,
        Ok(message) => message,
        Err(error) => {
            eprintln!("lysarkiv warning: {error}");
            capitalized(&error)
        }
    };
    if !in_grid(app) && !super::library::comparing(app) {
        crate::loupe::show_toast(app, &message);
    }
    browse::tell(app, library, message);
}

fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// B and Shift-B: the photos in or out of `collection` (the target
/// without one); `advance` moves on to the next photo.
pub fn toggle(
    app: &AppWindow,
    library: &RefCell<LibraryController>,
    editor: &Editor,
    collection: Option<i64>,
    advance: bool,
) {
    if surveying(app) {
        let outcome = library
            .borrow_mut()
            .toggle_survey_photo(collection, advance);
        report(app, library, outcome);
        return;
    }
    if in_grid(app) {
        let outcome = library.borrow_mut().toggle_selection(collection, advance);
        report(app, library, outcome);
        return;
    }
    let target = library.borrow().collection_or_target(collection);
    let Some(photo) = b_photos(app, library, editor).pop() else {
        report(
            app,
            library,
            Err("this photo is not in the archive".to_owned()),
        );
        return;
    };
    let outcome = target.and_then(|target| {
        // Look ahead first: the photo may leave the shown collection.
        let next = (advance && !editor.comparing())
            .then(|| browse::next_in_sequence(library, &photo, true))
            .flatten();
        let outcome = library
            .borrow_mut()
            .toggle_in_collection(target, std::slice::from_ref(&photo))?;
        Ok((outcome, next))
    });
    match outcome {
        Ok((message, next)) => {
            report(app, library, Ok(message));
            if let Some(next) = next {
                browse::step_to(app, library, editor, &next);
            }
        }
        Err(error) => report(app, library, Err(error)),
    }
}

/// Shows `source` in the grid, leaving a comparison or survey.
pub fn show_source(
    app: &AppWindow,
    library: &RefCell<LibraryController>,
    editor: &Editor,
    source: Source,
) -> Result<(), String> {
    crate::compare::end(library, editor);
    if let Source::Folder(folder) = &source {
        browse::open_folder(app, library, folder, false);
        return Ok(());
    }
    let shown = library.borrow_mut().show_source(source);
    browse::show_grid(app, library);
    shown
}

pub(super) fn register(registry: &Registry, context: &Context) {
    for (id, label, description, forward) in [
        (
            "library.back",
            "Back",
            "Goes back to the previous Archive source and returns to the grid.",
            false,
        ),
        (
            "library.forward",
            "Forward",
            "Goes forward to the next Archive source and returns to the grid.",
            true,
        ),
    ] {
        registry.register(
            CommandSpec::new(id, label, description).menu("Archive"),
            context.when(move |app| {
                let state = app.global::<LibraryState>();
                if forward {
                    state.get_can_go_forward()
                } else {
                    state.get_can_go_back()
                }
            }),
            context.run(move |app, library, editor, _| {
                library.borrow_mut().navigate_history(forward)?;
                crate::compare::end(library, editor);
                browse::show_grid(app, library);
                Ok(())
            }),
        );
    }

    registry.register(
        CommandSpec::new(
            "library.source",
            "Show Source",
            "Shows a source in the grid, as a click in the Archive sidebar does: `all` (All \
             Photos), `quick` (the Quick Collection), `missing` (Missing Photos, #227 step 4), `import` \
             (Previous Import, #305), `collection` (by `id`; a set shows every \
             photo of its collections), `keyword` (by `id`: the photos with it or a keyword \
             below it), `volume` (by `id`: every photo on it, from the \
             archive) or `folder` (by `path`, or by the archive `id` in `ui.inspect`'s \
             `folders`: what the archive has there, checked while it shows and added to only \
             as Settings ▸ Folders says, #399). `subfolders` turns Archive ▸ \
             Include Subfolders on or off for the session (alone, it applies to the source \
             shown). The filter is kept per source for the session.",
        )
        .param(ParamSpec::optional(
            "kind",
            ParamKind::choice(&[
                "all",
                "quick",
                "missing",
                "import",
                "collection",
                "keyword",
                "volume",
                "folder",
            ]),
            "The kind of source.",
        ))
        .param(id_param(
            "id",
            "The collection's, keyword's, volume's or folder's id.",
        ))
        .param(ParamSpec::optional(
            "path",
            ParamKind::Text,
            "The folder (`kind: folder`).",
        ))
        .param(ParamSpec::optional(
            "subfolders",
            ParamKind::Bool,
            "Include subfolders' photos in a folder.",
        )),
        context.when(always),
        context.run(|app, library, editor, params| {
            if let Some(on) = params.bool("subfolders") {
                library.borrow_mut().set_include_subfolders(on);
            }
            let Some(kind) = params.text("kind") else {
                return if params.bool("subfolders").is_some() {
                    Ok(())
                } else {
                    Err("`kind` names the source".to_owned())
                };
            };
            let source = match kind {
                "all" => Source::All,
                "missing" => Source::Missing,
                "import" => library
                    .borrow()
                    .previous_import()
                    .ok_or("there is no previous import")?,
                "quick" => Source::Collection(
                    library
                        .borrow()
                        .quick_collection()
                        .ok_or("collections are unavailable")?,
                ),
                "collection" => {
                    let id = params.integer("id").ok_or("`id` names the collection")?;
                    Source::Collection(library.borrow().known_collection(id)?)
                }
                "keyword" => {
                    let id = params.integer("id").ok_or("`id` names the keyword")?;
                    Source::Keyword(library.borrow().known_keyword(id)?)
                }
                kind => super::folders::place_source(
                    library,
                    kind,
                    params.integer("id"),
                    params.text("path"),
                )?,
            };
            show_source(app, library, editor, source)
        }),
    );

    registry.register(
        CommandSpec::new(
            "library.collection.new",
            "New Collection…",
            "Makes a collection (or with `kind: set`, a collection set) named `name` inside \
             the set `parent` (0 or none: the top level). `add: selection` puts the photos B \
             applies to in it, `add: quick` moves the Quick Collection's photos into it; \
             `target` makes it the target collection. `kind: smart` makes a smart collection \
             whose photos are those its `rules` match (see docs/design/collections-and-keywords.md, \
             Smart collections). Without `name` it opens the dialog, or for `smart` the rules \
             editor, starting from `rules` if given (Cmd-N). One undo step.",
        )
        .menu("Archive")
        .param(ParamSpec::optional("name", ParamKind::Text, "Its name."))
        .param(id_param(
            "parent",
            "The set it goes in; 0 for the top level.",
        ))
        .param(ParamSpec::optional(
            "kind",
            ParamKind::choice(&["collection", "set", "smart"]),
            "A collection (the default), a set or a smart collection.",
        ))
        .param(ParamSpec::optional(
            "rules",
            ParamKind::Object,
            "A smart collection's rules: {\"match\": \"all\"|\"any\", \"rules\": \
             [{\"field\", \"op\", \"value\", ...}, or a group {\"match\", \"rules\"}]}; \
             a folder's value may be its absolute path.",
        ))
        .param(ParamSpec::optional(
            "add",
            ParamKind::choice(&["selection", "quick", "none"]),
            "Photos to put in it (none by default).",
        ))
        .param(ParamSpec::optional(
            "target",
            ParamKind::Bool,
            "Make it the target collection.",
        )),
        context.when(always),
        context.run(|app, library, editor, params| {
            if params.text("kind") == Some("smart") {
                return new_smart(app, library, params);
            }
            let kind = match params.text("kind") {
                Some("set") => CollectionKind::Set,
                _ => CollectionKind::Collection,
            };
            let photos = b_photos(app, library, editor);
            let Some(name) = params.text("name") else {
                library.borrow_mut().open_new_dialog(kind, photos);
                return Ok(());
            };
            let parent = params
                .integer("parent")
                .filter(|id| *id > 0)
                .map(|id| library.borrow().known_collection(id))
                .transpose()?;
            let add = params.text("add").unwrap_or("none");
            let photos = if add == "selection" {
                photos
            } else {
                Vec::new()
            };
            let made = library.borrow_mut().create_collection(
                kind,
                name,
                parent,
                &photos,
                add == "quick",
                params.bool("target").unwrap_or(false),
            );
            let made = made.map(|(_, message)| message);
            let failed = made.as_ref().err().cloned();
            report(app, library, made);
            failed.map_or(Ok(()), Err)
        }),
    );

    registry.register(
        CommandSpec::new(
            "library.collection.rules",
            "Edit Rules…",
            "Replaces a smart collection's `rules` (as `library.collection.new` takes them); \
             without `rules` it opens the rules editor. One undo step.",
        )
        .param(ParamSpec::required(
            "collection",
            ParamKind::Integer {
                min: 1,
                max: i64::MAX,
            },
            "The smart collection.",
        ))
        .param(ParamSpec::optional(
            "rules",
            ParamKind::Object,
            "Its new rules.",
        )),
        context.when(always),
        context.run(|app, library, _, params| {
            let id = known(library, params, "collection")?;
            match params.value("rules") {
                None => library.borrow_mut().open_rules_editor(id),
                Some(rules) => {
                    let rules = library.borrow().rules_from_value(rules)?;
                    let changed = library.borrow_mut().set_collection_rules(id, &rules);
                    finish(app, library, changed)
                }
            }
        }),
    );

    registry.register(
        CommandSpec::new(
            "library.collection.rename",
            "Rename Collection…",
            "Renames a set or collection; without `name` it opens the dialog. One undo step.",
        )
        .param(ParamSpec::required(
            "collection",
            ParamKind::Integer {
                min: 1,
                max: i64::MAX,
            },
            "The set or collection.",
        ))
        .param(ParamSpec::optional(
            "name",
            ParamKind::Text,
            "The new name.",
        )),
        context.when(always),
        context.run(|app, library, _, params| {
            let id = known(library, params, "collection")?;
            match params.text("name") {
                None => library.borrow_mut().open_rename_dialog(id),
                Some(name) => {
                    let renamed = library.borrow_mut().rename_collection(id, name);
                    finish(app, library, renamed)
                }
            }
        }),
    );

    registry.register(
        CommandSpec::new(
            "library.collection.move",
            "Move Collection…",
            "Moves a set or collection into the set `parent` (0: the top level); without \
             `parent` it opens the dialog. One undo step.",
        )
        .param(ParamSpec::required(
            "collection",
            ParamKind::Integer {
                min: 1,
                max: i64::MAX,
            },
            "The set or collection.",
        ))
        .param(id_param(
            "parent",
            "The set it goes in; 0 for the top level.",
        )),
        context.when(always),
        context.run(|app, library, _, params| {
            let id = known(library, params, "collection")?;
            let Some(parent) = params.integer("parent") else {
                return library.borrow_mut().open_move_dialog(id);
            };
            let parent = (parent > 0)
                .then(|| library.borrow().known_collection(parent))
                .transpose()?;
            let moved = library.borrow_mut().move_collection(id, parent);
            finish(app, library, moved)
        }),
    );

    registry.register(
        CommandSpec::new(
            "library.collection.delete",
            "Delete Collection",
            "Deletes a set (with everything in it) or a collection. Photos are never touched: \
             only the collection goes, as one undo step. The sidebar's Delete… asks first; \
             `confirm: true` opens that dialog.",
        )
        .param(ParamSpec::required(
            "collection",
            ParamKind::Integer {
                min: 1,
                max: i64::MAX,
            },
            "The set or collection.",
        ))
        .param(ParamSpec::optional(
            "confirm",
            ParamKind::Bool,
            "Ask first, in the dialog.",
        )),
        context.when(always),
        context.run(|app, library, _, params| {
            let id = known(library, params, "collection")?;
            if params.bool("confirm").unwrap_or(false) {
                return library.borrow_mut().open_delete_dialog(id);
            }
            let deleted = library.borrow_mut().delete_collection(id);
            finish(app, library, deleted)
        }),
    );

    registry.register(
        CommandSpec::new(
            "library.collection.add",
            "Add to Collection",
            "Adds the photos B applies to (the grid selection, or the photo shown) to \
             `collection`, the target without it. One undo step.",
        )
        .param(id_param(
            "collection",
            "The collection; the target without it.",
        )),
        context.when(always),
        context.run(|app, library, editor, params| {
            let id = library
                .borrow()
                .collection_or_target(params.integer("collection"))?;
            let photos = b_photos(app, library, editor);
            let added = if in_grid_view(app) {
                library
                    .borrow_mut()
                    .add_selection_to_collection(id, &photos)
            } else {
                library.borrow_mut().add_to_collection(id, &photos)
            };
            finish(app, library, added)
        }),
    );

    let library = Rc::downgrade(&context.library);
    let app = context.app.clone();
    let removable = move || {
        let Some(app) = app.upgrade() else {
            return false;
        };
        // In the grid only with a collection shown, so Delete does
        // nothing elsewhere.
        !in_grid_view(&app)
            || library.upgrade().is_some_and(|library| {
                library
                    .try_borrow()
                    .is_ok_and(|library| library.source_removable())
            })
    };
    registry.register(
        CommandSpec::new(
            "library.collection.remove",
            "Remove from Collection",
            "Removes the photos B applies to from `collection`, or without it from the \
             collection the grid shows (Delete or Backspace). The photos stay in the archive \
             and on disk. One undo step.",
        )
        .param(id_param(
            "collection",
            "The collection; the one the grid shows without it.",
        )),
        removable,
        context.run(|app, library, editor, params| {
            let removed = match params.integer("collection") {
                None if in_grid_view(app) => library.borrow_mut().remove_selection_from_source(),
                None => Err("`collection` names the collection".to_owned()),
                Some(id) => {
                    let id = library.borrow().collection_or_target(Some(id))?;
                    let photos = b_photos(app, library, editor);
                    if in_grid_view(app) {
                        library
                            .borrow_mut()
                            .remove_selection_from_collection(id, &photos)
                    } else {
                        library.borrow_mut().remove_from_collection(id, &photos)
                    }
                }
            };
            finish(app, library, removed)
        }),
    );

    registry.register(
        CommandSpec::new(
            "library.collection.toggle",
            "Add to Target Collection",
            "B: puts the photos culling applies to in the target collection (or \
             `collection`), or takes them out when every one is in it already. In the grid, \
             the Loupe, Develop (no tool open), Compare's active side and Survey. `advance` \
             (Shift-B) moves on to the next photo. One undo step.",
        )
        .menu("Archive")
        .param(id_param(
            "collection",
            "The collection; the target without it.",
        ))
        .param(super::library::advance_param()),
        context.when(always),
        context.run(|app, library, editor, params| {
            toggle(
                app,
                library,
                editor,
                params.integer("collection"),
                params.bool("advance").unwrap_or(false),
            );
            Ok(())
        }),
    );

    registry.register(
        CommandSpec::new(
            "library.collection.target",
            "Set as Target Collection",
            "Makes `collection` the target collection, which B adds to and whose photos show \
             ● (without it, the Quick Collection again). Kept with the layout; not an undo \
             step.",
        )
        .param(id_param(
            "collection",
            "The collection; the Quick Collection without it.",
        )),
        context.when(always),
        context.run(|app, library, _, params| {
            let id = match params.integer("collection") {
                Some(id) => CollectionId::from_catalog(id),
                None => library
                    .borrow()
                    .quick_collection()
                    .ok_or("collections are unavailable")?,
            };
            let set = library.borrow_mut().set_target(id);
            finish(app, library, set)
        }),
    );

    registry.register(
        CommandSpec::new(
            "library.collection.pick",
            "Add to Collection…",
            "Opens the collection picker for the photos B applies to: type to filter, Return \
             adds them to the highlighted collection.",
        )
        .menu("Archive"),
        context.when(always),
        context.run(|app, library, editor, _| {
            let photos = b_photos(app, library, editor);
            if in_grid_view(app) {
                library.borrow_mut().open_grid_picker(photos)
            } else {
                library.borrow_mut().open_picker(photos)
            }
        }),
    );

    registry.register(
        CommandSpec::new(
            "library.collection.clear",
            "Clear Quick Collection",
            "Takes every photo out of the Quick Collection (the photos stay in the archive \
             and on disk). One undo step.",
        )
        .menu("Archive"),
        context.when(always),
        context.run(|app, library, _, _| {
            let cleared = library.borrow_mut().clear_quick_collection();
            finish(app, library, cleared)
        }),
    );
}

/// `library.collection.new {kind: smart}`: makes it, or opens the editor.
fn new_smart(
    app: &AppWindow,
    library: &RefCell<LibraryController>,
    params: &Params,
) -> Result<(), String> {
    let rules = params
        .value("rules")
        .map(|rules| library.borrow().rules_from_value(rules))
        .transpose()?;
    let parent = match params.integer("parent") {
        Some(0) => None,
        Some(id) => Some(library.borrow().known_collection(id)?),
        None if params.text("name").is_none() => library.borrow().highlighted_set(),
        None => None,
    };
    let Some(name) = params.text("name") else {
        return library.borrow_mut().open_smart_editor(parent, rules);
    };
    let rules = rules.ok_or("a smart collection needs `rules`")?;
    let made = library
        .borrow_mut()
        .create_smart_collection(name, parent, &rules)
        .map(|(_, message)| message);
    finish(app, library, made)
}

fn known(
    library: &RefCell<LibraryController>,
    params: &Params,
    name: &str,
) -> Result<CollectionId, String> {
    let id = params
        .integer(name)
        .ok_or_else(|| format!("`{name}` names the collection"))?;
    library.borrow().known_collection(id)
}

/// Reports `outcome` and returns its error, for the control channel.
pub(super) fn finish(
    app: &AppWindow,
    library: &RefCell<LibraryController>,
    outcome: Result<String, String>,
) -> Result<(), String> {
    let failed = outcome.as_ref().err().cloned();
    report(app, library, outcome);
    failed.map_or(Ok(()), Err)
}

/// `library.sidebar`, kept with the layout, and the sidebar's, the
/// dialogs' and the Info panel's callbacks.
pub fn install(
    registry: &Registry,
    app: &AppWindow,
    library: &Rc<RefCell<LibraryController>>,
    editor: &Rc<Editor>,
    layout: LayoutHandle,
) {
    let saved = layout.clone();
    library.borrow_mut().restore_sidebar(
        layout.sidebar_prefs(),
        Box::new(move |prefs| saved.set_sidebar_prefs(prefs)),
    );

    let (weak, controller) = (app.as_weak(), Rc::clone(library));
    registry.register(
        CommandSpec::new(
            "library.sidebar",
            "Show Archive Sidebar",
            "Shows or hides the Archive sidebar in the grid (Tab; toggles without `shown`), \
             and opens or closes one of its levels: `section` is `catalog`, `folders`, \
             `collections`, `keywords`, a volume's `volume.<id>`, a folder's \
             `folder.<volume>:<path>`, a set's `collection.<id>` or a keyword's \
             `keyword.<id>` (the `key` of `ui.inspect`'s sidebar rows), `expanded` \
             its state (toggles without it). `reveal` opens the levels above the source's row \
             and scrolls to it, as a click on the header's label does. Kept with the layout.",
        )
        .menu("Archive")
        .param(ParamSpec::optional("shown", ParamKind::Bool, "Shown."))
        .param(ParamSpec::optional(
            "section",
            ParamKind::Text,
            "A section, volume, folder, set or keyword to open or close (as above).",
        ))
        .param(ParamSpec::optional(
            "expanded",
            ParamKind::Bool,
            "Open; toggles without it.",
        ))
        .param(ParamSpec::optional(
            "reveal",
            ParamKind::Bool,
            "Show the sidebar and find the source's row.",
        )),
        || true,
        move |_, params: &Params| {
            let Some(app) = weak.upgrade() else {
                return Ok(());
            };
            if params.bool("reveal") == Some(true) {
                layout.show_library_sidebar(&app, Some(true));
                return controller.borrow_mut().reveal_source();
            }
            if let Some(section) = params.text("section") {
                let key = match section {
                    "catalog" | "folders" | "collections" | "keywords" => {
                        format!("section.{section}")
                    }
                    other => other.to_owned(),
                };
                controller
                    .borrow_mut()
                    .expand_key(&key, params.bool("expanded"))?;
                if params.bool("shown").is_none() {
                    return Ok(());
                }
            }
            layout.show_library_sidebar(&app, params.bool("shown"));
            Ok(())
        },
    );

    let state = app.global::<CollectionState>();
    let (weak, controller, develop) = (app.as_weak(), Rc::clone(library), Rc::clone(editor));
    state.on_activate(move |index| {
        let Some(app) = weak.upgrade() else {
            return;
        };
        let source = usize::try_from(index)
            .ok()
            .and_then(|index| controller.borrow_mut().activate_row(index));
        if let Some(source) = source
            && let Err(error) = show_source(&app, &controller, &develop, source)
        {
            report(&app, &controller, Err(error));
        }
    });

    let controller = Rc::clone(library);
    state.on_expand(move |index, open| {
        if let Ok(index) = usize::try_from(index) {
            controller.borrow_mut().expand_row(index, open);
        }
    });

    let (weak, controller, develop) = (app.as_weak(), Rc::clone(library), Rc::clone(editor));
    state.on_row_action(move |index, action| {
        let Some(app) = weak.upgrade() else {
            return;
        };
        let Ok(index) = usize::try_from(index) else {
            return;
        };
        if super::keywords::is_row_action(&action) {
            super::keywords::row_action(&app, &controller, &develop, index, &action);
            return;
        }
        if let Some(outcome) =
            super::folders::row_action(&app, &controller, &develop, index, action.as_str())
        {
            report(&app, &controller, outcome);
            return;
        }
        let row = controller.borrow().row_collection(index);
        let photos = || b_photos(&app, &controller, &develop);
        let outcome: Result<String, String> = match (action.as_str(), row) {
            ("new-collection" | "new-set", parent) => {
                let kind = if action == "new-set" {
                    CollectionKind::Set
                } else {
                    CollectionKind::Collection
                };
                let photos = photos();
                let mut library = controller.borrow_mut();
                match parent {
                    Some(parent) => library.open_new_dialog_inside(kind, parent, photos),
                    None => library.open_new_dialog(kind, photos),
                }
                Ok(String::new())
            }
            ("new-smart", parent) => {
                let parent = parent.or_else(|| controller.borrow().highlighted_set());
                controller
                    .borrow_mut()
                    .open_smart_editor(parent, None)
                    .map(|()| String::new())
            }
            (_, None) => Ok(String::new()),
            ("edit-rules", Some(id)) => controller
                .borrow_mut()
                .open_rules_editor(id)
                .map(|()| String::new()),
            ("target", Some(id)) => controller.borrow_mut().set_target(id),
            ("add", Some(id)) => {
                let photos = photos();
                if in_grid_view(&app) {
                    controller
                        .borrow_mut()
                        .add_selection_to_collection(id, &photos)
                } else {
                    controller.borrow_mut().add_to_collection(id, &photos)
                }
            }
            ("clear", Some(_)) => controller.borrow_mut().clear_quick_collection(),
            ("rename", Some(id)) => controller
                .borrow_mut()
                .open_rename_dialog(id)
                .map(|()| String::new()),
            ("move", Some(id)) => controller
                .borrow_mut()
                .open_move_dialog(id)
                .map(|()| String::new()),
            ("delete", Some(id)) => controller
                .borrow_mut()
                .open_delete_dialog(id)
                .map(|()| String::new()),
            ("offline-pin", Some(id)) => {
                let marked = controller.borrow().collection_marked(id);
                controller.borrow_mut().set_collection_offline(id, !marked)
            }
            (other, _) => Err(format!("unknown sidebar action {other}")),
        };
        report(&app, &controller, outcome);
    });

    let (weak, controller) = (app.as_weak(), Rc::clone(library));
    state.on_dialog_confirm(move || {
        let Some(app) = weak.upgrade() else {
            return;
        };
        // A refusal shows in the dialog, which stays open.
        let confirmed = controller.borrow_mut().confirm_dialog();
        if let Ok(message) = confirmed {
            report(&app, &controller, Ok(message));
            app.invoke_focus_current();
        }
    });

    let (weak, controller) = (app.as_weak(), Rc::clone(library));
    state.on_dialog_cancel(move || {
        controller.borrow_mut().close_dialog();
        if let Some(app) = weak.upgrade() {
            app.invoke_focus_current();
        }
    });

    let controller = Rc::clone(library);
    state.on_picker_filter(move |text| controller.borrow_mut().filter_picker(&text));

    let (weak, controller) = (app.as_weak(), Rc::clone(library));
    state.on_picker_choose(move |index| {
        let Some(app) = weak.upgrade() else {
            return;
        };
        let chosen = controller
            .borrow_mut()
            .choose_in_picker(usize::try_from(index).unwrap_or(0));
        if let Ok(message) = chosen {
            report(&app, &controller, Ok(message));
            app.invoke_focus_current();
        }
    });

    let (weak, controller) = (app.as_weak(), Rc::clone(library));
    state.on_remove_from(move |id| {
        let Some(app) = weak.upgrade() else {
            return;
        };
        let photo = controller.borrow().info_photo_id();
        let outcome = match photo {
            Some(photo) => controller
                .borrow_mut()
                .remove_from_collection(CollectionId::from_catalog(i64::from(id)), &[photo]),
            None => Ok(String::new()),
        };
        report(&app, &controller, outcome);
    });

    let (weak, controller) = (app.as_weak(), Rc::clone(library));
    state.on_pick(move || {
        let Some(app) = weak.upgrade() else {
            return;
        };
        let photo = controller.borrow().info_photo_id();
        let opened = controller
            .borrow_mut()
            .open_picker(photo.into_iter().collect());
        if let Err(error) = opened {
            report(&app, &controller, Err(error));
        }
    });

    install_smart_editor(app, library);
}

/// The rules editor's callbacks (#228 step 5).
fn install_smart_editor(app: &AppWindow, library: &Rc<RefCell<LibraryController>>) {
    let state = app.global::<SmartState>();
    let row = |index: i32| usize::try_from(index).unwrap_or(usize::MAX);
    let controller = Rc::clone(library);
    state.on_set_match(move |value| controller.borrow_mut().smart_set_match(&value));
    let controller = Rc::clone(library);
    state.on_set_parent(move |value| controller.borrow_mut().smart_set_parent(&value));
    let controller = Rc::clone(library);
    state.on_set_group_match(move |index, value| {
        controller
            .borrow_mut()
            .smart_set_group_match(row(index), &value);
    });
    let controller = Rc::clone(library);
    state.on_set_field(move |index, value| {
        controller.borrow_mut().smart_set_field(row(index), &value);
    });
    let controller = Rc::clone(library);
    state.on_set_op(move |index, value| controller.borrow_mut().smart_set_op(row(index), &value));
    let controller = Rc::clone(library);
    state.on_set_value(move |index, value| {
        controller.borrow_mut().smart_set_value(row(index), &value);
    });
    let controller = Rc::clone(library);
    state.on_set_value2(move |index, value| {
        controller.borrow_mut().smart_set_value2(row(index), &value);
    });
    let controller = Rc::clone(library);
    state.on_set_unit(move |index, value| {
        controller.borrow_mut().smart_set_unit(row(index), &value);
    });
    let controller = Rc::clone(library);
    state.on_add_rule(move |index| controller.borrow_mut().smart_add_rule(index));
    let controller = Rc::clone(library);
    state.on_remove_row(move |index| controller.borrow_mut().smart_remove_row(row(index)));
    let controller = Rc::clone(library);
    state.on_add_group(move || controller.borrow_mut().smart_add_group());

    let (weak, controller) = (app.as_weak(), Rc::clone(library));
    state.on_confirm(move || {
        let Some(app) = weak.upgrade() else {
            return;
        };
        // A refusal shows in the editor, which stays open.
        let confirmed = controller.borrow_mut().confirm_smart_editor();
        if let Ok(message) = confirmed {
            report(&app, &controller, Ok(message));
            app.invoke_focus_current();
        }
    });

    let (weak, controller) = (app.as_weak(), Rc::clone(library));
    state.on_cancel(move || {
        controller.borrow_mut().close_smart_editor();
        if let Some(app) = weak.upgrade() {
            app.invoke_focus_current();
        }
    });
}
