//! The Develop panel's Colour Mixer (#249): which of its 24 sliders show
//! (one band's Hue, Saturation and Luminance, or one of them for every
//! band), what its and Calibration's collapsed headings say, and the target
//! adjustment tool, which changes the bands under the pointer as it is
//! dragged up or down on the photo.

use std::rc::Rc;

use develop_settings::{Adjustments, CONTROLS, ControlSpec, Section};
use image_domain::ColourMixer;
use slint::{ComponentHandle, Model, VecModel};

use crate::edits::{Change, EditController};
use crate::{AppWindow, ColourMixerState, Editor};

/// The eight bands, red to magenta: their ids in control ids and views, and
/// their names.
pub const BANDS: [(&str, &str); 8] = [
    ("red", "Red"),
    ("orange", "Orange"),
    ("yellow", "Yellow"),
    ("green", "Green"),
    ("aqua", "Aqua"),
    ("blue", "Blue"),
    ("purple", "Purple"),
    ("magenta", "Magenta"),
];

/// One of a band's three sliders.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Channel {
    Hue,
    Saturation,
    Luminance,
}

impl Channel {
    pub const ALL: [Self; 3] = [Self::Hue, Self::Saturation, Self::Luminance];

    pub const fn id(self) -> &'static str {
        match self {
            Self::Hue => "hue",
            Self::Saturation => "saturation",
            Self::Luminance => "luminance",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Hue => "Hue",
            Self::Saturation => "Saturation",
            Self::Luminance => "Luminance",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|channel| channel.id() == id)
    }
}

/// Which of the mixer's sliders the panel shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MixerView {
    /// One band's Hue, Saturation and Luminance (the swatch row's choice),
    /// by its place in [`BANDS`].
    Band(usize),
    /// One slider of every band (H, S or L).
    All(Channel),
}

impl Default for MixerView {
    fn default() -> Self {
        Self::Band(0)
    }
}

impl MixerView {
    /// Every view's id, for `develop.color_mixer.view`.
    pub fn ids() -> Vec<String> {
        BANDS
            .iter()
            .map(|(id, _)| (*id).to_owned())
            .chain(Channel::ALL.iter().map(|channel| channel.id().to_owned()))
            .collect()
    }

    pub fn from_id(id: &str) -> Option<Self> {
        if let Some(band) = BANDS.iter().position(|(band, _)| *band == id) {
            return Some(Self::Band(band));
        }
        Channel::from_id(id).map(Self::All)
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::Band(band) => BANDS[band % BANDS.len()].0,
            Self::All(channel) => channel.id(),
        }
    }

    /// For a Colour Mixer control: whether this view shows it, and its
    /// row's name here ("Saturation" in a band, "Blue" across the bands).
    /// `None` for any other control.
    pub fn row(self, control: &str) -> Option<(bool, &'static str)> {
        let (band, channel) = split(control)?;
        Some(match self {
            Self::Band(shown) => (shown == band, channel.label()),
            Self::All(shown) => (shown == channel, BANDS[band].1),
        })
    }
}

/// A Colour Mixer control id's band and channel.
fn split(control: &str) -> Option<(usize, Channel)> {
    let (band, channel) = control.strip_prefix("color_mixer.")?.rsplit_once('_')?;
    Some((
        BANDS.iter().position(|(id, _)| *id == band)?,
        Channel::from_id(channel)?,
    ))
}

/// The registry control of `band`'s `channel`.
fn control(band: usize, channel: Channel) -> &'static ControlSpec {
    CONTROLS
        .iter()
        .find(|spec| split(spec.id.as_str()) == Some((band, channel)))
        .expect("the registry has every band's three sliders")
}

/// Which bands are changed, red to magenta.
pub fn edited_bands(adjustments: &Adjustments) -> [bool; 8] {
    std::array::from_fn(|band| {
        Channel::ALL
            .iter()
            .any(|channel| !control(band, *channel).is_default(adjustments))
    })
}

