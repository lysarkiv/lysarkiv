//! Brush masks (#198, step 5): strokes painted in the as-shot frame, and
//! the raster their weight is sampled from.
//!
//! A stroke is data: its points (fractions of the as-shot frame, on a
//! 1/65535 grid), a radius (a fraction of the long side), a feather and a
//! flow (`0..=100`), and whether it erases. A brush mask's strokes are
//! [`BrushStrokes`], a handle on an interned, immutable list: each stroke
//! is stored once, linked to the strokes before it, and never freed, so the
//! handle is `Copy` (an edit state's `EditParameters` stays `Copy`) and two
//! equal lists are the same pointer. Memory grows with the distinct
//! strokes painted in a session ([`interned_bytes`]), not with the edit
//! states that share them.
//!
//! The weight is a [`BrushRaster`]: one byte per texel over the as-shot
//! frame, [`BRUSH_RASTER_LONG`] texels along its long side, sampled
//! bilinearly (texel centres at `.5`, clamped at the edges) by the CPU
//! ([`BrushField::sample`]) and by `mask.wgsl` the same way. It is
//! rasterised from the strokes in order into an `f32` accumulator and
//! quantised once at the end:
//!
//! - within a stroke, the coverage at a texel is the largest dab falloff
//!   over its segments: 1 within `radius·(1 − feather)` of the polyline,
//!   a smoothstep to 0 at `radius`; times the flow. A stroke does not
//!   build up over itself, so the order its points arrive in does not
//!   matter;
//! - across strokes, a painting stroke is laid over what is there (`w + c
//!   − w·c`), an erasing one takes it away (`w·(1 − c)`).
//!
//! Rasters are cached per strokes and size ([`brush_raster`]), up to
//! [`BRUSH_CACHE_BYTES`]. While a stroke is painted, [`BrushPainter`]
//! updates its raster incrementally (only the new segment's texels) and
//! publishes each step under a live handle; finishing it yields the
//! interned strokes with the raster already cached, bit for bit what
//! rasterising them afresh makes.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError, Weak};

/// Texels along the long side of a brush raster.
pub const BRUSH_RASTER_LONG: u32 = 2048;

/// The point grid: a coordinate `v` is the fraction `v / 65535`.
pub const BRUSH_POINT_SCALE: f32 = 65535.0;

/// The most points one stroke keeps.
pub const MAX_STROKE_POINTS: usize = 4096;

/// The most strokes one brush mask keeps.
pub const MAX_BRUSH_STROKES: usize = 2048;

/// A stroke's radius range, in fractions of the long side.
pub const MIN_BRUSH_RADIUS: f32 = 0.001;
pub const MAX_BRUSH_RADIUS: f32 = 0.5;

/// The raster cache's budget.
pub const BRUSH_CACHE_BYTES: usize = 192 << 20;

const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0100_0000_01b3;

fn fnv(mut hash: u64, bytes: &[u8]) -> u64 {
    for &byte in bytes {
        hash = (hash ^ u64::from(byte)).wrapping_mul(FNV_PRIME);
    }
    hash
}

/// One brush stroke in the as-shot frame.
#[derive(Clone, Debug, PartialEq)]
pub struct BrushStroke {
    /// Points on the 1/65535 grid of the frame's width and height.
    pub points: Vec<[u16; 2]>,
    /// The dab radius, a fraction of the long side.
    pub radius: f32,
    /// `0..=100`: the share of the radius over which a dab falls to 0.
    pub feather: f32,
    /// `0..=100`: the coverage of the stroke.
    pub flow: f32,
    /// Takes coverage away instead of adding it.
    pub erase: bool,
}

impl BrushStroke {
    pub const DEFAULT_RADIUS: f32 = 0.02;
    pub const DEFAULT_FEATHER: f32 = 50.0;
    pub const DEFAULT_FLOW: f32 = 100.0;

    /// A frame fraction on the point grid, clamped to the frame.
    pub fn grid(x: f32, y: f32) -> [u16; 2] {
        let at = |value: f32| {
            let value = if value.is_finite() { value } else { 0.0 };
            (value.clamp(0.0, 1.0) * BRUSH_POINT_SCALE).round() as u16
        };
        [at(x), at(y)]
    }

    /// A grid point as frame fractions.
    pub fn fraction(point: [u16; 2]) -> (f32, f32) {
        (
            f32::from(point[0]) / BRUSH_POINT_SCALE,
            f32::from(point[1]) / BRUSH_POINT_SCALE,
        )
    }

    /// Every value in range (non-finite ones take their defaults, at most
    /// [`MAX_STROKE_POINTS`] points); `None` without points.
    pub fn sanitized(mut self) -> Option<Self> {
        if self.points.is_empty() {
            return None;
        }
        self.points.truncate(MAX_STROKE_POINTS);
        let finite = |value: f32, fallback: f32| {
            if value.is_finite() { value } else { fallback }
        };
        self.radius = finite(self.radius, Self::DEFAULT_RADIUS)
            .clamp(MIN_BRUSH_RADIUS, MAX_BRUSH_RADIUS)
            + 0.0;
        self.feather = finite(self.feather, Self::DEFAULT_FEATHER).clamp(0.0, 100.0) + 0.0;
        self.flow = finite(self.flow, Self::DEFAULT_FLOW).clamp(0.0, 100.0) + 0.0;
        Some(self)
    }

