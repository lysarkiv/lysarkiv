// Spot removal (#131): the GPU twin of image-domain's `spots` module.
//
// A spot is healed or cloned in two passes on one level: the ring pass
// writes the heal's boundary differences (the destination's surround less
// the source's, one texel per boundary sample), and the patch pass writes
// the spot's pixels and opacity over its bounds. A third pass blends
// patches over a plane. Every sample reads a context plane covering the
// level pixels around the destination or the source, clamped to the
// context, which is cut to the level's frame: the same clamping as the CPU
// twin's regions.

struct Spot {
    centre: vec2<f32>,
    source: vec2<f32>,
    radius: f32,
    feather: f32,
    opacity: f32,
    // 0: heal, 1: clone.
    mode: u32,
    // Level pixel of each context's texel (0, 0), and its size.
    dest_origin: vec2<i32>,
    dest_size: vec2<i32>,
    source_origin: vec2<i32>,
    source_size: vec2<i32>,
    // Level pixel of the patch's texel (0, 0).
    patch_origin: vec2<i32>,
    ring_count: u32,
    _padding: u32,
}

// Must match image-domain's RING_OFFSETS, RING_MEMBRANE_OFFSET and
// MEMBRANE_MIN_DISTANCE2.
const RING_INNER: f32 = 0.5;
const RING_OUTER: f32 = 1.5;
const RING_MEMBRANE_OFFSET: f32 = 1.0;
const MEMBRANE_MIN_DISTANCE2: f32 = 1.0e-4;
const TAU: f32 = 6.28318530717958647692;

@group(0) @binding(0)
var<uniform> spot: Spot;

@group(1) @binding(0)
var dest_plane: texture_2d<f32>;
@group(1) @binding(1)
var source_plane: texture_2d<f32>;
@group(1) @binding(2)
var ring: texture_2d<f32>;

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
}

@vertex
fn vertex_main(@builtin(vertex_index) index: u32) -> VertexOutput {
    let positions = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );
    var output: VertexOutput;
    output.position = vec4<f32>(positions[index], 0.0, 1.0);
    return output;
}

fn texel(plane: texture_2d<f32>, origin: vec2<i32>, size: vec2<i32>, at: vec2<i32>) -> vec3<f32> {
    let local = clamp(at - origin, vec2<i32>(0, 0), size - vec2<i32>(1, 1));
    return textureLoad(plane, local, 0).rgb;
}

// The bilinear sample at a level point (pixel centres at + 0.5), as
// image-domain's `Region::bilinear`.
fn bilinear(plane: texture_2d<f32>, origin: vec2<i32>, size: vec2<i32>, point: vec2<f32>) -> vec3<f32> {
    let f = point - vec2<f32>(0.5, 0.5);
    let base = floor(f);
    let t = f - base;
    let at = vec2<i32>(base);
    let a = texel(plane, origin, size, at);
    let b = texel(plane, origin, size, at + vec2<i32>(1, 0));
    let c = texel(plane, origin, size, at + vec2<i32>(0, 1));
    let d = texel(plane, origin, size, at + vec2<i32>(1, 1));
    let top = a + (b - a) * t.x;
    let bottom = c + (d - c) * t.x;
    return top + (bottom - top) * t.y;
}

fn direction(k: u32, n: u32) -> vec2<f32> {
    let angle = TAU * f32(k) / f32(n);
    return vec2<f32>(cos(angle), sin(angle));
}

fn dest_ring(k: u32, n: u32) -> vec3<f32> {
    let d = direction(k, n);
    let inner = bilinear(dest_plane, spot.dest_origin, spot.dest_size, spot.centre + d * (spot.radius + RING_INNER));
    let outer = bilinear(dest_plane, spot.dest_origin, spot.dest_size, spot.centre + d * (spot.radius + RING_OUTER));
    return 0.5 * (inner + outer);
}

fn source_ring(k: u32, n: u32) -> vec3<f32> {
    let d = direction(k, n);
    let inner = bilinear(source_plane, spot.source_origin, spot.source_size, spot.source + d * (spot.radius + RING_INNER));
    let outer = bilinear(source_plane, spot.source_origin, spot.source_size, spot.source + d * (spot.radius + RING_OUTER));
    return 0.5 * (inner + outer);
}

// One texel per boundary sample: destination less source.
@fragment
fn ring_main(input: VertexOutput) -> @location(0) vec4<f32> {
    let k = u32(input.position.x);
    let n = spot.ring_count;
    return vec4<f32>(dest_ring(k, n) - source_ring(k, n), 1.0);
}

fn alpha(distance: f32) -> f32 {
    let radius = spot.radius;
    if distance >= radius {
        return 0.0;
    }
    let inner = radius * (1.0 - spot.feather);
    var falloff = 1.0;
    if distance > inner {
        let t = (radius - distance) / (radius - inner);
        falloff = t * t * (3.0 - 2.0 * t);
    }
    return falloff * spot.opacity;
}

// The spot's pixel and opacity at each patch texel.
@fragment
fn patch_main(input: VertexOutput) -> @location(0) vec4<f32> {
    let pixel = vec2<i32>(input.position.xy) + spot.patch_origin;
    let q = vec2<f32>(pixel) + vec2<f32>(0.5, 0.5);
    let offset = q - spot.centre;
    let a = alpha(length(offset));
    if a <= 0.0 {
        return vec4<f32>(0.0);
    }
    let copied = bilinear(source_plane, spot.source_origin, spot.source_size, spot.source + offset);
    if spot.mode == 1u {
        return vec4<f32>(copied, a);
    }
    // The membrane: the boundary differences interpolated harmonically.
    let n = spot.ring_count;
    let rho = spot.radius + RING_MEMBRANE_OFFSET;
    var sum = vec3<f32>(0.0);
    var weights = 0.0;
    for (var k = 0u; k < n; k++) {
        let p = spot.centre + direction(k, n) * rho - q;
        let w = 1.0 / max(dot(p, p), MEMBRANE_MIN_DISTANCE2);
        sum += w * textureLoad(ring, vec2<i32>(i32(k), 0), 0).rgb;
        weights += w;
    }
    return vec4<f32>(max(copied + sum / weights, vec3<f32>(0.0)), a);
}
