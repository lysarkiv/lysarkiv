//! App-wide preferences, migrated once from the current catalog's layout.

use std::cell::{Cell, RefCell};
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use develop_settings::files::{Flush, write_atomically};
use serde_json::json;
use slint::ComponentHandle;
use slint::winit_030::WinitWindowAccessor;

use crate::appearance::{self, Theme};
use crate::commands::{CommandSpec, ParamKind, ParamSpec, Registry};
use crate::{AppWindow, Appearance, Commands, PreferencesState, SettingsWindow};

pub(crate) mod native_menu;

thread_local! {
    static WINDOW: RefCell<Option<slint::Weak<SettingsWindow>>> = const { RefCell::new(None) };
    static OPEN_REQUESTS: Cell<u64> = const { Cell::new(0) };
    #[cfg(test)]
    static TEST_PATH: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
}

#[cfg(test)]
pub fn set_test_path(path: PathBuf) {
    TEST_PATH.with(|slot| *slot.borrow_mut() = Some(path));
}

pub fn path() -> Option<PathBuf> {
    #[cfg(test)]
    return TEST_PATH.with(|slot| slot.borrow().clone());
    #[cfg(not(test))]
    std::env::var_os("PHOTO_WORKFLOW_PREFERENCES")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .or_else(|| develop_settings::presets::user_data_dir().map(|dir| dir.join("preferences")))
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Preferences {
    theme: Theme,
    larger_text: bool,
    launch_import: bool,
    version: u32,
    preserved: Vec<String>,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            theme: Theme::default(),
            larger_text: false,
            launch_import: false,
            version: 1,
            preserved: Vec::new(),
        }
    }
}

impl Preferences {
    fn parse(text: &str) -> Result<Self, String> {
        let version = text
            .lines()
            .filter_map(|line| {
                let (key, value) = line.split_once('=')?;
                (key.trim() == "preferences")
                    .then(|| value.trim().parse::<u32>().unwrap_or(u32::MAX))
            })
            .max()
            .ok_or("missing preferences version header")?;
        let mut prefs = Self {
            version,
            ..Self::default()
        };
        for line in text.lines().filter(|line| !line.trim().is_empty()) {
            let Some((key, value)) = line.split_once('=') else {
                if version > 1 {
                    prefs.preserved.push(line.to_owned());
                    continue;
                }
                return Err("expected key=value".into());
            };
            if matches!(key.trim(), "appearance" | "appearance.text" | "launch") {
                prefs.preserved.retain(|line| {
                    !line
                        .split_once('=')
                        .is_some_and(|(name, _)| name.trim() == key.trim())
                });
            }
            match (key.trim(), value.trim()) {
                ("preferences", _) => {}
                ("appearance", name) => {
                    prefs.theme = Theme::from_name(name).unwrap_or_default();
                    if Theme::from_name(name).is_none() {
                        prefs.preserved.push(line.to_owned());
                    }
                }
                ("appearance.text", "normal") => prefs.larger_text = false,
                ("appearance.text", "larger") => prefs.larger_text = true,
                ("launch", "reopen") => prefs.launch_import = false,
                ("launch", "import") => prefs.launch_import = true,
                ("appearance.text", _) => {
                    prefs.larger_text = false;
                    prefs.preserved.push(line.to_owned());
                }
                ("launch", _) => {
                    prefs.launch_import = false;
                    prefs.preserved.push(line.to_owned());
                }
                _ => prefs.preserved.push(line.to_owned()),
            }
        }
        Ok(prefs)
    }

    fn migrate(text: &str) -> Result<Self, String> {
        let mut preferences = "preferences=1\n".to_owned();
        for line in text.lines().filter(|line| {
            line.split_once('=').is_some_and(|(key, _)| {
                matches!(key.trim(), "appearance" | "appearance.text" | "launch")
            })
        }) {
            preferences.push_str(line);
            preferences.push('\n');
        }
        Self::parse(&preferences)
    }

