//! Masks and masked local exposure (#197): the pieces the post-crop
//! vignette is built from, and the start of masked local adjustments
//! (#198).
//!
//! A mask is a weight in `0..=1` that depends only on where a pixel is,
//! never on its neighbours, so a region, a tile or a binned level renders
//! exactly the pixels of the whole image there. [`RadialMask`] is an
//! ellipse (or circle, or rounded rectangle) with a soft edge;
//! [`LocalExposure`] is a scene-linear exposure offset whose strength the
//! mask sets, with highlight protection; [`MaskedExposure`] is the two
//! together, which is what the post-crop vignette's Exposure style is.
//!
//! The shapes and the protection are this project's own design.
//! `mask.wgsl` in `viewport-renderer` evaluates the same operations with
//! the same constants.

/// Distances are clamped here before a falloff, so an offset centre cannot
/// raise the far corner's weight without bound.
pub(crate) const MAX_DISTANCE: f32 = 1.5;

pub(crate) fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// The distance measure shared by every radial mask: frame-centred
/// coordinates `(u, v)` (±1 at the frame's edges) to `d` (1 at its
/// corners).
///
/// `d = (|sx·Δx|ⁿ + |sy·Δy|ⁿ)^(1/n)` about `centre`: the axis scales fold in
/// the frame's half-size and the Roundness blend, `n` is 2 for ellipses and
/// circles and larger for rounded rectangles.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RadialShape {
    pub centre: (f64, f64),
    pub scale: (f64, f64),
    pub exponent: f32,
}

impl RadialShape {
    /// The shape over a `width × height` frame whose origin is `origin`,
    /// centred at `centre` (frame coordinates). `roundness` is in
    /// `-1..=1`: 0 is the ellipse through the corners, 1 the circle through
    /// them, and below 0 (the post-crop vignette) a superellipse that
    /// approaches the frame's rectangle at -1.
    pub fn new(size: (f64, f64), centre: (f64, f64), roundness: f32) -> Self {
        let (width, height) = (size.0.max(1.0), size.1.max(1.0));
        let roundness = f64::from(roundness.clamp(-1.0, 1.0));
        let circle_x = width * width / (width * width + height * height);
        let alpha = if roundness > 0.0 {
            0.5 + (circle_x - 0.5) * roundness
        } else {
            0.5
        };
        let exponent = if roundness < 0.0 {
            2.0 * 4.0_f64.powf(-roundness)
        } else {
            2.0
        };
        Self {
            centre,
            scale: (
                alpha.powf(1.0 / exponent) * 2.0 / width,
                (1.0 - alpha).powf(1.0 / exponent) * 2.0 / height,
            ),
            exponent: exponent as f32,
        }
    }

    /// `d` at a frame point: 0 at the centre, 1 at the corners of a centred
    /// shape.
    pub fn distance(&self, point: (f64, f64)) -> f32 {
        let a = ((point.0 - self.centre.0) * self.scale.0).abs() as f32;
        let b = ((point.1 - self.centre.1) * self.scale.1).abs() as f32;
        if self.exponent == 2.0 {
            (a * a + b * b).sqrt()
        } else {
            (a.powf(self.exponent) + b.powf(self.exponent)).powf(1.0 / self.exponent)
        }
    }

    /// The shape over a frame `factor` times coarser (its points divided
    /// by `factor`).
    pub fn scaled(&self, factor: f64) -> Self {
        Self {
            centre: (self.centre.0 / factor, self.centre.1 / factor),
            scale: (self.scale.0 * factor, self.scale.1 * factor),
            exponent: self.exponent,
        }
    }

    /// The shape's uniform: `(centre, scale)` and the exponent.
    pub(crate) fn uniform(&self) -> [f32; 5] {
        [
            self.centre.0 as f32,
            self.centre.1 as f32,
            self.scale.0 as f32,
            self.scale.1 as f32,
            self.exponent,
        ]
    }
}

/// A radial mask: 0 inside, rising through a smoothstep transition
/// `width` wide and centred on the distance `centre` to 1 outside
/// (`mask.wgsl`'s `radial_mask`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RadialMask {
    pub shape: RadialShape,
    /// The distance the transition is centred on.
    pub centre: f32,
    /// The transition's width.
    pub width: f32,
}

impl RadialMask {
    /// The mask's weight at a frame point: 0 inside, 1 where it is full.
    pub fn at(&self, point: (f64, f64)) -> f32 {
        let half = self.width * 0.5;
        smoothstep(
            self.centre - half,
            self.centre + half,
            self.shape.distance(point),
        )
    }

    /// The mask over a frame `factor` times coarser.
    pub fn scaled(&self, factor: f64) -> Self {
        Self {
            shape: self.shape.scaled(factor),
            ..*self
        }
    }

