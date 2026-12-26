//! The Develop panel's app-wide layout: section order and visibility
//! (#382) and the Presets list height (#438). Drag a heading to move a
//! section; its right-click menu shows, hides and resets sections.
//!
//! Only the panel changes: the processing order and the photo do not, and
//! a hidden section's settings still apply. The histogram can be hidden but
//! stays pinned above the sections when shown.

use std::rc::Rc;

use i_slint_core::window::WindowInner;
use slint::{ComponentHandle, Model, VecModel};

use crate::edits::{FILM_HEADING, LUTS_HEADING, PRESETS_HEADING, PanelHeading, panel_headings};
use crate::{AppWindow, FilmState, PanelLayoutState, PanelSection};

pub const HISTOGRAM: &str = "histogram";
/// The LUT section's id before it joined LUTs (#437).
pub(crate) const OLD_LUT: &str = "lut";

/// The sections the panel lists, in their default order: Presets, each
/// control section, then Profile and Film. Nested disclosures aren't sections.
pub fn sections() -> Vec<PanelHeading> {
    let headings = panel_headings();
    let first = headings
        .iter()
        .position(|heading| heading.id == PRESETS_HEADING)
        .unwrap_or_default();
    let last = headings
        .iter()
        .position(|heading| heading.id == FILM_HEADING)
        .unwrap_or(headings.len().saturating_sub(1));
    headings[first..=last].to_vec()
}

/// The section `id`'s name, as the menu shows it.
pub fn label(id: &str) -> Option<&'static str> {
    sections()
        .into_iter()
        .find(|section| section.id == id)
        .map(|section| section.label)
}

/// Where the sections go and which are hidden. An empty order is the
/// default one, so a new section takes its default place.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PanelLayout {
    /// Section ids in the order chosen; unknown ids are ignored.
    order: Vec<String>,
    hidden: Vec<String>,
    presets_height: Option<u16>,
}

impl PanelLayout {
    /// From the preferences' comma-separated lists.
    pub fn parse(order: &str, hidden: &str) -> Self {
        let list = |text: &str| {
            let mut ids: Vec<String> = Vec::new();
            for id in text.split(',').map(str::trim).filter(|id| !id.is_empty()) {
                if !ids.iter().any(|known| known == id) {
                    ids.push(id.to_owned());
                }
            }
            ids
        };
        let mut layout = Self {
            order: list(order),
            hidden: list(hidden),
            ..Self::default()
        };
        // The LUT section is part of LUTs since #437. A saved order lists
        // every section there was, so one without LUTs is from before them:
        // LUTs take the LUT's place and a hidden LUT hides them. Otherwise,
        // including the default order (saved before or after LUTs), the LUT
        // goes and LUTs keep their own place and state.
        let migrate = !layout.order.is_empty() && !layout.order.iter().any(|id| id == LUTS_HEADING);
        for ids in [&mut layout.order, &mut layout.hidden] {
            if migrate {
                for id in ids.iter_mut().filter(|id| *id == OLD_LUT) {
                    LUTS_HEADING.clone_into(id);
                }
            }
            ids.retain(|id| id != OLD_LUT);
        }
        layout.tidy();
        layout
    }

    /// `develop.panel.order`'s value; "" for the default order.
    pub fn order_text(&self) -> String {
        self.order.join(",")
    }

    /// `develop.panel.hidden`'s value; "" when every section shows.
    pub fn hidden_text(&self) -> String {
        self.hidden.join(",")
    }

    pub fn is_default(&self) -> bool {
        self.order.is_empty() && self.hidden.is_empty() && self.presets_height.is_none()
    }

    pub fn set_presets_height(&mut self, height: u16) {
        // Match the splitter's 3, 12 (default) and 30 row heights.
        self.presets_height = match height {
            0 | 264 => None,
            height => Some(height.clamp(66, 660)),
        };
    }

    pub fn presets_height(&self) -> u16 {
        self.presets_height.unwrap_or_default()
    }

    /// Every section's id in the panel's order, hidden ones included. A
    /// section the saved order lacks (one added since) follows the section
    /// before it in the default order.
    pub fn arranged(&self) -> Vec<String> {
        let defaults: Vec<String> = sections().into_iter().map(|section| section.id).collect();
        let mut arranged: Vec<String> = self
            .order
            .iter()
            .filter(|id| defaults.contains(id))
            .cloned()
            .collect();
        for (place, id) in defaults.iter().enumerate() {
            if arranged.contains(id) {
                continue;
            }
            let at = defaults[..place]
                .iter()
                .rev()
                .find_map(|before| arranged.iter().position(|placed| placed == before))
                .map_or(0, |position| position + 1);
            arranged.insert(at, id.clone());
        }
        arranged
    }

    pub fn shown(&self, id: &str) -> bool {
        !self.hidden.iter().any(|hidden| hidden == id)
    }

    /// The sections that show, in order.
    #[cfg(test)]
    pub fn shown_sections(&self) -> Vec<String> {
        self.arranged()
            .into_iter()
            .filter(|id| self.shown(id))
            .collect()
    }

