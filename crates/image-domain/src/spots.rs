//! Spot removal (#131): heal and clone circular spots, such as sensor dust.
//!
//! A [`Spot`] is stored in the *stored* (sensor) frame: its centre and its
//! source's centre are fractions of the developed frame's width and height,
//! and its radius a fraction of the frame's long side. Dust sits on the
//! sensor, so this is where it is on every frame of a shoot, whatever the
//! frame's EXIF orientation, crop, straighten or warp.
//!
//! Each spot is evaluated on a *level*: the developed frame, or a binned or
//! reduced plane of it ([`Spot::on_level`]). On a level the spot is a disc
//! of `radius` level pixels around `centre`; its source is the same disc
//! around `source`. A pixel's opacity ([`LevelSpot::alpha`]) is 1 within
//! the inner `1 − feather` of the radius, falls off with a smoothstep to 0
//! at the edge, and is scaled by the spot's opacity.
//!
//! **Clone** copies the source disc. **Heal** copies it and adds a
//! *membrane*: the harmonic function inside the disc whose boundary values
//! are the difference between the destination's surround and the source's
//! surround. The sum is the solution of Poisson's equation with the
//! source's gradients inside and the destination's values on the boundary,
//! the gradient-domain blend of Pérez, Gangnet and Blake, "Poisson Image
//! Editing" (SIGGRAPH 2003); because only the membrane differs from a plain
//! copy, and it is harmonic, it is the membrane formulation of Farbman et
//! al., "Coordinates for Instant Image Cloning" (SIGGRAPH 2009). For a disc
//! the harmonic interpolant has a closed form, the Poisson integral, so no
//! iterative solve is needed: with `N` boundary samples `b_k` at `p_k` on a
//! circle around the spot,
//!
//! ```text
//! M(q) = Σ_k b_k / |p_k − q|²  /  Σ_k 1 / |p_k − q|²
//! ```
//!
//! which is the Poisson kernel `(ρ² − |q − c|²) / |p − q|²` normalised
//! over the samples (the numerator is constant in `k`). It is exact for a
//! continuous boundary, per pixel and independent of the others, so the GPU
//! evaluates it in one pass and this CPU twin in one loop, with the same
//! samples in the same order.
//!
//! The boundary samples average two bilinear samples just outside the spot
//! (`radius + 0.5` and `radius + 1.5`), so a dust spot's own soft edge is
//! not the boundary. Spots are independent: each reads the image as it was
//! before any spot ([`Region`]), and their patches are blended over it in
//! list order.

use crate::error::DomainError;

/// The most spots one photo keeps.
pub const MAX_SPOTS: usize = 100;

/// The smallest and largest spot radius, as fractions of the frame's long
/// side.
pub const MIN_SPOT_RADIUS: f32 = 0.0005;
pub const MAX_SPOT_RADIUS: f32 = 0.1;

/// A new spot's radius, as a fraction of the long side (about 30 px on a
/// 6000 px frame).
pub const DEFAULT_SPOT_RADIUS: f32 = 0.005;
/// A new spot's feather.
pub const DEFAULT_SPOT_FEATHER: f32 = 0.5;

/// The fewest and most boundary samples of a heal.
pub const MIN_RING_SAMPLES: u32 = 16;
pub const MAX_RING_SAMPLES: u32 = 256;

/// The boundary samples' distances beyond the radius, in level pixels, and
/// the circle the membrane's boundary lies on.
pub const RING_OFFSETS: [f32; 2] = [0.5, 1.5];
pub const RING_MEMBRANE_OFFSET: f32 = 1.0;
/// Level pixels around a spot's disc any of its samples read (the outer
/// ring sample and its bilinear taps).
pub const SPOT_CONTEXT_MARGIN: i32 = 3;

/// The smallest squared distance in the membrane's weights, so a pixel on
/// a boundary sample takes that sample's value instead of dividing by zero.
pub const MEMBRANE_MIN_DISTANCE2: f32 = 1.0e-4;

