//! Which panels show (#106): the header, the side panel (Develop's
//! adjustments, or the Loupe's Info panel, #190) and the filmstrip, chosen
//! per view (the grid, Compare, the Loupe and Develop) and remembered next
//! to the catalog. Tab shows or hides the side panel and
//! Shift+Tab every panel of the view, as in Lightroom; Shift+Tab again
//! brings back the panels it hid. The Develop panel's collapsed headings
//! are remembered with them. App-wide choices live in [`crate::preferences`].
//!
//! The side panel and the filmstrip are resizable (#160): dragging the
//! splitter on their boundary with the photo, its arrow keys and
//! `view.pane_size` set the view's [`Pane`] size, which is remembered with
//! its panels and kept while a pane is hidden. The window clamps what
//! shows (`AppWindow.side-panel-max` and `filmstrip-max`).
//!
//! The grid's side panel is the Archive sidebar (#228, Tab), on the left;
//! files written before it (without `layout=2`) show it. The sidebar's
//! closed levels, its open keyword levels and the target collection are
//! kept here too.
//!
//! The grid's Info panel (#191, View ▸ Show Info Panel, I in the grid,
//! Shift-I in the Loupe) is a panel of the
//! Library view like the header, but starts hidden: [`Panels::ALL`], what
//! a view shows by default and what Shift+Tab brings back when it hid
//! nothing, leaves it out.
//!
//! The window's `LayoutState` (and `FilmstripState.shown`) carry the
//! current view's choice. [`sync`] applies it after every view change;
//! the view switches call it synchronously, so the first frame of a view
//! already has its panels.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use develop_settings::files::{Flush, write_atomically};
use serde_json::{Value, json};
use slint::ComponentHandle;

use slint::{Model, VecModel};

use crate::commands::{CommandSpec, ParamKind, ParamSpec, Params, Registry};
use crate::edits::{FILM_HEADING, panel_headings};
use crate::library::SidebarPrefs;
use crate::{
    AppWindow, CompareState, FilmState, FilmstripState, LayoutState, LibraryState, LoupeState,
    Metrics, PresetState,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    Library,
    Compare,
    Develop,
    /// One photo large, without develop controls (#190).
    Loupe,
}

impl View {
    const ALL: [Self; 4] = [Self::Library, Self::Compare, Self::Develop, Self::Loupe];

    pub fn name(self) -> &'static str {
        match self {
            Self::Library => "library",
            Self::Compare => "compare",
            Self::Develop => "develop",
            Self::Loupe => "loupe",
        }
    }

    /// What the window shows now.
    pub fn of(app: &AppWindow) -> Self {
        if app.global::<LibraryState>().get_active() {
            Self::Library
        } else if app.global::<CompareState>().get_active() {
            Self::Compare
        } else if app.global::<LoupeState>().get_active() {
            Self::Loupe
        } else {
            Self::Develop
        }
    }

    /// The panels this view has: the grid has the header (with the filter
    /// bar), Info and its side panel, the Archive sidebar (#228); Compare no
    /// side panel; the Loupe's side panel is its Info panel.
    fn has(self, panel: Panel) -> bool {
        match panel {
            Panel::Header => true,
            Panel::Side => matches!(self, Self::Develop | Self::Loupe | Self::Library),
            Panel::Filmstrip => self != Self::Library,
            Panel::Info => matches!(self, Self::Library | Self::Loupe),
        }
    }

    /// Where `panel`'s choice is kept: the Loupe's Info panel (#191) is its
    /// side panel, so Tab, Shift-I and View ▸ Show Info Panel toggle one panel, shown
    /// by default.
    fn slot(self, panel: Panel) -> Panel {
        match (self, panel) {
            (Self::Loupe, Panel::Info) => Panel::Side,
            _ => panel,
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
    /// The grid's metadata panel (#191).
    Info,
}

impl Panel {
    const ALL: [Self; 4] = [Self::Header, Self::Side, Self::Filmstrip, Self::Info];

    fn name(self) -> &'static str {
        match self {
            Self::Header => "header",
            Self::Side => "side",
            Self::Filmstrip => "filmstrip",
            Self::Info => "info",
        }
    }

    fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|panel| panel.name() == name)
    }
}

/// A pane with a size of its own (#160): the side panel's width or the
/// filmstrip's height, in logical pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pane {
    Side,
    Filmstrip,
}

impl Pane {
    pub const ALL: [Self; 2] = [Self::Side, Self::Filmstrip];

    pub fn name(self) -> &'static str {
        match self {
            Self::Side => "side",
            Self::Filmstrip => "filmstrip",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|pane| pane.name() == name)
    }

    fn panel(self) -> Panel {
        match self {
            Self::Side => Panel::Side,
            Self::Filmstrip => Panel::Filmstrip,
        }
    }

    /// Its key in the layout file, after the view's name.
    fn key(self) -> &'static str {
        match self {
            Self::Side => "side_width",
            Self::Filmstrip => "filmstrip_height",
        }
    }

    fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|pane| pane.key() == key)
    }

    fn index(self) -> usize {
        self as usize
    }

    /// Whether `view` has this pane to resize.
    pub fn in_view(self, view: View) -> bool {
        view.has(self.panel())
    }

    /// Its default (and smallest) size: today's layout (#106).
    pub fn default_size(self, app: &AppWindow) -> f32 {
        let metrics = app.global::<Metrics>();
        match self {
            Self::Side => metrics.get_panel_width(),
            Self::Filmstrip => app.global::<crate::LibraryMetrics>().get_filmstrip_height(),
        }
    }

    /// The largest size the window allows now.
    pub fn max_size(self, app: &AppWindow) -> f32 {
        match self {
            Self::Side => app.get_side_panel_max(),
            Self::Filmstrip => app.get_filmstrip_max(),
        }
    }

    /// The size it shows at in the window now (when shown).
    pub fn shown_size(self, app: &AppWindow) -> f32 {
        match self {
            Self::Side => app.get_side_panel_width(),
            Self::Filmstrip => app.get_filmstrip_shown_height(),
        }
    }

    /// `size` within the window's bounds now, in whole logical pixels.
    pub fn clamp(self, app: &AppWindow, size: f32) -> u32 {
        let minimum = self.default_size(app);
        // Round down to the bound so rounding never passes it (#332).
        let maximum = self.max_size(app).floor().max(minimum);
        size.clamp(minimum, maximum).round() as u32
    }
}