    fn hash_after(&self, previous: u64) -> u64 {
        let mut hash = fnv(previous, &[u8::from(self.erase)]);
        for value in [self.radius, self.feather, self.flow] {
            hash = fnv(hash, &value.to_bits().to_le_bytes());
        }
        hash = fnv(hash, &(self.points.len() as u64).to_le_bytes());
        for point in &self.points {
            hash = fnv(hash, &point[0].to_le_bytes());
            hash = fnv(hash, &point[1].to_le_bytes());
        }
        hash
    }

    /// The points' box in frame fractions, `[x0, y0, x1, y1]`.
    fn point_box(&self) -> [f32; 4] {
        let mut extent = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
        for &point in &self.points {
            let (x, y) = Self::fraction(point);
            extent = [
                extent[0].min(x),
                extent[1].min(y),
                extent[2].max(x),
                extent[3].max(y),
            ];
        }
        extent
    }

    fn bytes(&self) -> usize {
        std::mem::size_of::<StrokeNode>() + self.points.len() * std::mem::size_of::<[u16; 2]>()
    }
}

/// An interned stroke and the strokes before it.
struct StrokeNode {
    stroke: BrushStroke,
    previous: Option<&'static StrokeNode>,
    /// FNV-1a over every stroke up to this one.
    hash: u64,
    count: u32,
    /// The points' box, `[x0, y0, x1, y1]` in frame fractions.
    point_box: [f32; 4],
}

type InternTable = HashMap<(usize, u64), Vec<&'static StrokeNode>>;

fn intern_table() -> &'static Mutex<InternTable> {
    static TABLE: OnceLock<Mutex<InternTable>> = OnceLock::new();
    TABLE.get_or_init(|| Mutex::new(HashMap::new()))
}

static INTERNED_BYTES: AtomicUsize = AtomicUsize::new(0);

/// The memory the interned strokes take: they are kept for the process's
/// life.
pub fn interned_bytes() -> usize {
    INTERNED_BYTES.load(Ordering::Relaxed)
}

fn address(node: Option<&'static StrokeNode>) -> usize {
    node.map_or(0, |node| std::ptr::from_ref(node) as usize)
}

fn interned(previous: Option<&'static StrokeNode>, stroke: BrushStroke) -> &'static StrokeNode {
    let hash = stroke.hash_after(previous.map_or(FNV_OFFSET, |node| node.hash));
    let key = (address(previous), hash);
    let mut table = intern_table()
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let nodes = table.entry(key).or_default();
    if let Some(node) = nodes.iter().find(|node| node.stroke == stroke) {
        return node;
    }
    INTERNED_BYTES.fetch_add(stroke.bytes(), Ordering::Relaxed);
    let node: &'static StrokeNode = Box::leak(Box::new(StrokeNode {
        point_box: stroke.point_box(),
        stroke,
        previous,
        hash,
        count: previous.map_or(0, |node| node.count) + 1,
    }));
    nodes.push(node);
    node
}

/// The stroke being painted ([`BrushPainter`]): its painter, the step,
/// and the frame-fraction box `[x0, y0, x1, y1]` it covers (`None` while
/// it only erases).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LiveStroke {
    pub id: u64,
    pub generation: u64,
    pub bounds: Option<[f32; 4]>,
}

/// A brush mask's strokes: a `Copy` handle on an interned list (see the
/// module), and while one is painted, the live stroke over it. Equal when
/// the strokes are.
#[derive(Clone, Copy, Default)]
pub struct BrushStrokes {
    chain: Option<&'static StrokeNode>,
    live: Option<LiveStroke>,
}

impl PartialEq for BrushStrokes {
    fn eq(&self, other: &Self) -> bool {
        address(self.chain) == address(other.chain) && self.live == other.live
    }
}

impl std::fmt::Debug for BrushStrokes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BrushStrokes")
            .field("strokes", &self.len())
            .field("hash", &format_args!("{:016x}", self.hash()))
            .field("live", &self.live)
            .finish()
    }
}

impl BrushStrokes {
    pub const EMPTY: Self = Self {
        chain: None,
        live: None,
    };

    /// The strokes in order, sanitised ([`BrushStroke::sanitized`]), the
    /// first [`MAX_BRUSH_STROKES`].
    pub fn new(strokes: impl IntoIterator<Item = BrushStroke>) -> Self {
        let mut list = Self::EMPTY;
        for stroke in strokes {
            if list.len() == MAX_BRUSH_STROKES {
                break;
            }
            list = list.with(stroke);
        }
        list
    }

    /// These strokes with `stroke` painted last (and no live stroke); the
    /// same when it has no points or the list is full.
    #[must_use]
    pub fn with(self, stroke: BrushStroke) -> Self {
        let committed = self.committed();
        if committed.len() >= MAX_BRUSH_STROKES {
            return committed;
        }
        match stroke.sanitized() {
            Some(stroke) => Self {
                chain: Some(interned(self.chain, stroke)),
                live: None,
            },
            None => committed,
        }
    }

    /// The strokes without the live one.
    #[must_use]
    pub const fn committed(self) -> Self {
        Self {
            chain: self.chain,
            live: None,
        }
    }

