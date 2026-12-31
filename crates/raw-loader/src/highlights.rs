//! Highlight handling for as-shot development.
//!
//! Every channel of the scaled mosaic saturates at `1.0`. As-shot white
//! balance then multiplies the channels by different factors, so where the
//! sensor clipped, the channels end at different levels (for daylight, green
//! at `1.0` but red near `2.0` and blue near `1.6`). Without handling,
//! clipped skies and speculars turn pink or magenta.
//!
//! [`HighlightMode::Reconstruct`] is a project-owned, per-pixel rule applied
//! to white-balanced camera RGB before the camera matrix:
//!
//! - Every white-balanced value is a lower bound on the true value of a
//!   clipped channel. The brightest white-balanced channel, `max`, is the
//!   smallest level that every clipped channel can be raised to without
//!   contradicting another channel, and raising a channel to it never leaves
//!   it below both others (so no magenta from a clipped green).
//! - Each channel `c` is raised towards `max` by a weight that eases from 0 at
//!   [`HIGHLIGHT_ROLLOFF_START`] to 1 at [`crate::CLIP_FRACTION`] of its own
//!   scaled (pre-white-balance) value, using smoothstep, so the transition from
//!   measured to reconstructed values is continuous.
//! - Unclipped channels keep their measured values, so detail and colour
//!   that survives in them is kept; a fully clipped pixel becomes neutral at
//!   `max`, above the plain "clip to the lowest channel" level, which keeps
//!   highlight headroom for negative exposure.
//!
//! [`HighlightMode::ReconstructHue`] (process 13, #213) keeps the hue of
//! pixels where only some channels clipped. Raising a clipped channel all
//! the way to `max` is right for a neutral highlight but not for a coloured
//! one: in a bright blue sky the sensor's green clips well before its blue,
//! and lifting green to blue turns the sky cyan (hue about 220° → 172° on a
//! private GFX 50R sky), which the base curve hides near white and Exposure
//! or Highlights below 0 then reveal. Instead each channel `c` in its
//! roll-off moves towards a target that only goes as far as the pixel's
//! other channels imply:
//!
//! - its *floor*. Green lies between red and blue in wavelength, and for
//!   the smooth spectra of daylight, skies, clouds and most surfaces its
//!   response is close to the geometric mean of theirs (on that sky's
//!   unclipped pixels `√(r·b)` is 0.843 where green measures 0.849), so a
//!   clipped green's floor is `max(g, √(r·b))`. Red and blue are the ends of
//!   the spectrum, with nothing to interpolate from, so theirs is
//!   `max(c, min(others))`. Either way a clipped channel never ends below
//!   both others (no magenta from a clipped green, and a neutral highlight
//!   stays neutral), and one that already sits where its neighbours put it
//!   keeps its measured lower bound and with it the hue of the unclipped
//!   pixels around it;
//! - the target then moves from the floor towards `max` by the smaller of
//!   the other two channels' own roll-off weights, so it reaches the
//!   neutral `max` only as the other channels clip too.
//!
//! Every weight and floor is a continuous, non-decreasing function of the
//! scaled values, so the result stays continuous and non-decreasing in
//! brightness, and a fully clipped pixel still becomes neutral at `max`.
//!
//! In both modes, pixels whose channels are all below
//! [`HIGHLIGHT_ROLLOFF_START`] are left bit-identical to
//! [`HighlightMode::Unclipped`]. The rule reads only the
//! pixel itself, so regional, whole-frame and binned development stay
//! consistent and bit-exact with each other.

#[cfg(test)]
include!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/raw_test_guard.rs"
));

use image_domain::ProcessVersion;

use crate::binning::CLIP_FRACTION;

/// Scaled (pre-white-balance) channel value where highlight reconstruction
/// starts to blend in. At [`CLIP_FRACTION`] it applies fully.
pub const HIGHLIGHT_ROLLOFF_START: f32 = 0.9;

