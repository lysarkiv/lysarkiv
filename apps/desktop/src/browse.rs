//! Library ↔ Develop: connects the Library's callbacks to the controller
//! and switches the one window between the grid, Compare, the Loupe
//! ([`crate::loupe`], #190) and Develop. Culling keys and the Photo menu
//! apply to the grid selection and to the open photo in
//! the Loupe and Develop. Develop steps through the Library's
//! [`PhotoSequence`] with [`step_to`]. While two photos are compared
//! (#57, [`crate::compare`]), stepping brings in another candidate and
//! culling applies to the active side; while surveying (#132,
//! [`crate::survey`]), to the active photo.

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use catalog_sqlite::PhotoId;
use photo_metadata::EditField;
use preview_service::develop::{PhotoRequest, PoolConfig, prefetch_offsets};
use slint::ComponentHandle;

use crate::develop::Surroundings;
use crate::develop::standins::STANDIN_NEIGHBOURS;
use crate::library::culling::CullCommand;
use crate::library::sequence::PhotoSequence;
use crate::library::{LibraryController, Undone, picker};
use crate::{AppWindow, Editor, FilmstripState, InfoState, LibraryState, LoupeState};
use preview_service::standin::StandinRequest;

pub fn install_callbacks(
    app: &AppWindow,
    library: &Rc<RefCell<LibraryController>>,
    editor: &Rc<Editor>,
) {
    let state = app.global::<LibraryState>();
    crate::commands::library::register(&editor.commands, app, library, editor);
    LibraryController::install_metadata_browser(app, library);
    crate::survey::install(app, library);
    install_info(app, library);
    let develop = Rc::downgrade(&editor.develop);
    let layout = crate::layout::install(
        app,
        &editor.commands,
        editor.catalog_path.as_deref(),
        move || {
            if let Some(develop) = develop.upgrade() {
                develop.theme_changed();
            }
        },
    );
    crate::info_overlay::install(app, &editor.commands);
    crate::commands::collections::install(&editor.commands, app, library, editor, layout);
    crate::commands::keywords::install(app, library);
    crate::photo_menu::install(app, library, editor);

    let controller = Rc::downgrade(library);
    editor.set_framing_listener(move |version, settings, mosaic| {
        let Some(library) = controller.upgrade() else {
            return;
        };
        // A Library action may be running (and committing a crop first);
        // the thumbnail can follow once it is done.
        if let Ok(mut library) = library.try_borrow_mut() {
            library.set_version_settings(version, settings.clone(), mosaic);
            return;
        }
        let (version, settings) = (version.clone(), settings.clone());
        slint::Timer::single_shot(std::time::Duration::ZERO, move || {
            library
                .borrow_mut()
                .set_version_settings(&version, settings, mosaic);
        });
    });

    let controller = Rc::downgrade(library);
    editor.develop.set_decoded_listener(move |path, mosaic| {
        let Some(library) = controller.upgrade() else {
            return;
        };
        if let Ok(mut library) = library.try_borrow_mut() {
            library.develop_decoded(path, mosaic);
            return;
        }
        let (path, mosaic) = (path.to_path_buf(), std::sync::Arc::clone(mosaic));
        slint::Timer::single_shot(std::time::Duration::ZERO, move || {
            library.borrow_mut().develop_decoded(&path, &mosaic);
        });
    });

    let controller = Rc::downgrade(library);
    editor.develop.set_reading_listener(move |path| {
        let Some(library) = controller.upgrade() else {
            return;
        };
        if let Ok(library) = library.try_borrow() {
            library.develop_reading(path);
            return;
        }
        let path = path.map(Path::to_path_buf);
        slint::Timer::single_shot(std::time::Duration::ZERO, move || {
            library.borrow().develop_reading(path.as_deref());
        });
    });

    let controller = Rc::downgrade(library);
    editor.set_profiles_listener(move || {
        let Some(library) = controller.upgrade() else {
            return;
        };
        if let Ok(mut library) = library.try_borrow_mut() {
            library.profiles_settled();
            return;
        }
        slint::Timer::single_shot(std::time::Duration::ZERO, move || {
            library.borrow_mut().profiles_settled();
        });
    });

    let controller = Rc::clone(library);
    state.on_wake(move || {
        crate::slow_turns::timed("the Library's results", || controller.borrow_mut().drain());
    });

    // A developed tile done while the Loupe waits to read its photo shows
    // the edits, so the RAW need not be read (#526). The tile shows the
    // current version.
    let develop = Rc::downgrade(editor);
    library.borrow_mut().set_tile_hook(move |photo, tile| {
        let Some(editor) = develop.upgrade() else {
            return;
        };
        let open = editor.edits.try_borrow().ok().is_some_and(|edits| {
            edits.photo_id() == Some(photo) && edits.version().is_none_or(|version| version.current)
        });
        if open && editor.develop.wants_developed_tile() {
            editor.develop.show_developed_tile(tile);
        }
    });

    // The open photo's original went offline or came back (#227 step 3).
    let (weak, controller, develop) =
        (app.as_weak(), Rc::downgrade(library), Rc::downgrade(editor));
    library.borrow_mut().set_reopen_hook(move || {
        let (weak, controller, develop) = (weak.clone(), controller.clone(), develop.clone());
        slint::Timer::single_shot(std::time::Duration::ZERO, move || {
            if let (Some(app), Some(library), Some(editor)) =
                (weak.upgrade(), controller.upgrade(), develop.upgrade())
            {
                reopen(&app, &library, &editor);
            }
        });
    });

    let controller = Rc::clone(library);
    state.on_viewport_changed(move |width, height, scroll| {
        controller
            .borrow_mut()
            .viewport_changed(width, height, scroll);
    });

    // File ▸ Import Photos…'s grid and its look at the mounts (#305).
    let import = app.global::<crate::ImportState>();
    let controller = Rc::clone(library);
    import.on_viewport_changed(move |width, height, scroll| {
        controller
            .borrow_mut()
            .import_viewport_changed(width, height, scroll);
    });
    let controller = Rc::clone(library);
    import.on_poll_volumes(move || controller.borrow_mut().poll_import_volumes());
    let controller = Rc::clone(library);
    import.on_organise_edited(move |text| {
        if let Err(error) = controller
            .borrow_mut()
            .set_import_organise(None, Some(text.as_str()))
        {
            eprintln!("library: {error}");
        }
    });
    let controller = Rc::clone(library);
    import.on_rename_edited(move |text| {
        if let Err(error) = controller
            .borrow_mut()
            .set_import_rename(true, Some(text.as_str()))
        {
            eprintln!("library: {error}");
        }
    });

    let controller = Rc::clone(library);
    state.on_tile_clicked(move |index, extend, toggle| {
        if let Ok(index) = usize::try_from(index) {
            controller.borrow_mut().click(index, extend, toggle);
        }
    });

    let (weak, controller, develop) = (app.as_weak(), Rc::clone(library), Rc::clone(editor));
    state.on_tile_activated(move |index| {
        let Some(app) = weak.upgrade() else {
            return;
        };
        if let Ok(index) = usize::try_from(index) {
            controller.borrow_mut().select_index(index);
            show_selected(&app, &controller, &develop);
        }
    });

    let filmstrip = app.global::<FilmstripState>();
    let controller = Rc::clone(library);
    filmstrip.on_viewport_changed(move |width, scroll, thumb| {
        controller
            .borrow_mut()
            .strip_viewport_changed(width, scroll, thumb);
    });

    let (weak, controller, develop) = (app.as_weak(), Rc::clone(library), Rc::clone(editor));
    filmstrip.on_clicked(move |index| {
        let (Some(app), Ok(index)) = (weak.upgrade(), usize::try_from(index)) else {
            return;
        };
        // A photo that cannot open says why in the status line.
        let _ = open_strip_photo(&app, &controller, &develop, index);
    });

    let (weak, controller, develop) = (app.as_weak(), Rc::clone(library), Rc::clone(editor));
    state.on_show_grid(move || {
        if let Some(app) = weak.upgrade() {
            develop.finish_crop();
            develop.finish_spots();
            develop.finish_masks();
            if develop.comparing() {
                crate::compare::to_grid(&app, &controller, &develop);
            } else {
                show_grid(&app, &controller);
            }
        }
    });

    let (weak, controller, develop) = (app.as_weak(), Rc::clone(library), Rc::clone(editor));
    state.on_open_folder(move || {
        let Some(app) = weak.upgrade() else {
            return;
        };
        crate::compare::end(&controller, &develop);
        let (controller, weak) = (Rc::clone(&controller), app.as_weak());
        let result = picker::run(&app, async move {
            let picked = picker::pick_folder().await;
            let Some(app) = weak.upgrade() else {
                return Ok(());
            };
            match picked {
                Ok(Some(folder)) => open_folder(&app, &controller, &folder, true),
                Ok(None) => {}
                Err(error) => {
                    eprintln!("lysarkiv warning: {error}");
                    controller.borrow_mut().report(error);
                    show_grid(&app, &controller);
                }
            }
            Ok(())
        });
        if let Err(error) = result {
            eprintln!("open folder: {error}");
        }
    });

    let (weak, controller, develop) = (app.as_weak(), Rc::clone(library), Rc::clone(editor));
    state.on_open_path(move |path| {
        if let Some(app) = weak.upgrade() {
            crate::compare::end(&controller, &develop);
            open_folder(&app, &controller, Path::new(path.as_str()), true);
        }
    });
}