/// How a spot fills itself from its source.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "snake_case")
)]
pub enum SpotMode {
    /// Matches the tone and colour of the surround.
    #[default]
    Heal,
    /// Copies the source exactly.
    Clone,
}

impl SpotMode {
    pub const fn id(self) -> &'static str {
        match self {
            Self::Heal => "heal",
            Self::Clone => "clone",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Heal => "Heal",
            Self::Clone => "Clone",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        match id {
            "heal" => Some(Self::Heal),
            "clone" => Some(Self::Clone),
            _ => None,
        }
    }

    /// The shaders' code for the mode.
    pub const fn code(self) -> u32 {
        match self {
            Self::Heal => 0,
            Self::Clone => 1,
        }
    }
}

/// One healed or cloned spot, in the stored frame.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Spot {
    pub mode: SpotMode,
    /// The centre, as fractions of the stored frame's width and height.
    pub x: f32,
    pub y: f32,
    /// The source's centre, likewise.
    pub source_x: f32,
    pub source_y: f32,
    /// As a fraction of the stored frame's long side.
    pub radius: f32,
    /// The softened fraction of the radius, 0 (hard) to 1.
    pub feather: f32,
    /// 0 (no effect) to 1.
    pub opacity: f32,
}

impl Spot {
    /// A placeholder for unused slots of [`Spots`].
    pub const NONE: Self = Self {
        mode: SpotMode::Heal,
        x: 0.0,
        y: 0.0,
        source_x: 0.0,
        source_y: 0.0,
        radius: DEFAULT_SPOT_RADIUS,
        feather: DEFAULT_SPOT_FEATHER,
        opacity: 1.0,
    };

    /// Whether every field is finite and in range: the centres within the
    /// frame, the radius within [`MIN_SPOT_RADIUS`]..=[`MAX_SPOT_RADIUS`].
    pub fn is_valid(&self) -> bool {
        let unit = |value: f32| value.is_finite() && (0.0..=1.0).contains(&value);
        unit(self.x)
            && unit(self.y)
            && unit(self.source_x)
            && unit(self.source_y)
            && unit(self.feather)
            && unit(self.opacity)
            && self.radius.is_finite()
            && (MIN_SPOT_RADIUS..=MAX_SPOT_RADIUS).contains(&self.radius)
    }

    /// The same spot with every field clamped into range (non-finite
    /// values become the defaults).
    pub fn clamped(self) -> Self {
        let unit = |value: f32, default: f32| {
            if value.is_finite() {
                value.clamp(0.0, 1.0)
            } else {
                default
            }
        };
        Self {
            mode: self.mode,
            x: unit(self.x, 0.5),
            y: unit(self.y, 0.5),
            source_x: unit(self.source_x, 0.5),
            source_y: unit(self.source_y, 0.5),
            radius: if self.radius.is_finite() {
                self.radius.clamp(MIN_SPOT_RADIUS, MAX_SPOT_RADIUS)
            } else {
                DEFAULT_SPOT_RADIUS
            },
            feather: unit(self.feather, DEFAULT_SPOT_FEATHER),
            opacity: unit(self.opacity, 1.0),
        }
    }

    /// The exact bits that key the spot.
    pub fn key_bits(&self) -> [u32; 8] {
        [
            self.mode.code(),
            self.x.to_bits(),
            self.y.to_bits(),
            self.source_x.to_bits(),
            self.source_y.to_bits(),
            self.radius.to_bits(),
            self.feather.to_bits(),
            self.opacity.to_bits(),
        ]
    }

    /// The spot on a level of a `stored` frame whose level pixel `p` covers
    /// stored point `origin + p / scale` (pixel centres at `+ 0.5`).
    pub fn on_level(&self, stored: (u32, u32), scale: f64, origin: (f64, f64)) -> LevelSpot {
        let (width, height) = (f64::from(stored.0), f64::from(stored.1));
        let to_level = |fx: f32, fy: f32| {
            (
                ((f64::from(fx) * width - origin.0) * scale) as f32,
                ((f64::from(fy) * height - origin.1) * scale) as f32,
            )
        };
        LevelSpot {
            mode: self.mode,
            centre: to_level(self.x, self.y),
            source: to_level(self.source_x, self.source_y),
            radius: (f64::from(self.radius) * width.max(height) * scale) as f32,
            feather: self.feather,
            opacity: self.opacity,
        }
    }