/// The changed bands ("Red, Blue"; for `ui.inspect`), or "" while none
/// is.
pub fn mixer_summary(adjustments: &Adjustments) -> String {
    let edited = edited_bands(adjustments);
    if edited.iter().all(|band| *band) {
        return "All bands".to_owned();
    }
    BANDS
        .iter()
        .zip(edited)
        .filter(|(_, edited)| *edited)
        .map(|((_, label), _)| *label)
        .collect::<Vec<_>>()
        .join(", ")
}

/// What a collapsed Calibration heading says: "Shadows" for a changed
/// Shadows Tint and each changed primary ("Shadows, Red, Green"), or "".
pub fn calibration_summary(adjustments: &Adjustments) -> String {
    let changed = |prefix: &str| {
        CONTROLS
            .iter()
            .filter(|spec| spec.section == Section::Calibration)
            .filter(|spec| spec.id.as_str()["calibration.".len()..].starts_with(prefix))
            .any(|spec| !spec.is_default(adjustments))
    };
    [
        ("shadows", "Shadows"),
        ("red", "Red"),
        ("green", "Green"),
        ("blue", "Blue"),
    ]
    .into_iter()
    .filter(|(prefix, _)| changed(prefix))
    .map(|(_, label)| label)
    .collect::<Vec<_>>()
    .join(", ")
}

/// How far a target drag moves the band under the pointer: slider units
/// per logical point, so 200 points span the whole −100…+100.
pub const TARGET_UNITS_PER_POINT: f64 = 0.5;

/// A target adjustment (#249): the colour under the pointer weighs the
/// bands it lies between, and the drag moves `channel` of each by its
/// weight, the nearer band fully.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TargetDrag {
    channel: Channel,
    weights: [f32; 8],
    start: [f32; 8],
    /// Where the press was, in logical points down the viewport.
    start_y: f64,
}

impl TargetDrag {
    /// A drag of `channel` from a press at `start_y` on `rgb` (the working
    /// colour there, before Calibration), or `None` for a neutral colour,
    /// which no band holds.
    pub fn new(
        channel: Channel,
        adjustments: &Adjustments,
        rgb: [f32; 3],
        start_y: f64,
    ) -> Option<Self> {
        // The mixer sees the colour after Calibration.
        let rgb = adjustments.calibration.calibration().apply(rgb);
        let weights = ColourMixer::band_weights(rgb);
        let strongest = weights.iter().copied().fold(0.0_f32, f32::max);
        if strongest <= 0.0 {
            return None;
        }
        Some(Self {
            channel,
            weights: weights.map(|weight| weight / strongest),
            start: std::array::from_fn(|band| control(band, channel).get(adjustments)),
            start_y,
        })
    }

    /// The sliders `amount` units from where the drag started, each band by
    /// its weight, in whole units within the sliders' range.
    pub fn adjusted(&self, amount: f32) -> Vec<(&'static str, f32)> {
        (0..BANDS.len())
            .filter(|band| self.weights[*band] > 0.0)
            .map(|band| {
                let spec = control(band, self.channel);
                let value = (self.start[band] + amount * self.weights[band])
                    .round()
                    .clamp(spec.minimum, spec.maximum);
                (spec.id.as_str(), value)
            })
            .collect()
    }

    /// The sliders with the pointer at `y` (logical points): up raises.
    pub fn at(&self, y: f64) -> Vec<(&'static str, f32)> {
        self.adjusted(((self.start_y - y) * TARGET_UNITS_PER_POINT) as f32)
    }

    /// The step's history label: "Saturation (Target)".
    pub fn label(&self) -> String {
        format!("{} (Target)", self.channel.label())
    }
}

/// The mixer's panel state for the app session: the view, and the target
/// tool's channel, whether it is armed, and its drag.
#[derive(Debug)]
pub struct MixerUi {
    pub view: MixerView,
    /// What the target tool changes: the channel last shown across the
    /// bands, Saturation at first.
    pub channel: Channel,
    pub targeting: bool,
    pub drag: Option<TargetDrag>,
}

