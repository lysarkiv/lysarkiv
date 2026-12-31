// The whole-frame viewport pass. display.wgsl is prepended.

struct FrameParameters {
    sizes: vec4<u32>,
    exposure: vec4<f32>,
    // the base tone curve, disabled when curve_b.z is 0
    curve_a: vec4<f32>,
    curve_b: vec4<f32>,
    // the tone controls, disabled when tone_b.w is 0
    tone_a: vec4<f32>,
    tone_b: vec4<f32>,
    // black & white, disabled when bw_c.x is 0
    bw_a: vec4<f32>,
    bw_b: vec4<f32>,
    bw_c: vec4<f32>,
    // Calibration and the Colour Mixer (display.wgsl)
    colour: Colour,
}

@group(0) @binding(0)
var source_image: texture_2d<f32>;

@group(0) @binding(1)
var<uniform> params: FrameParameters;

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

fn sample_nearest(uv: vec2<f32>) -> vec3<f32> {
    let source_size = params.sizes.zw;
    let source = vec2<f32>(source_size);
    let pixel = min(vec2<u32>(floor(uv * source)), source_size - vec2<u32>(1u));
    return textureLoad(source_image, vec2<i32>(pixel), 0).rgb;
}

@fragment
fn fragment_main(input: VertexOutput) -> @location(0) vec4<f32> {
    let output = vec2<f32>(params.sizes.xy);
    let source = vec2<f32>(params.sizes.zw);
    let source_aspect = source.x / source.y;
    let output_aspect = output.x / output.y;
    var fit_size: vec2<f32>;
    if output_aspect > source_aspect {
        fit_size = vec2<f32>(output.y * source_aspect, output.y);
    } else {
        fit_size = vec2<f32>(output.x, output.x / source_aspect);
    }
    let offset = (output - fit_size) * 0.5;
    let uv = (input.position.xy - offset) / fit_size;
    if any(uv < vec2<f32>(0.0)) || any(uv >= vec2<f32>(1.0)) {
        return vec4<f32>(14.0 / 255.0, 15.0 / 255.0, 13.0 / 255.0, 1.0);
    }
    let exposed = sample_nearest(uv) * params.exposure.x;
    let signed = params.curve_b.w > 0.5;
    let calibrated = calibrate(exposed, params.colour, signed);
    let grey = black_white(calibrated, params.bw_a, params.bw_b, params.bw_c, signed);
    let mixed = colour_mix(grey, params.colour, signed);
    let adjusted = adjust(mixed, params.tone_a, params.tone_b, signed);
    return vec4<f32>(display(adjusted, params.curve_a, params.curve_b), 1.0);
}
