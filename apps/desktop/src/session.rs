//! Reopening where the last session left off (#315). The window's view
//! and the grid's place ([`GridPlace`]: the source, its filter, the
//! selection and the scroll) are kept in `CATALOG_PATH.session`, next to
//! the panel layout: written whenever they change (checked every
//! [`EVERY`]), so a crash still restores, and at quit. A launch without a
//! photo or folder shows them again, unless Settings window’s At Launch section asks for
//! the Import sheet. The extra view state is restored only when its
//! photos are still in the source (#369).

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use catalog_sqlite::{PhotoId, Version, VersionId};
use develop_settings::files::{Flush, write_atomically};
use serde_json::{Value, json};
use slint::ComponentHandle;

use crate::library::LibraryController;
use crate::library::resume::{GridPlace, SavedSource};
use crate::{AppWindow, CompareState, Editor, LibraryState, PreferencesState, browse};

/// How often the session is checked for changes.
const EVERY: Duration = Duration::from_secs(1);
const PHOTO_CHECK: Duration = Duration::from_millis(250);

/// The file next to `catalog` that keeps the session.
pub fn path_for(catalog: &Path) -> PathBuf {
    let mut name = catalog.file_name().unwrap_or_default().to_os_string();
    name.push(".session");
    catalog.with_file_name(name)
}

/// Replaces the session file whole, so a crash or a forced quit mid-write
/// leaves the last one (#315).
fn write(path: &Path, session: &Value, flush: Flush) -> std::io::Result<()> {
    write_atomically(path, format!("{session:#}\n").as_bytes(), flush)
}

/// The view as a session keeps it: `ui.inspect`'s mode.
fn view(app: &AppWindow) -> &'static str {
    if app.global::<CompareState>().get_active() {
        "compare"
    } else if crate::survey::active(app) {
        "survey"
    } else if crate::loupe::active(app) {
        "loupe"
    } else if app.global::<LibraryState>().get_active() {
        "library"
    } else {
        "develop"
    }
}

/// The session now; `None` before the grid shows a source.
pub fn snapshot(
    app: &AppWindow,
    library: &RefCell<LibraryController>,
    editor: &Editor,
) -> Option<Value> {
    let library = library.try_borrow().ok()?;
    let place = library.grid_place()?;
    let mode = view(app);
    let edits = editor.edits.borrow();
    let detail = match mode {
        "compare" => json!(
            edits
                .version()
                .into_iter()
                .cloned()
                .chain(editor.candidate_version())
                .map(|version| json!({
                    "photo": version.photo.as_str(),
                    "version": version.id.as_str(),
                }))
                .collect::<Vec<_>>()
        ),
        "survey" => json!({
            "photos": library.survey_photos().iter().map(PhotoId::as_str).collect::<Vec<_>>(),
            "active": library.survey_active().as_ref().map(PhotoId::as_str),
        }),
        "develop" | "loupe" => json!({
            "version": edits.version().map(|version| version.id.as_str()),
            "zoom": editor.develop.saved_zoom(),
        }),
        _ => Value::Null,
    };
    Some(json!({
        "version": 1,
        "view": mode,
        "grid": place.to_json(),
        "detail": detail,
    }))
}

fn exact_version(library: &LibraryController, id: &VersionId) -> Option<Version> {
    library
        .version(id)
        .inspect_err(|error| eprintln!("session: {error}"))
        .ok()
        .flatten()
}

fn restore_compare(
    app: &AppWindow,
    library: &RefCell<LibraryController>,
    editor: &Editor,
    detail: &Value,
) {
    let Some(pair) = detail.as_array().filter(|pair| pair.len() == 2) else {
        return;
    };
    let mut looks = Vec::new();
    let mut versions = Vec::new();
    {
        let mut grid = library.borrow_mut();
        let mounts = grid.session_mounts();
        let deadline = Instant::now() + PHOTO_CHECK;
        for item in pair {
            let (Some(photo), Some(id)) = (item["photo"].as_str(), item["version"].as_str()) else {
                continue;
            };
            let photo = PhotoId::from_catalog(photo);
            if !grid.session_photo_present(&photo, &mounts, deadline) {
                continue;
            }
            let id = VersionId::from_catalog(id);
            if let Some(version) = exact_version(&grid, &id).filter(|v| v.photo == photo) {
                versions.push(version);
                looks.push((photo, id));
            }
        }
        grid.reveal_comparison_versions(&versions);
        if looks.is_empty() {
            grid.clear_restored_selection();
        } else {
            grid.select_looks(&looks);
        }
    }
    if let [select, candidate] = versions.as_slice() {
        if let Err(error) = crate::compare::start_versions(app, library, editor, select, candidate)
        {
            eprintln!("session: could not reopen Compare: {error}");
            crate::compare::end(library, editor);
            browse::show_grid(app, library);
            library.borrow_mut().select_looks(&looks);
        }
    }
}

