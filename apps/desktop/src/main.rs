mod appearance;
mod browse;
mod camera_profile;
mod colour_grading;
mod colour_mixer;
mod commands;
mod compare;
mod control;
mod crop;
mod develop;
#[cfg(feature = "diagnostics-overlay")]
mod diagnostics;
mod edits;
mod export;
mod guides;
mod help;
mod info_overlay;
mod launch;
mod layout;
mod library;
mod lightroom;
mod loupe;
mod lut;
mod masks;
mod memory;
mod motion;
mod open_files;
mod preferences;
mod presets;
mod quit;
mod ruler;
mod session;
mod settings_sync;
mod spots;
mod state;
mod survey;
mod tone_curve;
#[cfg(test)]
mod ui_check;
mod window_chrome;

use std::cell::{Cell, RefCell};
use std::error::Error;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use catalog_sqlite::{EditCatalog, PhotoId};
use develop::{DevelopController, Surroundings, WhiteBalanceEvent};
use develop_settings::WhiteBalanceMode;
use edits::{Change, EditController};
use image_domain::{Dimensions, EditParameters, ImageId};
use library::LibraryController;
use slint::{ComponentHandle, Model, VecModel};
use state::AppState;

slint::include_modules!();

const USAGE: &str = "usage: photo-workflow-desktop [--catalog CATALOG_PATH] [--control DIR] \
                     [--presets-root DIR] [RAW_PATH | FOLDER] | --commands";
const HELP: &str = "\
Usage: photo-workflow-desktop [--catalog CATALOG_PATH] [--control DIR] [--presets-root DIR]
                             [RAW_PATH | FOLDER]
       photo-workflow-desktop --commands