    /// These strokes with `live` painted over them.
    #[must_use]
    pub const fn with_live(self, live: LiveStroke) -> Self {
        Self {
            chain: self.chain,
            live: Some(live),
        }
    }

    pub const fn live(&self) -> Option<LiveStroke> {
        self.live
    }

    /// The committed strokes, oldest first.
    pub fn strokes(&self) -> Vec<&'static BrushStroke> {
        let mut strokes = Vec::with_capacity(self.len());
        let mut node = self.chain;
        while let Some(current) = node {
            strokes.push(&current.stroke);
            node = current.previous;
        }
        strokes.reverse();
        strokes
    }

    /// The committed strokes' count.
    pub fn len(&self) -> usize {
        self.chain.map_or(0, |node| node.count as usize)
    }

    /// No strokes, committed or live.
    pub fn is_empty(&self) -> bool {
        self.chain.is_none() && self.live.is_none()
    }

    /// FNV-1a over the strokes' data (and the live stroke's painter and
    /// step): equal strokes hash alike in every run.
    pub fn hash(&self) -> u64 {
        let hash = self.chain.map_or(FNV_OFFSET, |node| node.hash);
        match self.live {
            Some(live) => fnv(
                fnv(hash, &live.id.to_le_bytes()),
                &live.generation.to_le_bytes(),
            ),
            None => hash,
        }
    }

    /// Whether some stroke paints: a brush with none, or whose strokes
    /// only erase, has the weight 0 everywhere.
    pub fn paints(&self) -> bool {
        self.bounds((1.0, 1.0)).is_some()
    }

    /// The box `[x0, y0, x1, y1]` in as-shot pixels outside which the
    /// weight is 0 (the painting strokes' points widened by their radius,
    /// and the live stroke's box); `None` when nothing paints.
    pub fn bounds(&self, as_shot: (f64, f64)) -> Option<[f64; 4]> {
        let (width, height) = as_shot;
        let long = width.max(height);
        let mut extent: Option<[f64; 4]> = None;
        let mut grow = |[x0, y0, x1, y1]: [f64; 4]| {
            extent = Some(match extent {
                Some([a, b, c, d]) => [a.min(x0), b.min(y0), c.max(x1), d.max(y1)],
                None => [x0, y0, x1, y1],
            });
        };
        let mut node = self.chain;
        while let Some(current) = node {
            if !current.stroke.erase {
                let [x0, y0, x1, y1] = current.point_box.map(f64::from);
                let reach = f64::from(current.stroke.radius) * long;
                grow([
                    x0 * width - reach,
                    y0 * height - reach,
                    x1 * width + reach,
                    y1 * height + reach,
                ]);
            }
            node = current.previous;
        }
        if let Some([x0, y0, x1, y1]) = self.live.and_then(|live| live.bounds) {
            grow([
                f64::from(x0) * width,
                f64::from(y0) * height,
                f64::from(x1) * width,
                f64::from(y1) * height,
            ]);
        }
        extent
    }
}

/// A brush raster's size for an as-shot frame: [`BRUSH_RASTER_LONG`]
/// texels along the long side, in proportion along the short one.
pub fn raster_size(as_shot: (f64, f64)) -> (u32, u32) {
    let (width, height) = as_shot;
    let long = width.max(height);
    if !(long.is_finite() && long > 0.0) {
        return (1, 1);
    }
    let side = |value: f64| {
        ((value / long * f64::from(BRUSH_RASTER_LONG)).round() as u32).clamp(1, BRUSH_RASTER_LONG)
    };
    (side(width), side(height))
}

/// A brush mask's weight over the as-shot frame, a byte per texel, rows
/// top to bottom.
#[derive(Clone, PartialEq, Eq)]
pub struct BrushRaster {
    pub width: u32,
    pub height: u32,
    pub texels: Vec<u8>,
}

impl std::fmt::Debug for BrushRaster {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BrushRaster")
            .field("width", &self.width)
            .field("height", &self.height)
            .finish_non_exhaustive()
    }
}

impl BrushRaster {
    pub fn bytes(&self) -> usize {
        self.texels.len()
    }

    /// The bilinear weight at texel coordinates `(x, y)` (texel centres
    /// at `.5`), clamped at the edges: `mask.wgsl`'s `brush_weight`.
    pub fn sample(&self, x: f64, y: f64) -> f32 {
        let (u, v) = (x - 0.5, y - 0.5);
        let (fu, fv) = (u.floor(), v.floor());
        let (tx, ty) = ((u - fu) as f32, (v - fv) as f32);
        let column = |value: f64| value.clamp(0.0, f64::from(self.width - 1)) as usize;
        let row = |value: f64| value.clamp(0.0, f64::from(self.height - 1)) as usize;
        let (x0, x1) = (column(fu), column(fu + 1.0));
        let (y0, y1) = (row(fv), row(fv + 1.0));
        let stride = self.width as usize;
        let at = |x: usize, y: usize| f32::from(self.texels[y * stride + x]) / 255.0;
        let top = at(x0, y0) + (at(x1, y0) - at(x0, y0)) * tx;
        let bottom = at(x0, y1) + (at(x1, y1) - at(x0, y1)) * tx;
        top + (bottom - top) * ty
    }
}

/// A stroke on a raster: its points in texels and its dab.
struct Dabs {
    points: Vec<(f32, f32)>,
    radius: f32,
    inner: f32,
    flow: f32,
    erase: bool,
}

