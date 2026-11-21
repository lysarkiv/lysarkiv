// Lens ▸ Defringe (#173), the spatial stage's pre-pass: image-domain's
// `DefringeKernel` operation for operation. The row pass writes, per
// pixel, the window's maximum and minimum of ℓ = log2(Y⁺ + floor), its
// weight and in-range weight (`rows_a`), and the out-of-range weighted
// relative chroma and weight (`rows_b`); the column pass sums them down the
// window and moves an in-range pixel's chroma towards the target. Taps
// outside the plane are dropped.

struct Defringe {
    // w[0..=6] by distance, then the radius.
    taps: array<vec4<f32>, 2>,
    // Strength, minimum and maximum hue; then the neutral pull.
    purple: vec4<f32>,
    // Strength, minimum and maximum hue; then the floor.
    green: vec4<f32>,
    // The edge gate's and the object protection's edges.
    gates: vec4<f32>,
    // The hue feather and the saturation gate's edges.
    shape: vec4<f32>,
}

@group(0) @binding(0)
var<uniform> defringe: Defringe;

@group(1) @binding(0)
var plane: texture_2d<f32>;

@group(2) @binding(0)
var rows_a: texture_2d<f32>;

@group(3) @binding(0)
var rows_b: texture_2d<f32>;

const LUMA = vec3<f32>(0.2126, 0.7152, 0.0722);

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

fn ramp(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = clamp((x - edge0) / (edge1 - edge0), 0.0, 1.0);
    return t * t * (3.0 - 2.0 * t);
}

fn tap(t: i32) -> f32 {
    let i = u32(abs(t));
    return defringe.taps[i / 4u][i % 4u];
}

fn hue_of(rgb: vec3<f32>, high: f32, delta: f32) -> f32 {
    var sixth: f32;
    if high == rgb.r {
        sixth = (rgb.g - rgb.b) / delta;
    } else if high == rgb.g {
        sixth = (rgb.b - rgb.r) / delta + 2.0;
    } else {
        sixth = (rgb.r - rgb.g) / delta + 4.0;
    }
    let hue = 60.0 * sixth;
    return select(hue, hue + 360.0, hue < 0.0);
}

fn hue_at(h: f32, low: f32, high: f32) -> f32 {
    let feather = defringe.shape.x;
    return ramp(low - feather, low, h) * (1.0 - ramp(high, high + feather, h));
}

fn in_range(hue: f32, colour: vec4<f32>) -> f32 {
    if colour.x <= 0.0 || colour.z == colour.y {
        return 0.0;
    }
    // A reversed range wraps through 0°.
    let high = select(colour.z, colour.z + 360.0, colour.z < colour.y);
    return max(
        max(hue_at(hue, colour.y, high), hue_at(hue - 360.0, colour.y, high)),
        hue_at(hue + 360.0, colour.y, high),
    );
}

// Membership in the purple and the green range.
fn membership(rgb: vec3<f32>) -> vec2<f32> {
    let high = max(max(rgb.r, rgb.g), rgb.b);
    let low = min(min(rgb.r, rgb.g), rgb.b);
    let delta = high - low;
    if high <= 0.0 || delta <= 0.0 {
        return vec2<f32>(0.0);
    }
    let saturation = ramp(defringe.shape.y, defringe.shape.z, delta / high);
    if saturation <= 0.0 {
        return vec2<f32>(0.0);
    }
    let hue = hue_of(rgb, high, delta);
    return vec2<f32>(
        in_range(hue, defringe.purple) * saturation,
        in_range(hue, defringe.green) * saturation,
    );
}

struct Rows {
    @location(0) a: vec4<f32>,
    @location(1) b: vec4<f32>,
}

@fragment
fn rows_main(input: VertexOutput) -> Rows {
    let p = vec2<i32>(input.position.xy);
    let width = i32(textureDimensions(plane).x);
    let radius = i32(defringe.taps[1].w);
    let floor = defringe.green.w;
    var high = -3.0e38;
    var low = 3.0e38;
    var weight = 0.0;
    var member = 0.0;
    var chroma = vec3<f32>(0.0);
    var outside = 0.0;
    for (var t = -radius; t <= radius; t++) {
        let q = p.x + t;
        if q < 0 || q >= width {
            continue;
        }
        let rgb = textureLoad(plane, vec2<i32>(q, p.y), 0).rgb;
        let luma_signed = dot(LUMA, rgb);
        let luma = max(luma_signed, 0.0);
        let m = membership(rgb);
        let scale = 1.0 / (luma + floor);
        let log_luma = log2(luma + floor);
        let in_any = max(m.x, m.y);
        let w = tap(t);
        let out = w * (1.0 - in_any);
        high = max(high, log_luma);
        low = min(low, log_luma);
        weight += w;
        member += w * in_any;
        chroma += out * ((rgb - vec3<f32>(luma_signed)) * scale);
        outside += out;
    }
    var rows: Rows;
    rows.a = vec4<f32>(high, low, weight, member);
    rows.b = vec4<f32>(chroma, outside);
    return rows;
}

@fragment
fn columns_main(input: VertexOutput) -> @location(0) vec4<f32> {
    let p = vec2<i32>(input.position.xy);
    let height = i32(textureDimensions(plane).y);
    let radius = i32(defringe.taps[1].w);
    let rgb = textureLoad(plane, p, 0).rgb;
    let m = membership(rgb);
    let pull = min(defringe.purple.x * m.x + defringe.green.x * m.y, 1.0);
    if pull <= 0.0 {
        return vec4<f32>(rgb, 1.0);
    }
    var high = -3.0e38;
    var low = 3.0e38;
    var weight = 0.0;
    var member = 0.0;
    var chroma = vec3<f32>(0.0);
    var outside = 0.0;
    for (var t = -radius; t <= radius; t++) {
        let q = p.y + t;
        if q < 0 || q >= height {
            continue;
        }
        let a = textureLoad(rows_a, vec2<i32>(p.x, q), 0);
        let b = textureLoad(rows_b, vec2<i32>(p.x, q), 0);
        let w = tap(t);
        high = max(high, a.x);
        low = min(low, a.y);
        weight += w * a.z;
        member += w * a.w;
        chroma += w * b.xyz;
        outside += w * b.w;
    }
    let edge = ramp(defringe.gates.x, defringe.gates.y, high - low);
    let protect = 1.0 - ramp(defringe.gates.z, defringe.gates.w, member / weight);
    let amount = pull * edge * protect;
    if amount <= 0.0 {
        return vec4<f32>(rgb, 1.0);
    }
    let floor = defringe.green.w;
    let luma_signed = dot(LUMA, rgb);
    let luma = max(luma_signed, 0.0);
    let own = (rgb - vec3<f32>(luma_signed)) / (luma + floor);
    var goal = chroma / (outside + defringe.purple.w * weight);
    let own_norm = length(own);
    let goal_norm = length(goal);
    if goal_norm > own_norm {
        goal *= own_norm / goal_norm;
    }
    let out = rgb + amount * (goal * luma - (rgb - vec3<f32>(luma_signed)));
    return vec4<f32>(out, 1.0);
}