    fn write(&self, path: &Path) -> io::Result<()> {
        if self.version > 1 {
            return Err(io::Error::other(
                "Preferences were written by a newer app; update Photo Workflow Lab before changing them",
            ));
        }
        if let Some(parent) = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            std::fs::create_dir_all(parent)?;
        }
        let mut text = "preferences=1\n".to_owned();
        for (key, value) in [
            ("appearance", self.theme.name()),
            (
                "appearance.text",
                if self.larger_text { "larger" } else { "normal" },
            ),
            (
                "launch",
                if self.launch_import {
                    "import"
                } else {
                    "reopen"
                },
            ),
        ] {
            if !self.preserved.iter().any(|line| {
                line.split_once('=')
                    .is_some_and(|(name, _)| name.trim() == key)
            }) {
                text.push_str(&format!("{key}={value}\n"));
            }
        }
        for line in &self.preserved {
            text.push_str(line);
            text.push('\n');
        }
        write_atomically(path, text.as_bytes(), Flush::Durable)
    }

    fn load(path: &Path, catalog: Option<&Path>) -> Result<Self, String> {
        match std::fs::read_to_string(path) {
            Ok(text) => Self::parse(&text),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                let legacy = match catalog.map(crate::layout::Layout::path_for) {
                    Some(layout) => match std::fs::read_to_string(&layout) {
                        Ok(text) => text,
                        Err(error) if error.kind() == io::ErrorKind::NotFound => String::new(),
                        Err(error) => {
                            return Err(format!("cannot read {}: {error}", layout.display()));
                        }
                    },
                    // Introspection (`--commands`) has no catalog and must
                    // not consume the first real launch's migration.
                    None => return Ok(Self::default()),
                };
                let prefs = Self::migrate(&legacy)?;
                prefs.write(path).map_err(|error| error.to_string())?;
                Ok(prefs)
            }
            Err(error) => Err(error.to_string()),
        }
    }

    fn apply(&self, app: &AppWindow) {
        appearance::apply(app, self.theme);
        appearance::apply_text_size(app, self.larger_text);
        app.global::<PreferencesState>()
            .set_launch_import(self.launch_import);
        with_window(|window| self.apply_window(window));
    }

    fn apply_window(&self, window: &SettingsWindow) {
        window
            .global::<Appearance>()
            .set_theme(self.theme.to_slint());
        window
            .global::<Appearance>()
            .set_larger_text(self.larger_text);
        window
            .global::<PreferencesState>()
            .set_launch_import(self.launch_import);
    }
}

pub fn with_window<T>(read: impl FnOnce(&SettingsWindow) -> T) -> Option<T> {
    WINDOW.with(|slot| {
        slot.borrow()
            .as_ref()?
            .upgrade()
            .map(|window| read(&window))
    })
}

struct Controller {
    preferences: Preferences,
    path: Option<PathBuf>,
    window: Option<SettingsWindow>,
}

impl Controller {
    fn change(
        &mut self,
        app: &AppWindow,
        key: &str,
        change: impl FnOnce(&mut Preferences),
    ) -> Result<(), String> {
        let mut next = self.preferences.clone();
        change(&mut next);
        next.preserved.retain(|line| {
            !line
                .split_once('=')
                .is_some_and(|(name, _)| name.trim() == key)
        });
        let path = self
            .path
            .as_deref()
            .ok_or("No Application Support folder is available")?;
        if let Err(error) = next.write(path) {
            let message = format!("Could not save preferences in {}: {error}", path.display());
            crate::help::show_problem(app, &message);
            return Err(message);
        }
        next.apply(app);
        self.preferences = next;
        Ok(())
    }

