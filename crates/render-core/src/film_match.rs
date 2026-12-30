// SPDX-License-Identifier: GPL-3.0-or-later
//! The film's brightness match: the Film exposure that makes a look about
//! as bright as the photo without film. The Film panel asks for it once,
//! when Film is turned on, a stock is chosen or the output changes, and
//! writes it into the look's Camera exposure (a scan) or Print exposure
//! (a print), where it can be changed. Nothing matches on its own: a saved
//! look renders with the exposure it holds.
//!
//! Both sides are measured the same way, on the whole uncropped frame at
//! [`MATCH_LONG_EDGE`] pixels: the median of display luminance, weighted
//! by a Gaussian around the centre ([`midtones`]). Film has more contrast
//! than the develop without it, so a match of overall brightness (a
//! log-average, as first built) lifted the midtones by 0.2 to 0.5 stop on
//! day shots and 0.7 stop on a sunset silhouette; matching the median
//! keeps the midtones where the photo has them. Like the log-average, it
//! does not follow a few bright lights in a night shot. The film's response is not linear in exposure, so the exposure is
//! found by bisection, on a copy of the look's plan that differs only in
//! its exposure scale (scan) or print exposure (print). The copy drops the
//! spatial and random steps (grain, halation, the couplers' spread,
//! sharpening): they hardly move a 256-pixel average (0.1 stop at most on
//! the fixtures) and cost 30 times the colour model, which keeps a match
//! to tens of milliseconds, quick enough for the stock list's previews.

use develop_settings::{DevelopSettings, FilmLook, film_key};
use raw_loader::MosaicSource;

use crate::film_finish::{FilmInput, tap_film_input};
use crate::film_stage::{installed, options};
use crate::{RenderControl, RenderError, RenderRequest, SourceScale, render_source};

/// The long edge of the frames the match measures, pixels.
pub const MATCH_LONG_EDGE: u32 = 256;
/// The weight's standard deviation, as a share of the long edge.
const SIGMA: f64 = 0.2;
/// The bisection stops once the exposure is known this closely, stops.
const TOLERANCE_EV: f32 = 0.02;
/// The shares of the weight the match may measure at, in order: the
/// median, or a higher point if the photo is black there.
const SHARES: [f64; 3] = [0.5, 0.75, 0.9];
/// Display luminance at or below this is black for the match: the
/// no-film side is 8-bit, and sRGB 5/255 decodes to 0.0015.
const BLACK: f64 = 0.0015;

/// What the match measures, for one photo at one set of settings: the
/// brightness of the photo without film, and the film's input.
pub struct MatchFrame {
    /// The photo's display luminance without film, with each pixel's weight.
    shown: Vec<(f64, f64)>,
    /// The share of the weight measured ([`SHARES`]); `None` when the
    /// photo is black at all of them, and the match keeps the exposure.
    share: Option<f64>,
    film: FilmInput,
}

impl MatchFrame {
    /// Develops `source` at `settings` (without its crop, and without film)
    /// and keeps what a match needs. `look` only routes the develop through
    /// the film stage; any look that renders gives the same input.
    pub fn develop(
        source: &MosaicSource,
        settings: &DevelopSettings,
        look: &FilmLook,
        control: &RenderControl<'_>,
    ) -> Result<Self, RenderError> {
        let mut plain = settings.clone();
        plain.adjustments.film = None;
        plain.adjustments.geometry.crop = None;
        let request = |settings: &DevelopSettings| -> Result<RenderRequest, RenderError> {
            Ok(RenderRequest {
                long_edge: Some(MATCH_LONG_EDGE),
                ..RenderRequest::for_settings(settings)?
            })
        };
        let shown = render_source(source, &request(&plain)?, SourceScale::Binned, control)?;
        let shown = weighted(
            shown
                .rgb
                .chunks_exact(3)
                .map(|p| [p[0], p[1], p[2]].map(|v| f32::from(v) / 255.0)),
            shown.dimensions.width() as usize,
            shown.dimensions.height() as usize,
        );
        let mut filmed = plain;
        filmed.adjustments.film = Some(FilmLook {
            enabled: true,
            ..look.clone()
        });
        let filmed = request(&filmed)?;
        let (rendered, film) =
            tap_film_input(|| render_source(source, &filmed, SourceScale::Binned, control));
        rendered?;
        let film =
            film.ok_or_else(|| RenderError::Film("the film stage is not installed".into()))?;
        let share = measured_share(&shown);
        Ok(Self { shown, share, film })
    }

