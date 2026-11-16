//! 2D affine maps between the Develop view's coordinate spaces, and the
//! bounds of [`SourceMap`]s, which may warp (#121).

use image_domain::SourceMap;

use crate::rect::RectF;

/// `(x, y) ↦ (a·x + b·y + e, c·x + d·y + f)`, stored as `[a, b, c, d, e, f]`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Affine(pub [f64; 6]);

impl Affine {
    pub const IDENTITY: Self = Self([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);

    pub const fn translation(x: f64, y: f64) -> Self {
        Self([1.0, 0.0, 0.0, 1.0, x, y])
    }

    pub const fn scale(s: f64) -> Self {
        Self([s, 0.0, 0.0, s, 0.0, 0.0])
    }

    /// A rotation by `radians` about the origin, clockwise on a y-down
    /// screen for positive angles.
    pub fn rotation(radians: f64) -> Self {
        let (sin, cos) = radians.sin_cos();
        Self([cos, -sin, sin, cos, 0.0, 0.0])
    }

    pub const fn coefficients(self) -> [f64; 6] {
        self.0
    }

    pub fn apply(self, point: (f64, f64)) -> (f64, f64) {
        let [a, b, c, d, e, f] = self.0;
        (a * point.0 + b * point.1 + e, c * point.0 + d * point.1 + f)
    }

    /// `self` first, then `next`.
    pub fn then(self, next: Self) -> Self {
        let [a, b, c, d, e, f] = self.0;
        let [p, q, r, s, t, u] = next.0;
        Self([
            p * a + q * c,
            p * b + q * d,
            r * a + s * c,
            r * b + s * d,
            p * e + q * f + t,
            r * e + s * f + u,
        ])
    }

    /// The inverse map, or `None` when it is singular.
    pub fn inverse(self) -> Option<Self> {
        let [a, b, c, d, e, f] = self.0;
        let det = a * d - b * c;
        if det.abs() < 1e-300 || !det.is_finite() {
            return None;
        }
        let (ia, ib, ic, id) = (d / det, -b / det, -c / det, a / det);
        Some(Self([
            ia,
            ib,
            ic,
            id,
            -(ia * e + ib * f),
            -(ic * e + id * f),
        ]))
    }

    /// The four corners of `rect` mapped, in order top-left, top-right,
    /// bottom-right, bottom-left.
    pub fn map_corners(self, rect: RectF) -> [(f64, f64); 4] {
        [
            self.apply((rect.x0, rect.y0)),
            self.apply((rect.x1, rect.y0)),
            self.apply((rect.x1, rect.y1)),
            self.apply((rect.x0, rect.y1)),
        ]
    }

    /// The bounding box of `rect` mapped.
    pub fn map_rect_bounds(self, rect: RectF) -> RectF {
        let corners = self.map_corners(rect);
        let mut bounds = RectF::new(f64::MAX, f64::MAX, f64::MIN, f64::MIN);
        for (x, y) in corners {
            bounds.x0 = bounds.x0.min(x);
            bounds.y0 = bounds.y0.min(y);
            bounds.x1 = bounds.x1.max(x);
            bounds.y1 = bounds.y1.max(y);
        }
        bounds
    }

    /// Whether the map keeps rectangles axis-aligned (no rotation other
    /// than quarter turns), so [`Self::map_rect_bounds`] is exact.
    pub fn is_axis_aligned(self) -> bool {
        let [a, b, c, d, ..] = self.0;
        const EPSILON: f64 = 1e-12;
        (b.abs() < EPSILON && c.abs() < EPSILON) || (a.abs() < EPSILON && d.abs() < EPSILON)
    }
}

impl From<Affine> for SourceMap {
    fn from(affine: Affine) -> Self {
        Self::Affine(affine.0)
    }
}

/// Samples per edge when bounding a warped rectangle.
const BOUND_SAMPLES: u32 = 256;

/// The bounding box of `rect` mapped through `map`, for a `rect` whose
/// every point has a source (a framing's output). A warp maps the boundary
/// to the boundary, so the box of the sampled outline, padded by the sag a
/// curved edge can have between samples, bounds the image. Empty when no
/// point has a source.
pub fn map_bounds(map: &SourceMap, rect: RectF) -> RectF {
    if let Some(affine) = map.affine() {
        return Affine(affine).map_rect_bounds(rect);
    }
    let corners = [
        (rect.x0, rect.y0),
        (rect.x1, rect.y0),
        (rect.x1, rect.y1),
        (rect.x0, rect.y1),
    ];
    let mut bounds = RectF::new(f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    let mut previous: Option<(f64, f64)> = None;
    let mut longest = 0.0_f64;
    for edge in 0..4 {
        let (a, b) = (corners[edge], corners[(edge + 1) % 4]);
        for step in 0..BOUND_SAMPLES {
            let t = f64::from(step) / f64::from(BOUND_SAMPLES);
            let point = (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t);
            let Some((x, y)) = map.apply(point) else {
                previous = None;
                continue;
            };
            if let Some((px, py)) = previous {
                longest = longest.max((x - px).hypot(y - py));
            }
            previous = Some((x, y));
            bounds.x0 = bounds.x0.min(x);
            bounds.y0 = bounds.y0.min(y);
            bounds.x1 = bounds.x1.max(x);
            bounds.y1 = bounds.y1.max(y);
        }
    }
    if bounds.x0 > bounds.x1 {
        return RectF::new(0.0, 0.0, 0.0, 0.0);
    }
    bounds.expand(longest * 0.125 + 1.0)
}

/// Whether the convex quadrilateral `quad` (corners in order) and the
/// axis-aligned `rect` overlap, by the separating axis theorem.
pub fn quad_intersects_rect(quad: &[(f64, f64); 4], rect: RectF) -> bool {
    let rect_corners = [
        (rect.x0, rect.y0),
        (rect.x1, rect.y0),
        (rect.x1, rect.y1),
        (rect.x0, rect.y1),
    ];
    let mut axes = vec![(1.0, 0.0), (0.0, 1.0)];
    for i in 0..4 {
        let (x0, y0) = quad[i];
        let (x1, y1) = quad[(i + 1) % 4];
        axes.push((y0 - y1, x1 - x0));
    }
    axes.into_iter().all(|(ax, ay)| {
        let project = |points: &[(f64, f64)]| {
            points
                .iter()
                .map(|(x, y)| x * ax + y * ay)
                .fold((f64::MAX, f64::MIN), |(lo, hi), v| (lo.min(v), hi.max(v)))
        };
        let (q0, q1) = project(quad);
        let (r0, r1) = project(&rect_corners);
        q0 < r1 && r0 < q1
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: (f64, f64), b: (f64, f64)) -> bool {
        (a.0 - b.0).abs() < 1e-9 && (a.1 - b.1).abs() < 1e-9
    }

    #[test]
    fn composition_inverse_and_rotation_direction() {
        let rotate = Affine::rotation(std::f64::consts::FRAC_PI_2);
        assert!(close(rotate.apply((1.0, 0.0)), (0.0, 1.0)), "clockwise");
        let map = Affine::translation(3.0, -2.0)
            .then(rotate)
            .then(Affine::scale(2.5));
        let point = (7.25, -1.5);
        let expected = Affine::scale(2.5).apply(rotate.apply((10.25, -3.5)));
        assert!(close(map.apply(point), expected));
        let back = map.inverse().expect("invertible").apply(map.apply(point));
        assert!(close(back, point));
        assert!(Affine::scale(0.0).inverse().is_none());
        assert!(rotate.is_axis_aligned());
        assert!(!Affine::rotation(0.1).is_axis_aligned());
    }

    #[test]
    fn warped_bounds_contain_every_mapped_point() {
        let warp = image_domain::Warp::new(
            (600, 400),
            image_domain::Tilt::from_sliders(-60.0, 25.0),
            [image_domain::radial_k1(-40.0), 0.0, 0.0],
        )
        .expect("warp");
        let map = SourceMap::Warp(warp);
        let rect = RectF::new(150.0, 100.0, 450.0, 300.0);
        let bounds = map_bounds(&map, rect);
        for y in 0..=40 {
            for x in 0..=60 {
                let point = (150.0 + f64::from(x) * 5.0, 100.0 + f64::from(y) * 5.0);
                let (sx, sy) = map.apply(point).expect("valid");
                assert!(bounds.x0 <= sx && sx <= bounds.x1 && bounds.y0 <= sy && sy <= bounds.y1);
            }
        }
        // Not much looser than the sampled image.
        assert!(bounds.width() < 600.0 && bounds.height() < 400.0);
        let affine = Affine::translation(3.0, 4.0);
        assert_eq!(
            map_bounds(&affine.into(), rect),
            affine.map_rect_bounds(rect)
        );
    }

    #[test]
    fn separating_axes_find_overlap_and_gaps() {
        let diamond = [(5.0, 0.0), (10.0, 5.0), (5.0, 10.0), (0.0, 5.0)];
        assert!(quad_intersects_rect(
            &diamond,
            RectF::new(4.0, 4.0, 6.0, 6.0)
        ));
        // The bounding box overlaps the corner, the diamond does not.
        assert!(!quad_intersects_rect(
            &diamond,
            RectF::new(0.0, 0.0, 2.0, 2.0)
        ));
        assert!(quad_intersects_rect(
            &diamond,
            RectF::new(0.0, 0.0, 3.0, 3.0)
        ));
        assert!(!quad_intersects_rect(
            &diamond,
            RectF::new(11.0, 0.0, 12.0, 9.0)
        ));
    }
}