fn restore_survey(app: &AppWindow, library: &RefCell<LibraryController>, detail: &Value) {
    let Some(saved) = detail["photos"]
        .as_array()
        .filter(|photos| !photos.is_empty())
    else {
        return;
    };
    let mut grid = library.borrow_mut();
    let mounts = grid.session_mounts();
    let deadline = Instant::now() + PHOTO_CHECK;
    let photos: Vec<_> = saved
        .iter()
        .filter_map(Value::as_str)
        .map(PhotoId::from_catalog)
        .filter(|id| grid.session_photo_present(id, &mounts, deadline))
        .collect();
    let active = detail["active"]
        .as_str()
        .map(PhotoId::from_catalog)
        .filter(|id| photos.contains(id));
    if photos.len() == saved.len()
        && let Some(active) = active.as_ref()
    {
        grid.resume_survey(photos, active);
        drop(grid);
        app.invoke_focus_current();
    } else if let Some(current) = active.as_ref().or_else(|| photos.first()) {
        grid.select_ids(&photos, current);
    } else {
        grid.clear_restored_selection();
    }
}

fn restore_photo(
    app: &AppWindow,
    library: &RefCell<LibraryController>,
    editor: &Editor,
    detail: &Value,
    loupe: bool,
) {
    let id = detail["version"].as_str().map(VersionId::from_catalog);
    let exact = {
        let grid = library.borrow();
        id.as_ref()
            .and_then(|id| exact_version(&grid, id))
            .filter(|version| grid.selected_id() == Some(&version.photo))
    };
    if let Some(version) = exact {
        if let Err(error) = browse::open_version(app, library, editor, &version, false) {
            eprintln!("session: {error}");
        }
    } else {
        browse::show_selected(app, library, editor);
    }
    if loupe && let Err(error) = crate::loupe::open(app, library, editor) {
        eprintln!("session: {error}");
    }
    if id.is_some()
        && editor.edits.borrow().version().map(|version| &version.id) == id.as_ref()
        && !detail["zoom"].is_null()
    {
        match serde_json::from_value(detail["zoom"].clone()) {
            Ok(zoom) => editor.develop.queue_session_zoom(zoom),
            Err(error) => eprintln!("session: ignoring saved zoom: {error}"),
        }
    }
}

/// What a launch without a photo or folder showed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Launched {
    /// The last session, or All Photos with this note when its source is
    /// gone or offline.
    Reopened(Option<String>),
    /// Settings window’s At Launch: Show the import screen.
    Import,
    /// No session to reopen.
    Nothing,
}

/// A launch without a photo or folder: the Import sheet if the app's
/// At Launch preference asks for it, else the last session kept next to `catalog`.
pub fn launch(
    app: &AppWindow,
    library: &RefCell<LibraryController>,
    editor: &Editor,
    catalog: Option<&Path>,
) -> Launched {
    if app.global::<PreferencesState>().get_launch_import() {
        browse::show_grid(app, library);
        if let Err(error) = editor.commands.execute("library.import.open", &Value::Null) {
            eprintln!("photo-workflow warning: {error:?}");
        }
        return Launched::Import;
    }
    let Some(saved) = catalog.and_then(read) else {
        return Launched::Nothing;
    };
    let Some(place) = GridPlace::from_json(&saved["grid"]) else {
        return Launched::Nothing;
    };
    let note = library.borrow_mut().resume(&place);
    browse::show_grid(app, library);
    let opened = library.borrow().selected_id().is_some();
    if note.is_none() {
        let detail = &saved["detail"];
        match saved["view"].as_str() {
            Some("compare") => restore_compare(app, library, editor, detail),
            Some("survey") => restore_survey(app, library, detail),
            Some("develop") if opened => restore_photo(app, library, editor, detail, false),
            Some("loupe") if opened => restore_photo(app, library, editor, detail, true),
            _ => {}
        }
    }
    eprintln!(
        "session: reopened {} in {}",
        library.borrow().source_name(),
        view(app)
    );
    Launched::Reopened(note)
}

fn read(catalog: &Path) -> Option<Value> {
    let path = path_for(catalog);
    let text = std::fs::read_to_string(&path).ok()?;
    serde_json::from_str(&text)
        .inspect_err(|error| eprintln!("session: ignoring {}: {error}", path.display()))
        .ok()
}

