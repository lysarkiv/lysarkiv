// Detail ▸ Noise Reduction ▸ Luminance (#321), the spatial stage's first
// pre-pass: image-domain's `NoiseReductionKernel` operation for operation.
// One pass: each pixel weighs its (2r + 1)² window by the separable
// Gaussian and by its distance in (ℓ, cr, cb) measured in noise
// deviations, averages ℓ, puts back Contrast's share of the residual and
// moves the pixel to the new luminance keeping its relative chroma. Taps
// outside the plane are dropped.

struct Noise {
    // The window's Gaussian by distance 0..=3.
    taps: vec4<f32>,
    // 1/σ of ℓ, cr and cb; then 1 / (3 · 2k²).
    inverse_noise: vec4<f32>,
    // Contrast, σ_ℓ, the radius and the mask preview flag.
    shape: vec4<f32>,
}

@group(0) @binding(0)
var<uniform> noise: Noise;

@group(1) @binding(0)
var plane: texture_2d<f32>;

const LUMA = vec3<f32>(0.2126, 0.7152, 0.0722);
const FLOOR: f32 = 0.01;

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
    return noise.taps[u32(abs(t))];
}

// (ℓ, cr, cb).
fn signal(rgb: vec3<f32>) -> vec3<f32> {
    let y = dot(LUMA, rgb);
    let base = max(y, 0.0) + FLOOR;
    return vec3<f32>(log2(base), (rgb.r - y) / base, (rgb.b - y) / base);
}

fn preview_linear(value: f32) -> f32 {
    let grey = clamp(value, 0.0, 1.0);
    if grey <= 0.04045 {
        return grey / 12.92;
    }
    return pow((grey + 0.055) / 1.055, 2.4);
}

@fragment
fn noise_main(input: VertexOutput) -> @location(0) vec4<f32> {
    let p = vec2<i32>(input.position.xy);
    let size = vec2<i32>(textureDimensions(plane));
    let reach = i32(noise.shape.z);
    let rgb = textureLoad(plane, p, 0).rgb;
    let s = signal(rgb);
    var sum = 0.0;
    var weights = 0.0;
    var spatial = 0.0;
    for (var dy = -reach; dy <= reach; dy++) {
        let qy = p.y + dy;
        if qy < 0 || qy >= size.y {
            continue;
        }
        let wy = tap(dy);
        for (var dx = -reach; dx <= reach; dx++) {
            let qx = p.x + dx;
            if qx < 0 || qx >= size.x {
                continue;
            }
            let o = signal(textureLoad(plane, vec2<i32>(qx, qy), 0).rgb);
            let ws = wy * tap(dx);
            let d = (o - s) * noise.inverse_noise.xyz;
            let w = ws * exp(-dot(d, d) * noise.inverse_noise.w);
            sum += w * o.x;
            weights += w;
            spatial += ws;
        }
    }
    let smoothed = sum / weights;
    let residual = s.x - smoothed;
    let kept = noise.shape.x * ramp(1.0, 3.0, abs(residual) / noise.shape.y);
    if noise.shape.w > 0.5 {
        let flat = 1.0 - 1.0 / spatial;
        var share = 0.0;
        if flat > 0.0 {
            share = clamp((1.0 - 1.0 / weights) / flat, 0.0, 1.0);
        }
        return vec4<f32>(vec3<f32>(preview_linear(share * (1.0 - kept))), 1.0);
    }
    let target_l = smoothed + kept * residual;
    let base = exp2(s.x);
    let delta = exp2(target_l) - base;
    let y = dot(LUMA, rgb);
    return vec4<f32>(rgb + delta * (vec3<f32>(1.0) + (rgb - vec3<f32>(y)) / base), 1.0);
}