impl Dabs {
    fn new(stroke: &BrushStroke, size: (u32, u32)) -> Self {
        let (width, height) = (size.0 as f32, size.1 as f32);
        let long = width.max(height);
        let radius = (stroke.radius * long).max(0.5);
        Self {
            points: stroke
                .points
                .iter()
                .map(|&point| {
                    let (x, y) = BrushStroke::fraction(point);
                    (x * width, y * height)
                })
                .collect(),
            radius,
            inner: radius * (1.0 - stroke.feather / 100.0),
            flow: stroke.flow / 100.0,
            erase: stroke.erase,
        }
    }

    fn falloff(&self, distance: f32) -> f32 {
        if distance >= self.radius {
            0.0
        } else if distance <= self.inner {
            1.0
        } else {
            let t = (self.radius - distance) / (self.radius - self.inner);
            t * t * (3.0 - 2.0 * t)
        }
    }

    /// The texels `[x0, y0, x1, y1)` segment `a`–`b` reaches.
    fn reach(&self, a: (f32, f32), b: (f32, f32), size: (u32, u32)) -> Option<[usize; 4]> {
        let x0 = (a.0.min(b.0) - self.radius).floor().max(0.0);
        let y0 = (a.1.min(b.1) - self.radius).floor().max(0.0);
        let x1 = (a.0.max(b.0) + self.radius).ceil().min(size.0 as f32);
        let y1 = (a.1.max(b.1) + self.radius).ceil().min(size.1 as f32);
        (x0 < x1 && y0 < y1).then_some([x0 as usize, y0 as usize, x1 as usize, y1 as usize])
    }

    /// Raises `coverage` (a full raster) to segment `a`–`b`'s falloff;
    /// returns the texels it reached.
    fn cover(
        &self,
        coverage: &mut [f32],
        a: (f32, f32),
        b: (f32, f32),
        size: (u32, u32),
    ) -> Option<[usize; 4]> {
        let reach = self.reach(a, b, size)?;
        let [x0, y0, x1, y1] = reach;
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let length = dx * dx + dy * dy;
        let stride = size.0 as usize;
        for y in y0..y1 {
            let py = y as f32 + 0.5;
            let row = &mut coverage[y * stride..(y + 1) * stride];
            for (x, value) in row.iter_mut().enumerate().take(x1).skip(x0) {
                let px = x as f32 + 0.5;
                let (ox, oy) = (px - a.0, py - a.1);
                let t = if length > 0.0 {
                    ((ox * dx + oy * dy) / length).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let (ex, ey) = (ox - t * dx, oy - t * dy);
                let weight = self.falloff((ex * ex + ey * ey).sqrt());
                if weight > *value {
                    *value = weight;
                }
            }
        }
        Some(reach)
    }

    /// The segments' texels: each point to the next, or the lone point.
    fn segments(&self) -> impl Iterator<Item = ((f32, f32), (f32, f32))> + '_ {
        let lone = (self.points.len() == 1).then(|| (self.points[0], self.points[0]));
        lone.into_iter()
            .chain(self.points.windows(2).map(|pair| (pair[0], pair[1])))
    }

    /// One accumulated weight with coverage `coverage` (before flow).
    fn composite(&self, weight: f32, coverage: f32) -> f32 {
        let coverage = coverage * self.flow;
        if self.erase {
            weight * (1.0 - coverage)
        } else {
            weight + coverage * (1.0 - weight)
        }
    }
}

fn union(a: Option<[usize; 4]>, b: [usize; 4]) -> [usize; 4] {
    match a {
        Some(a) => [
            a[0].min(b[0]),
            a[1].min(b[1]),
            a[2].max(b[2]),
            a[3].max(b[3]),
        ],
        None => b,
    }
}

fn quantised(weight: f32) -> u8 {
    (weight.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// The strokes' accumulated weights over a raster of `size`.
fn accumulated(strokes: &[&BrushStroke], size: (u32, u32)) -> Vec<f32> {
    let texels = size.0 as usize * size.1 as usize;
    let mut weights = vec![0.0_f32; texels];
    let mut coverage = vec![0.0_f32; texels];
    let stride = size.0 as usize;
    for stroke in strokes {
        let dabs = Dabs::new(stroke, size);
        let mut reached = None;
        for (a, b) in dabs.segments() {
            if let Some(reach) = dabs.cover(&mut coverage, a, b, size) {
                reached = Some(union(reached, reach));
            }
        }
        let Some([x0, y0, x1, y1]) = reached else {
            continue;
        };
        for y in y0..y1 {
            for index in y * stride + x0..y * stride + x1 {
                weights[index] = dabs.composite(weights[index], coverage[index]);
                coverage[index] = 0.0;
            }
        }
    }
    weights
}

/// Rasterises `strokes` (the committed ones; a live stroke is its
/// painter's) at `size`.
pub fn rasterise(strokes: BrushStrokes, size: (u32, u32)) -> BrushRaster {
    let weights = accumulated(&strokes.strokes(), size);
    BrushRaster {
        width: size.0,
        height: size.1,
        texels: weights.into_iter().map(quantised).collect(),
    }
}

/// A raster's identity: the committed strokes and the size.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct RasterId {
    chain: usize,
    size: (u32, u32),
}

#[derive(Default)]
struct RasterCache {
    /// Least recently used first.
    entries: Vec<(RasterId, Arc<BrushRaster>)>,
    bytes: usize,
}

impl RasterCache {
    fn get(&mut self, id: RasterId) -> Option<Arc<BrushRaster>> {
        let index = self.entries.iter().position(|(known, _)| *known == id)?;
        let entry = self.entries.remove(index);
        let raster = Arc::clone(&entry.1);
        self.entries.push(entry);
        Some(raster)
    }

    fn insert(&mut self, id: RasterId, raster: Arc<BrushRaster>) {
        if let Some(index) = self.entries.iter().position(|(known, _)| *known == id) {
            let (_, old) = self.entries.remove(index);
            self.bytes -= old.bytes();
        }
        self.bytes += raster.bytes();
        self.entries.push((id, raster));
        while self.bytes > BRUSH_CACHE_BYTES && self.entries.len() > 1 {
            let (_, old) = self.entries.remove(0);
            self.bytes -= old.bytes();
        }
    }
}

fn raster_cache() -> &'static Mutex<RasterCache> {
    static CACHE: OnceLock<Mutex<RasterCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(RasterCache::default()))
}

