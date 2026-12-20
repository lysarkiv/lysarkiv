//! The Develop panel's histogram and clipping indicators (#144).
//!
//! The counts come from the presented viewport frame (see
//! [`preview_service::develop::DevelopView::histogram`]); this module makes
//! the plot outlines and words the clipping triangles.

use std::fmt::Write;

use preview_service::develop::FrameHistogram;
use serde_json::{Value, json};
use slint::{Rgba8Pixel, SharedString};
use viewport_renderer::{ClippingOverlay, HISTOGRAM_BINS, Histogram};

use crate::{HistogramPaths, Palette};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Colour,
    Luminance,
    Parade,
}

impl Mode {
    pub const NAMES: [&str; 3] = ["colour", "luminance", "parade"];

    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "colour" => Some(Self::Colour),
            "luminance" => Some(Self::Luminance),
            "parade" => Some(Self::Parade),
            _ => None,
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Colour => "colour",
            Self::Luminance => "luminance",
            Self::Parade => "parade",
        }
    }
}

pub fn clipping_colours(palette: &Palette<'_>) -> [Rgba8Pixel; 3] {
    [
        palette.get_clipping_red(),
        palette.get_clipping_green(),
        palette.get_clipping_blue(),
    ]
    .map(|colour| Rgba8Pixel {
        r: colour.red(),
        g: colour.green(),
        b: colour.blue(),
        a: colour.alpha(),
    })
}

/// `colours` added together, per component and saturating; the most
/// opaque alpha. Transparent when there are none.
fn added(colours: impl IntoIterator<Item = Rgba8Pixel>) -> Rgba8Pixel {
    colours
        .into_iter()
        .fold(Rgba8Pixel::default(), |sum, colour| Rgba8Pixel {
            r: sum.r.saturating_add(colour.r),
            g: sum.g.saturating_add(colour.g),
            b: sum.b.saturating_add(colour.b),
            a: sum.a.max(colour.a),
        })
}

const LAST: usize = HISTOGRAM_BINS - 1;
const BASE: u16 = 1000;
const TOP: u16 = 60;
type Counts = [f32; HISTOGRAM_BINS];

fn smooth(bins: &[u32; HISTOGRAM_BINS]) -> Counts {
    // Keep the clipping spikes at the edges instead of smoothing them
    // into the neighbouring tones.
    let mut padded = [0.0; HISTOGRAM_BINS + 4];
    for (sample, &count) in padded[3..LAST + 2].iter_mut().zip(&bins[1..LAST]) {
        *sample = count as f32;
    }
    let mut result = [0.0; HISTOGRAM_BINS];
    for (sample, window) in result.iter_mut().zip(padded.windows(5)) {
        *sample = window[0] + 4.0 * window[1] + 6.0 * window[2] + 4.0 * window[3] + window[4];
    }
    result[0] = 16.0 * bins[0] as f32;
    result[LAST] = 16.0 * bins[LAST] as f32;
    result
}

fn peak(counts: &Counts) -> f32 {
    counts[1..LAST].iter().copied().fold(1.0, f32::max)
}

fn levels(counts: &Counts, peak: f32) -> [u16; HISTOGRAM_BINS] {
    let scale = f32::from(BASE - TOP) / peak;
    counts.map(|count| BASE - (count * scale).min(f32::from(BASE - TOP)).round() as u16)
}

// SVG path in a 255 × 1000 viewbox. Keep only the ends of flat runs.
fn area(levels: [u16; HISTOGRAM_BINS]) -> SharedString {
    let mut path = String::with_capacity(2048);
    write!(path, "M0 {BASE}V{}L", levels[0]).expect("write to string");
    for x in 1..LAST {
        if levels[x - 1] != levels[x] || levels[x] != levels[x + 1] {
            write!(path, "{x} {} ", levels[x]).expect("write to string");
        }
    }
    write!(path, "{LAST} {}V{BASE}Z", levels[LAST]).expect("write to string");
    path.into()
}