/// The Info panel's edit fields and the filter bar's search (#191).
fn install_info(app: &AppWindow, library: &Rc<RefCell<LibraryController>>) {
    let info = app.global::<InfoState>();
    let controller = Rc::clone(library);
    info.on_field_edited(move |id, text| {
        let Some(field) = EditField::from_id(&id) else {
            return;
        };
        let staged = controller.borrow_mut().stage_descriptive(field, &text);
        if let Err(error) = staged {
            eprintln!("lysarkiv warning: {error}");
            controller.borrow_mut().report(error);
        }
    });
    let (weak, controller) = (app.as_weak(), Rc::clone(library));
    info.on_field_commit(move || {
        let committed = controller.borrow_mut().commit_descriptive();
        let message = match committed {
            Ok(Some(label)) => label,
            Ok(None) => return,
            Err(error) => {
                eprintln!("lysarkiv warning: {error}");
                error
            }
        };
        if let Some(app) = weak.upgrade() {
            tell(&app, &controller, message);
        }
    });
    let controller = Rc::clone(library);
    info.on_field_cancelled(move || controller.borrow_mut().cancel_descriptive());
    let weak = app.as_weak();
    info.on_done(move || {
        if let Some(app) = weak.upgrade() {
            app.invoke_focus_current();
        }
    });
    info.on_complete_keyword(|text, keyword| {
        crate::library::describe::complete_keyword(&text, &keyword).into()
    });

    let state = app.global::<LibraryState>();
    let controller = Rc::clone(library);
    state.on_search(move |text| controller.borrow_mut().search(&text));
    let controller = Rc::clone(library);
    state.on_add_keyword(move |keyword| {
        controller.borrow_mut().filter_keyword(&keyword, true);
    });
    let controller = Rc::clone(library);
    state.on_remove_keyword(move |keyword| {
        controller.borrow_mut().filter_keyword(&keyword, false);
    });
}

