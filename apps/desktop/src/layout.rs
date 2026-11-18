//! Which panels show (#106): the header, Develop's side panel and the
//! filmstrip, chosen per view (the grid, Compare and Develop) and
//! remembered next to the catalog. Tab shows or hides the side panel and
//! Shift+Tab every panel of the view, as in Lightroom; Shift+Tab again
//! brings back the panels it hid. The Develop panel's collapsed headings
//! are remembered with them, and so is the colour theme
//! ([`crate::appearance`], Settings ▸ Appearance).
//!
//! The window's `LayoutState` (and `FilmstripState.shown`) carry the
//! current view's choice. [`sync`] applies it after every view change;
//! the view switches call it synchronously, so the first frame of a view
//! already has its panels.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use slint::ComponentHandle;

use slint::{Model, VecModel};

use crate::appearance::{self, Theme};
use crate::commands::{CommandSpec, ParamKind, ParamSpec, Params, Registry};
use crate::edits::panel_headings;
use crate::{AppWindow, CompareState, FilmstripState, LayoutState, LibraryState};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    Library,
    Compare,
    Develop,
}

impl View {
    const ALL: [Self; 3] = [Self::Library, Self::Compare, Self::Develop];

    pub fn name(self) -> &'static str {
        match self {
            Self::Library => "library",
            Self::Compare => "compare",
            Self::Develop => "develop",
        }
    }

    /// What the window shows now.
    pub fn of(app: &AppWindow) -> Self {
        if app.global::<LibraryState>().get_active() {
            Self::Library
        } else if app.global::<CompareState>().get_active() {
            Self::Compare
        } else {
            Self::Develop
        }
    }

    /// The panels this view has: the grid has only the header (with the
    /// filter bar), Compare no side panel.
    fn has(self, panel: Panel) -> bool {
        match panel {
            Panel::Header => true,
            Panel::Side => self == Self::Develop,
            Panel::Filmstrip => self != Self::Library,
        }
    }

    fn index(self) -> usize {
        self as usize
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Panel {
    Header,
    Side,
    Filmstrip,
}

impl Panel {
    const ALL: [Self; 3] = [Self::Header, Self::Side, Self::Filmstrip];

    fn name(self) -> &'static str {
        match self {
            Self::Header => "header",
            Self::Side => "side",
            Self::Filmstrip => "filmstrip",
        }
    }

    fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|panel| panel.name() == name)
    }
}

/// Which panels show, as bits of [`Panel`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Panels(u8);

impl Panels {
    pub const ALL: Self = Self(0b111);
    const NONE: Self = Self(0);

    fn bit(panel: Panel) -> u8 {
        1 << (panel as u8)
    }

    pub fn shows(self, panel: Panel) -> bool {
        self.0 & Self::bit(panel) != 0
    }

    fn with(self, panel: Panel, shown: bool) -> Self {
        if shown {
            Self(self.0 | Self::bit(panel))
        } else {
            Self(self.0 & !Self::bit(panel))
        }
    }

    fn to_text(self) -> String {
        Panel::ALL
            .into_iter()
            .filter(|panel| self.shows(*panel))
            .map(Panel::name)
            .collect::<Vec<_>>()
            .join(",")
    }

    fn parse(text: &str) -> Self {
        text.split(',')
            .filter_map(|name| Panel::from_name(name.trim()))
            .fold(Self::NONE, |panels, panel| panels.with(panel, true))
    }
}

/// One view's panels, and those Shift+Tab hid (to bring back).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ViewPanels {
    shown: Panels,
    hidden: Option<Panels>,
}

impl Default for ViewPanels {
    fn default() -> Self {
        Self {
            shown: Panels::ALL,
            hidden: None,
        }
    }
}

/// Every view's panels, the Develop panel's collapsed headings and the
/// colour theme.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Layout {
    views: [ViewPanels; 3],
    /// Heading ids ([`panel_headings`]) in the order they were collapsed.
    collapsed: Vec<String>,
    pub theme: Theme,
}

impl Layout {
    /// The file next to `catalog` that keeps the layout.
    pub fn path_for(catalog: &Path) -> PathBuf {
        let mut name = catalog.file_name().unwrap_or_default().to_os_string();
        name.push(".layout");
        catalog.with_file_name(name)
    }

