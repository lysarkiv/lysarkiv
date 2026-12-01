//! The Develop panel's Colour Grading (#267): which range's sliders show
//! (Shadows, Midtones, Highlights or Global: its Hue, Saturation and
//! Luminance, beside Blending and Balance), and what the collapsed heading
//! and the range buttons say is changed. Colour wheels can follow the
//! #264 restyle; for now the ranges share one compact set of slider rows.

use std::rc::Rc;

use develop_settings::{Adjustments, CONTROLS, ControlSpec, Section};
use slint::{ComponentHandle, Model, VecModel};

use crate::{AppWindow, ColourGradingState, Editor};

/// The four ranges: their ids in views, the prefix of their controls'
/// ids (`color_grading.shadow_hue`), and their names.
pub const RANGES: [(&str, &str, &str); 4] = [
    ("shadows", "shadow_", "Shadows"),
    ("midtones", "midtone_", "Midtones"),
    ("highlights", "highlight_", "Highlights"),
    ("global", "global_", "Global"),
];

/// Which range's sliders the panel shows, by its place in [`RANGES`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GradingView(usize);

impl GradingView {
    /// Every view's id, for `develop.color_grading.view`.
    pub fn ids() -> Vec<String> {
        RANGES.iter().map(|(id, ..)| (*id).to_owned()).collect()
    }

    pub fn from_id(id: &str) -> Option<Self> {
        RANGES.iter().position(|(range, ..)| *range == id).map(Self)
    }

    pub fn id(self) -> &'static str {
        RANGES[self.0 % RANGES.len()].0
    }

    /// For a Colour Grading control: whether this view shows it, and its
    /// row's name here ("Hue" in a range; Blending and Balance by their own
    /// names, in every range). `None` for any other control.
    pub fn row(self, control: &str) -> Option<(bool, &'static str)> {
        let spec = grading_control(control)?;
        Some(match range_of(spec) {
            Some(range) => (range == self.0, channel_label(spec)),
            None => (true, spec.label),
        })
    }
}

fn grading_control(control: &str) -> Option<&'static ControlSpec> {
    CONTROLS
        .iter()
        .find(|spec| spec.section == Section::ColorGrading && spec.id.as_str() == control)
}

/// A Colour Grading control's range, `None` for Blending and Balance.
fn range_of(spec: &ControlSpec) -> Option<usize> {
    let field = spec.id.as_str().strip_prefix("color_grading.")?;
    RANGES
        .iter()
        .position(|(_, prefix, _)| field.starts_with(prefix))
}

/// "Hue", "Saturation" or "Luminance": a range's slider by its channel.
fn channel_label(spec: &ControlSpec) -> &'static str {
    let id = spec.id.as_str();
    if id.ends_with("_hue") {
        "Hue"
    } else if id.ends_with("_saturation") {
        "Saturation"
    } else {
        "Luminance"
    }
}

/// Whether `control` is a Colour Grading hue, whose slider track shows the
/// hues.
pub fn is_hue(control: &str) -> bool {
    grading_control(control).is_some_and(|spec| range_of(spec).is_some())
        && control.ends_with("_hue")
}

/// Which ranges are changed, Shadows to Global. A hue alone shows nothing,
/// so a range counts once its saturation or luminance is changed.
pub fn edited_ranges(adjustments: &Adjustments) -> [bool; 4] {
    std::array::from_fn(|range| {
        CONTROLS
            .iter()
            .filter(|spec| spec.section == Section::ColorGrading)
            .filter(|spec| range_of(spec) == Some(range) && !spec.id.as_str().ends_with("_hue"))
            .any(|spec| !spec.is_default(adjustments))
    })
}

/// What a collapsed Colour Grading heading says: the changed ranges
/// ("Shadows, Highlights"), or "" while none is.
pub fn grading_summary(adjustments: &Adjustments) -> String {
    RANGES
        .iter()
        .zip(edited_ranges(adjustments))
        .filter(|(_, edited)| *edited)
        .map(|((.., label), _)| *label)
        .collect::<Vec<_>>()
        .join(", ")
}

impl Editor {
    /// Shows a range's sliders.
    pub(crate) fn set_grading_view(&self, view: GradingView) {
        self.grading_view.set(view);
        if let Some(app) = self.app.upgrade() {
            self.sync_ui(&app);
        }
    }

    /// Colour Grading for `ui.inspect`.
    pub(crate) fn inspect_grading(&self) -> serde_json::Value {
        let edits = self.edits.borrow();
        let adjustments = &edits.document().live().adjustments;
        serde_json::json!({
            "view": self.grading_view.get().id(),
            "changed": grading_summary(adjustments),
        })
    }

    /// Mirrors the view, the changed ranges and the summary into
    /// `ColourGradingState`.
    pub(crate) fn publish_grading(&self, app: &AppWindow, adjustments: &Adjustments) {
        let state = app.global::<ColourGradingState>();
        state.set_view(self.grading_view.get().id().into());
        state.set_summary(grading_summary(adjustments).into());
        let edited = edited_ranges(adjustments);
        let model = state.get_edited();
        if model.row_count() == edited.len() {
            for (index, value) in edited.iter().enumerate() {
                if model.row_data(index) != Some(*value) {
                    model.set_row_data(index, *value);
                }
            }
        } else {
            state.set_edited(Rc::new(VecModel::from(edited.to_vec())).into());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn views_show_one_range_beside_blending_and_balance() {
        assert_eq!(GradingView::default().id(), "shadows");
        assert_eq!(GradingView::ids().len(), 4);
        assert_eq!(GradingView::from_id("global"), Some(GradingView(3)));
        assert_eq!(GradingView::from_id("teal"), None);
        let midtones = GradingView::from_id("midtones").unwrap();
        assert_eq!(
            midtones.row("color_grading.midtone_saturation"),
            Some((true, "Saturation"))
        );
        assert_eq!(
            midtones.row("color_grading.shadow_hue"),
            Some((false, "Hue"))
        );
        assert_eq!(
            midtones.row("color_grading.blending"),
            Some((true, "Blending"))
        );
        assert_eq!(
            midtones.row("color_grading.balance"),
            Some((true, "Balance"))
        );
        assert_eq!(midtones.row("color_mixer.red_hue"), None);
        // Every range control shows in exactly one view.
        for spec in CONTROLS
            .iter()
            .filter(|spec| spec.section == Section::ColorGrading)
        {
            let views = GradingView::ids()
                .iter()
                .filter_map(|id| GradingView::from_id(id))
                .filter(|view| view.row(spec.id.as_str()).is_some_and(|(shown, _)| shown))
                .count();
            let expected = if range_of(spec).is_some() { 1 } else { 4 };
            assert_eq!(views, expected, "{}", spec.id.as_str());
        }
        assert!(is_hue("color_grading.global_hue"));
        assert!(!is_hue("color_grading.global_saturation"));
        assert!(!is_hue("color_mixer.red_hue"));
    }

    #[test]
    fn the_collapsed_heading_names_the_tinted_ranges() {
        let mut adjustments = Adjustments::default();
        assert_eq!(grading_summary(&adjustments), "");
        adjustments.color_grading.shadow_hue = 200.0;
        assert_eq!(
            grading_summary(&adjustments),
            "",
            "a hue alone shows nothing"
        );
        adjustments.color_grading.shadow_saturation = 20.0;
        adjustments.color_grading.global_luminance = -10.0;
        assert_eq!(grading_summary(&adjustments), "Shadows, Global");
        assert_eq!(edited_ranges(&adjustments), [true, false, false, true]);
    }
}