Open a camera RAW file in the zoomable Develop view (a binned draft appears
first, then regional 1:2 and 1:1 tiles as you zoom), or a FOLDER in the
Library. Every format rawler reads is accepted (CR2, CR3, CRW, DNG, NEF, RAF,
ARW, ORF, RW2 and more), as are demosaiced (LinearRaw) DNGs such as Apple
ProRAW; cameras outside the reviewed fixtures open with a
\"Camera not validated\" note, and files that cannot be developed (Sigma
X3F, film-scanner NEFs, Canon sRAW) say why. When no path is given, the app
reopens where the last session left off (the view, the source and its
filter, the selection and the grid's scroll, kept in CATALOG_PATH.session);
Photo Workflow Lab > Settings… > At Launch > Show the import screen opens File > Import Photos…
instead. A source that is gone or offline gives way to All Photos. Without a
session, a source-checkout run opens the reviewed Pentax K10D PEF fixture;
the macOS app bundle opens the Library. The bundle logs to
~/Library/Logs/Photo Workflow Lab/.

The Library indexes a folder in the background and shows a thumbnail grid.
Arrow keys, Home/End and PageUp/PageDown select (Shift extends, Cmd-click
adds, Cmd-A selects all); D or a double-click opens Develop; Esc or G
returns to the grid. Originals are only read, except by Photo ▸ Move to
Trash, which moves them to the Trash (undoably, never deleting). Photos on a disk or share
that is not connected show OFFLINE (dimmed, with their thumbnails, culling
and edits) and come back by themselves when it is; a photo whose file was
not found on a connected volume shows MISSING. A share mounted under
another name or host is recognised; if it is only recognised by its
photos, the app asks once whether it is the same. The Library sidebar
beside the grid (Tab hides it) lists the sources the grid shows: All
Photos, the Quick Collection, every catalogued folder grouped by volume
(FOLDERS; counts include subfolders), your collections and sets, and your
keywords.
File > Import Photos... (Shift-Cmd-I) lists a memory card or folder by
day with thumbnails and adds the checked photos to the catalog where they
are (photos already catalogued are dimmed; videos and other files are
skipped); CATALOG > Previous Import shows them. Library > Include Subfolders shows a
folder's subfolders' photos too; Library > Synchronize Folder rescans it.
A volume's catalogued folders are synchronised in the background when it
connects, while a dot spinner turns on its row.

Library > Offline Previews... sets what each external disk or share keeps
to show its photos while it is away: None (thumbnails only), As viewed,
Selected (picked, rated, recent or collected photos) or All, each with
its cost in disk and time, plus the budget for viewed previews and Free
Space Now. Right-click a folder for Available Offline or Not Offline, or a
collection for Available Offline. Away, photos open read-only in the
Loupe, Compare, Survey and Develop from their offline preview (a chip
says when only a Lightroom preview or the thumbnail is kept; the grid
shows the thumbnail-only ones with a dashed ring), and Export skips them.

When photos go missing because their folder moved (say, copied to a NAS
share and the original put in the Trash), the next scans notice the copies
and a banner above the grid asks whether Rome moved there; Review... shows
what would be relinked and Relink points the catalog at the new place,
keeping every photo's culling, edits, keywords and collections. Nothing is
relinked without asking. Library > Find Missing Folder... and Locate...
do the same for a folder or the selected photos you point at; matches need
the same name, size, content and capture time. When copies also sit in
another folder, Review...'s To list offers it too. Library > Show Missing
Photos lists them; Remove from Catalog... takes photos, a folder or a
volume out of the catalog, never off the disk. Both are one undo step.

Collections group photos in the catalog. Library > New Collection...
(Cmd-N) makes one, and can make it the target collection, which B adds to
and whose photos show a dot. B puts the selection (or the photo shown in
the Loupe, Develop, Compare's active side or Survey's active photo) in the
target collection, or takes it out again; Shift-B also moves on. With a
collection shown in the grid, Delete or Backspace takes photos out of it
(never off the disk). Library > Add to Collection... picks any collection.
Every change is one Library undo step.

Keywords form a tree (Places > Denmark > Copenhagen); a photo with
Copenhagen is also found under Denmark and Places. Library > Add
Keywords... (Cmd-K) gives the selection keywords: names separated by
commas, or a path typed with > (a pasted Places|Denmark path works too),
making any level that is missing. KEYWORDS in the sidebar counts each
keyword's photos (with those below it), and its checkboxes show which
keywords the selected photos have; click one to assign or remove that
keyword, or click a keyword to show its photos and those below it. Right-click a keyword to rename, move, merge
or delete it, or to edit its synonyms and export choices. A photo's
keywords follow its file until they are changed here. Every change is one
Library undo step.

E, Space or Enter opens the Loupe (View > Loupe): the photo large with its
edits applied and no develop controls, the Info panel beside it (Tab or Shift-I
hides it) and the filmstrip below. Zoom and pan as in Develop (click, Z, F,
Cmd-0/1/2, pinch); Space or Z toggles Fit and 100 % (or the last zoom used);
Enter, Esc or G returns to the grid, D opens
Develop, C compares and N surveys. E opens the Loupe from Develop, Compare
and Survey too.
In the Loupe and Develop, Left and Right step to the previous and next photo
of the grid (skipping missing and unsupported ones): the embedded
preview shows at once and holds until the developed photo is complete, which
then fades in; the next and previous photos are decoded ahead.

Cull from the keyboard in the Library (the selection), the Loupe or Develop
(the open photo): P picks, X rejects, U unflags, 0-5 set stars, 6-9 toggle
the red, yellow, green and blue labels. With Photo > Auto Advance, Caps Lock,
or Shift with P/X/U, the next photo follows. The Loupe shows the photo's
culling; Develop shows what a key did for a moment. Culling is saved in the
catalog; Cmd-Z undoes it in the Library and the Loupe, Alt-Cmd-Z anywhere.
The filter bar above the grid narrows it by flag, minimum stars, colour
label and never-culled photos; the filmstrip shows the same photos, and a
click opens one.

C compares two photos side by side in the Library (View > Compare): the
two selected in the grid, or the selected or open photo and the next. Zoom
and pan stay in sync (L unlinks); Left and Right bring in another candidate
on the right; Shift-Left and Shift-Right (or Tab) choose the active side,
which culling keys apply to; S swaps the sides; Return picks the active
side, keeps it on the left and brings in the next candidate. D opens the
active side in Develop; Esc, G or C ends the comparison in the grid with
both photos selected. The header's buttons do the same.

N surveys the photos selected in the grid (View > Survey): all of them
tiled to fit the stage, as large as they fit (one photo shows alone).
The arrows (Home, End) move the active photo, which is outlined and which
culling keys apply to; / (Shift-7 on a Danish keyboard), Backspace,
Delete or a tile's x takes a photo out of the survey while it stays
selected in the grid. D opens the active photo in Develop; G, Esc or N
returns to the grid with the active photo current.

Tab shows or hides the side panel (the Library sidebar, Develop's panel, or
the Loupe's Info panel)
and Shift-Tab every panel (the header, the side panel and the filmstrip);
View > Show Header, Show Side Panel and Show Filmstrip choose them one by
one. I in the grid and Shift-I in the Loupe (View > Show Info Panel) show
or hide the Info panel, the photo's read-only metadata: beside the grid
(hidden at first), or the Loupe's side panel. In the Loupe and Develop, I
(View > Info Overlay) cycles a few lines of it over the photo: Off, Info 1,
Info 2, chosen in Settings > Info Overlay. The Library, Compare, the Loupe and Develop each remember their own
panels, in CATALOG_PATH.layout. Photo Workflow Lab > Settings… (Cmd-,) keeps
Appearance, Larger Text, At Launch and the Info Overlay app-wide in Application Support's
Photo Workflow Lab/preferences file.

The catalog holds the Library and every photo's develop settings and undo
history. CATALOG_PATH defaults to the platform data directory (on macOS
~/Library/Application Support/Photo Workflow Lab/catalog.sqlite3), with
thumbnails in the platform cache directory (~/Library/Caches/Photo Workflow
Lab/); an explicit CATALOG_PATH keeps them in CATALOG_PATH.cache/.
Develop presets are per user, shared by every catalog: DIR/Presets, one
JSON file per preset in group folders, with their LUTs in DIR/Preset LUTs.
DIR is the platform data directory above (the default catalog's folder)
unless --presets-root DIR names another.

Click the photo to zoom to 100 % at that pixel and click again for Fit; drag
to pan (dragging never zooms). Z toggles the same zoom at the pointer, F or
Cmd-0 fits, Cmd-2 is 1:2 and Cmd-1 is 100 % (Ctrl on other platforms); the
Fit / 1:2 / 100% buttons and the View menu do the same. Trackpad pinch
zooms around the pointer; a two-finger drag or the mouse wheel pans (Shift
pans a wheel sideways).

R opens the crop tool (Photo > Crop & Straighten) on the whole frame: drag
the handles or move the crop, pick an aspect (Original, 1:1, 4:5, 3:2,
16:9, Free; X swaps landscape and portrait), and straighten with the slider,
by dragging outside the crop, or with the ruler (L): drag along something
level or plumb. Guided (G) draws up to two vertical and two horizontal
guides and sets Vertical, Horizontal and straighten so they are plumb and
level; drag an end to adjust, off the photo or Backspace to delete (the
guides are kept with the edit and shown again next time). Enter
or R commits one undo step, Esc leaves the ruler or guided mode, or
cancels. A RAF shot at an in-camera aspect (1:1 on a GFX, say) opens
cropped to it; Reset in the tool returns to the full frame. , and . (or
Cmd-[ and Cmd-]) rotate a quarter turn, and Photo > Flip Horizontal mirrors
the photo.

File > Export… (Shift-Cmd-E) writes the Library selection, or the photo in
Develop, as sRGB JPEGs with its develop settings: at the original size or a
long edge, at a JPEG quality, named by a template such as
{YYYY}/{MM}/{date}-{original} (a / makes a subfolder), and optionally
sharpened for Screen after the resize (Low, Standard, High or Custom
Amount, Radius and Threshold). It runs in the background below Develop; the strip at the bottom shows progress and
cancels it. The choices are remembered. Save As… in the dialog keeps them
as an export profile; File > Export with > <profile> exports with one at
once.

Drag a slider to preview; releasing it records one undo step. Double-click a
slider or its label to reset it. White Balance: choose As Shot, Auto or a
preset from the menu, drag Temp and Tint, or press W (or Pick) and click a
neutral area of the photo; Esc cancels the eyedropper. Undo and redo with Cmd-Z and Shift-Cmd-Z
(Ctrl on other platforms) or the Edit menu.

Y (or \\) toggles Before (the photo's as-shot defaults under its own
process, same crop) and After. Shift-Cmd-C copies settings after asking which groups
(Crop & Rotate is off unless ticked); Shift-Cmd-V pastes them to the photo
open in Develop or to the Library selection; Shift-Cmd-S syncs the current
photo's settings to the rest of the selection. A paste or sync onto many
photos is one Library undo step (Cmd-Z in the grid, Alt-Cmd-Z anywhere),
and each photo also keeps it in its own history.

Every menu item and key runs a command with a stable id and JSON
parameters (develop.set, cull.flag, view.zoom, ...); --commands prints them
all, with their parameters, menus and keys, as JSON.

--control DIR (or PHOTO_WORKFLOW_CONTROL=DIR) opens a control channel for
scripts and agents: JSON lines on a loopback port, written with a token to
DIR/control.json. It runs commands, lists widgets and clicks or drags them
by id, reports render status and timings, and saves settled screenshots
rendered in-process to DIR. It is off unless asked for, and the app bundle
never opens it. `cargo xtask control-demo` shows it in use. With it,
PHOTO_WORKFLOW_TRASH_DIR=DIR makes Move to Trash move files into DIR
instead of the Trash.";

#[derive(Debug, PartialEq, Eq)]
struct LaunchOptions {
    raw_path: Option<PathBuf>,
    catalog_path: Option<PathBuf>,
    /// Print the command list instead of opening the window.
    list_commands: bool,
    /// `--control DIR`: open the control channel (#30) there.
    control_dir: Option<PathBuf>,
    /// `--presets-root DIR`: the presets folder and LUT shelf (#188) in
    /// DIR rather than the per-user data folder.
    presets_root: Option<PathBuf>,
}

fn main() {
    // Before anything opens a catalog or a RAW: macOS starts apps with a
    // soft limit of 256 descriptors (#180).
    if open_files::raise_limit().is_none() {
        eprintln!("photo-workflow warning: could not raise the open-file limit");
    }
    if launch::running_from_app_bundle() {
        launch::start_bundle_log();
    }
    if let Err(error) = run() {
        eprintln!("photo-workflow error: {error}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), Box<dyn Error>> {
    let Some(options) = launch_options(std::env::args_os().skip(1))? else {
        println!("{HELP}");
        return Ok(());
    };
    if options.list_commands {
        return print_commands();
    }
    let start = match options.raw_path {
        Some(path) if path.is_dir() => Start::Folder(path),
        Some(path) => Start::Photo(path),
        None => Start::Resume(launch::default_raw_path(launch::running_from_app_bundle())),
    };
    let default_catalog = edits::default_catalog_path();
    let catalog_path = options.catalog_path.clone().or(default_catalog.clone());
    let library_paths = library::library_paths(options.catalog_path.as_deref(), default_catalog);
    let control_dir = control::requested_dir(
        options.control_dir,
        std::env::var_os(control::VARIABLE),
        launch::running_from_app_bundle(),
    )?;
    let presets_root = options.presets_root.or_else(presets::default_root);
    let result = run_window(
        start,
        catalog_path,
        library_paths,
        control_dir,
        presets_root,
    );
    quit::released();
    result
}

/// `--commands`: every command as JSON, from a window that is never shown
/// and has no catalog.
fn print_commands() -> Result<(), Box<dyn Error>> {
    let app = AppWindow::new()?;
    let editor = Rc::new(Editor::new(&app, None));
    install_edit_callbacks(&app, &editor);
    crop::install_callbacks(&app, &editor);
    install_white_balance(&app, &editor);
    let library = Rc::new(RefCell::new(LibraryController::new(
        &app,
        None,
        std::sync::Arc::new(library::volumes::DesktopMounts),
    )));
    let installed = install_library(&app, &library, &editor);
    println!(
        "{}",
        serde_json::to_string_pretty(&editor.commands.describe())?
    );
    installed.shutdown();
    library.borrow_mut().shutdown();
    editor.develop.shutdown();
    Ok(())
}

/// What [`install_library`] installs and shuts down at the end.
struct Installed {
    export: Rc<RefCell<export::ExportController>>,
    lightroom: Rc<RefCell<lightroom::LightroomController>>,
}

impl Installed {
    fn shutdown(&self) {
        quit::join(self.stop_threads());
    }

    /// Stops the export (see [`export::ExportController::stop_threads`]).
    /// A Lightroom import under way is waited for: the user started it,
    /// and it records its result in one go.
    fn stop_threads(&self) -> quit::Threads {
        let threads = self.export.borrow_mut().stop_threads();
        self.lightroom.borrow_mut().shutdown();
        threads
    }
}

/// The Library, export, Lightroom import and settings sync, after the edit
/// callbacks.
fn install_library(
    app: &AppWindow,
    library: &Rc<RefCell<LibraryController>>,
    editor: &Rc<Editor>,
) -> Installed {
    browse::install_callbacks(app, library, editor);
    let export = export::install(app, library, editor);
    let lightroom = lightroom::install(app, library, editor);
    settings_sync::install(app, library, editor);
    presets::install(app, library, editor);
    presets::install_panel(app, library, editor);
    help::install(app, &editor.commands);
    Installed { export, lightroom }
}

/// What the window shows first.
enum Start {
    /// Develop this RAW file.
    Photo(PathBuf),
    /// The Library, indexing this folder.
    Folder(PathBuf),
    /// Where the last session left off (#315), or the Import sheet if
    /// Settings window’s At Launch section asks for it. Without a session: Develop on this
    /// RAW file (a source checkout's fixture), or the Library's empty
    /// state ("Import Photos…").
    Resume(Option<PathBuf>),
}

/// The one window, in Library or Develop mode. A RAW path from the command
/// line and a photo opened from the grid both go through
/// [`Editor::open_photo`].
fn run_window(
    start: Start,
    catalog_path: Option<PathBuf>,
    library_paths: Option<library::LibraryPaths>,
    control_dir: Option<PathBuf>,
    presets_root: Option<PathBuf>,
) -> Result<(), Box<dyn Error>> {
    if let Some(catalog_path) = &catalog_path {
        eprintln!("catalog: {}", catalog_path.display());
    }
    slint_render_bridge::select_wgpu_backend()?;
    let app = AppWindow::new()?;
    app.set_diagnostics_available(cfg!(feature = "diagnostics-overlay"));
    // Sections open and close at once under Reduce Motion (#264), read
    // again whenever the window becomes active.
    motion::sync_appearance(&app);
    motion::follow_system(&app);

    let editor = Rc::new(Editor::new(&app, catalog_path));
    editor
        .presets
        .borrow_mut()
        .set_root(presets_root.as_deref());
    app.set_controls(editor.controls.clone().into());
    editor.sync_ui(&app);
    install_edit_callbacks(&app, &editor);
    crop::install_callbacks(&app, &editor);
    install_white_balance(&app, &editor);
    let timer = editor.develop.install(&app)?;
    let profile_folders = camera_profile::watch_folders(&editor);

    let library = Rc::new(RefCell::new(LibraryController::new(
        &app,
        library_paths,
        std::sync::Arc::new(library::volumes::DesktopMounts),
    )));
    let installed = install_library(&app, &library, &editor);
    let catalog = editor.catalog_path.clone();
    let launched = match start {
        Start::Photo(path) => {
            browse::show_photo(&app, &library, &editor, &path);
            session::Launched::Nothing
        }
        Start::Folder(folder) => {
            if let Err(error) = library.borrow_mut().open_folder_explicitly(&folder) {
                eprintln!("photo-workflow warning: {error}");
            }
            browse::show_grid(&app, &library);
            session::Launched::Nothing
        }
        Start::Resume(fallback) => {
            let launched = session::launch(&app, &library, &editor, catalog.as_deref());
            if launched == session::Launched::Nothing {
                match fallback {
                    Some(path) => browse::show_photo(&app, &library, &editor, &path),
                    None => browse::show_grid(&app, &library),
                }
            }
            launched
        }
    };
    let keeper = Rc::new(session::Keeper::new(catalog.as_deref(), &launched));
    let keeping = keeper.start(&app, &library);

    if control_dir.is_some() {
        use_folder_trash(&library);
    }
    let control = control_dir
        .map(|dir| control::start(&app, &editor, &library, &dir))
        .transpose()?;

    window_chrome::check_when_shown(&app);
    app.run()?;
    let mut quitting = quit::Timer::start();
    drop(keeping);
    keeper.save_at_quit(&app, &library);
    drop(control);
    timer.stop();
    profile_folders.stop();
    quitting.step("ui");
    let mut threads = installed.stop_threads();
    threads.extend(library.borrow_mut().stop_threads());
    threads.extend(editor.develop.stop_threads());
    quitting.step("stop");
    let left = quit::wait_until(threads, std::time::Instant::now() + quit::GRACE);
    quitting.step("wait");
    if !left.is_empty() {
        eprintln!("quit: left {} running: {}", left.len(), left.join(", "));
    }
    let writing = render_core::writes::WRITES.close(quit::WRITE_GRACE);
    quitting.step("writes");
    if writing > 0 {
        eprintln!("quit: {writing} file writes still under way");
    }
    eprintln!("{}", quitting.summary());
    if let Some(error) = editor.fatal_error.borrow_mut().take() {
        return Err(error.into());
    }
    Ok(())
}

/// With the control channel open, `PHOTO_WORKFLOW_TRASH_DIR` makes Move
/// to Trash (#316) move files into that folder rather than the user's
/// Trash, so the control demo never touches it.
fn use_folder_trash(library: &RefCell<LibraryController>) {
    let Some(dir) = std::env::var_os(TRASH_DIR_VARIABLE).filter(|dir| !dir.is_empty()) else {
        return;
    };
    match library_index::FolderTrash::new(PathBuf::from(&dir)) {
        Ok(trash) => {
            eprintln!("trash: {}", trash.folder().display());
            library.borrow_mut().set_trash(std::sync::Arc::new(trash));
        }
        Err(error) => eprintln!(
            "photo-workflow warning: could not use {} as the Trash: {error}",
            PathBuf::from(dir).display()
        ),
    }
}

const TRASH_DIR_VARIABLE: &str = "PHOTO_WORKFLOW_TRASH_DIR";

/// Owns the edit controller and connects its changes to the UI and the
/// revisioned Develop view.
struct Editor {
    app: slint::Weak<AppWindow>,
    catalog_path: Option<PathBuf>,
    edits: RefCell<EditController>,
    controls: Rc<VecModel<ControlRow>>,
    state: Rc<RefCell<AppState>>,
    develop: Rc<DevelopController>,
    fatal_error: Rc<RefCell<Option<String>>>,
    /// Bumped per opened photo so frames of the previous one are rejected.
    image_id: Cell<ImageId>,
    /// Reads neighbours' stored edits (for prefetch under the right
    /// process); opened on first use.
    neighbour_catalog: RefCell<Option<EditCatalog>>,
    /// The photo compared with the open one (#57), while comparing.
    candidate: RefCell<Option<PhotoId>>,
    /// The crop tool, while it is open (#61).
    crop: RefCell<Option<crop::CropSession>>,
    /// The user's saved aspect ratios (#93).
    crop_presets: RefCell<crop::CropPresets>,
    /// The straighten ruler, while it is on in the crop tool (#120).
    ruler: RefCell<Option<ruler::LineDrawing>>,
    /// The spot removal tool, while it is open (#131).
    spots: RefCell<Option<spots::SpotSession>>,
    /// What the spot tool places new spots with, kept from photo to photo.
    spot_brush: Cell<spots::SpotBrush>,
    /// The Masks tool, while it is open (#198).
    masks: RefCell<Option<masks::MaskSession>>,
    /// O in the Masks tool: the selected mask's tint stays on, for the
    /// app session rather than per photo.
    mask_overlay_kept: Cell<bool>,
    /// Guided perspective's guides, while the crop tool is open (#129);
    /// restored from and committed to the edit (#136).
    guides: RefCell<guides::GuideSession>,
    /// Whether the view shows the as-shot "before" look (#58).
    before: Cell<bool>,
    /// Told the open photo's committed settings after each change, so its
    /// thumbnail and stand-in follow its framing (#87) and look (#108).
    framing_listener: RefCell<Option<FramingListener>>,
    /// Told when camera profile resolution moved (#254), so the Library's
    /// thumbnails and Survey key on what each camera resolves to now.
    profiles_listener: RefCell<Option<Box<dyn Fn()>>>,
    /// Every user action, for menus, keys and the control channel (#32).
    commands: Rc<commands::Registry>,
    /// The catalog's imported LUTs (#81).
    luts: RefCell<lut::LutLibrary>,
    /// The per-user presets (#188); none until [`run_window`] sets the
    /// folder, so tests choose their own.
    presets: RefCell<presets::PresetController>,
    /// The Colour Mixer's view and target tool (#249), for the app session.
    mixer: RefCell<colour_mixer::MixerUi>,
    /// The Colour Grading range shown (#267), for the app session.
    grading_view: Cell<colour_grading::GradingView>,
    /// The Tone Curve editor's drag, on the plot or the photo (#248).
    curve_tool: tone_curve::CurveTool,
}

type FramingListener = Box<dyn Fn(&PhotoId, &develop_settings::DevelopSettings, Option<Mosaic>)>;
type Mosaic = std::sync::Arc<raw_loader::MosaicSource>;

impl Editor {
    /// An editor with no photo open; edits are neutral and unsaved until
    /// [`Editor::open_photo`].
    fn new(app: &AppWindow, catalog_path: Option<PathBuf>) -> Self {
        let image_id = ImageId::new(0);
        let edits = EditController::unsaved("no photo open");
        let neutral = edits
            .edit_parameters()
            .expect("neutral develop settings are valid");
        let state = Rc::new(RefCell::new(AppState::with_edits(image_id, neutral)));
        let fatal_error = Rc::new(RefCell::new(None));
        let develop = DevelopController::new(
            app,
            None,
            Rc::clone(&state),
            Rc::clone(&fatal_error),
            neutral,
            edits.summary(),
        );
        let crop_presets =
            crop::CropPresets::load(catalog_path.as_deref().map(crop::CropPresets::path_for));
        let catalog_path_for_luts = catalog_path.clone();
        Self {
            app: app.as_weak(),
            catalog_path,
            edits: RefCell::new(edits),
            controls: Rc::new(VecModel::default()),
            state,
            develop,
            fatal_error,
            image_id: Cell::new(image_id),
            neighbour_catalog: RefCell::new(None),
            candidate: RefCell::new(None),
            crop: RefCell::new(None),
            crop_presets: RefCell::new(crop_presets),
            ruler: RefCell::new(None),
            spots: RefCell::new(None),
            spot_brush: Cell::new(spots::SpotBrush::default()),
            masks: RefCell::new(None),
            mask_overlay_kept: Cell::new(false),
            guides: RefCell::new(guides::GuideSession::default()),
            before: Cell::new(false),
            framing_listener: RefCell::new(None),
            profiles_listener: RefCell::new(None),
            commands: commands::registry(),
            luts: RefCell::new(lut::LutLibrary::new(catalog_path_for_luts.as_deref())),
            presets: RefCell::new(presets::PresetController::default()),
            mixer: RefCell::new(colour_mixer::MixerUi::default()),
            grading_view: Cell::new(colour_grading::GradingView::default()),
            curve_tool: tone_curve::CurveTool::default(),
        }
    }

    /// Whether two photos are being compared.
    fn comparing(&self) -> bool {
        self.candidate.borrow().is_some()
    }

    /// The photo compared with the open one.
    fn candidate(&self) -> Option<PhotoId> {
        self.candidate.borrow().clone()
    }

    /// The photo in Develop, if any.
    fn photo(&self) -> Option<PathBuf> {
        self.develop.path()
    }

    /// The stored edits of a photo in the catalog, without its history: to
    /// prefetch it under its process version. `None` when the catalog cannot
    /// be read (the photo then opens cold).
    fn stored_edits(&self, photo: &PhotoId) -> Option<EditParameters> {
        let mut catalog = self.neighbour_catalog.borrow_mut();
        if catalog.is_none() {
            *catalog = Some(EditCatalog::open(self.catalog_path.as_deref()?).ok()?);
        }
        let document = catalog.as_ref()?.load(photo).ok()?;
        document.live().to_edit_parameters().ok()
    }

    /// A photo's committed geometry, to frame its stand-in (#87); the
    /// default when it is unedited or the catalog cannot be read.
    fn stored_geometry(&self, photo: &PhotoId) -> image_domain::Geometry {
        let mut catalog = self.neighbour_catalog.borrow_mut();
        if catalog.is_none() {
            *catalog = self
                .catalog_path
                .as_deref()
                .and_then(|path| EditCatalog::open(path).ok());
        }
        catalog
            .as_ref()
            .and_then(|catalog| catalog.committed_settings(std::slice::from_ref(photo)).ok())
            .and_then(|mut settings| settings.remove(photo))
            .map(|settings| settings.adjustments.geometry)
            .unwrap_or_default()
    }

    /// Loads `path`'s develop settings and undo history from the catalog and
    /// develops it under its stored process version, preparing `around`.
    fn open_photo(&self, path: &Path, around: Surroundings) {
        self.finish_crop();
        self.finish_spots();
        self.finish_masks();
        // A target drag belongs to the photo it started on.
        self.cancel_mixer_drag();
        self.develop.begin_step();
        let offline = around.offline.clone();
        let edits = match (&self.catalog_path, &offline) {
            (Some(catalog_path), Some(photo)) => {
                EditController::open_catalogued(catalog_path, photo)
            }
            (Some(catalog_path), None) => EditController::open(catalog_path, path),
            (None, _) => EditController::unsaved("edits will not be saved: no catalog location"),
        };
        if let Some(warning) = edits.warning() {
            eprintln!("photo-workflow warning: {warning}");
        }
        let parameters = edits.edit_parameters();
        let summary = edits.summary();
        *self.edits.borrow_mut() = edits;
        let image_id = ImageId::new(self.image_id.get().get() + 1);
        self.image_id.set(image_id);
        *self.fatal_error.borrow_mut() = None;
        let Some(app) = self.app.upgrade() else {
            return;
        };
        app.set_file_label(path.display().to_string().into());
        app.set_file_name(
            path.file_name()
                .map_or_else(
                    || path.display().to_string(),
                    |name| name.to_string_lossy().into_owned(),
                )
                .into(),
        );
        app.set_metadata_label("".into());
        app.set_loading(true);
        app.set_controls_enabled(false);
        app.set_availability_status(AvailabilityStatus::Available);
        app.set_unavailable_reason("".into());
        app.set_status_label("Decoding RAW".into());
        self.set_before(&app, false);
        self.sync_ui(&app);
        match parameters {
            Ok(parameters) => {
                *self.state.borrow_mut() = AppState::with_edits(image_id, parameters);
                self.develop
                    .open_photo(path.to_path_buf(), parameters, summary, around);
                if offline.is_some() {
                    // Read-only from its offline preview: see OfflineViewState.
                    app.set_loading(false);
                    // The chip or notice over the photo says why.
                    app.set_status_label("Read-only".into());
                }
            }
            Err(error) => set_unavailable(&self.app, &self.fatal_error, error.to_string()),
        }
    }

    /// Undoes the open photo's last develop step.
    fn undo(&self) {
        self.finish_crop();
        let change = self.edits.borrow_mut().undo();
        self.apply(Ok(change));
    }

    /// Redoes the open photo's next develop step.
    fn redo(&self) {
        self.finish_crop();
        let change = self.edits.borrow_mut().redo();
        self.apply(Ok(change));
    }

    /// Resets one control to its default as one step; a crop correction
    /// resets inside the open crop tool (#170).
    fn reset_control(&self, id: &str) {
        if let Some(spec) = develop_settings::control(id)
            && self.crop_correction(id, spec.default)
        {
            self.end_crop_correction(id);
            return;
        }
        self.finish_crop();
        let change = self.edits.borrow_mut().reset(id);
        self.apply(change);
    }

    fn apply(&self, change: Result<Change, develop_settings::SettingsError>) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let change = match change {
            Ok(change) => change,
            Err(error) => {
                eprintln!("photo-workflow warning: {error}");
                app.set_status_label(error.to_string().into());
                return;
            }
        };
        self.sync_ui(&app);
        self.publish_spots();
        self.publish_masks();
        if change == Change::Committed {
            self.report_framing();
        }
        if !change.needs_render() {
            return;
        }
        // Any edit shows its result.
        self.set_before(&app, false);
        self.render(&app);
    }

    /// Renders the live edits, or the "before" look while it is shown.
    fn render(&self, app: &AppWindow) {
        let (parameters, summary) = {
            let edits = self.edits.borrow();
            if self.before.get() {
                (edits.before_parameters(), "Before".to_owned())
            } else {
                (edits.edit_parameters(), edits.summary())
            }
        };
        let parameters = match parameters {
            Ok(parameters) => parameters,
            Err(error) => {
                set_unavailable(&self.app, &self.fatal_error, error.to_string());
                return;
            }
        };
        let request = output_dimensions(app)
            .and_then(|dimensions| self.state.borrow_mut().change_edits(parameters, dimensions));
        match request {
            Ok(request) => {
                if request.is_some() {
                    app.set_status_label(
                        develop::status_with_summary("Rendering", &summary).into(),
                    );
                    app.set_availability_status(AvailabilityStatus::Available);
                }
                self.develop.set_edits(parameters, summary);
            }
            Err(error) => set_unavailable(&self.app, &self.fatal_error, error.to_string()),
        }
    }

    /// \ in Develop: toggles the as-shot "before" look of the open photo
    /// (neutral settings under its own process and framing). Nothing is
    /// recorded; any edit returns to the edited look.
    fn toggle_before(&self) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        if app.global::<LibraryState>().get_active() || self.photo().is_none() {
            return;
        }
        self.finish_crop();
        self.set_before(&app, !self.before.get());
        self.render(&app);
    }

    /// Alt/Option-drag on a Sharpening slider, or View ▸ Show Sharpening
    /// Mask: shows the sharpening edge mask or detail in greys instead of
    /// the photo, or the photo again (#127); or, dragging a vignetting
    /// slider, its falloff or mask (#189). A view mode, never an edit.
    fn set_detail_preview(&self, preview: develop::ViewPreview) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        if app.global::<LibraryState>().get_active() || self.photo().is_none() {
            return;
        }
        self.develop.set_detail_preview(preview);
    }

    fn set_before(&self, app: &AppWindow, before: bool) {
        self.before.set(before);
        let sync = app.global::<SettingsSync>();
        sync.set_showing_before(before);
        sync.set_before_checked(before);
    }

    /// Reloads the open photo's settings and history from the catalog when
    /// a Library step (paste, sync, or their undo) changed it, so this
    /// editor never saves over that step.
    fn reload_edits(&self, changed: &[PhotoId]) {
        let open = self.edits.borrow().photo_id().cloned();
        let (Some(open), Some(path), Some(catalog_path)) =
            (open, self.photo(), self.catalog_path.as_deref())
        else {
            return;
        };
        if !changed.contains(&open) {
            return;
        }
        // The tool's session belongs to the replaced edits.
        self.cancel_crop();
        self.close_spots();
        self.close_masks();
        self.cancel_mixer_drag();
        let mut edits = EditController::open(catalog_path, &path);
        if let Some(warning) = edits.warning() {
            eprintln!("photo-workflow warning: {warning}");
        }
        // Decoded once per photo; the reloaded settings still need it.
        edits.set_photo_white_balance(self.edits.borrow().photo_white_balance());
        *self.edits.borrow_mut() = edits;
        self.apply(Ok(Change::Committed));
    }

    fn set_framing_listener(
        &self,
        listener: impl Fn(&PhotoId, &develop_settings::DevelopSettings, Option<Mosaic>) + 'static,
    ) {
        *self.framing_listener.borrow_mut() = Some(Box::new(listener));
    }

    fn set_profiles_listener(&self, listener: impl Fn() + 'static) {
        *self.profiles_listener.borrow_mut() = Some(Box::new(listener));
    }

    /// Tells the profiles listener that camera profile resolution moved.
    fn profiles_settled(&self) {
        if let Some(listener) = self.profiles_listener.borrow().as_ref() {
            listener();
        }
    }

    /// Tells the listener the open photo's committed settings, and its
    /// decoded mosaic to render its thumbnail from.
    fn report_framing(&self) {
        let committed = {
            let edits = self.edits.borrow();
            edits
                .photo_id()
                .cloned()
                .map(|photo| (photo, edits.document().committed().clone()))
        };
        if let (Some((photo, settings)), Some(listener)) =
            (committed, self.framing_listener.borrow().as_ref())
        {
            listener(&photo, &settings, self.develop.mosaic());
        }
    }

    fn sync_ui(&self, app: &AppWindow) {
        let edits = self.edits.borrow();
        let views = edits.controls();
        let headings = edits::panel_headings();
        let mixer_view = self.mixer.borrow().view;
        let grading_view = self.grading_view.get();
        for (index, view) in views.iter().enumerate() {
            // The Colour Mixer shows one band, or one slider of each (#249);
            // Colour Grading one range (#267).
            let (shown, short_label) = mixer_view
                .row(view.id)
                .or_else(|| grading_view.row(view.id))
                .unwrap_or((true, view.short_label));
            let row = ControlRow {
                id: view.id.into(),
                label: view.label.into(),
                short_label: short_label.into(),
                filtered: !shown,
                track: edits::slider_track(view.id).into(),
                section: view.section.to_uppercase().into(),
                heading: i32::try_from(view.heading).unwrap_or_default(),
                heading_id: headings
                    .get(view.heading)
                    .map(|heading| heading.id.as_str())
                    .unwrap_or_default()
                    .into(),
                minimum: view.minimum,
                maximum: view.maximum,
                step: view.step,
                default_value: view.default,
                value: view.value,
                display: view.display.clone().into(),
                is_default: view.is_default,
                enabled: view.enabled,
                needs_process: view
                    .needs_process
                    .and_then(|process| i32::try_from(process).ok())
                    .unwrap_or_default(),
                preview: view.preview.into(),
                disclosure: view
                    .disclosure
                    .and_then(|place| i32::try_from(place).ok())
                    .unwrap_or(-1),
                hosts_disclosure: view
                    .hosts_disclosure
                    .and_then(|place| i32::try_from(place).ok())
                    .unwrap_or(-1),
                disclosure_on_heading: view.disclosure_on_heading,
                disclosure_edited: view.disclosure_edited,
                disclosure_id: view.disclosure_id.into(),
                disclosure_text: view.disclosure_text.into(),
                disclosure_description: view.disclosure_description.into(),
                hidden: view.hidden,
                offers_update: view.offers_update,
                group_title: view.group_title.into(),
                group_description: view.group_description.into(),
                group_opens: view
                    .group_opens
                    .and_then(|place| i32::try_from(place).ok())
                    .unwrap_or(-1),
                group_opens_id: view.group_opens_id.into(),
                group_summary: view.group_summary.as_str().into(),
                group_edited: view.group_edited,
            };
            if index >= self.controls.row_count() {
                self.controls.push(row);
            } else if self.controls.row_data(index).as_ref() != Some(&row) {
                self.controls.set_row_data(index, row);
            }
        }
        sync_sections(app, &self.controls);
        let mode = edits.white_balance_mode();
        let index = WhiteBalanceMode::ALL
            .iter()
            .position(|candidate| *candidate == mode)
            .unwrap_or_default();
        app.global::<WhiteBalanceState>()
            .set_mode_index(i32::try_from(index).unwrap_or_default());
        sync_black_white(app, &edits);
        self.publish_mixer(app, &edits);
        self.publish_grading(app, &edits.document().live().adjustments);
        let style = edits.vignette_style();
        let index = image_domain::VignetteStyle::ALL
            .iter()
            .position(|candidate| *candidate == style)
            .unwrap_or_default();
        let vignette = app.global::<VignetteState>();
        vignette.set_style_index(i32::try_from(index).unwrap_or_default());
        vignette.set_summary(edits.effects_summary().into());
        lut::sync(app, &edits, &self.luts.borrow());
        let embedded = self
            .develop
            .dng_rendering()
            .and_then(|(_, embedded)| embedded);
        camera_profile::sync(
            app,
            &edits,
            self.develop.camera_model().as_deref(),
            embedded.as_deref(),
        );
        tone_curve::sync(app, &edits);
        sync_lens(app, &edits, self.develop.lens_profiles());
        sync_dynamic_range(app, &edits, self.develop.dynamic_range());
        app.set_process_version(process_number(edits.process_version()));
        info_overlay::set_process(app, edits.photo_id(), edits.process_version().number());
        app.set_latest_process(process_number(develop_settings::ProcessVersion::LATEST));
        let history = edits.document().history();
        app.set_can_undo(history.can_undo());
        app.set_can_redo(history.can_redo());
        app.set_undo_label(menu_label("Undo", edits.undo_label()).into());
        app.set_redo_label(menu_label("Redo", edits.redo_label()).into());
        let mut label = format!("History {}/{}", history.cursor(), history.len());
        if let Some(next) = edits.undo_label() {
            label.push_str(&format!(" | last: {next}"));
        }
        if let Some(warning) = edits.warning() {
            label.push_str(&format!("\n{warning}"));
        }
        app.set_history_label(label.into());
        drop(edits);
        presets::sync_state(app, self);
    }
}

/// The Lens panel's profile corrections checkbox (#92): on or off, and
/// whether the photo can use it (and why not); and what the collapsed Lens
/// heading says is changed (#204).
fn sync_lens(app: &AppWindow, edits: &EditController, profiles: Option<edits::LensProfiles>) {
    let state = app.global::<LensState>();
    let on = edits.profile_corrections();
    state.set_on(on);
    state.set_checked(on);
    state.set_summary(edits.lens_summary().into());
    let reason = edits::lens_profile_unavailable(profiles, edits.process_version());
    state.set_available(reason.is_none());
    state.set_reason(reason.unwrap_or_default().into());
}

/// The Light heading's as-shot dynamic range note (#174), shown for files
/// recording DR 200 % or 400 %.
fn sync_dynamic_range(
    app: &AppWindow,
    edits: &EditController,
    dynamic_range: Option<raw_loader::AsShotDynamicRange>,
) {
    let state = app.global::<DynamicRangeState>();
    let note = edits::dynamic_range_note(dynamic_range, edits.process_version());
    state.set_shown(note.is_some());
    state.set_applied(note.as_ref().is_some_and(|note| note.applied));
    state.set_text(
        note.as_ref()
            .map(|note| note.text.as_str())
            .unwrap_or_default()
            .into(),
    );
    state.set_description(
        note.as_ref()
            .map(|note| note.description.as_str())
            .unwrap_or_default()
            .into(),
    );
}

/// Lays the Develop panel's rows out by heading (sections B, #264): one
/// [`SectionSpan`] per heading with its own model of rows. Each section's
/// rows are updated in place, row by row, and a span is set only when its
/// heading changes, so a value change dirties its own row's line alone:
/// Slint marks every reader of a model's rows dirty when any row changes,
/// which would restart every open section's and knob's animation. New
/// spans and models are made only when the headings or their rows' count
/// change.
fn sync_sections(app: &AppWindow, controls: &VecModel<ControlRow>) {
    let rows: Vec<ControlRow> = controls.iter().collect();
    let mut runs: Vec<(usize, usize)> = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        match runs.last_mut() {
            Some((_, count)) if rows[index - 1].heading == row.heading => *count += 1,
            _ => runs.push((index, 1)),
        }
    }
    let current = app.get_sections();
    let same_layout = current.row_count() == runs.len()
        && current.iter().zip(&runs).all(|(span, &(first, count))| {
            usize::try_from(span.first) == Ok(first) && usize::try_from(span.count) == Ok(count)
        });
    let spans = current
        .as_any()
        .downcast_ref::<VecModel<SectionSpan>>()
        .filter(|_| same_layout);
    let span_of = |first: usize, count: usize, model: slint::ModelRc<ControlRow>| {
        let head = &rows[first];
        SectionSpan {
            first: i32::try_from(first).unwrap_or_default(),
            count: i32::try_from(count).unwrap_or_default(),
            heading: head.heading,
            section: head.section.clone(),
            heading_id: head.heading_id.clone(),
            head_id: head.id.clone(),
            needs_process: head.needs_process,
            offers_update: head.needs_process > 0
                && (first == 0 || rows[first - 1].needs_process == 0),
            hosts_disclosure: head.hosts_disclosure,
            disclosure_on_heading: head.disclosure_on_heading,
            disclosure_edited: head.disclosure_edited,
            disclosure_id: head.disclosure_id.clone(),
            disclosure_text: head.disclosure_text.clone(),
            disclosure_description: head.disclosure_description.clone(),
            rows: model,
        }
    };
    let Some(spans) = spans else {
        let made: Vec<SectionSpan> = runs
            .iter()
            .map(|&(first, count)| {
                let model = Rc::new(VecModel::from(rows[first..first + count].to_vec()));
                span_of(first, count, model.into())
            })
            .collect();
        app.set_sections(Rc::new(VecModel::from(made)).into());
        return;
    };
    for (place, &(first, count)) in runs.iter().enumerate() {
        let Some(old) = spans.row_data(place) else {
            continue;
        };
        if let Some(model) = old.rows.as_any().downcast_ref::<VecModel<ControlRow>>() {
            for (offset, row) in rows[first..first + count].iter().enumerate() {
                if model.row_data(offset).as_ref() != Some(row) {
                    model.set_row_data(offset, row.clone());
                }
            }
        }
        let new = span_of(first, count, old.rows.clone());
        if new != old {
            spans.set_row_data(place, new);
        }
    }
}

/// The Black & White switch and filter menu (#130): the presets, plus
/// "Custom" while the mix matches none of them.
fn sync_black_white(app: &AppWindow, edits: &EditController) {
    use develop_settings::BlackWhiteFilter;

    let state = app.global::<BlackWhiteState>();
    let on = edits.black_white_enabled();
    state.set_on(on);
    state.set_checked(on);
    let filter = edits.black_white_filter();
    let mut labels: Vec<slint::SharedString> = BlackWhiteFilter::ALL
        .iter()
        .map(|filter| filter.label().into())
        .collect();
    if filter.is_none() {
        labels.push("Custom".into());
    }
    let current = state.get_filters();
    if current.row_count() != labels.len() {
        state.set_filters(Rc::new(VecModel::from(labels)).into());
    }
    if state.get_filter_ids().row_count() != BlackWhiteFilter::ALL.len() {
        let ids: Vec<slint::SharedString> = BlackWhiteFilter::ALL
            .iter()
            .map(|filter| filter.id().into())
            .collect();
        state.set_filter_ids(Rc::new(VecModel::from(ids)).into());
    }
    let index = filter
        .and_then(|filter| BlackWhiteFilter::ALL.iter().position(|f| *f == filter))
        .unwrap_or(BlackWhiteFilter::ALL.len());
    state.set_filter_index(i32::try_from(index).unwrap_or_default());
}

/// After a Library paste, sync, undo or redo changed `changed` photos'
/// settings in the catalog: reloads the photo open in Develop and re-shows
/// the compare candidate, so neither keeps showing (or saves) stale edits.
fn settings_changed(library: &RefCell<LibraryController>, editor: &Editor, changed: &[PhotoId]) {
    editor.reload_edits(changed);
    if let Some(candidate) = editor.candidate().filter(|id| changed.contains(id)) {
        compare::bring_in(library, editor, &candidate);
    }
}

fn process_number(process: develop_settings::ProcessVersion) -> i32 {
    i32::try_from(process.number()).unwrap_or(i32::MAX)
}

fn menu_label(verb: &str, step: Option<&str>) -> String {
    match step {
        Some(step) => format!("{verb} {step}"),
        None => verb.to_owned(),
    }
}

fn install_edit_callbacks(app: &AppWindow, editor: &Rc<Editor>) {
    let handler = Rc::clone(editor);
    app.on_control_changed(move |id, value| {
        // Transform and Distortion apply in the open crop tool (#170);
        // every other control commits the crop and closes it first.
        if handler.crop_correction(&id, value) {
            return;
        }
        handler.finish_crop();
        let change = handler.edits.borrow_mut().preview(&id, value);
        handler.apply(change);
    });
    let handler = Rc::clone(editor);
    app.on_control_released(move |id| {
        if handler.end_crop_correction(&id) {
            return;
        }
        let change = handler.edits.borrow_mut().release(&id);
        handler.apply(change);
    });
    let handler = Rc::clone(editor);
    app.on_control_reset(move |id| handler.reset_control(&id));
    let handler = Rc::clone(editor);
    app.on_undo(move || handler.undo());
    let handler = Rc::clone(editor);
    app.on_redo(move || handler.redo());
    tone_curve::install(app, editor);
    commands::install(app, &editor.commands);
    commands::develop::register(&editor.commands, app, editor);
    colour_mixer::install(app, editor);
}

/// The White Balance mode menu and eyedropper (#59).
fn install_white_balance(app: &AppWindow, editor: &Rc<Editor>) {
    let state = app.global::<WhiteBalanceState>();
    let modes: Vec<slint::SharedString> = WhiteBalanceMode::ALL
        .iter()
        .map(|mode| mode.label().into())
        .collect();
    state.set_modes(Rc::new(VecModel::from(modes)).into());
    let handler = Rc::clone(editor);
    state.on_mode_selected(move |index| {
        let Some(mode) = usize::try_from(index)
            .ok()
            .and_then(|index| WhiteBalanceMode::ALL.get(index))
        else {
            return;
        };
        // Like every other control outside the crop tool's corrections, it
        // commits the crop and closes the tool first.
        handler.finish_crop();
        let change = handler.edits.borrow_mut().set_white_balance_mode(*mode);
        handler.apply(Ok(change));
    });
    let (handler, ui) = (Rc::clone(editor), app.as_weak());
    state.on_toggle_picker(move || {
        let enabled = ui.upgrade().is_some_and(|app| app.get_controls_enabled());
        let picking = !handler.develop.is_picking() && enabled && !handler.develop.is_crop_mode();
        if picking {
            handler.set_curve_targeting(false);
            if handler.mixer_targeting() {
                handler.set_mixer_target(false);
            }
        }
        handler.develop.set_picking(picking);
        if let Some(app) = ui.upgrade()
            && picking
        {
            app.set_status_label(
                "Click a neutral area to set the white balance (Esc cancels)".into(),
            );
        }
    });
    let handler = Rc::clone(editor);
    state.on_cancel_picker(move || handler.develop.set_picking(false));
    let weak = Rc::downgrade(editor);
    editor.develop.set_white_balance_listener(move |event| {
        let Some(editor) = weak.upgrade() else {
            return;
        };
        match event {
            WhiteBalanceEvent::Photo(photo) => {
                editor
                    .edits
                    .borrow_mut()
                    .set_photo_white_balance(Some(photo));
                if let Some(app) = editor.app.upgrade() {
                    editor.sync_ui(&app);
                }
            }
            WhiteBalanceEvent::Picked(Ok(values)) => {
                let change = editor
                    .edits
                    .borrow_mut()
                    .set_white_balance(values, "White Balance Picker");
                editor.apply(Ok(change));
            }
            WhiteBalanceEvent::Picked(Err(reason)) => {
                if let Some(app) = editor.app.upgrade() {
                    app.set_status_label(reason.into());
                }
            }
        }
    });
}

fn output_dimensions(app: &AppWindow) -> Result<Dimensions, state::StateError> {
    let width = app.get_requested_texture_width().max(0) as u32;
    let height = app.get_requested_texture_height().max(0) as u32;
    Dimensions::new(width, height).map_err(state::StateError::Domain)
}

fn set_unavailable(
    app_weak: &slint::Weak<AppWindow>,
    fatal_error: &RefCell<Option<String>>,
    message: String,
) {
    set_unavailable_because(app_weak, fatal_error, message, "");
}

/// The photo cannot be shown: `message` in full for the status and
/// `ui.inspect`, `reason` in a few words for the banner (#109).
fn set_unavailable_because(
    app_weak: &slint::Weak<AppWindow>,
    fatal_error: &RefCell<Option<String>>,
    message: String,
    reason: &str,
) {
    eprintln!("photo-workflow error: {message}");
    *fatal_error.borrow_mut() = Some(message.clone());
    if let Some(app) = app_weak.upgrade() {
        app.set_loading(false);
        app.set_unavailable_reason(reason.into());
        app.set_availability_status(AvailabilityStatus::Unavailable);
        app.set_controls_enabled(false);
        app.set_status_label(message.into());
    }
}

fn launch_options(
    arguments: impl Iterator<Item = std::ffi::OsString>,
) -> Result<Option<LaunchOptions>, Box<dyn Error>> {
    let mut raw_path = None;
    let mut catalog_path = None;
    let mut list_commands = false;
    let mut control_dir = None;
    let mut presets_root = None;
    let mut arguments = arguments;
    while let Some(argument) = arguments.next() {
        if argument == "-h" || argument == "--help" {
            return Ok(None);
        }
        // Older macOS passes a process serial number to Finder-launched apps.
        if argument
            .to_str()
            .is_some_and(|text| text.starts_with("-psn_"))
        {
            continue;
        }
        if argument == "--commands" {
            list_commands = true;
        } else if argument == "--control" {
            let Some(value) = arguments.next() else {
                return Err(USAGE.into());
            };
            if control_dir.replace(PathBuf::from(value)).is_some() {
                return Err(USAGE.into());
            }
        } else if let Some(value) = argument
            .to_str()
            .and_then(|text| text.strip_prefix("--control="))
        {
            if control_dir.replace(PathBuf::from(value)).is_some() {
                return Err(USAGE.into());
            }
        } else if argument == "--presets-root" {
            let Some(value) = arguments.next() else {
                return Err(USAGE.into());
            };
            if presets_root.replace(PathBuf::from(value)).is_some() {
                return Err(USAGE.into());
            }
        } else if let Some(value) = argument
            .to_str()
            .and_then(|text| text.strip_prefix("--presets-root="))
        {
            if presets_root.replace(PathBuf::from(value)).is_some() {
                return Err(USAGE.into());
            }
        } else if argument == "--catalog" {
            let Some(value) = arguments.next() else {
                return Err(USAGE.into());
            };
            if catalog_path.replace(PathBuf::from(value)).is_some() {
                return Err(USAGE.into());
            }
        } else if let Some(value) = argument
            .to_str()
            .and_then(|text| text.strip_prefix("--catalog="))
        {
            if catalog_path.replace(PathBuf::from(value)).is_some() {
                return Err(USAGE.into());
            }
        } else if argument.to_str().is_some_and(|text| text.starts_with("--"))
            || raw_path.replace(PathBuf::from(argument)).is_some()
        {
            return Err(USAGE.into());
        }
    }
    if list_commands
        && (raw_path.is_some()
            || catalog_path.is_some()
            || control_dir.is_some()
            || presets_root.is_some())
    {
        return Err(USAGE.into());
    }
    Ok(Some(LaunchOptions {
        raw_path,
        catalog_path,
        list_commands,
        control_dir,
        presets_root,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options(arguments: &[&str]) -> Result<Option<LaunchOptions>, Box<dyn Error>> {
        launch_options(arguments.iter().map(std::ffi::OsString::from))
    }

    #[test]
    fn cli_accepts_no_path_or_one_explicit_pef_or_raf_path() {
        let default = options(&[]).expect("default").expect("options");
        assert_eq!(default.raw_path, None);
        assert_eq!(default.catalog_path, None);
        assert_eq!(
            options(&["-psn_0_12345"]).expect("finder launch"),
            Some(default)
        );
        for name in [
            "photo.nef",
            "photo.pef",
            "photo.raf",
            "photo.CR2",
            "photo.dng",
        ] {
            assert_eq!(
                options(&[name]).expect("argument"),
                Some(LaunchOptions {
                    raw_path: Some(PathBuf::from(name)),
                    catalog_path: None,
                    list_commands: false,
                    control_dir: None,
                    presets_root: None,
                })
            );
        }
        assert!(options(&["one.pef", "two.pef"]).is_err());
        assert!(
            options(&["--commands"])
                .expect("commands")
                .unwrap()
                .list_commands
        );
        assert!(options(&["--commands", "photo.pef"]).is_err());
    }

    #[test]
    fn cli_accepts_a_control_directory_in_either_form() {
        for arguments in [
            &["--control", "/tmp/control", "folder"][..],
            &["folder", "--control=/tmp/control"][..],
        ] {
            let parsed = options(arguments).expect("control").expect("options");
            assert_eq!(parsed.control_dir, Some(PathBuf::from("/tmp/control")));
            assert_eq!(parsed.raw_path, Some(PathBuf::from("folder")));
        }
        assert!(options(&["--control"]).is_err());
        assert!(options(&["--control", "a", "--control", "b"]).is_err());
        assert!(options(&["--commands", "--control", "a"]).is_err());
        assert!(HELP.contains("--control DIR"));
    }

    #[test]
    fn cli_accepts_a_presets_root_in_either_form() {
        for arguments in [
            &["--presets-root", "/tmp/pwl188-root", "folder"][..],
            &["folder", "--presets-root=/tmp/pwl188-root"][..],
        ] {
            let parsed = options(arguments).expect("presets root").expect("options");
            assert_eq!(parsed.presets_root, Some(PathBuf::from("/tmp/pwl188-root")));
            assert_eq!(parsed.raw_path, Some(PathBuf::from("folder")));
        }
        assert!(options(&["--presets-root"]).is_err());
        assert!(options(&["--presets-root", "a", "--presets-root", "b"]).is_err());
        assert!(options(&["--commands", "--presets-root", "a"]).is_err());
        assert!(HELP.contains("--presets-root DIR"));
    }

    #[test]
    fn cli_accepts_a_catalog_path_in_either_form_and_position() {
        let expected = Some(LaunchOptions {
            raw_path: Some(PathBuf::from("photo.pef")),
            catalog_path: Some(PathBuf::from("/tmp/edits.sqlite3")),
            list_commands: false,
            control_dir: None,
            presets_root: None,
        });
        assert_eq!(
            options(&["--catalog", "/tmp/edits.sqlite3", "photo.pef"]).expect("before"),
            expected
        );
        assert_eq!(
            options(&["photo.pef", "--catalog=/tmp/edits.sqlite3"]).expect("after"),
            expected
        );
        let default_raw = options(&["--catalog", "c.sqlite3"])
            .expect("catalog only")
            .expect("options");
        assert_eq!(default_raw.raw_path, None);
        assert!(options(&["--catalog"]).is_err());
        assert!(options(&["--catalog", "a", "--catalog", "b"]).is_err());
        assert!(options(&["--unknown"]).is_err());
    }

    #[test]
    fn cli_help_is_a_successful_non_launching_action() {
        for argument in ["-h", "--help"] {
            assert!(options(&[argument]).expect("help").is_none());
            assert!(
                options(&["--catalog", "c", argument])
                    .expect("help")
                    .is_none()
            );
        }
        assert!(HELP.contains("camera RAW file"));
        assert!(HELP.contains("Camera not validated"));
        assert!(HELP.contains("--catalog"));
        assert!(HELP.contains("Cmd-Z"));
    }

    #[cfg(not(feature = "diagnostics-overlay"))]
    #[test]
    fn diagnostics_overlay_is_disabled_by_default() {
        const { assert!(!cfg!(feature = "diagnostics-overlay")) };
    }
}