pub fn paths(histogram: &Histogram) -> HistogramPaths {
    let [red, green, blue, luminance] = histogram.channels().map(smooth);
    let rgb_peak = peak(&red).max(peak(&green)).max(peak(&blue));
    let [red, green, blue] = [&red, &green, &blue].map(|counts| levels(counts, rgb_peak));
    // Y grows downwards: the lowest of the three curves bounds their
    // shared area. A pale fill there keeps neutral tones neutral.
    let overlap = std::array::from_fn(|i| red[i].max(green[i]).max(blue[i]));
    HistogramPaths {
        red: area(red),
        green: area(green),
        blue: area(blue),
        overlap: area(overlap),
        luminance: area(levels(&luminance, peak(&luminance))),
    }
}

/// One clipping triangle: whether any channel clips on its side, the
/// clipping channels' colours added together (white when all three clip),
/// and its words for the accessibility tree and the tooltip.
#[derive(Clone, Debug, PartialEq)]
pub struct Indicator {
    pub clipped: bool,
    pub colour: Rgba8Pixel,
    pub label: String,
}

/// The indicator for `counts` (red, green, blue pixels at the clipping
/// code) of `pixels`, lit in `colours`: `side` is "Highlight" or
/// "Shadow".
pub fn indicator(
    side: &str,
    counts: [u32; 3],
    pixels: u64,
    colours: &[Rgba8Pixel; 3],
) -> Indicator {
    const NAMES: [&str; 3] = ["red", "green", "blue"];
    let clipping: Vec<usize> = (0..3).filter(|&channel| counts[channel] > 0).collect();
    let colour = added(clipping.iter().map(|&channel| colours[channel]));
    let label = if clipping.is_empty() {
        format!("{side} clipping: none")
    } else {
        let parts: Vec<String> = clipping
            .iter()
            .map(|&channel| {
                let share = 100.0 * f64::from(counts[channel]) / pixels.max(1) as f64;
                format!("{} {share:.2} %", NAMES[channel])
            })
            .collect();
        format!("{side} clipping: {}", parts.join(", "))
    };
    Indicator {
        clipped: !clipping.is_empty(),
        colour,
        label,
    }
}

/// The channels clipping at one end, by name, for the control channel.
pub fn clipped_channels(counts: [u32; 3]) -> Vec<&'static str> {
    ["red", "green", "blue"]
        .into_iter()
        .zip(counts)
        .filter(|(_, count)| *count > 0)
        .map(|(name, _)| name)
        .collect()
}

/// `view.clipping`'s sides: `both`, `highlights` or `shadows`.
pub fn parse_side(name: &str) -> Option<ClippingOverlay> {
    match name {
        "both" => Some(ClippingOverlay::BOTH),
        "highlights" => Some(ClippingOverlay {
            highlights: true,
            shadows: false,
        }),
        "shadows" => Some(ClippingOverlay {
            highlights: false,
            shadows: true,
        }),
        _ => None,
    }
}

/// `overlay` with `side`'s sides switched on (`shown`) or off.
pub const fn switched(
    overlay: ClippingOverlay,
    side: ClippingOverlay,
    shown: bool,
) -> ClippingOverlay {
    ClippingOverlay {
        highlights: if side.highlights {
            shown
        } else {
            overlay.highlights
        },
        shadows: if side.shadows { shown } else { overlay.shadows },
    }
}

/// What a toggle of `side` (J, a triangle click) shows next: off if any
/// of its sides shows, else all of them.
pub const fn toggled(overlay: ClippingOverlay, side: ClippingOverlay) -> ClippingOverlay {
    let showing = (side.highlights && overlay.highlights) || (side.shadows && overlay.shadows);
    switched(overlay, side, !showing)
}

/// A coarse summary of `counts` for the control channel: `bins` sums of
/// equal runs of codes.
pub fn coarse(counts: &[u32; HISTOGRAM_BINS], bins: usize) -> Vec<u64> {
    counts
        .chunks(HISTOGRAM_BINS / bins)
        .map(|run| run.iter().copied().map(u64::from).sum())
        .collect()
}

