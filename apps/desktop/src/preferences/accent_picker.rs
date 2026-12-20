//! Settings' accent picker (#386): a hue strip and a saturation/brightness
//! square. While it is open, the colour under it shows live in every
//! window but is not saved; **Use** saves it as a custom accent
//! (`appearance.accent`), and **Cancel**, Escape or closing Settings shows
//! the saved accent again. A colour too dark to read is lightened, keeping
//! its hue, with a note saying why.

use std::cell::Cell;

use slint::ComponentHandle;

use crate::appearance::{Accent, MIN_CUSTOM_LUMINANCE, hex, luminance};
use crate::{AppWindow, Appearance, Commands, Palette, PreferencesState, SettingsWindow};

thread_local! {
    /// The colour shown while picking, else `None`.
    static PICK: Cell<Option<[u8; 3]>> = const { Cell::new(None) };
    /// The saved accent, which Cancel shows again.
    static SAVED: Cell<Accent> = const { Cell::new(Accent::Theme) };
}

/// The accent to show for the saved one: the colour being picked, if any.
pub(super) fn shown(saved: Accent) -> Accent {
    SAVED.set(saved);
    PICK.get().map_or(saved, Accent::Custom)
}

pub(super) fn picking() -> bool {
    PICK.get().is_some()
}

/// Ends picking without saving, showing the saved accent again.
pub(super) fn cancel(app: &AppWindow) {
    if PICK.take().is_none() {
        return;
    }
    show(app, SAVED.get());
    super::with_window(|window| {
        window.global::<PreferencesState>().set_picking(false);
    });
}

fn show(app: &AppWindow, accent: Accent) {
    accent.show(&app.global::<Appearance>());
    super::with_window(|window| accent.show(&window.global::<Appearance>()));
}

/// Wires the picker's callbacks in `window`.
pub(super) fn install(app: &AppWindow, window: &SettingsWindow) {
    let state = window.global::<PreferencesState>();
    let (weak, settings) = (app.as_weak(), window.as_weak());
    state.on_pick_started(move || {
        let (Some(app), Some(settings)) = (weak.upgrade(), settings.upgrade()) else {
            return;
        };
        let colour = settings.global::<Palette>().get_accent();
        let [hue, saturation, value] = to_hsv([colour.red(), colour.green(), colour.blue()]);
        let state = settings.global::<PreferencesState>();
        state.set_pick_hue(hue);
        state.set_pick_saturation(saturation);
        state.set_pick_value(value);
        state.set_accent_problem(Default::default());
        state.set_picking(true);
        pick(&app, &settings);
    });
    let (weak, settings) = (app.as_weak(), window.as_weak());
    state.on_picked(move || {
        if let (Some(app), Some(settings)) = (weak.upgrade(), settings.upgrade()) {
            pick(&app, &settings);
        }
    });
    let weak = app.as_weak();
    state.on_pick_finished(move |keep| {
        let Some(app) = weak.upgrade() else { return };
        let chosen = PICK.get();
        cancel(&app);
        // Saved through the command, which shows it in every window.
        if keep && let Some(rgb) = chosen {
            let params = serde_json::json!({ "name": hex(rgb) });
            app.global::<Commands>()
                .invoke_run("appearance.accent".into(), params.to_string().into());
        }
    });
}

/// Shows the picker's colour, lightened if needed, live.
fn pick(app: &AppWindow, settings: &SettingsWindow) {
    let state = settings.global::<PreferencesState>();
    let (hue, saturation, value) = (
        state.get_pick_hue(),
        state.get_pick_saturation(),
        state.get_pick_value(),
    );
    let wanted = from_hsv(hue, saturation, value);
    let rgb = readable(hue, saturation, value);
    PICK.set(Some(rgb));
    show(app, Accent::Custom(rgb));
    state.set_pick_colour(hex(rgb).into());
    state.set_pick_note(if rgb == wanted {
        Default::default()
    } else {
        format!(
            "Lightened to {}: {} is too dark to read on the dark panels.",
            hex(rgb),
            hex(wanted)
        )
        .into()
    });
}

/// A colour from hue (degrees), saturation and brightness (0 to 1).
pub fn from_hsv(hue: f32, saturation: f32, value: f32) -> [u8; 3] {
    let hue = hue.rem_euclid(360.0) / 60.0;
    let (saturation, value) = (saturation.clamp(0.0, 1.0), value.clamp(0.0, 1.0));
    let chroma = value * saturation;
    let x = chroma * (1.0 - (hue.rem_euclid(2.0) - 1.0).abs());
    let (r, g, b) = match hue as u8 {
        0 => (chroma, x, 0.0),
        1 => (x, chroma, 0.0),
        2 => (0.0, chroma, x),
        3 => (0.0, x, chroma),
        4 => (x, 0.0, chroma),
        _ => (chroma, 0.0, x),
    };
    let m = value - chroma;
    [r, g, b].map(|channel| ((channel + m) * 255.0).round() as u8)
}