    /// The centre in stored pixels.
    pub fn centre_px(&self, stored: (u32, u32)) -> (f64, f64) {
        (
            f64::from(self.x) * f64::from(stored.0),
            f64::from(self.y) * f64::from(stored.1),
        )
    }

    /// The source's centre in stored pixels.
    pub fn source_px(&self, stored: (u32, u32)) -> (f64, f64) {
        (
            f64::from(self.source_x) * f64::from(stored.0),
            f64::from(self.source_y) * f64::from(stored.1),
        )
    }

    /// The radius in stored pixels.
    pub fn radius_px(&self, stored: (u32, u32)) -> f64 {
        f64::from(self.radius) * f64::from(stored.0.max(stored.1))
    }
}

/// A photo's spots, in the order they are blended. A fixed-capacity list so
/// [`crate::EditParameters`] stays `Copy`; only the first `len` slots are
/// spots.
#[derive(Clone, Copy)]
pub struct Spots {
    len: u8,
    items: [Spot; MAX_SPOTS],
}

impl Spots {
    pub const NONE: Self = Self {
        len: 0,
        items: [Spot::NONE; MAX_SPOTS],
    };

    /// Fails beyond [`MAX_SPOTS`] or for an invalid spot.
    pub fn new(spots: &[Spot]) -> Result<Self, DomainError> {
        if spots.len() > MAX_SPOTS {
            return Err(DomainError::InvalidSpots);
        }
        let mut list = Self::NONE;
        for spot in spots {
            if !spot.is_valid() {
                return Err(DomainError::InvalidSpots);
            }
            list.items[usize::from(list.len)] = *spot;
            list.len += 1;
        }
        Ok(list)
    }

    pub fn as_slice(&self) -> &[Spot] {
        &self.items[..usize::from(self.len)]
    }

    pub const fn len(&self) -> usize {
        self.len as usize
    }

    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn iter(&self) -> std::slice::Iter<'_, Spot> {
        self.as_slice().iter()
    }
}

impl Default for Spots {
    fn default() -> Self {
        Self::NONE
    }
}

impl PartialEq for Spots {
    fn eq(&self, other: &Self) -> bool {
        self.as_slice() == other.as_slice()
    }
}

impl std::fmt::Debug for Spots {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_list().entries(self.as_slice()).finish()
    }
}

/// An integer pixel rectangle `[x0, x1) × [y0, y1)` of a level.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct PixelBounds {
    pub x0: i32,
    pub y0: i32,
    pub x1: i32,
    pub y1: i32,
}

impl PixelBounds {
    pub fn width(&self) -> u32 {
        (self.x1 - self.x0).max(0) as u32
    }

    pub fn height(&self) -> u32 {
        (self.y1 - self.y0).max(0) as u32
    }

    pub const fn is_empty(&self) -> bool {
        self.x1 <= self.x0 || self.y1 <= self.y0
    }

    pub fn intersect(&self, other: &Self) -> Self {
        Self {
            x0: self.x0.max(other.x0),
            y0: self.y0.max(other.y0),
            x1: self.x1.min(other.x1),
            y1: self.y1.min(other.y1),
        }
    }

    pub fn intersects(&self, other: &Self) -> bool {
        !self.intersect(other).is_empty()
    }

    /// The bounds of the disc of `radius` around `centre`, `margin` pixels
    /// wider: every pixel whose centre can be within it.
    pub fn around(centre: (f32, f32), radius: f32, margin: i32) -> Self {
        Self {
            x0: (centre.0 - radius).floor() as i32 - margin,
            y0: (centre.1 - radius).floor() as i32 - margin,
            x1: (centre.0 + radius).ceil() as i32 + 1 + margin,
            y1: (centre.1 + radius).ceil() as i32 + 1 + margin,
        }
    }
}

