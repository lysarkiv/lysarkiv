//! App-wide preferences, migrated once from the current catalog's layout.

use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use develop_settings::files::{Flush, write_atomically};
use serde_json::json;
use slint::{ComponentHandle, Model, SharedString, VecModel};

use crate::appearance::{self, Accent, Theme};
use crate::commands::{CommandSpec, ParamKind, ParamSpec, Registry};
use crate::develop::histogram;
use crate::develop::panel_layout::{self, PanelLayout};
use crate::film::browser::{FilmExposure, FilmSort};
use crate::info_overlay::{self, LINES};
use crate::library::metadata_browser;
use crate::{AppWindow, Appearance, Commands, FilmBrowserState, HistogramState, PreferencesState};

const HISTOGRAM_TYPE: &str = "develop.histogram_type";
const PANEL_ORDER: &str = "develop.panel.order";
const PANEL_HIDDEN: &str = "develop.panel.hidden";
const PANEL_PRESETS_HEIGHT: &str = "develop.panel.presets_height";
const FILM_HEIGHT: &str = "develop.panel.film_height";
const FILM_SORT: &str = "develop.film.sort";
const FILM_FAVOURITES: &str = "develop.film.favourites";
/// Before the exposure choice: `on` (now [`FilmExposure::Meter`]) or `off`.
/// Read once to migrate, never written.
const FILM_MATCH: &str = "develop.film.match";
const FILM_EXPOSURE: &str = "develop.film.exposure";
const FILM_DISTINCT: &str = "develop.film.distinct";
const AUTO_ADD_FOLDERS: &str = "folders.auto_add";
const METADATA_BROWSER: &str = "library.metadata";
const ADOBE_PROFILE_FOLDERS: &str = "profiles.adobe_folders";

pub mod accent_picker;

thread_local! {
    /// The window Settings shows in (#423), for [`inspect`] and
    /// [`with_settings`].
    static APP: RefCell<Option<slint::Weak<AppWindow>>> = const { RefCell::new(None) };
    static OPEN_REQUESTS: Cell<u64> = const { Cell::new(0) };
    static TEST_PATH: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
}

pub fn set_test_path(path: PathBuf) {
    TEST_PATH.with(|slot| *slot.borrow_mut() = Some(path));
}

pub fn path() -> Option<PathBuf> {
    if crate::test_support::enabled() {
        return TEST_PATH.with(|slot| slot.borrow().clone());
    }
    lysarkiv_env::var_os("LYSARKIV_PREFERENCES")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .or_else(|| develop_settings::presets::user_data_dir().map(|dir| dir.join("preferences")))
}

/// The info overlay's template keys (#317), `overlay.info1.line1` to
/// `overlay.info2.line3`, with their set and line.
fn overlay_keys() -> impl Iterator<Item = (String, usize, usize)> {
    (0..2).flat_map(|set| {
        (0..LINES).map(move |line| {
            (
                format!("overlay.info{}.line{}", set + 1, line + 1),
                set,
                line,
            )
        })
    })
}

fn known_key(key: &str) -> bool {
    matches!(
        key,
        "appearance"
            | "appearance.accent"
            | "appearance.text"
            | HISTOGRAM_TYPE
            | PANEL_ORDER
            | PANEL_HIDDEN
            | PANEL_PRESETS_HEIGHT
            | FILM_HEIGHT
            | FILM_SORT
            | FILM_FAVOURITES
            | FILM_MATCH
            | FILM_EXPOSURE
            | FILM_DISTINCT
            | AUTO_ADD_FOLDERS
            | METADATA_BROWSER
            | ADOBE_PROFILE_FOLDERS
            | "launch"
            | "overlay.show"
            | "overlay.size"
    ) || overlay_keys().any(|(name, _, _)| name == key)
}

/// A template as the file keeps it: one line, without surrounding spaces
/// (the parser trims values).
fn template_line(text: &str) -> String {
    text.replace(['\r', '\n'], " ").trim().to_owned()
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Preferences {
    theme: Theme,
    /// The accent colour (#94), apart from the theme.
    accent: Accent,
    larger_text: bool,
    launch_import: bool,
    histogram_type: histogram::Mode,
    /// Info 1's and Info 2's lines (#317).
    overlay: [[String; LINES]; 2],
    /// Whether the overlay shows briefly when the photo changes, or
    /// always.
    overlay_briefly: bool,
    /// The overlay's size (#344).
    overlay_size: info_overlay::Size,
    /// The Develop panel's section order and hidden sections (#382).
    panel: PanelLayout,
    film_height: u16,
    film_sort: FilmSort,
    film_favourites: BTreeSet<String>,
    /// How choosing a film or turning Film on sets its exposure: metered
    /// for slides (the default), matched to the photo, or left alone.
    film_exposure: FilmExposure,
    /// A film that more than one pack has shows from one pack only.
    film_distinct: bool,
    /// Opening an added folder in FOLDERS catalogues its new photos
    /// (#399); off, only Import and Sync Folder… do.
    auto_add_folders: bool,
    metadata_browser: metadata_browser::Options,
    /// Whether Adobe's camera profile folders are also read in place
    /// (#368); off, only the app's profile store is.
    adobe_profile_folders: bool,
    version: u32,
    preserved: Vec<String>,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            theme: Theme::default(),
            accent: Accent::default(),
            larger_text: false,
            launch_import: false,
            histogram_type: histogram::Mode::default(),
            overlay: info_overlay::default_templates(),
            overlay_briefly: true,
            overlay_size: info_overlay::Size::default(),
            panel: PanelLayout::default(),
            film_height: 0,
            film_sort: FilmSort::Pack,
            film_favourites: BTreeSet::new(),
            film_exposure: FilmExposure::Meter,
            film_distinct: true,
            auto_add_folders: false,
            metadata_browser: metadata_browser::Options::default(),
            adobe_profile_folders: false,
            version: 1,
            preserved: Vec::new(),
        }
    }
}

