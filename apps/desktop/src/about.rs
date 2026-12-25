use std::cell::RefCell;

use photo_workflow_desktop_ui::about::{AboutWindow, Appearance as AboutAppearance};
use serde_json::{Value, json};
use slint::winit_030::WinitWindowAccessor;
use slint::{CloseRequestResponse, ComponentHandle};

use crate::commands::{CommandSpec, ParamKind, ParamSpec, Registry};
use crate::{AppWindow, Appearance, Commands};

pub(crate) mod native_menu;

const RUST_NOTICES: &str = include_str!(concat!(env!("OUT_DIR"), "/desktop-notices.txt"));
const ASSET_NOTICES: &[&str] = &[
    "Inter — SIL Open Font License 1.1",
    "Phosphor Icons — MIT",
    "SQLite (bundled engine) — public domain",
];
const EXTRA_NOTICES: &[&str] = &[];

thread_local! {
    static WINDOW: RefCell<Option<slint::Weak<AboutWindow>>> = const { RefCell::new(None) };
}

fn notices() -> String {
    let bundled = ASSET_NOTICES
        .iter()
        .chain(EXTRA_NOTICES)
        .copied()
        .collect::<Vec<_>>()
        .join("\n");
    format!(
        "Bundled assets and native code\n\n{bundled}\n\n\
         Rust libraries (desktop app)\n\n{RUST_NOTICES}\n\n\
         Inter licence\n\n{}\n\nPhosphor Icons licence\n\n{}",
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

fn show(app: &AppWindow, page: Option<bool>) -> Result<(), String> {
    if let Some(window) = window() {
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
    window.set_notices(notices().into());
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

pub(crate) fn install(app: &AppWindow, registry: &Registry) {
    let weak = app.as_weak();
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
            show(&app, params.bool("notices"))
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