/// A spot on one level, in level pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LevelSpot {
    pub mode: SpotMode,
    pub centre: (f32, f32),
    pub source: (f32, f32),
    pub radius: f32,
    pub feather: f32,
    pub opacity: f32,
}

impl LevelSpot {
    /// Boundary samples of a heal: about one per level pixel of the
    /// circumference, within [`MIN_RING_SAMPLES`]..=[`MAX_RING_SAMPLES`].
    pub fn ring_samples(&self) -> u32 {
        let circumference = std::f32::consts::TAU * (self.radius + RING_MEMBRANE_OFFSET);
        (circumference.ceil() as u32).clamp(MIN_RING_SAMPLES, MAX_RING_SAMPLES)
    }

    /// The pixels the spot may change (its patch).
    pub fn patch_bounds(&self) -> PixelBounds {
        PixelBounds::around(self.centre, self.radius, 0)
    }

    /// The pixels around the destination its samples read.
    pub fn dest_context(&self) -> PixelBounds {
        PixelBounds::around(
            self.centre,
            self.radius + RING_OFFSETS[1],
            SPOT_CONTEXT_MARGIN,
        )
    }

    /// The pixels around the source its samples read.
    pub fn source_context(&self) -> PixelBounds {
        PixelBounds::around(
            self.source,
            self.radius + RING_OFFSETS[1],
            SPOT_CONTEXT_MARGIN,
        )
    }

    /// The opacity at `distance` level pixels from the centre.
    pub fn alpha(&self, distance: f32) -> f32 {
        let radius = self.radius;
        if distance >= radius || distance.is_nan() {
            return 0.0;
        }
        let inner = radius * (1.0 - self.feather);
        let falloff = if distance <= inner {
            1.0
        } else {
            let t = (radius - distance) / (radius - inner);
            t * t * (3.0 - 2.0 * t)
        };
        falloff * self.opacity
    }

    /// The direction of boundary sample `k` of `n`.
    pub fn ring_direction(k: u32, n: u32) -> (f32, f32) {
        let angle = std::f32::consts::TAU * k as f32 / n as f32;
        (angle.cos(), angle.sin())
    }
}

/// Pixels of one level within `bounds`, row-major, sampled clamped to the
/// bounds. A spot reads its destination and its source through a region
/// each, cut to the level's frame, so clamping at a region's edge is
/// clamping at the frame's edge exactly where a region touches it.
#[derive(Clone, Copy, Debug)]
pub struct Region<'a> {
    pub bounds: PixelBounds,
    pub pixels: &'a [[f32; 3]],
}

impl Region<'_> {
    /// The pixel at `(x, y)`, clamped into the region.
    pub fn pixel(&self, x: i32, y: i32) -> [f32; 3] {
        let x = x.clamp(self.bounds.x0, self.bounds.x1 - 1) - self.bounds.x0;
        let y = y.clamp(self.bounds.y0, self.bounds.y1 - 1) - self.bounds.y0;
        self.pixels[y as usize * self.bounds.width() as usize + x as usize]
    }

    /// The bilinear sample at level point `point` (pixel centres at
    /// `+ 0.5`).
    pub fn bilinear(&self, point: (f32, f32)) -> [f32; 3] {
        let fx = point.0 - 0.5;
        let fy = point.1 - 0.5;
        let (x0, y0) = (fx.floor(), fy.floor());
        let (tx, ty) = (fx - x0, fy - y0);
        let (x0, y0) = (x0 as i32, y0 as i32);
        let a = self.pixel(x0, y0);
        let b = self.pixel(x0 + 1, y0);
        let c = self.pixel(x0, y0 + 1);
        let d = self.pixel(x0 + 1, y0 + 1);
        std::array::from_fn(|channel| {
            let top = a[channel] + (b[channel] - a[channel]) * tx;
            let bottom = c[channel] + (d[channel] - c[channel]) * tx;
            top + (bottom - top) * ty
        })
    }

    /// The mean of the boundary samples around `centre` at angle `k` of `n`.
    fn ring_value(&self, centre: (f32, f32), radius: f32, k: u32, n: u32) -> [f32; 3] {
        let (dx, dy) = LevelSpot::ring_direction(k, n);
        let at = |offset: f32| {
            let distance = radius + offset;
            self.bilinear((centre.0 + dx * distance, centre.1 + dy * distance))
        };
        let (inner, outer) = (at(RING_OFFSETS[0]), at(RING_OFFSETS[1]));
        std::array::from_fn(|channel| 0.5 * (inner[channel] + outer[channel]))
    }
}

