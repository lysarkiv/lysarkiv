//! The histogram of a displayed frame and the clipping overlay (#144).
//!
//! Both work on the composed, output-referred RGBA8 frame, after every
//! stage: the histogram counts its 8-bit display codes over the pixels
//! that show the photo (never the letterbox), and the overlay marks the
//! pixels at code 255 (highlights) or 0 (shadows) in some channel. On the
//! GPU they are `histogram.wgsl` (a compute pass) and `clipping.wgsl` (a
//! full-frame pass) in [`crate::TiledCompositor`]; the functions here are
//! their CPU references, and what the CPU fallback (#25) runs.

use crate::tiled::ComposeView;

/// Bins per channel: one per 8-bit display code.
pub const HISTOGRAM_BINS: usize = 256;

/// Counts of the display codes of a frame's photo pixels: red, green,
/// blue and luminance (Rec. 709 weights on the display codes, in 1/256ths,
/// rounded).
#[derive(Clone, PartialEq, Eq)]
pub struct Histogram {
    pub red: [u32; HISTOGRAM_BINS],
    pub green: [u32; HISTOGRAM_BINS],
    pub blue: [u32; HISTOGRAM_BINS],
    pub luminance: [u32; HISTOGRAM_BINS],
}

impl Default for Histogram {
    fn default() -> Self {
        Self {
            red: [0; HISTOGRAM_BINS],
            green: [0; HISTOGRAM_BINS],
            blue: [0; HISTOGRAM_BINS],
            luminance: [0; HISTOGRAM_BINS],
        }
    }
}

impl std::fmt::Debug for Histogram {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Histogram")
            .field("pixels", &self.pixels())
            .field("highlights", &self.highlights())
            .field("shadows", &self.shadows())
            .finish_non_exhaustive()
    }
}

/// The luminance bin of a display-coded pixel.
pub const fn luminance_code(rgb: [u8; 3]) -> u8 {
    ((54 * rgb[0] as u32 + 183 * rgb[1] as u32 + 19 * rgb[2] as u32 + 128) >> 8) as u8
}

impl Histogram {
    /// From the GPU's counters: red, green, blue, then luminance.
    pub(crate) fn from_counts(counts: &[u32]) -> Self {
        let mut histogram = Self::default();
        for (channel, bins) in histogram.channels_mut().into_iter().enumerate() {
            bins.copy_from_slice(&counts[channel * HISTOGRAM_BINS..(channel + 1) * HISTOGRAM_BINS]);
        }
        histogram
    }

    fn channels_mut(&mut self) -> [&mut [u32; HISTOGRAM_BINS]; 4] {
        [
            &mut self.red,
            &mut self.green,
            &mut self.blue,
            &mut self.luminance,
        ]
    }

    /// Red, green, blue and luminance.
    pub fn channels(&self) -> [&[u32; HISTOGRAM_BINS]; 4] {
        [&self.red, &self.green, &self.blue, &self.luminance]
    }

    /// Counts one pixel.
    pub fn add(&mut self, rgb: [u8; 3]) {
        self.red[usize::from(rgb[0])] += 1;
        self.green[usize::from(rgb[1])] += 1;
        self.blue[usize::from(rgb[2])] += 1;
        self.luminance[usize::from(luminance_code(rgb))] += 1;
    }

    /// The pixels counted.
    pub fn pixels(&self) -> u64 {
        self.red.iter().map(|&count| u64::from(count)).sum()
    }

    /// Pixels at code 255 in red, green and blue.
    pub fn highlights(&self) -> [u32; 3] {
        [
            self.red[HISTOGRAM_BINS - 1],
            self.green[HISTOGRAM_BINS - 1],
            self.blue[HISTOGRAM_BINS - 1],
        ]
    }

    /// Pixels at code 0 in red, green and blue.
    pub fn shadows(&self) -> [u32; 3] {
        [self.red[0], self.green[0], self.blue[0]]
    }

    /// The mean display code of each channel (red, green, blue, luminance).
    pub fn means(&self) -> [f64; 4] {
        let pixels = self.pixels().max(1) as f64;
        self.channels().map(|bins| {
            bins.iter()
                .enumerate()
                .map(|(code, &count)| code as f64 * f64::from(count))
                .sum::<f64>()
                / pixels
        })
    }
}

/// Which sides of the clipping overlay the viewport shows (#144).
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct ClippingOverlay {
    pub highlights: bool,
    pub shadows: bool,
}

impl ClippingOverlay {
    pub const OFF: Self = Self {
        highlights: false,
        shadows: false,
    };
    pub const BOTH: Self = Self {
        highlights: true,
        shadows: true,
    };

    pub const fn is_off(self) -> bool {
        !self.highlights && !self.shadows
    }

