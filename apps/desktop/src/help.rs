//! The Help menu and the problem banner (#255).
//!
//! - **Photo Workflow Lab User Guide** and **Keyboard Shortcuts** open
//!   the guide bundled offline in `Contents/Resources/Help` (HTML that
//!   `cargo xtask bundle-mac` renders from `docs/user-guide.md`) in the
//!   default browser. A build that is not a bundle opens the repository's
//!   `docs/user-guide.md` instead.
//! - **Command Line Tool…** shows where the bundled `pwl` is
//!   (`Contents/MacOS/pwl`, next to the app's executable), how to use it,
//!   and Install: a symbolic link `~/.local/bin/pwl` to it. Install never
//!   asks for an administrator password, replaces only a link, and never
//!   a file someone put there.
//! - The problem banner shows a failure that must not go unseen (a
//!   preset that cannot be imported) until it is dismissed or the next
//!   action works.
//!
//! Nothing is opened under the checks, or when `PHOTO_WORKFLOW_NO_OPEN`
//! is set (the control demo); what would have opened is recorded for
//! `ui.inspect` (`help.last_opened`).

use std::cell::RefCell;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use serde_json::{Value, json};
use slint::ComponentHandle;

use crate::commands::{CommandSpec, ParamKind, ParamSpec, Registry};
use crate::{AppWindow, HelpState, ProblemState};

/// Set, nothing is opened in a browser (the control demo).
pub const NO_OPEN: &str = "PHOTO_WORKFLOW_NO_OPEN";

/// The bundle's help folder, beside `Contents/MacOS`.
const HELP_DIR: &str = "Help";
const USER_GUIDE: &str = "user-guide.html";
const SHORTCUTS: &str = "keyboard-shortcuts.html";

/// The repository's guide, for builds that are not a bundle.
const SOURCE_GUIDE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/user-guide.md");

/// Shows `message` in the problem banner.
pub fn show_problem(app: &AppWindow, message: &str) {
    app.global::<ProblemState>().set_message(message.into());
}

/// Puts the problem banner away.
pub fn clear_problem(app: &AppWindow) {
    app.global::<ProblemState>().set_message("".into());
}

/// A page of the guide.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    UserGuide,
    Shortcuts,
}

/// Where `page` is for an app whose executable is `exe`: the bundle's
/// HTML, else the repository's Markdown (the whole guide, for either).
pub fn page_path(exe: &Path, page: Page) -> Option<PathBuf> {
    let name = match page {
        Page::UserGuide => USER_GUIDE,
        Page::Shortcuts => SHORTCUTS,
    };
    let bundled = exe
        .parent()
        .and_then(Path::parent)
        .map(|contents| contents.join("Resources").join(HELP_DIR).join(name));
    bundled.filter(|path| path.is_file()).or_else(|| {
        let source = PathBuf::from(SOURCE_GUIDE);
        source
            .is_file()
            .then(|| source.canonicalize().unwrap_or(source))
    })
}

/// The `pwl` beside the app's executable (`Contents/MacOS/pwl` in the
/// bundle, `target/<profile>/pwl` in a build of the workspace).
pub fn pwl_path(exe: &Path) -> Option<PathBuf> {
    let pwl = exe.parent()?.join("pwl");
    pwl.is_file().then_some(pwl)
}

/// Why a link to `pwl` would not last, when the app runs from somewhere
/// that goes away: a copy macOS made of an app opened straight from its
/// download (App Translocation, under `/private/var/folders`), or a disk
/// image or another disk under `/Volumes` that is ejected.
pub fn temporary_location(pwl: &Path) -> Option<String> {
    const MOVE: &str =
        "Move Photo Workflow Lab to Applications and open it from there, then Install.";
    if pwl
        .components()
        .any(|part| part.as_os_str() == "AppTranslocation")
    {
        return Some(format!(
            "Photo Workflow Lab is running from a temporary copy macOS made, so a link \
             to its pwl would break when the app quits. {MOVE}"
        ));
    }
    if pwl.starts_with("/Volumes") {
        return Some(format!(
            "Photo Workflow Lab is running from a disk image or another disk (/Volumes), \
             so a link to its pwl would break when that is ejected. {MOVE}"
        ));
    }
    None
}

/// `~/.local/bin`, where Install links pwl.
pub fn default_link_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|home| !home.is_empty())
        .map(|home| PathBuf::from(home).join(".local").join("bin"))
}