    /// Shows or hides section `id`. Returns false for an unknown id.
    pub fn set_shown(&mut self, id: &str, shown: bool) -> bool {
        if id != HISTOGRAM && label(id).is_none() {
            return false;
        }
        self.hidden.retain(|hidden| hidden != id);
        if !shown {
            self.hidden.push(id.to_owned());
        }
        self.tidy();
        true
    }

    /// Moves section `id` to place `to` among the sections that show
    /// (0 first; past the end, last). A hidden section shows again there.
    /// Returns false for an unknown id.
    pub fn move_to(&mut self, id: &str, to: usize) -> bool {
        if label(id).is_none() {
            return false;
        }
        self.hidden.retain(|hidden| hidden != id);
        let mut arranged = self.arranged();
        arranged.retain(|placed| placed != id);
        let shown: Vec<&String> = arranged
            .iter()
            .filter(|placed| self.shown(placed))
            .collect();
        let at = match shown.get(to) {
            Some(next) => arranged
                .iter()
                .position(|placed| placed == *next)
                .unwrap_or(arranged.len()),
            None => shown
                .last()
                .and_then(|last| arranged.iter().position(|placed| placed == *last))
                .map_or(arranged.len(), |position| position + 1),
        };
        arranged.insert(at, id.to_owned());
        self.order = arranged;
        self.tidy();
        true
    }

    /// Back to the default order, every section showing.
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Keeps the order only while it differs from the default, and the
    /// hidden ids in panel order.
    fn tidy(&mut self) {
        let defaults: Vec<String> = sections().into_iter().map(|section| section.id).collect();
        let order = self.order.clone();
        self.order.clear();
        let arranged = Self {
            order,
            ..Self::default()
        }
        .arranged();
        if arranged != defaults {
            self.order = arranged.clone();
        }
        let hidden = std::mem::take(&mut self.hidden);
        if hidden.iter().any(|id| id == HISTOGRAM) {
            self.hidden.push(HISTOGRAM.to_owned());
        }
        self.hidden
            .extend(arranged.into_iter().filter(|id| hidden.contains(id)));
    }
}

/// Shows `layout` in the panel and its menu.
pub fn publish(app: &AppWindow, layout: &PanelLayout) {
    let sections: Vec<PanelSection> = layout
        .arranged()
        .into_iter()
        .map(|id| PanelSection {
            label: label(&id).unwrap_or_default().into(),
            shown: layout.shown(&id),
            id: id.into(),
        })
        .collect();
    let state = app.global::<PanelLayoutState>();
    state.set_histogram_shown(layout.shown(HISTOGRAM));
    state.set_presets_shown(layout.shown(PRESETS_HEADING));
    state.set_presets_height(f32::from(layout.presets_height()));
    if state.get_sections().iter().ne(sections.iter().cloned()) {
        state.set_sections(Rc::new(VecModel::from(sections)).into());
        crate::motion::note_sections_moved();
        super::panel::rearrange(app);
    }
    state.set_custom(!layout.is_default());
    let film = app.global::<FilmState>();
    film.set_section_shown(layout.shown(FILM_HEADING));
    film.invoke_previews_visibility_changed();
}

/// Shows the section menu where a heading or the panel was right-pressed.
pub fn install_menu(app: &AppWindow) {
    let weak = app.as_weak();
    app.global::<PanelLayoutState>().on_open_menu(move |x, y| {
        let Some(app) = weak.upgrade() else {
            return;
        };
        app.invoke_show_section_menu(x, y);
        // As the photo's menu (#385): the native menu's modal loop takes
        // the release, which the pressed TouchArea still waits for.
        if WindowInner::from_pub(app.window())
            .active_popups()
            .is_empty()
        {
            crate::photo_menu::release_press(&app, x, y);
        }
    });
}