/// A culling decision: on the grid selection, on the photo
/// open in Develop, or on the active side of a comparison. `advance`
/// (Shift) moves on afterwards, as do Auto Advance and Caps Lock.
pub(crate) fn cull(
    app: &AppWindow,
    library: &RefCell<LibraryController>,
    editor: &Editor,
    command: CullCommand,
    advance: bool,
) {
    if crate::survey::active(app) {
        crate::survey::cull(library, command, advance);
    } else if app.global::<LibraryState>().get_active() {
        cull_selection(library, command, advance);
    } else {
        cull_develop_photo(app, library, editor, command, advance);
    }
}

/// Culls the grid selection; a failure goes to the status line.
fn cull_selection(library: &RefCell<LibraryController>, command: CullCommand, advance: bool) {
    let culled = library.borrow_mut().cull_selection(command, advance);
    if let Err(error) = culled {
        eprintln!("lysarkiv warning: {error}");
        library.borrow_mut().report(error);
    }
}

/// Culls the photo open in Develop and, with auto-advance, opens the next
/// developable photo of the grid's sequence.
fn cull_develop_photo(
    app: &AppWindow,
    library: &RefCell<LibraryController>,
    editor: &Editor,
    command: CullCommand,
    shift: bool,
) {
    if editor.comparing() {
        crate::compare::cull(app, library, editor, command);
        return;
    }
    let photo = editor.edits.borrow().photo_id().cloned();
    let Some(photo) = photo else {
        app.set_status_label("Culling is unavailable: this photo is not in the archive".into());
        return;
    };
    // Look ahead first: the photo may leave a filtered sequence.
    let next = next_in_sequence(library, &photo, true);
    let culled = library
        .borrow_mut()
        .cull(std::slice::from_ref(&photo), command, shift);
    // Develop shows no culling chip: a toast says what the key did (#190).
    if let Ok(culled) = &culled
        && !crate::loupe::active(app)
    {
        crate::loupe::show_toast(app, &culled.label);
    }
    match culled {
        Ok(culled) if culled.advance => {
            if let Some(next) = next {
                step_to(app, library, editor, &next);
            }
        }
        Ok(_) => {}
        Err(error) => {
            eprintln!("lysarkiv warning: {error}");
            app.set_status_label(error.into());
        }
    }
}

