//! One catalog per process. Switching uses the normal quit path, then exec:
//! old decode threads and the closed process-wide write gate cannot leak
//! into the next catalog.

pub mod bundle;
pub mod lock;
pub(crate) mod open_event;
pub mod preferences;

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use serde_json::{Value, json};
use slint::{ComponentHandle, Model, ModelRc, VecModel};

use crate::commands::{CommandSpec, ParamKind, ParamSpec};
use crate::{AppWindow, CatalogRecent, CatalogState, Editor};
use lock::CatalogLock;
use preferences::Preferences;

#[cfg(test)]
mod tests;

pub fn prepare(path: &Path, create: bool) -> Result<CatalogLock, String> {
    prepare_with_lock(path, create, CatalogLock::acquire)
}

fn prepare_with_lock(
    path: &Path,
    create: bool,
    acquire: impl FnOnce(&Path) -> Result<CatalogLock, String>,
) -> Result<CatalogLock, String> {
    bundle::validate(path)?;
    let created = if create {
        std::fs::create_dir(path).map_err(|error| {
            format!(
                "Cannot create {} (existing items are never replaced): {error}",
                path.display()
            )
        })?;
        Some(
            std::fs::symlink_metadata(path)
                .map_err(|error| format!("Cannot check {}: {error}", path.display()))?,
        )
    } else {
        if !bundle::is_available(path) {
            return Err(format!(
                "Cannot open {}: the archive bundle or its database is missing.",
                path.display()
            ));
        }
        None
    };
    let lock = match acquire(path) {
        Ok(lock) => lock,
        Err(error) => {
            if let Some(created) = created {
                remove_created(path, &created);
            }
            return Err(error);
        }
    };
    if let Err(error) = open_prepared(&lock, create) {
        // A failed New must not leave an empty bundle that blocks a retry.
        if let Some(created) = created {
            remove_created(&lock.path, &created);
        }
        return Err(error);
    }
    Ok(lock)
}

/// Removes only known entries in the bundle this launch created.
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
    for name in [
        "archive.sqlite3",
        "archive.sqlite3-wal",
        "archive.sqlite3-shm",
        bundle::LOCK,
    ] {
        if let Err(error) = std::fs::remove_file(path.join(name))
            && error.kind() != std::io::ErrorKind::NotFound
        {
            eprintln!(
                "archive: could not remove {}: {error}",
                path.join(name).display()
            );
        }
    }
    for name in bundle::FOLDERS {
        if let Err(error) = std::fs::remove_dir(path.join(name))
            && error.kind() != std::io::ErrorKind::NotFound
        {
            eprintln!(
                "archive: could not remove {}: {error}",
                path.join(name).display()
            );
        }
    }
    if let Err(error) = std::fs::remove_dir(path) {
        eprintln!("archive: could not remove {}: {error}", path.display());
    }
}

/// True if `catalog` is the default catalog, under any path that names it.
pub fn is_default(catalog: &Path, default: Option<&Path>) -> bool {
    let canonical = |path: &Path| path.canonicalize().ok();
    default
        .and_then(canonical)
        .is_some_and(|default| canonical(catalog) == Some(default))
}

fn open_prepared(lock: &CatalogLock, create: bool) -> Result<(), String> {
    let path = &lock.path;
    let database = bundle::database(path);
    if !create {
        catalog_sqlite::check_catalog(&database)
            .map_err(|error| format!("Cannot open {}: {error}", path.display()))?;
    }
    bundle::ensure_folders(path)?;
    // The usual migration runner owns backups and version checks.
    catalog_sqlite::Library::open(&database)
        .map_err(|error| format!("Cannot open {}: {error}", path.display()))?;
    Ok(())
}

pub fn startup(
    explicit: Option<PathBuf>,
    default: Option<PathBuf>,
) -> Result<(PathBuf, Option<String>), String> {
    if let Some(path) = explicit {
        bundle::validate(&path)?;
        return Ok((path, None));
    }
    let prefs = match Preferences::load() {
        Ok(prefs) => prefs,
        Err(error) => {
            return Ok((
                default.ok_or("No default archive folder is available")?,
                Some(format!(
                    "Could not read archive preferences: {error}. Opened the default archive."
                )),
            ));
        }
    };
    if !prefs.always_default
        && let Some(last) = prefs.last
    {
        if bundle::is_available(&last) {
            return Ok((last, None));
        }
        return Ok((
            default.ok_or("No default archive folder is available")?,
            Some(format!(
                "The last archive is missing: {}. Its disk may be disconnected. Opened the default archive instead; no archive was moved or deleted.",
                last.display()
            )),
        ));
    }
    Ok((
        default.ok_or("No default archive folder is available")?,
        None,
    ))
}

