//! Perspective and lens-distortion correction as one inverse map (#121).
//!
//! Every consumer (the Develop view's GPU compositor and its CPU twin, the
//! tile planner, `render-core`'s export, thumbnails and stand-ins) samples
//! the source through [`Warp::to_source`] (the compositor through a WGSL
//! port of it): a map from a point of the *corrected canvas* back to the
//! oriented frame it shows. The canvas has the oriented frame's size; the
//! crop and straighten angle sit on top of it (`develop_pyramid::Framing`).
//!
//! # Model
//!
//! Coordinates are normalised about the frame centre `c` by the half
//! diagonal `s`: `x̂ = (p − c) / s`. With that unit the lens is modelled as a
//! pinhole of focal length `f = s` (a 90° diagonal field of view; the true
//! focal length only changes how strong a slider step is, never the
//! straightness of the result).
//!
//! 1. **Perspective.** Correcting converging lines is a virtual rotation of
//!    the camera about its centre of projection. Points `x̂` of the
//!    lens-corrected image map to the canvas by the homography
//!    `P = T · R(ω)` (in normalised units `K = I`): `R(ω)` is the rotation
//!    by the vector `ω = (ω_x, ω_y, 0)` (Rodrigues' formula), `ω_x` tilting
//!    about the horizontal axis (Vertical) and `ω_y` about the vertical axis
//!    (Horizontal). `T` translates the image of the centre back to the
//!    centre and scales so the local area there is unchanged. The inverse
//!    is `P⁻¹ = R(ω)ᵀ · T⁻¹`. Because `ω` is a vector in the image plane, a
//!    quarter turn or mirror of the frame turns or mirrors `ω` exactly
//!    ([`crate::Geometry::rotate_clockwise`]).
//! 2. **Radial distortion.** The lens-corrected point `n` maps to the
//!    recorded (distorted) point `n · (1 + k₁r² + k₂r⁴ + k₃r⁶)`, `r = |n|`,
//!    about the frame centre: the Brown–Conrady radial polynomial. Manual
//!    Distortion sets `k₁`; the lens's own profile ([`LensDistortion`],
//!    #92) adds its `k₁…k₃` in the same place and scales the result by its
//!    *fill scale* `σ_L`, so the recorded point is
//!    `σ_L · n · (1 + k₁r² + k₂r⁴ + k₃r⁶)`. Past the first radius where
//!    `r·(1 + …)` stops increasing the map folds back onto the image, so
//!    points there are invalid.
//!
//! Both steps are textbook projective geometry (a rotation-induced
//! homography `K R K⁻¹`) and the standard radial polynomial; nothing here
//! is taken from another raw developer.
//!
//! A [`Warp`] carries the whole chain as `out(radial(project(H · p)))`
//! with a 3×3 `H` and a 2D affine `out`, so a map applied before it (output
//! or screen pixels → canvas) folds into `H` and one after it (oriented →
//! stored) folds into `out`.

/// The most a perspective slider tilts the virtual camera.
pub const MAX_TILT_DEGREES: f64 = 40.0;
/// `|k₁|` at Distortion ±100.
pub const MAX_RADIAL_K1: f64 = 0.25;
/// Where an invalid point is sent by [`SourceMap::apply_or_outside`]: far
/// outside any frame, so the compositor draws nothing there.
pub const OUTSIDE: (f64, f64) = (-1.0e9, -1.0e9);
/// Normalised radius beyond which every point is invalid.
const MAX_RADIUS: f64 = 4.0;
/// The most a lens profile may move a point of the frame, as a fraction of
/// its radius; larger values are treated as malformed data.
pub const MAX_LENS_DISPLACEMENT: f64 = 0.2;
/// How far inside the recorded frame (in half-diagonals, at the edge
/// nearest the centre) a lens profile's fill scale keeps the corrected
/// canvas: a hair (0.04 px on a 50 MP frame) for rounding. The canvas is
/// covered by construction, so `develop_pyramid` does not constrain the
/// crop to a profile-only warp; a larger margin would magnify the image
/// visibly past the camera's own JPEG (5e-4 did, by 0.09 %).
const LENS_FILL_MARGIN: f64 = 1e-5;
/// Radii sampled when fitting a lens profile and finding its fill scale.
const LENS_SAMPLES: u32 = 512;

/// A lens's own radial distortion, from the profile the camera recorded
/// (#92): the radial terms `k₁…k₃` of the module's model, about the frame
/// centre in half-diagonals, and the *fill scale* `σ_L`.
///
/// The camera's own corrected JPEG (the ground truth this was validated
/// against, see `docs/technical-direction.md`) scales the corrected image
/// so it just fills the frame: no undefined edges and as much of the
/// recorded image as that allows. `σ_L` does the same: it is the largest
/// scale at which every point of the canvas's edge maps inside the frame
/// (less a small margin), `1 / max f(r)` over the radii of the edge, where
/// `f(r) = 1 + k₁r² + k₂r⁴ + k₃r⁶`. A barrel profile (`f` falling) is bound
/// at the middle of the long edges and scales up, a pincushion one (`f`
/// rising) at the corners and scales down. The canvas keeps the frame's
/// size, so the crop, export size and output pixel grid are unchanged.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LensDistortion {
    radial: [f64; 3],
    scale: f64,
}