/// Opens the filmstrip's photo at `index` (a sequence index) in Develop.
/// Why it cannot goes to the status line and is returned.
pub fn open_strip_photo(
    app: &AppWindow,
    library: &RefCell<LibraryController>,
    editor: &Editor,
    index: usize,
) -> Result<(), String> {
    let blocker = library.borrow().develop_blocker_at(index);
    if let Some(blocker) = blocker {
        app.set_status_label(blocker.as_str().into());
        return Err(blocker);
    }
    step_to_index(app, library, editor, index).inspect_err(|error| {
        app.set_status_label(error.as_str().into());
    })
}

/// Undoes (or with `redo`, redoes) the archive's last step: culling, or
/// settings pasted or synced onto several photos (#58).
pub(crate) fn library_undo(
    app: &AppWindow,
    library: &RefCell<LibraryController>,
    editor: &Editor,
    redo: bool,
) {
    // An import knows each preset group's names from when it started, so
    // presets imported earlier stay as they are until it is done.
    if crate::presets::import_writing(editor) && library.borrow().next_step_imports_presets(redo) {
        let message = "Wait for the import to finish: it is still writing presets";
        tell(app, library, message.to_owned());
        return;
    }
    // An open crop commits first, so a group step skips its photo.
    editor.finish_crop();
    let current = Shown::before(app, library, editor);
    let (outcome, verb) = if redo {
        (library.borrow_mut().redo(), "Redid")
    } else {
        (library.borrow_mut().undo(), "Undid")
    };
    report_library_step(app, library, editor, outcome, verb);
    // A step that removed the Loupe's photo (an undone import, a redone
    // removal) moves the Loupe on.
    current.after(app, library, editor);
}

/// The Loupe's photo and the sequence around it, so the Loupe can move on
/// when its photo is removed (#316), or is moving to the Trash.
pub(crate) struct Shown {
    photo: Option<PhotoId>,
    sequence: Vec<PhotoId>,
}

impl Shown {
    pub(crate) fn before(
        app: &AppWindow,
        library: &RefCell<LibraryController>,
        editor: &Editor,
    ) -> Self {
        let photo = crate::loupe::active(app)
            .then(|| editor.edits.borrow().photo_id().cloned())
            .flatten();
        let sequence = match photo {
            Some(_) => library
                .borrow()
                .sequence()
                .entries()
                .iter()
                .filter(|entry| entry.developable)
                .map(|entry| entry.id.clone())
                .collect(),
            None => Vec::new(),
        };
        Self { photo, sequence }
    }

    /// The next photo still there, else the one before, else the grid.
    pub(crate) fn after(
        self,
        app: &AppWindow,
        library: &RefCell<LibraryController>,
        editor: &Editor,
    ) {
        let Some(photo) = self.photo else {
            return;
        };
        let there = |id: &PhotoId| {
            let library = library.borrow();
            library.row(id).is_some() && !library.moving_to_trash(id)
        };
        if there(&photo) {
            return;
        }
        let at = self
            .sequence
            .iter()
            .position(|id| *id == photo)
            .unwrap_or(0);
        let (before, after) = self.sequence.split_at(at);
        let next = after
            .iter()
            .chain(before.iter().rev())
            .find(|id| there(id))
            .cloned();
        match next {
            Some(next) => step_to(app, library, editor, &next),
            None => show_grid(app, library),
        }
    }
}