    /// Either side of `self` or `other`.
    pub const fn union(self, other: Self) -> Self {
        Self {
            highlights: self.highlights || other.highlights,
            shadows: self.shadows || other.shadows,
        }
    }

    pub(crate) fn uniform(self) -> [f32; 4] {
        [
            f32::from(u8::from(self.highlights)),
            f32::from(u8::from(self.shadows)),
            0.0,
            0.0,
        ]
    }
}

/// A display-coded pixel at screen pixel `(x, y)` under the overlay: solid
/// red where every channel is at 255, solid blue where every channel is at
/// 0, and where only some channels clip, diagonal stripes in the colour of
/// the clipped ones (highlights `/`, shadows `\`) over the photo.
/// Highlights win over shadows. The letterbox never clips.
pub fn clipping_overlay_rgb8(
    rgb: [u8; 3],
    (x, y): (u32, u32),
    overlay: ClippingOverlay,
) -> [u8; 3] {
    let (x, y) = (x as i32, y as i32);
    let high = rgb.map(|code| code == u8::MAX);
    let low = rgb.map(|code| code == 0);
    let mark = |clipped: [bool; 3]| clipped.map(|clipped| if clipped { u8::MAX } else { 0 });
    if overlay.highlights && high.contains(&true) {
        if !high.contains(&false) {
            return [u8::MAX, 0, 0];
        }
        return if (x.wrapping_add(y) & 7) < 4 {
            mark(high)
        } else {
            rgb
        };
    }
    if overlay.shadows && low.contains(&true) {
        if !low.contains(&false) {
            return [0, 0, u8::MAX];
        }
        return if (x.wrapping_sub(y) & 7) < 4 {
            mark(low)
        } else {
            rgb
        };
    }
    rgb
}

/// Applies [`clipping_overlay_rgb8`] to tightly packed RGBA8 rows of a
/// `width`-pixel frame, in place.
pub fn apply_clipping_overlay(rgba8: &mut [u8], width: u32, overlay: ClippingOverlay) {
    if overlay.is_off() || width == 0 {
        return;
    }
    for (index, pixel) in rgba8.chunks_exact_mut(4).enumerate() {
        let (x, y) = (index as u32 % width, index as u32 / width);
        let marked = clipping_overlay_rgb8([pixel[0], pixel[1], pixel[2]], (x, y), overlay);
        pixel[..3].copy_from_slice(&marked);
    }
}

/// Whether screen pixel `(x, y)` of `view` shows the photo: inside the
/// clip, with a source inside the `developed` frame.
pub(crate) fn shows_photo(view: &ComposeView, developed: (u32, u32), (x, y): (u32, u32)) -> bool {
    let centre = (f64::from(x) + 0.5, f64::from(y) + 0.5);
    if view.clips(centre) {
        return false;
    }
    view.screen_to_stored.apply(centre).is_some_and(|(sx, sy)| {
        sx >= 0.0 && sy >= 0.0 && sx < f64::from(developed.0) && sy < f64::from(developed.1)
    })
}

/// CPU reference for the GPU histogram of a composed frame: tightly packed
/// RGBA8 rows of `view`'s size, counting the pixels that show the photo of
/// a `developed`-sized frame (see `histogram.wgsl`). The GPU agrees except
/// where a pixel centre lies within float rounding of the photo's edge.
pub fn histogram_reference(view: &ComposeView, developed: (u32, u32), rgba8: &[u8]) -> Histogram {
    let mut histogram = Histogram::default();
    let width = view.width.max(1);
    for (index, pixel) in rgba8.chunks_exact(4).enumerate() {
        let at = (index as u32 % width, index as u32 / width);
        if shows_photo(view, developed, at) {
            histogram.add([pixel[0], pixel[1], pixel[2]]);
        }
    }
    histogram
}

#[cfg(test)]
mod tests {
    use super::*;
    use image_domain::{OutputSpace, ToneAdjustments, Vignettes};

    #[test]
    fn luminance_weights_cover_the_range() {
        assert_eq!(luminance_code([0, 0, 0]), 0);
        assert_eq!(luminance_code([255, 255, 255]), 255);
        assert_eq!(luminance_code([255, 0, 0]), 54);
        assert_eq!(luminance_code([0, 255, 0]), 182);
        assert_eq!(luminance_code([0, 0, 255]), 19);
        assert_eq!(luminance_code([128, 128, 128]), 128);
    }