/// A spot's boundary differences (destination surround less source
/// surround), one per boundary sample; empty for a clone.
pub fn spot_ring(spot: &LevelSpot, dest: &Region<'_>, source: &Region<'_>) -> Vec<[f32; 3]> {
    if spot.mode == SpotMode::Clone {
        return Vec::new();
    }
    let n = spot.ring_samples();
    (0..n)
        .map(|k| {
            let d = dest.ring_value(spot.centre, spot.radius, k, n);
            let s = source.ring_value(spot.source, spot.radius, k, n);
            std::array::from_fn(|channel| d[channel] - s[channel])
        })
        .collect()
}

/// A spot's healed or cloned pixels and their opacity over
/// [`LevelSpot::patch_bounds`], row-major.
#[derive(Clone, Debug, PartialEq)]
pub struct SpotPatch {
    pub bounds: PixelBounds,
    pub rgba: Vec<[f32; 4]>,
}

/// The membrane at `q`: the boundary differences interpolated harmonically.
fn membrane(spot: &LevelSpot, ring: &[[f32; 3]], q: (f32, f32)) -> [f32; 3] {
    let n = ring.len() as u32;
    let rho = spot.radius + RING_MEMBRANE_OFFSET;
    let mut sum = [0.0_f32; 3];
    let mut weights = 0.0_f32;
    for (k, b) in ring.iter().enumerate() {
        let (dx, dy) = LevelSpot::ring_direction(k as u32, n);
        let px = spot.centre.0 + dx * rho - q.0;
        let py = spot.centre.1 + dy * rho - q.1;
        let w = 1.0 / (px * px + py * py).max(MEMBRANE_MIN_DISTANCE2);
        for channel in 0..3 {
            sum[channel] += w * b[channel];
        }
        weights += w;
    }
    sum.map(|value| value / weights)
}

/// The pixel a spot puts at `(x, y)`, with its opacity (0 outside it).
pub fn spot_pixel(
    spot: &LevelSpot,
    ring: &[[f32; 3]],
    source: &Region<'_>,
    x: i32,
    y: i32,
) -> [f32; 4] {
    let q = (x as f32 + 0.5, y as f32 + 0.5);
    let (dx, dy) = (q.0 - spot.centre.0, q.1 - spot.centre.1);
    let alpha = spot.alpha((dx * dx + dy * dy).sqrt());
    if alpha <= 0.0 {
        return [0.0; 4];
    }
    let copied = source.bilinear((spot.source.0 + dx, spot.source.1 + dy));
    let filled = if ring.is_empty() {
        copied
    } else {
        let correction = membrane(spot, ring, q);
        std::array::from_fn(|channel| (copied[channel] + correction[channel]).max(0.0))
    };
    [filled[0], filled[1], filled[2], alpha]
}

/// Heals or clones `spot`, reading the destination's surround from `dest`
/// and the source from `source` (both as before any spot).
pub fn spot_patch(spot: &LevelSpot, dest: &Region<'_>, source: &Region<'_>) -> SpotPatch {
    let ring = spot_ring(spot, dest, source);
    let bounds = spot.patch_bounds();
    let mut rgba = Vec::with_capacity(bounds.width() as usize * bounds.height() as usize);
    for y in bounds.y0..bounds.y1 {
        for x in bounds.x0..bounds.x1 {
            rgba.push(spot_pixel(spot, &ring, source, x, y));
        }
    }
    SpotPatch { bounds, rgba }
}