type LiveRasters = HashMap<u64, Arc<BrushRaster>>;

fn live_rasters() -> &'static Mutex<LiveRasters> {
    static LIVE: OnceLock<Mutex<LiveRasters>> = OnceLock::new();
    LIVE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// The memory the cached rasters take, and how many there are.
pub fn cached_raster_bytes() -> (usize, usize) {
    let cache = raster_cache()
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    (cache.bytes, cache.entries.len())
}

/// The raster of `strokes` at `size`: a live stroke's latest step from its
/// painter, else the cached raster, rasterised on a miss.
pub fn brush_raster(strokes: BrushStrokes, size: (u32, u32)) -> Arc<BrushRaster> {
    if let Some(live) = strokes.live {
        let painted = live_rasters()
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&live.id)
            .cloned();
        if let Some(raster) = painted.filter(|raster| (raster.width, raster.height) == size) {
            return raster;
        }
    }
    let id = RasterId {
        chain: address(strokes.chain),
        size,
    };
    if let Some(raster) = raster_cache()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(id)
    {
        return raster;
    }
    let raster = Arc::new(rasterise(strokes.committed(), size));
    raster_cache()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(id, Arc::clone(&raster));
    raster
}

/// Which raster a brush mask samples: its strokes at a size.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RasterKey {
    pub strokes: BrushStrokes,
    pub size: (u32, u32),
}

impl RasterKey {
    /// FNV-1a over the strokes' hash and the size.
    pub fn hash(&self) -> u64 {
        fnv(
            fnv(self.strokes.hash(), &self.size.0.to_le_bytes()),
            &self.size.1.to_le_bytes(),
        )
    }

    pub fn raster(&self) -> Arc<BrushRaster> {
        brush_raster(self.strokes, self.size)
    }
}

thread_local! {
    /// The rasters this thread sampled last, so a CPU pass reaches the
    /// shared cache once per mask rather than per pixel.
    static SAMPLED: RefCell<Vec<(u64, RasterKey, Weak<BrushRaster>)>> =
        const { RefCell::new(Vec::new()) };
}

/// A brush mask resolved into the frame the final pass evaluates: its
/// raster and the map from that frame's pixels to texel coordinates
/// (`[a, b, c, d, e, f]`: `x' = a·x + b·y + e`, `y' = c·x + d·y + f`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BrushField {
    pub key: RasterKey,
    pub to_raster: [f64; 6],
}

impl BrushField {
    /// The field of `strokes` over an as-shot frame of `as_shot` pixels
    /// mapped into the evaluated frame by `affine` (as
    /// [`crate::LocalMask::field`]).
    pub fn new(strokes: BrushStrokes, as_shot: (f64, f64), affine: [f64; 6]) -> Option<Self> {
        let size = raster_size(as_shot);
        let [a, b, c, d, e, f] = affine;
        let determinant = a * d - b * c;
        if !(determinant.is_finite() && determinant != 0.0) {
            return None;
        }
        // The inverse of `affine`, then as-shot pixels to texels.
        let (ia, ib, ic, id) = (
            d / determinant,
            -b / determinant,
            -c / determinant,
            a / determinant,
        );
        let (ie, if_) = (-(ia * e + ib * f), -(ic * e + id * f));
        let sx = f64::from(size.0) / as_shot.0;
        let sy = f64::from(size.1) / as_shot.1;
        Some(Self {
            key: RasterKey { strokes, size },
            to_raster: [ia * sx, ib * sx, ic * sy, id * sy, ie * sx, if_ * sy],
        })
    }

    /// The texel coordinates of a frame point.
    pub fn texel(&self, point: (f64, f64)) -> (f64, f64) {
        let [a, b, c, d, e, f] = self.to_raster;
        (a * point.0 + b * point.1 + e, c * point.0 + d * point.1 + f)
    }