    /// The photo's brightness without film: its midtones ([`midtones`]),
    /// or a higher point of the weight if its centre is mostly black.
    pub fn target(&self) -> f64 {
        percentile(&self.shown, self.share.unwrap_or(0.5))
    }

    /// The share of the weight the match measures at: 0.5 (the
    /// midtones), higher if the photo's centre is mostly black, or `None`
    /// when it is black throughout and the match keeps the exposure.
    pub fn share(&self) -> Option<f64> {
        self.share
    }

    /// `look`'s brightness on this frame with its Camera exposure (a scan)
    /// or Print exposure (a print) at `ev`.
    pub fn brightness(&self, look: &FilmLook, ev: f32) -> Result<f64, String> {
        let adapter = installed().ok_or("the film stage is not installed")?;
        let film = &self.film;
        let plan = adapter.plan(film_key(look), film.pitch_um, film.full_pitch_um)?;
        let mut plan = (*plan).clone().without_spatial_effects();
        match (&mut plan.print, look.paper.is_some()) {
            (Some(print), true) => {
                print.print_exposure *= 2_f64.powf(f64::from(ev - look.print_exposure_ev));
            }
            _ => plan.expose.exposure_scale = 2_f64.powf(f64::from(ev)),
        }
        let out = plan
            .render_window(
                &film.input,
                film.width,
                film.height,
                film.origin,
                &options(film.pitch_um, film.seed),
            )
            .map_err(|error| error.to_string())?;
        let pixels = out.chunks_exact(3).map(|p| [p[0], p[1], p[2]]);
        Ok(percentile(
            &weighted(pixels, film.width, film.height),
            self.share.unwrap_or(0.5),
        ))
    }

    /// A slide `look` (a scan of a positive film) with the Camera exposure a
    /// careful photographer would give it: an averaging meter set to the
    /// film's speed (ISO 2720) reads the film's input, and its reading goes
    /// where such a meter puts it on the film's own curve, 0.09 below the
    /// speed point of ISO 2240 ([`SlideSpeed`]). It does not look at the
    /// photo without film, so the slide view gain does not move it. `None`
    /// for a print, a negative, or a black photo: the caller matches those.
    pub fn metered(&self, look: &FilmLook) -> Result<Option<FilmLook>, String> {
        if look.paper.is_some() {
            return Ok(None);
        }
        let adapter = installed().ok_or("the film stage is not installed")?;
        let film = &self.film;
        let plan = adapter.plan(film_key(look), film.pitch_um, film.full_pitch_um)?;
        let Some(speed) = SlideSpeed::of(&plan) else {
            return Ok(None);
        };
        let luminance = plan.expose.rgb_to_xyz[1];
        let reading = metered(
            film.input
                .chunks_exact(3)
                .map(|p| (0..3).map(|c| luminance[c] * f64::from(p[c])).sum::<f64>()),
            film.width,
            film.height,
        );
        let white: f64 = luminance.iter().sum();
        if reading <= 0.0 || white <= 0.0 {
            return Ok(None);
        }
        // The input is linear: a grey as bright as the reading exposes the
        // film `reading / white` times as much as the input's white.
        let mut expose = plan.expose.clone();
        expose.exposure_scale = 1.0;
        let log_e = (expose.expose([1.0; 3])[1] * reading / white).log10();
        let (_, min, max) = FilmLook::RANGES[0];
        let ev = ((speed.log_h_metered() - log_e) / 2_f64.log10()) as f32;
        let mut placed = look.clone();
        placed.exposure_ev = (ev.clamp(min, max) * 100.0).round() / 100.0;
        placed
            .sanitized()
            .map(Some)
            .map_err(|error| error.to_string())
    }

