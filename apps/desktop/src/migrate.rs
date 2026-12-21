//! File ▸ Import from Lightroom / Camera Raw… (#368): finds camera
//! profiles, develop presets and curves in Adobe's usual user folders (or a
//! folder chosen, such as a backup), shows what was found by kind with why
//! anything is skipped, and copies what is ticked into the app's own
//! stores. Nothing is written until `migrate.import`, and a second run
//! imports nothing new.

use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};

use preset_import::migrate::{self, Kind, Scan, Selection};
use serde_json::{Value, json};
use slint::{ComponentHandle, ModelRc, VecModel};

use crate::commands::{CommandSpec, ParamKind, ParamSpec, Params};
use crate::{AppWindow, Editor, MigrateRow, MigrateState};

/// The review while it is open.
#[derive(Debug)]
pub struct Review {
    scan: Scan,
    selection: Selection,
}

impl Review {
    fn checked(&self, kind: Kind) -> bool {
        match kind {
            Kind::Profile => self.selection.profiles,
            Kind::Preset => self.selection.presets,
            Kind::Curves => self.selection.curves,
            _ => false,
        }
    }

    /// The kinds found, in order, each with its counts.
    fn kinds(&self) -> Vec<(Kind, usize, usize)> {
        Kind::ALL
            .into_iter()
            .map(|kind| {
                let (total, new) = self.scan.count(kind);
                (kind, total, new)
            })
            .filter(|(_, total, _)| *total > 0)
            .collect()
    }

    /// How many new files the ticked kinds import.
    fn to_import(&self) -> usize {
        self.kinds()
            .into_iter()
            .filter(|(kind, _, _)| kind.importable() && self.checked(*kind))
            .map(|(_, _, new)| new)
            .sum()
    }

    fn problem(&self) -> String {
        if self.scan.found.is_empty() {
            "Nothing found: no profiles, presets or curves.".to_owned()
        } else if !self.scan.has_new() {
            "Nothing new to import: everything found is already here or skipped.".to_owned()
        } else if self.to_import() == 0 {
            "Tick something to import.".to_owned()
        } else {
            String::new()
        }
    }

    fn sources(&self) -> String {
        if self.scan.sources.is_empty() {
            return "No Lightroom or Camera Raw folders were found.".to_owned();
        }
        let list: Vec<String> = self
            .scan
            .sources
            .iter()
            .map(|path| path.display().to_string())
            .collect();
        format!("Looked in {}", list.join(", "))
    }

    fn count_text(total: usize, new: usize, importable: bool) -> String {
        if importable {
            format!("{total} found, {new} new")
        } else {
            format!("{total} found")
        }
    }

    fn rows(&self) -> Vec<MigrateRow> {
        self.kinds()
            .into_iter()
            .map(|(kind, total, new)| MigrateRow {
                id: kind.id().into(),
                label: kind.label().into(),
                count: Self::count_text(total, new, kind.importable()).into(),
                reason: if kind == Kind::Other {
                    "skipped: not a profile or preset".into()
                } else {
                    kind.skip_reason().into()
                },
                importable: kind.importable(),
                checked: self.checked(kind),
            })
            .collect()
    }

    fn inspect(&self) -> Value {
        json!({
            "sources": self.scan.sources.iter().map(|path| path.display().to_string()).collect::<Vec<_>>(),
            "kinds": self.kinds().into_iter().map(|(kind, total, new)| json!({
                "id": kind.id(),
                "label": kind.label(),
                "found": total,
                "new": new,
                "importable": kind.importable(),
                "checked": self.checked(kind),
                "reason": kind.skip_reason(),
            })).collect::<Vec<_>>(),
            "files": self.scan.found.iter().map(|found| json!({
                "path": found.path.display().to_string(),
                "kind": found.kind.id(),
                "detail": found.detail,
                "already": found.already,
            })).collect::<Vec<_>>(),
            "truncated": self.scan.truncated,
            "to_import": self.to_import(),
            "problem": self.problem(),
        })
    }
}