/// Hue (degrees), saturation and brightness (0 to 1) of a colour.
pub fn to_hsv(rgb: [u8; 3]) -> [f32; 3] {
    let [r, g, b] = rgb.map(|channel| f32::from(channel) / 255.0);
    let max = r.max(g).max(b);
    let chroma = max - r.min(g).min(b);
    let hue = if chroma == 0.0 {
        0.0
    } else if max == r {
        60.0 * ((g - b) / chroma).rem_euclid(6.0)
    } else if max == g {
        60.0 * ((b - r) / chroma + 2.0)
    } else {
        60.0 * ((r - g) / chroma + 4.0)
    };
    let saturation = if max == 0.0 { 0.0 } else { chroma / max };
    [hue, saturation, max]
}

/// The colour of `hue`, `saturation` and `value`, or the nearest one of
/// that hue light enough for a custom accent ([`MIN_CUSTOM_LUMINANCE`]):
/// brighter first, then paler. It works from the picker's own values, not
/// a rounded colour, so a near-black pick keeps its hue.
pub fn readable(hue: f32, saturation: f32, value: f32) -> [u8; 3] {
    let reads = |rgb: [u8; 3]| luminance(rgb) >= MIN_CUSTOM_LUMINANCE;
    let (saturation, value) = (saturation.clamp(0.0, 1.0), value.clamp(0.0, 1.0));
    let rgb = from_hsv(hue, saturation, value);
    if reads(rgb) {
        return rgb;
    }
    // The least `t` in [0, 1] that reads, given that 1 does.
    let least = |colour: &dyn Fn(f32) -> [u8; 3]| {
        let (mut low, mut high) = (0.0f32, 1.0f32);
        for _ in 0..24 {
            let middle = (low + high) / 2.0;
            if reads(colour(middle)) {
                high = middle;
            } else {
                low = middle;
            }
        }
        colour(high)
    };
    if reads(from_hsv(hue, saturation, 1.0)) {
        least(&|t| from_hsv(hue, saturation, value + t * (1.0 - value)))
    } else {
        least(&|t| from_hsv(hue, saturation * (1.0 - t), 1.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hsv_round_trips_and_dark_colours_are_lightened_in_their_hue() {
        for rgb in [
            [0xff, 0x00, 0x00],
            [0x8f, 0xb4, 0xff],
            [0xd5, 0xff, 0x58],
            [0x12, 0x34, 0x56],
            [0x80, 0x80, 0x80],
        ] {
            let [h, s, v] = to_hsv(rgb);
            assert_eq!(from_hsv(h, s, v), rgb);
        }
        assert_eq!(from_hsv(360.0, 1.0, 1.0), [0xff, 0x00, 0x00]);
        assert_eq!(from_hsv(-120.0, 1.0, 1.0), [0x00, 0x00, 0xff]);

        let light = [0xff, 0xc0, 0xa0];
        let [h, s, v] = to_hsv(light);
        assert_eq!(readable(h, s, v), light);
        for dark in [[0x20, 0x20, 0x20], [0x40, 0x10, 0x10], [0x00, 0x00, 0xff]] {
            let [h, s, v] = to_hsv(dark);
            let lifted = readable(h, s, v);
            assert!(Accent::parse(&hex(lifted)).is_ok(), "{}", hex(lifted));
            let (hue, lifted_hue) = (to_hsv(dark)[0], to_hsv(lifted)[0]);
            assert!((hue - lifted_hue).abs() < 3.0, "{dark:?} → {lifted:?}");
            // Only as light as it needs to be.
            let [h, s, v] = to_hsv(lifted);
            assert!(
                luminance(from_hsv(h, s, v - 0.02)) < MIN_CUSTOM_LUMINANCE
                    || luminance(from_hsv(h, (s + 0.02).min(1.0), v)) < MIN_CUSTOM_LUMINANCE,
                "{lifted:?}"
            );
        }
        // Pure blue is too dark even at full brightness: it gets paler.
        let blue = readable(240.0, 1.0, 1.0);
        assert_eq!(blue[2], 0xff);
        assert!(blue[0] > 0 && blue[0] == blue[1], "{blue:?}");
    }

    #[test]
    fn a_near_black_pick_keeps_its_hue() {
        // At brightness 0 every hue is black, and just above it rounding
        // moves the hue (H30 S1 V0.01 is #030100, hue 20): the lightened
        // colour still follows the picker's hue.
        for hue in [0.0, 30.0, 95.0, 180.0, 270.0, 330.0] {
            for value in [0.0, 0.01, 0.03] {
                let lifted = readable(hue, 1.0, value);
                assert!(luminance(lifted) >= MIN_CUSTOM_LUMINANCE, "{lifted:?}");
                let [lifted_hue, saturation, _] = to_hsv(lifted);
                let off = (lifted_hue - hue).rem_euclid(360.0);
                assert!(off.min(360.0 - off) < 3.0, "H{hue} V{value} → {lifted:?}");
                assert!(saturation > 0.2, "H{hue} V{value} → {lifted:?}");
            }
        }
        // A grey pick stays grey.
        let grey = readable(30.0, 0.0, 0.0);
        assert!(grey[0] == grey[1] && grey[1] == grey[2], "{grey:?}");
    }
}