/// How as-shot development treats channels at or near sensor saturation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum HighlightMode {
    /// White balance multiplies clipped channels like any other, so clipped
    /// areas can turn pink. The development of [`ProcessVersion::V1`].
    Unclipped,
    /// Clipped channels are raised towards the brightest white-balanced
    /// channel with a smooth roll-off (see the module documentation). The
    /// development of [`ProcessVersion::V2`] to [`ProcessVersion::V12`].
    Reconstruct,
    /// Clipped channels are raised only as far as the pixel's other
    /// channels require, so partly clipped colours keep their hue (see the
    /// module documentation). The development of [`ProcessVersion::V13`]
    /// and later (#213).
    #[default]
    ReconstructHue,
}

impl HighlightMode {
    /// The mode of [`ProcessVersion::LATEST`], used by the convenience
    /// constructors.
    pub const LATEST: Self = Self::for_process(ProcessVersion::LATEST);

    /// The highlight handling a photo's process version develops with.
    #[deny(clippy::wildcard_enum_match_arm)]
    pub const fn for_process(process: ProcessVersion) -> Self {
        match process {
            ProcessVersion::V1 => Self::Unclipped,
            ProcessVersion::V2
            | ProcessVersion::V3
            | ProcessVersion::V4
            | ProcessVersion::V5
            | ProcessVersion::V6
            | ProcessVersion::V7
            | ProcessVersion::V8
            | ProcessVersion::V9
            | ProcessVersion::V10
            | ProcessVersion::V11
            | ProcessVersion::V12 => Self::Reconstruct,
            ProcessVersion::V13
            | ProcessVersion::V14
            | ProcessVersion::V15
            | ProcessVersion::V16
            | ProcessVersion::V17
            | ProcessVersion::V18
            | ProcessVersion::V19 => Self::ReconstructHue,
        }
    }

    /// Applies this mode to white-balanced camera RGB `balanced`, given the
    /// same pixel's scaled values before white balance.
    #[inline]
    pub(crate) fn apply(self, scaled: [f32; 3], balanced: [f32; 3]) -> [f32; 3] {
        match self {
            Self::Unclipped => balanced,
            Self::Reconstruct => reconstruct(scaled, balanced),
            Self::ReconstructHue => reconstruct_hue(scaled, balanced),
        }
    }
}

#[inline]
fn reconstruct(scaled: [f32; 3], balanced: [f32; 3]) -> [f32; 3] {
    if scaled.iter().all(|&value| value < HIGHLIGHT_ROLLOFF_START) {
        return balanced;
    }
    let max = balanced[0].max(balanced[1]).max(balanced[2]);
    std::array::from_fn(|channel| {
        let weight = rolloff(scaled[channel]);
        balanced[channel] + weight * (max - balanced[channel])
    })
}

#[inline]
fn reconstruct_hue(scaled: [f32; 3], balanced: [f32; 3]) -> [f32; 3] {
    if scaled.iter().all(|&value| value < HIGHLIGHT_ROLLOFF_START) {
        return balanced;
    }
    let max = balanced[0].max(balanced[1]).max(balanced[2]);
    let weights = scaled.map(rolloff);
    std::array::from_fn(|channel| {
        let weight = weights[channel];
        if weight == 0.0 {
            return balanced[channel];
        }
        let (first, second) = ((channel + 1) % 3, (channel + 2) % 3);
        let floor = if channel == 1 {
            balanced[1].max((balanced[0].max(0.0) * balanced[2].max(0.0)).sqrt())
        } else {
            balanced[channel].max(balanced[first].min(balanced[second]))
        };
        let others = weights[first].min(weights[second]);
        let target = floor + others * (max - floor);
        balanced[channel] + weight * (target - balanced[channel])
    })
}

