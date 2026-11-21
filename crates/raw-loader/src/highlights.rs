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
//! Pixels whose channels are all below [`HIGHLIGHT_ROLLOFF_START`] are left
//! bit-identical to [`HighlightMode::Unclipped`]. The rule reads only the
//! pixel itself, so regional, whole-frame and binned development stay
//! consistent and bit-exact with each other.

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
    /// development of [`ProcessVersion::V2`] and later.
    #[default]
    Reconstruct,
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
        }
    }

    /// Applies this mode to white-balanced camera RGB `balanced`, given the
    /// same pixel's scaled values before white balance.
    #[inline]
    pub(crate) fn apply(self, scaled: [f32; 3], balanced: [f32; 3]) -> [f32; 3] {
        match self {
            Self::Unclipped => balanced,
            Self::Reconstruct => reconstruct(scaled, balanced),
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

    #[test]
    fn processes_map_to_their_modes() {
        assert_eq!(
            HighlightMode::for_process(ProcessVersion::V1),
            HighlightMode::Unclipped
        );
        assert_eq!(
            HighlightMode::for_process(ProcessVersion::V2),
            HighlightMode::Reconstruct
        );
        assert_eq!(HighlightMode::LATEST, HighlightMode::Reconstruct);
    }

    #[test]
    fn fully_clipped_pixels_become_neutral_at_the_brightest_channel() {
        let unclipped = develop(HighlightMode::Unclipped, [1.0; 3]);
        assert_eq!(unclipped, DAYLIGHT, "the pink this mode fixes");
        assert_eq!(develop(HighlightMode::Reconstruct, [1.0; 3]), [1.9; 3]);
    }

    #[test]
    fn pixels_below_the_rolloff_are_bit_identical() {
        for scaled in [[0.0; 3], [0.2, 0.5, 0.3], [0.899, 0.899, 0.899]] {
            let reconstructed = develop(HighlightMode::Reconstruct, scaled);
            let unclipped = develop(HighlightMode::Unclipped, scaled);
            assert_eq!(reconstructed.map(f32::to_bits), unclipped.map(f32::to_bits));
        }
    }

    #[test]
    fn clipped_green_never_ends_below_both_red_and_blue() {
        for red in [0.3, 0.6, 0.9, 1.0] {
            for blue in [0.3, 0.6, 0.9, 1.0] {
                let [r, g, b] = develop(HighlightMode::Reconstruct, [red, 1.0, blue]);
                assert!(g >= r.min(b), "magenta at red {red}, blue {blue}");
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

    #[test]
    fn the_rolloff_is_continuous_and_monotonic() {
        let mut previous = develop(HighlightMode::Reconstruct, [0.5, 0.8, 0.5]);
        for step in 0..=400 {
            let green = 0.8 + 0.25 * step as f32 / 400.0;
            let current = develop(HighlightMode::Reconstruct, [0.5, green, 0.5]);
            assert!(current[1] >= previous[1], "green decreased at {green}");
            assert!(
                current[1] - previous[1] < 0.02,
                "jump of {} at {green}",
                current[1] - previous[1]
            );
            assert_eq!(current[0], previous[0]);
            previous = current;
        }
    }

    mod fixtures {
        use std::path::Path;

        use rawler::rawimage::RawImageData;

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

            let whole = RawDeveloper.develop_as_shot(&camera).expect("develops");
            let chroma = worst_chroma(&whole, square);
            assert!(chroma < 1e-3, "{file_name}: clipped square chroma {chroma}");

            // A region straddling the square's edge is bit-identical to the
            // whole frame.
            let source = MosaicSource::new(camera).expect("mosaic source");
            assert_eq!(source.highlight_mode(), HighlightMode::Reconstruct);
            let region = PixelRect::new(square.x - 20, square.y - 13, 70, 61);
            let developed = source.develop_region(region).expect("region develops");
            let frame_width = whole.dimensions().width();
            for y in 0..region.height {
                for x in 0..region.width {
                    let index = ((region.y + y) * frame_width + region.x + x) as usize;
                    assert_eq!(
                        developed.pixels()[(y * region.width + x) as usize].map(f32::to_bits),
                        whole.pixels()[index].map(f32::to_bits),
                        "{file_name}: region pixel ({x}, {y})"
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
                    assert!(chroma < 1e-3, "{file_name}: binned block chroma {chroma}");
                    assert_eq!(level.clip_mask()[index].bits(), 0b111);
                    checked += 1;
                }
            }
            assert!(checked > 0);
        }

        #[test]
        fn bayer_clipped_square_develops_neutral() {
            assert_clipped_square_is_neutral("pentax-k10d-iso100.pef");
        }

        #[test]
        fn xtrans_clipped_square_develops_neutral() {
            assert_clipped_square_is_neutral("fujifilm-x-pro2-iso500-compressed.raf");
        }
    }
}