    /// Two vec4s: `[cx, cy, sx, sy]`, `[exponent, centre, width, 0]`.
    pub fn uniform(&self) -> [f32; 8] {
        let [cx, cy, sx, sy, exponent] = self.shape.uniform();
        [cx, cy, sx, sy, exponent, self.centre, self.width, 0.0]
    }
}

/// The exposed scene-linear level a local exposure protects highlights
/// against: raw clip, which the base tone curve shows at about 0.98
/// display-linear (and processes without a curve clip at).
pub const LOCAL_WHITE: f32 = 1.0;

/// Where a darkening's highlight sparing begins, in stops from
/// [`LOCAL_WHITE`]: scene mid grey, `log2(0.18)` (`mask.wgsl` has the same
/// literal).
pub const SPARE_FROM_STOPS: f32 = -2.473_931_2;

/// The smallest level whose stops are evaluated (`mask.wgsl` clamps the
/// same way, so `pow` and `log2` never see 0).
const LEVEL_FLOOR: f32 = 1e-10;

/// A scene-linear exposure offset with highlight protection (#197),
/// applied to exposed linear RGB (after the photo's exposure, before the
/// tone controls, the base tone curve and the LUT) at a mask's weight `w`.
///
/// Each pixel is scaled by one gain, so its hue and saturation are kept.
/// The gain is measured on the pixel's largest channel as a fraction `u` of
/// [`LOCAL_WHITE`], and `e = stops · w`:
///
/// - **Brightening** (`e > 0`, `g = 2^e`) rolls off towards white instead
///   of pushing past it: `u' = g·u / (1 + (gᵖ − 1)·uᵖ)^(1/p)`. It is `g·u`
///   in the shadows and mid tones, approaches but never passes white (no
///   pixel below raw clip is lifted past it, so brightening clips nothing
///   new), is strictly increasing in `u`, and leaves pixels at or above
///   white alone. The knee `p = 2^(1 − highlights)` is 2 at Highlights 0
///   (only the brightest tones are held back) and 1 at 100 (bright tones
///   are spared broadly).
/// - **Darkening** (`e < 0`) spares bright tones by Highlights:
///   `2^(e·(1 − highlights·S))`, where `S` rises smoothly from mid grey to
///   white in stops, so a lamp or the sky keeps its brightness. This
///   is strictly increasing in `u` too.
///
/// At a weight or an offset of 0 the gain is exactly 1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LocalExposure {
    /// The offset in stops at full weight, positive brightens.
    pub stops: f32,
    /// `0..=1`: how much highlights are spared.
    pub highlights: f32,
}

impl LocalExposure {
    pub fn new(stops: f32, highlights: f32) -> Self {
        Self {
            stops,
            highlights: highlights.clamp(0.0, 1.0),
        }
    }

    /// The brightening knee `p`.
    pub fn rolloff(&self) -> f32 {
        (1.0 - self.highlights).exp2()
    }

    /// The linear gain for an exposed pixel at weight `weight`.
    pub fn gain(&self, exposed: [f32; 3], weight: f32) -> f32 {
        let stops = self.stops * weight;
        if stops == 0.0 {
            return 1.0;
        }
        let peak = exposed[0].max(exposed[1]).max(exposed[2]);
        // NaN compares false, so it is treated like black.
        let level = if peak > LEVEL_FLOOR * LOCAL_WHITE {
            peak / LOCAL_WHITE
        } else {
            LEVEL_FLOOR
        };
        if stops > 0.0 {
            if level >= 1.0 {
                return 1.0;
            }
            let g = stops.exp2();
            let p = self.rolloff();
            g / (1.0 + (g.powf(p) - 1.0) * level.powf(p)).powf(1.0 / p)
        } else {
            let spared = self.highlights * smoothstep(SPARE_FROM_STOPS, 0.0, level.log2());
            (stops * (1.0 - spared)).exp2()
        }
    }

    /// `exposed` with the offset at `weight`.
    pub fn apply(&self, exposed: [f32; 3], weight: f32) -> [f32; 3] {
        let gain = self.gain(exposed, weight);
        exposed.map(|channel| channel * gain)
    }

    /// `mask.wgsl`'s `local_exposure_gain` arguments: `[stops,
    /// highlights, p]`.
    pub fn uniform(&self) -> [f32; 3] {
        [self.stops, self.highlights, self.rolloff()]
    }
}

/// A local exposure through a radial mask: the post-crop vignette's
/// Exposure style, and the shape of a radial local adjustment (#198).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MaskedExposure {
    pub mask: RadialMask,
    pub exposure: LocalExposure,
}