impl Preferences {
    fn with_change(&self, key: &str, change: impl FnOnce(&mut Self)) -> Self {
        let mut next = self.clone();
        change(&mut next);
        next.preserved.retain(|line| {
            !line
                .split_once('=')
                .is_some_and(|(name, _)| name.trim() == key)
        });
        next
    }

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
        let mut panel = (String::new(), String::new());
        let mut presets_height = 0;
        let mut exposure_set = false;
        let mut legacy_exposure = None;
        for line in text.lines().filter(|line| !line.trim().is_empty()) {
            let Some((key, value)) = line.split_once('=') else {
                if version > 1 {
                    prefs.preserved.push(line.to_owned());
                    continue;
                }
                return Err("expected key=value".into());
            };
            if known_key(key.trim()) {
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
                ("appearance.accent", name) => match Accent::parse(name) {
                    Ok(accent) => prefs.accent = accent,
                    Err(_) => {
                        prefs.accent = Accent::default();
                        prefs.preserved.push(line.to_owned());
                    }
                },
                ("appearance.text", "normal") => prefs.larger_text = false,
                ("appearance.text", "larger") => prefs.larger_text = true,
                ("launch", "reopen") => prefs.launch_import = false,
                ("launch", "import") => prefs.launch_import = true,
                (HISTOGRAM_TYPE, name) => match histogram::Mode::parse(name) {
                    Some(mode) => prefs.histogram_type = mode,
                    None => {
                        prefs.histogram_type = histogram::Mode::default();
                        prefs.preserved.push(line.to_owned());
                    }
                },
                ("appearance.text", _) => {
                    prefs.larger_text = false;
                    prefs.preserved.push(line.to_owned());
                }
                ("launch", _) => {
                    prefs.launch_import = false;
                    prefs.preserved.push(line.to_owned());
                }
                (PANEL_ORDER, ids) => panel.0 = ids.to_owned(),
                (PANEL_HIDDEN, ids) => panel.1 = ids.to_owned(),
                (PANEL_PRESETS_HEIGHT, height) => match height.parse::<u16>() {
                    Ok(height) => presets_height = height,
                    Err(_) => {
                        presets_height = 0;
                        prefs.preserved.push(line.to_owned());
                    }
                },
                (FILM_HEIGHT, height) => match height.parse::<u16>() {
                    Ok(height) => {
                        prefs.film_height =
                            panel_layout::normalized_list_height(height).unwrap_or_default()
                    }
                    Err(_) => {
                        prefs.film_height = 0;
                        prefs.preserved.push(line.to_owned());
                    }
                },
                (FILM_SORT, order) => match FilmSort::parse(order) {
                    Some(sort) => prefs.film_sort = sort,
                    None => {
                        prefs.film_sort = FilmSort::Pack;
                        prefs.preserved.push(line.to_owned());
                    }
                },
                (FILM_FAVOURITES, value) => match serde_json::from_str(value) {
                    Ok(favourites) => prefs.film_favourites = favourites,
                    Err(_) => {
                        prefs.film_favourites.clear();
                        prefs.preserved.push(line.to_owned());
                    }
                },
                (METADATA_BROWSER, value) => match metadata_browser::Options::parse(value) {
                    Ok(options) => prefs.metadata_browser = options,
                    Err(_) => {
                        prefs.metadata_browser = metadata_browser::Options::default();
                        prefs.preserved.push(line.to_owned());
                    }
                },
                (FILM_EXPOSURE, name) => {
                    exposure_set = true;
                    prefs.film_exposure = FilmExposure::parse(name).unwrap_or_default();
                    if FilmExposure::parse(name).is_none() {
                        prefs.preserved.push(line.to_owned());
                    }
                }
                // The switch before the choice: on was the match, which
                // the meter now replaces for slides; off leaves exposure
                // alone. Only used without the new key.
                (FILM_MATCH, "off") => legacy_exposure = Some(FilmExposure::Off),
                (FILM_MATCH, _) => legacy_exposure = Some(FilmExposure::Meter),
                (FILM_DISTINCT, "on") => prefs.film_distinct = true,
                (FILM_DISTINCT, "off") => prefs.film_distinct = false,
                (FILM_DISTINCT, _) => {
                    prefs.film_distinct = true;
                    prefs.preserved.push(line.to_owned());
                }
                (AUTO_ADD_FOLDERS, "on") => prefs.auto_add_folders = true,
                (AUTO_ADD_FOLDERS, "off") => prefs.auto_add_folders = false,
                (AUTO_ADD_FOLDERS, _) => {
                    prefs.auto_add_folders = false;
                    prefs.preserved.push(line.to_owned());
                }
                (ADOBE_PROFILE_FOLDERS, "on") => prefs.adobe_profile_folders = true,
                (ADOBE_PROFILE_FOLDERS, "off") => prefs.adobe_profile_folders = false,
                (ADOBE_PROFILE_FOLDERS, _) => {
                    prefs.adobe_profile_folders = false;
                    prefs.preserved.push(line.to_owned());
                }
                ("overlay.show", "briefly") => prefs.overlay_briefly = true,
                ("overlay.show", "always") => prefs.overlay_briefly = false,
                ("overlay.show", _) => {
                    prefs.overlay_briefly = true;
                    prefs.preserved.push(line.to_owned());
                }
                ("overlay.size", name) => match info_overlay::Size::parse(name) {
                    Some(size) => prefs.overlay_size = size,
                    None => {
                        prefs.overlay_size = info_overlay::Size::default();
                        prefs.preserved.push(line.to_owned());
                    }
                },
                (key, template) => match overlay_keys().find(|(name, _, _)| name == key) {
                    Some((_, set, line)) => prefs.overlay[set][line] = template.to_owned(),
                    None => prefs.preserved.push(line.to_owned()),
                },
            }
        }
        prefs.panel = PanelLayout::parse(&panel.0, &panel.1);
        prefs.panel.set_presets_height(presets_height);
        if !exposure_set && let Some(exposure) = legacy_exposure {
            prefs.film_exposure = exposure;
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
                "Preferences were written by a newer app; update Lysarkiv before changing them",
            ));
        }
        if let Some(parent) = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            std::fs::create_dir_all(parent)?;
        }
        let mut text = "preferences=1\n".to_owned();
        // Only changed templates are kept, so the defaults can improve.
        let defaults = info_overlay::default_templates();
        let templates: Vec<(String, &str)> = overlay_keys()
            .filter(|(_, set, line)| self.overlay[*set][*line] != defaults[*set][*line])
            .map(|(key, set, line)| (key, self.overlay[set][line].as_str()))
            .collect();
        let accent = self.accent.name();
        let metadata_browser = self.metadata_browser.encode();
        // The panel's layout only while it differs from the default.
        let panel = [
            (PANEL_ORDER, self.panel.order_text()),
            (PANEL_HIDDEN, self.panel.hidden_text()),
            (
                FILM_HEIGHT,
                if self.film_height == 0 {
                    String::new()
                } else {
                    self.film_height.to_string()
                },
            ),
            (FILM_FAVOURITES, json!(self.film_favourites).to_string()),
            (
                PANEL_PRESETS_HEIGHT,
                match self.panel.presets_height() {
                    0 => String::new(),
                    height => height.to_string(),
                },
            ),
        ];
        let panel: Vec<(&str, &str)> = panel
            .iter()
            .filter(|(_, ids)| !ids.is_empty())
            .map(|(key, ids)| (*key, ids.as_str()))
            .collect();
        for (key, value) in [
            ("appearance", self.theme.name()),
            ("appearance.accent", accent.as_str()),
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
            (
                "overlay.show",
                if self.overlay_briefly {
                    "briefly"
                } else {
                    "always"
                },
            ),
            ("overlay.size", self.overlay_size.name()),
            (HISTOGRAM_TYPE, self.histogram_type.name()),
            (FILM_SORT, self.film_sort.name()),
            (FILM_EXPOSURE, self.film_exposure.name()),
            (FILM_DISTINCT, if self.film_distinct { "on" } else { "off" }),
            (METADATA_BROWSER, metadata_browser.as_str()),
            (
                AUTO_ADD_FOLDERS,
                if self.auto_add_folders { "on" } else { "off" },
            ),
            (
                ADOBE_PROFILE_FOLDERS,
                if self.adobe_profile_folders {
                    "on"
                } else {
                    "off"
                },
            ),
        ]
        .into_iter()
        .chain(templates.iter().map(|(key, value)| (key.as_str(), *value)))
        .chain(panel.iter().copied())
        {
            if !self.preserved.iter().any(|line| {
                line.split_once('=')
                    .is_some_and(|(name, _)| name.trim() == key)
            }) {
                text.push_str(&format!("{key}={value}\n"));
            }
        }
        for line in self
            .preserved
            .iter()
            .filter(|line| {
                !line
                    .split_once('=')
                    .is_some_and(|(key, _)| crate::catalogs::preferences::owns(key))
            })
            .cloned()
            .chain(crate::catalogs::preferences::current_lines(path)?)
        {
            text.push_str(&line);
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
        accent_picker::shown(self.accent).show(&app.global::<Appearance>());
        appearance::apply_text_size(app, self.larger_text);
        app.global::<PreferencesState>()
            .set_launch_import(self.launch_import);
        app.global::<PreferencesState>()
            .set_auto_add_folders(self.auto_add_folders);
        camera_profiles::set_adobe_folders(self.adobe_profile_folders);
        app.global::<crate::ProfileSettingsState>()
            .set_adobe_folders(self.adobe_profile_folders);
        info_overlay::set_templates(app, &self.overlay, self.overlay_briefly);
        info_overlay::set_size(app, self.overlay_size);
        app.global::<HistogramState>()
            .set_mode(self.histogram_type.name().into());
        panel_layout::publish(app, &self.panel);
        let film = app.global::<FilmBrowserState>();
        film.set_list_height(f32::from(self.film_height));
        let favourites = self.film_favourites.iter().map(SharedString::from);
        let changed_favourites = film.get_favourites().iter().ne(favourites.clone());
        let changed_sort = film.get_sort() != self.film_sort.name();
        let changed_distinct = film.get_distinct() != self.film_distinct;
        if changed_favourites {
            film.set_favourites(Rc::new(VecModel::from_iter(favourites)).into());
        }
        if changed_sort {
            film.set_sort(self.film_sort.name().into());
        }
        film.set_distinct(self.film_distinct);
        film.set_exposure(self.film_exposure.name().into());
        if changed_favourites || changed_sort || changed_distinct {
            film.invoke_refresh();
        }
        // What Settings shows (#423).
        let state = app.global::<PreferencesState>();
        state.set_accent_name(self.accent.name().into());
        state.set_custom_accent(match self.accent {
            Accent::Custom(_) => self.accent.name().into(),
            _ => Default::default(),
        });
        state.set_accent_problem(Default::default());
        state.set_picking(accent_picker::picking());
        state.set_overlay_briefly(self.overlay_briefly);
        state.set_overlay_size(self.overlay_size.to_slint());
        state.set_info1(lines(state.get_info1(), &self.overlay[0]));
        state.set_info2(lines(state.get_info2(), &self.overlay[1]));
    }
}

