//! One catalog per process. Switching uses the normal quit path, then exec:
//! old decode threads and the closed process-wide write gate cannot leak
//! into the next catalog.

pub mod lock;
pub mod preferences;

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use serde_json::{Value, json};
use slint::{ComponentHandle, Model, ModelRc, VecModel};

use crate::commands::{CommandSpec, ParamKind, ParamSpec};
use crate::{AppWindow, CatalogRecent, CatalogState, Editor, SettingsWindow};
use lock::CatalogLock;
use preferences::Preferences;

#[cfg(test)]
mod tests;

pub fn prepare(path: &Path, create: bool) -> Result<CatalogLock, String> {
    let created = if create {
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .map_err(|error| {
                format!(
                    "Cannot create {} (existing files are never replaced): {error}",
                    path.display()
                )
            })?;
        match file.metadata() {
            Ok(created) => Some(created),
            Err(error) => {
                // Without its identity, remove the file create_new just made.
                drop(file);
                if let Err(remove) = std::fs::remove_file(path) {
                    eprintln!("catalog: could not remove {}: {remove}", path.display());
                }
                return Err(format!("Cannot create {}: {error}", path.display()));
            }
        }
    } else {
        None
    };
    let result = open_prepared(path, create);
    // A failed New must not leave an empty file that blocks a retry.
    if result.is_err()
        && let Some(created) = created
    {
        remove_created(path, &created);
    }
    result
}

/// Removes only the file this launch created, never one that replaced it.
fn remove_created(path: &Path, created: &std::fs::Metadata) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let same = std::fs::symlink_metadata(path)
            .is_ok_and(|now| now.dev() == created.dev() && now.ino() == created.ino());
        if !same {
            return;
        }
    }
    #[cfg(not(unix))]
    let _ = created;
    if let Err(error) = std::fs::remove_file(path) {
        eprintln!("catalog: could not remove {}: {error}", path.display());
    }
}

/// True if `catalog` is the default catalog, under any path that names it.
/// It then keeps the platform cache folder even when opened with --catalog,
/// as a switch back to it does.
pub fn is_default(catalog: &Path, default: Option<&Path>) -> bool {
    let canonical = |path: &Path| path.canonicalize().ok();
    default
        .and_then(canonical)
        .is_some_and(|default| canonical(catalog) == Some(default))
}

fn open_prepared(path: &Path, create: bool) -> Result<CatalogLock, String> {
    let lock = CatalogLock::acquire(path)?;
    if !create {
        catalog_sqlite::check_catalog(&lock.path)
            .map_err(|error| format!("Cannot open {}: {error}", path.display()))?;
    }
    // The usual migration runner owns backups and version checks.
    catalog_sqlite::Library::open(&lock.path)
        .map_err(|error| format!("Cannot open {}: {error}", path.display()))?;
    Ok(lock)
}

pub fn startup(
    explicit: Option<PathBuf>,
    default: Option<PathBuf>,
) -> Result<(PathBuf, Option<String>), String> {
    if let Some(path) = explicit {
        return Ok((path, None));
    }
    let prefs = match Preferences::load() {
        Ok(prefs) => prefs,
        Err(error) => {
            return Ok((
                default.ok_or("No default catalog folder is available")?,
                Some(format!(
                    "Could not read catalog preferences: {error}. Opened the default catalog."
                )),
            ));
        }
    };
    if !prefs.always_default
        && let Some(last) = prefs.last
    {
        if last.is_file() {
            return Ok((last, None));
        }
        return Ok((
            default.ok_or("No default catalog folder is available")?,
            Some(format!(
                "The last catalog is missing: {}. Its disk may be disconnected. Opened the default catalog instead; no catalog was moved or deleted.",
                last.display()
            )),
        ));
    }
    Ok((
        default.ok_or("No default catalog folder is available")?,
        None,
    ))
}

pub fn title(path: &Path) -> String {
    format!(
        "{} — Photo Workflow Lab",
        path.file_stem()
            .unwrap_or(path.as_os_str())
            .to_string_lossy()
    )
}

fn publish(app: &AppWindow) -> Result<(), String> {
    let prefs = Preferences::load()?;
    let entries: Vec<_> = prefs
        .recent
        .iter()
        .map(|path| CatalogRecent {
            label: format!(
                "{} — {}{}",
                path.file_name()
                    .unwrap_or(path.as_os_str())
                    .to_string_lossy(),
                path.parent().unwrap_or(path).display(),
                if path.is_file() {
                    ""
                } else {
                    " (missing — disk disconnected?)"
                }
            )
            .into(),
            path: path.to_string_lossy().into_owned().into(),
            params: json!({"path": path}).to_string().into(),
            available: path.is_file(),
        })
        .collect();
    let state = app.global::<CatalogState>();
    if !state.get_recent().iter().eq(entries.iter().cloned()) {
        state.set_recent(ModelRc::new(VecModel::from(entries)));
    }
    app.global::<CatalogState>()
        .set_always_default(prefs.always_default);
    crate::preferences::with_window(|window| {
        window
            .global::<CatalogState>()
            .set_always_default(prefs.always_default);
    });
    Ok(())
}