pub fn title(path: &Path) -> String {
    path.file_stem()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

fn publish(app: &AppWindow) -> Result<(), String> {
    let prefs = Preferences::load()?;
    let entries: Vec<_> = prefs
        .recent
        .iter()
        .map(|path| {
            let available = bundle::is_available(path);
            CatalogRecent {
                label: format!(
                    "{} ({}){}",
                    path.file_name()
                        .unwrap_or(path.as_os_str())
                        .to_string_lossy(),
                    path.parent().unwrap_or(path).display(),
                    if available {
                        ""
                    } else {
                        " (missing, disk disconnected?)"
                    }
                )
                .into(),
                path: path.to_string_lossy().into_owned().into(),
                params: json!({"path": path}).to_string().into(),
                available,
            }
        })
        .collect();
    let state = app.global::<CatalogState>();
    if !state.get_recent().iter().eq(entries.iter().cloned()) {
        state.set_recent(ModelRc::new(VecModel::from(entries)));
    }
    app.global::<CatalogState>()
        .set_always_default(prefs.always_default);
    Ok(())
}

/// Reads At Launch's catalog choice again as Settings opens.
pub fn sync_settings(app: &AppWindow) {
    match Preferences::load() {
        Ok(prefs) => app
            .global::<CatalogState>()
            .set_always_default(prefs.always_default),
        Err(error) => eprintln!("archive settings: {error}"),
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
        if self.exec.get() && !crate::quit::quit_requested() {
            pending
        } else {
            None
        }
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
                eprintln!("recent archives: {error}");
            }
        },
    );
    let current = editor
        .catalog_path
        .as_deref()
        .map(|path| bundle::containing(path).unwrap_or(path).to_owned());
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
        ("catalog.new", "New Archive…", true),
        ("catalog.open", "Open Archive…", false),
        ("catalog.recent", "Open Recent Archive", false),
    ] {
        let (weak, pending, current) = (app.as_weak(), Rc::clone(&pending), current.clone());
        let exec = Rc::clone(&exec);
        let (library, timer) = (Rc::clone(library), Rc::clone(&timer));
        let enabled = app.as_weak();
        editor.commands.register(
            CommandSpec::new(
                id,
                label,
                "Switch archives after safely stopping current work.",
            )
            .menu("File")
            .param(ParamSpec::optional(
                "path",
                ParamKind::Text,
                "Archive path; without it, show a sheet.",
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
                        let parent = current.as_deref().and_then(Path::parent);
                        let chosen = match path {
                            Some(path) => Some(path),
                            None if create => {
                                crate::library::picker::pick_new_catalog(parent).await?
                            }
                            None => crate::library::picker::pick_catalog(parent).await?,
                        };
                        let Some(mut path) = chosen else {
                            return Ok(());
                        };
                        if create && path.extension().is_none() {
                            path.set_extension(bundle::EXTENSION);
                        }
                        bundle::validate(&path)?;
                        if !create
                            && path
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
                            return Err("An archive switch is already pending".into());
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
                                        && let Err(error) = crate::quit::exit_event_loop(
                                            crate::quit::Ending::Switch,
                                        )
                                    {
                                        exec.set(false);
                                        eprintln!("archive switch: {error}");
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
            "Clear recent archives, keeping the launch choice and last archive.",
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
        CommandSpec::new("catalog.missing", "Missing Archives…", "Explain where missing recent archives were.").menu("File"),
        || true,
        move |_, _| {
            let missing: Vec<_> = Preferences::load()?.recent.into_iter().filter(|path| !bundle::is_available(path)).map(|path| path.display().to_string()).collect();
            if let Some(app) = weak.upgrade() {
                crate::help::show_problem(&app, &format!("Missing archives (their disks may be disconnected): {}. Reconnect the disk, or choose Open Archive… to find it. Nothing was moved or deleted.", missing.join("; ")));
            }
            Ok(())
        },
    );
    let weak = app.as_weak();
    editor.commands.register(
        CommandSpec::new(
            "catalog.at_launch",
            "Archive At Launch",
            "Choose the last or the default archive at launch.",
        )
        .param(ParamSpec::required(
            "open",
            ParamKind::choice(&["last", "default"]),
            "Which archive to open.",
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
            "Archive Info",
            "Show the open archive's full path.",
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
            "Close Archive Info",
            "Close the archive's path.",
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