fn report_library_step(
    app: &AppWindow,
    library: &RefCell<LibraryController>,
    editor: &Editor,
    outcome: Result<Option<Undone>, String>,
    verb: &str,
) {
    let message = match outcome {
        Ok(Some(step)) => {
            crate::settings_changed(library, editor, &step.settings_changed);
            if let Some(photo) = &step.versions_changed
                && let Err(error) = sync_open_version(app, library, editor, photo)
            {
                eprintln!("library: {error}");
                tell(app, library, error);
                return;
            }
            if step.presets_changed {
                editor.presets.borrow_mut().refresh();
                crate::presets::publish_rows(app, editor);
            }
            format!("{verb} {}", step.label)
        }
        Ok(None) => return,
        Err(error) => {
            eprintln!("lysarkiv warning: {error}");
            error
        }
    };
    tell(app, library, message);
}

/// Shows `message` in the grid's status line, or on the stage's.
pub(crate) fn tell(app: &AppWindow, library: &RefCell<LibraryController>, message: String) {
    if app.global::<LibraryState>().get_active() {
        library.borrow_mut().report(message);
    } else {
        app.set_status_label(message.into());
    }
}

/// Shows `folder` in the grid. `explicit` (a folder the user named, not
/// one clicked in FOLDERS) scans it, cataloguing its new photos and what
/// an Add import left out; otherwise only what the catalog has shows, and
/// is checked (#399).
pub(crate) fn open_folder(
    app: &AppWindow,
    library: &RefCell<LibraryController>,
    folder: &Path,
    explicit: bool,
) {
    let opened = if explicit {
        library.borrow_mut().open_folder_explicitly(folder)
    } else {
        library.borrow_mut().browse_folder(folder)
    };
    if let Err(error) = opened {
        eprintln!("lysarkiv warning: {error}");
        library.borrow_mut().report(error);
    }
    show_grid(app, library);
}

/// Shows the grid as it was left: same scroll position and selection. The
/// Loupe closes with it; D or E opens Develop or the Loupe again.
pub fn show_grid(app: &AppWindow, library: &RefCell<LibraryController>) {
    library.borrow().develop_closed();
    app.global::<LibraryState>().set_active(true);
    app.global::<LoupeState>().set_active(false);
    crate::loupe::hide_toast(app);
    library.borrow_mut().refresh();
    crate::layout::sync(app);
    app.invoke_focus_current();
    crate::window_chrome::check(app, "library");
}

/// Opens the selected photo in Develop, unless it cannot be developed.
pub(crate) fn show_selected(
    app: &AppWindow,
    library: &RefCell<LibraryController>,
    editor: &Editor,
) {
    let Some(photo) = library.borrow().selected_photo().cloned() else {
        return;
    };
    let blocker = LibraryController::develop_blocker(&photo)
        .or_else(|| library.borrow().trash_blocker(&photo.id));
    if let Some(blocker) = blocker {
        library.borrow_mut().report(blocker);
        return;
    }
    // An open stack's cell opens its own version (#320 step 3).
    let index = library.borrow().selected_index();
    match index {
        // The blocker above says why a photo cannot open.
        Some(index) => {
            let _ = step_to_index(app, library, editor, index);
        }
        None => step_to(app, library, editor, &photo.id),
    }
}

/// Shows `path` in Develop with nothing prefetched around it (a photo
/// from the command line). Returning to a photo that is still open keeps
/// its worker and rendered frame instead of decoding it again.
pub fn show_photo(
    app: &AppWindow,
    library: &RefCell<LibraryController>,
    editor: &Editor,
    path: &Path,
) {
    develop(app, library, editor, path, Surroundings::default());
}