/// Smoothstep from [`HIGHLIGHT_ROLLOFF_START`] (0) to [`CLIP_FRACTION`] (1).
#[inline]
fn rolloff(scaled: f32) -> f32 {
    let t = ((scaled - HIGHLIGHT_ROLLOFF_START) / (CLIP_FRACTION - HIGHLIGHT_ROLLOFF_START))
        .clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAYLIGHT: [f32; 3] = [1.9, 1.0, 1.6];

    fn balance(scaled: [f32; 3]) -> [f32; 3] {
        std::array::from_fn(|channel| scaled[channel] * DAYLIGHT[channel])
    }

    fn develop(mode: HighlightMode, scaled: [f32; 3]) -> [f32; 3] {
        mode.apply(scaled, balance(scaled))
    }

    const RECONSTRUCTING: [HighlightMode; 2] =
        [HighlightMode::Reconstruct, HighlightMode::ReconstructHue];

    #[test]
    fn processes_map_to_their_modes() {
        assert_eq!(
            HighlightMode::for_process(ProcessVersion::V1),
            HighlightMode::Unclipped
        );
        for process in [ProcessVersion::V2, ProcessVersion::V11, ProcessVersion::V12] {
            assert_eq!(
                HighlightMode::for_process(process),
                HighlightMode::Reconstruct
            );
        }
        assert_eq!(
            HighlightMode::for_process(ProcessVersion::V13),
            HighlightMode::ReconstructHue
        );
        assert_eq!(HighlightMode::LATEST, HighlightMode::ReconstructHue);
    }

    #[test]
    fn fully_clipped_pixels_become_neutral_at_the_brightest_channel() {
        let unclipped = develop(HighlightMode::Unclipped, [1.0; 3]);
        assert_eq!(unclipped, DAYLIGHT, "the pink this mode fixes");
        for mode in RECONSTRUCTING {
            assert_eq!(develop(mode, [1.0; 3]), [1.9; 3], "{mode:?}");
        }
    }

    #[test]
    fn pixels_below_the_rolloff_are_bit_identical() {
        for mode in RECONSTRUCTING {
            for scaled in [[0.0; 3], [0.2, 0.5, 0.3], [0.899, 0.899, 0.899]] {
                let reconstructed = develop(mode, scaled);
                let unclipped = develop(HighlightMode::Unclipped, scaled);
                assert_eq!(reconstructed.map(f32::to_bits), unclipped.map(f32::to_bits));
            }
        }
    }

    #[test]
    fn clipped_green_never_ends_below_both_red_and_blue() {
        for mode in RECONSTRUCTING {
            for red in [0.3, 0.6, 0.9, 1.0] {
                for blue in [0.3, 0.6, 0.9, 1.0] {
                    let [r, g, b] = develop(mode, [red, 1.0, blue]);
                    assert!(g >= r.min(b), "{mode:?}: magenta at red {red}, blue {blue}");
                    // Unclipped red and blue keep their measured values.
                    if red < HIGHLIGHT_ROLLOFF_START {
                        assert_eq!(r, red * DAYLIGHT[0]);
                    }
                    if blue < HIGHLIGHT_ROLLOFF_START {
                        assert_eq!(b, blue * DAYLIGHT[2]);
                    }
                }
            }
        }
    }

    #[test]
    fn the_rolloff_is_continuous_and_monotonic() {
        for mode in RECONSTRUCTING {
            let mut previous = develop(mode, [0.5, 0.8, 0.5]);
            for step in 0..=400 {
                let green = 0.8 + 0.25 * step as f32 / 400.0;
                let current = develop(mode, [0.5, green, 0.5]);
                assert!(
                    current[1] >= previous[1],
                    "{mode:?}: green decreased at {green}"
                );
                assert!(
                    current[1] - previous[1] < 0.02,
                    "{mode:?}: jump of {} at {green}",
                    current[1] - previous[1]
                );
                assert_eq!(current[0], previous[0]);
                previous = current;
            }
        }
    }

    /// Brightening any colour past the clip never darkens a channel and
    /// never jumps.
    #[test]
    fn hue_reconstruction_is_continuous_and_monotonic_in_brightness() {
        let mode = HighlightMode::ReconstructHue;
        for colour in [
            [0.37, 1.0, 0.94],
            [1.0, 0.6, 0.2],
            [0.5, 1.0, 0.5],
            [0.9, 1.0, 0.3],
            [0.6, 0.7, 1.0],
            [1.0, 1.0, 1.0],
        ] {
            let at = |level: f32| develop(mode, colour.map(|value| (value * level).min(1.0)));
            let mut previous = at(0.7);
            for step in 1..=2000 {
                let level = 0.7 + 1.3 * step as f32 / 2000.0;
                let current = at(level);
                for channel in 0..3 {
                    let rise = current[channel] - previous[channel];
                    assert!(
                        rise >= -1e-6,
                        "{colour:?} channel {channel} fell at {level}"
                    );
                    assert!(
                        rise < 0.03,
                        "{colour:?} channel {channel} jumped {rise} at {level}"
                    );
                }
                previous = current;
            }
            // Brighter still, everything has clipped: neutral at the brightest channel.
            let [r, g, b] = at(1.0 / colour[0].min(colour[1]).min(colour[2]));
            assert!((r - 1.9).abs() < 1e-6 && (g - 1.9).abs() < 1e-6 && (b - 1.9).abs() < 1e-6);
        }
    }

    // #213's GFX 50R file: its as-shot multipliers and its white-balanced
    // camera RGB to linear sRGB matrix, as the developer derives them.
    const AS_SHOT: [f32; 3] = [1.751_655_6, 1.0, 1.642_384];
    const TO_WORKING: [[f32; 3]; 3] = [
        [1.474_808_5, -0.194_170_27, -0.280_638_22],
        [-0.235_082_86, 1.696_837_9, -0.461_755_04],
        [-0.002_658_844, -0.469_957_1, 1.472_616],
    ];
    // Its sky's scaled camera RGB below the clip: green first, then blue.
    const SKY: [f32; 3] = [0.366, 1.0, 0.935];

    fn gfx50r_working(mode: HighlightMode, scaled: [f32; 3]) -> [f32; 3] {
        let balanced = std::array::from_fn(|channel| scaled[channel] * AS_SHOT[channel]);
        let camera = mode.apply(scaled, balanced);
        std::array::from_fn(|row| {
            (0..3)
                .map(|column| TO_WORKING[row][column] * camera[column])
                .sum()
        })
    }

    /// #213: a blue sky brightening past the green clip on the GFX 50R. The
    /// process 2 rule lifts the clipped green to the blue and the band turns
    /// cyan; process 13 keeps it blue. Measured where it showed: after the
    /// camera matrix, Exposure −1, Highlights −50 and the base curve.
    #[test]
    fn a_blue_sky_whose_green_clips_stays_blue() {
        use image_domain::{ToneAdjustments, ToneCurve};

        let tone = ToneAdjustments {
            highlights: -50.0,
            ..ToneAdjustments::IDENTITY
        };
        let hue_at = |mode: HighlightMode, level: f32| {
            let scaled = SKY.map(|value| (value * level).min(1.0));
            let exposed = gfx50r_working(mode, scaled).map(|value| value * 0.5);
            hue(ToneCurve::BASE_V4.apply(tone.apply(exposed)))
        };
        // Below the roll-off both rules are the plain develop.
        let sky = hue_at(HighlightMode::Unclipped, 0.8);
        assert!((210.0..225.0).contains(&sky), "sky hue {sky}");
        // From 0.8 to 1.4 times the brightness where green clips; blue clips
        // too from 1.07 on.
        let levels = (0..=60).map(|step| 0.8 + 0.6 * step as f32 / 60.0);
        let shift = |mode, up_to: f32| {
            levels
                .clone()
                .filter(|&level| level <= up_to)
                .map(|level| hue_at(mode, level) - sky)
                .fold((0.0_f32, 0.0_f32), |(low, high), shift| {
                    (low.min(shift), high.max(shift))
                })
        };
        let (towards_cyan, _) = shift(HighlightMode::Reconstruct, 1.4);
        assert!(
            towards_cyan < -40.0,
            "process 2's rule turns the sky cyan: {towards_cyan}°"
        );

        let (towards_cyan, towards_blue) = shift(HighlightMode::ReconstructHue, 1.07);
        assert!(
            towards_cyan > -1.0 && towards_blue < 1.0,
            "{towards_cyan}° to {towards_blue}°"
        );
        // Past both clips only red is measured; green follows it through the
        // geometric mean and the hue drifts by a couple of degrees at most.
        let (towards_cyan, towards_blue) = shift(HighlightMode::ReconstructHue, 1.4);
        assert!(
            towards_cyan > -3.0 && towards_blue < 3.0,
            "{towards_cyan}° to {towards_blue}°"
        );
    }

    /// Near the clip the demosaic interpolates green from neighbours on both
    /// sides of it, so a sky pixel whose green is clipped can read 0.93 to
    /// 0.99. Floored at the smaller of red and blue such a green would sit
    /// below the white-balanced red and turn the sky lavender; the geometric
    /// mean keeps it blue.
    #[test]
    fn a_sky_green_read_inside_the_rolloff_stays_blue() {
        let sky = hue(gfx50r_working(
            HighlightMode::Unclipped,
            SKY.map(|v| v * 0.8),
        ));
        for step in 0..=20 {
            let level = 1.0 + 0.07 * step as f32 / 20.0;
            for green in [0.92, 0.95, 0.97, 0.99, 1.0] {
                let scaled = [SKY[0] * level, green, (SKY[2] * level).min(1.0)];
                let shift = hue(gfx50r_working(HighlightMode::ReconstructHue, scaled)) - sky;
                // A green read low is a darker green than the sky's, so the
                // hue leans a little towards blue, never towards cyan or
                // lavender (about 240°, 25° past the sky).
                let bound = if green >= 0.95 { 5.0 } else { 10.0 };
                assert!(
                    (-1.0..bound).contains(&shift),
                    "level {level}, green {green}: {shift}°"
                );
            }
        }
    }

    /// Hue in degrees of a non-grey RGB.
    fn hue([r, g, b]: [f32; 3]) -> f32 {
        let (max, min) = (r.max(g).max(b), r.min(g).min(b));
        let sector = if max == r {
            ((g - b) / (max - min)).rem_euclid(6.0)
        } else if max == g {
            (b - r) / (max - min) + 2.0
        } else {
            (r - g) / (max - min) + 4.0
        };
        sector * 60.0
    }

    mod fixtures {
        use std::path::Path;

        use rawler::rawimage::RawImageData;

        use image_domain::ProcessVersion;

        use crate::{CameraRaw, HighlightMode, MosaicSource, PixelRect, RawDecoder, RawDeveloper};

        /// Side of the synthetic clipped square, in developed pixels.
        const SQUARE: u32 = 96;
        /// Inset from the square's edge where the demosaic reads unclipped
        /// neighbours.
        const INSET: u32 = 8;

        /// Decodes `file_name` and saturates a square of mosaic samples at the
        /// centre of the developed frame; returns it with the square in
        /// developed-frame coordinates.
        fn clipped_fixture(file_name: &str) -> (CameraRaw, PixelRect) {
            let path = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../fixtures/raw")
                .join(file_name);
            let mut camera = RawDecoder.decode(&path).expect("fixture decodes");
            let mosaic = camera.cfa_mosaic().expect("CFA mosaic");
            let developed = mosaic.developed_rect();
            let white = mosaic.white_levels();
            let width = mosaic.width();
            let square = PixelRect::new(
                (developed.width as u32 - SQUARE) / 2,
                (developed.height as u32 - SQUARE) / 2,
                SQUARE,
                SQUARE,
            );
            let RawImageData::Integer(samples) = &mut camera.raw.data else {
                panic!("integer mosaic");
            };
            for y in 0..SQUARE as usize {
                let sensor_y = developed.y + square.y as usize + y;
                for x in 0..SQUARE as usize {
                    let sensor_x = developed.x + square.x as usize + x;
                    let parity = (sensor_y & 1) * 2 + (sensor_x & 1);
                    samples[sensor_y * width + sensor_x] = white[parity] as u16;
                }
            }
            (camera, square)
        }

        /// The largest `max(channel) / min(channel) - 1` inside the square,
        /// inset from its edge.
        fn worst_chroma(image: &image_domain::WorkingLinearRgb, square: PixelRect) -> f32 {
            let width = image.dimensions().width();
            let mut worst = 0.0_f32;
            for y in square.y + INSET..square.y + square.height - INSET {
                for x in square.x + INSET..square.x + square.width - INSET {
                    let [r, g, b] = image.pixels()[(y * width + x) as usize];
                    worst = worst.max(r.max(g).max(b) / r.min(g).min(b) - 1.0);
                }
            }
            worst
        }

        fn assert_clipped_square_is_neutral(file_name: &str) {
            let (camera, square) = clipped_fixture(file_name);
            let unclipped = RawDeveloper
                .develop_as_shot_with(&camera, HighlightMode::Unclipped)
                .expect("develops");
            assert!(
                worst_chroma(&unclipped, square) > 0.3,
                "{file_name}: the unhandled square should show the white-balance cast"
            );
            drop(unclipped);

            // Process 2's rule and process 13's (#213) alike.
            for process in [ProcessVersion::V11, ProcessVersion::V13] {
                let whole = RawDeveloper
                    .develop_for_process(&camera, process)
                    .expect("develops");
                let chroma = worst_chroma(&whole, square);
                assert!(
                    chroma < 1e-3,
                    "{file_name} {process}: clipped square chroma {chroma}"
                );

                // A region straddling the square's edge is bit-identical to the
                // whole frame.
                let source =
                    MosaicSource::for_process(camera.clone(), process).expect("mosaic source");
                assert_eq!(source.highlight_mode(), HighlightMode::for_process(process));
                let region = PixelRect::new(square.x - 20, square.y - 13, 70, 61);
                let developed = source.develop_region(region).expect("region develops");
                let frame_width = whole.dimensions().width();
                for y in 0..region.height {
                    for x in 0..region.width {
                        let index = ((region.y + y) * frame_width + region.x + x) as usize;
                        assert_eq!(
                            developed.pixels()[(y * region.width + x) as usize].map(f32::to_bits),
                            whole.pixels()[index].map(f32::to_bits),
                            "{file_name} {process}: region pixel ({x}, {y})"
                        );
                    }
                }

                // Binned blocks inside the square are neutral and fully clip-masked.
                let factor = source.layout().bin_factors()[0];
                let level = source.bin(factor).expect("bins");
                let grid = level.grid();
                let (origin_x, origin_y) = grid.origin();
                let level_width = grid.dimensions().width();
                let first = |start: u32, origin: u32| (start + INSET - origin).div_ceil(factor);
                let last = |start: u32, origin: u32| (start + SQUARE - INSET - origin) / factor;
                let mut checked = 0;
                for block_y in first(square.y, origin_y)..last(square.y, origin_y) {
                    for block_x in first(square.x, origin_x)..last(square.x, origin_x) {
                        let index = (block_y * level_width + block_x) as usize;
                        let [r, g, b] = level.image().pixels()[index];
                        let chroma = r.max(g).max(b) / r.min(g).min(b) - 1.0;
                        assert!(
                            chroma < 1e-3,
                            "{file_name} {process}: binned block chroma {chroma}"
                        );
                        assert_eq!(level.clip_mask()[index].bits(), 0b111);
                        checked += 1;
                    }
                }
                assert!(checked > 0);
            }
        }

        #[test]
        fn bayer_clipped_square_develops_neutral() {
            require_raw_fixtures!(["pentax-k10d-iso100.pef"]);
            assert_clipped_square_is_neutral("pentax-k10d-iso100.pef");
        }

        #[test]
        fn xtrans_clipped_square_develops_neutral() {
            require_raw_fixtures!(["fujifilm-x-pro2-iso500-compressed.raf"]);
            assert_clipped_square_is_neutral("fujifilm-x-pro2-iso500-compressed.raf");
        }
    }
}
