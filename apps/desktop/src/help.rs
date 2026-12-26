//! The Help menu and the problem banner (#255).
//!
//! - **Lysarkiv User Guide** and **Keyboard Shortcuts** open
//!   the guide bundled offline in `Contents/Resources/Help` (HTML that
//!   `cargo xtask bundle-mac` renders from `docs/user-guide.md`) in the
//!   default browser. A build that is not a bundle opens the repository's
//!   `docs/user-guide.md` instead.
//! - The problem banner shows a failure that must not go unseen (a
//!   preset that cannot be imported) until it is dismissed or the next
//!   action works.
//!
//! Nothing is opened under the checks, or when `LYSARKIV_NO_OPEN`
//! is set (the control demo); what would have opened is recorded for
//! `ui.inspect` (`help.last_opened`).

use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use slint::ComponentHandle;

use crate::commands::{CommandSpec, Registry};
use crate::{AppWindow, HelpState, ProblemState};

/// Set, nothing is opened in a browser (the control demo).
pub const NO_OPEN: &str = "LYSARKIV_NO_OPEN";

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

/// Registers the Help menu's commands.
pub fn install(app: &AppWindow, registry: &Registry) {
    let exe = std::env::current_exe().ok();
    let page = move |page| exe.as_deref().and_then(|exe| page_path(exe, page));

    for (id, title, doc, which) in [
        (
            "help.user_guide",
            "Lysarkiv User Guide",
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
}

/// Opens `path` in the default app (a browser for the guide), unless
/// under the checks or `LYSARKIV_NO_OPEN`.
fn open(app: &AppWindow, path: &Path) -> Result<(), String> {
    app.global::<HelpState>()
        .set_last_opened(path.display().to_string().into());
    if crate::test_support::enabled()
        || std::env::var_os(NO_OPEN)
            .or_else(|| std::env::var_os("PHOTO_WORKFLOW_NO_OPEN"))
            .is_some()
    {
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

/// The available Help pages and the last one opened, for `ui.inspect`.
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
        "last_opened": text(state.get_last_opened()),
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
    fn the_bundle_has_its_help_beside_the_app() {
        let root = scratch("bundle");
        let macos = root.join("Lysarkiv.app/Contents/MacOS");
        let help = root.join("Lysarkiv.app/Contents/Resources/Help");
        std::fs::create_dir_all(&macos).unwrap();
        std::fs::create_dir_all(&help).unwrap();
        let exe = macos.join("Lysarkiv");
        std::fs::write(&exe, "").unwrap();
        std::fs::write(help.join(USER_GUIDE), "").unwrap();
        std::fs::write(help.join(SHORTCUTS), "").unwrap();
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
}