pub fn sync_settings(window: &SettingsWindow) {
    match Preferences::load() {
        Ok(prefs) => window
            .global::<CatalogState>()
            .set_always_default(prefs.always_default),
        Err(error) => eprintln!("catalog settings: {error}"),
    }
}

pub struct Switching {
    pending: Rc<RefCell<Option<CatalogLock>>>,
    /// Set only when the switch itself ends the event loop, after settling.
    exec: Rc<std::cell::Cell<bool>>,
    _timer: Rc<slint::Timer>,
    _recent_timer: slint::Timer,
}

impl Switching {
    /// The prepared destination, whether or not settling has finished.
    pub fn take(&self) -> Option<CatalogLock> {
        self.pending.borrow_mut().take()
    }

    /// The destination to restart on, if the switch ended the event loop.
    /// A Cmd-Q or a closed window while it waits drops the destination lock
    /// and the app quits normally.
    pub fn exec_target(&self) -> Option<CatalogLock> {
        let pending = self.take();
        if self.exec.get() { pending } else { None }
    }

    /// Settling finished and the switch has asked the event loop to end.
    pub fn restarting(&self) -> bool {
        self.exec.get()
    }
}

pub fn install(
    app: &AppWindow,
    editor: &Rc<Editor>,
    library: &Rc<RefCell<crate::LibraryController>>,
) -> Switching {
    let pending = Rc::new(RefCell::new(None));
    let exec = Rc::new(std::cell::Cell::new(false));
    let timer = Rc::new(slint::Timer::default());
    let recent_timer = slint::Timer::default();
    let weak = app.as_weak();
    recent_timer.start(
        slint::TimerMode::Repeated,
        std::time::Duration::from_secs(2),
        move || {
            if let Some(app) = weak.upgrade()
                && let Err(error) = publish(&app)
            {
                eprintln!("recent catalogs: {error}");
            }
        },
    );
    let current = editor.catalog_path.clone();
    if let Some(path) = &current {
        let state = app.global::<CatalogState>();
        state.set_path(path.to_string_lossy().into_owned().into());
        app.set_window_title(title(path).into());
        if !crate::test_support::enabled()
            && let Err(error) = Preferences::remember(path)
        {
            crate::help::show_problem(app, &error);
        }
    }
    if let Err(error) = publish(app) {
        crate::help::show_problem(app, &error);
    }

    for (id, label, create) in [
        ("catalog.new", "New Catalog…", true),
        ("catalog.open", "Open Catalog…", false),
        ("catalog.recent", "Open Recent Catalog", false),
    ] {
        let (weak, pending, current) = (app.as_weak(), Rc::clone(&pending), current.clone());
        let exec = Rc::clone(&exec);
        let (library, timer) = (Rc::clone(library), Rc::clone(&timer));
        let enabled = app.as_weak();
        editor.commands.register(
            CommandSpec::new(
                id,
                label,
                "Switch catalogs after safely stopping current work.",
            )
            .menu("File")
            .param(ParamSpec::optional(
                "path",
                ParamKind::Text,
                "Catalog path; without it, show a sheet.",
            )),
            move || {
                enabled
                    .upgrade()
                    .is_some_and(|app| !app.global::<CatalogState>().get_switching())
            },
            move |_, params| {
                let Some(app) = weak.upgrade() else {
                    return Ok(());
                };
                if app.global::<CatalogState>().get_switching() {
                    return Ok(());
                }
                let path = params.text("path").map(PathBuf::from);
                let (pending, exec) = (Rc::clone(&pending), Rc::clone(&exec));
                let current = current.clone();
                let (library, timer) = (Rc::clone(&library), Rc::clone(&timer));
                crate::library::picker::run(
                    &app,
                    report(app.as_weak(), async move {
                        let chosen = match path {
                            Some(path) => Some(path),
                            None if create => crate::library::picker::pick_new_catalog().await?,
                            None => crate::library::picker::pick_catalog().await?,
                        };
                        let Some(mut path) = chosen else {
                            return Ok(());
                        };
                        if create && path.extension().is_none() {
                            path.set_extension("sqlite3");
                        }
                        if path
                            .canonicalize()
                            .ok()
                            .as_ref()
                            .is_some_and(|path| Some(path) == current.as_ref())
                        {
                            return Ok(());
                        }
                        // A running Lightroom import asks Cancel import? first,
                        // and runs this again with the chosen path once it has
                        // rolled back (#364).
                        let params = serde_json::json!({ "path": path.to_string_lossy() });
                        if crate::library::picker::parent()?
                            .global::<crate::LightroomState>()
                            .invoke_ask_cancel(
                                "switch".into(),
                                id.into(),
                                params.to_string().into(),
                            )
                        {
                            return Ok(());
                        }
                        let target = prepare(&path, create)?;
                        if pending.borrow().is_some() {
                            return Err("A catalog switch is already pending".into());
                        }
                        let app = crate::library::picker::parent()?;
                        app.global::<CatalogState>().set_switching(true);
                        app.global::<CatalogState>()
                            .set_pending_path(target.path.to_string_lossy().into_owned().into());
                        *pending.borrow_mut() = Some(target);
                        // Tests observe the exact prepared/locked destination without
                        // replacing the test runner. Production always exits the loop.
                        let weak = app.as_weak();
                        let ticking = Rc::downgrade(&timer);
                        timer.start(
                            slint::TimerMode::Repeated,
                            std::time::Duration::from_millis(30),
                            move || match library.borrow_mut().settle_for_catalog_switch() {
                                Ok(false) => {}
                                Ok(true) => {
                                    if let Some(timer) = ticking.upgrade() {
                                        timer.stop();
                                    }
                                    // Only this exit restarts; any other quit just quits.
                                    exec.set(true);
                                    if !crate::test_support::enabled()
                                        && let Err(error) = slint::quit_event_loop()
                                    {
                                        exec.set(false);
                                        eprintln!("catalog switch: {error}");
                                    }
                                }
                                Err(error) => {
                                    if let Some(timer) = ticking.upgrade() {
                                        timer.stop();
                                    }
                                    if let Some(app) = weak.upgrade() {
                                        crate::help::show_problem(&app, &error);
                                        app.global::<CatalogState>().set_switching(false);
                                    }
                                    pending.borrow_mut().take();
                                }
                            },
                        );
                        Ok(())
                    }),
                )?;
                Ok(())
            },
        );
    }

    async fn report(
        app: slint::Weak<AppWindow>,
        future: impl std::future::Future<Output = Result<(), String>>,
    ) -> Result<(), String> {
        let result = future.await;
        if let Err(error) = &result
            && let Some(app) = app.upgrade()
        {
            crate::help::show_problem(&app, error);
        }
        result
    }
    let weak = app.as_weak();
    editor.commands.register(
        CommandSpec::new(
            "catalog.clear_recent",
            "Clear Menu",
            "Clear recent catalogs, keeping the launch choice and last catalog.",
        )
        .menu("File"),
        || true,
        move |_, _| {
            Preferences::change(|prefs| prefs.recent.clear())?;
            if let Some(app) = weak.upgrade() {
                publish(&app)?;
            }
            Ok(())
        },
    );
    let weak = app.as_weak();
    editor.commands.register(
        CommandSpec::new("catalog.missing", "Missing Catalogs…", "Explain where missing recent catalogs were.").menu("File"),
        || true,
        move |_, _| {
            let missing: Vec<_> = Preferences::load()?.recent.into_iter().filter(|path| !path.is_file()).map(|path| path.display().to_string()).collect();
            if let Some(app) = weak.upgrade() {
                crate::help::show_problem(&app, &format!("Missing catalogs (their disks may be disconnected): {}. Reconnect the disk, then use Open Catalog…. Nothing was moved or deleted.", missing.join("; ")));
            }
            Ok(())
        },
    );
    let weak = app.as_weak();
    editor.commands.register(
        CommandSpec::new(
            "catalog.at_launch",
            "Catalog At Launch",
            "Choose the last or the default catalog at launch.",
        )
        .param(ParamSpec::required(
            "open",
            ParamKind::choice(&["last", "default"]),
            "Which catalog to open.",
        )),
        || true,
        move |_, params| {
            Preferences::change(|prefs| {
                prefs.always_default = params.text("open") == Some("default")
            })?;
            if let Some(app) = weak.upgrade() {
                publish(&app)?;
            }
            Ok(())
        },
    );
    let weak = app.as_weak();
    editor.commands.register(
        CommandSpec::new(
            "catalog.info",
            "Catalog Info",
            "Show the open catalog's full path.",
        )
        .menu("File"),
        || true,
        move |_, _| {
            if let Some(app) = weak.upgrade() {
                crate::help::clear_problem(&app);
                app.global::<CatalogState>().set_info_open(true);
            }
            Ok(())
        },
    );
    let weak = app.as_weak();
    editor.commands.register(
        CommandSpec::new(
            "catalog.info.close",
            "Close Catalog Info",
            "Close the catalog's path.",
        ),
        || true,
        move |_, _| {
            if let Some(app) = weak.upgrade() {
                app.global::<CatalogState>().set_info_open(false);
                app.invoke_focus_current();
            }
            Ok(())
        },
    );
    Switching {
        pending,
        exec,
        _timer: timer,
        _recent_timer: recent_timer,
    }
}

pub fn inspect(app: &AppWindow) -> Value {
    let state = app.global::<CatalogState>();
    #[cfg(target_os = "macos")]
    let window_id = crate::library::picker::ns_window(app).map(|window| window.windowNumber());
    #[cfg(not(target_os = "macos"))]
    let window_id: Option<i64> = None;
    json!({
        "path": state.get_path().as_str(),
        "title": app.get_window_title().as_str(),
        "native_window_id": window_id,
        "switching": state.get_switching(),
        "pending": state.get_pending_path().as_str(),
        "always_default": state.get_always_default(),
        "info_open": state.get_info_open(),
        "recent": state.get_recent().iter().map(|entry| json!({
            "label": entry.label.as_str(), "path": entry.path.as_str(), "available": entry.available,
        })).collect::<Vec<_>>(),
    })
}
