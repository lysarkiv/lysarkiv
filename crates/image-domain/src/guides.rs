//! Guided perspective (#129): the Vertical and Horizontal perspective and
//! the straighten angle that make drawn guides plumb or level.
//!
//! # Model
//!
//! A guide is a segment of the oriented frame (the photo as shown before
//! any correction, [`crate::Geometry`]) that should be vertical or
//! horizontal in the result. The correction is the one [`crate::Warp`]
//! renders: a lens-corrected point `n` (normalised about the frame centre
//! by the half-diagonal `s`, radial distortion removed) shows on the canvas
//! at `T · R(ω) · n` (projectively), and the canvas turns clockwise on
//! screen by the straighten angle `θ`. `T` only translates and scales
//! uniformly, so it keeps every direction: a guide from `a` to `b` points
//! along `Rot(θ) · (π(R(ω)·b) − π(R(ω)·a))` in the result, with `π` the
//! perspective division. That is the projective image of a line; it does
//! not depend on where along the line the two points lie.
//!
//! The residual of a guide is its angle from its axis in the result
//! (`atan(dx/dy)` for a vertical, `atan(dy/dx)` for a horizontal), so it is
//! the same whichever way the guide was drawn. The solve is a small
//! Levenberg–Marquardt (damped Gauss–Newton) least-squares fit of
//! `(ω_x, ω_y, θ)` over those residuals, with a numerical Jacobian, each
//! step clamped to the slider ranges (±[`crate::MAX_TILT_DEGREES`] of tilt,
//! ±[`crate::Geometry::MAX_STRAIGHTEN`]), started from the photo's current
//! values and from no tilt, keeping the better fit.
//!
//! # What the guides solve
//!
//! In vanishing-point terms, two vertical guides meet at the image of the
//! vertical direction `v` (`v = l₁ × l₂` for their lines `lᵢ`); the result
//! has them plumb exactly when `Rz(θ) · R(ω) · v ∝ e_y`, two conditions.
//! Likewise two horizontals fix `e_x`. So:
//!
//! - **One guide**: the straighten angle only (like the ruler, #120); a
//!   single line cannot tell a tilt from a turn, and a turn is the smaller
//!   change. The tilt stays as it was.
//! - **Two verticals**: Vertical and the straighten angle; Horizontal stays.
//! - **Two horizontals**: Horizontal and the straighten angle; Vertical
//!   stays.
//! - **Two of one axis and one of the other**: all three. Once two
//!   verticals are plumb, a turn of the camera about the vertical keeps
//!   them plumb and levels the third guide (and likewise the other way
//!   round).
//! - **Two and two**: all three, in the least-squares sense. The model's
//!   lens has the focal length `s` (a 90° diagonal field of view), so two
//!   vanishing directions are orthogonal only when the photo's real field
//!   of view matches; otherwise the four guides cannot all be exact and
//!   [`GuidedSolution::residual_degrees`] says by how much they disagree.
//! - **One vertical and one horizontal**: the straighten angle only, again
//!   in the least-squares sense.
//!
//! The distortion slider is not solved: guides are mapped through the
//! current radial correction first, so they are straight lines of the
//! lens-corrected image.
//!
//! All of this is textbook projective geometry (Hartley & Zisserman,
//! ch. 2 and 8: lines and vanishing points under a rotation-induced
//! homography) and a standard damped least-squares solve; nothing here is
//! taken from another raw developer.

use crate::warp::{combined_radial, fold_radius, rotation, undistort};
use crate::{Geometry, LensDistortion, MAX_TILT_DEGREES, Tilt, radial_k1};

/// At most this many guides of each axis.
pub const MAX_GUIDES_PER_AXIS: usize = 2;
/// The shortest guide, as a fraction of the frame's half-diagonal.
pub const MIN_GUIDE_LENGTH: f64 = 0.01;
/// Guides that end up within this many degrees of their axes agree.
pub const CONSISTENT_DEGREES: f64 = 0.5;
/// Two guides of one axis this close to one line (as a fraction of the
/// half-diagonal) are the same line: they fix no vanishing point.
const ON_ONE_LINE: f64 = 2e-3;