    /// `look` with the Camera exposure (a scan) or Print exposure (a print)
    /// that makes it about as bright as the photo without film, within the
    /// control's range. Other settings are kept. `None` when there is
    /// nothing to match: the photo is black where it would be measured, or
    /// darker than the film can be. The look's exposure then stays as the
    /// user has it.
    pub fn matched(&self, look: &FilmLook) -> Result<Option<FilmLook>, String> {
        if self.share.is_none() {
            return Ok(None);
        }
        let target = self.target();
        let print = look.paper.is_some();
        let control = usize::from(print);
        let (_, min, max) = FilmLook::RANGES[control];
        // Brightness rises with camera exposure and falls with print
        // exposure: search on `sign · ev`, which it rises with.
        let sign = if print { -1.0 } else { 1.0 };
        let at = |x: f32| self.brightness(look, sign * x);
        let (mut low, mut high) = if print { (-max, -min) } else { (min, max) };
        if target <= at(low)? {
            // The film cannot get as dark as the photo (a paper's black,
            // say): the end of the range would only look like a match.
            return Ok(None);
        }
        let x = if target >= at(high)? {
            high
        } else {
            while high - low > TOLERANCE_EV {
                let mid = 0.5 * (low + high);
                if at(mid)? < target {
                    low = mid;
                } else {
                    high = mid;
                }
            }
            0.5 * (low + high)
        };
        let ev = (sign * x * 100.0).round() / 100.0;
        let mut matched = look.clone();
        if print {
            matched.print_exposure_ev = ev;
        } else {
            matched.exposure_ev = ev;
        }
        matched
            .sanitized()
            .map(Some)
            .map_err(|error| error.to_string())
    }
}

/// ISO 2720's reflected-light meter: its calibration constant and lens
/// transmission factor. A meter set to a film's speed S gives the scene's
/// average `q · K / S` lux-seconds on the film.
const METER_K: f64 = 12.5;
const METER_Q: f64 = 0.65;
/// ISO 2240's reversal speed: `S = 10 / H_m`.
const SPEED_CONSTANT: f64 = 10.0;
/// The log exposures [`SlideSpeed::of`] samples the film's curve at.
const CURVE_LOG_E: (f64, f64, f64) = (-4.0, 4.0, 0.01);

/// A slide film's speed points (ISO 2240), on its neutral ISO visual
/// density curve (ISO 5-3, V(lambda) times illuminant A, as ISO 2240 asks),
/// in the model's log exposure under the profile's reference light: `H_x` where the density is
/// `D_min + 0.2` (the highlights) and `H_s` where it is `D_min + 2.0` (the
/// shadows). The model's exposure has no lux-seconds, so only where a
/// meter puts the scene relative to them is known: no speed in ISO.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SlideSpeed {
    pub d_min: f64,
    pub log_h_x: f64,
    pub log_h_s: f64,
}

impl SlideSpeed {
    /// The speed points of a curve, `(log exposure, density)` samples in
    /// rising exposure; `None` unless the density falls with exposure (a
    /// positive) from above `D_min + 2.0`.
    pub fn from_curve(curve: &[(f64, f64)]) -> Option<Self> {
        let d_min = curve.iter().map(|p| p.1).fold(f64::INFINITY, f64::min);
        let (first, last) = (curve.first()?.1, curve.last()?.1);
        if !d_min.is_finite() || first <= last || first < d_min + 2.0 {
            return None;
        }
        // The first exposure at which the falling density reaches `d`.
        let at = |d: f64| {
            curve.windows(2).find_map(|w| {
                let ((x0, d0), (x1, d1)) = (w[0], w[1]);
                (d0 >= d && d1 <= d && d0 > d1).then(|| x0 + (d0 - d) / (d0 - d1) * (x1 - x0))
            })
        };
        Some(Self {
            d_min,
            log_h_x: at(d_min + 0.2)?,
            log_h_s: at(d_min + 2.0)?,
        })
    }

    /// The speed points of `plan`'s film; `None` for a negative or B&W film.
    pub fn of(plan: &film_model::Plan) -> Option<Self> {
        let (low, high, step) = CURVE_LOG_E;
        let steps = ((high - low) / step).round() as usize;
        let curve: Option<Vec<(f64, f64)>> = (0..=steps)
            .map(|i| {
                let log_e = low + step * i as f64;
                plan.neutral_visual(log_e).map(|d| (log_e, d))
            })
            .collect();
        Self::from_curve(&curve?)
    }