    /// The weight at a frame point.
    pub fn sample(&self, point: (f64, f64)) -> f32 {
        let (x, y) = self.texel(point);
        let hash = self.key.hash();
        SAMPLED.with(|sampled| {
            let mut sampled = sampled.borrow_mut();
            if let Some(raster) = sampled
                .iter()
                .find(|(known, key, _)| *known == hash && *key == self.key)
                .and_then(|(_, _, raster)| raster.upgrade())
            {
                return raster.sample(x, y);
            }
            let raster = self.key.raster();
            sampled.retain(|(known, _, raster)| *known != hash && raster.strong_count() > 0);
            if sampled.len() >= 2 * crate::local::MAX_MASKS {
                sampled.remove(0);
            }
            sampled.push((hash, self.key, Arc::downgrade(&raster)));
            raster.sample(x, y)
        })
    }

    /// `mask.wgsl`'s first three vec4s for kind 3: `[e, f, a, b]`, `[c, d,
    /// layer, 3]` and `[width, height, invert, 0]` (the caller sets the
    /// layer, and `[11]` when bounded).
    pub fn uniform(&self, invert: bool) -> [f32; 12] {
        let [a, b, c, d, e, f] = self.to_raster.map(|value| value as f32);
        [
            e,
            f,
            a,
            b,
            c,
            d,
            0.0,
            3.0,
            self.key.size.0 as f32,
            self.key.size.1 as f32,
            f32::from(u8::from(invert)),
            0.0,
        ]
    }
}

/// Where a brush mask's layer index sits in its [`BrushField::uniform`].
pub const BRUSH_LAYER_FLOAT: usize = 6;

static NEXT_PAINTER: AtomicU64 = AtomicU64::new(1);

/// One stroke being painted over a brush mask's strokes: keeps the
/// committed strokes' accumulated weights and the new stroke's coverage,
/// and updates the raster where each new segment reaches.
pub struct BrushPainter {
    chain: BrushStrokes,
    stroke: BrushStroke,
    size: (u32, u32),
    base: Vec<f32>,
    coverage: Vec<f32>,
    texels: Vec<u8>,
    id: u64,
    generation: u64,
    /// The texels the stroke reached, `[x0, y0, x1, y1)`.
    reached: Option<[usize; 4]>,
    /// The last point kept, in texels.
    last: Option<(f32, f32)>,
}

impl std::fmt::Debug for BrushPainter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BrushPainter")
            .field("chain", &self.chain)
            .field("points", &self.stroke.points.len())
            .field("generation", &self.generation)
            .finish_non_exhaustive()
    }
}

impl BrushPainter {
    /// A stroke of radius, feather, flow and erase as `dab` (its points
    /// ignored) over `strokes` on an as-shot frame of `as_shot` pixels.
    pub fn new(strokes: BrushStrokes, as_shot: (f64, f64), dab: BrushStroke) -> Self {
        let chain = strokes.committed();
        let size = raster_size(as_shot);
        let base = accumulated(&chain.strokes(), size);
        let stroke = BrushStroke {
            points: vec![[0, 0]],
            ..dab
        }
        .sanitized()
        .map(|stroke| BrushStroke {
            points: Vec::new(),
            ..stroke
        })
        .expect("a stroke with a point");
        Self {
            chain,
            texels: base.iter().copied().map(quantised).collect(),
            coverage: vec![0.0; base.len()],
            base,
            stroke,
            size,
            id: NEXT_PAINTER.fetch_add(1, Ordering::Relaxed),
            generation: 0,
            reached: None,
            last: None,
        }
    }

    /// The texels this painter keeps: two `f32` planes and the raster.
    pub fn bytes(&self) -> usize {
        self.base.len() * 4 + self.coverage.len() * 4 + self.texels.len()
    }

    /// Paints to `point` (as-shot fractions): a point within a quarter
    /// radius of the last kept one is skipped. Returns the strokes with
    /// the live stroke over them, or `None` when nothing changed.
    pub fn paint(&mut self, point: (f32, f32)) -> Option<BrushStrokes> {
        if self.stroke.points.len() >= MAX_STROKE_POINTS {
            return None;
        }
        let grid = BrushStroke::grid(point.0, point.1);
        let (fx, fy) = BrushStroke::fraction(grid);
        let at = (fx * self.size.0 as f32, fy * self.size.1 as f32);
        let dabs = Dabs::new(&self.stroke, self.size);
        if let Some(last) = self.last {
            let spacing = (dabs.radius * 0.25).max(1.0);
            if (at.0 - last.0).hypot(at.1 - last.1) < spacing {
                return None;
            }
        }
        let from = self.last.unwrap_or(at);
        self.stroke.points.push(grid);
        self.last = Some(at);
        if let Some(reach) = dabs.cover(&mut self.coverage, from, at, self.size) {
            self.reached = Some(union(self.reached, reach));
            let [x0, y0, x1, y1] = reach;
            let stride = self.size.0 as usize;
            for y in y0..y1 {
                for index in y * stride + x0..y * stride + x1 {
                    self.texels[index] =
                        quantised(dabs.composite(self.base[index], self.coverage[index]));
                }
            }
        }
        Some(self.publish())
    }

    fn publish(&mut self) -> BrushStrokes {
        self.generation += 1;
        let raster = Arc::new(BrushRaster {
            width: self.size.0,
            height: self.size.1,
            texels: self.texels.clone(),
        });
        live_rasters()
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(self.id, raster);
        self.live()
    }

