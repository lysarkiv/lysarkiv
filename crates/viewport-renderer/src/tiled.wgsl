// Composes RGBA16F level planes and tiles into one display frame.
//
// Every fragment maps through one global equation:
//   screen pixel -> developed (stored) pixel -> level pixel -> texel,
// so tiles of one level meet without seams, coarser layers drawn first show
// wherever finer tiles are missing, and a tile only writes fragments whose
// centre falls inside its core. The final pass applies exposure, the tone
// controls, the process's tone curve and the sRGB encoding (display.wgsl, prepended).

struct Frame {
    // stored.x = dot(row_x.xy, screen) + row_x.z
    row_x: vec4<f32>,
    // stored.y = dot(row_y.xy, screen) + row_y.z
    row_y: vec4<f32>,
    // x: final exposure scale
    final_pass: vec4<f32>,
    // the base tone curve (display.wgsl), disabled when curve_b.z is 0
    curve_a: vec4<f32>,
    curve_b: vec4<f32>,
    // screen clip rectangle (x0, y0, x1, y1): the crop
    clip: vec4<f32>,
    // the tone controls (display.wgsl), disabled when tone_b.w is 0
    tone_a: vec4<f32>,
    tone_b: vec4<f32>,
}

struct Draw {
    // x: level pixels per stored pixel, yz: stored point at level (0, 0),
    // w: supersamples per axis
    level: vec4<f32>,
    // xy: level coordinate of texel (0, 0), zw: texture size
    texels: vec4<f32>,
    // core rectangle in level coordinates (x0, y0, x1, y1)
    core: vec4<f32>,
    // A 3x3 colour correction on scene-linear RGB (one row per vector, xyz),
    // applied when correction[0].w is 1: a plane developed under an earlier
    // white balance shown under the current one until it is redeveloped.
    correction: array<vec4<f32>, 3>,
}

@group(0) @binding(0)
var<uniform> frame: Frame;

@group(0) @binding(1)
var<uniform> draw: Draw;

@group(1) @binding(0)
var plane: texture_2d<f32>;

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

fn level_at(screen: vec2<f32>) -> vec2<f32> {
    let stored = vec2<f32>(
        dot(frame.row_x.xy, screen) + frame.row_x.z,
        dot(frame.row_y.xy, screen) + frame.row_y.z,
    );
    return (stored - draw.level.yz) * draw.level.x;
}

fn texel(coordinate: vec2<i32>) -> vec3<f32> {
    let last = vec2<i32>(draw.texels.zw) - vec2<i32>(1);
    return textureLoad(plane, clamp(coordinate, vec2<i32>(0), last), 0).rgb;
}

fn bilinear(level: vec2<f32>) -> vec3<f32> {
    let position = level - draw.texels.xy - vec2<f32>(0.5);
    let base = floor(position);
    let weight = position - base;
    let origin = vec2<i32>(base);
    let top = mix(texel(origin), texel(origin + vec2<i32>(1, 0)), weight.x);
    let bottom = mix(
        texel(origin + vec2<i32>(0, 1)),
        texel(origin + vec2<i32>(1, 1)),
        weight.x,
    );
    return mix(top, bottom, weight.y);
}

@fragment
fn fragment_main(input: VertexOutput) -> @location(0) vec4<f32> {
    if any(input.position.xy < frame.clip.xy) || any(input.position.xy >= frame.clip.zw) {
        discard;
    }
    let centre = level_at(input.position.xy);
    if any(centre < draw.core.xy) || any(centre >= draw.core.zw) {
        discard;
    }
    let samples = u32(draw.level.w);
    let corner = floor(input.position.xy);
    var sum = vec3<f32>(0.0);
    for (var j = 0u; j < samples; j = j + 1u) {
        for (var i = 0u; i < samples; i = i + 1u) {
            let offset = (vec2<f32>(f32(i), f32(j)) + vec2<f32>(0.5)) / f32(samples);
            sum = sum + bilinear(level_at(corner + offset));
        }
    }
    var linear = sum / f32(samples * samples);
    if draw.correction[0].w != 0.0 {
        linear = vec3<f32>(
            dot(draw.correction[0].xyz, linear),
            dot(draw.correction[1].xyz, linear),
            dot(draw.correction[2].xyz, linear),
        );
    }
    let adjusted = adjust(linear * frame.final_pass.x, frame.tone_a, frame.tone_b);
    return vec4<f32>(display(adjusted, frame.curve_a, frame.curve_b), 1.0);
}