    /// The speed point, `log10(sqrt(H_x · H_s))`.
    pub fn log_h_m(&self) -> f64 {
        0.5 * (self.log_h_x + self.log_h_s)
    }

    /// Where a meter set to the film's speed puts the scene's average:
    /// `q · K / S = 0.8125 · H_m`, 0.09 below the speed point.
    pub fn log_h_metered(&self) -> f64 {
        self.log_h_m() + (METER_Q * METER_K / SPEED_CONSTANT).log10()
    }
}

/// The centre-weighted median luminance of display sRGB pixels
/// (`width × height`, row by row, each channel `0..=1`): the display
/// luminance below which half the weight of a Gaussian of [`SIGMA`] of the
/// long edge around the centre lies.
pub fn midtones(pixels: impl Iterator<Item = [f32; 3]>, width: usize, height: usize) -> f64 {
    percentile(&weighted(pixels, width, height), 0.5)
}

/// The centre-weighted mean of linear luminances (`width × height`, row by
/// row), weighted as [`midtones`]: an averaging meter that favours the
/// centre.
pub fn metered(luminance: impl Iterator<Item = f64>, width: usize, height: usize) -> f64 {
    let (mut sum, mut total) = (0.0, 0.0);
    for (at, y) in luminance.enumerate() {
        let weight = centre_weight(at, width, height);
        sum += weight * y;
        total += weight;
    }
    if total > 0.0 { sum / total } else { 0.0 }
}

/// The first of [`SHARES`] at which `shown` is brighter than [`BLACK`].
/// A centre that is half crushed to black has no median to match: the
/// film would be pushed to the end of the exposure range to reach it.
fn measured_share(shown: &[(f64, f64)]) -> Option<f64> {
    SHARES
        .into_iter()
        .find(|&share| percentile(shown, share) > BLACK)
}

/// Each pixel's display luminance and centre weight.
fn weighted(
    pixels: impl Iterator<Item = [f32; 3]>,
    width: usize,
    height: usize,
) -> Vec<(f64, f64)> {
    pixels
        .enumerate()
        .map(|(at, [r, g, b])| {
            let luminance = 0.2126 * decode(r) + 0.7152 * decode(g) + 0.0722 * decode(b);
            (luminance, centre_weight(at, width, height))
        })
        .collect()
}

/// The weight of pixel `at` (row by row): a Gaussian of [`SIGMA`] of the
/// long edge around the frame's centre.
fn centre_weight(at: usize, width: usize, height: usize) -> f64 {
    let long = width.max(height).max(1) as f64;
    let spread = 2.0 * (SIGMA * long) * (SIGMA * long);
    let (centre_x, centre_y) = (width as f64 / 2.0, height as f64 / 2.0);
    let (x, y) = (
        (at % width.max(1)) as f64 + 0.5,
        (at / width.max(1)) as f64 + 0.5,
    );
    (-((x - centre_x).powi(2) + (y - centre_y).powi(2)) / spread).exp()
}

/// The luminance below which `share` of the weight lies.
fn percentile(pixels: &[(f64, f64)], share: f64) -> f64 {
    let mut sorted = pixels.to_vec();
    sorted.sort_by(|a, b| a.0.total_cmp(&b.0));
    let part = share * sorted.iter().map(|(_, weight)| weight).sum::<f64>();
    let mut below = 0.0;
    for (luminance, weight) in &sorted {
        below += weight;
        if below >= part {
            return *luminance;
        }
    }
    0.0
}