impl Default for MixerUi {
    fn default() -> Self {
        Self {
            view: MixerView::default(),
            channel: Channel::Saturation,
            targeting: false,
            drag: None,
        }
    }
}

impl Editor {
    /// Shows a band's sliders, or one slider of every band. Showing a band
    /// ends the target tool, which works across the bands.
    pub(crate) fn set_mixer_view(&self, view: MixerView) {
        let ended = match view {
            MixerView::All(_) => None,
            _ => self.cancel_mixer_drag(),
        };
        {
            let mut mixer = self.mixer.borrow_mut();
            mixer.view = view;
            match view {
                MixerView::All(channel) => mixer.channel = channel,
                _ => mixer.targeting = false,
            }
        }
        self.show_mixer_change(ended);
    }

    /// Drops a target drag in progress, and its preview with it, so its
    /// values neither stay on the photo nor ride along with the next step.
    /// The change, if there was a drag.
    pub(crate) fn cancel_mixer_drag(&self) -> Option<Change> {
        self.mixer.borrow_mut().drag.take()?;
        Some(self.edits.borrow_mut().cancel_preview())
    }

    /// Renders a dropped drag's change, or else just mirrors the panel.
    fn show_mixer_change(&self, ended: Option<Change>) {
        match ended {
            Some(change) => self.apply(Ok(change)),
            None => {
                if let Some(app) = self.app.upgrade() {
                    self.sync_ui(&app);
                }
            }
        }
    }

    /// Arms or disarms the target adjustment tool. Armed, the panel shows
    /// its channel across the bands, and the white balance eyedropper ends.
    pub(crate) fn set_mixer_target(&self, on: bool) {
        let on = on && !self.edits.borrow().black_white_enabled();
        let ended = self.cancel_mixer_drag();
        {
            let mut mixer = self.mixer.borrow_mut();
            mixer.targeting = on;
            if on {
                mixer.view = MixerView::All(mixer.channel);
            }
        }
        if on {
            self.develop.set_picking(false);
            self.set_curve_targeting(false);
        }
        self.show_mixer_change(ended);
    }

    pub(crate) fn mixer_targeting(&self) -> bool {
        self.mixer.borrow().targeting
    }

    /// Changes the target channel of the bands holding the colour around
    /// `as_shot` (fractions of the as-shot frame) by `amount` slider units,
    /// as one step: the target tool's drag without the pointer.
    pub(crate) fn mixer_target_adjust(
        &self,
        channel: Channel,
        as_shot: (f64, f64),
        amount: f32,
    ) -> Result<(), String> {
        let rgb = self.develop.pick_mask_colour(as_shot)?;
        let drag = {
            let edits = self.edits.borrow();
            TargetDrag::new(channel, &edits.document().committed().adjustments, rgb, 0.0)
        }
        .ok_or(NEUTRAL)?;
        self.finish_crop();
        self.cancel_mixer_drag();
        let change = {
            let mut edits = self.edits.borrow_mut();
            edits.cancel_preview();
            match edits.preview_controls(&drag.adjusted(amount)) {
                Ok(_) => Ok(edits.commit(&drag.label())),
                Err(error) => Err(error),
            }
        };
        self.apply(change);
        Ok(())
    }

    /// A press on the photo while targeting: whether the tool takes it.
    fn mixer_pointer_down(&self, screen: (f64, f64)) -> bool {
        self.develop.hover(screen);
        let Some((app, frame)) = self.app.upgrade().zip(self.mask_frame()) else {
            return false;
        };
        app.invoke_focus_current();
        let size = frame.size();
        let Some(at) = frame
            .to_as_shot(screen)
            .map(|(x, y)| (x / size.0, y / size.1))
        else {
            return false;
        };
        let scale = f64::from(app.window().scale_factor());
        let channel = self.mixer.borrow().channel;
        let picked = self.develop.pick_mask_colour(at).and_then(|rgb| {
            let edits = self.edits.borrow();
            TargetDrag::new(
                channel,
                &edits.document().committed().adjustments,
                rgb,
                screen.1 / scale,
            )
            .ok_or_else(|| NEUTRAL.to_owned())
        });
        match picked {
            Ok(drag) => {
                self.finish_crop();
                self.mixer.borrow_mut().drag = Some(drag);
                true
            }
            Err(error) => {
                app.set_status_label(error.into());
                // Taken all the same: the press does not pan.
                true
            }
        }
    }