impl LensDistortion {
    /// Fits the model to a profile for a `frame` (width, height) in pixels:
    /// `displacement(r)` is the relative radial displacement of the
    /// recorded point (`0.01` = 1 % further out) of the corrected point at
    /// radius `r`, in half-diagonals of `frame`. `k₁…k₃` are the
    /// least-squares fit over `0..=1` (weighted by `√r`, so the area of the
    /// frame counts, not the centre). `None` when the profile corrects
    /// nothing, moves a point by more than [`MAX_LENS_DISPLACEMENT`], or
    /// folds (`r · f(r)` stops increasing) inside the frame.
    pub fn fit(frame: (u32, u32), displacement: impl Fn(f64) -> f64) -> Option<Self> {
        let samples: Vec<(f64, f64)> = (0..=LENS_SAMPLES)
            .map(|step| {
                let r = f64::from(step) / f64::from(LENS_SAMPLES);
                (r, displacement(r))
            })
            .collect();
        if samples
            .iter()
            .any(|(_, g)| !g.is_finite() || g.abs() > MAX_LENS_DISPLACEMENT)
            || samples.iter().all(|(_, g)| g.abs() < 1e-7)
        {
            return None;
        }
        // Normal equations of g(r) ≈ Σ kᵢ r²ⁱ, weighted by √r.
        let mut normal = [0.0_f64; 9];
        let mut right = [0.0_f64; 3];
        for &(r, g) in &samples {
            let weight = r.sqrt();
            let r2 = r * r;
            let basis = [r2, r2 * r2, r2 * r2 * r2];
            for row in 0..3 {
                right[row] += weight * basis[row] * g;
                for column in 0..3 {
                    normal[row * 3 + column] += weight * basis[row] * basis[column];
                }
            }
        }
        let inverse = invert(&normal)?;
        let radial: [f64; 3] =
            std::array::from_fn(|row| (0..3).map(|k| inverse[row * 3 + k] * right[k]).sum());
        Self::new(frame, radial)
    }

    /// The model with radial terms `radial` for a `frame` (width, height)
    /// in pixels, with its fill scale. `None` for non-finite or zero
    /// terms, a displacement over [`MAX_LENS_DISPLACEMENT`] or a fold
    /// inside the frame.
    pub fn new(frame: (u32, u32), radial: [f64; 3]) -> Option<Self> {
        if !radial.iter().all(|k| k.is_finite()) || radial == [0.0; 3] {
            return None;
        }
        let factor = |r: f64| {
            let r2 = r * r;
            1.0 + r2 * (radial[0] + r2 * (radial[1] + r2 * radial[2]))
        };
        let radius = |step: u32| f64::from(step) / f64::from(LENS_SAMPLES);
        if (0..=LENS_SAMPLES).any(|step| (factor(radius(step)) - 1.0).abs() > MAX_LENS_DISPLACEMENT)
            || fold_radius(radial) <= 1.0
        {
            return None;
        }
        let (w, h) = (f64::from(frame.0.max(1)), f64::from(frame.1.max(1)));
        let s = w.hypot(h) * 0.5;
        // The canvas edge's radii run from the nearer edge's middle to
        // the corner.
        let nearest = w.min(h) * 0.5 / s;
        let widest = (0..=LENS_SAMPLES)
            .map(|step| factor(nearest + (1.0 - nearest) * radius(step)))
            .fold(0.0_f64, f64::max);
        let scale = (1.0 - LENS_FILL_MARGIN / nearest) / widest;
        (scale.is_finite() && scale > 0.0).then_some(Self { radial, scale })
    }

    /// [`Self::new`] framed at the scale the camera recorded (Nikon's NEF
    /// correction, #274) instead of the fill scale, so the canvas shows
    /// what the camera's corrected JPEG shows. A recorded scale above the
    /// fill scale would leave the canvas's edge without a source, so the
    /// fill scale caps it; a non-finite or non-positive one is ignored.
    pub fn with_scale(frame: (u32, u32), radial: [f64; 3], scale: f64) -> Option<Self> {
        let mut lens = Self::new(frame, radial)?;
        if scale.is_finite() && scale > 0.0 {
            lens.scale = lens.scale.min(scale);
        }
        Some(lens)
    }

    /// `k₁, k₂, k₃`, in half-diagonals.
    pub const fn radial(&self) -> [f64; 3] {
        self.radial
    }

    /// The fill scale `σ_L`.
    pub const fn scale(&self) -> f64 {
        self.scale
    }

    /// The relative radial displacement (`f(r) − 1`) at radius `r` in
    /// half-diagonals, before the fill scale.
    pub fn displacement(&self, r: f64) -> f64 {
        let [k1, k2, k3] = self.radial;
        let r2 = r * r;
        r2 * (k1 + r2 * (k2 + r2 * k3))
    }
}

/// A projective-then-radial map; see the module documentation.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Warp {
    /// Input point → normalised lens-corrected point (homogeneous),
    /// row-major.
    homography: [f64; 9],
    /// `k₁, k₂, k₃`.
    radial: [f64; 3],
    /// The squared radius past which the radial map folds.
    max_radius2: f64,
    /// Normalised recorded point → output, `[a, b, c, d, e, f]` as
    /// `(a·x + b·y + e, c·x + d·y + f)`.
    out: [f64; 6],
}

/// The tilt of the virtual camera, in radians: `x` about the horizontal axis
/// (Vertical), `y` about the vertical axis (Horizontal).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Tilt {
    pub x: f64,
    pub y: f64,
}

impl Tilt {
    /// The tilt of the Vertical and Horizontal sliders (`−100..=100`).
    /// Vertical below zero widens the top, Horizontal above zero widens the
    /// right side (Lightroom's convention).
    pub fn from_sliders(vertical: f32, horizontal: f32) -> Self {
        let scale = MAX_TILT_DEGREES.to_radians() / 100.0;
        Self {
            x: -f64::from(vertical) * scale,
            y: f64::from(horizontal) * scale,
        }
    }

    /// The slider values of this tilt (unclamped), the inverse of
    /// [`Self::from_sliders`]: for guided perspective, which solves for a
    /// tilt from drawn lines.
    pub fn to_sliders(self) -> (f64, f64) {
        let scale = 100.0 / MAX_TILT_DEGREES.to_radians();
        (-self.x * scale, self.y * scale)
    }