    /// `view=panels`, `view.hidden=panels`, `develop.collapsed=headings`
    /// and `appearance=theme` lines; anything else keeps the defaults
    /// (every panel shown, every heading expanded, Graphite).
    pub fn parse(text: &str) -> Self {
        let mut layout = Self::default();
        for (key, value) in text.lines().filter_map(|line| line.split_once('=')) {
            if key.trim() == "appearance" {
                layout.theme = Theme::from_name(value.trim()).unwrap_or_default();
                continue;
            }
            let (name, hidden) = match key.trim().split_once('.') {
                Some(("develop", "collapsed")) => {
                    for id in value.split(',').map(str::trim) {
                        layout.set_expanded(id, false);
                    }
                    continue;
                }
                Some((name, "hidden")) => (name, true),
                Some(_) => continue,
                None => (key.trim(), false),
            };
            let Some(view) = View::ALL.into_iter().find(|view| view.name() == name) else {
                continue;
            };
            let panels = Panels::parse(value);
            let slot = &mut layout.views[view.index()];
            if hidden {
                slot.hidden = Some(panels);
            } else {
                slot.shown = panels;
            }
        }
        layout
    }

    pub fn to_text(&self) -> String {
        let mut text = String::new();
        for view in View::ALL {
            let panels = self.views[view.index()];
            text.push_str(&format!("{}={}\n", view.name(), panels.shown.to_text()));
            if let Some(hidden) = panels.hidden {
                text.push_str(&format!("{}.hidden={}\n", view.name(), hidden.to_text()));
            }
        }
        if !self.collapsed.is_empty() {
            text.push_str(&format!("develop.collapsed={}\n", self.collapsed.join(",")));
        }
        if self.theme != Theme::default() {
            text.push_str(&format!("appearance={}\n", self.theme.name()));
        }
        text
    }

    /// Whether the Develop panel heading `id` shows its controls.
    pub fn expanded(&self, id: &str) -> bool {
        !self.collapsed.iter().any(|collapsed| collapsed == id)
    }

    /// Expands or collapses a Develop panel heading; unknown ids are
    /// ignored.
    pub fn set_expanded(&mut self, id: &str, expanded: bool) {
        if expanded {
            self.collapsed.retain(|collapsed| collapsed != id);
        } else if self.expanded(id) && panel_headings().iter().any(|heading| heading.id == id) {
            self.collapsed.push(id.to_owned());
        }
    }

    /// Whether `panel` shows in `view` (never when the view has none).
    pub fn shows(&self, view: View, panel: Panel) -> bool {
        view.has(panel) && self.views[view.index()].shown.shows(panel)
    }

    /// Whether `view` shows none of its panels.
    pub fn all_hidden(&self, view: View) -> bool {
        Panel::ALL.into_iter().all(|panel| !self.shows(view, panel))
    }

    /// Shows or hides one panel (Tab, the View menu).
    pub fn set(&mut self, view: View, panel: Panel, shown: bool) {
        let slot = &mut self.views[view.index()];
        slot.shown = slot.shown.with(panel, shown);
        slot.hidden = None;
    }

    /// Shift+Tab: hides every panel of `view`, or brings back those it hid
    /// (every panel when none were hidden this way).
    pub fn toggle_all(&mut self, view: View) {
        let all_hidden = self.all_hidden(view);
        let slot = &mut self.views[view.index()];
        if all_hidden {
            slot.shown = slot.hidden.take().unwrap_or(Panels::ALL);
            if slot.shown == Panels::NONE {
                slot.shown = Panels::ALL;
            }
        } else {
            slot.hidden = Some(slot.shown);
            slot.shown = Panels::NONE;
        }
    }
}

/// The layout and where it is kept.
struct Controller {
    layout: Layout,
    path: Option<PathBuf>,
    /// `LayoutState.collapsed`: one flag per Develop panel heading.
    collapsed: Rc<VecModel<bool>>,
}

impl Controller {
    fn save(&self) {
        let Some(path) = &self.path else {
            return;
        };
        if let Err(error) = std::fs::write(path, self.layout.to_text()) {
            eprintln!(
                "layout: could not remember the panels in {}: {error}",
                path.display()
            );
        }
    }

    /// Shows the current view's panels.
    fn apply(&self, app: &AppWindow) {
        let view = View::of(app);
        let state = app.global::<LayoutState>();
        state.set_view(view.name().into());
        state.set_header(self.layout.shows(view, Panel::Header));
        state.set_side_panel(self.layout.shows(view, Panel::Side));
        state.set_all_hidden(self.layout.all_hidden(view));
        app.global::<FilmstripState>()
            .set_shown(self.layout.shows(view, Panel::Filmstrip));
        for (index, heading) in panel_headings().iter().enumerate() {
            let collapsed = !self.layout.expanded(&heading.id);
            if index >= self.collapsed.row_count() {
                self.collapsed.push(collapsed);
            } else if self.collapsed.row_data(index) != Some(collapsed) {
                self.collapsed.set_row_data(index, collapsed);
            }
        }
    }