    /// The strokes with the live stroke over them, as last painted.
    pub fn live(&self) -> BrushStrokes {
        let bounds =
            (!self.stroke.erase)
                .then_some(self.reached)
                .flatten()
                .map(|[x0, y0, x1, y1]| {
                    let (width, height) = (self.size.0 as f32, self.size.1 as f32);
                    [
                        x0 as f32 / width,
                        y0 as f32 / height,
                        x1 as f32 / width,
                        y1 as f32 / height,
                    ]
                });
        self.chain.with_live(LiveStroke {
            id: self.id,
            generation: self.generation,
            bounds,
        })
    }

    /// The stroke so far.
    pub fn stroke(&self) -> &BrushStroke {
        &self.stroke
    }

    /// Ends the stroke: the strokes with it committed (unchanged without
    /// points), their raster cached as painted.
    pub fn finish(mut self) -> BrushStrokes {
        let stroke = std::mem::replace(
            &mut self.stroke,
            BrushStroke {
                points: Vec::new(),
                radius: 0.0,
                feather: 0.0,
                flow: 0.0,
                erase: false,
            },
        );
        let strokes = self.chain.with(stroke);
        if strokes != self.chain {
            let texels = std::mem::take(&mut self.texels);
            raster_cache()
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(
                    RasterId {
                        chain: address(strokes.chain),
                        size: self.size,
                    },
                    Arc::new(BrushRaster {
                        width: self.size.0,
                        height: self.size.1,
                        texels,
                    }),
                );
        }
        strokes
    }
}