/// What `ui.inspect` shows of the review.
pub fn inspect(editor: &Editor) -> Value {
    editor
        .migrate
        .borrow()
        .as_ref()
        .map_or(Value::Null, Review::inspect)
}

/// Shows the review (or closes it, without one).
pub fn publish(app: &AppWindow, editor: &Editor) {
    let state = app.global::<MigrateState>();
    let review = editor.migrate.borrow();
    let Some(review) = review.as_ref() else {
        if state.get_open() {
            state.set_open(false);
            app.invoke_focus_current();
        }
        return;
    };
    state.set_sources(review.sources().into());
    state.set_rows(ModelRc::new(VecModel::from(review.rows())));
    state.set_problem(review.problem().into());
    let count = review.to_import();
    state.set_import_label(
        if count == 0 {
            "Import".to_owned()
        } else {
            format!("Import {count}")
        }
        .into(),
    );
    state.set_open(true);
}

/// The default sources: Adobe's user folders under `$HOME`.
fn default_sources() -> Vec<PathBuf> {
    std::env::var_os("HOME")
        .map(|home| migrate::default_sources(Path::new(&home)))
        .unwrap_or_default()
}

fn open(app: &AppWindow, editor: &Editor, sources: Vec<PathBuf>) -> Result<(), String> {
    let presets = editor
        .presets
        .borrow()
        .store()
        .cloned()
        .ok_or("presets are not available: there is no presets folder")?;
    let profiles = editor
        .profiles
        .borrow()
        .store()
        .cloned()
        .ok_or("there is no profile store")?;
    let scan = migrate::scan(&sources, &presets, &profiles);
    *editor.migrate.borrow_mut() = Some(Review {
        scan,
        selection: Selection::default(),
    });
    publish(app, editor);
    Ok(())
}

fn import(app: &AppWindow, editor: &Editor) -> Result<(), String> {
    let Some(review) = editor.migrate.borrow_mut().take() else {
        return Err("no import is being reviewed".to_owned());
    };
    let problem = review.problem();
    if !problem.is_empty() {
        *editor.migrate.borrow_mut() = Some(review);
        return Err(problem);
    }
    let presets = editor.presets.borrow().store().cloned();
    let profiles = editor.profiles.borrow().store().cloned();
    let (Some(presets), Some(profiles)) = (presets, profiles) else {
        return Err("the app's preset and profile folders are not available".to_owned());
    };
    let imported = migrate::import(&review.scan, review.selection, &presets, &profiles);
    editor.presets.borrow_mut().refresh();
    crate::presets::publish_rows(app, editor);
    editor.profiles.borrow_mut().refresh();
    camera_profiles::rescan();
    crate::camera_profile::store::publish(app, editor);
    publish(app, editor);
    let mut summary = imported.summary();
    for (path, why) in &imported.failed {
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        summary.push_str(&format!("\n{name}: {why}"));
    }
    app.set_status_label(summary.clone().into());
    if imported.failed.is_empty() {
        Ok(())
    } else {
        Err(summary)
    }
}

#[derive(Clone)]
struct Ui {
    app: slint::Weak<AppWindow>,
    editor: Weak<Editor>,
}

impl Ui {
    fn live(&self) -> Option<(AppWindow, Rc<Editor>)> {
        Some((self.app.upgrade()?, self.editor.upgrade()?))
    }
}