    /// Changes the current view's layout, then shows and keeps it.
    fn change(&mut self, app: &AppWindow, change: impl FnOnce(&mut Layout, View)) {
        let view = View::of(app);
        change(&mut self.layout, view);
        self.apply(app);
        self.save();
    }
}

/// Applies the current view's panels: call after every view change.
pub fn sync(app: &AppWindow) {
    app.global::<LayoutState>().invoke_sync();
}

/// Loads the layout kept next to `catalog`, shows its theme and registers
/// the panel and theme commands. `theme_changed` is called after the
/// theme changes (the Develop renderer's surround follows it).
pub fn install(
    app: &AppWindow,
    registry: &Registry,
    catalog: Option<&Path>,
    theme_changed: impl Fn() + 'static,
) {
    let path = catalog.map(Layout::path_for);
    let layout = path
        .as_deref()
        .and_then(|path| std::fs::read_to_string(path).ok())
        .map_or_else(Layout::default, |text| Layout::parse(&text));
    let collapsed = Rc::new(VecModel::default());
    app.global::<LayoutState>()
        .set_collapsed(Rc::clone(&collapsed).into());
    let controller = Rc::new(RefCell::new(Controller {
        layout,
        path,
        collapsed,
    }));
    controller.borrow().apply(app);
    appearance::apply(app, controller.borrow().layout.theme);
    theme_changed();

    let (weak, handler) = (app.as_weak(), Rc::clone(&controller));
    let names: Vec<&str> = Theme::ALL.into_iter().map(Theme::name).collect();
    registry.register(
        CommandSpec::new(
            "appearance.theme",
            "Theme",
            "Shows the app in a colour theme, live: graphite (neutral greys, the default) or \
             warm (warm charcoal with an amber accent). Remembered with the panels.",
        )
        .menu("Settings > Appearance")
        .param(ParamSpec::required(
            "name",
            ParamKind::choice(&names),
            "The theme: graphite or warm.",
        )),
        || true,
        move |_, params: &Params| {
            let Some(app) = weak.upgrade() else {
                return Ok(());
            };
            let theme = params
                .text("name")
                .and_then(Theme::from_name)
                .unwrap_or_default();
            appearance::apply(&app, theme);
            let mut handler = handler.borrow_mut();
            if handler.layout.theme != theme {
                handler.layout.theme = theme;
                handler.save();
            }
            theme_changed();
            Ok(())
        },
    );

    let (weak, handler) = (app.as_weak(), Rc::clone(&controller));
    app.global::<LayoutState>().on_sync(move || {
        if let Some(app) = weak.upgrade() {
            handler.borrow().apply(&app);
        }
    });

    let panel_command = |id: &'static str, panel: Panel, label: &'static str, doc: &'static str| {
        let (weak, handler) = (app.as_weak(), Rc::clone(&controller));
        let enabled = app.as_weak();
        registry.register(
            CommandSpec::new(id, label, doc)
                .menu("View")
                .param(ParamSpec::optional("shown", ParamKind::Bool, "Shown.")),
            move || {
                enabled
                    .upgrade()
                    .is_some_and(|app| View::of(&app).has(panel))
            },
            move |_, params: &Params| {
                let Some(app) = weak.upgrade() else {
                    return Ok(());
                };
                handler.borrow_mut().change(&app, |layout, view| {
                    let shown = params.bool("shown").unwrap_or(!layout.shows(view, panel));
                    layout.set(view, panel, shown);
                });
                Ok(())
            },
        );
    };
    panel_command(
        "view.side_panel",
        Panel::Side,
        "Show Side Panel",
        "Shows or hides Develop's adjustments panel (Tab; toggles without `shown`).",
    );
    panel_command(
        "view.header",
        Panel::Header,
        "Show Header",
        "Shows or hides the header (with the filter bar in the grid and the compare \
         buttons while comparing; toggles without `shown`).",
    );
    panel_command(
        "view.filmstrip",
        Panel::Filmstrip,
        "Show Filmstrip",
        "Shows or hides the filmstrip in Develop or Compare (toggles without `shown`).",
    );

    let (weak, handler) = (app.as_weak(), Rc::clone(&controller));
    registry.register(
        CommandSpec::new(
            "view.toggle_panels",
            "Hide All Panels",
            "Hides every panel of the view, or brings back those it hid (Shift+Tab).",
        )
        .menu("View"),
        || true,
        move |_, _| {
            if let Some(app) = weak.upgrade() {
                handler
                    .borrow_mut()
                    .change(&app, |layout, view| layout.toggle_all(view));
            }
            Ok(())
        },
    );

    let mut ids = vec!["all".to_owned()];
    ids.extend(panel_headings().into_iter().map(|heading| heading.id));
    let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
    let (weak, handler) = (app.as_weak(), Rc::clone(&controller));
    registry.register(
        CommandSpec::new(
            "develop.section",
            "Expand Section",
            "Expands or collapses a Develop panel heading, or `all` of them (a click on the \
             heading; toggles without `expanded`). Remembered with the panels.",
        )
        .param(ParamSpec::required(
            "section",
            ParamKind::choice(&ids),
            "The heading: histogram, white_balance, light, color, black_white, sharpening, \
             transform, lens or all.",
        ))
        .param(ParamSpec::optional(
            "expanded",
            ParamKind::Bool,
            "Expanded.",
        )),
        || true,
        move |_, params: &Params| {
            let Some(app) = weak.upgrade() else {
                return Ok(());
            };
            let section = params.text("section").unwrap_or_default().to_owned();
            handler.borrow_mut().change(&app, |layout, _| {
                let headings: Vec<String> = if section == "all" {
                    panel_headings()
                        .into_iter()
                        .map(|heading| heading.id)
                        .collect()
                } else {
                    vec![section.clone()]
                };
                // A toggle of `all` collapses them unless every one is.
                let expanded = params
                    .bool("expanded")
                    .unwrap_or_else(|| !headings.iter().any(|id| layout.expanded(id)));
                for id in &headings {
                    layout.set_expanded(id, expanded);
                }
            });
            Ok(())
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shift_tab_hides_every_panel_and_brings_back_those_it_hid() {
        let mut layout = Layout::default();
        layout.set(View::Develop, Panel::Filmstrip, false);
        layout.toggle_all(View::Develop);
        assert!(layout.all_hidden(View::Develop));
        assert!(!layout.all_hidden(View::Compare), "per view");
        layout.toggle_all(View::Develop);
        assert!(layout.shows(View::Develop, Panel::Header));
        assert!(layout.shows(View::Develop, Panel::Side));
        assert!(!layout.shows(View::Develop, Panel::Filmstrip));

        // Tab after Shift+Tab shows the side panel alone; Shift+Tab then
        // hides it, and again brings back the side panel alone.
        layout.toggle_all(View::Develop);
        layout.set(View::Develop, Panel::Side, true);
        assert!(!layout.shows(View::Develop, Panel::Header));
        layout.toggle_all(View::Develop);
        assert!(layout.all_hidden(View::Develop));
        layout.toggle_all(View::Develop);
        assert!(layout.shows(View::Develop, Panel::Side));
        assert!(!layout.shows(View::Develop, Panel::Header));
    }

    #[test]
    fn views_only_show_their_own_panels() {
        let layout = Layout::default();
        assert!(!layout.shows(View::Library, Panel::Side));
        assert!(!layout.shows(View::Library, Panel::Filmstrip));
        assert!(!layout.shows(View::Compare, Panel::Side));
        assert!(layout.shows(View::Compare, Panel::Filmstrip));
        let mut grid = Layout::default();
        grid.toggle_all(View::Library);
        assert!(grid.all_hidden(View::Library));
        grid.toggle_all(View::Library);
        assert!(grid.shows(View::Library, Panel::Header));
    }

    #[test]
    fn develop_headings_collapse_and_expand_by_id() {
        let mut layout = Layout::default();
        assert!(layout.expanded("light"));
        layout.set_expanded("sharpening", false);
        layout.set_expanded("sharpening", false);
        layout.set_expanded("nonsense", false);
        assert!(!layout.expanded("sharpening"));
        assert_eq!(layout.collapsed, ["sharpening"], "once, known ids only");
        layout.set_expanded("sharpening", true);
        assert_eq!(layout, Layout::default());
    }

    #[test]
    fn the_layout_round_trips_through_its_file() {
        let mut layout = Layout::default();
        layout.set(View::Compare, Panel::Filmstrip, false);
        layout.set_expanded("lens", false);
        layout.set_expanded("color", false);
        layout.toggle_all(View::Develop);
        layout.theme = Theme::Warm;
        let text = layout.to_text();
        assert!(text.contains("appearance=warm\n"), "{text}");
        assert_eq!(Layout::parse(&text), layout, "{text}");
        layout.theme = Theme::Graphite;
        assert!(!layout.to_text().contains("appearance"), "the default");
        assert_eq!(Layout::parse("appearance=nonsense\n"), Layout::default());
        assert_eq!(Layout::parse("nonsense\ndevelop.x=1\n"), Layout::default());
        assert_eq!(
            Layout::path_for(Path::new("/data/catalog.sqlite3")),
            PathBuf::from("/data/catalog.sqlite3.layout")
        );
    }
}