/// The control channel's view of `frame` (`ui.inspect`'s `histogram`):
/// pixels, means, clipping per channel and 16 coarse bins per channel;
/// `null` while the panel shows none.
pub fn report(frame: Option<&FrameHistogram>) -> Value {
    let Some(frame) = frame else {
        return Value::Null;
    };
    let counts = &frame.histogram;
    let [red, green, blue, luminance] = counts.means();
    let side = |clipped: [u32; 3]| {
        json!({
            "counts": clipped,
            "channels": clipped_channels(clipped),
        })
    };
    json!({
        "pixels": counts.pixels(),
        "frame": frame.key.identity.to_string(),
        "serial": frame.serial,
        "means": {
            "red": red,
            "green": green,
            "blue": blue,
            "luminance": luminance,
        },
        "highlights": side(counts.highlights()),
        "shadows": side(counts.shadows()),
        "bins": {
            "red": coarse(&counts.red, 16),
            "green": coarse(&counts.green, 16),
            "blue": coarse(&counts.blue, 16),
            "luminance": coarse(&counts.luminance, 16),
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const COLOURS: [Rgba8Pixel; 3] = [
        Rgba8Pixel::new(255, 0, 0, 255),
        Rgba8Pixel::new(0, 255, 0, 255),
        Rgba8Pixel::new(0, 0, 255, 255),
    ];

    #[test]
    fn toggles_switch_a_side_or_both() {
        let off = ClippingOverlay::OFF;
        let both = ClippingOverlay::BOTH;
        let highlights = parse_side("highlights").unwrap();
        let shadows = parse_side("shadows").unwrap();
        assert_eq!(toggled(off, both), both);
        assert_eq!(toggled(both, both), off);
        assert_eq!(toggled(highlights, both), off, "J turns a lit side off");
        assert_eq!(toggled(off, highlights), highlights);
        assert_eq!(toggled(highlights, shadows), both);
        assert_eq!(toggled(both, shadows), highlights);
        assert_eq!(switched(highlights, shadows, false), highlights);
        assert_eq!(switched(off, both, true), both);
        assert!(parse_side("middle").is_none());
    }

    #[test]
    fn indicators_name_the_clipping_channels() {
        let none = indicator("Highlight", [0, 0, 0], 100, &COLOURS);
        assert!(!none.clipped);
        assert_eq!(none.label, "Highlight clipping: none");
        let red = indicator("Highlight", [5, 0, 0], 100, &COLOURS);
        assert_eq!(red.colour, Rgba8Pixel::new(255, 0, 0, 255));
        assert_eq!(red.label, "Highlight clipping: red 5.00 %");
        let yellow = indicator("Highlight", [5, 7, 0], 100, &COLOURS);
        assert_eq!(yellow.colour, Rgba8Pixel::new(255, 255, 0, 255));
        let all = indicator("Shadow", [1, 2, 3], 1000, &COLOURS);
        assert_eq!(all.colour, Rgba8Pixel::new(255, 255, 255, 255));
        assert_eq!(clipped_channels([0, 2, 3]), ["green", "blue"]);
    }

    #[test]
    fn curves_smooth_interior_tones_and_share_the_rgb_scale_without_clipping() {
        let mut histogram = Histogram::default();
        histogram.red[64] = 100;
        histogram.green[64] = 50;
        histogram.luminance[128] = 5;
        histogram.red[0] = u32::MAX;
        histogram.red[LAST] = u32::MAX;

        let paths = paths(&histogram);
        assert!(paths.red.contains("62 843 63 373 64 60 65 373 66 843"));
        assert!(paths.red.starts_with("M0 1000V60L1 1000"));
        assert!(paths.red.ends_with("254 1000 255 60V1000Z"));
        assert!(paths.green.contains("64 530"));
        assert_eq!(paths.blue, paths.overlap);
        assert!(paths.luminance.contains("128 60"));
    }
}