/// Writes the session whenever it changes.
pub struct Keeper {
    path: Option<PathBuf>,
    /// What the file holds.
    written: RefCell<Option<Value>>,
    /// The launch fell back to All Photos: the last session's own source
    /// stays in the file until another source or view shows, so it comes
    /// back once its volume does.
    holding: Cell<bool>,
    /// The file is on the disk, not only in the system's cache.
    flushed: Cell<bool>,
}

impl Keeper {
    /// Keeps the session next to `catalog`, as `launched` left it.
    pub fn new(catalog: Option<&Path>, launched: &Launched) -> Self {
        let path = catalog.map(path_for);
        Self {
            written: RefCell::new(catalog.and_then(read)),
            path,
            holding: Cell::new(matches!(launched, Launched::Reopened(Some(_)))),
            flushed: Cell::new(true),
        }
    }

    /// Writes the session if it changed, leaving the flush to the system:
    /// the poll runs on the UI thread, and a full flush (`F_FULLFSYNC` on
    /// macOS) would cost frames while the grid scrolls. The rename still
    /// keeps a whole file through an app crash.
    pub fn save(&self, app: &AppWindow, library: &RefCell<LibraryController>, editor: &Editor) {
        self.keep(app, library, editor, Flush::Cache);
    }

    /// Writes the session at quit and flushes it to the disk, even when the
    /// poll already wrote it.
    pub fn save_at_quit(
        &self,
        app: &AppWindow,
        library: &RefCell<LibraryController>,
        editor: &Editor,
    ) {
        self.keep(app, library, editor, Flush::Durable);
    }

    fn keep(
        &self,
        app: &AppWindow,
        library: &RefCell<LibraryController>,
        editor: &Editor,
        flush: Flush,
    ) {
        let Some(path) = &self.path else {
            return;
        };
        let Some(session) = snapshot(app, library, editor) else {
            return;
        };
        if self.holding.get() {
            let fallback = session["view"] == "library"
                && GridPlace::from_json(&session["grid"])
                    .is_some_and(|place| place.source == SavedSource::All);
            if fallback {
                return;
            }
            self.holding.set(false);
        }
        let unflushed = flush == Flush::Durable && !self.flushed.get();
        if self.written.borrow().as_ref() == Some(&session) && !unflushed {
            return;
        }
        match write(path, &session, flush) {
            Ok(()) => {
                *self.written.borrow_mut() = Some(session);
                self.flushed.set(flush == Flush::Durable);
            }
            Err(error) => eprintln!(
                "session: could not keep the session in {}: {error}",
                path.display()
            ),
        }
    }

    /// Saves every [`EVERY`] while the returned timer runs.
    pub fn start(
        self: &Rc<Self>,
        app: &AppWindow,
        library: &Rc<RefCell<LibraryController>>,
        editor: &Rc<Editor>,
    ) -> slint::Timer {
        let timer = slint::Timer::default();
        let (keeper, weak, library) = (Rc::clone(self), app.as_weak(), Rc::downgrade(library));
        let editor = Rc::downgrade(editor);
        timer.start(slint::TimerMode::Repeated, EVERY, move || {
            if let (Some(app), Some(library), Some(editor)) =
                (weak.upgrade(), library.upgrade(), editor.upgrade())
            {
                keeper.save(&app, &library, &editor);
            }
        });
        timer
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_session_is_kept_next_to_the_catalog() {
        assert_eq!(
            path_for(Path::new("/data/catalog.sqlite3")),
            PathBuf::from("/data/catalog.sqlite3.session")
        );
    }

    #[test]
    fn a_write_cut_short_never_replaces_a_whole_session() {
        let dir = std::env::temp_dir().join(format!("pwl-session-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let catalog = dir.join("catalog.sqlite3");
        let path = path_for(&catalog);
        let whole =
            json!({ "version": 1, "view": "develop", "grid": { "source": { "kind": "all" } } });
        write(&path, &whole, Flush::Cache).unwrap();
        // A write that cannot finish (here its temporary file cannot be
        // made) leaves the whole session for the next launch.
        let temporary = develop_settings::files::temporary_path(&path);
        std::fs::create_dir(&temporary).unwrap();
        let next = json!({ "version": 1, "view": "loupe" });
        assert!(write(&path, &next, Flush::Durable).is_err());
        assert_eq!(read(&catalog), Some(whole));
        std::fs::remove_dir(&temporary).unwrap();
        write(&path, &next, Flush::Durable).unwrap();
        assert_eq!(read(&catalog), Some(next));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