/// `shown` holding `lines`. Rows change in place, so Settings keeps its
/// line fields, and their undo history, when a save trims what they hold.
fn lines(
    shown: slint::ModelRc<slint::SharedString>,
    lines: &[String],
) -> slint::ModelRc<slint::SharedString> {
    use slint::Model;
    if shown.row_count() != lines.len() {
        let lines: Vec<slint::SharedString> = lines.iter().map(|line| line.into()).collect();
        return slint::ModelRc::new(slint::VecModel::from(lines));
    }
    for (row, line) in lines.iter().enumerate() {
        if shown.row_data(row).is_none_or(|old| old != line.as_str()) {
            shown.set_row_data(row, line.into());
        }
    }
    shown
}

/// Runs `read` with the main window while Settings shows in it (#423).
pub fn with_settings<T>(read: impl FnOnce(&AppWindow) -> T) -> Option<T> {
    APP.with(|slot| slot.borrow().as_ref()?.upgrade())
        .filter(|app| app.global::<PreferencesState>().get_open())
        .map(|app| read(&app))
}

struct Controller {
    preferences: Preferences,
    path: Option<PathBuf>,
}

impl Controller {
    fn change(
        &mut self,
        app: &AppWindow,
        key: &str,
        change: impl FnOnce(&mut Preferences),
    ) -> Result<(), String> {
        let next = self.preferences.with_change(key, change);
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

    /// Shows Settings over the view, which stays as it was under it.
    fn show(&self, app: &AppWindow) {
        crate::catalogs::sync_settings(app);
        info_overlay::publish_preview(app);
        app.global::<PreferencesState>().set_open(true);
        app.invoke_focus_settings();
        // A menu that opened Settings gives focus back as it closes.
        let weak = app.as_weak();
        slint::Timer::single_shot(std::time::Duration::ZERO, move || {
            if let Some(app) = weak.upgrade()
                && app.global::<PreferencesState>().get_open()
            {
                app.invoke_focus_settings();
            }
        });
        OPEN_REQUESTS.set(OPEN_REQUESTS.get().saturating_add(1));
    }
}

/// Goes back from Settings to the view under it, as it was.
pub(crate) fn close(app: &AppWindow) {
    accent_picker::cancel(app);
    let state = app.global::<PreferencesState>();
    if state.get_open() {
        state.set_open(false);
        app.invoke_focus_current();
    }
}

/// Settings' own callbacks: its text fields, the accent picker and the
/// Info Overlay previews.
fn install_callbacks(app: &AppWindow) {
    let state = app.global::<PreferencesState>();
    let weak = app.as_weak();
    state.on_template_committed(move |info, line, template| {
        if let Some(app) = weak.upgrade() {
            let params = json!({"info": info, "line": line, "template": template.as_str()});
            app.global::<Commands>()
                .invoke_run("info_overlay.template".into(), params.to_string().into());
        }
    });
    state.on_normalize_accent(|text| {
        Accent::parse(&text).map_or_else(|_| Default::default(), |a| a.name().into())
    });
    let weak = app.as_weak();
    state.on_accent_committed(move |text| {
        let Some(app) = weak.upgrade() else {
            return;
        };
        // Checked here so Settings can say why a colour is refused.
        let state = app.global::<PreferencesState>();
        match Accent::parse(&text) {
            Ok(accent) => {
                state.set_accent_problem(Default::default());
                let params = json!({ "name": accent.name() });
                app.global::<Commands>()
                    .invoke_run("appearance.accent".into(), params.to_string().into());
            }
            Err(problem) => state.set_accent_problem(problem.into()),
        }
    });
    state.on_normalize_template(|text| template_line(&text).into());
    state.on_preview(|first, second, third, _| {
        info_overlay::preview(&[first.into(), second.into(), third.into()]).into()
    });
    state.on_preview_lines(|first, second, third, _| {
        let lines: Vec<slint::SharedString> =
            info_overlay::preview_lines(&[first.into(), second.into(), third.into()])
                .into_iter()
                .map(Into::into)
                .collect();
        slint::ModelRc::new(slint::VecModel::from(lines))
    });
    accent_picker::install(app);
}

/// The Develop panel's layout commands (#382): show or hide a section,
/// move one, and reset them, remembered app-wide.
fn register_panel_layout(
    app: &AppWindow,
    registry: &Registry,
    controller: &Rc<RefCell<Controller>>,
) {
    panel_layout::install_menu(app);
    let (weak, handler) = (app.as_weak(), Rc::clone(controller));
    app.global::<crate::PanelLayoutState>()
        .on_save_presets_height(move |height| {
            let Some(app) = weak.upgrade() else { return };
            let mut handler = handler.borrow_mut();
            if handler
                .change(&app, PANEL_PRESETS_HEIGHT, |prefs| {
                    prefs.panel.set_presets_height(height.round() as u16);
                })
                .is_err()
            {
                app.global::<crate::PanelLayoutState>()
                    .set_presets_height(f32::from(handler.preferences.panel.presets_height()));
            }
        });
    let ids: Vec<String> = panel_layout::sections()
        .into_iter()
        .map(|section| section.id)
        .collect();
    let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
    let checklist: Vec<_> = std::iter::once(panel_layout::HISTOGRAM)
        .chain(ids.iter().copied())
        .collect();
    let (weak, handler) = (app.as_weak(), Rc::clone(controller));
    registry.register(
        CommandSpec::new(
            "develop.panel.show",
            "Show Section",
            "Shows or hides a Develop panel section (the menu a right-click on a heading \
             opens; toggles without `shown`). Only the panel changes: a hidden section's \
             settings still apply. Remembered app-wide.",
        )
        .param(ParamSpec::required(
            "section",
            ParamKind::choice(&checklist),
            "The histogram, presets, a control section (light, color, lens…) or profile.",
        ))
        .param(ParamSpec::optional("shown", ParamKind::Bool, "Shown.")),
        || true,
        move |_, params| {
            let id = params.text("section").unwrap_or_default().to_owned();
            if let Some(app) = weak.upgrade() {
                let mut handler = handler.borrow_mut();
                let shown = params
                    .bool("shown")
                    .unwrap_or_else(|| !handler.preferences.panel.shown(&id));
                handler.change(&app, PANEL_HIDDEN, |prefs| {
                    prefs.panel.set_shown(&id, shown);
                })?;
            }
            Ok(())
        },
    );
    let (weak, handler) = (app.as_weak(), Rc::clone(controller));
    registry.register(
        CommandSpec::new(
            "develop.panel.move",
            "Move Section",
            "Moves a Develop panel section to place `to` among the sections shown (0 is \
             first; past the end, last), as dragging its heading's grip does. Only the panel \
             changes, not the processing order. Remembered app-wide.",
        )
        .param(ParamSpec::required(
            "section",
            ParamKind::choice(&ids),
            "Presets, a control section (light, color, lens…) or profile.",
        ))
        .param(ParamSpec::required(
            "to",
            ParamKind::Integer {
                min: 0,
                max: i64::from(u16::MAX),
            },
            "The place among the sections shown.",
        )),
        || true,
        move |_, params| {
            let id = params.text("section").unwrap_or_default().to_owned();
            let to = params
                .integer("to")
                .and_then(|to| usize::try_from(to).ok())
                .unwrap_or_default();
            if let Some(app) = weak.upgrade() {
                handler.borrow_mut().change(&app, PANEL_ORDER, |prefs| {
                    prefs.panel.move_to(&id, to);
                })?;
            }
            Ok(())
        },
    );
    let (weak, handler) = (app.as_weak(), Rc::clone(controller));
    registry.register(
        CommandSpec::new(
            "develop.panel.reset",
            "Reset Panel Layout",
            "Restores the Develop panel's default section order, visibility and Presets height.",
        ),
        || true,
        move |_, _| {
            if let Some(app) = weak.upgrade() {
                handler.borrow_mut().change(&app, PANEL_ORDER, |prefs| {
                    prefs.panel.reset();
                    prefs.preserved.retain(|line| {
                        !line.split_once('=').is_some_and(|(key, _)| {
                            matches!(key.trim(), PANEL_HIDDEN | PANEL_PRESETS_HEIGHT)
                        })
                    });
                })?;
            }
            Ok(())
        },
    );
}

fn register_film(app: &AppWindow, registry: &Registry, controller: &Rc<RefCell<Controller>>) {
    let state = app.global::<FilmBrowserState>();
    let (weak, handler) = (app.as_weak(), Rc::clone(controller));
    state.on_save_height(move |height| {
        let Some(app) = weak.upgrade() else { return };
        let mut handler = handler.borrow_mut();
        if handler
            .change(&app, FILM_HEIGHT, |prefs| {
                prefs.film_height =
                    panel_layout::normalized_list_height(height.round() as u16).unwrap_or_default();
            })
            .inspect_err(|message| crate::help::show_problem(&app, message))
            .is_err()
        {
            app.global::<FilmBrowserState>()
                .set_list_height(f32::from(handler.preferences.film_height));
        }
    });
    let (weak, handler) = (app.as_weak(), Rc::clone(controller));
    state.on_favourite(move |id| {
        let Some(app) = weak.upgrade() else { return };
        if let Err(message) = handler.borrow_mut().change(&app, FILM_FAVOURITES, |prefs| {
            // A row can stand for copies of the film in other packs; it is
            // starred if any copy is, and unstarring clears them all.
            let copies = crate::film::browser::copies(&id);
            let starred = copies
                .iter()
                .fold(false, |any, copy| prefs.film_favourites.remove(copy) | any);
            if !starred {
                prefs.film_favourites.insert(id.to_string());
            }
        }) {
            crate::help::show_problem(&app, &message);
        }
    });
    let (weak, handler) = (app.as_weak(), Rc::clone(controller));
    registry.register(
        CommandSpec::new(
            FILM_SORT,
            "Sort Films",
            "Sort films within each pack by pack order or name, or group them by type \
             (colour negative, colour slide, black and white negative and slide, cine).",
        )
        .param(ParamSpec::required(
            "order",
            ParamKind::choice(FilmSort::NAMES),
            "How to sort the films.",
        )),
        || true,
        move |_, params| {
            if let Some(app) = weak.upgrade() {
                handler.borrow_mut().change(&app, FILM_SORT, |prefs| {
                    prefs.film_sort = params
                        .text("order")
                        .and_then(FilmSort::parse)
                        .unwrap_or(FilmSort::Pack);
                })?;
            }
            Ok(())
        },
    );
    let (weak, handler) = (app.as_weak(), Rc::clone(controller));
    registry.register(
        CommandSpec::new(
            FILM_EXPOSURE,
            "Film Exposure",
            "How choosing a film, changing its output or turning Film on sets its exposure, \
             remembered app-wide. meter (the default): a slide gets the exposure a light meter \
             set to the film's rated speed gives, so it comes out darker and richer than the \
             photo, as real slides do; negatives, black and white films and prints are matched. \
             match: the film is about as bright as the photo. off: the exposure stays as it is.",
        )
        .param(ParamSpec::required(
            "choice",
            ParamKind::choice(FilmExposure::NAMES),
            "meter, match or off.",
        )),
        || true,
        move |_, params| {
            if let Some(app) = weak.upgrade() {
                handler.borrow_mut().change(&app, FILM_EXPOSURE, |prefs| {
                    prefs.film_exposure = params
                        .text("choice")
                        .and_then(FilmExposure::parse)
                        .unwrap_or_default();
                })?;
            }
            Ok(())
        },
    );
    let (weak, handler) = (app.as_weak(), Rc::clone(controller));
    registry.register(
        CommandSpec::new(
            FILM_DISTINCT,
            "Show Each Film Once",
            "Whether a film that more than one pack has (the same data) shows from one pack \
             only, in every sort order; on by default. Off, each pack shows its own copy.",
        )
        .param(ParamSpec::optional(
            "enabled",
            ParamKind::Bool,
            "On or off; toggles when omitted.",
        )),
        || true,
        move |_, params| {
            if let Some(app) = weak.upgrade() {
                handler.borrow_mut().change(&app, FILM_DISTINCT, |prefs| {
                    prefs.film_distinct = params.bool("enabled").unwrap_or(!prefs.film_distinct);
                })?;
            }
            Ok(())
        },
    );
}

fn install_metadata_preferences(app: &AppWindow, controller: &Rc<RefCell<Controller>>) {
    let update = {
        let weak = app.as_weak();
        let controller = Rc::clone(controller);
        move |change: &dyn Fn(&mut metadata_browser::Options)| {
            let Some(app) = weak.upgrade() else { return };
            let mut controller = controller.borrow_mut();
            if let Err(error) = controller.change(&app, METADATA_BROWSER, |prefs| {
                change(&mut prefs.metadata_browser);
            }) {
                eprintln!("library: {error}");
            }
            controller.preferences.metadata_browser.publish(&app);
        }
    };
    let state = app.global::<crate::MetadataBrowserState>();
    let save = update.clone();
    state.on_toggle(move || save(&metadata_browser::Options::toggle));
    let save = update.clone();
    state.on_toggle_field(move |id| save(&|options| options.toggle_field(&id)));
    let save = update.clone();
    state.on_resize(move |height| save(&|options| options.resize(height)));
    state.on_reset_height(move || {
        update(&|options| options.resize(f32::from(metadata_browser::DEFAULT_HEIGHT)));
    });
}

pub fn install(
    app: &AppWindow,
    registry: &Registry,
    catalog: Option<&Path>,
    changed: impl Fn() + 'static,
) -> bool {
    OPEN_REQUESTS.set(0);
    APP.with(|slot| *slot.borrow_mut() = Some(app.as_weak()));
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
    prefs.metadata_browser.publish(app);
    changed();
    install_callbacks(app);
    let controller = Rc::new(RefCell::new(Controller {
        preferences: prefs,
        path,
    }));
    install_metadata_preferences(app, &controller);
    let (weak, handler) = (app.as_weak(), Rc::clone(&controller));
    registry.register(
        CommandSpec::new(
            HISTOGRAM_TYPE,
            "Histogram Type",
            "Choose Colour, Luminance or RGB Parade, remembered app-wide.",
        )
        .param(ParamSpec::required(
            "type",
            ParamKind::choice(&histogram::Mode::NAMES),
            "The histogram type.",
        )),
        || true,
        move |_, params| {
            let mode = params
                .text("type")
                .and_then(histogram::Mode::parse)
                .ok_or("Unknown histogram type")?;
            if let Some(app) = weak.upgrade() {
                handler.borrow_mut().change(&app, HISTOGRAM_TYPE, |prefs| {
                    prefs.histogram_type = mode;
                })?;
            }
            Ok(())
        },
    );
    register_panel_layout(app, registry, &controller);
    register_film(app, registry, &controller);
    let (weak, handler) = (app.as_weak(), Rc::clone(&controller));
    registry.register(
        CommandSpec::new(
            "app.settings",
            "Settings…",
            "Show app-wide preferences in the main window, over the view, or go back to the \
             view as it was (#423).",
        )
        .menu("Lysarkiv")
        .param(ParamSpec::optional(
            "shown",
            ParamKind::Bool,
            "Show or close Settings; toggles when omitted.",
        )),
        || true,
        move |_, params| {
            if let Some(app) = weak.upgrade() {
                let open = app.global::<PreferencesState>().get_open();
                if params.bool("shown").unwrap_or(!open) {
                    handler.borrow().show(&app);
                } else {
                    close(&app);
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
            "appearance.accent",
            "Accent Colour",
            "Choose the accent colour (#94), remembered app-wide: the theme's own, a swatch or a \
             custom colour light enough to read on the dark panels. The photo's surround and \
             the flag and label colours never change with it.",
        )
        .param(ParamSpec::required(
            "name",
            ParamKind::Text,
            "theme, blue, amber, lime, aqua, lavender, pink, or #rrggbb.",
        )),
        || true,
        move |_, params| {
            let accent = Accent::parse(params.text("name").unwrap_or_default())?;
            if let Some(app) = weak.upgrade() {
                // Any choice ends picking.
                accent_picker::cancel(&app);
                handler
                    .borrow_mut()
                    .change(&app, "appearance.accent", |prefs| prefs.accent = accent)?;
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
    let (weak, handler) = (app.as_weak(), Rc::clone(&controller));
    registry.register(
        CommandSpec::new(
            "info_overlay.template",
            "Info Overlay Line",
            "Set one line of Info 1 or Info 2, the info overlay's sets (#317), remembered \
             app-wide: text with tokens such as {filename}, {camera} or {exposure}; a missing \
             value drops out with its separator, and an empty line leaves no gap.",
        )
        .param(ParamSpec::required(
            "info",
            ParamKind::Integer { min: 1, max: 2 },
            "1 for Info 1, 2 for Info 2.",
        ))
        .param(ParamSpec::required(
            "line",
            ParamKind::Integer {
                min: 1,
                max: LINES as i64,
            },
            "The line, 1 to 3.",
        ))
        .param(ParamSpec::required(
            "template",
            ParamKind::Text,
            "The line's template; empty for none.",
        )),
        || true,
        move |_, params| {
            let index = |name: &str| {
                params
                    .integer(name)
                    .and_then(|value| usize::try_from(value - 1).ok())
            };
            let (Some(set), Some(line)) = (index("info"), index("line")) else {
                return Err("info and line are required".into());
            };
            let template = template_line(params.text("template").unwrap_or_default());
            if let Some(app) = weak.upgrade() {
                let key = format!("overlay.info{}.line{}", set + 1, line + 1);
                handler.borrow_mut().change(&app, &key, |prefs| {
                    prefs.overlay[set][line] = template;
                })?;
            }
            Ok(())
        },
    );
    let (weak, handler) = (app.as_weak(), Rc::clone(&controller));
    registry.register(
        CommandSpec::new(
            "info_overlay.briefly",
            "Show Info Overlay Briefly",
            "Show the info overlay for a few seconds when the photo changes or I is pressed, \
             or always (#317), remembered app-wide.",
        )
        .param(ParamSpec::optional(
            "enabled",
            ParamKind::Bool,
            "Briefly (true) or always (false); toggles when omitted.",
        )),
        || true,
        move |_, params| {
            if let Some(app) = weak.upgrade() {
                handler.borrow_mut().change(&app, "overlay.show", |prefs| {
                    prefs.overlay_briefly =
                        params.bool("enabled").unwrap_or(!prefs.overlay_briefly);
                })?;
            }
            Ok(())
        },
    );
    let (weak, handler) = (app.as_weak(), Rc::clone(&controller));
    registry.register(
        CommandSpec::new(
            "info_overlay.size",
            "Info Overlay Size",
            "Draw the info overlay small, medium (the default) or large (#344), remembered \
             app-wide.",
        )
        .param(ParamSpec::required(
            "size",
            ParamKind::choice(&["small", "medium", "large"]),
            "small, medium or large.",
        )),
        || true,
        move |_, params| {
            let size = params
                .text("size")
                .and_then(info_overlay::Size::parse)
                .ok_or("size is small, medium or large")?;
            if let Some(app) = weak.upgrade() {
                handler.borrow_mut().change(&app, "overlay.size", |prefs| {
                    prefs.overlay_size = size;
                })?;
            }
            Ok(())
        },
    );
    let (weak, handler) = (app.as_weak(), Rc::clone(&controller));
    registry.register(
        CommandSpec::new(
            "library.folder.auto_add",
            "Add New Photos When Opening Added Folders",
            "Whether showing an added folder in FOLDERS (#399) adds its new photos to the archive, as \
             Sync Folder… and Import do, remembered app-wide; off by default. A folder above \
             the added ones never adds anything.",
        )
        .param(ParamSpec::optional(
            "enabled",
            ParamKind::Bool,
            "On or off; toggles when omitted.",
        )),
        || true,
        move |_, params| {
            if let Some(app) = weak.upgrade() {
                handler
                    .borrow_mut()
                    .change(&app, AUTO_ADD_FOLDERS, |prefs| {
                        prefs.auto_add_folders =
                            params.bool("enabled").unwrap_or(!prefs.auto_add_folders);
                    })?;
            }
            Ok(())
        },
    );
    let (weak, handler) = (app.as_weak(), Rc::clone(&controller));
    registry.register(
        CommandSpec::new(
            ADOBE_PROFILE_FOLDERS,
            "Read Adobe's Profile Folders",
            "Whether Adobe's camera profile folders (Camera Raw's and Lightroom Classic's) are \
             also read in place (#368), remembered app-wide; off by default, so only profiles \
             imported into the app's profile store are used. LYSARKIV_CAMERA_PROFILE_DIRS, when \
             set, still replaces them.",
        )
        .param(ParamSpec::optional(
            "enabled",
            ParamKind::Bool,
            "On or off; toggles when omitted.",
        )),
        || true,
        move |_, params| {
            if let Some(app) = weak.upgrade() {
                handler
                    .borrow_mut()
                    .change(&app, ADOBE_PROFILE_FOLDERS, |prefs| {
                        prefs.adobe_profile_folders = params
                            .bool("enabled")
                            .unwrap_or(!prefs.adobe_profile_folders);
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
    can_save_layout
}

pub fn inspect() -> serde_json::Value {
    let Some(app) = APP.with(|slot| slot.borrow().as_ref()?.upgrade()) else {
        return json!({ "visible": false, "open_requests": OPEN_REQUESTS.get() });
    };
    let state = app.global::<PreferencesState>();
    let lines = |lines: slint::ModelRc<slint::SharedString>| {
        slint::Model::iter(&lines)
            .map(|line| line.to_string())
            .collect::<Vec<_>>()
    };
    let previews = app.global::<crate::PreviewSettingsState>();
    let local = ["off", "viewed", "all"]
        .get(previews.get_local() as usize)
        .copied()
        .unwrap_or("viewed");
    let previews = json!({
        "available": previews.get_available(),
        "local": local,
        "unlimited": previews.get_unlimited(),
        "budget_gb": previews.get_budget_gb().as_str(),
        "usage": previews.get_usage().as_str(),
        "clearable": previews.get_clearable().as_str(),
    });
    json!({
        "visible": state.get_open(),
        "open_requests": OPEN_REQUESTS.get(),
        "theme": match app.global::<Appearance>().get_theme() {
            crate::Theme::Graphite => "graphite", crate::Theme::Warm => "warm",
        },
        "accent": Accent::of(&app.global::<Appearance>()).name(),
        "picking": state.get_picking(),
        "larger_text": app.global::<Appearance>().get_larger_text(),
        "launch_import": state.get_launch_import(),
        "auto_add_folders": state.get_auto_add_folders(),
        "film_exposure": app.global::<FilmBrowserState>().get_exposure().as_str(),
        "film_distinct": app.global::<FilmBrowserState>().get_distinct(),
        "previews": previews,
        "info_overlay": {
            "show": if state.get_overlay_briefly() { "briefly" } else { "always" },
            "info1": lines(state.get_info1()),
            "info2": lines(state.get_info2()),
            "size": match state.get_overlay_size() {
                crate::OverlaySize::Small => "small",
                crate::OverlaySize::Medium => "medium",
                crate::OverlaySize::Large => "large",
            },
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn workspace(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "lysarkiv-preferences-{name}-{}",
            std::process::id()
        ));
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
    fn accent_round_trips_and_unknown_or_dark_values_are_preserved() {
        let dir = workspace("accent");
        let path = dir.join("preferences");
        for accent in Accent::SWATCHES
            .into_iter()
            .chain([Accent::Custom([0xff, 0xc0, 0xa0])])
        {
            let prefs = Preferences {
                accent,
                ..Preferences::default()
            };
            prefs.write(&path).unwrap();
            let text = std::fs::read_to_string(&path).unwrap();
            assert!(
                text.contains(&format!("appearance.accent={}\n", accent.name())),
                "{text}"
            );
            assert_eq!(Preferences::load(&path, None).unwrap(), prefs);
        }
        for value in ["chartreuse", "#101010"] {
            let line = format!("appearance.accent={value}");
            let prefs = Preferences::parse(&format!("preferences=1\n{line}\n")).unwrap();
            assert_eq!(prefs.accent, Accent::Theme);
            assert_eq!(prefs.preserved, [line.as_str()]);
            prefs.write(&path).unwrap();
            let saved = std::fs::read_to_string(&path).unwrap();
            assert!(saved.contains(&format!("{line}\n")), "{saved}");
            assert!(!saved.contains("appearance.accent=theme"), "{saved}");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn info_overlay_keys_round_trip_and_only_changed_lines_are_written() {
        let dir = workspace("overlay");
        let path = dir.join("preferences");
        let defaults = Preferences::default();
        defaults.write(&path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("overlay.show=briefly\n"), "{text}");
        assert!(
            !text.contains("overlay.info"),
            "defaults are implied: {text}"
        );
        assert_eq!(Preferences::load(&path, None).unwrap(), defaults);

        let mut prefs = Preferences {
            overlay_briefly: false,
            ..Preferences::default()
        };
        // Separators, an `=`, an emptied line and a literal brace.
        prefs.overlay[0][0] = "{camera} · {lens} = {focal}".to_owned();
        prefs.overlay[0][2] = String::new();
        prefs.overlay[1][1] = "{film_sim} | {process} {not a token".to_owned();
        prefs.write(&path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("overlay.show=always\n"));
        assert!(text.contains("overlay.info1.line1={camera} · {lens} = {focal}\n"));
        assert!(text.contains("overlay.info1.line3=\n"));
        assert!(!text.contains("overlay.info1.line2="));
        assert_eq!(Preferences::load(&path, None).unwrap(), prefs);

        // Typed values are kept on one line, trimmed as the file reads.
        assert_eq!(template_line("  {iso}\n{shutter} \r"), "{iso} {shutter}");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn overlay_size_round_trips_and_an_unknown_one_is_preserved_as_medium() {
        let dir = workspace("overlay-size");
        let path = dir.join("preferences");
        assert_eq!(
            Preferences::default().overlay_size,
            info_overlay::Size::Medium
        );
        for size in info_overlay::Size::ALL {
            let prefs = Preferences {
                overlay_size: size,
                ..Preferences::default()
            };
            prefs.write(&path).unwrap();
            let text = std::fs::read_to_string(&path).unwrap();
            assert!(
                text.contains(&format!("overlay.size={}\n", size.name())),
                "{text}"
            );
            assert_eq!(Preferences::load(&path, None).unwrap(), prefs);
        }
        let prefs = Preferences::parse("preferences=1\noverlay.size=huge\n").unwrap();
        assert_eq!(prefs.overlay_size, info_overlay::Size::Medium);
        assert_eq!(prefs.preserved, ["overlay.size=huge"]);
        prefs.write(&path).unwrap();
        let saved = std::fs::read_to_string(&path).unwrap();
        assert!(saved.contains("overlay.size=huge\n"), "{saved}");
        assert!(!saved.contains("overlay.size=medium"), "{saved}");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn histogram_type_round_trips_and_an_unknown_one_survives_until_replaced() {
        use histogram::Mode;

        let dir = workspace("histogram-type");
        let path = dir.join("preferences");
        for (mode, name) in [
            (Mode::Colour, "colour"),
            (Mode::Luminance, "luminance"),
            (Mode::Parade, "parade"),
        ] {
            let prefs = Preferences {
                histogram_type: mode,
                ..Preferences::default()
            };
            prefs.write(&path).unwrap();
            let saved = std::fs::read_to_string(&path).unwrap();
            assert!(
                saved
                    .lines()
                    .any(|line| line == format!("{HISTOGRAM_TYPE}={name}"))
            );
            assert_eq!(Preferences::load(&path, None).unwrap(), prefs);
        }

        let unknown = "develop.histogram_type = future";
        std::fs::write(&path, format!("preferences=1\n{unknown}\n")).unwrap();
        let prefs = Preferences::load(&path, None).unwrap();
        assert_eq!(prefs.histogram_type, Mode::Colour);
        assert_eq!(prefs.preserved, [unknown]);
        prefs.write(&path).unwrap();
        let saved = std::fs::read_to_string(&path).unwrap();
        assert!(saved.lines().any(|line| line == unknown), "{saved}");
        assert!(!saved.contains("develop.histogram_type=colour"), "{saved}");

        let chosen = prefs.with_change(HISTOGRAM_TYPE, |prefs| {
            prefs.histogram_type = Mode::Luminance;
        });
        chosen.write(&path).unwrap();
        let saved = std::fs::read_to_string(&path).unwrap();
        assert!(
            saved.contains("develop.histogram_type=luminance\n"),
            "{saved}"
        );
        assert!(!saved.contains(unknown), "{saved}");
        assert_eq!(Preferences::load(&path, None).unwrap(), chosen);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn folder_auto_add_is_off_by_default_round_trips_and_keeps_unknown_values() {
        let dir = workspace("folders-auto-add");
        let path = dir.join("preferences");
        assert!(!Preferences::default().auto_add_folders);
        for on in [false, true] {
            let prefs = Preferences {
                auto_add_folders: on,
                ..Preferences::default()
            };
            prefs.write(&path).unwrap();
            let text = std::fs::read_to_string(&path).unwrap();
            let line = format!("{AUTO_ADD_FOLDERS}={}\n", if on { "on" } else { "off" });
            assert!(text.contains(&line), "{text}");
            assert_eq!(Preferences::load(&path, None).unwrap(), prefs);
        }
        let prefs = Preferences::parse("preferences=1\nfolders.auto_add=sometimes\n").unwrap();
        assert!(!prefs.auto_add_folders);
        assert_eq!(prefs.preserved, ["folders.auto_add=sometimes"]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn film_exposure_meters_by_default_round_trips_and_migrates_the_match() {
        let dir = workspace("film-exposure");
        let path = dir.join("preferences");
        assert_eq!(Preferences::default().film_exposure, FilmExposure::Meter);
        for exposure in [FilmExposure::Match, FilmExposure::Off, FilmExposure::Meter] {
            let prefs = Preferences {
                film_exposure: exposure,
                ..Preferences::default()
            };
            prefs.write(&path).unwrap();
            let text = std::fs::read_to_string(&path).unwrap();
            let line = format!("{FILM_EXPOSURE}={}\n", exposure.name());
            assert!(text.contains(&line), "{text}");
            assert!(!text.contains(FILM_MATCH), "{text}");
            assert_eq!(Preferences::load(&path, None).unwrap(), prefs);
        }
        // The old switch: on becomes the meter, off leaves exposure alone,
        // and the new key wins where both are written.
        let parse = |text: &str| Preferences::parse(text).unwrap();
        let old_on = parse("preferences=1\ndevelop.film.match=on\n");
        assert_eq!(old_on.film_exposure, FilmExposure::Meter);
        assert!(old_on.preserved.is_empty());
        let old_off = parse("preferences=1\ndevelop.film.match=off\n");
        assert_eq!(old_off.film_exposure, FilmExposure::Off);
        let both = parse("preferences=1\ndevelop.film.exposure=match\ndevelop.film.match=off\n");
        assert_eq!(both.film_exposure, FilmExposure::Match);
        // An unknown value is kept for a later version, and meters.
        let prefs = parse("preferences=1\ndevelop.film.exposure=sometimes\n");
        assert_eq!(prefs.film_exposure, FilmExposure::Meter);
        assert_eq!(prefs.preserved, ["develop.film.exposure=sometimes"]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn film_distinct_is_on_by_default_round_trips_and_keeps_unknown_values() {
        let dir = workspace("film-distinct");
        let path = dir.join("preferences");
        assert!(Preferences::default().film_distinct);
        for on in [false, true] {
            let prefs = Preferences {
                film_distinct: on,
                ..Preferences::default()
            };
            prefs.write(&path).unwrap();
            let text = std::fs::read_to_string(&path).unwrap();
            let line = format!("{FILM_DISTINCT}={}\n", if on { "on" } else { "off" });
            assert!(text.contains(&line), "{text}");
            assert_eq!(Preferences::load(&path, None).unwrap(), prefs);
        }
        let prefs = Preferences::parse("preferences=1\ndevelop.film.distinct=maybe\n").unwrap();
        assert!(prefs.film_distinct);
        assert_eq!(prefs.preserved, ["develop.film.distinct=maybe"]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn unknown_overlay_timing_is_preserved_and_falls_back_to_briefly() {
        let text = "preferences=1\noverlay.show=sometimes\noverlay.info3.line1={iso}\n";
        let prefs = Preferences::parse(text).unwrap();
        assert!(prefs.overlay_briefly);
        assert_eq!(prefs.overlay, info_overlay::default_templates());
        assert_eq!(
            prefs.preserved,
            ["overlay.show=sometimes", "overlay.info3.line1={iso}"]
        );
        let dir = workspace("overlay-unknown");
        let path = dir.join("preferences");
        prefs.write(&path).unwrap();
        let saved = std::fs::read_to_string(&path).unwrap();
        assert!(saved.contains("overlay.show=sometimes\n"), "{saved}");
        assert!(!saved.contains("overlay.show=briefly"), "{saved}");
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
