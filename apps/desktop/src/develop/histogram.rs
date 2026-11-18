//! The Develop panel's histogram and clipping indicators (#144).
//!
//! The counts come from the presented viewport frame (see
//! [`preview_service::develop::DevelopView::histogram`]); this module draws
//! them as a small image and words the clipping triangles.

use preview_service::develop::FrameHistogram;
use serde_json::{Value, json};
use slint::{Rgba8Pixel, SharedPixelBuffer};
use viewport_renderer::{ClippingOverlay, HISTOGRAM_BINS, Histogram};

use crate::Palette;

/// The drawn histogram's size: one column per display code. The panel
/// stretches it to its width.
pub const IMAGE_WIDTH: u32 = HISTOGRAM_BINS as u32;
pub const IMAGE_HEIGHT: u32 = 64;

/// The histogram's and the clipping triangles' colours: Palette's
/// `histogram-*` and `clipping-*` entries in theme.slint.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Colours {
    /// The red, green and blue areas.
    pub channels: [Rgba8Pixel; 3],
    /// Where all three areas overlap.
    pub all_channels: Rgba8Pixel,
    pub luminance: Rgba8Pixel,
    /// A lit triangle's red, green and blue.
    pub clipping: [Rgba8Pixel; 3],
}

impl Colours {
    pub fn of(palette: &Palette<'_>) -> Self {
        let pixel = |colour: slint::Color| Rgba8Pixel {
            r: colour.red(),
            g: colour.green(),
            b: colour.blue(),
            a: colour.alpha(),
        };
        Self {
            channels: [
                palette.get_histogram_red(),
                palette.get_histogram_green(),
                palette.get_histogram_blue(),
            ]
            .map(pixel),
            all_channels: pixel(palette.get_histogram_all_channels()),
            luminance: pixel(palette.get_histogram_luminance()),
            clipping: [
                palette.get_clipping_red(),
                palette.get_clipping_green(),
                palette.get_clipping_blue(),
            ]
            .map(pixel),
        }
    }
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

/// `histogram` drawn as overlapping red, green and blue areas (grey where
/// all three overlap, the two colours added where two do) under a
/// luminance line, in `colours`. The tallest code other than the two
/// clipping codes fills the height, so a spike of clipped pixels does not
/// flatten the rest; the clipping triangles report those.
pub fn draw(histogram: &Histogram, colours: &Colours) -> SharedPixelBuffer<Rgba8Pixel> {
    let mut buffer = SharedPixelBuffer::<Rgba8Pixel>::new(IMAGE_WIDTH, IMAGE_HEIGHT);
    let channels = histogram.channels();
    let interior = 1..HISTOGRAM_BINS - 1;
    let peak = channels
        .iter()
        .flat_map(|counts| counts[interior.clone()].iter())
        .copied()
        .max()
        .unwrap_or(0)
        .max(1);
    let height = |count: u32| -> u32 {
        let scaled = u64::from(count) * u64::from(IMAGE_HEIGHT) / u64::from(peak);
        u32::try_from(scaled.min(u64::from(IMAGE_HEIGHT))).unwrap_or(IMAGE_HEIGHT)
    };
    let pixels = buffer.make_mut_slice();
    for bin in 0..HISTOGRAM_BINS {
        let heights = channels.map(|counts| height(counts[bin]));
        let x = bin as u32;
        for row in 0..IMAGE_HEIGHT {
            // Rows count down from the top; heights up from the bottom.
            let level = IMAGE_HEIGHT - row;
            let covered = [0, 1, 2].map(|channel| heights[channel] >= level);
            pixels[(row * IMAGE_WIDTH + x) as usize] = if heights[3] == level {
                colours.luminance
            } else if covered == [true; 3] {
                colours.all_channels
            } else {
                added((0..3).filter(|&c| covered[c]).map(|c| colours.channels[c]))
            };
        }
    }
    buffer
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
/// code) of `pixels`, lit in `colours.clipping`: `side` is "Highlight" or
/// "Shadow".
pub fn indicator(side: &str, counts: [u32; 3], pixels: u64, colours: &Colours) -> Indicator {
    const NAMES: [&str; 3] = ["red", "green", "blue"];
    let clipping: Vec<usize> = (0..3).filter(|&channel| counts[channel] > 0).collect();
    let colour = added(clipping.iter().map(|&channel| colours.clipping[channel]));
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

    /// theme.slint's values.
    const COLOURS: Colours = Colours {
        channels: [
            Rgba8Pixel::new(190, 0, 0, 200),
            Rgba8Pixel::new(0, 190, 0, 200),
            Rgba8Pixel::new(0, 0, 190, 200),
        ],
        all_channels: Rgba8Pixel::new(170, 170, 170, 230),
        luminance: Rgba8Pixel::new(235, 235, 235, 255),
        clipping: [
            Rgba8Pixel::new(255, 0, 0, 255),
            Rgba8Pixel::new(0, 255, 0, 255),
            Rgba8Pixel::new(0, 0, 255, 255),
        ],
    };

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
    fn the_drawing_scales_to_the_tallest_unclipped_code() {
        let mut histogram = Histogram::default();
        for _ in 0..10 {
            histogram.add([128, 128, 128]);
        }
        for _ in 0..1000 {
            histogram.add([255, 255, 255]);
        }
        histogram.add([64, 0, 0]);
        histogram.add([0, 64, 0]);
        let buffer = draw(&histogram, &COLOURS);
        let pixels = buffer.as_slice();
        let at = |x: u32, row: u32| pixels[(row * IMAGE_WIDTH + x) as usize];
        // Code 128 fills the column in all three channels, under the
        // luminance line at the top.
        assert_eq!(at(128, 0), COLOURS.luminance);
        assert_eq!(at(128, 1), COLOURS.all_channels);
        assert_eq!(at(128, IMAGE_HEIGHT - 1), COLOURS.all_channels);
        // Code 64 in red and green, a tenth of the height: the two
        // channels' colours added.
        assert_eq!(at(64, IMAGE_HEIGHT - 1), Rgba8Pixel::new(190, 190, 0, 200));
        assert_eq!(at(64, 0).a, 0);
        assert_eq!(coarse(&histogram.red, 16)[15], 1000);
        assert_eq!(coarse(&histogram.red, 16).len(), 16);
    }
}