/// The direction a guide should have.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "snake_case")
)]
pub enum GuideAxis {
    /// Plumb.
    Vertical,
    /// Level.
    Horizontal,
}

impl GuideAxis {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Vertical => "vertical",
            Self::Horizontal => "horizontal",
        }
    }

    /// The axis after the frame turns a quarter turn.
    pub const fn turned(self) -> Self {
        match self {
            Self::Vertical => Self::Horizontal,
            Self::Horizontal => Self::Vertical,
        }
    }
}

/// A segment of the oriented frame, in its pixels (y down), that should
/// lie along `axis`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Guide {
    pub axis: GuideAxis,
    pub start: (f64, f64),
    pub end: (f64, f64),
}

/// Why guides solve nothing.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GuideError {
    NoGuides,
    /// More than [`MAX_GUIDES_PER_AXIS`] guides of an axis.
    TooMany(GuideAxis),
    /// A guide shorter than [`MIN_GUIDE_LENGTH`].
    TooShort,
    /// Two guides of an axis on one line.
    OnOneLine(GuideAxis),
    /// A guide end the lens correction does not reach, or not finite.
    OutsideLens,
}

impl std::fmt::Display for GuideError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoGuides => write!(f, "no guides"),
            Self::TooMany(axis) => {
                write!(f, "at most {MAX_GUIDES_PER_AXIS} {} guides", axis.label())
            }
            Self::TooShort => write!(f, "a guide is too short"),
            Self::OnOneLine(axis) => write!(f, "the two {} guides lie on one line", axis.label()),
            Self::OutsideLens => write!(f, "a guide ends outside the corrected photo"),
        }
    }
}

impl std::error::Error for GuideError {}

/// What the guides solved.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GuidedSolution {
    /// The photo's geometry with the solved Vertical, Horizontal and
    /// straighten angle; everything else (and an unsolved tilt) as given.
    pub geometry: Geometry,
    /// Whether Vertical, and Horizontal, were solved.
    pub solves_vertical: bool,
    pub solves_horizontal: bool,
    /// The largest angle, in degrees, between a guide and its axis in the
    /// result: about 0 when the guides agree.
    pub residual_degrees: f64,
    /// Whether a value stopped at its slider's limit.
    pub clamped: bool,
}

impl GuidedSolution {
    /// Whether every guide is within [`CONSISTENT_DEGREES`] of its axis.
    pub fn is_consistent(&self) -> bool {
        self.residual_degrees <= CONSISTENT_DEGREES
    }
}

/// A guide in normalised lens-corrected coordinates.
#[derive(Clone, Copy, Debug)]
struct LensLine {
    axis: GuideAxis,
    a: (f64, f64),
    b: (f64, f64),
}

/// `(ω_x, ω_y, θ)` in radians.
type Params = [f64; 3];

