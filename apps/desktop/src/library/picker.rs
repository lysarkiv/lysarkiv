//! The native pickers: a folder of photos, Import's source and destination
//! (#305), the export destination, a LUT to import (#81), a Lightroom
//! catalog and its moved folders (#185), and a preset to import or the
//! folder to export one to (#188).

use std::path::{Path, PathBuf};
use std::{cell::RefCell, future::Future, rc::Rc, task::Poll};

const NEW_ARCHIVE_NAME: &str = "Untitled.lysarkiv";

/// Asks the user for a folder of photos to open with the platform's own
/// dialog. `Ok(None)` means the user cancelled. Must be called on the UI
/// (main) thread. No picker spins a nested event loop.
pub async fn pick_folder() -> Result<Option<PathBuf>, String> {
    choose(
        "Open",
        "Choose a folder of photos.",
        Choose::Folder { can_create: false },
        None,
    )
    .await
}

pub async fn pick_catalog(start: Option<&Path>) -> Result<Option<PathBuf>, String> {
    choose("Open", "Choose a Lysarkiv archive.", Choose::Archive, start).await
}

pub async fn pick_new_catalog(start: Option<&Path>) -> Result<Option<PathBuf>, String> {
    choose(
        "Create",
        "Create a new Lysarkiv archive.",
        Choose::SaveArchive,
        start,
    )
    .await
}

/// Asks the user for a folder (or card) to import photos from (#305).
pub async fn pick_import_folder(start: Option<&Path>) -> Result<Option<PathBuf>, String> {
    choose(
        "Choose",
        "Choose a folder or memory card to import from.",
        Choose::Folder { can_create: false },
        start,
    )
    .await
}

/// Asks the user where Import's Copy puts the copies (#305), starting in
/// `start`. New folders can be created in the dialog.
pub async fn pick_import_destination(start: Option<&Path>) -> Result<Option<PathBuf>, String> {
    choose(
        "Choose",
        "Choose where to copy the photos.",
        Choose::Folder { can_create: true },
        start,
    )
    .await
}

/// Asks the user for the folder that now holds missing photos (#227 step
/// 4): Find Missing Folder… and Locate…. The catalog is only changed after
/// the plan is confirmed.
pub async fn pick_relink_folder(
    name: &str,
    start: Option<&Path>,
) -> Result<Option<PathBuf>, String> {
    choose(
        "Choose",
        &format!("Find the folder that now holds “{name}”."),
        Choose::Folder { can_create: false },
        start,
    )
    .await
}

/// Asks the user where exported JPEGs go, starting in `start` when given.
/// New folders can be created in the dialog.
pub async fn pick_export_folder(start: Option<&Path>) -> Result<Option<PathBuf>, String> {
    choose(
        "Choose",
        "Choose where to save the exported JPEGs.",
        Choose::Folder { can_create: true },
        start,
    )
    .await
}

/// Asks the user for a `.cube` 3D LUT to import (#81). Any file can be
/// chosen; the import checks it and says what is wrong.
pub async fn pick_lut_file() -> Result<Option<PathBuf>, String> {
    choose(
        "Import",
        "Choose a .cube LUT to import.",
        Choose::File,
        None,
    )
    .await
}

pub(crate) async fn pick_film_file(pack: bool) -> Result<Option<PathBuf>, String> {
    choose(
        "Add",
        if pack {
            "Choose a film pack ZIP."
        } else {
            "Choose a film profile (.json) or spectral table (.npy)."
        },
        Choose::File,
        None,
    )
    .await
}

/// Asks the user for `.cube` LUTs to import into the LUTs panel (#368):
/// a file, or (with `folder`) a folder of them.
pub async fn pick_luts(folder: bool) -> Result<Option<PathBuf>, String> {
    if folder {
        choose(
            "Import",
            "Choose a folder of .cube LUTs. Its folders become LUT folders.",
            Choose::Folder { can_create: false },
            None,
        )
        .await
    } else {
        choose(
            "Import",
            "Choose a .cube LUT to import.",
            Choose::File,
            None,
        )
        .await
    }
}

/// Asks the user for camera profiles to import into the app's profile
/// store (#368): a `.dcp` file, or (with `folder`) a folder of them.
pub async fn pick_profiles(folder: bool) -> Result<Option<PathBuf>, String> {
    if folder {
        choose(
            "Import",
            "Choose a folder of .dcp camera profiles.",
            Choose::Folder { can_create: false },
            None,
        )
        .await
    } else {
        choose(
            "Import",
            "Choose a .dcp camera profile to import.",
            Choose::File,
            None,
        )
        .await
    }
}

/// Asks the user for a folder to import Lightroom or Camera Raw profiles,
/// presets and curves from, such as a backup (#368).
pub async fn pick_migrate_folder() -> Result<Option<PathBuf>, String> {
    choose(
        "Review",
        "Choose a folder of Lightroom or Camera Raw profiles, presets and curves. You'll review the import first.",
        Choose::Folder { can_create: false },
        None,
    )
    .await
}

