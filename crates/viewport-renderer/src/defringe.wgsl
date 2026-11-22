// Lens ▸ Defringe (#173), the spatial stage's pre-pass: image-domain's
// `DefringeKernel` operation for operation. The row pass writes, per
// pixel, the band's maximum and minimum of ℓ = log2(Y⁺ + floor) and the
// protection window's in-range weight and in-range weighted relative
// chroma length (`rows_a`), and the band's out-of-range weighted relative
// chroma and weight (`rows_b`); the column pass sums them down the
// windows and moves an in-range pixel's chroma towards the target. The
// windows' weights are separable products. Taps outside the plane are
// dropped.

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
    // The protection's w'[0..=8] by distance, its radius and the excess
    // gate's edges.
    protect: array<vec4<f32>, 3>,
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

fn protect_tap(t: i32) -> f32 {
    let i = u32(abs(t));
    return defringe.protect[i / 4u][i % 4u];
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

// The band's and the protection's Σw along an axis of `length` pixels at
// `at`: their taps inside it. Both windows' weights are separable.
fn weights(at: i32, length: i32, radius: i32, reach: i32) -> vec2<f32> {
    var weights = vec2<f32>(0.0);
    for (var t = -reach; t <= reach; t++) {
        let q = at + t;
        if q >= 0 && q < length {
            weights.y += protect_tap(t);
            if abs(t) <= radius {
                weights.x += tap(t);
            }
        }
    }
    return weights;
}

@fragment
fn rows_main(input: VertexOutput) -> Rows {
    let p = vec2<i32>(input.position.xy);
    let width = i32(textureDimensions(plane).x);
    let radius = i32(defringe.taps[1].w);
    let reach = i32(defringe.protect[2].y);
    let floor = defringe.green.w;
    var high = -3.0e38;
    var low = 3.0e38;
    var strength = 0.0;
    var member = 0.0;
    var chroma = vec3<f32>(0.0);
    var outside = 0.0;
    for (var t = -reach; t <= reach; t++) {
        let q = p.x + t;
        if q < 0 || q >= width {
            continue;
        }
        let rgb = textureLoad(plane, vec2<i32>(q, p.y), 0).rgb;
        let m = membership(rgb);
        let in_any = max(m.x, m.y);
        let luma_signed = dot(LUMA, rgb);
        let luma = max(luma_signed, 0.0);
        let scale = 1.0 / (luma + floor);
        let relative = (rgb - vec3<f32>(luma_signed)) * scale;
        let weighted = protect_tap(t) * in_any;
        strength += weighted * length(relative);
        member += weighted;
        if abs(t) > radius {
            continue;
        }
        let log_luma = log2(luma + floor);
        let w = tap(t);
        let out = w * (1.0 - in_any);
        high = max(high, log_luma);
        low = min(low, log_luma);
        chroma += out * relative;
        outside += out;
    }
    var rows: Rows;
    rows.a = vec4<f32>(high, low, strength, member);
    rows.b = vec4<f32>(chroma, outside);
    return rows;
}

@fragment
fn columns_main(input: VertexOutput) -> @location(0) vec4<f32> {
    let p = vec2<i32>(input.position.xy);
    let size = vec2<i32>(textureDimensions(plane));
    let radius = i32(defringe.taps[1].w);
    let reach = i32(defringe.protect[2].y);
    let rgb = textureLoad(plane, p, 0).rgb;
    let m = membership(rgb);
    let pull = min(defringe.purple.x * m.x + defringe.green.x * m.y, 1.0);
    if pull <= 0.0 {
        return vec4<f32>(rgb, 1.0);
    }
    var high = -3.0e38;
    var low = 3.0e38;
    var strength = 0.0;
    var member = 0.0;
    var chroma = vec3<f32>(0.0);
    var outside = 0.0;
    for (var t = -reach; t <= reach; t++) {
        let q = p.y + t;
        if q < 0 || q >= size.y {
            continue;
        }
        let a = textureLoad(rows_a, vec2<i32>(p.x, q), 0);
        strength += protect_tap(t) * a.z;
        member += protect_tap(t) * a.w;
        if abs(t) > radius {
            continue;
        }
        let b = textureLoad(rows_b, vec2<i32>(p.x, q), 0);
        let w = tap(t);
        high = max(high, a.x);
        low = min(low, a.y);
        chroma += w * b.xyz;
        outside += w * b.w;
    }
    let weight = weights(p.x, size.x, radius, reach) * weights(p.y, size.y, radius, reach);
    let edge = ramp(defringe.gates.x, defringe.gates.y, high - low);
    let floor = defringe.green.w;
    let luma_signed = dot(LUMA, rgb);
    let luma = max(luma_signed, 0.0);
    let own = (rgb - vec3<f32>(luma_signed)) / (luma + floor);
    let own_norm = length(own);
    // An object fills much of the wider window, and the pixel is no more
    // colourful than the object's in-range pixels on average.
    let excess = own_norm * member / max(strength, 1e-30);
    let object = ramp(defringe.gates.z, defringe.gates.w, member / weight.y)
        * (1.0 - ramp(defringe.protect[2].z, defringe.protect[2].w, excess));
    let amount = pull * edge * (1.0 - object);
    if amount <= 0.0 {
        return vec4<f32>(rgb, 1.0);
    }
    var goal = chroma / (outside + defringe.purple.w * weight.x);
    let goal_norm = length(goal);
    if goal_norm > own_norm {
        goal *= own_norm / goal_norm;
    }
    let out = rgb + amount * (goal * luma - (rgb - vec3<f32>(luma_signed)));
    return vec4<f32>(out, 1.0);
}