/// The pane sizes a layout file may keep (logical px); the window clamps
/// them further.
const SIZES: std::ops::RangeInclusive<u32> = 1..=16_384;

/// Which panels show, as bits of [`Panel`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Panels(u8);

impl Panels {
    /// The panels a view shows by default: all but Info.
    pub const ALL: Self = Self(0b0111);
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

/// Every view's panels and their sizes, the Develop panel's collapsed
/// headings and Archive sidebar state.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Layout {
    views: [ViewPanels; 4],
    /// Each view's [`Pane`] sizes in logical pixels; `None` is the default.
    sizes: [[Option<u32>; 2]; 4],
    /// Heading ids ([`panel_headings`]) in the order they were collapsed.
    collapsed: Vec<String>,
    /// Headings collapsed by default ([`COLLAPSED_BY_DEFAULT`]) that were
    /// expanded, in that order.
    opened: Vec<String>,
    /// The Presets section's collapsed groups (#188), by folder name ("" is
    /// the presets folder itself); a group never has "/" in its name.
    preset_groups: Vec<String>,
    /// The LUTs panel's collapsed folders (#368).
    lut_groups: Vec<String>,
    /// The film list's collapsed groups (#527): Favourites, packs and
    /// film types, by group id.
    film_groups: Vec<String>,
    /// The Archive sidebar's closed levels and the target collection
    /// (#228).
    sidebar: SidebarPrefs,
    zoom_controls_hidden: bool,
}

/// The layout file's version: files without a `layout=` line predate the
/// Archive sidebar, which then starts shown.
const LAYOUT_VERSION: u32 = 2;

/// Develop panel headings that start collapsed: the LUTs (#368), so that
/// with the histogram collapsed every other control still fits a 13"
/// screen; its heading names the photo's LUT while collapsed. Effects
/// (#189), off by default, whose heading shows a changed vignette while
/// collapsed, and Transform, whose perspective sliders the crop tool
/// (#177) also shows with its guides: so the panel still fits with the
/// Effects heading added. Lens (#204), whose groups (Profile corrections,
/// Distortion, Vignetting Correction) take a row each and whose heading
/// names what is changed while collapsed; the crop tool shows its
/// corrections too. The Tone Curve (#248), whose editor is taller than a
/// slider row and whose heading names its edited curves while collapsed;
/// it sits below Effects (with Calibration after it), so its heading
/// scrolls beneath a 13" screen rather than Effects'. And the disclosures:
/// Presence's Detail (#172), which
/// shows Texture ▸ Threshold and Clarity ▸ Size, Lens ▸ Vignetting
/// Correction, Lens ▸ Defringe (#173), the post-crop vignette's Detail
/// (#189) and Effects ▸ Grain (#265). The Colour Mixer and Calibration
/// (#249) too, whose headings name the bands and primaries changed while
/// collapsed, and Colour Grading (#267), whose heading names its tinted
/// ranges. And the camera Profile
/// (#254), whose heading names the photo's profile while collapsed.
pub const COLLAPSED_BY_DEFAULT: [&str; 16] = [
    crate::edits::LUTS_HEADING,
    FILM_HEADING,
    // Detail ▸ Noise Reduction (#321): its six rows would push the panel
    // past a 13" screen.
    crate::edits::NOISE_REDUCTION_HEADING,
    "color_mixer",
    "tone_curve",
    "color_grading",
    "calibration",
    crate::edits::PROFILE_HEADING,
    "effects",
    "transform",
    "lens",
    crate::edits::PRESENCE_DETAIL,
    crate::edits::LENS_VIGNETTING,
    crate::edits::LENS_DEFRINGE,
    crate::edits::EFFECTS_DETAIL,
    crate::edits::EFFECTS_GRAIN,
];

/// A name the layout file cannot keep on its line.
fn layout_line_breaks(name: &str) -> bool {
    name.contains(['\n', '\r'])
}

fn collapsed_by_default(id: &str) -> bool {
    COLLAPSED_BY_DEFAULT.contains(&id)
}

impl Layout {
    /// The file next to `catalog` that keeps the layout.
    pub fn path_for(catalog: &Path) -> PathBuf {
        crate::catalogs::bundle::setting(catalog, "layout")
    }

    /// The layout kept in the archive, or the default.
    pub fn read(catalog: &Path) -> Self {
        std::fs::read_to_string(Self::path_for(catalog))
            .map_or_else(|_| Self::default(), |text| Self::parse(&text))
    }