/// Asks the user for a Lightroom Classic catalog (`.lrcat`) to import
/// from (#185). It is only read.
pub async fn pick_lightroom_catalog() -> Result<Option<PathBuf>, String> {
    choose(
        "Choose",
        "Choose a Lightroom Classic catalog. It is only read.",
        Choose::File,
        None,
    )
    .await
}

/// Asks the user for the folder a Lightroom root folder `name` moved to,
/// starting in `start` when given.
pub async fn pick_replacement_root(
    name: &str,
    start: Option<&Path>,
) -> Result<Option<PathBuf>, String> {
    choose(
        "Choose",
        &format!("Find the folder that now holds Lightroom's “{name}”."),
        Choose::Folder { can_create: false },
        start,
    )
    .await
}

/// Asks the user for presets to import (#175, #255): Lysarkiv's own, or
/// Lightroom or Camera Raw develop presets; a file, or a folder of them.
pub async fn pick_presets() -> Result<Option<PathBuf>, String> {
    choose(
        "Review",
        "Choose a preset file or a folder of presets. You'll review the import first.",
        Choose::FileOrFolder,
        None,
    )
    .await
}

/// Asks the user for the folder a preset is exported to (#188).
pub async fn pick_preset_export_folder() -> Result<Option<PathBuf>, String> {
    choose(
        "Export",
        "Choose where to save the preset.",
        Choose::Folder { can_create: true },
        None,
    )
    .await
}

/// What a picker chooses.
#[derive(Clone, Copy)]
enum Choose {
    Folder { can_create: bool },
    File,
    FileOrFolder,
    Archive,
    SaveArchive,
}

async fn choose(
    prompt: &str,
    message: &str,
    what: Choose,
    start: Option<&Path>,
) -> Result<Option<PathBuf>, String> {
    let Some(_active) = ActivePanel::acquire() else {
        return Ok(None);
    };
    let parent = parent()?;
    if crate::test_support::enabled() {
        let (result, complete) = completion();
        crate::test_support::picker::show(
            crate::test_support::picker::Request {
                prompt: prompt.to_owned(),
                message: message.to_owned(),
                directories: matches!(
                    what,
                    Choose::Folder { .. } | Choose::FileOrFolder | Choose::Archive
                ),
                files: !matches!(what, Choose::Folder { .. }),
                create_directories: matches!(
                    what,
                    Choose::Folder { can_create: true } | Choose::SaveArchive
                ),
                start: start.map(Path::to_path_buf),
                save_name: matches!(what, Choose::SaveArchive).then(|| NEW_ARCHIVE_NAME.into()),
            },
            complete,
        );
        return result.await;
    }
    native_choose(&parent, prompt, message, what, start).await
}

thread_local! {
    static PARENT: RefCell<Option<slint::Weak<crate::AppWindow>>> = const { RefCell::new(None) };
}

/// Makes `app`, the Library and Develop window, the window every panel is
/// a sheet on: never Settings or whichever window happens to be main, as
/// the result always applies to the grid.
pub fn set_parent(app: &crate::AppWindow) {
    use slint::ComponentHandle;
    PARENT.with(|parent| *parent.borrow_mut() = Some(app.as_weak()));
}

pub(crate) fn parent() -> Result<crate::AppWindow, String> {
    PARENT
        .with(|parent| parent.borrow().as_ref().and_then(slint::Weak::upgrade))
        .ok_or_else(|| "the picker has no app window".to_owned())
}