/// `path` with the home folder as `~`.
pub(crate) fn tilde(path: &Path) -> String {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    match home
        .as_deref()
        .and_then(|home| path.strip_prefix(home).ok())
    {
        Some(rest) if rest.as_os_str().is_empty() => "~".to_owned(),
        Some(rest) => format!("~/{}", rest.display()),
        None => path.display().to_string(),
    }
}

/// What is at `dir/pwl` now.
#[derive(Debug, PartialEq, Eq)]
pub enum Link {
    Missing,
    /// A link to this pwl.
    Installed,
    /// A link to another file (an older app, say).
    Other(PathBuf),
    /// A file or folder that is not a link: never replaced.
    Unlinked,
}

pub fn link_state(pwl: &Path, dir: &Path) -> Link {
    let link = dir.join("pwl");
    match std::fs::symlink_metadata(&link) {
        Err(_) => Link::Missing,
        Ok(meta) if !meta.file_type().is_symlink() => Link::Unlinked,
        Ok(_) => match std::fs::read_link(&link) {
            Ok(target) if target == pwl => Link::Installed,
            Ok(target) => Link::Other(target),
            Err(_) => Link::Other(PathBuf::new()),
        },
    }
}

/// Links `dir/pwl` to `pwl`, making `dir` when it is missing and
/// replacing a link (never a file). Says what it did.
pub fn install_link(pwl: &Path, dir: &Path) -> Result<String, String> {
    if let Some(reason) = temporary_location(pwl) {
        return Err(reason);
    }
    let link = dir.join("pwl");
    match link_state(pwl, dir) {
        Link::Installed => {
            return Ok(format!(
                "Installed: {} links to this app's pwl.",
                tilde(&link)
            ));
        }
        Link::Unlinked => {
            return Err(format!(
                "{} is a file, not a link; PWL leaves it alone. Move it away and Install \
                 again, or run pwl from the path above.",
                tilde(&link)
            ));
        }
        Link::Other(_) => std::fs::remove_file(&link)
            .map_err(|error| format!("cannot replace {}: {error}", tilde(&link)))?,
        Link::Missing => {}
    }
    std::fs::create_dir_all(dir).map_err(|error| format!("cannot make {}: {error}", tilde(dir)))?;
    make_link(pwl, &link).map_err(|error| match error.kind() {
        ErrorKind::PermissionDenied => format!("{} cannot be written: {error}", tilde(dir)),
        _ => format!("cannot link {}: {error}", tilde(&link)),
    })?;
    Ok(format!(
        "Installed: {} links to this app's pwl.",
        tilde(&link)
    ))
}