pub fn develop(
    app: &AppWindow,
    library: &RefCell<LibraryController>,
    editor: &Editor,
    path: &Path,
    mut around: Surroundings,
) {
    if around.version.is_none() {
        let lookup = {
            let library = library.borrow();
            match &around.offline {
                Some(photo) => library.current_version(photo).map(Some),
                None => library.version_at_path(path),
            }
        };
        around.version = lookup
            .inspect_err(|error| eprintln!("develop: {error}"))
            .ok()
            .flatten();
    }
    app.global::<LibraryState>().set_active(false);
    // An open photo whose original went offline or came back opens again
    // (#227 step 3).
    if editor.photo().as_deref() != Some(path)
        || editor.develop.is_offline() != around.offline.is_some()
        || around.version.as_ref().map(|version| &version.id)
            != editor.edits.borrow().version().map(|version| &version.id)
    {
        editor.open_photo(path, around);
    }
    let photo = editor.edits.borrow().photo_id().cloned();
    let version = editor
        .edits
        .borrow()
        .version()
        .map(|version| version.id.clone());
    library.borrow_mut().set_develop_photo(photo);
    library.borrow_mut().set_develop_version(version);
    crate::layout::sync(app);
    app.invoke_focus_current();
    let mode = if crate::loupe::active(app) {
        "loupe"
    } else {
        "develop"
    };
    crate::window_chrome::check(app, mode);
}

/// Opens a specific version without making it the grid's current version.
pub(crate) fn show_version(
    app: &AppWindow,
    library: &RefCell<LibraryController>,
    editor: &Editor,
    version: &catalog_sqlite::Version,
) -> Result<(), String> {
    open_version(app, library, editor, version, true)
}

pub(crate) fn open_version(
    app: &AppWindow,
    library: &RefCell<LibraryController>,
    editor: &Editor,
    version: &catalog_sqlite::Version,
    select: bool,
) -> Result<(), String> {
    let photo = library.borrow().version_photo(&version.id)?;
    if let Some(reason) = LibraryController::develop_blocker(&photo)
        .or_else(|| library.borrow().trash_blocker(&photo.id))
    {
        return Err(reason);
    }
    let sequence = library.borrow().sequence();
    let mut around = sequence
        .position(&photo.id)
        .map(|index| surroundings(&sequence, index, true, editor))
        .unwrap_or_default();
    around.set_thumbnail(version_thumbnail(library, &photo.id, Some(version)));
    around.version = Some(version.clone());
    around.offline = LibraryController::read_only(&photo).then(|| photo.id.clone());
    if select {
        library.borrow_mut().select_id(&photo.id);
    }
    app.global::<crate::LoupeState>().set_active(false);
    develop(app, library, editor, &photo.path, around);
    Ok(())
}

pub(crate) fn sync_open_version(
    app: &AppWindow,
    library: &RefCell<LibraryController>,
    editor: &Editor,
    photo: &PhotoId,
) -> Result<(), String> {
    let open = editor
        .edits
        .borrow()
        .version()
        .filter(|version| &version.photo == photo)
        .cloned();
    let candidate = editor
        .candidate_version()
        .filter(|version| &version.photo == photo);
    let candidate = candidate
        .map(|version| library.borrow().version(&version.id))
        .transpose()?;
    if candidate == Some(None) {
        crate::compare::end(library, editor);
    }
    if let Some(open) = open {
        let version = library.borrow().version(&open.id)?;
        match version {
            Some(version) => {
                editor.edits.borrow_mut().update_version(version);
                editor.sync_version_label(app);
            }
            None if !app.global::<LibraryState>().get_active() => {
                crate::compare::end(library, editor);
                let current = library.borrow().current_version(photo)?;
                show_version(app, library, editor, &current)?;
            }
            None => {}
        }
    }
    if let Some(Some(candidate)) = candidate
        && editor.comparing()
    {
        crate::compare::bring_in_version(library, editor, &candidate);
    }
    Ok(())
}

/// Left/Right in Develop: the nearest developable photo `delta`'s way in
/// the grid's sequence. Nothing happens past either end, or when the
/// open photo is not in the grid. A photo the filter hides steps from
/// where it would sit.
pub(crate) fn step(
    app: &AppWindow,
    library: &RefCell<LibraryController>,
    editor: &Editor,
    delta: isize,
) {
    if editor.comparing() {
        crate::compare::advance(app, library, editor, delta > 0);
        return;
    }
    let sequence = library.borrow().sequence();
    if let Some(from) = open_index(&sequence, editor) {
        // Cell by cell, through an open stack's versions too (#320 step 3).
        let entries = sequence.entries();
        let next = if delta > 0 {
            (from + 1..entries.len()).find(|&index| entries[index].developable)
        } else {
            (0..from).rev().find(|&index| entries[index].developable)
        };
        if let Some(index) = next {
            let _ = step_to_index(app, library, editor, index);
        }
        return;
    }
    let open = editor.edits.borrow().photo_id().cloned();
    if let Some(target) = open.and_then(|open| next_in_sequence(library, &open, delta > 0)) {
        step_to(app, library, editor, &target);
    }
}