/// `ui.inspect`'s `panel`: the sections in order, and those hidden.
pub fn inspect(app: &AppWindow) -> serde_json::Value {
    let state = app.global::<PanelLayoutState>();
    let sections = state.get_sections();
    let ids = |shown: bool| -> Vec<String> {
        sections
            .iter()
            .filter(|section| section.shown == shown)
            .map(|section| section.id.to_string())
            .collect()
    };
    let mut hidden = ids(false);
    if !state.get_histogram_shown() {
        hidden.insert(0, HISTOGRAM.to_owned());
    }
    serde_json::json!({
        "sections": ids(true),
        "hidden": hidden,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edits::PROFILE_HEADING;

    fn ids() -> Vec<String> {
        sections().into_iter().map(|section| section.id).collect()
    }

    #[test]
    fn sections_run_from_presets_to_film_without_the_histogram_or_disclosures() {
        let ids = ids();
        assert_eq!(ids.first().map(String::as_str), Some(PRESETS_HEADING));
        assert!(ids.ends_with(&[
            "calibration".to_owned(),
            PROFILE_HEADING.to_owned(),
            FILM_HEADING.to_owned(),
        ]));
        assert!(ids.contains(&"light".to_owned()));
        assert!(!ids.contains(&"histogram".to_owned()));
        assert!(!ids.contains(&crate::edits::PRESENCE_DETAIL.to_owned()));
        assert!(!ids.contains(&crate::edits::FILM_PREVIEWS.to_owned()));
    }

    #[test]
    fn moving_and_hiding_round_trip_and_the_default_writes_nothing() {
        let mut layout = PanelLayout::default();
        assert_eq!(layout.arranged(), ids());
        assert!(layout.move_to(FILM_HEADING, 0));
        assert!(layout.set_shown("effects", false));
        assert_eq!(layout.arranged()[0], FILM_HEADING);
        assert!(!layout.shown_sections().contains(&"effects".to_owned()));
        let read = PanelLayout::parse(&layout.order_text(), &layout.hidden_text());
        assert_eq!(read, layout);
        assert_eq!(read.hidden_text(), "effects");

        // Moving it back is the default order again: nothing to keep.
        assert!(layout.move_to(FILM_HEADING, usize::MAX));
        assert!(layout.set_shown("effects", true));
        assert!(layout.is_default());
        assert_eq!(layout.order_text(), "");
        layout.move_to("light", 0);
        layout.reset();
        assert_eq!(layout, PanelLayout::default());
        assert!(!layout.move_to("nothing", 0));
    }

    #[test]
    fn histogram_visibility_round_trips_without_changing_section_order() {
        let mut layout = PanelLayout::parse("histogram", "effects,histogram");
        assert_eq!(layout.order_text(), "");
        assert_eq!(layout.hidden_text(), "histogram,effects");
        assert!(!layout.move_to(HISTOGRAM, 1), "the histogram is pinned");
        assert!(!layout.shown(HISTOGRAM));
        assert!(layout.set_shown(HISTOGRAM, true));
        assert_eq!(layout.hidden_text(), "effects");
        assert!(layout.set_shown(HISTOGRAM, false));
        layout.reset();
        assert!(layout.shown(HISTOGRAM));
    }

    #[test]
    fn a_move_counts_places_among_the_sections_that_show() {
        let mut layout = PanelLayout::default();
        let all = ids();
        // Hide the second section; moving the last to place 1 puts it
        // after the first shown and the hidden one, before the third.
        layout.set_shown(&all[1], false);
        layout.move_to(all.last().unwrap(), 1);
        let shown = layout.shown_sections();
        assert_eq!(shown[0], all[0]);
        assert_eq!(&shown[1], all.last().unwrap());
        assert_eq!(shown[2], all[2]);
    }

    #[test]
    fn a_saved_lut_section_moves_into_luts() {
        // Ordered and hidden with LUTs listed: the LUT goes and LUTs keep
        // their own place and state.
        let layout = PanelLayout::parse("presets,lut,light,luts", "lut");
        let arranged = layout.arranged();
        assert!(!arranged.contains(&"lut".to_owned()));
        let at = |id: &str| arranged.iter().position(|placed| placed == id);
        assert!(at("light") < at("luts"), "{arranged:?}");
        assert!(layout.shown(LUTS_HEADING));
        assert_eq!(layout.hidden_text(), "");
        let layout = PanelLayout::parse("", "lut,luts");
        assert!(!layout.shown(LUTS_HEADING));
        assert_eq!(layout.hidden_text(), "luts");
        // From before LUTs: they take the LUT's place, and hide with it.
        let layout = PanelLayout::parse("light,lut,presets", "lut");
        let arranged = layout.arranged();
        let at = |id: &str| arranged.iter().position(|placed| placed == id);
        assert!(
            at("light") < at("luts") && at("luts") < at("presets"),
            "{arranged:?}"
        );
        assert!(!layout.shown(LUTS_HEADING));
        // Saved again, it no longer names the LUT.
        assert!(!layout.order_text().split(',').any(|id| id == "lut"));
        assert_eq!(layout.hidden_text(), "luts");
        // Hidden in the default order, which may be from after LUTs: the
        // LUT goes and LUTs show.
        let layout = PanelLayout::parse("", "light,lut");
        assert!(layout.shown(LUTS_HEADING) && !layout.shown("light"));
        assert_eq!(layout.hidden_text(), "light");
        assert!(layout.order_text().is_empty());
    }

    #[test]
    fn unknown_ids_are_dropped_and_a_missing_section_takes_its_default_place() {
        let all = ids();
        // A saved order from before the last section existed, with an id
        // this version does not know.
        let saved: Vec<&str> = all[..all.len() - 1]
            .iter()
            .rev()
            .map(String::as_str)
            .chain(["gone"])
            .collect();
        let layout = PanelLayout::parse(&saved.join(","), "gone,light,light");
        let arranged = layout.arranged();
        assert_eq!(arranged.len(), all.len());
        assert!(!arranged.contains(&"gone".to_owned()));
        let at = arranged
            .iter()
            .position(|id| id == PROFILE_HEADING)
            .unwrap();
        assert_eq!(arranged[at + 1], FILM_HEADING);
        assert_eq!(layout.hidden_text(), "light");
    }
}