impl SpotPatch {
    /// Blends the patch over `pixels`, a row-major image covering
    /// `target` (each pixel moves towards the patch by its opacity).
    pub fn blend_into(&self, pixels: &mut [[f32; 3]], target: PixelBounds) {
        let overlap = self.bounds.intersect(&target);
        if overlap.is_empty() {
            return;
        }
        let patch_width = self.bounds.width() as usize;
        let target_width = target.width() as usize;
        for y in overlap.y0..overlap.y1 {
            for x in overlap.x0..overlap.x1 {
                let patch = self.rgba
                    [(y - self.bounds.y0) as usize * patch_width + (x - self.bounds.x0) as usize];
                let alpha = patch[3];
                if alpha <= 0.0 {
                    continue;
                }
                let pixel =
                    &mut pixels[(y - target.y0) as usize * target_width + (x - target.x0) as usize];
                for channel in 0..3 {
                    pixel[channel] += (patch[channel] - pixel[channel]) * alpha;
                }
            }
        }
    }
}

/// The candidate distances of an automatic source, in radii from the spot.
pub const AUTO_SOURCE_DISTANCES: [f32; 3] = [2.2, 3.0, 4.0];
/// Candidate directions per distance, starting to the right and turning
/// clockwise on screen (y down).
pub const AUTO_SOURCE_DIRECTIONS: u32 = 16;

/// A source for `spot` (its source is ignored) whose surround best matches
/// the spot's: of the candidates on rings around the spot whose disc and
/// surround are within the level's `frame` and clear of the spot, the one
/// with the least boundary mismatch, plus a penalty for texture inside it
/// (so dust next to the spot is not copied in). For a heal the mismatch is
/// taken about its mean, as the membrane removes a constant difference.
/// `image` must cover every candidate's context, cut to the frame.
/// Deterministic: ties keep the first candidate in a fixed order. `None`
/// when no candidate fits.
pub fn find_source(spot: &LevelSpot, image: &Region<'_>, frame: PixelBounds) -> Option<(f32, f32)> {
    let n = spot.ring_samples().min(64);
    let dest: Vec<[f32; 3]> = (0..n)
        .map(|k| image.ring_value(spot.centre, spot.radius, k, n))
        .collect();
    let luminance = |pixel: [f32; 3]| 0.25 * pixel[0] + 0.5 * pixel[1] + 0.25 * pixel[2];
    let level = dest.iter().map(|pixel| luminance(*pixel)).sum::<f32>() / n as f32;
    let scale = level.max(1.0e-4);
    let mut best: Option<((f32, f32), f32)> = None;
    for distance in AUTO_SOURCE_DISTANCES {
        for direction in 0..AUTO_SOURCE_DIRECTIONS {
            let (dx, dy) = LevelSpot::ring_direction(direction, AUTO_SOURCE_DIRECTIONS);
            let reach = distance * spot.radius.max(1.0);
            let centre = (spot.centre.0 + dx * reach, spot.centre.1 + dy * reach);
            let candidate = LevelSpot {
                source: centre,
                ..*spot
            };
            let context = candidate.source_context();
            if context.intersect(&frame) != context {
                continue;
            }
            let diffs: Vec<[f32; 3]> = (0..n)
                .map(|k| {
                    let s = image.ring_value(centre, spot.radius, k, n);
                    std::array::from_fn(|channel| dest[k as usize][channel] - s[channel])
                })
                .collect();
            let mean: [f32; 3] = if spot.mode == SpotMode::Heal {
                std::array::from_fn(|channel| {
                    diffs.iter().map(|diff| diff[channel]).sum::<f32>() / n as f32
                })
            } else {
                [0.0; 3]
            };
            let mismatch = diffs
                .iter()
                .map(|diff| {
                    (0..3)
                        .map(|channel| (diff[channel] - mean[channel]).powi(2))
                        .sum::<f32>()
                })
                .sum::<f32>()
                / n as f32;
            let texture = interior_texture(image, centre, spot.radius, luminance);
            let cost = (mismatch + texture) / (scale * scale);
            if best.is_none_or(|(_, least)| cost < least) {
                best = Some((centre, cost));
            }
        }
    }
    best.map(|(centre, _)| centre)
}

