//! Library commands: culling, the Library's undo stack, grid selection and
//! navigation, stepping through photos in Develop and the Loupe, folders,
//! switching between the grid, Compare, Survey, the Loupe and Develop,
//! comparing and surveying, and editing descriptive metadata (#191).

use std::cell::RefCell;
use std::path::Path;
use std::rc::{Rc, Weak};
use std::time::Duration;

use catalog_sqlite::{ColorLabel, Flag, KeywordId, VolumeId};
use photo_metadata::EditField;
use slint::ComponentHandle;

use super::{CommandSpec, ParamKind, ParamSpec, Params, Registry};
use crate::library::culling::{CullCommand, label_name};
use crate::library::filter::{AvailabilityChoice, FLAG_NAMES, FilterChange, LABELS};
use crate::library::survey::SurveyMove;
use crate::library::{LibraryController, NavKey};
use crate::{
    AppWindow, CompareState, CullState, Editor, InfoState, LibraryState, LoupeState, browse,
};

/// What a library handler gets: the window, the Library and the editor.
pub(super) struct Context {
    pub(super) app: slint::Weak<AppWindow>,
    pub(super) library: Rc<RefCell<LibraryController>>,
    pub(super) editor: Weak<Editor>,
}

type Action =
    dyn Fn(&AppWindow, &RefCell<LibraryController>, &Editor, &Params) -> Result<(), String>;

impl Context {
    pub(super) fn run_async<F: std::future::Future<Output = Result<(), String>> + 'static>(
        &self,
        action: impl Fn(AppWindow, Rc<RefCell<LibraryController>>, Rc<Editor>, Params) -> F + 'static,
    ) -> impl Fn(&Registry, &Params) -> Result<(), String> + 'static {
        let (app, library, editor) = (
            self.app.clone(),
            Rc::clone(&self.library),
            self.editor.clone(),
        );
        move |_, params| match (app.upgrade(), editor.upgrade()) {
            (Some(app), Some(editor)) => {
                let future = action(
                    app.clone_strong(),
                    Rc::clone(&library),
                    editor,
                    params.clone(),
                );
                crate::library::picker::run(&app, future)
            }
            _ => Ok(()),
        }
    }

    pub(super) fn run(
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

    pub(super) fn when(
        &self,
        predicate: impl Fn(&AppWindow) -> bool + 'static,
    ) -> impl Fn() -> bool + 'static {
        let app = self.app.clone();
        move || app.upgrade().is_some_and(|app| predicate(&app))
    }
}

pub(super) fn in_grid(app: &AppWindow) -> bool {
    app.global::<LibraryState>().get_active()
}

pub(super) fn has_source(app: &AppWindow) -> bool {
    app.global::<LibraryState>().get_has_source()
}

pub(super) fn comparing(app: &AppWindow) -> bool {
    app.global::<CompareState>().get_active()
}

/// In the grid itself, not surveying.
pub(super) fn in_grid_view(app: &AppWindow) -> bool {
    in_grid(app) && !surveying(app)
}

/// Open in Develop's conditions, each on its own, so a refusal can say
/// which one failed: the grid shows (not Develop, the Loupe's stage, or
/// Survey), the Library isn't borrowed, and the selection is a shown photo.
pub struct OpenConditions {
    pub grid: bool,
    pub surveying: bool,
    pub library_borrowed: bool,
    pub selected: Option<usize>,
    pub shown: Option<usize>,
    pub selected_shown: bool,
}

impl OpenConditions {
    pub fn of(app: &AppWindow, library: &RefCell<LibraryController>) -> Self {
        let borrowed = library.try_borrow();
        let (selected, shown, selected_shown) = match &borrowed {
            Ok(library) => (
                library.selected_index(),
                Some(library.shown_count()),
                library.selected_photo().is_some(),
            ),
            Err(_) => (None, None, false),
        };
        Self {
            grid: in_grid(app),
            surveying: surveying(app),
            library_borrowed: borrowed.is_err(),
            selected,
            shown,
            selected_shown,
        }
    }