fn decode(value: f32) -> f64 {
    let value = f64::from(value.clamp(0.0, 1.0));
    if value <= 0.040_45 {
        value / 12.92
    } else {
        ((value + 0.055) / 1.055).powf(2.4)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn midtones_are_a_median_that_favours_the_centre() {
        let grey = |v: f32| [v; 3];
        // An even frame reads as its own luminance.
        let even = midtones(std::iter::repeat_n(grey(0.5), 100), 10, 10);
        assert!((even - decode(0.5)).abs() < 1e-9);
        // A few bright pixels do not move the median.
        let lamps = midtones(
            (0..100).map(|at| grey(if at % 10 == 0 { 1.0 } else { 0.1 })),
            10,
            10,
        );
        assert!((lamps - decode(0.1)).abs() < 1e-9, "{lamps}");
        // A bright centre counts for more than bright corners.
        let spot = |centre: bool| {
            midtones(
                (0..100).map(|at| {
                    let (x, y) = (at % 10, at / 10);
                    let lit = if centre {
                        (2..8).contains(&x) && (2..8).contains(&y)
                    } else {
                        !(2..8).contains(&x) && !(2..8).contains(&y)
                    };
                    grey(if lit { 0.9 } else { 0.2 })
                }),
                10,
                10,
            )
        };
        assert!(spot(true) > spot(false));
    }

    /// A straight falling curve: density `top - gamma · log_e`, floored at
    /// `floor`, sampled every 0.01 from -3 to 3.
    fn slide_curve(top: f64, gamma: f64, floor: f64) -> Vec<(f64, f64)> {
        (0..=600)
            .map(|i| {
                let log_e = -3.0 + 0.01 * f64::from(i);
                (log_e, (top - gamma * log_e).max(floor))
            })
            .collect()
    }

    #[test]
    fn a_slide_is_metered_below_its_speed_point() {
        // Dmin 0.2: H_x at density 0.4 (log_e 1.2), H_s at 2.2 (log_e 0.0).
        let speed = SlideSpeed::from_curve(&slide_curve(2.2, 1.5, 0.2)).expect("a slide");
        assert!((speed.d_min - 0.2).abs() < 1e-9);
        assert!((speed.log_h_x - 1.2).abs() < 1e-6, "{speed:?}");
        assert!(speed.log_h_s.abs() < 1e-6, "{speed:?}");
        assert!((speed.log_h_m() - 0.6).abs() < 1e-6);
        // ISO 2720's meter at ISO 2240's speed: 0.8125 H_m.
        assert!((speed.log_h_metered() - (0.6 + 0.8125_f64.log10())).abs() < 1e-6);
    }

    #[test]
    fn negatives_and_short_curves_have_no_slide_speed() {
        // A negative's density rises with exposure.
        let negative: Vec<(f64, f64)> = slide_curve(2.2, 1.5, 0.2)
            .into_iter()
            .map(|(x, d)| (-x, d))
            .rev()
            .collect();
        assert_eq!(SlideSpeed::from_curve(&negative), None);
        // A positive that never reaches D_min + 2.0 has no shadow point.
        assert_eq!(SlideSpeed::from_curve(&slide_curve(1.0, 0.3, 0.2)), None);
        assert_eq!(SlideSpeed::from_curve(&[]), None);
    }

    #[test]
    fn the_meter_averages_linear_light_and_favours_the_centre() {
        // An even frame reads as itself; one bright pixel moves an average
        // (unlike the median the match uses).
        assert!((metered(std::iter::repeat_n(0.18, 100), 10, 10) - 0.18).abs() < 1e-12);
        let lamp = metered((0..100).map(|at| if at == 0 { 10.0 } else { 0.1 }), 10, 10);
        assert!(lamp > 0.1);
        // A bright pixel counts for more at the centre than in a corner.
        let lamp_at =
            |lit: usize| metered((0..100).map(|at| if at == lit { 1.0 } else { 0.1 }), 10, 10);
        assert!(lamp_at(55) > lamp_at(0));
    }

    #[test]
    fn a_black_centre_is_measured_higher_up_or_not_at_all() {
        let frame = |centre: f32, edge: f32| {
            weighted(
                (0..400).map(|at| {
                    let (x, y) = (at % 20, at / 20);
                    let inside = (5..15).contains(&x) && (5..15).contains(&y);
                    [if inside { centre } else { edge }; 3]
                }),
                20,
                20,
            )
        };
        // A lit frame is matched at its median.
        assert_eq!(measured_share(&frame(0.4, 0.2)), Some(0.5));
        // A black centre with lit edges is matched on the edges.
        let dark_centre = frame(0.0, 0.4);
        assert!(percentile(&dark_centre, 0.5) <= BLACK);
        let share = measured_share(&dark_centre).expect("a lit part");
        assert!(share > 0.5 && percentile(&dark_centre, share) > BLACK);
        // An all but black frame keeps its exposure.
        assert_eq!(measured_share(&frame(0.0, 0.01)), None);
    }
}