/// The next developable photo after `from` (or before it), whether or not
/// the filter shows `from` itself.
pub(crate) fn next_in_sequence(
    library: &RefCell<LibraryController>,
    from: &PhotoId,
    forward: bool,
) -> Option<PhotoId> {
    let library = library.borrow();
    let sequence = library.sequence();
    let entries = sequence.entries();
    let found = match library.sequence_gap(from) {
        None => sequence.next_developable(from, forward),
        Some(gap) if forward => entries[gap..].iter().find(|entry| entry.developable),
        Some(gap) => entries[..gap].iter().rev().find(|entry| entry.developable),
    };
    found.map(|entry| entry.id.clone())
}

/// Opens `target` of the grid's sequence in Develop and keeps the grid
/// selection on it: the one entry point for stepping (arrow keys, opening
/// from the grid, culling auto-advance, and later the filmstrip). It shows the
/// photo's stand-in at once and prefetches its neighbours in the direction
/// of travel first.
pub fn step_to(
    app: &AppWindow,
    library: &RefCell<LibraryController>,
    editor: &Editor,
    target: &PhotoId,
) {
    // An open stack shows its current version in a cell of its own.
    let index = {
        let library = library.borrow();
        let current = library
            .current_version(target)
            .ok()
            .map(|version| version.id);
        library.cell_of(target, current.as_ref())
    };
    let Some(index) = index else {
        return;
    };
    let _ = step_to_index(app, library, editor, index);
}

/// [`step_to`] the sequence's entry at `index`: an open stack's cell opens
/// its own version (#320 step 3), any other its photo's current one.
/// Says why when the entry is gone or cannot open (missing, or going to
/// the Trash), and opens nothing.
pub fn step_to_index(
    app: &AppWindow,
    library: &RefCell<LibraryController>,
    editor: &Editor,
    index: usize,
) -> Result<(), String> {
    let sequence = library.borrow().sequence();
    let Some(entry) = sequence.get(index) else {
        return Err("that photo is no longer in the archive".to_owned());
    };
    if !entry.developable {
        return Err(format!(
            "{} cannot open: it is missing or going to the Trash",
            entry.path.file_name().unwrap_or_default().to_string_lossy()
        ));
    }
    let target = &entry.id;
    let current = match &entry.version {
        Some(version) => library.borrow().version(version).ok().flatten(),
        None => library.borrow().current_version(target).ok(),
    };
    let candidate = editor
        .candidate_version()
        .zip(editor.develop.candidate_path());
    if let Some((candidate, path)) = &candidate {
        // Stepping onto the compare candidate swaps the sides.
        if current
            .as_ref()
            .is_some_and(|version| version.id == candidate.id)
        {
            crate::compare::swap(app, library, editor);
            return Ok(());
        }
        library
            .borrow_mut()
            .select_look(target, entry.version.as_ref());
        let mut around = crate::compare::surroundings(library, editor, target, (candidate, path));
        around.set_thumbnail(version_thumbnail(library, target, current.as_ref()));
        around.version = current;
        around.offline = entry.offline.then(|| target.clone());
        around.network = entry.network;
        develop(app, library, editor, &entry.path, around);
        // Keep the candidate beside the new photo.
        crate::compare::bring_in_version(library, editor, candidate);
        return Ok(());
    }
    library
        .borrow_mut()
        .select_look(target, entry.version.as_ref());
    let forward = open_index(&sequence, editor).is_none_or(|from| from <= index);
    let mut around = surroundings(&sequence, index, forward, editor);
    around.set_thumbnail(version_thumbnail(library, target, current.as_ref()));
    around.version = current;
    around.offline = entry.offline.then(|| target.clone());
    around.network = entry.network;
    develop(app, library, editor, &entry.path, around);
    Ok(())
}