/// The variance of the luminance inside a disc, on a coarse grid of
/// samples.
fn interior_texture(
    image: &Region<'_>,
    centre: (f32, f32),
    radius: f32,
    luminance: impl Fn([f32; 3]) -> f32,
) -> f32 {
    const STEPS: i32 = 4;
    let mut values = Vec::with_capacity(81);
    for j in -STEPS..=STEPS {
        for i in -STEPS..=STEPS {
            let (u, v) = (i as f32 / STEPS as f32, j as f32 / STEPS as f32);
            if u * u + v * v > 1.0 {
                continue;
            }
            values.push(luminance(
                image.bilinear((centre.0 + u * radius, centre.1 + v * radius)),
            ));
        }
    }
    let mean = values.iter().sum::<f32>() / values.len() as f32;
    values
        .iter()
        .map(|value| (value - mean).powi(2))
        .sum::<f32>()
        / values.len() as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spot(mode: SpotMode) -> Spot {
        Spot {
            mode,
            x: 0.25,
            y: 0.5,
            source_x: 0.75,
            source_y: 0.5,
            radius: 0.1,
            feather: 0.0,
            opacity: 1.0,
        }
    }

    /// A 64 × 32 ramp plus `dust` (a dark dot at (16, 16)).
    fn image(dust: bool) -> Vec<[f32; 3]> {
        let mut pixels = Vec::new();
        for y in 0..32 {
            for x in 0..64 {
                let base = 0.2 + 0.005 * x as f32 + 0.002 * y as f32;
                let dx = x as f32 + 0.5 - 16.0;
                let dy = y as f32 + 0.5 - 16.0;
                let dot = dust && dx * dx + dy * dy < 9.0;
                let value = if dot { base * 0.3 } else { base };
                pixels.push([value, value * 0.9, value * 1.1]);
            }
        }
        pixels
    }

    fn frame() -> PixelBounds {
        PixelBounds {
            x0: 0,
            y0: 0,
            x1: 64,
            y1: 32,
        }
    }

    #[test]
    fn spots_are_stored_on_the_sensor_frame_and_map_onto_levels() {
        let level = spot(SpotMode::Heal).on_level((64, 32), 1.0, (0.0, 0.0));
        assert_eq!(level.centre, (16.0, 16.0));
        assert_eq!(level.source, (48.0, 16.0));
        assert!((level.radius - 6.4).abs() < 1e-5);
        // A level at half scale, offset by a bin grid's origin.
        let half = spot(SpotMode::Heal).on_level((64, 32), 0.5, (2.0, 0.0));
        assert_eq!(half.centre, (7.0, 8.0));
        assert!((half.radius - 3.2).abs() < 1e-5);
    }

    #[test]
    fn the_list_is_bounded_and_validated_and_compares_its_spots_only() {
        let one = Spots::new(&[spot(SpotMode::Heal)]).expect("valid");
        assert_eq!(one.len(), 1);
        assert_eq!(one, Spots::new(&[spot(SpotMode::Heal)]).expect("valid"));
        assert_ne!(one, Spots::NONE);
        assert!(Spots::NONE.is_empty());
        let mut bad = spot(SpotMode::Heal);
        bad.radius = 0.5;
        assert_eq!(Spots::new(&[bad]), Err(DomainError::InvalidSpots));
        assert_eq!(bad.clamped().radius, MAX_SPOT_RADIUS);
        let many = vec![spot(SpotMode::Clone); MAX_SPOTS + 1];
        assert_eq!(Spots::new(&many), Err(DomainError::InvalidSpots));
        assert!(Spots::new(&many[..MAX_SPOTS]).is_ok());
    }

    #[test]
    fn alpha_is_one_inside_soft_at_the_edge_and_zero_outside() {
        let mut level = spot(SpotMode::Heal).on_level((64, 32), 1.0, (0.0, 0.0));
        assert_eq!(level.alpha(0.0), 1.0);
        assert_eq!(level.alpha(6.0), 1.0);
        assert_eq!(level.alpha(6.4), 0.0);
        level.feather = 0.5;
        level.opacity = 0.5;
        assert_eq!(level.alpha(3.0), 0.5);
        let soft = level.alpha(4.8);
        assert!(soft > 0.0 && soft < 0.5, "{soft}");
    }

    #[test]
    fn a_clone_copies_the_source_and_a_heal_matches_the_surround() {
        let pixels = image(true);
        let region = Region {
            bounds: frame(),
            pixels: &pixels,
        };
        let clean = image(false);
        for mode in [SpotMode::Clone, SpotMode::Heal] {
            let level = spot(mode).on_level((64, 32), 1.0, (0.0, 0.0));
            let patch = spot_patch(&level, &region, &region);
            let mut healed = pixels.clone();
            patch.blend_into(&mut healed, frame());
            let centre = 16 * 64 + 16;
            match mode {
                // The source is 32 px to the right, where the ramp is
                // brighter.
                SpotMode::Clone => {
                    let expected = clean[centre + 32];
                    assert!((healed[centre][0] - expected[0]).abs() < 1e-5);
                }
                // A heal of a smooth ramp restores it: the membrane of a
                // linear difference is that linear difference.
                SpotMode::Heal => {
                    for channel in 0..3 {
                        let error = (healed[centre][channel] - clean[centre][channel]).abs();
                        assert!(error < 2e-3, "{mode:?} {channel}: {error}");
                    }
                }
            }
            // Pixels outside the spot are untouched.
            assert_eq!(healed[0], pixels[0]);
            assert_eq!(healed[16 * 64 + 40], pixels[16 * 64 + 40]);
        }
    }

    #[test]
    fn a_constant_boundary_difference_heals_to_a_constant_membrane() {
        let ring = vec![[0.25_f32, -0.5, 1.0]; 32];
        let level = spot(SpotMode::Heal).on_level((64, 32), 1.0, (0.0, 0.0));
        for q in [(16.0, 16.0), (19.0, 13.5), (21.9, 16.0)] {
            let m = membrane(&level, &ring, q);
            for (value, expected) in m.iter().zip([0.25, -0.5, 1.0]) {
                assert!((value - expected).abs() < 1e-5);
            }
        }
    }

    #[test]
    fn the_automatic_source_avoids_the_dust_and_is_deterministic() {
        // Two dust dots: at (16, 16) and 14 px to its right; the source
        // must not land on the second.
        let mut pixels = image(true);
        for y in 0..32 {
            for x in 0..64 {
                let dx = x as f32 + 0.5 - 30.0;
                let dy = y as f32 + 0.5 - 16.0;
                if dx * dx + dy * dy < 9.0 {
                    pixels[y * 64 + x] = [0.0; 3];
                }
            }
        }
        let region = Region {
            bounds: frame(),
            pixels: &pixels,
        };
        let mut level = spot(SpotMode::Heal).on_level((64, 32), 1.0, (0.0, 0.0));
        level.radius = 4.0;
        let found = find_source(&level, &region, frame()).expect("a source");
        assert_eq!(find_source(&level, &region, frame()), Some(found));
        let (dx, dy) = (found.0 - 30.0, found.1 - 16.0);
        assert!(
            (dx * dx + dy * dy).sqrt() > level.radius + 3.0,
            "{found:?} overlaps the other dust"
        );
        // No candidate fits a spot as large as the frame.
        level.radius = 30.0;
        assert_eq!(find_source(&level, &region, frame()), None);
    }
}