    pub fn enabled(&self) -> bool {
        self.grid && !self.surveying && !self.library_borrowed && self.selected_shown
    }

    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "grid": self.grid,
            "surveying": self.surveying,
            "library_borrowed": self.library_borrowed,
            "selected": self.selected,
            "shown": self.shown,
            "selected_shown": self.selected_shown,
        })
    }
}

pub(super) fn surveying(app: &AppWindow) -> bool {
    crate::survey::active(app)
}

pub(super) fn in_loupe(app: &AppWindow) -> bool {
    crate::loupe::active(app)
}

pub(super) fn always(_: &AppWindow) -> bool {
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

pub(super) fn advance_param() -> ParamSpec {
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
    register_filter(registry, &context);
    register_compare(registry, &context);
    register_survey(registry, &context);
    register_info(registry, &context);
    register_reference(registry, &context);
    super::collections::register(registry, &context);
    super::folders::register(registry, &context);
    super::import::register(registry, &context);
    super::keywords::register(registry, &context);
    super::photo::register(registry, &context);
    super::previews::register(registry, &context);
    super::relink::register(registry, &context);
    super::remove::register(registry, &context);
    super::versions::register(registry, &context);
    super::sidecars::register(registry, &context);
    super::stacks::register(registry, &context);
    register_volumes(registry, &context);
}

/// How long `library.open_folder` waits to learn whether its path is a
/// folder before leaving it to the scan.
const FOLDER_CHECK: Duration = Duration::from_millis(250);

/// Whether `path` is a folder, or `None` if its file system did not say in
/// time (or its volume is not responding).
fn is_folder(mounts: &std::sync::Arc<dyn library_index::MountSource>, path: &Path) -> Option<bool> {
    crate::library::volumes::is_folder(mounts, path, FOLDER_CHECK)
}

fn volume_param() -> ParamSpec {
    ParamSpec::required(
        "volume",
        ParamKind::Integer {
            min: 1,
            max: i64::MAX,
        },
        "The volume's id (`ui.inspect` `library.volumes[].id`).",
    )
}

fn volume_of(params: &Params) -> Result<VolumeId, String> {
    params
        .integer("volume")
        .map(VolumeId::from_catalog)
        .ok_or_else(|| "volume is required".to_owned())
}

/// The volumes behind the catalog's folders (#227).
fn register_volumes(registry: &Registry, context: &Context) {
    registry.register(
        CommandSpec::new(
            "library.volume.connect",
            "Connect",
            "Asks macOS to mount a network volume's share: `volume`, or without it the \
             source's (Library ▸ Connect Volume).",
        )
        .param(ParamSpec::optional(
            "volume",
            ParamKind::Integer {
                min: 1,
                max: i64::MAX,
            },
            "The volume's id (`ui.inspect` `library.volumes[].id`).",
        )),
        context.when(always),
        context.run(|_, library, _, params| {
            let volume = match params.integer("volume") {
                Some(id) => VolumeId::from_catalog(id),
                None => library
                    .borrow()
                    .source_volume()
                    .ok_or("the source is not on a volume")?,
            };
            library.borrow_mut().connect_volume(volume)
        }),
    );
    registry.register(
        CommandSpec::new(
            "library.volume.rename",
            "Rename Volume",
            "The app's own name for a volume; an empty or absent `label` goes back to the volume's own name.",
        )
        .param(volume_param())
        .param(ParamSpec::optional("label", ParamKind::Text, "The name.")),
        context.when(always),
        context.run(|_, library, _, params| {
            let label = params
                .text("label")
                .map(str::trim)
                .filter(|label| !label.is_empty())
                .map(str::to_owned);
            library.borrow_mut().rename_volume(volume_of(params)?, label)
        }),
    );
    registry.register(
        CommandSpec::new(
            "library.volume.identify",
            "Identify Volume",
            "Answers whether a mounted volume is a known one: `accept` uses it for the known volume, otherwise the two are kept separate. Both answers are remembered.",
        )
        .param(volume_param())
        .param(ParamSpec::required(
            "accept",
            ParamKind::Bool,
            "Use it for the known volume.",
        )),
        context.when(always),
        context.run(|_, library, _, params| {
            let accept = params.bool("accept").ok_or("accept is required")?;
            library
                .borrow_mut()
                .identify_volume(volume_of(params)?, accept)
        }),
    );
    registry.register(
        CommandSpec::new(
            "library.volume.refresh",
            "Check Volumes",
            "Looks at the mounted volumes again now (the app also does on mounts, unmounts, wake, activation and every 30 s).",
        ),
        context.when(always),
        context.run(|_, library, _, _| library.borrow().refresh_volumes()),
    );
}

/// View ▸ Show Lightroom Reference (#185).
fn register_reference(registry: &Registry, context: &Context) {
    let (app, library) = (context.app.clone(), Rc::clone(&context.library));
    let enabled = move || {
        app.upgrade().is_some_and(|app| {
            !in_grid(&app) && !comparing(&app) && !app.global::<LoupeState>().get_active()
        }) && library
            .try_borrow()
            .is_ok_and(|library| library.reference_available())
    };
    registry.register(
        CommandSpec::new(
            "view.reference",
            "Show Lightroom Reference",
            "Shows Lightroom's own preview of the photo in Develop beside our develop of it \
             (O), for a photo imported from a Lightroom catalog: the old Lightroom look. The \
             first view extracts it from the catalog's Previews.lrdata (read only) into this \
             archive's preview cache; later views read only the cache. Off by default.",
        )
        .menu("View")
        .param(ParamSpec::optional(
            "shown",
            ParamKind::Bool,
            "Shown; toggles without it.",
        )),
        enabled,
        context.run(|_, library, _, params| {
            let mut library = library.borrow_mut();
            let shown = params.bool("shown").unwrap_or(!library.reference_shown());
            library.set_reference_shown(shown);
            Ok(())
        }),
    );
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
             active side of a comparison. Pick and reject toggle: when every photo already \
             has the flag, they unflag.",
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
            "Undoes the Library's last step: culling, settings pasted or synced onto \
             several photos, or Lightroom presets imported.",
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
        context.when(|app| in_grid_view(app) && has_source(app)),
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
        context.when(|app| has_source(app) && !surveying(app)),
        context.run(|_, library, _, params| {
            let index = grid_index(library, params)?;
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
        context.when(|app| in_grid_view(app) && has_source(app)),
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
                in_grid_view(app)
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
            "Opens the selected grid photo in Develop (D, or a double-click on its tile).",
        ),
        {
            let library = Rc::clone(&context.library);
            context.when(move |app| OpenConditions::of(app, &library).enabled())
        },
        context.run(|app, library, editor, _| {
            browse::show_selected(app, library, editor);
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "library.open_folder",
            "Open Folder",
            "Shows a folder in the Library, scanning it: `path`, or one chosen in the folder \
             picker. Not in a menu: File ▸ Import Photos… (#305) brings photos in, and FOLDERS \
             shows the ones in the archive.",
        )
        .param(ParamSpec::optional("path", ParamKind::Text, "Folder path.")),
        context.when(always),
        context.run(|app, library, _, params| {
            let state = app.global::<LibraryState>();
            let mounts = std::sync::Arc::clone(library.borrow().mount_source());
            match params.text("path") {
                // A share may not answer: wait briefly, and leave a slow
                // answer to the scan, which resolves the path off this
                // thread.
                Some(path) if is_folder(&mounts, Path::new(path)) == Some(false) => {
                    return Err(format!("{path} is not a folder"));
                }
                Some(path) => state.invoke_open_path(path.into()),
                None => state.invoke_open_folder(),
            }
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
        context.when(has_source),
        context.run(|app, library, editor, params| {
            let index = grid_index(library, params)?;
            browse::open_strip_photo(app, library, editor, index)
        }),
    );
    registry.register(
        CommandSpec::new(
            "view.grid",
            "Library Grid",
            "Returns to the grid; a comparison ends with its two photos selected, a \
             survey with the photos it started from.",
        )
        .menu("View"),
        context.when(|app| !in_grid_view(app)),
        context.run(|app, library, _, _| {
            if surveying(app) {
                crate::survey::to_grid(app, library);
            } else {
                app.global::<LibraryState>().invoke_show_grid();
            }
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "view.develop",
            "Develop",
            "Opens Develop: the selected grid photo, the active side of a comparison \
             or the survey, the Loupe's photo, or the photo last open there.",
        )
        .menu("View"),
        {
            let (library, editor) = (Rc::clone(&context.library), context.editor.clone());
            context.when(move |app| {
                if comparing(app) || surveying(app) || in_loupe(app) {
                    return true;
                }
                in_grid(app)
                    && (library
                        .try_borrow()
                        .is_ok_and(|library| library.selected_photo().is_some())
                        || editor
                            .upgrade()
                            .is_some_and(|editor| editor.photo().is_some()))
            })
        },
        context.run(|app, library, editor, _| {
            if surveying(app) {
                crate::survey::develop(app, library, editor)?;
            } else if comparing(app) {
                crate::compare::develop(app, library, editor);
            } else if in_loupe(app) {
                crate::loupe::leave(app);
            } else if library.borrow().selected_photo().is_some() {
                browse::show_selected(app, library, editor);
            } else if let Some(path) = editor.photo() {
                browse::show_photo(app, library, editor, &path);
            }
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "view.loupe",
            "Loupe",
            "Shows one photo large with its edits applied and no develop controls (#190): \
             the selected grid photo, the photo open in Develop, the active side of a \
             comparison or the survey, or the photo last open.",
        )
        .menu("View"),
        {
            let (library, editor) = (Rc::clone(&context.library), context.editor.clone());
            context.when(move |app| {
                if in_loupe(app) {
                    return false;
                }
                if comparing(app) || surveying(app) || !in_grid(app) {
                    return true;
                }
                library
                    .try_borrow()
                    .is_ok_and(|library| library.selected_photo().is_some())
                    || editor
                        .upgrade()
                        .is_some_and(|editor| editor.photo().is_some())
            })
        },
        context.run(|app, library, editor, _| crate::loupe::open(app, library, editor)),
    );
}

/// `params["index"]` when the grid (and so the sequence) has a photo
/// there.
fn grid_index(library: &RefCell<LibraryController>, params: &Params) -> Result<usize, String> {
    let shown = library.borrow().shown_count();
    usize::try_from(params.integer("index").unwrap_or_default())
        .ok()
        .filter(|index| *index < shown)
        .ok_or_else(|| {
            let index = params.integer("index").unwrap_or_default();
            match shown {
                0 => format!("no photo at index {index}: the grid is empty"),
                _ => format!(
                    "no photo at index {index}: the grid shows {shown} (0..={})",
                    shown - 1
                ),
            }
        })
}

/// `library.filter`'s parameters as changes, `clear` first; `keyword`
/// names the keyword `text` is.
pub fn filter_changes(
    params: &Params,
    keyword: impl Fn(&str) -> Result<KeywordId, String>,
) -> Result<Vec<FilterChange>, String> {
    let on = params.bool("on");
    let mut changes = Vec::new();
    if params.bool("clear") == Some(true) {
        changes.push(FilterChange::Clear);
    }
    if let Some(name) = params.text("flag") {
        let (_, flag) = FLAG_NAMES
            .into_iter()
            .find(|(candidate, _)| *candidate == name)
            .ok_or_else(|| format!("unknown flag {name}"))?;
        changes.push(FilterChange::Flag(flag, on));
    }
    if let Some(stars) = params.integer("rating") {
        let stars = u8::try_from(stars)
            .ok()
            .filter(|stars| *stars <= 5)
            .ok_or_else(|| format!("{stars} is not a rating"))?;
        changes.push(FilterChange::MinRating(stars, on));
    }
    if let Some(name) = params.text("label") {
        let label = LABELS
            .into_iter()
            .find(|label| label_name(*label).eq_ignore_ascii_case(name))
            .ok_or_else(|| format!("unknown label {name}"))?;
        changes.push(FilterChange::Label(label, on));
    }
    if let Some(unreviewed) = params.bool("unreviewed") {
        changes.push(FilterChange::Unreviewed(Some(unreviewed)));
    }
    if let Some(text) = params.text("keyword") {
        if text.trim().is_empty() {
            return Err("the keyword is empty".to_owned());
        }
        changes.push(FilterChange::Keyword(keyword(text)?, on));
    }
    if let Some(text) = params.text("text") {
        changes.push(FilterChange::Text(text.to_owned()));
    }
    if let Some(name) = params.text("availability") {
        let choice = match name {
            "any" => None,
            name => Some(
                AvailabilityChoice::parse(name)
                    .ok_or_else(|| format!("unknown availability {name}"))?,
            ),
        };
        changes.push(FilterChange::Availability(choice));
    }
    let targeted = ["flag", "rating", "label", "keyword"]
        .iter()
        .any(|name| params.text(name).is_some() || params.integer(name).is_some());
    if on.is_some() && !targeted {
        return Err("`on` needs a `flag`, `rating`, `label` or `keyword`".to_owned());
    }
    if changes.is_empty() {
        return Err(
            "nothing to change: give `flag`, `rating`, `label`, `unreviewed`, \
                    `keyword`, `text`, `availability` or `clear`"
                .to_owned(),
        );
    }
    Ok(changes)
}

fn register_filter(registry: &Registry, context: &Context) {
    let flags: Vec<&str> = FLAG_NAMES.iter().map(|(name, _)| *name).collect();
    let availability: Vec<String> = std::iter::once("any")
        .chain(AvailabilityChoice::ALL.map(AvailabilityChoice::name))
        .map(str::to_owned)
        .collect();
    let labels: Vec<String> = LABELS
        .into_iter()
        .map(|label| label_name(label).to_lowercase())
        .collect();
    registry.register(
        CommandSpec::new(
            "library.filter",
            "Filter",
            "Changes the Library filter, as the filter bar does: `flag`, `rating`, \
             `label` and `keyword` toggle their part (as a click does) or, with `on`, \
             set it; `unreviewed` shows only unreviewed photos or not; `text` searches \
             as the search field does (empty stops); `clear` (applied first) shows \
             every photo. Several may be given at once.",
        )
        .menu("View > Filter")
        .param(ParamSpec::optional(
            "flag",
            ParamKind::choice(&flags),
            "Show photos with this flag (none chosen shows every flag).",
        ))
        .param(ParamSpec::optional(
            "rating",
            ParamKind::Integer { min: 0, max: 5 },
            "Show photos with at least this many stars; the same again, or 0, turns \
             the minimum off.",
        ))
        .param(ParamSpec::optional(
            "label",
            ParamKind::Choice(labels),
            "Show photos with this colour label (none chosen shows every photo).",
        ))
        .param(ParamSpec::optional(
            "keyword",
            ParamKind::Text,
            "Show only photos with this keyword or one below it: a name, a path \
             (`Places > Denmark`) or `#<id>` (every chosen keyword is required).",
        ))
        .param(ParamSpec::optional(
            "text",
            ParamKind::Text,
            "Show only photos whose file name, title, caption or keywords contain every \
             word of this text (case-insensitive); empty shows every photo.",
        ))
        .param(ParamSpec::optional(
            "on",
            ParamKind::Bool,
            "With `flag`, `rating`, `label` or `keyword`: turn it on (true) or off \
             (false) instead of toggling.",
        ))
        .param(ParamSpec::optional(
            "unreviewed",
            ParamKind::Bool,
            "Show only photos not yet reviewed (true) or every photo (false).",
        ))
        .param(ParamSpec::optional(
            "availability",
            ParamKind::Choice(availability),
            "Show only photos whose original is `online`, `offline` or `missing`, \
             those that can be looked at offline (`available_offline`: an offline \
             preview is kept, or the photo is on this Mac) or those that would show \
             only a thumbnail (`thumbnail_only`); `any` shows every photo.",
        ))
        .param(ParamSpec::optional(
            "clear",
            ParamKind::Bool,
            "Clear the filter first (true).",
        )),
        context.when(has_source),
        context.run(|_, library, _, params| {
            let changes = {
                let library = library.borrow();
                filter_changes(params, |text| library.keyword_named(text))?
            };
            library.borrow_mut().change_filter(&changes);
            Ok(())
        }),
    );
}

/// Where the Info panel's edit fields are: the grid or the Loupe.
fn has_info(app: &AppWindow) -> bool {
    has_source(app) && !comparing(app) && (in_grid(app) || app.global::<LoupeState>().get_active())
}

fn register_info(registry: &Registry, context: &Context) {
    registry.register(
        CommandSpec::new(
            "info.edit",
            "Edit Metadata",
            "Opens (or with `on` false closes) the Info panel's Edit Metadata fields \
             (#191), showing the Info panel first: the title, caption, keywords, creator, \
             copyright and location of the grid's selection or the Loupe's photo, kept in \
             the archive and never written into the originals. Toggles without `on`.",
        )
        .menu("Photo")
        .param(ParamSpec::optional("on", ParamKind::Bool, "Open or close.")),
        context.when(has_info),
        context.run(|app, _, editor, params| {
            let info = app.global::<InfoState>();
            let on = params.bool("on").unwrap_or(!info.get_editing());
            info.set_editing(on);
            if on {
                editor
                    .commands
                    .execute("view.info", &serde_json::json!({ "shown": true }))
                    .map_err(|error| error.to_string())?;
            }
            Ok(())
        }),
    );
    let fields: Vec<&str> = EditField::ALL.into_iter().map(EditField::id).collect();
    registry.register(
        CommandSpec::new(
            "info.set",
            "Set Metadata",
            "Sets one descriptive field on the grid's selection or the Loupe's photo, as \
             typing it in Edit Metadata and pressing Return does (#191): one undo step, \
             kept in the archive only. Keywords are comma-separated and replace the \
             photos' own; on a selection that differs, the keywords all of them share \
             are replaced and the rest kept. An empty value clears the field.",
        )
        .param(ParamSpec::required(
            "field",
            ParamKind::choice(&fields),
            "The field.",
        ))
        .param(ParamSpec::required("value", ParamKind::Text, "Its text.")),
        context.when(|app| has_info(app) && app.global::<InfoState>().get_editable()),
        context.run(|app, library, _, params| {
            let field = params
                .text("field")
                .and_then(EditField::from_id)
                .ok_or("unknown field")?;
            let value = params.text("value").unwrap_or_default();
            let label = library.borrow_mut().edit_descriptive(field, value)?;
            if let Some(label) = label {
                browse::tell(app, library, label);
            }
            Ok(())
        }),
    );
}

fn register_compare(registry: &Registry, context: &Context) {
    registry.register(
        CommandSpec::new(
            "library.compare",
            "Compare",
            "Compares the first two selected grid tiles side by side, including versions \
             of the same photo, or the selected or open look and the next photo.",
        )
        .menu("View"),
        context.when(|app| has_source(app) && !comparing(app) && !surveying(app)),
        context.run(|app, library, editor, _| {
            crate::compare::toggle(app, library, editor);
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "compare.end",
            "End Compare",
            "Ends the comparison and returns to the grid with the two photos selected.",
        )
        .menu("View"),
        context.when(comparing),
        context.run(|app, library, editor, _| {
            crate::compare::to_grid(app, library, editor);
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "compare.develop",
            "Open Active Side in Develop",
            "Ends the comparison and opens the active side in Develop.",
        ),
        context.when(comparing),
        context.run(|app, library, editor, _| {
            crate::compare::develop(app, library, editor);
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "compare.candidate",
            "Next Candidate",
            "Brings in the next (1) or previous (-1) candidate on the right.",
        )
        .param(ParamSpec::required(
            "delta",
            ParamKind::Integer { min: -1, max: 1 },
            "Direction.",
        )),
        context.when(comparing),
        context.run(|app, library, editor, params| {
            let delta = params.integer("delta").unwrap_or_default();
            if delta != 0 {
                crate::compare::advance(app, library, editor, delta > 0);
            }
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "compare.swap",
            "Swap Compare Sides",
            "Swaps the sides: the candidate moves to the left.",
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
            "Makes `side` (or the other side) active; culling, zoom and Return apply to \
             the active side.",
        )
        .param(ParamSpec::optional(
            "side",
            ParamKind::choice(&["left", "right"]),
            "Side.",
        )),
        context.when(comparing),
        context.run(|_, _, editor, params| {
            let side = match params.text("side") {
                Some("left") => Some(0),
                Some("right") => Some(1),
                _ => None,
            };
            crate::compare::switch_side(editor, side);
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

fn register_survey(registry: &Registry, context: &Context) {
    registry.register(
        CommandSpec::new(
            "library.survey",
            "Survey",
            "Shows the selected photos side by side, N-up, for culling a burst (#132). \
             One selected photo shows alone, fitted. From the Loupe, the grid's \
             selection (the Loupe's photo and any others selected with it).",
        )
        .menu("View"),
        {
            let library = Rc::clone(&context.library);
            context.when(move |app| {
                (in_grid_view(app) || in_loupe(app))
                    && has_source(app)
                    && library
                        .try_borrow()
                        .is_ok_and(|library| !library.selection_ids().is_empty())
            })
        },
        context.run(|app, library, _, _| {
            if in_loupe(app) {
                browse::show_grid(app, library);
            }
            crate::survey::start(app, library)
        }),
    );
    registry.register(
        CommandSpec::new(
            "survey.end",
            "End Survey",
            "Returns to the grid with the photos the survey started from selected and \
             the active one current.",
        ),
        context.when(surveying),
        context.run(|app, library, _, _| {
            crate::survey::to_grid(app, library);
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "survey.develop",
            "Open Active Photo in Develop",
            "Ends the survey and opens its active photo in Develop; the surveyed photos \
             stay selected.",
        ),
        context.when(surveying),
        context.run(|app, library, editor, _| crate::survey::develop(app, library, editor)),
    );
    registry.register(
        CommandSpec::new(
            "survey.move",
            "Move Active Photo",
            "Makes another photo active: Left and Right through the photos in order, \
             Up and Down to the row above or below, Home and End to the first or last.",
        )
        .param(ParamSpec::required(
            "to",
            ParamKind::choice(&SurveyMove::NAMES),
            "Direction.",
        )),
        context.when(surveying),
        context.run(|_, library, _, params| {
            let to = params.text("to").unwrap_or_default();
            let to = SurveyMove::from_name(to).ok_or_else(|| format!("unknown direction {to}"))?;
            library.borrow_mut().survey_move(to);
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "survey.activate",
            "Activate Survey Photo",
            "Makes the survey's photo at `index` active, as a click does.",
        )
        .param(ParamSpec::required(
            "index",
            ParamKind::Integer {
                min: 0,
                max: i64::MAX,
            },
            "Survey index.",
        )),
        context.when(surveying),
        context.run(|_, library, _, params| {
            let index = survey_index(params)?;
            library.borrow_mut().survey_activate(index)
        }),
    );
    registry.register(
        CommandSpec::new(
            "survey.remove",
            "Remove from Survey",
            "Takes the photo at `index` (the active one by default) out of the survey, as \
             `/` or its tile's × does; it stays selected in the grid. Removing the last \
             photo returns to the grid.",
        )
        .param(ParamSpec::optional(
            "index",
            ParamKind::Integer {
                min: 0,
                max: i64::MAX,
            },
            "Survey index.",
        )),
        context.when(surveying),
        context.run(|app, library, _, params| {
            let index = match params.integer("index") {
                Some(_) => Some(survey_index(params)?),
                None => None,
            };
            crate::survey::remove(app, library, index)
        }),
    );
}

fn survey_index(params: &Params) -> Result<usize, String> {
    let index = params.integer("index").unwrap_or_default();
    usize::try_from(index).map_err(|_| format!("no survey photo {index}"))
}

#[cfg(test)]
mod tests {
    use catalog_sqlite::{ColorLabel, Flag};
    use serde_json::json;

    use super::*;
    use crate::commands::KEYMAP;

    /// The culling keys keep their Lightroom-like meaning in every scope.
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
        for scope in ["library", "compare", "survey", "loupe", "develop"] {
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