    pub(crate) fn mixer_pointer_move(&self, screen: (f64, f64)) {
        let Some(drag) = self.mixer.borrow().drag else {
            return;
        };
        if self.edits.borrow().black_white_enabled() {
            // Black & white came on mid-drag: the mixer is off.
            let ended = self.cancel_mixer_drag();
            self.show_mixer_change(ended);
            return;
        }
        let scale = self
            .app
            .upgrade()
            .map_or(1.0, |app| f64::from(app.window().scale_factor()));
        let change = self
            .edits
            .borrow_mut()
            .preview_controls(&drag.at(screen.1 / scale));
        self.apply(change);
    }

    pub(crate) fn mixer_pointer_up(&self, screen: (f64, f64)) {
        self.mixer_pointer_move(screen);
        let Some(drag) = self.mixer.borrow_mut().drag.take() else {
            return;
        };
        let change = self.edits.borrow_mut().commit(&drag.label());
        self.apply(Ok(change));
    }

    /// The mixer for `ui.inspect`.
    pub(crate) fn inspect_mixer(&self) -> serde_json::Value {
        let edits = self.edits.borrow();
        let adjustments = &edits.document().live().adjustments;
        let mixer = self.mixer.borrow();
        serde_json::json!({
            "view": mixer.view.id(),
            "target": {
                "armed": mixer.targeting,
                "channel": mixer.channel.id(),
                "dragging": mixer.drag.is_some(),
            },
            "available": !adjustments.black_white.enabled,
            "changed": mixer_summary(adjustments),
            "calibration_changed": calibration_summary(adjustments),
        })
    }