/// Solves the Vertical and Horizontal perspective and straighten angle of a
/// photo whose oriented frame is `oriented` pixels and whose geometry is
/// `base`, so `guides` lie along their axes (see the module documentation
/// for which values each set of guides solves). Values a set does not
/// solve, and the crop, turns, flip and distortion, are kept from `base`.
pub fn solve_guides(
    oriented: (u32, u32),
    base: Geometry,
    lens: Option<&LensDistortion>,
    guides: &[Guide],
) -> Result<GuidedSolution, GuideError> {
    if guides.is_empty() {
        return Err(GuideError::NoGuides);
    }
    let count = |axis| guides.iter().filter(|guide| guide.axis == axis).count();
    let (verticals, horizontals) = (count(GuideAxis::Vertical), count(GuideAxis::Horizontal));
    for (axis, n) in [
        (GuideAxis::Vertical, verticals),
        (GuideAxis::Horizontal, horizontals),
    ] {
        if n > MAX_GUIDES_PER_AXIS {
            return Err(GuideError::TooMany(axis));
        }
    }
    let lines = lens_lines(oriented, base.distortion, base.lens(lens), guides)?;
    for axis in [GuideAxis::Vertical, GuideAxis::Horizontal] {
        let mut same = lines.iter().filter(|line| line.axis == axis);
        if let (Some(first), Some(second)) = (same.next(), same.next())
            && on_one_line(first, second)
        {
            return Err(GuideError::OnOneLine(axis));
        }
    }

    let solves_vertical = verticals >= 2 || (verticals == 1 && horizontals >= 2);
    let solves_horizontal = horizontals >= 2 || (horizontals == 1 && verticals >= 2);
    let active = [solves_vertical, solves_horizontal, true];
    let tilt_limit = MAX_TILT_DEGREES.to_radians();
    let limits = [
        tilt_limit,
        tilt_limit,
        f64::from(Geometry::MAX_STRAIGHTEN).to_radians(),
    ];
    let tilt = Tilt::from_sliders(base.perspective_vertical, base.perspective_horizontal);
    let current = clamp(
        [
            tilt.x,
            tilt.y,
            f64::from(base.straighten_degrees).to_radians(),
        ],
        limits,
    );
    let untilted = |theta: f64| {
        let mut start = current;
        for index in 0..2 {
            if active[index] {
                start[index] = 0.0;
            }
        }
        start[2] = theta;
        start
    };
    let (params, _) = [current, untilted(current[2]), untilted(0.0)]
        .into_iter()
        .map(|start| refine(&lines, start, active, limits))
        .fold((current, f64::INFINITY), |best, fit| {
            if fit.1 < best.1 { fit } else { best }
        });

    let (vertical, horizontal) = Tilt {
        x: params[0],
        y: params[1],
    }
    .to_sliders();
    let slider = |value: f64| (value as f32).clamp(-Geometry::MAX_WARP, Geometry::MAX_WARP) + 0.0;
    let mut geometry = base;
    if solves_vertical {
        geometry.perspective_vertical = slider(vertical);
    }
    if solves_horizontal {
        geometry.perspective_horizontal = slider(horizontal);
    }
    geometry.straighten_degrees = (params[2].to_degrees() as f32)
        .clamp(-Geometry::MAX_STRAIGHTEN, Geometry::MAX_STRAIGHTEN)
        + 0.0;
    // Measured with the values as stored.
    let stored = Tilt::from_sliders(
        geometry.perspective_vertical,
        geometry.perspective_horizontal,
    );
    let residual_degrees = residuals(
        &lines,
        [
            stored.x,
            stored.y,
            f64::from(geometry.straighten_degrees).to_radians(),
        ],
    )
    .map_or(f64::INFINITY, |residuals| {
        residuals
            .iter()
            .fold(0.0_f64, |worst, residual| worst.max(residual.abs()))
            .to_degrees()
    });
    let clamped = (0..3).any(|index| active[index] && params[index].abs() >= limits[index] - 1e-9);
    Ok(GuidedSolution {
        geometry,
        solves_vertical,
        solves_horizontal,
        residual_degrees,
        clamped,
    })
}

/// The guides in normalised lens-corrected coordinates: about the frame
/// centre, in half-diagonals, with `distortion`'s and the lens profile's
/// radial map (and its fill scale, #92) undone.
fn lens_lines(
    oriented: (u32, u32),
    distortion: f32,
    lens: Option<&LensDistortion>,
    guides: &[Guide],
) -> Result<Vec<LensLine>, GuideError> {
    let (w, h) = (f64::from(oriented.0.max(1)), f64::from(oriented.1.max(1)));
    let (cx, cy) = (w * 0.5, h * 0.5);
    let (radial, scale) = combined_radial([radial_k1(distortion), 0.0, 0.0], lens);
    let s = w.hypot(h) * 0.5 * scale;
    let max_radius2 = fold_radius(radial).powi(2);
    let lens = |p: (f64, f64)| {
        undistort(radial, max_radius2, ((p.0 - cx) / s, (p.1 - cy) / s))
            .ok_or(GuideError::OutsideLens)
    };
    guides
        .iter()
        .map(|guide| {
            let (a, b) = (lens(guide.start)?, lens(guide.end)?);
            if (b.0 - a.0).hypot(b.1 - a.1) < MIN_GUIDE_LENGTH {
                return Err(GuideError::TooShort);
            }
            Ok(LensLine {
                axis: guide.axis,
                a,
                b,
            })
        })
        .collect()
}