    fn show(&mut self, app: &AppWindow) -> Result<(), String> {
        if self.window.is_none() {
            let window = SettingsWindow::new().map_err(|error| error.to_string())?;
            let weak = app.as_weak();
            window.on_run(move |id, params| {
                if let Some(app) = weak.upgrade() {
                    app.global::<Commands>().invoke_run(id, params);
                }
            });
            let weak = window.as_weak();
            window.on_dismiss(move || {
                if let Some(window) = weak.upgrade()
                    && let Err(error) = window.hide()
                {
                    eprintln!("settings: cannot close window: {error}");
                }
            });
            WINDOW.with(|slot| *slot.borrow_mut() = Some(window.as_weak()));
            self.window = Some(window);
        }
        let window = self.window.as_ref().expect("created");
        self.preferences.apply_window(window);
        window
            .global::<Appearance>()
            .set_reduce_motion(app.global::<Appearance>().get_reduce_motion());
        window.show().map_err(|error| error.to_string())?;
        window
            .window()
            .with_winit_window(|window| window.focus_window());
        window.invoke_focus_settings();
        OPEN_REQUESTS.set(OPEN_REQUESTS.get().saturating_add(1));
        Ok(())
    }
}

impl Drop for Controller {
    fn drop(&mut self) {
        if let Some(window) = &self.window
            && let Err(error) = window.hide()
        {
            eprintln!("settings: cannot close window: {error}");
        }
    }
}

pub fn install(
    app: &AppWindow,
    registry: &Registry,
    catalog: Option<&Path>,
    changed: impl Fn() + 'static,
) -> bool {
    OPEN_REQUESTS.set(0);
    let path = path();
    let migration_pending = catalog.is_some() && path.as_deref().is_none_or(|path| !path.exists());
    let loaded = path
        .as_deref()
        .ok_or_else(|| "No Application Support folder is available".to_owned())
        .and_then(|path| Preferences::load(path, catalog));
    let can_save_layout = loaded.is_ok() || !migration_pending;
    let prefs = loaded.unwrap_or_else(|error| {
        let message = format!("Could not read app preferences; using defaults: {error}");
        eprintln!("{message}");
        crate::help::show_problem(app, &message);
        if !can_save_layout {
            eprintln!("preferences: layout saving paused to preserve unmigrated preferences; restart after fixing the preferences path");
        }
        Preferences::default()
    });
    prefs.apply(app);
    changed();
    let controller = Rc::new(RefCell::new(Controller {
        preferences: prefs,
        path,
        window: None,
    }));
    let (weak, handler) = (app.as_weak(), Rc::clone(&controller));
    registry.register(
        CommandSpec::new("app.settings", "Settings…", "Open app-wide preferences.")
            .menu("Photo Workflow Lab")
            .param(ParamSpec::optional(
                "shown",
                ParamKind::Bool,
                "Show (default) or close the Settings window.",
            )),
        || true,
        move |_, params| {
            if let Some(app) = weak.upgrade() {
                if params.bool("shown") == Some(false) {
                    if let Some(window) = handler.borrow().window.as_ref() {
                        window.hide().map_err(|error| error.to_string())?;
                    }
                } else {
                    handler.borrow_mut().show(&app)?;
                }
            }
            Ok(())
        },
    );
    let (weak, handler) = (app.as_weak(), Rc::clone(&controller));
    registry.register(
        CommandSpec::new(
            "appearance.theme",
            "Theme",
            "Choose Graphite or Warm, remembered app-wide.",
        )
        .param(ParamSpec::required(
            "name",
            ParamKind::choice(&["graphite", "warm"]),
            "The theme.",
        )),
        || true,
        move |_, params| {
            if let Some(app) = weak.upgrade() {
                let theme = params
                    .text("name")
                    .and_then(Theme::from_name)
                    .unwrap_or_default();
                handler
                    .borrow_mut()
                    .change(&app, "appearance", |prefs| prefs.theme = theme)?;
                changed();
            }
            Ok(())
        },
    );
    let (weak, handler) = (app.as_weak(), Rc::clone(&controller));
    registry.register(
        CommandSpec::new(
            "appearance.larger_text",
            "Larger Text",
            "Choose larger text, remembered app-wide.",
        )
        .param(ParamSpec::optional(
            "enabled",
            ParamKind::Bool,
            "Larger; toggles when omitted.",
        )),
        || true,
        move |_, params| {
            if let Some(app) = weak.upgrade() {
                handler
                    .borrow_mut()
                    .change(&app, "appearance.text", |prefs| {
                        prefs.larger_text = params.bool("enabled").unwrap_or(!prefs.larger_text);
                    })?;
            }
            Ok(())
        },
    );
    let weak = app.as_weak();
    registry.register(
        CommandSpec::new(
            "app.at_launch",
            "At Launch",
            "Reopen the last session or show the import screen, remembered app-wide.",
        )
        .param(ParamSpec::required(
            "open",
            ParamKind::choice(&["reopen", "import"]),
            "reopen or import.",
        )),
        || true,
        move |_, params| {
            if let Some(app) = weak.upgrade() {
                controller.borrow_mut().change(&app, "launch", |prefs| {
                    prefs.launch_import = params.text("open") == Some("import")
                })?;
            }
            Ok(())
        },
    );
    native_menu::install(app);
    can_save_layout
}