    /// Mirrors the mixer's view, changed bands, summaries and target tool
    /// into `ColourMixerState`.
    pub(crate) fn publish_mixer(&self, app: &AppWindow, edits: &EditController) {
        let adjustments = &edits.document().live().adjustments;
        let available = !adjustments.black_white.enabled;
        let mut mixer = self.mixer.borrow_mut();
        if !available {
            // A drag in progress ends at its next move, which can drop its
            // preview (`edits` is borrowed here).
            mixer.targeting = false;
        }
        let state = app.global::<ColourMixerState>();
        state.set_view(mixer.view.id().into());
        state.set_channel(mixer.channel.id().into());
        state.set_targeting(mixer.targeting);
        state.set_available(available);
        state.set_calibration_summary(calibration_summary(adjustments).into());
        let edited = edited_bands(adjustments);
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

const NEUTRAL: &str = "that colour is neutral: the Colour Mixer has no band to change";

/// Connects `ColourMixerState`'s pointer callbacks.
pub fn install(app: &AppWindow, editor: &Rc<Editor>) {
    let state = app.global::<ColourMixerState>();
    let weak = Rc::downgrade(editor);
    state.on_pointer_down(move |x, y| {
        weak.upgrade()
            .is_some_and(|editor| editor.mixer_pointer_down((f64::from(x), f64::from(y))))
    });
    let weak = Rc::downgrade(editor);
    state.on_pointer_move(move |x, y| {
        if let Some(editor) = weak.upgrade() {
            editor.mixer_pointer_move((f64::from(x), f64::from(y)));
        }
    });
    let weak = Rc::downgrade(editor);
    state.on_pointer_up(move |x, y| {
        if let Some(editor) = weak.upgrade() {
            editor.mixer_pointer_up((f64::from(x), f64::from(y)));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn views_name_and_filter_the_mixer_rows() {
        assert_eq!(MixerView::default().id(), "red");
        assert_eq!(MixerView::from_id("blue"), Some(MixerView::Band(5)));
        assert_eq!(MixerView::from_id("red"), Some(MixerView::Band(0)));
        assert_eq!(
            MixerView::from_id("luminance"),
            Some(MixerView::All(Channel::Luminance))
        );
        assert_eq!(MixerView::from_id("teal"), None);
        assert_eq!(MixerView::ids().len(), 11);

        let blue = MixerView::Band(5);
        assert_eq!(
            blue.row("color_mixer.blue_saturation"),
            Some((true, "Saturation"))
        );
        assert_eq!(blue.row("color_mixer.red_hue"), Some((false, "Hue")));
        let hue = MixerView::All(Channel::Hue);
        assert_eq!(hue.row("color_mixer.aqua_hue"), Some((true, "Aqua")));
        assert_eq!(hue.row("color_mixer.aqua_luminance"), Some((false, "Aqua")));
        assert_eq!(hue.row("light.exposure"), None);
        assert_eq!(hue.row("calibration.red_hue"), None);
        // Every mixer control is shown by exactly one band and one channel.
        for spec in CONTROLS
            .iter()
            .filter(|spec| spec.section == Section::ColorMixer)
        {
            let views = MixerView::ids()
                .iter()
                .filter_map(|id| MixerView::from_id(id))
                .filter(|view| view.row(spec.id.as_str()).is_some_and(|(shown, _)| shown))
                .count();
            assert_eq!(views, 2, "{}", spec.id.as_str());
        }
    }

    #[test]
    fn collapsed_headings_name_what_is_changed() {
        let mut adjustments = Adjustments::default();
        assert_eq!(mixer_summary(&adjustments), "");
        assert_eq!(calibration_summary(&adjustments), "");
        adjustments.color_mixer.red_hue = 10.0;
        adjustments.color_mixer.blue_luminance = -20.0;
        adjustments.calibration.shadows_tint = 5.0;
        adjustments.calibration.green_saturation = 5.0;
        assert_eq!(mixer_summary(&adjustments), "Red, Blue");
        assert_eq!(calibration_summary(&adjustments), "Shadows, Green");
        assert_eq!(
            edited_bands(&adjustments),
            [true, false, false, false, false, true, false, false]
        );
        for band in 0..8 {
            control(band, Channel::Saturation)
                .set(&mut adjustments, 5.0)
                .unwrap();
        }
        assert_eq!(mixer_summary(&adjustments), "All bands");
    }

    #[test]
    fn a_target_drag_moves_the_bands_under_the_pointer_by_their_weight() {
        let mut adjustments = Adjustments::default();
        adjustments.color_mixer.blue_saturation = 10.0;
        // A pure blue: only the blue band.
        let drag = TargetDrag::new(Channel::Saturation, &adjustments, [0.05, 0.05, 0.8], 100.0)
            .expect("blue is a colour");
        let moved = drag.at(60.0);
        assert_eq!(moved, vec![("color_mixer.blue_saturation", 30.0)]);
        assert_eq!(drag.at(140.0), vec![("color_mixer.blue_saturation", -10.0)]);
        assert_eq!(
            drag.at(-1000.0),
            vec![("color_mixer.blue_saturation", 100.0)]
        );
        assert_eq!(drag.label(), "Saturation (Target)");

        // Between red and orange: both move, the nearer fully.
        let drag =
            TargetDrag::new(Channel::Hue, &adjustments, [0.8, 0.2, 0.1], 0.0).expect("a colour");
        let moved = drag.adjusted(40.0);
        assert_eq!(moved.len(), 2, "{moved:?}");
        assert!(moved.iter().any(|(_, value)| *value == 40.0), "{moved:?}");
        assert!(moved.iter().all(|(id, value)| {
            (id.ends_with("red_hue") || id.ends_with("orange_hue")) && *value > 0.0
        }));

        assert_eq!(
            TargetDrag::new(Channel::Hue, &adjustments, [0.3, 0.3, 0.3], 0.0),
            None
        );
    }
}