fn on_one_line(first: &LensLine, second: &LensLine) -> bool {
    let distance = |line: &LensLine, p: (f64, f64)| {
        let (dx, dy) = (line.b.0 - line.a.0, line.b.1 - line.a.1);
        (dx * (p.1 - line.a.1) - dy * (p.0 - line.a.0)).abs() / dx.hypot(dy)
    };
    distance(first, second.a) <= ON_ONE_LINE && distance(first, second.b) <= ON_ONE_LINE
}

/// Each guide's angle from its axis in the result, in radians; `None` when
/// a guide end is behind the virtual camera.
fn residuals(lines: &[LensLine], params: Params) -> Option<Vec<f64>> {
    let r = rotation(Tilt {
        x: params[0],
        y: params[1],
    });
    let project = |n: (f64, f64)| {
        let z = r[6] * n.0 + r[7] * n.1 + r[8];
        (z > 1e-9).then(|| {
            (
                (r[0] * n.0 + r[1] * n.1 + r[2]) / z,
                (r[3] * n.0 + r[4] * n.1 + r[5]) / z,
            )
        })
    };
    let (sin, cos) = params[2].sin_cos();
    lines
        .iter()
        .map(|line| {
            let (a, b) = (project(line.a)?, project(line.b)?);
            let (dx, dy) = (b.0 - a.0, b.1 - a.1);
            // The straighten angle turns the canvas clockwise on screen.
            let (tx, ty) = (cos * dx - sin * dy, sin * dx + cos * dy);
            let angle = match line.axis {
                GuideAxis::Vertical => (tx / ty).atan(),
                GuideAxis::Horizontal => (ty / tx).atan(),
            };
            angle.is_finite().then_some(angle)
        })
        .collect()
}

fn cost(lines: &[LensLine], params: Params) -> f64 {
    residuals(lines, params).map_or(f64::INFINITY, |residuals| {
        residuals.iter().map(|residual| residual * residual).sum()
    })
}

fn clamp(params: Params, limits: [f64; 3]) -> Params {
    std::array::from_fn(|index| params[index].clamp(-limits[index], limits[index]))
}

/// Levenberg–Marquardt over the `active` parameters from `start`, each step
/// clamped to `limits`. Returns the parameters and their cost.
fn refine(lines: &[LensLine], start: Params, active: [bool; 3], limits: [f64; 3]) -> (Params, f64) {
    const STEP: f64 = 1e-7;
    let indices: Vec<usize> = (0..3).filter(|&index| active[index]).collect();
    let mut params = start;
    let mut current = cost(lines, params);
    if !current.is_finite() {
        return (params, current);
    }
    let mut lambda = 1e-3;
    for _ in 0..100 {
        let Some(r) = residuals(lines, params) else {
            break;
        };
        // Central differences, one-sided where a side is invalid.
        let columns: Vec<Vec<f64>> = indices
            .iter()
            .map(|&index| {
                let shifted = |by: f64| {
                    let mut p = params;
                    p[index] += by;
                    residuals(lines, p)
                };
                match (shifted(STEP), shifted(-STEP)) {
                    (Some(up), Some(down)) => up
                        .iter()
                        .zip(&down)
                        .map(|(u, d)| (u - d) / (2.0 * STEP))
                        .collect(),
                    (Some(up), None) => up.iter().zip(&r).map(|(u, r)| (u - r) / STEP).collect(),
                    (None, Some(down)) => {
                        r.iter().zip(&down).map(|(r, d)| (r - d) / STEP).collect()
                    }
                    (None, None) => vec![0.0; r.len()],
                }
            })
            .collect();
        let n = indices.len();
        let mut normal = [[0.0; 3]; 3];
        let mut gradient = [0.0; 3];
        for i in 0..n {
            for j in 0..n {
                normal[i][j] = columns[i].iter().zip(&columns[j]).map(|(a, b)| a * b).sum();
            }
            gradient[i] = columns[i].iter().zip(&r).map(|(a, b)| a * b).sum();
        }
        let mut improved = false;
        while lambda < 1e12 {
            let mut damped = normal;
            for (i, row) in damped.iter_mut().enumerate().take(n) {
                row[i] += lambda * normal[i][i].max(1e-12);
            }
            let Some(delta) = solve_linear(damped, gradient.map(|g| -g), n) else {
                lambda *= 10.0;
                continue;
            };
            let mut candidate = params;
            for (k, &index) in indices.iter().enumerate() {
                candidate[index] += delta[k];
            }
            let candidate = clamp(candidate, limits);
            let next = cost(lines, candidate);
            if next < current {
                let moved = (0..3).fold(0.0_f64, |most, index| {
                    most.max((candidate[index] - params[index]).abs())
                });
                params = candidate;
                current = next;
                lambda = (lambda * 0.1).max(1e-12);
                improved = moved > 1e-13;
                break;
            }
            lambda *= 10.0;
        }
        if !improved || current < 1e-24 {
            break;
        }
    }
    (params, current)
}

