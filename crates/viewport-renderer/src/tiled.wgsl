// Composes RGBA16F level planes and tiles into one display frame.
//
// Every fragment maps through one global equation:
//   screen pixel -> developed (stored) pixel -> level pixel -> texel,
// where screen -> stored is affine, or (perspective and distortion, #121)
// a homography, the radial polynomial and then the affine rows: the port
// of image_domain::Warp::to_source. Points without a source map far
// outside every core, so nothing draws there.
// so tiles of one level meet without seams, coarser layers drawn first show
// wherever finer tiles are missing, and a tile only writes fragments whose
// centre falls inside its core. The final pass applies exposure, the tone
// controls, the process's tone curve, the sRGB encoding and the 3D LUT look
// (display.wgsl, prepended).

struct Frame {
    // stored.x = dot(row_x.xy, point) + row_x.z, where point is the screen
    // pixel, or the warped point when warp_w.w is 1
    row_x: vec4<f32>,
    // stored.y = dot(row_y.xy, point) + row_y.z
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
    // The warp's homography rows (xyz); warp_x.w: the squared radius past
    // which the radial map folds; warp_w.w: 1 when warped
    warp_x: vec4<f32>,
    warp_y: vec4<f32>,
    warp_w: vec4<f32>,
    // xyz: radial k1, k2, k3
    warp_k: vec4<f32>,
    // black & white (display.wgsl), disabled when bw_c.x is 0
    bw_a: vec4<f32>,
    bw_b: vec4<f32>,
    bw_c: vec4<f32>,
    // the 3D LUT look (display.wgsl), off when lut_a.x is 0: mode,
    // strength, size and the log input gain (`LookLut::uniform`)
    lut_a: vec4<f32>,
    lut_b: vec4<f32>,
    lut_c: vec4<f32>,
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

// The LUT's table (#81); a 2³ placeholder while there is none.
@group(0) @binding(2)
var lut_table: texture_3d<f32>;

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

const OUTSIDE: vec2<f32> = vec2<f32>(-1.0e9, -1.0e9);

fn stored_at(screen: vec2<f32>) -> vec2<f32> {
    var point = screen;
    if frame.warp_w.w != 0.0 {
        let p = vec3<f32>(screen, 1.0);
        let w = dot(frame.warp_w.xyz, p);
        if !(w > 0.0) {
            return OUTSIDE;
        }
        let n = vec2<f32>(dot(frame.warp_x.xyz, p), dot(frame.warp_y.xyz, p)) / w;
        let r2 = dot(n, n);
        if !(r2 <= frame.warp_x.w) {
            return OUTSIDE;
        }
        let k = frame.warp_k;
        point = n * (1.0 + r2 * (k.x + r2 * (k.y + r2 * k.z)));
    }
    return vec2<f32>(
        dot(frame.row_x.xy, point) + frame.row_x.z,
        dot(frame.row_y.xy, point) + frame.row_y.z,
    );
}

fn level_at(screen: vec2<f32>) -> vec2<f32> {
    return (stored_at(screen) - draw.level.yz) * draw.level.x;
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
    var count = 0u;
    for (var j = 0u; j < samples; j = j + 1u) {
        for (var i = 0u; i < samples; i = i + 1u) {
            let offset = (vec2<f32>(f32(i), f32(j)) + vec2<f32>(0.5)) / f32(samples);
            let stored = stored_at(corner + offset);
            // A warp's samples past the edge of its source are skipped,
            // so they cannot pick up whichever plane's edge texel.
            if stored.x > OUTSIDE.x {
                sum = sum + bilinear((stored - draw.level.yz) * draw.level.x);
                count = count + 1u;
            }
        }
    }
    if count == 0u {
        sum = bilinear(centre);
        count = 1u;
    }
    var linear = sum / f32(count);
    if draw.correction[0].w != 0.0 {
        linear = vec3<f32>(
            dot(draw.correction[0].xyz, linear),
            dot(draw.correction[1].xyz, linear),
            dot(draw.correction[2].xyz, linear),
        );
    }
    let grey = black_white(linear * frame.final_pass.x, frame.bw_a, frame.bw_b, frame.bw_c);
    let adjusted = adjust(grey, frame.tone_a, frame.tone_b);
    let encoded = display(adjusted, frame.curve_a, frame.curve_b);
    return vec4<f32>(look(lut_table, encoded, adjusted, frame.lut_a, frame.lut_b, frame.lut_c), 1.0);
}