    /// `view=panels`, `view.hidden=panels`, `view.side_width=px`,
    /// `view.filmstrip_height=px`, `develop.collapsed=headings`,
    /// `develop.expanded=headings` lines; anything else, including legacy
    /// appearance and launch preferences,
    /// keeps the defaults (every panel shown at its default size, every
    /// heading but [`COLLAPSED_BY_DEFAULT`] expanded).
    pub fn parse(text: &str) -> Self {
        let mut layout = Self::default();
        let mut version = 1;
        // The LUT heading, folded or opened, before it joined LUTs (#437);
        // and whether either list names LUTs.
        let mut old_lut = None;
        let mut names_luts = false;
        for (key, value) in text.lines().filter_map(|line| line.split_once('=')) {
            if key.trim() == "layout" {
                version = value.trim().parse().unwrap_or(version);
                continue;
            }
            if key.trim() == "zoom_controls" {
                if let Ok(shown) = value.trim().parse::<bool>() {
                    layout.zoom_controls_hidden = !shown;
                }
                continue;
            }
            let (name, hidden) = match key.trim().split_once('.') {
                Some(("library", list @ ("sidebar_closed" | "sidebar_opened"))) => {
                    let keys = value
                        .split(',')
                        .map(str::trim)
                        .filter(|key| !key.is_empty())
                        .map(str::to_owned)
                        .collect();
                    if list == "sidebar_closed" {
                        layout.sidebar.closed = keys;
                    } else {
                        layout.sidebar.opened = keys;
                    }
                    continue;
                }
                Some(("library", "target")) => {
                    layout.sidebar.target = value.trim().parse().ok();
                    continue;
                }
                Some(("luts", "collapsed")) => {
                    layout.lut_groups = value
                        .split('/')
                        .map(str::to_owned)
                        .filter(|group| !layout_line_breaks(group))
                        .collect();
                    layout.lut_groups.dedup();
                    continue;
                }
                Some(("films", "collapsed")) => {
                    layout.film_groups = value
                        .split('/')
                        .map(str::to_owned)
                        .filter(|group| !group.is_empty() && !layout_line_breaks(group))
                        .collect();
                    layout.film_groups.dedup();
                    continue;
                }
                Some(("presets", "collapsed")) => {
                    layout.preset_groups = value
                        .split('/')
                        .map(str::to_owned)
                        .filter(|group| !layout_line_breaks(group))
                        .collect();
                    layout.preset_groups.dedup();
                    continue;
                }
                Some(("develop", which @ ("collapsed" | "expanded"))) => {
                    for id in value.split(',').map(str::trim) {
                        if id == crate::develop::panel_layout::OLD_LUT {
                            old_lut = Some(which == "expanded");
                            continue;
                        }
                        names_luts |= id == crate::edits::LUTS_HEADING;
                        // Each list holds only the headings it can.
                        if collapsed_by_default(id) == (which == "expanded") {
                            layout.set_expanded(id, which == "expanded");
                        }
                    }
                    continue;
                }
                Some((name, "hidden")) => (name, true),
                Some((name, key)) => {
                    let view = View::ALL.into_iter().find(|view| view.name() == name);
                    let pane = Pane::from_key(key);
                    let size = value
                        .trim()
                        .parse()
                        .ok()
                        .filter(|size| SIZES.contains(size));
                    if let (Some(view), Some(pane), Some(size)) = (view, pane, size) {
                        layout.set_size(view, pane, Some(size));
                    }
                    continue;
                }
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
        if version < 2 {
            // The grid had no side panel: its sidebar starts shown, or
            // comes back with the panels Shift+Tab hid.
            let slot = &mut layout.views[View::Library.index()];
            match slot.hidden {
                Some(hidden) if slot.shown == Panels::NONE => {
                    slot.hidden = Some(hidden.with(Panel::Side, true));
                }
                _ => slot.shown = slot.shown.with(Panel::Side, true),
            }
        }
        if let Some(expanded) = old_lut.filter(|_| !names_luts) {
            layout.set_expanded(crate::edits::LUTS_HEADING, expanded);
        }
        layout
    }

    pub fn to_text(&self) -> String {
        let mut text = format!("layout={LAYOUT_VERSION}\n");
        if self.zoom_controls_hidden {
            text.push_str("zoom_controls=false\n");
        }
        for view in View::ALL {
            let panels = self.views[view.index()];
            text.push_str(&format!("{}={}\n", view.name(), panels.shown.to_text()));
            if let Some(hidden) = panels.hidden {
                text.push_str(&format!("{}.hidden={}\n", view.name(), hidden.to_text()));
            }
            for pane in Pane::ALL {
                if let Some(size) = self.size(view, pane) {
                    text.push_str(&format!("{}.{}={size}\n", view.name(), pane.key()));
                }
            }
        }
        if !self.collapsed.is_empty() {
            text.push_str(&format!("develop.collapsed={}\n", self.collapsed.join(",")));
        }
        if !self.opened.is_empty() {
            text.push_str(&format!("develop.expanded={}\n", self.opened.join(",")));
        }
        if !self.preset_groups.is_empty() {
            text.push_str(&format!(
                "presets.collapsed={}\n",
                self.preset_groups.join("/")
            ));
        }
        if !self.lut_groups.is_empty() {
            text.push_str(&format!("luts.collapsed={}\n", self.lut_groups.join("/")));
        }
        if !self.film_groups.is_empty() {
            text.push_str(&format!("films.collapsed={}\n", self.film_groups.join("/")));
        }
        // Folder keys escape `,` and line breaks (#227), so only a
        // malformed key is dropped.
        for (name, keys) in [
            ("sidebar_closed", &self.sidebar.closed),
            ("sidebar_opened", &self.sidebar.opened),
        ] {
            let keys: Vec<&str> = keys
                .iter()
                .map(String::as_str)
                .filter(|key| !key.contains([',', '\n', '\r']))
                .collect();
            if !keys.is_empty() {
                text.push_str(&format!("library.{name}={}\n", keys.join(",")));
            }
        }
        if let Some(target) = self.sidebar.target {
            text.push_str(&format!("library.target={target}\n"));
        }
        text
    }

    /// The Archive sidebar's closed levels and target collection (#228).
    pub fn sidebar(&self) -> &SidebarPrefs {
        &self.sidebar
    }

    pub fn set_sidebar(&mut self, prefs: SidebarPrefs) {
        self.sidebar = prefs;
    }

    /// Whether the Develop panel heading `id` shows its controls.
    pub fn expanded(&self, id: &str) -> bool {
        if collapsed_by_default(id) {
            self.opened.iter().any(|opened| opened == id)
        } else {
            !self.collapsed.iter().any(|collapsed| collapsed == id)
        }
    }

    /// Expands or collapses a Develop panel heading; unknown ids are
    /// ignored.
    pub fn set_expanded(&mut self, id: &str, expanded: bool) {
        let known = || panel_headings().iter().any(|heading| heading.id == id);
        if collapsed_by_default(id) {
            if !expanded {
                self.opened.retain(|opened| opened != id);
            } else if !self.expanded(id) && known() {
                self.opened.push(id.to_owned());
            }
        } else if expanded {
            self.collapsed.retain(|collapsed| collapsed != id);
        } else if self.expanded(id) && known() {
            self.collapsed.push(id.to_owned());
        }
    }

    /// The Presets section's collapsed groups (#188).
    pub fn preset_groups_collapsed(&self) -> &[String] {
        &self.preset_groups
    }

    /// Collapses or expands a group of the Presets section.
    pub fn set_preset_group_expanded(&mut self, group: &str, expanded: bool) {
        self.preset_groups.retain(|collapsed| collapsed != group);
        if !expanded && !group.contains('/') && !layout_line_breaks(group) {
            self.preset_groups.push(group.to_owned());
        }
    }

    /// The LUTs panel's collapsed folders (#368).
    pub fn lut_groups_collapsed(&self) -> &[String] {
        &self.lut_groups
    }

    /// Collapses or expands a folder of the LUTs panel.
    pub fn set_lut_group_expanded(&mut self, group: &str, expanded: bool) {
        self.lut_groups.retain(|collapsed| collapsed != group);
        if !expanded && !group.contains('/') && !layout_line_breaks(group) {
            self.lut_groups.push(group.to_owned());
        }
    }

    /// The film list's collapsed groups (#527).
    pub fn film_groups_collapsed(&self) -> &[String] {
        &self.film_groups
    }

    /// Collapses or expands a group of the film list.
    pub fn set_film_group_expanded(&mut self, group: &str, expanded: bool) {
        self.film_groups.retain(|collapsed| collapsed != group);
        if !expanded && !group.is_empty() && !group.contains('/') && !layout_line_breaks(group) {
            self.film_groups.push(group.to_owned());
        }
    }

    /// The size `view` keeps for `pane`; `None` for its default.
    pub fn size(&self, view: View, pane: Pane) -> Option<u32> {
        self.sizes[view.index()][pane.index()]
    }

    /// Keeps a size for `pane` in `view`, if the view has it; `None` goes
    /// back to the default.
    pub fn set_size(&mut self, view: View, pane: Pane, size: Option<u32>) {
        if pane.in_view(view) {
            self.sizes[view.index()][pane.index()] = size;
        }
    }

    /// Whether `panel` shows in `view` (never when the view has none).
    pub fn shows(&self, view: View, panel: Panel) -> bool {
        view.has(panel) && self.views[view.index()].shown.shows(view.slot(panel))
    }

    /// Whether `view` shows none of its panels.
    pub fn all_hidden(&self, view: View) -> bool {
        Panel::ALL.into_iter().all(|panel| !self.shows(view, panel))
    }

    /// Shows or hides one panel (Tab, the View menu).
    pub fn set(&mut self, view: View, panel: Panel, shown: bool) {
        let slot = &mut self.views[view.index()];
        slot.shown = slot.shown.with(view.slot(panel), shown);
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
        let text = self.layout.to_text();
        if let Err(error) = write_atomically(path, text.as_bytes(), Flush::Durable) {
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
        // Going to another view (from the menu) leaves Settings (#423).
        if state.get_view() != view.name() {
            crate::preferences::close(app);
        }
        state.set_view(view.name().into());
        state.set_zoom_controls(!self.layout.zoom_controls_hidden);
        state.set_header(self.layout.shows(view, Panel::Header));
        state.set_side_panel(self.layout.shows(view, Panel::Side));
        let library = app.global::<LibraryState>();
        library.set_sidebar_shown(self.layout.shows(View::Library, Panel::Side));
        library.set_header_shown(self.layout.shows(View::Library, Panel::Header));
        library.set_info_shown(self.layout.shows(View::Library, Panel::Info));
        state.set_info(self.layout.shows(view, Panel::Info));
        state.set_all_hidden(self.layout.all_hidden(view));
        app.global::<FilmstripState>()
            .set_shown(self.layout.shows(view, Panel::Filmstrip));
        app.invoke_measure_window();
        // A view without the pane keeps its default size, so another
        // view's size never shows through.
        let size = |pane: Pane| {
            self.layout
                .size(view, pane)
                .map_or_else(|| pane.default_size(app), |size| size as f32)
        };
        state.set_side_width(size(Pane::Side));
        state.set_library_side_width(
            self.layout
                .size(View::Library, Pane::Side)
                .map_or_else(|| Pane::Side.default_size(app), |size| size as f32),
        );
        state.set_filmstrip_height(size(Pane::Filmstrip));
        let groups: Vec<slint::SharedString> = self
            .layout
            .preset_groups_collapsed()
            .iter()
            .map(Into::into)
            .collect();
        let presets = app.global::<PresetState>();
        if presets
            .get_collapsed_groups()
            .iter()
            .ne(groups.iter().cloned())
        {
            presets.set_collapsed_groups(Rc::new(VecModel::from(groups)).into());
            presets.invoke_refresh();
        }
        let lut_groups: Vec<slint::SharedString> = self
            .layout
            .lut_groups_collapsed()
            .iter()
            .map(Into::into)
            .collect();
        let luts = app.global::<crate::LutPanelState>();
        if luts
            .get_collapsed_groups()
            .iter()
            .ne(lut_groups.iter().cloned())
        {
            luts.set_collapsed_groups(Rc::new(VecModel::from(lut_groups)).into());
            luts.invoke_refresh();
        }
        let film_groups: Vec<slint::SharedString> = self
            .layout
            .film_groups_collapsed()
            .iter()
            .map(Into::into)
            .collect();
        let films = app.global::<crate::FilmBrowserState>();
        if films
            .get_collapsed_groups()
            .iter()
            .ne(film_groups.iter().cloned())
        {
            films.set_collapsed_groups(Rc::new(VecModel::from(film_groups)).into());
            films.invoke_refresh();
        }
        for (index, heading) in panel_headings().iter().enumerate() {
            let collapsed = !self.layout.expanded(&heading.id);
            if index >= self.collapsed.row_count() {
                self.collapsed.push(collapsed);
            } else if self.collapsed.row_data(index) != Some(collapsed) {
                self.collapsed.set_row_data(index, collapsed);
            }
        }
        let film = app.global::<FilmState>();
        film.set_panel_open(
            view == View::Develop
                && self.layout.shows(view, Panel::Side)
                && self.layout.expanded(FILM_HEADING),
        );
    }

    /// Changes the current view's layout, then shows and keeps it.
    fn change(&mut self, app: &AppWindow, change: impl FnOnce(&mut Layout, View)) {
        let view = View::of(app);
        change(&mut self.layout, view);
        crate::motion::note_sections_moved();
        self.apply(app);
        self.save();
    }
}

/// Applies the current view's panels: call after every view change.
pub fn sync(app: &AppWindow) {
    app.global::<LayoutState>().invoke_sync();
}

/// The installed layout, for what other parts keep with it: the Library
/// sidebar's state (#228).
#[derive(Clone)]
pub struct LayoutHandle(Rc<RefCell<Controller>>);

impl LayoutHandle {
    pub fn sidebar_prefs(&self) -> SidebarPrefs {
        self.0.borrow().layout.sidebar().clone()
    }

    /// Keeps the sidebar's closed levels and target.
    pub fn set_sidebar_prefs(&self, prefs: &SidebarPrefs) {
        let mut controller = self.0.borrow_mut();
        if controller.layout.sidebar() != prefs {
            controller.layout.set_sidebar(prefs.clone());
            controller.save();
        }
    }

    /// Shows or hides (toggles without `shown`) the Archive sidebar, the
    /// grid's side panel, from any view.
    pub fn show_library_sidebar(&self, app: &AppWindow, shown: Option<bool>) {
        let mut controller = self.0.borrow_mut();
        let layout = &mut controller.layout;
        let shown = shown.unwrap_or(!layout.shows(View::Library, Panel::Side));
        layout.set(View::Library, Panel::Side, shown);
        controller.apply(app);
        controller.save();
    }
}

/// Loads the catalog's layout and installs app-wide preferences before any
/// layout save can remove legacy preference lines. `theme_changed` keeps
/// the Develop renderer's surround in step with the app theme.
pub fn install(
    app: &AppWindow,
    registry: &Registry,
    catalog: Option<&Path>,
    theme_changed: impl Fn() + 'static,
) -> LayoutHandle {
    let can_save = crate::preferences::install(app, registry, catalog, theme_changed);
    let path = catalog.filter(|_| can_save).map(Layout::path_for);
    let layout = catalog.map_or_else(Layout::default, Layout::read);
    let collapsed = Rc::new(VecModel::default());
    app.global::<LayoutState>()
        .set_collapsed(Rc::clone(&collapsed).into());
    app.global::<FilmstripState>()
        .set_thumbnail_pixels(library_index::THUMBNAIL_LONG_EDGE as i32);
    let controller = Rc::new(RefCell::new(Controller {
        layout,
        path,
        collapsed,
    }));
    controller.borrow().apply(app);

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
        "Shows or hides the side panel: Develop's adjustments, the Loupe's Info panel, or \
         the Archive sidebar in the grid (Tab; toggles without `shown`).",
    );
    panel_command(
        "view.header",
        Panel::Header,
        "Show Header",
        "Shows or hides the header (with the filter bar in the grid and the compare \
         buttons while comparing; toggles without `shown`).",
    );
    panel_command(
        "view.info",
        Panel::Info,
        "Show Info Panel",
        "Shows or hides the Info panel (#191): the current photo's camera, exposure, \
         capture, Fujifilm recipe or Nikon Picture Control, IPTC and file metadata, with Edit Metadata (`info.edit`) \
         for its descriptive fields (I in the grid, Shift-I in the Loupe, where I cycles the \
         info overlay; toggles without `shown`). In the grid it starts hidden; in the Loupe \
         it is the side panel (#190).",
    );
    panel_command(
        "view.filmstrip",
        Panel::Filmstrip,
        "Show Filmstrip",
        "Shows or hides the filmstrip in Develop, the Loupe or Compare (toggles without \
         `shown`).",
    );

    let names: Vec<&str> = Pane::ALL.into_iter().map(Pane::name).collect();
    let (weak, handler, enabled) = (app.as_weak(), Rc::clone(&controller), app.as_weak());
    registry.register(
        CommandSpec::new(
            "view.pane_size",
            "Resize Pane",
            "Sets the view's side panel width or filmstrip height in logical px, as dragging \
             its splitter does (#160); without `size` it goes back to its default. The window \
             clamps it (`ui.inspect`'s `layout.panes` has the bounds). Remembered per view \
             with the panels, and kept while the pane is hidden.",
        )
        .param(ParamSpec::required(
            "pane",
            ParamKind::choice(&names),
            "The pane: side (Develop's or the Loupe's panel, or the Archive sidebar) or \
             filmstrip.",
        ))
        .param(ParamSpec::optional(
            "size",
            ParamKind::Number {
                min: 0.0,
                max: 16384.0,
            },
            "The width or height in logical px; omit for the default.",
        )),
        move || {
            enabled.upgrade().is_some_and(|app| {
                let view = View::of(&app);
                Pane::ALL.into_iter().any(|pane| pane.in_view(view))
            })
        },
        move |_, params: &Params| {
            let Some(app) = weak.upgrade() else {
                return Ok(());
            };
            let Some(pane) = params.text("pane").and_then(Pane::from_name) else {
                return Ok(());
            };
            let view = View::of(&app);
            if !pane.in_view(view) {
                return Err(format!(
                    "the {} view has no {} pane",
                    view.name(),
                    pane.name()
                ));
            }
            let size = params
                .number("size")
                .map(|size| pane.clamp(&app, size as f32))
                .filter(|size| *size as f32 != pane.default_size(&app));
            handler
                .borrow_mut()
                .change(&app, |layout, view| layout.set_size(view, pane, size));
            Ok(())
        },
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

    let (weak, handler, enabled) = (app.as_weak(), Rc::clone(&controller), app.as_weak());
    registry.register(
        CommandSpec::new(
            "view.zoom_controls",
            "Zoom Controls",
            "Shows or hides the zoom bar and its key hints in Develop and both Compare panes. \
             Zoom keys and gestures still work (toggles without `shown`).",
        )
        .menu("View")
        .param(ParamSpec::optional("shown", ParamKind::Bool, "Shown.")),
        move || {
            enabled
                .upgrade()
                .is_some_and(|app| matches!(View::of(&app), View::Develop | View::Compare))
        },
        move |_, params: &Params| {
            if let Some(app) = weak.upgrade() {
                handler.borrow_mut().change(&app, |layout, _| {
                    let shown = params.bool("shown").unwrap_or(layout.zoom_controls_hidden);
                    layout.zoom_controls_hidden = !shown;
                });
            }
            Ok(())
        },
    );

    register_preset_group(app, registry, &controller);
    register_lut_group(app, registry, &controller);
    register_film_group(app, registry, &controller);

    let mut ids = vec!["all".to_owned()];
    ids.extend(panel_headings().into_iter().map(|heading| heading.id));
    let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
    let (weak, handler) = (app.as_weak(), Rc::clone(&controller));
    registry.register(
        CommandSpec::new(
            "develop.section",
            "Expand Section",
            "Expands or collapses a Develop panel heading, or `all` of them (a click on the \
             heading; toggles without `expanded`). `all` keeps the Film preview choice. \
             Remembered with the panels.",
        )
        .param(ParamSpec::required(
            "section",
            ParamKind::choice(&ids),
            "The heading: histogram, presets, luts, white_balance, light, color, color_mixer, \
             black_white, sharpening, presence, transform, lens, effects, tone_curve, \
             color_grading, calibration, film or all (luts, color_mixer, tone_curve, \
             color_grading, calibration, effects, transform and others start collapsed).",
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
            // Reduce Motion as the system has it now (#264).
            crate::motion::sync_appearance(&app);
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
    LayoutHandle(controller)
}

/// Registers `develop.preset.group`: a group of the Presets section
/// collapsed or expanded, remembered with the panels.
fn register_preset_group(
    app: &AppWindow,
    registry: &Registry,
    controller: &Rc<RefCell<Controller>>,
) {
    let (weak, handler) = (app.as_weak(), Rc::clone(controller));
    registry.register(
        CommandSpec::new(
            "develop.preset.group",
            "Expand Preset Group",
            "Expands or collapses a group of the Presets section (a click on it; toggles \
             without `expanded`). Remembered with the panels.",
        )
        .param(ParamSpec::required(
            "group",
            ParamKind::Text,
            "The group (folder); \"\" is the presets folder itself.",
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
            let group = params.text("group").unwrap_or_default().to_owned();
            handler.borrow_mut().change(&app, |layout, _| {
                let expanded = params
                    .bool("expanded")
                    .unwrap_or_else(|| layout.preset_groups_collapsed().contains(&group));
                layout.set_preset_group_expanded(&group, expanded);
            });
            Ok(())
        },
    );
}

/// Registers `develop.luts.group`: a folder of the LUTs panel collapsed
/// or expanded, remembered with the panels (#368).
fn register_lut_group(app: &AppWindow, registry: &Registry, controller: &Rc<RefCell<Controller>>) {
    let (weak, handler) = (app.as_weak(), Rc::clone(controller));
    registry.register(
        CommandSpec::new(
            "develop.luts.group",
            "Expand LUT Folder",
            "Expands or collapses a folder of the LUTs panel (a click on it; toggles \
             without `expanded`). Remembered with the panels.",
        )
        .param(ParamSpec::required(
            "group",
            ParamKind::Text,
            "The folder; \"\" is the LUTs folder itself.",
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
            let group = params.text("group").unwrap_or_default().to_owned();
            handler.borrow_mut().change(&app, |layout, _| {
                let expanded = params
                    .bool("expanded")
                    .unwrap_or_else(|| layout.lut_groups_collapsed().contains(&group));
                layout.set_lut_group_expanded(&group, expanded);
            });
            Ok(())
        },
    );
}

/// Registers `develop.film.group`: a group of the film list collapsed or
/// expanded, remembered with the panels (#527).
fn register_film_group(app: &AppWindow, registry: &Registry, controller: &Rc<RefCell<Controller>>) {
    let (weak, handler) = (app.as_weak(), Rc::clone(controller));
    registry.register(
        CommandSpec::new(
            "develop.film.group",
            "Expand Film Group",
            "Expands or collapses a group of the film list (a click on it; toggles \
             without `expanded`). Remembered with the panels.",
        )
        .param(ParamSpec::required(
            "group",
            ParamKind::Text,
            "The group, as `film.browser` reports it, for example `favourites`, \
             `pack:starter-1.0.0` or `type:colour-negative`.",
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
            let group = params.text("group").unwrap_or_default().to_owned();
            handler.borrow_mut().change(&app, |layout, _| {
                let expanded = params
                    .bool("expanded")
                    .unwrap_or_else(|| layout.film_groups_collapsed().contains(&group));
                layout.set_film_group_expanded(&group, expanded);
            });
            Ok(())
        },
    );
}

/// `ui.inspect`'s `layout`: the view, which of its panels show, the
/// Develop panel's collapsed headings and its panes' sizes (#160): each
/// pane the view has, at the size it shows at (whether shown or not), with
/// its default (the minimum) and the window's maximum; the filmstrip with
/// its thumbnails' size.
pub fn inspect(app: &AppWindow) -> Value {
    let layout = app.global::<LayoutState>();
    let view = View::of(app);
    let mut panes = serde_json::Map::new();
    for pane in Pane::ALL.into_iter().filter(|pane| pane.in_view(view)) {
        let mut entry = json!({
            "size": pane.shown_size(app),
            "default": pane.default_size(app),
            "max": pane.max_size(app),
        });
        if pane == Pane::Filmstrip {
            entry["thumbnail"] = json!(app.get_filmstrip_thumb_size());
        }
        panes.insert(pane.name().to_owned(), entry);
    }
    json!({
        "view": layout.get_view().as_str(),
        "header": layout.get_header(),
        "side_panel": layout.get_side_panel(),
        "info": layout.get_info(),
        "filmstrip": app.global::<FilmstripState>().get_shown(),
        "all_hidden": layout.get_all_hidden(),
        // The Develop panel's collapsed headings.
        "collapsed": panel_headings()
            .into_iter()
            .zip(layout.get_collapsed().iter())
            .filter(|(_, collapsed)| *collapsed)
            .map(|(heading, _)| heading.id)
            .collect::<Vec<_>>(),
        // The Develop panel's sections in order, and those hidden (#382).
        "panel": crate::develop::panel_layout::inspect(app),
        "panes": panes,
    })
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
        // The grid's side panel is the Archive sidebar (#228).
        assert!(layout.shows(View::Library, Panel::Side));
        assert!(!layout.shows(View::Library, Panel::Filmstrip));
        assert!(!layout.shows(View::Compare, Panel::Side));
        assert!(layout.shows(View::Compare, Panel::Filmstrip));
        let mut grid = Layout::default();
        grid.toggle_all(View::Library);
        assert!(grid.all_hidden(View::Library));
        grid.toggle_all(View::Library);
        assert!(grid.shows(View::Library, Panel::Header));
    }

    /// Info (#191) is the grid's alone, starts hidden, is remembered, and
    /// Shift+Tab hides and brings it back with the header.
    #[test]
    fn the_grid_info_panel_starts_hidden_and_round_trips() {
        let mut layout = Layout::default();
        assert!(!layout.shows(View::Library, Panel::Info));
        layout.set(View::Library, Panel::Info, true);
        layout.set(View::Develop, Panel::Info, true);
        assert!(layout.shows(View::Library, Panel::Info));
        assert!(!layout.shows(View::Develop, Panel::Info), "the grid's only");
        let text = layout.to_text();
        assert!(
            text.contains("library=header,side,filmstrip,info\n"),
            "{text}"
        );
        assert_eq!(Layout::parse(&text), layout);
        layout.toggle_all(View::Library);
        assert!(layout.all_hidden(View::Library));
        layout.toggle_all(View::Library);
        assert!(layout.shows(View::Library, Panel::Info));
        assert!(layout.shows(View::Library, Panel::Header));
        // A layout file from before #191 keeps it hidden.
        let old = Layout::parse("library=header\n");
        assert!(!old.shows(View::Library, Panel::Info));
        // Every panel hidden one at a time, Shift+Tab brings back the
        // defaults, without Info.
        let mut grid = Layout::default();
        grid.set(View::Library, Panel::Header, false);
        grid.set(View::Library, Panel::Side, false);
        grid.toggle_all(View::Library);
        assert!(grid.shows(View::Library, Panel::Header));
        assert!(!grid.shows(View::Library, Panel::Info));
    }

    /// The Loupe (#190) has its own panels and sizes: its Info side panel
    /// and the filmstrip, apart from Develop's.
    #[test]
    fn the_loupe_keeps_its_own_panels_and_sizes() {
        let mut layout = Layout::default();
        assert!(layout.shows(View::Loupe, Panel::Side));
        assert!(layout.shows(View::Loupe, Panel::Filmstrip));
        layout.set(View::Loupe, Panel::Side, false);
        layout.set_size(View::Loupe, Pane::Side, Some(360));
        layout.set_size(View::Loupe, Pane::Filmstrip, Some(180));
        assert!(!layout.shows(View::Loupe, Panel::Side));
        assert!(
            layout.shows(View::Develop, Panel::Side),
            "Develop keeps its own"
        );
        assert_eq!(layout.size(View::Develop, Pane::Side), None);
        let text = layout.to_text();
        for line in [
            "loupe=header,filmstrip\n",
            "loupe.side_width=360\n",
            "loupe.filmstrip_height=180\n",
        ] {
            assert!(text.contains(line), "{line} in {text}");
        }
        assert_eq!(Layout::parse(&text), layout, "{text}");
        // A layout file from before the Loupe shows all of its panels (and
        // from before the sidebar, the sidebar).
        assert_eq!(
            Layout::parse("library=header\ndevelop=header,side,filmstrip\n"),
            Layout {
                views: {
                    let mut views = [ViewPanels::default(); 4];
                    views[View::Library.index()].shown = Panels::parse("header,side");
                    views
                },
                ..Layout::default()
            }
        );
    }

    /// The Archive sidebar (#228): shown by default and in layout files
    /// from before it, its closed levels and target kept, and Shift+Tab's
    /// hidden panels keeping it.
    #[test]
    fn the_library_sidebar_is_kept_and_old_files_show_it() {
        let mut layout = Layout::default();
        assert!(layout.shows(View::Library, Panel::Side));
        layout.set(View::Library, Panel::Side, false);
        layout.set_sidebar(SidebarPrefs {
            closed: ["section.catalog".to_owned(), "collection.7".to_owned()].into(),
            opened: [
                "folder.2:Shoots%2C 2024/Day 1".to_owned(),
                "keyword.3".to_owned(),
            ]
            .into(),
            target: Some(12),
        });
        let text = layout.to_text();
        assert!(text.starts_with("layout=2\n"), "{text}");
        assert!(
            text.lines()
                .any(|line| line.starts_with("library=") && !line.contains("side")),
            "{text}"
        );
        for line in [
            "library.sidebar_closed=collection.7,section.catalog\n",
            "library.sidebar_opened=folder.2:Shoots%2C 2024/Day 1,keyword.3\n",
            "library.target=12\n",
        ] {
            assert!(text.contains(line), "{line} in {text}");
        }
        assert_eq!(Layout::parse(&text), layout, "{text}");
        assert!(!Layout::parse(&text).shows(View::Library, Panel::Side));
        // Before the sidebar, with every panel hidden by Shift+Tab: it
        // comes back with them.
        let mut old = Layout::parse("library.hidden=header\nlibrary=\n");
        assert!(old.all_hidden(View::Library));
        old.toggle_all(View::Library);
        assert!(old.shows(View::Library, Panel::Side));
        assert!(old.shows(View::Library, Panel::Header));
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

        // The LUTs start collapsed (#368); expanding them is remembered.
        assert!(!layout.expanded("luts"));
        layout.set_expanded("luts", true);
        layout.set_expanded("luts", true);
        assert!(layout.expanded("luts"));
        assert_eq!(layout.opened, ["luts"], "once");
        assert!(layout.collapsed.is_empty());
        let text = layout.to_text();
        assert!(text.contains("develop.expanded=luts\n"), "{text}");
        assert_eq!(Layout::parse(&text), layout);
        assert_eq!(
            Layout::parse("develop.collapsed=luts\ndevelop.expanded=light\n"),
            Layout::default(),
            "each list holds only its own headings"
        );
        layout.set_expanded("luts", false);
        assert_eq!(layout, Layout::default());

        // The LUT heading is gone (#437): one opened or folded in a file
        // that does not name LUTs opens or folds them; otherwise LUTs keep
        // their own state.
        let opened = Layout::parse("develop.expanded=light,lut\n");
        assert!(opened.expanded("luts"));
        assert_eq!(opened.opened, ["luts"]);
        assert!(opened.to_text().contains("develop.expanded=luts\n"));
        assert_eq!(
            Layout::parse("develop.collapsed=lut\n"),
            Layout::default(),
            "LUTs start folded"
        );
        assert_eq!(
            Layout::parse("develop.expanded=lut\ndevelop.collapsed=luts\n"),
            Layout::default()
        );
        let opened = Layout::parse("develop.expanded=lut,luts\n");
        assert!(opened.expanded("luts"));
        assert_eq!(opened.opened, ["luts"]);
    }

    #[test]
    fn the_layout_round_trips_through_its_file() {
        let mut layout = Layout::default();
        layout.set(View::Compare, Panel::Filmstrip, false);
        layout.set_expanded("lens", true);
        layout.set_expanded("color", false);
        layout.toggle_all(View::Develop);
        let text = layout.to_text();
        assert_eq!(Layout::parse(&text), layout, "{text}");
        assert!(!layout.to_text().contains("appearance"), "the default");
        assert_eq!(
            Layout::parse("appearance=warm\nappearance.text=larger\nlaunch=import\n"),
            Layout::default()
        );
        assert_eq!(Layout::parse("appearance.text=huge\n"), Layout::default());
        assert_eq!(Layout::parse("appearance=nonsense\n"), Layout::default());
        assert_eq!(Layout::parse("nonsense\ndevelop.x=1\n"), Layout::default());
        assert_eq!(
            Layout::path_for(Path::new("/data/catalog.sqlite3")),
            PathBuf::from("/data/catalog.sqlite3.layout")
        );
    }

    #[test]
    fn pane_sizes_are_kept_per_view_and_round_trip_through_the_file() {
        let mut layout = Layout::default();
        layout.set_size(View::Develop, Pane::Side, Some(420));
        layout.set_size(View::Develop, Pane::Filmstrip, Some(200));
        layout.set_size(View::Compare, Pane::Filmstrip, Some(140));
        layout.set_size(View::Compare, Pane::Side, Some(300));
        layout.set_size(View::Library, Pane::Filmstrip, Some(300));
        assert_eq!(
            layout.size(View::Compare, Pane::Side),
            None,
            "no side panel"
        );
        assert_eq!(layout.size(View::Library, Pane::Filmstrip), None);
        let text = layout.to_text();
        for line in [
            "develop.side_width=420\n",
            "develop.filmstrip_height=200\n",
            "compare.filmstrip_height=140\n",
        ] {
            assert!(text.contains(line), "{line} in {text}");
        }
        assert_eq!(Layout::parse(&text), layout, "{text}");

        // Hiding a pane keeps its size; a default size is not written.
        layout.set(View::Develop, Panel::Side, false);
        layout.toggle_all(View::Develop);
        assert_eq!(Layout::parse(&layout.to_text()), layout);
        assert_eq!(layout.size(View::Develop, Pane::Side), Some(420));
        layout.set_size(View::Develop, Pane::Side, None);
        assert!(!layout.to_text().contains("side_width"));

        // Nonsense keeps the default.
        for text in [
            "develop.side_width=wide\n",
            "develop.side_width=-5\n",
            "develop.side_width=0\n",
            "develop.side_width=99999\n",
            "library.filmstrip_height=200\n",
            "compare.side_width=300\n",
            "develop.panel_width=300\n",
        ] {
            assert_eq!(Layout::parse(text), Layout::default(), "{text}");
        }
        assert_eq!(
            Layout::parse(" develop.filmstrip_height = 150 \n")
                .size(View::Develop, Pane::Filmstrip),
            Some(150)
        );
        assert_eq!(Pane::from_name("side"), Some(Pane::Side));
        assert_eq!(Pane::from_name("photo"), None);
    }
}