#[cfg(unix)]
fn make_link(target: &Path, link: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

#[cfg(not(unix))]
fn make_link(_target: &Path, _link: &Path) -> std::io::Result<()> {
    Err(std::io::Error::new(
        ErrorKind::Unsupported,
        "links are made on macOS and Linux only",
    ))
}

/// How to put `dir` on PATH, when `path` (a PATH value) lacks it.
pub fn path_note(dir: &Path, path: Option<&std::ffi::OsStr>) -> String {
    let on_path = path.is_some_and(|path| std::env::split_paths(path).any(|entry| entry == dir));
    if on_path {
        return String::new();
    }
    let shown = match tilde(dir).strip_prefix("~/") {
        Some(rest) => format!("$HOME/{rest}"),
        None => dir.display().to_string(),
    };
    format!(
        "If Terminal says “command not found: pwl”, {} is not on its PATH. Add it once:\n\
         echo 'export PATH=\"{shown}:$PATH\"' >> ~/.zprofile",
        tilde(dir)
    )
}

/// The folder the dialog links pwl into.
struct Help {
    link_dir: Option<PathBuf>,
}

/// Registers the Help menu's commands.
pub fn install(app: &AppWindow, registry: &Registry) {
    let help = Rc::new(RefCell::new(Help {
        link_dir: default_link_dir(),
    }));
    let exe = std::env::current_exe().ok();
    let page = {
        let exe = exe.clone();
        move |page| exe.as_deref().and_then(|exe| page_path(exe, page))
    };
    let pwl = {
        let exe = exe.clone();
        move || exe.as_deref().and_then(pwl_path)
    };

    for (id, title, doc, which) in [
        (
            "help.user_guide",
            "Photo Workflow Lab User Guide",
            "Opens the User Guide bundled with the app (offline) in the default browser.",
            Page::UserGuide,
        ),
        (
            "help.shortcuts",
            "Keyboard Shortcuts",
            "Opens the User Guide's keyboard shortcuts in the default browser.",
            Page::Shortcuts,
        ),
    ] {
        let weak = app.as_weak();
        let page = page.clone();
        let enabled = page.clone();
        registry.register(
            CommandSpec::new(id, title, doc),
            move || enabled(which).is_some(),
            move |_, _| {
                let Some(app) = weak.upgrade() else {
                    return Ok(());
                };
                let Some(path) = page(which) else {
                    return Err("this build has no User Guide".to_owned());
                };
                open(&app, &path)
            },
        );
    }

    {
        let weak = app.as_weak();
        let help = help.clone();
        let pwl = pwl.clone();
        registry.register(
            CommandSpec::new(
                "help.cli",
                "Command Line Tool…",
                "Shows where the bundled pwl is, how to use it, and Install (a link in \
                 ~/.local/bin).",
            )
            .param(ParamSpec::optional(
                "dir",
                ParamKind::Text,
                "The folder Install links pwl into; ~/.local/bin by default.",
            )),
            || true,
            move |_, params| {
                let Some(app) = weak.upgrade() else {
                    return Ok(());
                };
                if let Some(dir) = params.text("dir") {
                    help.borrow_mut().link_dir = Some(PathBuf::from(dir));
                }
                let state = app.global::<HelpState>();
                state.set_install_status("".into());
                state.set_install_failed(false);
                publish(&app, &help.borrow(), pwl().as_deref());
                state.set_cli_open(true);
                Ok(())
            },
        );
    }
    {
        let weak = app.as_weak();
        let help = help.clone();
        let pwl = pwl.clone();
        registry.register(
            CommandSpec::new(
                "help.cli.install",
                "Install pwl",
                "Links pwl into ~/.local/bin (or `dir`), making the folder when it is \
                 missing. Replaces a link there, never a file; never asks for an \
                 administrator password.",
            )
            .param(ParamSpec::optional(
                "dir",
                ParamKind::Text,
                "The folder to link pwl into; the dialog's by default.",
            )),
            {
                let pwl = pwl.clone();
                move || pwl().is_some()
            },
            move |_, params| {
                let Some(app) = weak.upgrade() else {
                    return Ok(());
                };
                if let Some(dir) = params.text("dir") {
                    help.borrow_mut().link_dir = Some(PathBuf::from(dir));
                }
                let pwl = pwl();
                let help = help.borrow();
                let result = match (&pwl, &help.link_dir) {
                    (None, _) => Err("this build has no pwl next to the app".to_owned()),
                    (_, None) => Err("there is no home folder to install into".to_owned()),
                    (Some(pwl), Some(dir)) => install_link(pwl, dir),
                };
                publish(&app, &help, pwl.as_deref());
                let state = app.global::<HelpState>();
                match result {
                    Ok(done) => {
                        state.set_install_status(done.into());
                        state.set_install_failed(false);
                        Ok(())
                    }
                    Err(error) => {
                        state.set_install_status(format!("Not installed: {error}").into());
                        state.set_install_failed(true);
                        Err(error)
                    }
                }
            },
        );
    }
    let weak = app.as_weak();
    registry.register(
        CommandSpec::new(
            "help.cli.close",
            "Close Command Line Tool",
            "Puts the Command Line Tool dialog away.",
        ),
        || true,
        move |_, _| {
            if let Some(app) = weak.upgrade() {
                let state = app.global::<HelpState>();
                let was_open = state.get_cli_open();
                state.set_cli_open(false);
                // The dialog's FocusScope is gone: the grid or the stage
                // takes the keyboard again.
                if was_open {
                    app.invoke_focus_current();
                }
            }
            Ok(())
        },
    );
}

/// Fills in the dialog: pwl, the link and what is there now.
fn publish(app: &AppWindow, help: &Help, pwl: Option<&Path>) {
    let state = app.global::<HelpState>();
    state.set_pwl_path(
        pwl.map(|pwl| pwl.display().to_string())
            .unwrap_or_default()
            .into(),
    );
    // A link to an app that is about to go away is refused up front.
    let temporary = pwl.and_then(temporary_location);
    state.set_can_install(pwl.is_some() && temporary.is_none());
    if let Some(reason) = &temporary {
        state.set_install_status(reason.as_str().into());
        state.set_install_failed(true);
    }
    let Some(dir) = &help.link_dir else {
        state.set_link_path("~/.local/bin/pwl".into());
        state.set_path_note("".into());
        return;
    };
    state.set_link_path(tilde(&dir.join("pwl")).into());
    // The button names ~/.local/bin; another folder (a script's) is in
    // the text above it.
    let label = if Some(dir) == default_link_dir().as_ref() {
        format!("Install in {}", tilde(dir))
    } else {
        "Install Link".to_owned()
    };
    state.set_install_label(label.into());
    state.set_path_note(path_note(dir, std::env::var_os("PATH").as_deref()).into());
    // What is there already, until Install says what it did.
    if let Some(pwl) = pwl.filter(|_| temporary.is_none()) {
        let link = tilde(&dir.join("pwl"));
        let now = match link_state(pwl, dir) {
            Link::Missing => String::new(),
            Link::Installed => format!("Installed: {link} links to this app's pwl."),
            Link::Other(target) => format!(
                "{link} links to {}; Install points it at this app's pwl.",
                target.display()
            ),
            Link::Unlinked => format!("{link} is a file, not a link; Install leaves it alone."),
        };
        if state.get_install_status().is_empty() || !now.is_empty() && !state.get_install_failed() {
            state.set_install_status(now.into());
        }
    }
}

/// Opens `path` in the default app (a browser for the guide), unless
/// under the checks or `PHOTO_WORKFLOW_NO_OPEN`.
fn open(app: &AppWindow, path: &Path) -> Result<(), String> {
    app.global::<HelpState>()
        .set_last_opened(path.display().to_string().into());
    if cfg!(any(test, feature = "test-support")) || std::env::var_os(NO_OPEN).is_some() {
        return Ok(());
    }
    let opener = if cfg!(target_os = "macos") {
        "/usr/bin/open"
    } else {
        "xdg-open"
    };
    std::process::Command::new(opener)
        .arg(path)
        .spawn()
        .map(|_| ())
        .map_err(|error| format!("cannot open {}: {error}", path.display()))
}

/// The Help menu for `ui.inspect`: the pages it opens, pwl, the dialog
/// and the last page opened.
pub fn inspect(app: &AppWindow) -> Value {
    let exe = std::env::current_exe().ok();
    let page = |which| {
        exe.as_deref()
            .and_then(|exe| page_path(exe, which))
            .map(|path| path.display().to_string())
    };
    let state = app.global::<HelpState>();
    let text = |value: slint::SharedString| (!value.is_empty()).then(|| value.to_string());
    json!({
        "user_guide": page(Page::UserGuide),
        "shortcuts": page(Page::Shortcuts),
        "pwl": exe.as_deref().and_then(pwl_path).map(|path| path.display().to_string()),
        "last_opened": text(state.get_last_opened()),
        "cli": {
            "open": state.get_cli_open(),
            "pwl": text(state.get_pwl_path()),
            "link": text(state.get_link_path()),
            "install_label": state.get_install_label().to_string(),
            "can_install": state.get_can_install(),
            "status": text(state.get_install_status()),
            "failed": state.get_install_failed(),
            "path_note": text(state.get_path_note()),
        },
    })
}

/// The problem banner's message for `ui.inspect`, or null.
pub fn inspect_problem(app: &AppWindow) -> Value {
    let message = app.global::<ProblemState>().get_message();
    if message.is_empty() {
        Value::Null
    } else {
        Value::from(message.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("pwl-help-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn the_bundle_has_its_help_and_pwl_beside_the_app() {
        let root = scratch("bundle");
        let macos = root.join("Photo Workflow Lab.app/Contents/MacOS");
        let help = root.join("Photo Workflow Lab.app/Contents/Resources/Help");
        std::fs::create_dir_all(&macos).unwrap();
        std::fs::create_dir_all(&help).unwrap();
        let exe = macos.join("Photo Workflow Lab");
        std::fs::write(&exe, "").unwrap();
        assert_eq!(pwl_path(&exe), None);
        std::fs::write(macos.join("pwl"), "").unwrap();
        std::fs::write(help.join(USER_GUIDE), "").unwrap();
        std::fs::write(help.join(SHORTCUTS), "").unwrap();
        assert_eq!(pwl_path(&exe), Some(macos.join("pwl")));
        assert_eq!(
            page_path(&exe, Page::UserGuide),
            Some(help.join(USER_GUIDE))
        );
        assert_eq!(page_path(&exe, Page::Shortcuts), Some(help.join(SHORTCUTS)));
        // Outside a bundle, the repository's guide.
        let loose = root.join("bin/app");
        let source = page_path(&loose, Page::Shortcuts).expect("the repository's guide");
        assert!(
            source.ends_with("docs/user-guide.md"),
            "{}",
            source.display()
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn install_links_pwl_and_replaces_only_a_link() {
        let root = scratch("install");
        let pwl = root.join("App/pwl");
        let old = root.join("Old/pwl");
        std::fs::create_dir_all(pwl.parent().unwrap()).unwrap();
        std::fs::write(&pwl, "").unwrap();
        let dir = root.join("home/.local/bin");

        // The folder is made, the link points at pwl.
        assert_eq!(link_state(&pwl, &dir), Link::Missing);
        install_link(&pwl, &dir).expect("install");
        assert_eq!(std::fs::read_link(dir.join("pwl")).unwrap(), pwl);
        assert_eq!(link_state(&pwl, &dir), Link::Installed);
        // Again: nothing changes.
        install_link(&pwl, &dir).expect("again");

        // A link to another pwl is replaced.
        std::fs::remove_file(dir.join("pwl")).unwrap();
        make_link(&old, &dir.join("pwl")).unwrap();
        assert_eq!(link_state(&pwl, &dir), Link::Other(old));
        install_link(&pwl, &dir).expect("replace");
        assert_eq!(std::fs::read_link(dir.join("pwl")).unwrap(), pwl);

        // A file is never replaced.
        std::fs::remove_file(dir.join("pwl")).unwrap();
        std::fs::write(dir.join("pwl"), "mine").unwrap();
        let error = install_link(&pwl, &dir).unwrap_err();
        assert!(error.contains("not a link"), "{error}");
        assert_eq!(std::fs::read_to_string(dir.join("pwl")).unwrap(), "mine");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn install_refuses_an_app_that_runs_from_somewhere_temporary() {
        let translocated = Path::new(
            "/private/var/folders/ab/xyz/T/AppTranslocation/0A1B2C3D/d/Photo Workflow Lab.app/\
             Contents/MacOS/pwl",
        );
        let reason = temporary_location(translocated).expect("a translocated copy");
        assert!(reason.contains("temporary copy"), "{reason}");
        assert!(
            reason.contains("Move Photo Workflow Lab to Applications"),
            "{reason}"
        );

        let image =
            Path::new("/Volumes/Photo Workflow Lab/Photo Workflow Lab.app/Contents/MacOS/pwl");
        let reason = temporary_location(image).expect("a disk image");
        assert!(reason.contains("/Volumes"), "{reason}");
        assert!(
            reason.contains("Move Photo Workflow Lab to Applications"),
            "{reason}"
        );

        for lasting in [
            "/Applications/Photo Workflow Lab.app/Contents/MacOS/pwl",
            "/Users/someone/Applications/Photo Workflow Lab.app/Contents/MacOS/pwl",
            "/Users/someone/src/photo-workflow-lab/target/release/pwl",
            "/VolumesExtra/pwl",
        ] {
            assert_eq!(temporary_location(Path::new(lasting)), None, "{lasting}");
        }

        // Install refuses before it writes anything.
        let root = scratch("temporary");
        let dir = root.join("bin");
        let error = install_link(image, &dir).unwrap_err();
        assert!(
            error.contains("Move Photo Workflow Lab to Applications"),
            "{error}"
        );
        assert!(!dir.exists(), "nothing is made");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn the_path_note_shows_only_when_the_folder_is_not_on_path() {
        let dir = Path::new("/opt/pwl-bin");
        let path = std::env::join_paths(["/usr/bin", "/opt/pwl-bin"]).unwrap();
        assert_eq!(path_note(dir, Some(&path)), "");
        let note = path_note(dir, Some(std::ffi::OsStr::new("/usr/bin:/bin")));
        assert!(
            note.contains("export PATH=\"/opt/pwl-bin:$PATH\""),
            "{note}"
        );
        assert!(path_note(dir, None).contains("~/.zprofile"));
    }
}