    #[test]
    fn the_overlay_marks_full_and_partial_clipping() {
        let both = ClippingOverlay::BOTH;
        assert_eq!(clipping_overlay_rgb8([255; 3], (3, 9), both), [255, 0, 0]);
        assert_eq!(clipping_overlay_rgb8([0; 3], (3, 9), both), [0, 0, 255]);
        // Red alone: a red stripe, then the photo.
        assert_eq!(
            clipping_overlay_rgb8([255, 90, 20], (0, 0), both),
            [255, 0, 0]
        );
        assert_eq!(
            clipping_overlay_rgb8([255, 90, 20], (4, 0), both),
            [255, 90, 20]
        );
        // Green and blue crushed: cyan stripes the other way.
        assert_eq!(
            clipping_overlay_rgb8([40, 0, 0], (5, 3), both),
            [0, 255, 255]
        );
        assert_eq!(clipping_overlay_rgb8([40, 0, 0], (3, 5), both), [40, 0, 0]);
        // Highlights win; a side that is off leaves the pixel alone.
        assert_eq!(
            clipping_overlay_rgb8([255, 255, 0], (0, 0), both),
            [255, 255, 0]
        );
        let shadows = ClippingOverlay {
            highlights: false,
            shadows: true,
        };
        assert_eq!(clipping_overlay_rgb8([255; 3], (0, 0), shadows), [255; 3]);
        assert_eq!(
            clipping_overlay_rgb8([14, 15, 13], (0, 0), both),
            [14, 15, 13],
            "the letterbox never clips"
        );
    }

    #[test]
    fn the_reference_counts_only_the_photo() {
        // A 4x2 frame showing a 2x2 photo at screen x 1..3.
        let view = ComposeView {
            width: 4,
            height: 2,
            screen_to_stored: [1.0, 0.0, 0.0, 1.0, -1.0, 0.0].into(),
            exposure_scale: 1.0,
            tone_curve: None,
            tone: ToneAdjustments::IDENTITY,
            clip: None,
            lut: None,
            curves: None,
            grading: None,
            vignettes: Vignettes::OFF,
            profile: None,
            output: OutputSpace::Srgb,
        };
        let mut rgba8 = Vec::new();
        for code in [7_u8, 255, 0, 7, 7, 255, 255, 7] {
            rgba8.extend_from_slice(&[code, code, code, 255]);
        }
        let histogram = histogram_reference(&view, (2, 2), &rgba8);
        assert_eq!(histogram.pixels(), 4);
        assert_eq!(histogram.highlights(), [3, 3, 3]);
        assert_eq!(histogram.shadows(), [1, 1, 1]);
        assert_eq!(histogram.luminance[255], 3);
        assert_eq!(histogram.red[7], 0, "the letterbox is not counted");
    }
}

/// Visualise spots (#131): a viewport display mode, like the clipping
/// overlay, laid over the presented frame and never exported. `threshold`
/// runs 0..=100; higher shows fainter detail.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct SpotVisualise {
    pub enabled: bool,
    pub threshold: u8,
}

impl SpotVisualise {
    pub const OFF: Self = Self {
        enabled: false,
        threshold: 50,
    };
    pub const DEFAULT_THRESHOLD: u8 = 50;

    /// What a luminance difference of one code over the neighbourhood's
    /// mean is multiplied by.
    pub fn gain(self) -> u32 {
        let threshold = u32::from(self.threshold.min(100));
        1 + threshold * threshold / 40
    }

    pub(crate) fn uniform(self) -> [u32; 4] {
        [self.gain(), 0, 0, 0]
    }
}

/// Visualise spots on tightly packed RGBA8 rows of a `width` × `height`
/// frame (see `spot_visualise.wgsl`, which matches it exactly): each
/// pixel's luminance code against its 5 × 5 neighbourhood (clamped at the
/// edges), scaled by the gain, as grey.
pub fn apply_spot_visualise(rgba8: &mut [u8], width: u32, height: u32, visualise: SpotVisualise) {
    if !visualise.enabled || width == 0 || height == 0 {
        return;
    }
    let (w, h) = (width as i32, height as i32);
    let luminance: Vec<i32> = rgba8
        .chunks_exact(4)
        .map(|pixel| i32::from(luminance_code([pixel[0], pixel[1], pixel[2]])))
        .collect();
    let at = |x: i32, y: i32| luminance[(y.clamp(0, h - 1) * w + x.clamp(0, w - 1)) as usize];
    let gain = visualise.gain();
    for y in 0..h {
        for x in 0..w {
            let mut sum = 0;
            for dy in -2..=2 {
                for dx in -2..=2 {
                    sum += at(x + dx, y + dy);
                }
            }
            let detail = (25 * at(x, y) - sum).unsigned_abs();
            let code = (detail * gain / 25).min(255) as u8;
            let index = ((y * w + x) * 4) as usize;
            rgba8[index..index + 3].copy_from_slice(&[code; 3]);
        }
    }
}
