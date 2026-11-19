// Visualise spots (#131): a composed display frame as a high-contrast map
// of its local luminance detail, where sensor dust stands out as rings.
// Mirrors `histogram::spot_visualise_rgb8` exactly (integer arithmetic).
//
// Each pixel's luminance code is compared with the sum of its 5 × 5
// neighbourhood (clamped at the frame's edges); the difference, scaled by
// the threshold's gain, is drawn as grey: detail white on black.

struct Visualise {
    // x: gain (1..), yzw: unused
    gain: vec4<u32>,
}

@group(0) @binding(0)
var<uniform> visualise: Visualise;

@group(1) @binding(0)
var frame: texture_2d<f32>;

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

fn luminance(at: vec2<i32>) -> i32 {
    let size = vec2<i32>(textureDimensions(frame));
    let clamped = clamp(at, vec2<i32>(0, 0), size - vec2<i32>(1, 1));
    let codes = vec3<i32>(round(textureLoad(frame, clamped, 0).rgb * 255.0));
    return (54 * codes.r + 183 * codes.g + 19 * codes.b + 128) >> 8u;
}

@fragment
fn fragment_main(input: VertexOutput) -> @location(0) vec4<f32> {
    let pixel = vec2<i32>(floor(input.position.xy));
    var sum = 0;
    for (var dy = -2; dy <= 2; dy++) {
        for (var dx = -2; dx <= 2; dx++) {
            sum += luminance(pixel + vec2<i32>(dx, dy));
        }
    }
    let detail = u32(abs(25 * luminance(pixel) - sum));
    let code = min(255u, detail * visualise.gain.x / 25u);
    let grey = f32(code) / 255.0;
    return vec4<f32>(grey, grey, grey, 1.0);
}