impl Drop for BrushPainter {
    fn drop(&mut self) {
        live_rasters()
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AS_SHOT: (f64, f64) = (6000.0, 4000.0);

    fn stroke(
        points: &[(f32, f32)],
        radius: f32,
        feather: f32,
        flow: f32,
        erase: bool,
    ) -> BrushStroke {
        BrushStroke {
            points: points
                .iter()
                .map(|&(x, y)| BrushStroke::grid(x, y))
                .collect(),
            radius,
            feather,
            flow,
            erase,
        }
    }

    fn sweep() -> BrushStroke {
        stroke(
            &[(0.2, 0.3), (0.35, 0.32), (0.5, 0.4), (0.6, 0.55)],
            0.04,
            50.0,
            100.0,
            false,
        )
    }

    #[test]
    fn equal_strokes_intern_to_one_handle() {
        let a = BrushStrokes::new([sweep(), stroke(&[(0.7, 0.7)], 0.05, 0.0, 60.0, false)]);
        let b = BrushStrokes::new([sweep(), stroke(&[(0.7, 0.7)], 0.05, 0.0, 60.0, false)]);
        assert_eq!(a, b);
        assert_eq!(a.hash(), b.hash());
        assert_eq!(a.len(), 2);
        let c = BrushStrokes::new([sweep(), stroke(&[(0.7, 0.7)], 0.05, 0.0, 61.0, false)]);
        assert_ne!(a, c);
        assert_ne!(a.hash(), c.hash());
        assert_eq!(a.strokes()[0], &sweep());
        // Nothing new is kept: every stroke of an equal list is the same
        // interned node. (Not `interned_bytes()`, which other tests move
        // in parallel.)
        let again = BrushStrokes::new([sweep(), stroke(&[(0.7, 0.7)], 0.05, 0.0, 60.0, false)]);
        assert_eq!(again.strokes().len(), 2);
        for (kept, again) in a.strokes().into_iter().zip(again.strokes()) {
            assert!(std::ptr::eq(kept, again), "nothing new is kept");
        }
        assert!(!std::ptr::eq(a.strokes()[1], c.strokes()[1]));
        assert!(
            std::ptr::eq(a.strokes()[0], c.strokes()[0]),
            "c shares a's first node"
        );
        assert!(BrushStrokes::EMPTY.is_empty());
        assert_eq!(
            BrushStrokes::EMPTY.with(stroke(&[], 0.1, 0.0, 100.0, false)),
            BrushStrokes::EMPTY
        );
    }

    #[test]
    fn strokes_are_sanitised() {
        let wild = BrushStroke {
            points: vec![[1, 2]],
            radius: f32::NAN,
            feather: 300.0,
            flow: -4.0,
            erase: false,
        };
        let clean = wild.sanitized().expect("a point");
        assert_eq!(clean.radius, BrushStroke::DEFAULT_RADIUS);
        assert_eq!(clean.feather, 100.0);
        assert_eq!(clean.flow, 0.0);
        assert_eq!(BrushStroke::grid(-1.0, 2.0), [0, 65535]);
        assert_eq!(BrushStroke::grid(f32::NAN, 0.5), [0, 32768]);
    }

    #[test]
    fn a_dab_is_full_inside_and_falls_to_nothing_at_its_radius() {
        let size = raster_size(AS_SHOT);
        assert_eq!(size, (2048, 1365));
        let dab = stroke(&[(0.5, 0.5)], 0.05, 50.0, 100.0, false);
        let raster = rasterise(BrushStrokes::new([dab]), size);
        let centre = (1024.0, 682.5);
        assert_eq!(raster.sample(centre.0, centre.1), 1.0);
        let radius = 0.05 * 2048.0;
        assert_eq!(raster.sample(centre.0 + radius * 0.4, centre.1), 1.0);
        let half = raster.sample(centre.0 + radius * 0.75, centre.1);
        assert!((half - 0.5).abs() < 0.02, "{half}");
        assert_eq!(raster.sample(centre.0 + radius + 1.0, centre.1), 0.0);
        assert_eq!(raster.sample(10.0, 10.0), 0.0);
    }

    #[test]
    fn flow_scales_a_stroke_which_does_not_build_up_over_itself() {
        let size = raster_size(AS_SHOT);
        let there_and_back = stroke(
            &[(0.3, 0.5), (0.7, 0.5), (0.3, 0.5)],
            0.03,
            0.0,
            40.0,
            false,
        );
        let raster = rasterise(BrushStrokes::new([there_and_back]), size);
        let middle = raster.sample(1024.0, 682.5);
        assert_eq!(middle, quantised(0.4) as f32 / 255.0);
        // A second stroke lays over the first.
        let twice = BrushStrokes::new([
            stroke(&[(0.3, 0.5), (0.7, 0.5)], 0.03, 0.0, 40.0, false),
            stroke(&[(0.3, 0.5), (0.7, 0.5)], 0.03, 0.0, 40.0, false),
        ]);
        let raster = rasterise(twice, size);
        assert_eq!(raster.sample(1024.0, 682.5), quantised(0.64) as f32 / 255.0);
    }

    #[test]
    fn erasing_takes_coverage_away() {
        let size = raster_size(AS_SHOT);
        let strokes = BrushStrokes::new([
            stroke(&[(0.2, 0.5), (0.8, 0.5)], 0.05, 0.0, 100.0, false),
            stroke(&[(0.5, 0.2), (0.5, 0.8)], 0.02, 0.0, 100.0, true),
        ]);
        let raster = rasterise(strokes, size);
        assert_eq!(raster.sample(1024.0, 682.5), 0.0);
        assert_eq!(raster.sample(600.0, 682.5), 1.0);
        let bounds = strokes.bounds(AS_SHOT).expect("bounds");
        let reach = 0.05 * 6000.0;
        assert!((bounds[0] - (1200.0 - reach)).abs() < 0.1);
        assert!((bounds[2] - (4800.0 + reach)).abs() < 0.1);
        assert!(
            (bounds[1] - (2000.0 - reach)).abs() < 0.1,
            "erasers do not widen it"
        );
        let only_erased = BrushStrokes::new([stroke(&[(0.5, 0.5)], 0.02, 0.0, 100.0, true)]);
        assert_eq!(only_erased.bounds(AS_SHOT), None);
    }

    /// Painting a stroke point by point makes, at every step and at the
    /// end, exactly the raster of its strokes rasterised afresh.
    #[test]
    fn painting_matches_rasterising_afresh() {
        let size = raster_size(AS_SHOT);
        let under = BrushStrokes::new([
            sweep(),
            stroke(&[(0.55, 0.45), (0.62, 0.5)], 0.03, 20.0, 70.0, false),
        ]);
        for erase in [false, true] {
            let dab = stroke(&[], 0.025, 60.0, 80.0, erase);
            let mut painter = BrushPainter::new(under, AS_SHOT, dab.clone());
            let path = [
                (0.4, 0.2),
                (0.45, 0.3),
                (0.5, 0.42),
                (0.58, 0.47),
                (0.7, 0.5),
            ];
            for (step, &point) in path.iter().enumerate() {
                let live = painter.paint(point).expect("a new point");
                assert_eq!(
                    live.live().map(|live| live.generation),
                    Some(step as u64 + 1)
                );
                let painted = brush_raster(live, size);
                let strokes = under.with(BrushStroke {
                    points: painter.stroke().points.clone(),
                    ..dab.clone()
                });
                assert_eq!(*painted, rasterise(strokes, size), "step {step}");
            }
            assert_eq!(
                painter.paint((0.7001, 0.5)),
                None,
                "too close to the last point"
            );
            let points = painter.stroke().points.clone();
            let finished = painter.finish();
            assert_eq!(finished.len(), 3);
            assert_eq!(finished.live(), None);
            assert_eq!(finished.strokes()[2].points, points);
            assert_eq!(*brush_raster(finished, size), rasterise(finished, size));
        }
    }

    #[test]
    fn a_painter_without_points_changes_nothing() {
        let under = BrushStrokes::new([sweep()]);
        let painter = BrushPainter::new(under, AS_SHOT, sweep());
        assert_eq!(painter.finish(), under);
    }

    #[test]
    fn a_field_maps_the_evaluated_frame_onto_texels() {
        let strokes = BrushStrokes::new([sweep()]);
        // A quarter turn clockwise: x' = h - y, y' = x on a 6000×4000 frame.
        let affine = [0.0, -1.0, 1.0, 0.0, 4000.0, 0.0];
        let field = BrushField::new(strokes, AS_SHOT, affine).expect("field");
        let (x, y) = field.texel((4000.0 - 2000.0, 3000.0));
        assert!(
            (x - 1024.0).abs() < 1e-9 && (y - 682.5).abs() < 1e-9,
            "{x} {y}"
        );
        let raster = rasterise(strokes, raster_size(AS_SHOT));
        assert_eq!(field.sample((4000.0 - 1600.0, 2100.0)), {
            let (x, y) = field.texel((4000.0 - 1600.0, 2100.0));
            raster.sample(x, y)
        });
        assert!(BrushField::new(strokes, AS_SHOT, [0.0; 6]).is_none());
    }
}