impl MaskedExposure {
    /// `exposed` at a frame point.
    pub fn apply(&self, exposed: [f32; 3], point: (f64, f64)) -> [f32; 3] {
        self.exposure.apply(exposed, self.mask.at(point))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tone_adjustments::MID_GREY;

    fn grey_gain(exposure: LocalExposure, level: f32) -> f32 {
        exposure.gain([level; 3], 1.0)
    }

    /// A grey ramp over 14 stops below white to 2 above.
    fn ramp() -> impl Iterator<Item = f32> {
        (0..=640).map(|step| LOCAL_WHITE * 2_f32.powf(-14.0 + step as f32 * 0.025))
    }

    #[test]
    fn sparing_starts_at_mid_grey() {
        assert!((SPARE_FROM_STOPS - (MID_GREY / LOCAL_WHITE).log2()).abs() < 1e-6);
    }

    #[test]
    fn no_offset_or_weight_is_exactly_no_change() {
        let exposure = LocalExposure::new(1.5, 0.3);
        for pixel in [
            [0.0; 3],
            [0.2, 0.1, 0.05],
            [3.0, 2.0, 1.0],
            [f32::NAN, 0.1, 0.2],
        ] {
            assert_eq!(exposure.gain(pixel, 0.0), 1.0);
            assert_eq!(LocalExposure::new(0.0, 0.0).gain(pixel, 1.0), 1.0);
        }
        assert_eq!(exposure.apply([0.2, 0.1, 0.05], 0.0), [0.2, 0.1, 0.05]);
    }

    #[test]
    fn brightening_lifts_shadows_fully_and_never_passes_white() {
        for highlights in [0.0, 0.25, 0.5, 1.0] {
            for stops in [0.25, 1.0, 2.0] {
                let exposure = LocalExposure::new(stops, highlights);
                let mut previous = 0.0;
                for level in ramp() {
                    let out = level * grey_gain(exposure, level);
                    assert!(out > previous, "{stops} {highlights}: {level} -> {out}");
                    previous = out;
                    if level < LOCAL_WHITE {
                        assert!(out <= LOCAL_WHITE * (1.0 + 1e-6), "{level} -> {out}");
                        assert!(out >= level, "never darkens");
                    } else {
                        assert_eq!(out, level, "white and above are left alone");
                    }
                }
                // Deep shadows get the whole offset.
                let deep = grey_gain(exposure, 1e-4).log2();
                assert!((deep - stops).abs() < 0.02, "{stops} {highlights} {deep}");
            }
        }
        // At Highlights 0 mid grey gets most of +2 EV; more Highlights
        // spare it.
        let lifted = |highlights| grey_gain(LocalExposure::new(2.0, highlights), MID_GREY).log2();
        assert!(lifted(0.0) > 1.6, "{}", lifted(0.0));
        assert!(lifted(0.5) < lifted(0.0) && lifted(1.0) < lifted(0.5));
    }

    #[test]
    fn darkening_is_a_plain_offset_unless_highlights_spare_bright_tones() {
        let plain = LocalExposure::new(-2.0, 0.0);
        for level in ramp() {
            assert!((grey_gain(plain, level) - 0.25).abs() < 1e-6);
        }
        let spared = LocalExposure::new(-2.0, 1.0);
        assert!((grey_gain(spared, MID_GREY * 0.5) - 0.25).abs() < 1e-6);
        assert!((grey_gain(spared, LOCAL_WHITE) - 1.0).abs() < 1e-6);
        assert!((grey_gain(spared, 4.0 * LOCAL_WHITE) - 1.0).abs() < 1e-6);
        let mut previous = 0.0;
        for level in ramp() {
            let out = level * grey_gain(spared, level);
            assert!(out > previous, "{level} -> {out}");
            previous = out;
        }
    }

    #[test]
    fn one_gain_keeps_the_hue() {
        let pixel = [0.30, 0.15, 0.05];
        for exposure in [LocalExposure::new(2.0, 0.0), LocalExposure::new(-1.0, 0.6)] {
            let out = exposure.apply(pixel, 0.7);
            assert!((out[1] / out[0] - 0.5).abs() < 1e-6);
            assert!((out[2] / out[0] - 1.0 / 6.0).abs() < 1e-6);
        }
        // The largest channel is protected: a saturated red near clip
        // stays below it.
        let red = LocalExposure::new(2.0, 0.0).apply([0.9, 0.1, 0.1], 1.0);
        assert!(red[0] <= LOCAL_WHITE && red[0] > 0.9, "{red:?}");
    }

    #[test]
    fn a_masked_exposure_follows_its_mask() {
        let shape = RadialShape::new((300.0, 200.0), (150.0, 100.0), 0.0);
        let masked = MaskedExposure {
            mask: RadialMask {
                shape,
                centre: 0.7,
                width: 0.4,
            },
            exposure: LocalExposure::new(-1.0, 0.0),
        };
        let grey = [0.18; 3];
        assert_eq!(masked.apply(grey, (150.0, 100.0)), grey);
        let corner = masked.apply(grey, (0.0, 0.0))[0];
        assert!((corner - 0.09).abs() < 1e-6, "{corner}");
        let small = masked.mask.scaled(2.0);
        assert!((small.at((40.0, 30.0)) - masked.mask.at((80.0, 60.0))).abs() < 1e-6);
    }
}