pub fn inspect() -> serde_json::Value {
    with_window(|window| {
        json!({
            "visible": window.window().is_visible(),
            "open_requests": OPEN_REQUESTS.get(),
            "theme": match window.global::<Appearance>().get_theme() {
                crate::Theme::Graphite => "graphite", crate::Theme::Warm => "warm",
            },
            "larger_text": window.global::<Appearance>().get_larger_text(),
            "launch_import": window.global::<PreferencesState>().get_launch_import(),
        })
    })
    .unwrap_or_else(|| json!({ "visible": false, "open_requests": OPEN_REQUESTS.get() }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn workspace(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("pwl-preferences-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn preferences_file_round_trip() {
        let dir = workspace("round-trip");
        let path = dir.join("preferences");
        for theme in Theme::ALL {
            for larger_text in [false, true] {
                for launch_import in [false, true] {
                    let prefs = Preferences {
                        theme,
                        larger_text,
                        launch_import,
                        ..Preferences::default()
                    };
                    prefs.write(&path).unwrap();
                    assert_eq!(Preferences::load(&path, None).unwrap(), prefs);
                }
            }
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn migration_runs_once_and_another_catalog_cannot_override_it() {
        let dir = workspace("migration");
        let catalog = dir.join("one.sqlite3");
        let path = dir.join("preferences");
        let _ = std::fs::remove_file(&path);
        let legacy = crate::layout::Layout::path_for(&catalog);
        std::fs::write(
            &legacy,
            "layout=2\nappearance=warm\nappearance.text=larger\nlaunch=import\n",
        )
        .unwrap();
        let prefs = Preferences::load(&path, Some(&catalog)).unwrap();
        assert_eq!(
            prefs,
            Preferences {
                theme: Theme::Warm,
                larger_text: true,
                launch_import: true,
                ..Preferences::default()
            }
        );
        std::fs::write(&legacy, "appearance=graphite\nlaunch=reopen\n").unwrap();
        assert_eq!(Preferences::load(&path, Some(&catalog)).unwrap(), prefs);
        assert_eq!(
            Preferences::load(&path, Some(&dir.join("two.sqlite3"))).unwrap(),
            prefs
        );
        let layout = crate::layout::Layout::read(&catalog).to_text();
        assert!(!layout.contains("appearance="));
        assert!(!layout.contains("launch="));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn corrupt_preferences_are_reported_not_migrated_or_overwritten() {
        let dir = workspace("corrupt");
        let path = dir.join("preferences");
        for text in [
            "broken",
            "",
            "preferences=1\ninvalid line\n",
            "appearance=warm\n",
        ] {
            std::fs::write(&path, text).unwrap();
            assert!(Preferences::load(&path, None).is_err());
            assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn command_listing_without_a_catalog_does_not_consume_migration() {
        let dir = workspace("introspection");
        let path = dir.join("preferences");
        let _ = std::fs::remove_file(&path);
        assert_eq!(
            Preferences::load(&path, None).unwrap(),
            Preferences::default()
        );
        assert!(!path.exists());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