    pub fn is_zero(self) -> bool {
        self.x == 0.0 && self.y == 0.0
    }
}

/// `k₁` of the Distortion slider (`−100..=100`): positive corrects barrel
/// distortion (the corners are drawn from nearer the centre).
pub fn radial_k1(distortion: f32) -> f64 {
    -f64::from(distortion) / 100.0 * MAX_RADIAL_K1
}

impl Warp {
    /// The correction of a `frame` (oriented pixels) by `tilt` and the
    /// radial terms `radial`, as canvas pixels → oriented pixels. `None`
    /// when it is the identity.
    pub fn new(frame: (u32, u32), tilt: Tilt, radial: [f64; 3]) -> Option<Self> {
        Self::corrected(frame, tilt, radial, None)
    }

    /// [`Self::new`] on top of the lens's own distortion `lens` (#92): its
    /// radial terms add to `radial` and its fill scale scales the result
    /// (see [`LensDistortion`]). `None` when the whole is the identity.
    pub fn corrected(
        frame: (u32, u32),
        tilt: Tilt,
        radial: [f64; 3],
        lens: Option<&LensDistortion>,
    ) -> Option<Self> {
        let (radial, scale) = combined_radial(radial, lens);
        if tilt.is_zero() && radial == [0.0; 3] && scale == 1.0 {
            return None;
        }
        if ![tilt.x, tilt.y, scale]
            .iter()
            .chain(&radial)
            .all(|v| v.is_finite())
        {
            return None;
        }
        let (w, h) = (f64::from(frame.0.max(1)), f64::from(frame.1.max(1)));
        let (cx, cy) = (w * 0.5, h * 0.5);
        let s = w.hypot(h) * 0.5;
        // Pixels → normalised.
        let normalise = [1.0 / s, 0.0, -cx / s, 0.0, 1.0 / s, -cy / s, 0.0, 0.0, 1.0];
        let inverse = inverse_perspective(tilt);
        Some(Self {
            homography: multiply(&inverse, &normalise),
            radial,
            max_radius2: fold_radius(radial).powi(2),
            out: [s * scale, 0.0, 0.0, s * scale, cx, cy],
        })
    }

    /// The point of the oriented frame that `point` shows, or `None` where
    /// the correction has no source (behind the virtual camera, or past the
    /// radial fold).
    pub fn to_source(&self, point: (f64, f64)) -> Option<(f64, f64)> {
        let h = &self.homography;
        let x = h[0] * point.0 + h[1] * point.1 + h[2];
        let y = h[3] * point.0 + h[4] * point.1 + h[5];
        let w = h[6] * point.0 + h[7] * point.1 + h[8];
        if w.is_nan() || w <= 0.0 {
            return None;
        }
        let (x, y) = (x / w, y / w);
        let r2 = x * x + y * y;
        if r2.is_nan() || r2 > self.max_radius2 {
            return None;
        }
        let [k1, k2, k3] = self.radial;
        let factor = 1.0 + r2 * (k1 + r2 * (k2 + r2 * k3));
        let (x, y) = (x * factor, y * factor);
        let [a, b, c, d, e, f] = self.out;
        Some((a * x + b * y + e, c * x + d * y + f))
    }

    /// The canvas point that shows `source` (a point of the oriented
    /// frame): the inverse of [`Self::to_source`], or `None` where no
    /// canvas point does (past the radial fold, or behind the virtual
    /// camera). Guided perspective (#129) draws its guides with it.
    pub fn to_canvas(&self, source: (f64, f64)) -> Option<(f64, f64)> {
        let [a, b, c, d, e, f] = self.out;
        let det = a * d - b * c;
        if det == 0.0 || !det.is_finite() {
            return None;
        }
        let (x, y) = (source.0 - e, source.1 - f);
        let recorded = ((d * x - b * y) / det, (a * y - c * x) / det);
        let (x, y) = undistort(self.radial, self.max_radius2, recorded)?;
        let inverse = invert(&self.homography)?;
        let u = inverse[0] * x + inverse[1] * y + inverse[2];
        let v = inverse[3] * x + inverse[4] * y + inverse[5];
        let w = inverse[6] * x + inverse[7] * y + inverse[8];
        // `to_source` needs `H · p` in front of the camera.
        if !w.is_finite() || w <= 0.0 {
            return None;
        }
        Some((u / w, v / w))
    }

    /// `first`, then this warp.
    pub fn after(&self, first: [f64; 6]) -> Self {
        let [a, b, c, d, e, f] = first;
        let first = [a, b, e, c, d, f, 0.0, 0.0, 1.0];
        Self {
            homography: multiply(&self.homography, &first),
            ..*self
        }
    }

    /// Maps this warp's input pixels into `next`'s input pixels, if they
    /// differ only by an affine change of input coordinates.
    pub fn input_affine_to(&self, next: &Self) -> Option<[f64; 6]> {
        if self.radial != next.radial
            || self.max_radius2 != next.max_radius2
            || self.out != next.out
        {
            return None;
        }
        let [a, b, e, c, d, f, g, h, w] = multiply(&invert(&next.homography)?, &self.homography);
        if !w.is_finite() || w <= 0.0 || g.abs() > 1e-12 * w || h.abs() > 1e-12 * w {
            return None;
        }
        let affine = [a / w, b / w, c / w, d / w, e / w, f / w];
        affine.iter().all(|v| v.is_finite()).then_some(affine)
    }

    /// This warp, then `next`.
    pub fn then(&self, next: [f64; 6]) -> Self {
        Self {
            out: compose(self.out, next),
            ..*self
        }
    }

    /// The input → normalised lens-corrected homography, row-major.
    pub const fn homography(&self) -> [f64; 9] {
        self.homography
    }

    /// `k₁, k₂, k₃`.
    pub const fn radial(&self) -> [f64; 3] {
        self.radial
    }