#[cfg(target_os = "macos")]
async fn native_choose(
    app: &crate::AppWindow,
    prompt: &str,
    message: &str,
    what: Choose,
    start: Option<&Path>,
) -> Result<Option<PathBuf>, String> {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSModalResponseCancel, NSModalResponseOK, NSOpenPanel};
    use objc2_foundation::{NSArray, NSString, NSURL};

    let main_thread = MainThreadMarker::new().ok_or("the picker must run on the main thread")?;
    let parent = ns_window(app).ok_or("the picker could not find the app's window")?;
    // A sheet on a minimised window, or one behind Settings, would be out
    // of sight; runModal showed its panel in front.
    if parent.isMiniaturized() {
        parent.deminiaturize(None);
    }
    parent.makeKeyAndOrderFront(None);
    let panel = if matches!(what, Choose::SaveArchive) {
        let panel = objc2_app_kit::NSSavePanel::savePanel(main_thread);
        panel.setNameFieldStringValue(&NSString::from_str(NEW_ARCHIVE_NAME));
        panel.setCanSelectHiddenExtension(false);
        panel.setExtensionHidden(false);
        panel
    } else {
        let panel = NSOpenPanel::openPanel(main_thread);
        panel.setCanChooseDirectories(
            matches!(what, Choose::Folder { .. } | Choose::FileOrFolder)
                || matches!(what, Choose::Archive) && !crate::launch::running_from_app_bundle(),
        );
        panel.setCanChooseFiles(!matches!(what, Choose::Folder { .. }));
        panel.setAllowsMultipleSelection(false);
        objc2::rc::Retained::into_super(panel)
    };
    if matches!(what, Choose::Archive | Choose::SaveArchive) {
        // Filter by extension even when running a binary with no registered UTI.
        let extension = NSString::from_str(crate::catalogs::bundle::EXTENSION);
        #[allow(deprecated)]
        panel.setAllowedFileTypes(Some(&NSArray::from_slice(&[&*extension])));
        panel.setTreatsFilePackagesAsDirectories(false);
    }
    panel.setCanCreateDirectories(matches!(
        what,
        Choose::Folder { can_create: true } | Choose::SaveArchive
    ));
    panel.setPrompt(Some(&NSString::from_str(prompt)));
    panel.setMessage(Some(&NSString::from_str(message)));
    if let Some(start) = start.and_then(Path::to_str) {
        let url = NSURL::fileURLWithPath_isDirectory(&NSString::from_str(start), true);
        panel.setDirectoryURL(Some(&url));
    }
    let (result, complete) = completion();
    let chosen_panel = panel.clone();
    let handler = block2::RcBlock::new(move |response| {
        let value = if response == NSModalResponseOK {
            chosen_panel
                .URL()
                .and_then(|url| url.path())
                .map(|path| Some(PathBuf::from(path.to_string())))
                .ok_or_else(|| "the picker returned no file path".to_owned())
        } else if response == NSModalResponseCancel {
            Ok(None)
        } else {
            Err("the picker could not be displayed".to_owned())
        };
        complete(value);
    });
    panel.beginSheetModalForWindow_completionHandler(&parent, &handler);
    result.await
}

/// The `NSWindow` behind the app window's winit window.
#[cfg(target_os = "macos")]
pub(crate) fn ns_window(
    app: &crate::AppWindow,
) -> Option<objc2::rc::Retained<objc2_app_kit::NSWindow>> {
    use slint::ComponentHandle;
    use slint::winit_030::WinitWindowAccessor;
    use slint::winit_030::winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    app.window()
        .with_winit_window(|winit_window| {
            let handle = winit_window.window_handle().ok()?;
            let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
                return None;
            };
            // SAFETY: winit's AppKit handle points at the window's content
            // `NSView`, which lives as long as the winit window borrowed
            // here; this runs on the main thread.
            let view: &objc2_app_kit::NSView = unsafe { handle.ns_view.cast().as_ref() };
            view.window()
        })
        .flatten()
}

#[cfg(not(target_os = "macos"))]
async fn native_choose(
    _app: &crate::AppWindow,
    _prompt: &str,
    _message: &str,
    what: Choose,
    _start: Option<&Path>,
) -> Result<Option<PathBuf>, String> {
    Err(match what {
        Choose::Folder { .. } => {
            "no native folder picker on this platform yet: pass a folder on the command line"
        }
        Choose::File | Choose::FileOrFolder | Choose::Archive | Choose::SaveArchive => {
            "no native file picker on this platform yet: pass a path to the command"
        }
    }
    .into())
}

thread_local! {
    static ACTIVE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

struct ActivePanel;

impl ActivePanel {
    fn acquire() -> Option<Self> {
        ACTIVE.with(|active| (!active.replace(true)).then_some(Self))
    }
}

impl Drop for ActivePanel {
    fn drop(&mut self) {
        ACTIVE.with(|active| active.set(false));
    }
}

/// Bridges the native completion block to a UI-thread future. Waking only
/// schedules the continuation; no app code runs inside the AppKit block.
fn completion<T>() -> (impl Future<Output = T>, impl Fn(T)) {
    let state = Rc::new(RefCell::new((None, None::<std::task::Waker>)));
    let pending = Rc::clone(&state);
    let future = std::future::poll_fn(move |cx| {
        let mut state = pending.borrow_mut();
        if let Some(value) = state.0.take() {
            Poll::Ready(value)
        } else {
            state.1 = Some(cx.waker().clone());
            Poll::Pending
        }
    });
    (future, move |value| {
        let wake = {
            let mut state = state.borrow_mut();
            state.0 = Some(value);
            state.1.take()
        };
        if let Some(wake) = wake {
            wake.wake();
        }
    })
}

/// Keeps path-supplied commands synchronous. Only a pending native panel
/// moves its continuation onto Slint's executor.
pub(crate) fn run(
    app: &crate::AppWindow,
    future: impl Future<Output = Result<(), String>> + 'static,
) -> Result<(), String> {
    use slint::ComponentHandle;
    let mut future = Box::pin(future);
    let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
    if let Poll::Ready(result) = future.as_mut().poll(&mut cx) {
        return result;
    }
    let app = app.as_weak();
    slint::spawn_local(async move {
        if let Err(error) = future.await {
            eprintln!("picker: {error}");
            if let Some(app) = app.upgrade() {
                app.set_status_label(error.into());
            }
        }
    })
    .map_err(|error| error.to_string())?;
    Ok(())
}
