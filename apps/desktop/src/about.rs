use std::cell::RefCell;
use std::rc::{Rc, Weak};

use photo_workflow_desktop_ui::about::{AboutWindow, Appearance as AboutAppearance};
use serde_json::{Value, json};
use slint::winit_030::WinitWindowAccessor;
use slint::{CloseRequestResponse, ComponentHandle};

use crate::commands::{CommandSpec, ParamKind, ParamSpec};
use crate::film::store::FilmCredits;
use crate::{AppWindow, Appearance, Commands, Editor};

pub(crate) mod native_menu;

const RUST_NOTICES: &str = include_str!(concat!(env!("OUT_DIR"), "/desktop-notices.txt"));
const ASSET_NOTICES: &[&str] = &[
    "Inter — SIL Open Font License 1.1",
    "Phosphor Icons — MIT",
    "SQLite (bundled engine) — public domain",
];
const EXTRA_NOTICES: &[&str] =
    &["film-model (film simulation) — based on spektrafilm by Andrea Volpato, GPL-3.0"];

thread_local! {
    static WINDOW: RefCell<Option<slint::Weak<AboutWindow>>> = const { RefCell::new(None) };
}

/// Installed film packs: added by the user, not bundled, so listed apart.
fn film_notices(packs: &[FilmCredits]) -> String {
    if packs.is_empty() {
        return String::new();
    }
    let packs = packs
        .iter()
        .map(|pack| {
            let mut lines = vec![format!("{} ({})", pack.name, pack.id)];
            lines.extend(pack.credits.iter().cloned());
            lines.extend(pack.files.iter().map(|file| format!("  {file}")));
            lines.join("\n")
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    format!("Film packs you installed\n\n{packs}\n\n")
}

fn notices(packs: &[FilmCredits]) -> String {
    let bundled = ASSET_NOTICES
        .iter()
        .chain(EXTRA_NOTICES)
        .copied()
        .collect::<Vec<_>>()
        .join("\n");
    format!(
        "Bundled assets and native code\n\n{bundled}\n\n\
         {}Rust libraries (desktop app)\n\n{RUST_NOTICES}\n\n\
         Inter licence\n\n{}\n\nPhosphor Icons licence\n\n{}",
        film_notices(packs),
        include_str!("../../../assets/fonts/inter/OFL.txt").trim(),
        include_str!("../../../assets/icons/phosphor/LICENSE").trim(),
    )
}

pub fn window() -> Option<AboutWindow> {
    WINDOW.with(|slot| slot.borrow().as_ref()?.upgrade())
}

pub(crate) fn close() -> Result<(), String> {
    if let Some(window) = window() {
        window.hide().map_err(|error| error.to_string())?;
    }
    WINDOW.with(|slot| *slot.borrow_mut() = None);
    Ok(())
}

fn show(app: &AppWindow, editor: &Weak<Editor>, page: Option<bool>) -> Result<(), String> {
    let packs = editor
        .upgrade()
        .map(|editor| editor.films.borrow().film_credits())
        .unwrap_or_default();
    if let Some(window) = window() {
        window.set_notices(notices(&packs).into());
        if let Some(page) = page {
            window.set_showing_notices(page);
        }
        window
            .window()
            .with_winit_window(|window| window.focus_window());
        return Ok(());
    }

    let window = AboutWindow::new().map_err(|error| error.to_string())?;
    window.set_version(env!("CARGO_PKG_VERSION").into());
    window.set_build(
        option_env!("PWL_BUILD_GIT_HASH")
            .filter(|hash| *hash != "unknown")
            .unwrap_or("development")
            .into(),
    );
    window.set_notices(notices(&packs).into());
    window.set_showing_notices(page.unwrap_or(false));
    let appearance = app.global::<Appearance>();
    let dialog_appearance = window.global::<AboutAppearance>();
    // About has its own compiled UI and theme enum, but uses the same palette.
    if appearance.get_theme() == crate::Theme::Warm {
        dialog_appearance.set_theme(photo_workflow_desktop_ui::about::Theme::Warm);
    }
    dialog_appearance.set_larger_text(appearance.get_larger_text());
    window.on_dismiss(|| {
        if let Err(error) = close() {
            eprintln!("close About: {error}");
        }
    });
    window.window().on_close_requested(|| {
        WINDOW.with(|slot| *slot.borrow_mut() = None);
        CloseRequestResponse::HideWindow
    });
    let weak = app.as_weak();
    window.on_app_action(move |action| {
        let Some(app) = weak.upgrade() else { return };
        if action != "app.about"
            && let Err(error) = close()
        {
            eprintln!("close About: {error}");
            return;
        }
        app.global::<Commands>().invoke_run(action, "".into());
    });
    window.show().map_err(|error| error.to_string())?;
    WINDOW.with(|slot| *slot.borrow_mut() = Some(window.as_weak()));
    Ok(())
}

pub(crate) fn install(app: &AppWindow, editor: &Rc<Editor>) {
    let registry = &editor.commands;
    let weak = app.as_weak();
    let editor = Rc::downgrade(editor);
    registry.register(
        CommandSpec::new(
            "app.about",
            "About Lysarkiv",
            "Shows version, build and credits.",
        )
        .menu("Lysarkiv")
        .param(ParamSpec::optional(
            "shown",
            ParamKind::Bool,
            "Show or close About.",
        ))
        .param(ParamSpec::optional(
            "notices",
            ParamKind::Bool,
            "Show the notices page.",
        )),
        || true,
        move |_, params| {
            if params.bool("shown") == Some(false) {
                return close();
            }
            let app = weak.upgrade().ok_or("The main window is closed")?;
            show(&app, &editor, params.bool("notices"))
        },
    );
}

pub(crate) fn inspect() -> Value {
    let Some(window) = window() else {
        return json!({ "open": false });
    };
    json!({
        "open": true,
        "showing_notices": window.get_showing_notices(),
        "logo_visible": window.get_logo_visible(),
        "version": window.get_version().as_str(),
        "build": window.get_build().as_str(),
        "runtime_notices": RUST_NOTICES.lines().count(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notices_list_installed_film_packs() {
        assert!(!notices(&[]).contains("Film packs you installed"));
        let pack = FilmCredits {
            id: "starter-1.0.0".to_owned(),
            name: "Starter films".to_owned(),
            credits: vec!["Profiles from spektrafilm.".to_owned()],
            files: vec!["profiles/a.json — Licence not confirmed; for your own use.".to_owned()],
        };
        let text = notices(&[pack]);
        assert!(text.contains("spektrafilm by Andrea Volpato, GPL-3.0"));
        assert!(text.contains(
            "Film packs you installed\n\nStarter films (starter-1.0.0)\nProfiles from spektrafilm.\n  profiles/a.json — Licence not confirmed"
        ));
    }
}