/// Solves the leading `n × n` system `a · x = b` by Gaussian elimination
/// with partial pivoting.
fn solve_linear(mut a: [[f64; 3]; 3], mut b: [f64; 3], n: usize) -> Option<[f64; 3]> {
    for column in 0..n {
        let pivot =
            (column..n).max_by(|&i, &j| a[i][column].abs().total_cmp(&a[j][column].abs()))?;
        if a[pivot][column].abs() < 1e-300 {
            return None;
        }
        a.swap(column, pivot);
        b.swap(column, pivot);
        for row in column + 1..n {
            let factor = a[row][column] / a[column][column];
            let pivot_row = a[column];
            for (value, pivot) in a[row].iter_mut().zip(pivot_row).take(n).skip(column) {
                *value -= factor * pivot;
            }
            b[row] -= factor * b[column];
        }
    }
    let mut x = [0.0; 3];
    for row in (0..n).rev() {
        let sum: f64 = (row + 1..n).map(|k| a[row][k] * x[k]).sum();
        x[row] = (b[row] - sum) / a[row][row];
    }
    x.iter().all(|value| value.is_finite()).then_some(x)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: (u32, u32) = (6000, 4000);

    /// A guide that lies along `axis` in the result of `truth`, from `a` to
    /// `b` (pixels of the result: the canvas turned by the straighten angle
    /// about its centre), found in the oriented frame `frame` through the
    /// same warp the renderer uses.
    fn guide_in(
        frame: (u32, u32),
        truth: Geometry,
        axis: GuideAxis,
        a: (f64, f64),
        b: (f64, f64),
    ) -> Guide {
        guide_through(frame, truth, None, axis, a, b)
    }

    /// [`guide_in`] through the lens profile `lens` as well (#92).
    fn guide_through(
        frame: (u32, u32),
        truth: Geometry,
        lens: Option<&LensDistortion>,
        axis: GuideAxis,
        a: (f64, f64),
        b: (f64, f64),
    ) -> Guide {
        let (cx, cy) = (f64::from(frame.0) * 0.5, f64::from(frame.1) * 0.5);
        let (sin, cos) = f64::from(truth.straighten_degrees).to_radians().sin_cos();
        let warp = truth.warp_with_lens(frame, lens);
        let to_oriented = |q: (f64, f64)| {
            // Undo the clockwise turn about the centre.
            let (x, y) = (q.0 - cx, q.1 - cy);
            let canvas = (cos * x + sin * y + cx, -sin * x + cos * y + cy);
            match &warp {
                Some(warp) => warp.to_source(canvas).expect("a source"),
                None => canvas,
            }
        };
        Guide {
            axis,
            start: to_oriented(a),
            end: to_oriented(b),
        }
    }

    fn guide(truth: Geometry, axis: GuideAxis, a: (f64, f64), b: (f64, f64)) -> Guide {
        guide_in(FRAME, truth, axis, a, b)
    }

    fn verticals(truth: Geometry) -> [Guide; 2] {
        [
            guide(
                truth,
                GuideAxis::Vertical,
                (1500.0, 3300.0),
                (1500.0, 700.0),
            ),
            guide(
                truth,
                GuideAxis::Vertical,
                (4400.0, 600.0),
                (4400.0, 3200.0),
            ),
        ]
    }

    fn horizontals(truth: Geometry) -> [Guide; 2] {
        [
            guide(
                truth,
                GuideAxis::Horizontal,
                (900.0, 900.0),
                (5100.0, 900.0),
            ),
            guide(
                truth,
                GuideAxis::Horizontal,
                (5000.0, 3000.0),
                (1000.0, 3000.0),
            ),
        ]
    }

    fn scene(vertical: f32, horizontal: f32, degrees: f32, distortion: f32) -> Geometry {
        Geometry {
            perspective_vertical: vertical,
            perspective_horizontal: horizontal,
            straighten_degrees: degrees,
            distortion,
            ..Geometry::default()
        }
    }

    /// The tilt of `geometry`'s sliders, `ω`.
    fn omega(geometry: &Geometry) -> Tilt {
        Tilt::from_sliders(
            geometry.perspective_vertical,
            geometry.perspective_horizontal,
        )
    }

    #[track_caller]
    fn assert_recovers(found: &GuidedSolution, truth: Geometry) {
        let (got, want) = (omega(&found.geometry), omega(&truth));
        let tolerance = 1e-4_f64.to_radians().max(2e-6);
        assert!(
            (got.x - want.x).abs() < tolerance && (got.y - want.y).abs() < tolerance,
            "ω {got:?}, want {want:?}"
        );
        assert!(
            (found.geometry.straighten_degrees - truth.straighten_degrees).abs() < 1e-3,
            "θ {} want {}",
            found.geometry.straighten_degrees,
            truth.straighten_degrees
        );
        assert!(found.residual_degrees < 1e-3, "{}", found.residual_degrees);
        assert!(found.is_consistent() && !found.clamped);
    }

    /// Guides drawn on a photo whose lens profile is corrected (#92) solve
    /// through the profile: the keystone is recovered exactly with it, and
    /// with profile corrections off the same guides solve differently.
    #[test]
    fn guides_solve_through_the_lens_profile() {
        let lens = LensDistortion::new(FRAME, [-0.04, 0.0, 0.006]).expect("a barrel profile");
        let truth = scene(-30.0, 8.0, 1.5, 10.0);
        let line = |axis, a, b| guide_through(FRAME, truth, Some(&lens), axis, a, b);
        let guides = [
            line(GuideAxis::Vertical, (1500.0, 3300.0), (1500.0, 700.0)),
            line(GuideAxis::Vertical, (4400.0, 600.0), (4400.0, 3200.0)),
            line(GuideAxis::Horizontal, (900.0, 900.0), (5100.0, 900.0)),
        ];
        let base = scene(0.0, 0.0, 0.0, 10.0);
        let found = solve_guides(FRAME, base, Some(&lens), &guides).expect("solved");
        assert_recovers(&found, truth);
        let off = Geometry {
            profile_corrections: false,
            ..base
        };
        let ignored = solve_guides(FRAME, off, Some(&lens), &guides).expect("solved");
        assert!(
            ignored.residual_degrees > 1e-3
                || (ignored.geometry.perspective_vertical - truth.perspective_vertical).abs()
                    > 0.05,
            "{ignored:?}"
        );
    }

    #[test]
    fn two_verticals_recover_a_known_keystone_and_turn() {
        // A camera tilted up (Vertical −35) and turned 2°.
        let truth = scene(-35.0, 0.0, 2.0, 0.0);
        let found =
            solve_guides(FRAME, Geometry::default(), None, &verticals(truth)).expect("solved");
        assert!(found.solves_vertical && !found.solves_horizontal);
        assert_recovers(&found, truth);
        assert!((found.geometry.perspective_vertical + 35.0).abs() < 1e-3);
        // An unsolved Horizontal is kept, and the solve accounts for it.
        let kept = scene(-35.0, 12.0, 2.0, 0.0);
        let base = Geometry {
            perspective_horizontal: 12.0,
            ..Geometry::default()
        };
        let found = solve_guides(FRAME, base, None, &verticals(kept)).expect("solved");
        assert_eq!(found.geometry.perspective_horizontal, 12.0);
        assert_recovers(&found, kept);
    }

    #[test]
    fn two_horizontals_recover_horizontal_and_the_turn() {
        let truth = scene(0.0, 28.0, -3.5, 0.0);
        let found =
            solve_guides(FRAME, Geometry::default(), None, &horizontals(truth)).expect("solved");
        assert!(!found.solves_vertical && found.solves_horizontal);
        assert_recovers(&found, truth);
    }

    #[test]
    fn two_and_two_recover_everything_through_distortion() {
        // Distortion is not solved; the guides are read through it.
        let truth = scene(-22.0, 15.0, 1.5, 30.0);
        let base = Geometry {
            distortion: 30.0,
            straighten_degrees: -8.0,
            perspective_vertical: 40.0,
            ..Geometry::default()
        };
        let mut guides = verticals(truth).to_vec();
        guides.extend(horizontals(truth));
        let found = solve_guides(FRAME, base, None, &guides).expect("solved");
        assert!(found.solves_vertical && found.solves_horizontal);
        assert_recovers(&found, truth);
        assert_eq!(found.geometry.distortion, 30.0);
        // Two and one solve all three exactly too.
        let found = solve_guides(FRAME, base, None, &guides[..3]).expect("solved");
        assert!(found.solves_vertical && found.solves_horizontal);
        assert_recovers(&found, truth);
        let found = solve_guides(FRAME, base, None, &guides[1..]).expect("solved");
        assert_recovers(&found, truth);
    }

    #[test]
    fn one_guide_only_straightens() {
        let truth = scene(-10.0, 5.0, 4.0, 0.0);
        let base = Geometry {
            perspective_vertical: -10.0,
            perspective_horizontal: 5.0,
            ..Geometry::default()
        };
        for guide in [verticals(truth)[0], horizontals(truth)[1]] {
            let found = solve_guides(FRAME, base, None, &[guide]).expect("solved");
            assert!(!found.solves_vertical && !found.solves_horizontal);
            assert_recovers(&found, truth);
        }
    }

    /// The guides of a scene turned or mirrored with the frame solve the
    /// turned or mirrored sliders (`Geometry::rotate_clockwise`, `flip`).
    #[test]
    fn quarter_turns_and_flips_turn_the_solution() {
        let truth = scene(-25.0, 18.0, 2.5, -20.0);
        let mut guides = verticals(truth).to_vec();
        guides.extend(horizontals(truth));
        for turns in 0..4 {
            for flip in [false, true] {
                let mut geometry = Geometry {
                    distortion: truth.distortion,
                    ..Geometry::default()
                };
                let mut expected = truth;
                let mut frame = FRAME;
                let mut turned = guides.clone();
                for _ in 0..turns {
                    geometry.rotate_clockwise();
                    expected.rotate_clockwise();
                    // (x, y) → (H − y, x) on a frame W × H.
                    let height = f64::from(frame.1);
                    let turn = |p: (f64, f64)| (height - p.1, p.0);
                    for guide in &mut turned {
                        *guide = Guide {
                            axis: guide.axis.turned(),
                            start: turn(guide.start),
                            end: turn(guide.end),
                        };
                    }
                    frame = (frame.1, frame.0);
                }
                if flip {
                    geometry.flip();
                    expected.flip();
                    let width = f64::from(frame.0);
                    for guide in &mut turned {
                        guide.start.0 = width - guide.start.0;
                        guide.end.0 = width - guide.end.0;
                    }
                }
                let found = solve_guides(frame, geometry, None, &turned).expect("solved");
                let case = format!("{turns} turns, flip {flip}");
                let (got, want) = (omega(&found.geometry), omega(&expected));
                assert!(
                    (got.x - want.x).abs() < 1e-5 && (got.y - want.y).abs() < 1e-5,
                    "{case}: ω {got:?}, want {want:?}"
                );
                assert!(
                    (found.geometry.straighten_degrees - expected.straighten_degrees).abs() < 1e-3,
                    "{case}: θ {}",
                    found.geometry.straighten_degrees
                );
                assert!(found.residual_degrees < 1e-3, "{case}");
            }
        }
    }

    #[test]
    fn parallel_verticals_need_no_tilt() {
        // Already parallel on the photo, leaning 3°: a turn makes them
        // plumb, with no keystone.
        let lean = 3f64.to_radians().tan() * 2000.0;
        let guides = [
            Guide {
                axis: GuideAxis::Vertical,
                start: (1000.0, 3000.0),
                end: (1000.0 + lean, 1000.0),
            },
            Guide {
                axis: GuideAxis::Vertical,
                start: (5000.0, 3000.0),
                end: (5000.0 + lean, 1000.0),
            },
        ];
        let found = solve_guides(FRAME, Geometry::default(), None, &guides).expect("solved");
        assert!(found.geometry.perspective_vertical.abs() < 1e-3);
        assert!((found.geometry.straighten_degrees + 3.0).abs() < 1e-3);
        assert!(found.residual_degrees < 1e-3);
    }

    #[test]
    fn degenerate_guides_are_reported() {
        let v = |start: (f64, f64), end: (f64, f64)| Guide {
            axis: GuideAxis::Vertical,
            start,
            end,
        };
        let base = Geometry::default();
        assert_eq!(
            solve_guides(FRAME, base, None, &[]),
            Err(GuideError::NoGuides)
        );
        // 1 % of the 3606 px half-diagonal is 36 px.
        assert_eq!(
            solve_guides(FRAME, base, None, &[v((100.0, 100.0), (100.0, 130.0))]),
            Err(GuideError::TooShort)
        );
        assert!(solve_guides(FRAME, base, None, &[v((100.0, 100.0), (100.0, 140.0))]).is_ok());
        // Two guides along one line.
        assert_eq!(
            solve_guides(
                FRAME,
                base,
                None,
                &[
                    v((1000.0, 500.0), (1100.0, 1500.0)),
                    v((1150.0, 2000.0), (1200.0, 2500.0)),
                ]
            ),
            Err(GuideError::OnOneLine(GuideAxis::Vertical))
        );
        let three = [
            v((1000.0, 500.0), (1000.0, 1500.0)),
            v((2000.0, 500.0), (2000.0, 1500.0)),
            v((3000.0, 500.0), (3000.0, 1500.0)),
        ];
        assert_eq!(
            solve_guides(FRAME, base, None, &three),
            Err(GuideError::TooMany(GuideAxis::Vertical))
        );
        assert_eq!(
            solve_guides(FRAME, base, None, &[v((f64::NAN, 0.0), (0.0, 1000.0))]),
            Err(GuideError::OutsideLens)
        );
    }

    #[test]
    fn guides_that_disagree_or_need_too_much_are_reported() {
        // A horizontal guide 3° off the others: the best fit leaves a
        // visible disagreement.
        let truth = scene(-20.0, 10.0, 0.0, 0.0);
        let mut guides = verticals(truth).to_vec();
        guides.extend(horizontals(truth));
        let wrong = 3f64.to_radians().tan() * 4000.0;
        guides[3] = guide(
            truth,
            GuideAxis::Horizontal,
            (5000.0, 3000.0 - wrong),
            (1000.0, 3000.0),
        );
        let found = solve_guides(FRAME, Geometry::default(), None, &guides).expect("solved");
        assert!(!found.is_consistent(), "{}", found.residual_degrees);
        assert!(found.residual_degrees < 3.0);

        // Verticals that need a 50° tilt stop at the slider's limit.
        let steep = scene(-125.0, 0.0, 0.0, 0.0);
        let found =
            solve_guides(FRAME, Geometry::default(), None, &verticals(steep)).expect("solved");
        assert!(found.clamped);
        assert_eq!(found.geometry.perspective_vertical, -Geometry::MAX_WARP);
        assert!(found.residual_degrees > CONSISTENT_DEGREES);
        assert!(found.geometry.is_valid());
    }
}