/// Registers the `migrate.*` commands and connects the review.
pub fn install(app: &AppWindow, editor: &Rc<Editor>) {
    let ui = Ui {
        app: app.as_weak(),
        editor: Rc::downgrade(editor),
    };
    let registry = &editor.commands;
    let handle = ui.clone();
    registry.register(
        CommandSpec::new(
            "migrate.open",
            "Import from Lightroom / Camera Raw…",
            "Finds camera profiles, develop presets and curves in Lightroom's and Camera \
             Raw's user folders (or `path`, such as a backup), sorts them by their content \
             and opens the review: each kind with how many were found and are new, and \
             why anything is skipped. Nothing is written until migrate.import.",
        )
        .param(ParamSpec::optional(
            "path",
            ParamKind::Text,
            "A folder to look in instead of Adobe's user folders.",
        ))
        .param(ParamSpec::optional(
            "pick",
            ParamKind::Bool,
            "Without `path`, a picker asks for the folder.",
        ))
        .menu("File"),
        || true,
        move |_, params: &Params| {
            let Some((app, editor)) = handle.live() else {
                return Ok(());
            };
            if let Some(path) = params.text("path") {
                return open(&app, &editor, vec![PathBuf::from(path)]);
            }
            if !params.bool("pick").unwrap_or(false) {
                return open(&app, &editor, default_sources());
            }
            let picker_app = app.clone_strong();
            crate::library::picker::run(&picker_app, async move {
                match crate::library::picker::pick_migrate_folder().await {
                    Ok(Some(path)) => open(&app, &editor, vec![path]),
                    Ok(None) => Ok(()),
                    Err(error) => Err(error),
                }
            })
        },
    );
    let open_now = {
        let handle = ui.clone();
        move || {
            handle
                .live()
                .is_some_and(|(_, editor)| editor.migrate.borrow().is_some())
        }
    };
    let handle = ui.clone();
    registry.register(
        CommandSpec::new(
            "migrate.toggle",
            "Tick a Kind to Import",
            "Ticks or unticks a kind of the review: profiles, presets or curves.",
        )
        .param(ParamSpec::required(
            "kind",
            ParamKind::Text,
            "profiles, presets or curves.",
        ))
        .param(ParamSpec::required("on", ParamKind::Bool, "Ticked.")),
        open_now.clone(),
        move |_, params: &Params| {
            let Some((app, editor)) = handle.live() else {
                return Ok(());
            };
            let id = params.text("kind").unwrap_or_default();
            let on = params.bool("on").unwrap_or(true);
            {
                let mut review = editor.migrate.borrow_mut();
                let review = review.as_mut().ok_or("no import is being reviewed")?;
                match Kind::from_id(id) {
                    Some(Kind::Profile) => review.selection.profiles = on,
                    Some(Kind::Preset) => review.selection.presets = on,
                    Some(Kind::Curves) => review.selection.curves = on,
                    _ => return Err(format!("{id} cannot be imported")),
                }
            }
            publish(&app, &editor);
            Ok(())
        },
    );
    let handle = ui.clone();
    registry.register(
        CommandSpec::new(
            "migrate.import",
            "Import the Reviewed Looks",
            "Copies the ticked kinds' new files into the app's profile and preset stores \
             and closes the review.",
        ),
        open_now.clone(),
        move |_, _| {
            let Some((app, editor)) = handle.live() else {
                return Ok(());
            };
            import(&app, &editor)
        },
    );
    let handle = ui.clone();
    registry.register(
        CommandSpec::new(
            "migrate.close",
            "Close the Lightroom / Camera Raw Review",
            "Closes the review without copying anything.",
        ),
        open_now,
        move |_, _| {
            if let Some((app, editor)) = handle.live() {
                editor.migrate.borrow_mut().take();
                publish(&app, &editor);
            }
            Ok(())
        },
    );

    let state = app.global::<MigrateState>();
    let handle = ui.clone();
    state.on_toggle(move |kind, on| {
        if let Some((_, editor)) = handle.live() {
            let _ = editor.commands.execute(
                "migrate.toggle",
                &json!({ "kind": kind.as_str(), "on": on }),
            );
        }
    });
    let handle = ui.clone();
    state.on_choose(move || {
        if let Some((_, editor)) = handle.live() {
            let _ = editor
                .commands
                .execute("migrate.open", &json!({ "pick": true }));
        }
    });
    let handle = ui.clone();
    state.on_confirm(move || {
        if let Some((_, editor)) = handle.live() {
            let _ = editor.commands.execute("migrate.import", &Value::Null);
        }
    });
    state.on_cancel(move || {
        if let Some((_, editor)) = ui.live() {
            let _ = editor.commands.execute("migrate.close", &Value::Null);
        }
    });
}