    /// The squared normalised radius past which points are invalid.
    pub const fn max_radius2(&self) -> f64 {
        self.max_radius2
    }

    /// Normalised recorded point → output.
    pub const fn out(&self) -> [f64; 6] {
        self.out
    }
}

/// The radial terms and the scale after them of a manual `radial`
/// correction on top of the lens's own `lens`.
pub(crate) fn combined_radial(radial: [f64; 3], lens: Option<&LensDistortion>) -> ([f64; 3], f64) {
    match lens {
        Some(lens) => (
            std::array::from_fn(|index| radial[index] + lens.radial[index]),
            lens.scale,
        ),
        None => (radial, 1.0),
    }
}

/// `first`, then `next`.
fn compose(first: [f64; 6], next: [f64; 6]) -> [f64; 6] {
    let [a, b, c, d, e, f] = first;
    let [p, q, r, s, t, u] = next;
    [
        p * a + q * c,
        p * b + q * d,
        r * a + s * c,
        r * b + s * d,
        p * e + q * f + t,
        r * e + s * f + u,
    ]
}

fn multiply(a: &[f64; 9], b: &[f64; 9]) -> [f64; 9] {
    std::array::from_fn(|index| {
        let (row, column) = (index / 3, index % 3);
        (0..3).map(|k| a[row * 3 + k] * b[k * 3 + column]).sum()
    })
}

/// The inverse of a 3×3 matrix, `None` when it is singular.
fn invert(m: &[f64; 9]) -> Option<[f64; 9]> {
    let cofactor = |r0: usize, r1: usize, c0: usize, c1: usize| {
        m[r0 * 3 + c0] * m[r1 * 3 + c1] - m[r0 * 3 + c1] * m[r1 * 3 + c0]
    };
    let adjugate = [
        cofactor(1, 2, 1, 2),
        -cofactor(0, 2, 1, 2),
        cofactor(0, 1, 1, 2),
        -cofactor(1, 2, 0, 2),
        cofactor(0, 2, 0, 2),
        -cofactor(0, 1, 0, 2),
        cofactor(1, 2, 0, 1),
        -cofactor(0, 2, 0, 1),
        cofactor(0, 1, 0, 1),
    ];
    let det = m[0] * adjugate[0] + m[1] * adjugate[3] + m[2] * adjugate[6];
    if det == 0.0 || !det.is_finite() {
        return None;
    }
    Some(adjugate.map(|value| value / det))
}