/// Opens the photo open in the Loupe or Develop again when its original
/// came back online, or went offline (#227, step 3), so it develops from
/// the original or shows its offline preview.
pub fn reopen(app: &AppWindow, library: &RefCell<LibraryController>, editor: &Editor) {
    // The grid reopens it when it shows again.
    if app.global::<LibraryState>().get_active() {
        return;
    }
    let sequence = library.borrow().sequence();
    let Some(index) = open_index(&sequence, editor) else {
        return;
    };
    let entry = &sequence.entries()[index];
    if !entry.developable || entry.offline == editor.develop.is_offline() {
        return;
    }
    let target = entry.id.clone();
    let mut around = surroundings(&sequence, index, true, editor);
    let open = editor.edits.borrow().version().cloned();
    around.set_thumbnail(version_thumbnail(library, &target, open.as_ref()));
    around.version = open;
    around.offline = entry.offline.then(|| target.clone());
    around.network = entry.network;
    editor.open_photo(&entry.path, around);
    library.borrow_mut().set_develop_photo(Some(target));
    if editor.comparing()
        && let Some(candidate) = editor.candidate_version()
    {
        crate::compare::bring_in_version(library, editor, &candidate);
    }
}

/// The Library tile of `photo` that may stand in for `version` (#526): the
/// tile shows the photo's current version, so a developed one is another
/// version's look unless `version` is current. The camera's own picture
/// is the same for every version.
pub(crate) fn version_thumbnail(
    library: &RefCell<LibraryController>,
    photo: &PhotoId,
    version: Option<&catalog_sqlite::Version>,
) -> Option<(slint::Image, bool)> {
    let thumbnail = library.borrow_mut().thumbnail(photo)?;
    let current = version.is_none_or(|version| version.current);
    (current || !thumbnail.1).then_some(thumbnail)
}

/// Where the photo open in Develop is in `sequence`: by catalog id, or by
/// path when its edits are not in the catalog.
pub(crate) fn open_index(sequence: &PhotoSequence, editor: &Editor) -> Option<usize> {
    let id = editor.edits.borrow().photo_id().cloned();
    let version = editor
        .edits
        .borrow()
        .version()
        .map(|version| version.id.clone());
    id.and_then(|id| sequence.position_of(&id, version.as_ref()))
        .or_else(|| {
            let path = editor.photo()?;
            sequence
                .entries()
                .iter()
                .position(|entry| entry.path == path)
        })
}

/// The developable neighbours of `index` in prefetch order (the direction
/// of travel first): stand-ins for the nearest few, and RAW prefetch, under
/// their stored edits, for the nearest of those.
pub(crate) fn surroundings(
    sequence: &PhotoSequence,
    index: usize,
    forward: bool,
    editor: &Editor,
) -> Surroundings {
    let neighbours: Vec<_> = prefetch_offsets(STANDIN_NEIGHBOURS, forward)
        .into_iter()
        .filter_map(|offset| sequence.get(index.checked_add_signed(offset)?))
        .filter(|entry| entry.developable)
        .collect();
    let prefetch = neighbours
        .iter()
        .take(PoolConfig::default().neighbours)
        .filter(|entry| !entry.offline)
        .filter_map(|entry| {
            // A cell of an open stack is that exact version, not the
            // photo's current one: with the current one, the other version
            // of the photo on screen looks like the visible photo, and the
            // pool drops it (#526).
            let (version, edits) = match &entry.version {
                Some(version) => (version.clone(), editor.version_edits(version).ok()?),
                None => {
                    let (version, edits) = editor.stored_look(&entry.id)?;
                    (version.id, edits)
                }
            };
            Some(PhotoRequest::new(entry.path.clone(), edits).with_version(Some(version.as_str())))
        })
        .collect();
    Surroundings {
        prefetch,
        standins: neighbours
            .iter()
            .map(|entry| {
                if let Some((version, geometry, look)) = editor.standin_look(&entry.id) {
                    StandinRequest::new(entry.path.clone(), geometry)
                        .with_version(Some(version.as_str()))
                        .with_look(Some(look))
                } else {
                    StandinRequest::new(entry.path.clone(), Default::default())
                }
            })
            .collect(),
        thumbnail: None,
        developed_thumbnail: false,
        offline: None,
        network: false,
        version: None,
        look: None,
        edited: false,
    }
}
