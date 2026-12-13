// Experimental #321 candidates, independently written from the equations
// cited in docs/tech/noise-reduction-evaluation.md. CPU twin: cpu.rs.
struct Params {
    // sigma_l, sigma_r-y, sigma_b-y, strength
    noise: vec4<f32>,
    // step, detail-band noise gain, unused, unused
    band: vec4<f32>,
}
@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var plane: texture_2d<f32>;
@group(0) @binding(2) var approximation: texture_2d<f32>;
@group(0) @binding(3) var accumulated: texture_2d<f32>;
const Y = vec3<f32>(0.2126, 0.7152, 0.0722);
const FLOOR = 0.01;

@vertex
fn vertex_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let positions = array<vec2<f32>, 3>(vec2<f32>(-1.0, -1.0), vec2<f32>(3.0, -1.0), vec2<f32>(-1.0, 3.0));
    return vec4<f32>(positions[i], 0.0, 1.0);
}
fn valid(p: vec2<i32>) -> bool {
    return all(p >= vec2<i32>(0)) && all(p < vec2<i32>(textureDimensions(plane)));
}
fn signal(p: vec2<i32>) -> vec3<f32> {
    let rgb = textureLoad(plane, p, 0).rgb;
    let luma = rgb.r * Y.r + rgb.g * Y.g + rgb.b * Y.b;
    let base = max(luma, 0.0) + FLOOR;
    return vec3<f32>(log2(base), (rgb.r - luma) / base, (rgb.b - luma) / base);
}
fn reconstruct(s: vec3<f32>) -> vec4<f32> {
    let base = exp2(s.x);
    let luma = base - FLOOR;
    let r = luma + s.y * base;
    let b = luma + s.z * base;
    return vec4<f32>(r, (luma - r * Y.r - b * Y.b) / Y.g, b, 1.0);
}
fn distance(a: vec3<f32>, b: vec3<f32>) -> f32 {
    let d = (a - b) / params.noise.xyz;
    return dot(d, d) / 3.0;
}

@fragment
fn bilateral(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let p = vec2<i32>(position.xy);
    let centre = signal(p);
    var sum = vec3<f32>(0.0);
    var weights = 0.0;
    for (var y = -3; y <= 3; y++) {
        for (var x = -3; x <= 3; x++) {
            let q = p + vec2<i32>(x, y);
            if valid(q) {
                let other = signal(q);
                let spatial = f32(x*x + y*y) / 8.0;
                let weight = exp(-spatial - distance(centre, other) / (2.0 * params.noise.w * params.noise.w));
                sum += weight * other;
                weights += weight;
            }
        }
    }
    return reconstruct(sum / weights);
}

@fragment
fn nlm(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let p = vec2<i32>(position.xy);
    var sum = vec3<f32>(0.0);
    var weights = 0.0;
    for (var y = -3; y <= 3; y++) {
        for (var x = -3; x <= 3; x++) {
            let q = p + vec2<i32>(x, y);
            if valid(q) {
                var d = 0.0;
                var count = 0.0;
                for (var py = -1; py <= 1; py++) {
                    for (var px = -1; px <= 1; px++) {
                        let offset = vec2<i32>(px, py);
                        if valid(p + offset) && valid(q + offset) {
                            d += distance(signal(p + offset), signal(q + offset));
                            count += 1.0;
                        }
                    }
                }
                let weight = exp(-max(d / count - 2.0, 0.0) / (params.noise.w * params.noise.w));
                sum += weight * signal(q);
                weights += weight;
            }
        }
    }
    return reconstruct(sum / weights);
}

struct Bands {
    @location(0) low: vec4<f32>,
    @location(1) kept: vec4<f32>,
}
@fragment
fn prepare(@builtin(position) position: vec4<f32>) -> Bands {
    return Bands(vec4<f32>(signal(vec2<i32>(position.xy)), 0.0), vec4<f32>(0.0));
}
@fragment
fn wavelet(@builtin(position) position: vec4<f32>) -> Bands {
    let p = vec2<i32>(position.xy);
    let step = i32(params.band.x);
    var sum = vec3<f32>(0.0);
    var weights = 0.0;
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            let q = p + vec2<i32>(x, y) * step;
            if valid(q) {
                let weight = f32((2 - abs(x)) * (2 - abs(y)));
                sum += weight * textureLoad(approximation, q, 0).rgb;
                weights += weight;
            }
        }
    }
    let low = sum / weights;
    let d = textureLoad(approximation, p, 0).rgb - low;
    let threshold = params.noise.xyz * params.noise.w * params.band.y;
    let kept = d * max(vec3<f32>(0.0), vec3<f32>(1.0) - threshold * threshold / max(d*d, vec3<f32>(1e-20)));
    return Bands(vec4<f32>(low, 0.0), vec4<f32>(textureLoad(accumulated, p, 0).rgb + kept, 0.0));
}
@fragment
fn finish(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let p = vec2<i32>(position.xy);
    return reconstruct(textureLoad(approximation, p, 0).rgb + textureLoad(accumulated, p, 0).rgb);
}