/// The lens-corrected normalised point whose radial map
/// `n · (1 + k₁r² + k₂r⁴ + k₃r⁶)` is the recorded point `recorded`, within
/// the squared fold radius `max_radius2`; `None` past the fold.
pub(crate) fn undistort(
    radial: [f64; 3],
    max_radius2: f64,
    recorded: (f64, f64),
) -> Option<(f64, f64)> {
    let target = recorded.0.hypot(recorded.1);
    if !target.is_finite() {
        return None;
    }
    if radial == [0.0; 3] || target == 0.0 {
        return (target * target <= max_radius2).then_some(recorded);
    }
    let [k1, k2, k3] = radial;
    let image = |r: f64| {
        let r2 = r * r;
        r * (1.0 + r2 * (k1 + r2 * (k2 + r2 * k3)))
    };
    // Increasing on [0, fold]: bisect.
    let fold = max_radius2.sqrt();
    if image(fold) < target {
        return None;
    }
    let (mut lo, mut hi) = (0.0, fold);
    for _ in 0..64 {
        let mid = (lo + hi) * 0.5;
        if image(mid) < target {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    let scale = (lo + hi) * 0.5 / target;
    Some((recorded.0 * scale, recorded.1 * scale))
}

/// The rotation by the vector `(x, y, 0)` (Rodrigues' formula).
pub(crate) fn rotation(tilt: Tilt) -> [f64; 9] {
    let angle = tilt.x.hypot(tilt.y);
    if angle == 0.0 {
        return [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0];
    }
    let (ax, ay) = (tilt.x / angle, tilt.y / angle);
    let (sin, cos) = angle.sin_cos();
    let v = 1.0 - cos;
    // Axis (ax, ay, 0): R = cos·I + sin·[a]× + (1 − cos)·a·aᵀ.
    [
        cos + v * ax * ax,
        v * ax * ay,
        sin * ay,
        v * ax * ay,
        cos + v * ay * ay,
        -sin * ax,
        -sin * ay,
        sin * ax,
        cos,
    ]
}

/// `P⁻¹ = R(ω)ᵀ · T⁻¹`: normalised canvas → normalised lens-corrected
/// (homogeneous).
fn inverse_perspective(tilt: Tilt) -> [f64; 9] {
    let r = rotation(tilt);
    // The image of the centre, m = project(R · e₃).
    let (m1, m2) = (r[2] / r[8], r[5] / r[8]);
    // The Jacobian of project(R · (x, y, 1)) at the centre.
    let j = [
        (r[0] - m1 * r[6]) / r[8],
        (r[1] - m1 * r[7]) / r[8],
        (r[3] - m2 * r[6]) / r[8],
        (r[4] - m2 * r[7]) / r[8],
    ];
    let sigma = 1.0 / (j[0] * j[3] - j[1] * j[2]).abs().sqrt();
    let t_inverse = [1.0 / sigma, 0.0, m1, 0.0, 1.0 / sigma, m2, 0.0, 0.0, 1.0];
    let transpose = [r[0], r[3], r[6], r[1], r[4], r[7], r[2], r[5], r[8]];
    multiply(&transpose, &t_inverse)
}

/// The first radius at which `r · (1 + k₁r² + k₂r⁴ + k₃r⁶)` stops
/// increasing, capped at [`MAX_RADIUS`].
pub(crate) fn fold_radius([k1, k2, k3]: [f64; 3]) -> f64 {
    let slope = |r: f64| {
        let r2 = r * r;
        1.0 + r2 * (3.0 * k1 + r2 * (5.0 * k2 + r2 * 7.0 * k3))
    };
    const STEPS: u32 = 4000;
    let mut previous = 0.0;
    for step in 1..=STEPS {
        let r = MAX_RADIUS * f64::from(step) / f64::from(STEPS);
        if slope(r) <= 0.0 {
            let (mut lo, mut hi) = (previous, r);
            for _ in 0..60 {
                let mid = (lo + hi) * 0.5;
                if slope(mid) > 0.0 {
                    lo = mid;
                } else {
                    hi = mid;
                }
            }
            return lo;
        }
        previous = r;
    }
    MAX_RADIUS
}

/// A map from one image's pixels to another's: affine, or through a
/// [`Warp`]. The Develop view and renders sample through it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SourceMap {
    /// `(a·x + b·y + e, c·x + d·y + f)` for `[a, b, c, d, e, f]`.
    Affine([f64; 6]),
    Warp(Warp),
}

impl From<[f64; 6]> for SourceMap {
    fn from(affine: [f64; 6]) -> Self {
        Self::Affine(affine)
    }
}

impl SourceMap {
    pub const IDENTITY: Self = Self::Affine([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);

    /// The mapped point, or `None` where a warp has no source.
    pub fn apply(&self, point: (f64, f64)) -> Option<(f64, f64)> {
        match self {
            Self::Affine([a, b, c, d, e, f]) => {
                Some((a * point.0 + b * point.1 + e, c * point.0 + d * point.1 + f))
            }
            Self::Warp(warp) => warp.to_source(point),
        }
    }

    /// [`Self::apply`], with invalid points sent to [`OUTSIDE`].
    pub fn apply_or_outside(&self, point: (f64, f64)) -> (f64, f64) {
        self.apply(point).unwrap_or(OUTSIDE)
    }

    /// The affine map, unless it warps.
    pub const fn affine(&self) -> Option<[f64; 6]> {
        match self {
            Self::Affine(affine) => Some(*affine),
            Self::Warp(_) => None,
        }
    }

    pub const fn is_warped(&self) -> bool {
        matches!(self, Self::Warp(_))
    }

    /// `first`, then this map.
    pub fn after(&self, first: [f64; 6]) -> Self {
        match self {
            Self::Affine(affine) => Self::Affine(compose(first, *affine)),
            Self::Warp(warp) => Self::Warp(warp.after(first)),
        }
    }

    /// This map, then `next`.
    pub fn then(&self, next: [f64; 6]) -> Self {
        match self {
            Self::Affine(affine) => Self::Affine(compose(*affine, next)),
            Self::Warp(warp) => Self::Warp(warp.then(next)),
        }
    }

    /// The local scale at `point`, `√|det J|`: output pixels per input
    /// pixel (by central differences for a warp; `0` where invalid).
    pub fn scale_at(&self, point: (f64, f64)) -> f64 {
        match self {
            Self::Affine([a, b, c, d, ..]) => (a * d - b * c).abs().sqrt(),
            Self::Warp(warp) => {
                const H: f64 = 0.5;
                let at = |dx: f64, dy: f64| warp.to_source((point.0 + dx, point.1 + dy));
                match (at(H, 0.0), at(-H, 0.0), at(0.0, H), at(0.0, -H)) {
                    (Some(x1), Some(x0), Some(y1), Some(y0)) => {
                        let (a, c) = ((x1.0 - x0.0) / (2.0 * H), (x1.1 - x0.1) / (2.0 * H));
                        let (b, d) = ((y1.0 - y0.0) / (2.0 * H), (y1.1 - y0.1) / (2.0 * H));
                        (a * d - b * c).abs().sqrt()
                    }
                    _ => 0.0,
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: (u32, u32) = (6000, 4000);

    fn close(a: (f64, f64), b: (f64, f64), tolerance: f64) -> bool {
        (a.0 - b.0).abs() <= tolerance && (a.1 - b.1).abs() <= tolerance
    }

    fn sliders(vertical: f32, horizontal: f32, distortion: f32) -> Option<Warp> {
        Warp::new(
            FRAME,
            Tilt::from_sliders(vertical, horizontal),
            [radial_k1(distortion), 0.0, 0.0],
        )
    }

    fn distance(a: (f64, f64), b: (f64, f64)) -> f64 {
        (a.0 - b.0).hypot(a.1 - b.1)
    }

    /// Inverts [`Warp::to_source`] by Newton's method (the forward
    /// correction), for round trips.
    fn forward(warp: &Warp, source: (f64, f64)) -> (f64, f64) {
        let mut point = source;
        for _ in 0..50 {
            let at = warp.to_source(point).expect("valid");
            let (ex, ey) = (at.0 - source.0, at.1 - source.1);
            let h = 1e-3;
            let dx = warp.to_source((point.0 + h, point.1)).expect("valid");
            let dy = warp.to_source((point.0, point.1 + h)).expect("valid");
            let (a, c) = ((dx.0 - at.0) / h, (dx.1 - at.1) / h);
            let (b, d) = ((dy.0 - at.0) / h, (dy.1 - at.1) / h);
            let det = a * d - b * c;
            point.0 -= (d * ex - b * ey) / det;
            point.1 -= (a * ey - c * ex) / det;
        }
        point
    }

    #[test]
    fn neutral_settings_are_no_warp() {
        assert!(Warp::new(FRAME, Tilt::default(), [0.0; 3]).is_none());
        assert!(sliders(0.0, 0.0, 0.0).is_none());
        assert!(
            Warp::new(
                FRAME,
                Tilt {
                    x: f64::NAN,
                    y: 0.0
                },
                [0.0; 3]
            )
            .is_none()
        );
    }

    #[test]
    fn the_same_warp_recovers_the_change_in_input_coordinates() {
        let warp = sliders(45.0, -25.0, 55.0).expect("warp");
        let moved = warp.after([0.75, 0.0, 0.0, 0.75, 50.0, -30.0]);
        let transform = moved.input_affine_to(&warp).expect("same warp");
        assert!(
            transform
                .iter()
                .zip([0.75, 0.0, 0.0, 0.75, 50.0, -30.0])
                .all(|(a, b)| (a - b).abs() < 1e-8)
        );
        let changed = sliders(45.0, -25.0, 60.0).expect("other warp");
        assert!(moved.input_affine_to(&changed).is_none());
    }

    #[test]
    fn the_centre_is_fixed_with_unit_area() {
        for (v, h, d) in [
            (-60.0, 0.0, 0.0),
            (35.0, -80.0, 0.0),
            (0.0, 0.0, 70.0),
            (100.0, 100.0, -100.0),
        ] {
            let warp = sliders(v, h, d).expect("warp");
            let map = SourceMap::Warp(warp);
            assert!(close(
                map.apply((3000.0, 2000.0)).unwrap(),
                (3000.0, 2000.0),
                1e-9
            ));
            assert!(
                (map.scale_at((3000.0, 2000.0)) - 1.0).abs() < 1e-6,
                "{v} {h} {d}"
            );
        }
    }

    #[test]
    fn a_pure_tilt_is_the_textbook_rotation_homography() {
        // Vertical alone: rotation about the x axis by φ. In normalised
        // units (f = 1) a canvas point maps through Rᵀ·T⁻¹ with
        // m = (0, −tan φ) and σ = cos^{3/2} φ.
        let tilt = Tilt { x: 0.3, y: 0.0 };
        let warp = Warp::new(FRAME, tilt, [0.0; 3]).expect("warp");
        let (sin, cos) = 0.3_f64.sin_cos();
        let sigma = cos.powf(1.5);
        let s = 3_605.551_275_463_989_5;
        for canvas in [(0.0, 0.0), (6000.0, 0.0), (1234.5, 3456.7)] {
            let (x, y) = ((canvas.0 - 3000.0) / s, (canvas.1 - 2000.0) / s);
            // T⁻¹: (x/σ, y/σ + tan φ, 1); Rᵀ for R = Rx(φ) =
            // [[1,0,0],[0,cos,-sin],[0,sin,cos]].
            let t = (x / sigma, y / sigma - sin / cos, 1.0);
            let u = (t.0, cos * t.1 + sin * t.2, -sin * t.1 + cos * t.2);
            let expected = (u.0 / u.2 * s + 3000.0, u.1 / u.2 * s + 2000.0);
            assert!(close(warp.to_source(canvas).unwrap(), expected, 1e-6));
        }
    }

    #[test]
    fn slider_directions_follow_lightroom() {
        let corners = |warp: &Warp| {
            [(0.0, 0.0), (6000.0, 0.0), (6000.0, 4000.0), (0.0, 4000.0)]
                .map(|corner| warp.to_source(corner).expect("valid"))
        };
        // Vertical −: the top widens, so the canvas's top edge shows a
        // shorter stretch of the source than its bottom edge.
        let [tl, tr, br, bl] = corners(&sliders(-50.0, 0.0, 0.0).unwrap());
        assert!(distance(tl, tr) < distance(bl, br));
        let [tl, tr, br, bl] = corners(&sliders(50.0, 0.0, 0.0).unwrap());
        assert!(distance(tl, tr) > distance(bl, br));
        // Horizontal +: the right side widens.
        let [tl, tr, br, bl] = corners(&sliders(0.0, 50.0, 0.0).unwrap());
        assert!(distance(tr, br) < distance(tl, bl));
        // Distortion +: corrects barrel, drawing the corners from nearer the
        // centre; − (pincushion) from further out.
        let barrel = sliders(0.0, 0.0, 50.0)
            .unwrap()
            .to_source((0.0, 0.0))
            .unwrap();
        assert!(barrel.0 > 0.0 && barrel.1 > 0.0);
        let pincushion = sliders(0.0, 0.0, -50.0)
            .unwrap()
            .to_source((0.0, 0.0))
            .unwrap();
        assert!(pincushion.0 < 0.0 && pincushion.1 < 0.0);
        // Radial: points on a diagonal stay on it.
        let point = sliders(0.0, 0.0, 80.0)
            .unwrap()
            .to_source((600.0, 400.0))
            .unwrap();
        assert!(((point.1 - 2000.0) / (point.0 - 3000.0) - 2.0 / 3.0).abs() < 1e-12);
    }

    #[test]
    fn known_radial_values() {
        let warp = sliders(0.0, 0.0, -100.0).expect("warp");
        // k₁ = 0.25: a point at normalised radius ½ maps to ½·(1 + 0.25/4).
        let s = 3_605.551_275_463_989_5;
        let canvas = (3000.0 + 0.5 * s, 2000.0);
        let source = warp.to_source(canvas).unwrap();
        assert!((source.0 - (3000.0 + 0.5 * 1.0625 * s)).abs() < 1e-9);
        assert!((source.1 - 2000.0).abs() < 1e-9);
    }

    #[test]
    fn the_inverse_round_trips() {
        for (v, h, d) in [
            (-70.0, 20.0, 0.0),
            (40.0, 40.0, 60.0),
            (0.0, -90.0, -40.0),
            (100.0, 0.0, 100.0),
        ] {
            let warp = sliders(v, h, d).expect("warp");
            for source in [
                (3000.0, 2000.0),
                (1500.0, 900.0),
                (4800.0, 3100.0),
                (2200.0, 3600.0),
            ] {
                let canvas = forward(&warp, source);
                let back = warp.to_source(canvas).expect("valid");
                assert!(
                    close(back, source, 1e-6),
                    "{v} {h} {d}: {source:?} → {back:?}"
                );
            }
        }
    }

    #[test]
    fn invalid_points_have_no_source() {
        // Barrel correction folds past r = 1/√(3·0.25).
        let warp = sliders(0.0, 0.0, 100.0).expect("warp");
        assert!((warp.max_radius2() - 4.0 / 3.0).abs() < 1e-9);
        let s = 3_605.551_275_463_989_5;
        assert!(warp.to_source((3000.0 + 1.1 * s, 2000.0)).is_some());
        assert!(warp.to_source((3000.0 + 1.2 * s, 2000.0)).is_none());
        // A strong tilt puts the horizon in view: beyond it, nothing.
        let tilt = sliders(-100.0, 0.0, 0.0).expect("warp");
        let beyond = [(3000.0, -20_000.0), (3000.0, 24_000.0)]
            .into_iter()
            .find(|&point| tilt.to_source(point).is_none())
            .expect("a horizon");
        assert_eq!(SourceMap::Warp(tilt).apply_or_outside(beyond), OUTSIDE);
    }

    #[test]
    fn affine_maps_fold_in_on_both_sides() {
        let warp = sliders(-30.0, 25.0, 40.0).expect("warp");
        let before = [0.5, 0.1, -0.2, 0.75, 100.0, -30.0];
        let after = [0.0, 1.0, -1.0, 0.0, 4000.0, 0.0];
        let map = SourceMap::Warp(warp).after(before).then(after);
        let apply = |m: [f64; 6], p: (f64, f64)| {
            (
                m[0] * p.0 + m[1] * p.1 + m[4],
                m[2] * p.0 + m[3] * p.1 + m[5],
            )
        };
        for point in [(10.0, 20.0), (3000.0, 1500.0)] {
            let expected = apply(after, warp.to_source(apply(before, point)).unwrap());
            assert!(close(map.apply(point).unwrap(), expected, 1e-6));
        }
        let affine = SourceMap::Affine(before).then(after);
        assert_eq!(
            affine.apply((1.0, 2.0)),
            Some(apply(after, apply(before, (1.0, 2.0))))
        );
        assert!(affine.affine().is_some() && map.affine().is_none());
    }

    /// Turning the frame a quarter turn and the sliders with it
    /// (`Geometry::rotate_clockwise`: `(v, h) → (h, −v)`) turns the warp
    /// exactly; mirroring negates Horizontal.
    #[test]
    fn quarter_turns_and_mirrors_are_equivariant() {
        let (w, h) = (6000.0, 4000.0);
        let (v0, h0, d0) = (-35.0_f32, 22.0_f32, 30.0_f32);
        let warp = sliders(v0, h0, d0).expect("warp");
        let turned = Warp::new(
            (4000, 6000),
            Tilt::from_sliders(h0, -v0),
            [radial_k1(d0), 0.0, 0.0],
        )
        .expect("warp");
        let mirrored = sliders(v0, -h0, d0).expect("warp");
        // A clockwise turn moves (x, y) to (H − y, x); a mirror to (W − x, y).
        let turn = |p: (f64, f64)| (h - p.1, p.0);
        let mirror = |p: (f64, f64)| (w - p.0, p.1);
        for point in [
            (100.0, 200.0),
            (5000.0, 3900.0),
            (3000.0, 2000.0),
            (4500.0, 300.0),
        ] {
            let source = warp.to_source(point).unwrap();
            assert!(close(
                turned.to_source(turn(point)).unwrap(),
                turn(source),
                1e-6
            ));
            assert!(close(
                mirrored.to_source(mirror(point)).unwrap(),
                mirror(source),
                1e-6
            ));
        }
    }

    #[test]
    fn to_canvas_inverts_to_source() {
        for (v, h, d) in [
            (-70.0, 20.0, 0.0),
            (40.0, 40.0, 60.0),
            (0.0, -90.0, -40.0),
            (0.0, 0.0, 100.0),
        ] {
            let warp = sliders(v, h, d).expect("warp");
            for canvas in [
                (3000.0, 2000.0),
                (100.0, 150.0),
                (5900.0, 3900.0),
                (2200.0, 3600.0),
            ] {
                let Some(source) = warp.to_source(canvas) else {
                    continue;
                };
                let back = warp.to_canvas(source).expect("a canvas point");
                assert!(
                    close(back, canvas, 1e-6),
                    "{v} {h} {d}: {canvas:?} → {back:?}"
                );
            }
        }
        // Past the fold of a barrel correction, nothing shows a point.
        let barrel = sliders(0.0, 0.0, 100.0).expect("warp");
        let s = 3_605.551_275_463_989_5;
        assert_eq!(barrel.to_canvas((3000.0 + 3.0 * s, 2000.0)), None);
        // Folded maps carry over.
        let after = warp_after_then();
        let source = after.to_source((10.0, 20.0)).unwrap();
        assert!(close(after.to_canvas(source).unwrap(), (10.0, 20.0), 1e-6));
    }

    fn warp_after_then() -> Warp {
        sliders(-30.0, 25.0, 40.0)
            .expect("warp")
            .after([0.5, 0.1, -0.2, 0.75, 100.0, -30.0])
            .then([0.0, 1.0, -1.0, 0.0, 4000.0, 0.0])
    }

    #[test]
    fn tilt_sliders_round_trip() {
        let tilt = Tilt::from_sliders(-37.0, 12.5);
        let (v, h) = tilt.to_sliders();
        assert!((v + 37.0).abs() < 1e-9 && (h - 12.5).abs() < 1e-9);
    }

    /// Every point of the canvas edge of `frame`, sampled.
    fn canvas_edge(frame: (u32, u32)) -> Vec<(f64, f64)> {
        let (w, h) = (f64::from(frame.0), f64::from(frame.1));
        let mut points = Vec::new();
        for step in 0..=400 {
            let t = f64::from(step) / 400.0;
            points.extend([(t * w, 0.0), (t * w, h), (0.0, t * h), (w, t * h)]);
        }
        points
    }

    #[test]
    fn a_lens_profile_fit_recovers_its_polynomial() {
        let radial = [-0.0388, -0.0006, 0.0064];
        let lens = LensDistortion::fit(FRAME, |r| {
            let r2 = r * r;
            r2 * (radial[0] + r2 * (radial[1] + r2 * radial[2]))
        })
        .expect("a profile");
        for (got, want) in lens.radial().iter().zip(radial) {
            assert!((got - want).abs() < 1e-9, "{:?}", lens.radial());
        }
        assert!((lens.displacement(1.0) - radial.iter().sum::<f64>()).abs() < 1e-9);
    }

    #[test]
    fn flat_huge_or_folding_profiles_are_not_lens_corrections() {
        assert_eq!(LensDistortion::fit(FRAME, |_| 0.0), None);
        assert_eq!(LensDistortion::fit(FRAME, |r| 0.3 * r * r), None);
        assert_eq!(LensDistortion::fit(FRAME, |_| f64::NAN), None);
        assert_eq!(LensDistortion::new(FRAME, [0.0; 3]), None);
        assert_eq!(LensDistortion::new(FRAME, [f64::INFINITY, 0.0, 0.0]), None);
        // Within the displacement limit, but r·f(r) turns back before the
        // corner.
        assert_eq!(LensDistortion::new(FRAME, [0.0, 0.0, -0.19]), None);
        assert!(LensDistortion::new(FRAME, [0.0, 0.0, -0.1]).is_some());
    }

    /// The fill scale keeps the whole canvas inside the frame, just: the
    /// canvas edge maps inside (by about the margin), and touches the
    /// frame within a tenth of a pixel where it binds.
    #[test]
    fn the_fill_scale_fills_the_frame_without_undefined_edges() {
        for (frame, radial, expect_up) in [
            ((6000, 4000), [0.0106, 0.002, -0.0029], false),
            ((8256, 6192), [-0.0388, -0.0006, 0.0064], true),
            ((4000, 6000), [-0.0388, -0.0006, 0.0064], true),
            ((4000, 4000), [0.02, 0.0, 0.0], false),
        ] {
            let lens = LensDistortion::new(frame, radial).expect("a profile");
            assert_eq!(lens.scale() > 1.0, expect_up, "{frame:?} {radial:?}");
            let warp =
                Warp::corrected(frame, Tilt::default(), [0.0; 3], Some(&lens)).expect("a warp");
            let (w, h) = (f64::from(frame.0), f64::from(frame.1));
            let s = w.hypot(h) * 0.5;
            let mut closest = f64::INFINITY;
            for point in canvas_edge(frame) {
                let (x, y) = warp.to_source(point).expect("a source");
                let inside = x.min(y).min(w - x).min(h - y);
                assert!(
                    inside >= 0.5 * LENS_FILL_MARGIN * s,
                    "{frame:?} {point:?} → {x}, {y}"
                );
                closest = closest.min(inside);
            }
            // Within 0.1 px of the frame where it binds.
            assert!(closest < 0.1, "{frame:?}: {closest}");
            // The centre stays put.
            let centre = warp.to_source((w * 0.5, h * 0.5)).expect("centre");
            assert!(close(centre, (w * 0.5, h * 0.5), 1e-9));
        }
    }

    /// A recorded scale replaces the fill scale while the canvas stays
    /// covered, and is capped at the fill scale where it would not.
    #[test]
    fn a_recorded_scale_frames_tighter_but_never_past_the_frame() {
        let radial = [-0.044, 0.0041, 0.0249];
        let fill = LensDistortion::new(FRAME, radial).expect("a profile");
        let tighter = LensDistortion::with_scale(FRAME, radial, 1.005).expect("a profile");
        assert_eq!(tighter.radial(), fill.radial());
        assert_eq!(tighter.scale(), 1.005);
        assert!(tighter.scale() < fill.scale());
        let wider = LensDistortion::with_scale(FRAME, radial, 1.2).expect("a profile");
        assert_eq!(wider.scale(), fill.scale());
        for bad in [f64::NAN, 0.0, -1.0] {
            assert_eq!(LensDistortion::with_scale(FRAME, radial, bad), Some(fill));
        }
        assert_eq!(LensDistortion::with_scale(FRAME, [0.0; 3], 1.0), None);
    }

    /// The manual Distortion slider adds to the profile, and the profile
    /// warp inverts like any other (the spots and guides overlays draw
    /// through `to_canvas`).
    #[test]
    fn manual_distortion_adds_to_the_profile_and_inverts() {
        let lens = LensDistortion::new(FRAME, [-0.0388, -0.0006, 0.0064]).expect("lens");
        let tilt = Tilt::from_sliders(-20.0, 5.0);
        let warp =
            Warp::corrected(FRAME, tilt, [radial_k1(30.0), 0.0, 0.0], Some(&lens)).expect("warp");
        let radial = warp.radial();
        assert!((radial[0] - (radial_k1(30.0) - 0.0388)).abs() < 1e-12);
        assert_eq!(&radial[1..], &[-0.0006, 0.0064]);
        assert!((warp.out()[0] / 3_605.551_275_463_989_5 - lens.scale()).abs() < 1e-12);
        for canvas in [(10.0, 20.0), (3000.0, 2000.0), (5900.0, 3950.0)] {
            let source = warp.to_source(canvas).expect("source");
            let back = warp.to_canvas(source).expect("canvas");
            assert!(close(back, canvas, 1e-6), "{canvas:?} → {back:?}");
        }
        assert_eq!(
            Warp::corrected(FRAME, Tilt::default(), [0.0; 3], None),
            None,
            "no profile and no sliders is no warp"
        );
    }
}
