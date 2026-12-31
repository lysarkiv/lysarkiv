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
// (display.wgsl, prepended), with process 10's lens vignetting before
// exposure (#189) and the post-crop vignette (mask.wgsl, prepended): an
// exposure offset after exposure (#197), or, in its Paint style, last.
// Masked local adjustments (#198) add a local exposure before the post-crop
// vignette and their tone edits to the tone controls, per pixel. A camera
// profile (#254, profile.wgsl, prepended) maps the scene before exposure and
// adds its look and tone curve to the display step. The Tone Curve (#248)
// and Colour Grading (#267) follow on the display values. Film grain (#265)
// is last before the Masks tool's overlay, on the encoded values.

struct Frame {
    // stored.x = dot(row_x.xy, point) + row_x.z, where point is the screen
    // pixel, or the warped point when warp_w.w is 1
    row_x: vec4<f32>,
    // stored.y = dot(row_y.xy, point) + row_y.z
    row_y: vec4<f32>,
    // x: final exposure scale; y: 1 to encode Display P3 instead of sRGB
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
    // Lens ▸ Vignetting (#189, `image_domain::LensVignettingField`), on
    // when lens_c.w is 1: centre and axis scales in the stored frame;
    // power, midpoint, band and hardness; S(0), S(1) and the corner stops
    lens_a: vec4<f32>,
    lens_b: vec4<f32>,
    lens_c: vec4<f32>,
    // Effects ▸ Vignette (`image_domain::PostCropField`), on when
    // vignette_c.w is 1: the mask's centre and axis scales on screen;
    // exponent, transition centre and width, amount (stops for Exposure);
    // highlights, style (1 Exposure, 0 Paint) and the roll-off knee
    vignette_a: vec4<f32>,
    vignette_b: vec4<f32>,
    vignette_c: vec4<f32>,
    // x: the falloff view (`image_domain::FalloffPreview`): 0 off, 1 the
    // lens falloff, 2 the vignette's mask, in greys instead of the photo
    vignette_view: vec4<f32>,
    // Masked local adjustments (`image_domain::MaskFields::uniform`, #198):
    // x the count; the global Contrast, Highlights, Shadows and Saturation
    // in control units; six vec4s per mask (`mask_weight`'s four, then
    // [exposure, contrast, highlights, shadows] and [saturation, temperature,
    // tint, parts]); then each mask's further components (step 6), four
    // slots of five vec4s (`mask_weight`'s four and [mode, 0, 0, 0])
    masks_info: vec4<f32>,
    masks_global: vec4<f32>,
    masks: array<vec4<f32>, 96>,
    mask_parts: array<vec4<f32>, 320>,
    // The Masks tool's overlay (`image_domain::OverlayField::uniform`):
    // one mask (`mask_weight`'s four vec4s) tinted over the photo with the
    // display colour in overlay_tint, off while its alpha is 0; x of
    // overlay_info its further components' count, in overlay_parts
    overlay_mask: array<vec4<f32>, 4>,
    overlay_tint: vec4<f32>,
    overlay_info: vec4<f32>,
    overlay_parts: array<vec4<f32>, 20>,
    // Calibration and the Colour Mixer (display.wgsl, #249)
    colour: Colour,
    // The Tone Curve (#248, `image_domain::CurveTable`), on when
    // curves_info.x is 1: 257 samples of the composed red, green and blue
    // curves (and the master in w) at inputs 0, 1/256, …, 1
    curves_info: vec4<f32>,
    curves: array<vec4<f32>, 257>,
    // The camera profile (#254, `image_domain::ProfileStage::uniform`, in
    // profile.wgsl), on when profile[0].x is 1
    profile: array<vec4<f32>, 8>,
    // Colour Grading (#267, `image_domain::PreparedGrading::uniform`), on
    // when grading[3].w is 1
    grading: array<vec4<f32>, 4>,
    // Film grain (#265, `image_domain::GrainField::uniform`): [strength,
    // pitch, roughness, footprint (0: each pixel's own)], [seed low, seed
    // high, on, 0]; off when grain[1].z is 0
    grain: array<vec4<f32>, 2>,
    // The film stage (#479, `crate::film::FilmGeometry::uniform`): x of
    // film[0] the mode (0 off; 1 this pass writes the film's input, the
    // adjusted scene clipped to non-negative; 2 the film's output in
    // film_plane takes the display step's place), y drawn pixels per film
    // pixel, zw the window's top-left corner on screen; xy of film[1] the
    // window's size in film pixels
    film: array<vec4<f32>, 2>,
}

// Film grain (#265): the port of `image_domain::GrainPlan`. MurmurHash3's
// 32-bit finaliser (public domain).
fn grain_mix(input: u32) -> u32 {
    var hash = input;
    hash = hash ^ (hash >> 16u);
    hash = hash * 0x85ebca6bu;
    hash = hash ^ (hash >> 13u);
    hash = hash * 0xc2b2ae35u;
    return hash ^ (hash >> 16u);
}

// The lattice value at node (x, y): uniform in [-1, 1), exact in f32.
fn grain_value(x: i32, y: i32, seed: u32) -> f32 {
    let hash = grain_mix(seed ^ (bitcast<u32>(x) * 0x8da6b343u) ^ (bitcast<u32>(y) * 0xd8163841u));
    return f32(hash >> 8u) * (2.0 / 16777216.0) - 1.0;
}

// The quadratic B-spline's weights of the nodes before, at and after the
// nearest one.
fn grain_weights(t: f32) -> vec3<f32> {
    let centre = t - 0.5;
    return vec3<f32>((1.0 - t) * (1.0 - t) * 0.5, 0.75 - centre * centre, t * t * 0.5);
}

// One lattice's smoothed, unit-variance value noise at a stored point.
fn grain_lattice(stored: vec2<f32>, pitch: f32, seed: u32) -> f32 {
    let shifted = stored / pitch + vec2<f32>(0.5);
    let node = floor(shifted);
    let t = shifted - node;
    let x = i32(node.x);
    let y = i32(node.y);
    let wx = grain_weights(t.x);
    let wy = grain_weights(t.y);
    var sum = 0.0;
    for (var row = 0; row < 3; row = row + 1) {
        var along = 0.0;
        for (var column = 0; column < 3; column = column + 1) {
            along = along + wx[column] * grain_value(x + column - 1, y + row - 1, seed);
        }
        sum = sum + wy[row] * along;
    }
    return sum * 1.7320508 / sqrt(dot(wx, wx) * dot(wy, wy));
}

// One lattice's own seed (`image_domain::Lattice::new`).
fn grain_seed(seed: u32, octave: u32, level: u32) -> u32 {
    return grain_mix(seed ^ grain_mix(octave * 64u + level + 1u));
}

// The RMS of a lattice of `pitch` averaged over pixels `footprint` stored
// pixels wide, relative to the 1:1 field's (`image_domain::grain::minified`).
fn grain_minified(pitch: f32, footprint: f32) -> f32 {
    if footprint <= 1.0 {
        return 1.0;
    }
    let at = pow(1.0 + pow(footprint / pitch / 1.7, 1.8), -1.0 / 1.8);
    let one = pow(1.0 + pow(1.0 / pitch / 1.7, 1.8), -1.0 / 1.8);
    return at / one;
}

// The grain's noise at a stored point for pixels `footprint` stored pixels
// wide: the port of `image_domain::GrainField::plan` and
// `GrainPlan::noise_at`.
fn grain_noise(stored: vec2<f32>, footprint_in: f32) -> f32 {
    var footprint = footprint_in;
    if !(footprint > 0.0) {
        footprint = 1.0;
    }
    let pitch = frame.grain[0].y;
    let rough = frame.grain[0].z;
    let seed = u32(frame.grain[1].x) | (u32(frame.grain[1].y) << 16u);
    let mix = sqrt(1.0 + rough * rough);
    var noise = 0.0;
    for (var octave = 0u; octave < 2u; octave = octave + 1u) {
        let lattice_pitch = pitch * f32(1u << octave);
        var weight = 1.0;
        if octave == 1u {
            weight = rough;
        }
        if weight <= 0.0 {
            continue;
        }
        weight = weight / mix * grain_minified(lattice_pitch, footprint);
        if footprint <= lattice_pitch {
            noise = noise + weight * grain_lattice(stored, lattice_pitch, grain_seed(seed, octave, 0u));
            continue;
        }
        let level = min(log2(footprint / lattice_pitch), 12.0);
        let below = floor(level);
        let t = level - below;
        let blend = sqrt((1.0 - t) * (1.0 - t) + t * t);
        let below_level = u32(below);
        noise = noise + weight * (1.0 - t) / blend * grain_lattice(
            stored,
            lattice_pitch * exp2(below),
            grain_seed(seed, octave, below_level),
        );
        noise = noise + weight * t / blend * grain_lattice(
            stored,
            lattice_pitch * exp2(below + 1.0),
            grain_seed(seed, octave, below_level + 1u),
        );
    }
    return noise;
}

// A pixel's footprint in stored pixels: the local scale √|det J| of the
// map at its centre, by central differences half a pixel either side
// (`image_domain::SourceMap::scale_at`); 0 where the map has no source.
fn grain_footprint(screen: vec2<f32>) -> f32 {
    let x1 = stored_at(screen + vec2<f32>(0.5, 0.0));
    let x0 = stored_at(screen - vec2<f32>(0.5, 0.0));
    let y1 = stored_at(screen + vec2<f32>(0.0, 0.5));
    let y0 = stored_at(screen - vec2<f32>(0.0, 0.5));
    if x1.x <= OUTSIDE.x || x0.x <= OUTSIDE.x || y1.x <= OUTSIDE.x || y0.x <= OUTSIDE.x {
        return 0.0;
    }
    let dx = x1 - x0;
    let dy = y1 - y0;
    return sqrt(abs(dx.x * dy.y - dy.x * dx.y));
}

// The grain on encoded display values: one offset on every channel, at
// full strength on mid grey and fading towards black and white.
fn grain(shown: vec3<f32>, screen: vec2<f32>) -> vec3<f32> {
    var footprint = frame.grain[0].w;
    if footprint == 0.0 {
        footprint = grain_footprint(screen);
    }
    let noise = grain_noise(stored_at(screen), footprint);
    let luma = clamp(dot(shown, LUMINANCE), 0.0, 1.0);
    let offset = frame.grain[0].x * sqrt(max(4.0 * luma * (1.0 - luma), 0.0)) * noise;
    return clamp(shown + vec3<f32>(offset), vec3<f32>(0.0), vec3<f32>(1.0));
}

// One channel of the Tone Curve: the table's column `channel`,
// interpolated linearly at `value` (`image_domain::CurveTable::apply`).
fn curve_channel(value: f32, channel: i32) -> f32 {
    let position = clamp(value, 0.0, 1.0) * 256.0;
    let index = min(u32(floor(position)), 255u);
    let low = frame.curves[index][channel];
    let high = frame.curves[index + 1u][channel];
    return low + (high - low) * (position - f32(index));
}

// The Tone Curve (#248) on encoded display values, after the LUT.
fn tone_curves(encoded: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(
        curve_channel(encoded.r, 0),
        curve_channel(encoded.g, 1),
        curve_channel(encoded.b, 2),
    );
}

// `image_domain::GRADE_DARK_FADE` and `GRADE_LIGHT_FADE`, and the
// inverse OKLab matrices (rows) of `image_domain::PreparedGrading::apply`.
const GRADE_DARK_FADE: f32 = 0.45;
const GRADE_LIGHT_FADE: f32 = 0.1;
const LAB_CONES_0: vec3<f32> = vec3<f32>(1.0, 0.39633778, 0.21580376);
const LAB_CONES_1: vec3<f32> = vec3<f32>(1.0, -0.105561346, -0.06385417);
const LAB_CONES_2: vec3<f32> = vec3<f32>(1.0, -0.08948418, -1.2914855);
const CONES_LINEAR_0: vec3<f32> = vec3<f32>(4.0767417, -3.3077116, 0.23096994);
const CONES_LINEAR_1: vec3<f32> = vec3<f32>(-1.268438, 2.6097574, -0.3413194);
const CONES_LINEAR_2: vec3<f32> = vec3<f32>(-0.0041960863, -0.7034186, 1.7076147);

// Colour Grading (#267) on encoded display values, after the Tone Curve
// (`image_domain::PreparedGrading::apply`): the ranges' OKLab tints and
// lightness moves, weighted by the tonal masks.
fn grade(encoded: vec3<f32>) -> vec3<f32> {
    let lab = oklab(srgb_to_linear(encoded));
    let shape = frame.grading[3];
    let l = clamp(lab.x, 0.0, 1.0);
    var t: f32;
    if l < shape.x {
        t = 0.5 * l / shape.x;
    } else {
        t = 0.5 + 0.5 * (l - shape.x) / (1.0 - shape.x);
    }
    let highlights = smoothstep(0.5 - shape.y, 0.5 + shape.y, t);
    let midtones = 1.0 - smoothstep(0.0, shape.z, abs(t - 0.5));
    let shadows = 1.0 - highlights;
    let tint = frame.grading[0].xy * shadows + frame.grading[0].zw * midtones
        + frame.grading[1].xy * highlights + frame.grading[1].zw;
    let lift = dot(frame.grading[2], vec4<f32>(shadows, midtones, highlights, 1.0));
    let fade = smoothstep(0.0, GRADE_DARK_FADE, l) * smoothstep(0.0, GRADE_LIGHT_FADE, 1.0 - l);
    let graded = vec3<f32>(lab.x + lift * 4.0 * l * (1.0 - l), lab.yz + tint * fade);
    let roots = vec3<f32>(
        dot(LAB_CONES_0, graded),
        dot(LAB_CONES_1, graded),
        dot(LAB_CONES_2, graded),
    );
    let cones = roots * roots * roots;
    return linear_to_srgb(vec3<f32>(
        dot(CONES_LINEAR_0, cones),
        dot(CONES_LINEAR_1, cones),
        dot(CONES_LINEAR_2, cones),
    ));
}

// `image_domain::LOCAL_EXPOSURE_MAX`, `HIGHLIGHTS.amount` and
// `SHADOWS.amount`.
const LOCAL_EXPOSURE_MAX: f32 = 4.0;
// Local Temp and Tint (#198): `image_domain::LOCAL_COLOUR_MAX`,
// `RGB_TO_LMS` and `LMS_TO_RGB` (rows), `WHITE_LUMINANCE`,
// `TEMPERATURE_LOG2` and `TINT_LOG2`.
const LOCAL_COLOUR_MAX: f32 = 100.0;
const RGB_TO_LMS_0: vec3<f32> = vec3<f32>(0.4227253, 0.49134532, 0.027357945);
const RGB_TO_LMS_1: vec3<f32> = vec3<f32>(0.055699777, 0.961534, 0.02318381);
const RGB_TO_LMS_2: vec3<f32> = vec3<f32>(0.021382643, 0.087641865, 0.98050815);
const LMS_TO_RGB_0: vec3<f32> = vec3<f32>(2.5380445, -1.293277, -0.040236883);
const LMS_TO_RGB_1: vec3<f32> = vec3<f32>(-0.14600405, 1.1166483, -0.022329027);
const LMS_TO_RGB_2: vec3<f32> = vec3<f32>(-0.04229851, -0.07160722, 1.0227526);
const WHITE_LUMINANCE: vec3<f32> = vec3<f32>(0.40698448, 0.5393111, 0.053704396);
const TEMPERATURE_LOG2: vec3<f32> = vec3<f32>(0.0672071, -0.018061714, -0.3258789);
const TINT_LOG2: vec3<f32> = vec3<f32>(0.052401762, -0.0552154, 0.1406831);
const HIGHLIGHTS_AMOUNT: f32 = 1.5;
const SHADOWS_AMOUNT: f32 = 1.5;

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

// The brush masks' rasters (#198, step 5), one layer each, at the layer
// their uniform names; a 1×1 placeholder while there is none.
@group(0) @binding(3)
var brush_rasters: texture_2d_array<f32>;

// The camera profile's tables (#254, profile.wgsl); a 1×1 placeholder
// while there is none.
@group(0) @binding(4)
var profile_table: texture_2d<f32>;

// The film's output (#479), sRGB-encoded; a 1×1 placeholder without one.
@group(0) @binding(5)
var film_plane: texture_2d<f32>;

@group(1) @binding(0)
var plane: texture_2d<f32>;

// The film's output at a screen point: bilinear between its pixel
// centres, clamped to the window (`FilmGeometry::sample`).
fn film_at(screen: vec2<f32>) -> vec3<f32> {
    let at = (screen - frame.film[0].zw) / frame.film[0].y - vec2<f32>(0.5);
    let base = floor(at);
    let t = at - base;
    let last = vec2<i32>(frame.film[1].xy) - vec2<i32>(1);
    let b = vec2<i32>(base);
    let p00 = textureLoad(film_plane, clamp(b, vec2<i32>(0), last), 0).rgb;
    let p10 = textureLoad(film_plane, clamp(b + vec2<i32>(1, 0), vec2<i32>(0), last), 0).rgb;
    let p01 = textureLoad(film_plane, clamp(b + vec2<i32>(0, 1), vec2<i32>(0), last), 0).rgb;
    let p11 = textureLoad(film_plane, clamp(b + vec2<i32>(1, 1), vec2<i32>(0), last), 0).rgb;
    let top = p00 + (p10 - p00) * t.x;
    let bottom = p01 + (p11 - p01) * t.x;
    return clamp(top + (bottom - top) * t.y, vec3<f32>(0.0), vec3<f32>(1.0));
}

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

// `image_domain::Falloff::at` of the lens field at a stored point.
fn lens_falloff(stored: vec2<f32>) -> f32 {
    let q = (stored - frame.lens_a.xy) * frame.lens_a.zw;
    let d = clamp(sqrt(q.x * q.x + q.y * q.y), 0.0, 1.5);
    let soft = select(pow(d, frame.lens_b.x), 0.0, d <= 0.0);
    if frame.lens_b.w == 0.0 {
        return soft;
    }
    let m = frame.lens_b.y;
    let band = frame.lens_b.z;
    let hard = (smoothstep(m - band, m + band, d) - frame.lens_c.x) / (frame.lens_c.y - frame.lens_c.x);
    return soft + (hard - soft) * frame.lens_b.w;
}

// `image_domain::PostCropField::mask_at` at a screen point.
fn vignette_mask(point: vec2<f32>) -> f32 {
    return radial_mask(point, frame.vignette_a, frame.vignette_b);
}

fn srgb_to_linear(value: vec3<f32>) -> vec3<f32> {
    let bounded = clamp(value, vec3<f32>(0.0), vec3<f32>(1.0));
    let linear = bounded / 12.92;
    let nonlinear = pow((bounded + 0.055) / 1.055, vec3<f32>(2.4));
    return select(nonlinear, linear, bounded <= vec3<f32>(0.04045));
}

// `image_domain::PostCropField::paint` on encoded sRGB.
fn vignetted(rgb: vec3<f32>, mask: f32) -> vec3<f32> {
    let luma = dot(LUMINANCE, rgb);
    let linear = srgb_to_linear(rgb);
    let amount = frame.vignette_b.w;
    var out: vec3<f32>;
    if amount < 0.0 {
        let spared = frame.vignette_c.x * smoothstep(0.5, 1.0, luma);
        out = linear * (1.0 + amount * mask * (1.0 - spared));
    } else {
        out = linear + (vec3<f32>(1.0) - linear) * (amount * mask);
    }
    return linear_to_srgb(out);
}

// Mask `i`'s weight (`image_domain::MaskField::weight`): its first
// component alone, or (step 6) uninverted and combined with each further
// one in turn, a narrowing one skipped where the weight is 0, then
// inverted.
fn frame_mask_weight(i: u32, stored: vec2<f32>, scene: vec3<f32>) -> f32 {
    let base = i * 6u;
    let parts = u32(frame.masks[base + 5u].w);
    var c = frame.masks[base + 2u];
    if parts == 0u {
        return mask_weight(stored, scene, frame.masks[base], frame.masks[base + 1u], c, frame.masks[base + 3u]);
    }
    let invert = c.z;
    c.z = 0.0;
    var weight = mask_weight(stored, scene, frame.masks[base], frame.masks[base + 1u], c, frame.masks[base + 3u]);
    for (var j = 0u; j < parts; j = j + 1u) {
        let at = (i * 4u + j) * 5u;
        let mode = frame.mask_parts[at + 4u].x;
        if mode > 0.5 && weight <= 0.0 {
            continue;
        }
        let part = mask_weight(
            stored,
            scene,
            frame.mask_parts[at],
            frame.mask_parts[at + 1u],
            frame.mask_parts[at + 2u],
            frame.mask_parts[at + 3u],
        );
        weight = combine_part(weight, part, mode);
    }
    if invert != 0.0 {
        return 1.0 - weight;
    }
    return weight;
}

// The overlay's mask weight, as `frame_mask_weight`.
fn overlay_weight(stored: vec2<f32>, scene: vec3<f32>) -> f32 {
    let parts = u32(frame.overlay_info.x);
    var c = frame.overlay_mask[2];
    if parts == 0u {
        return mask_weight(stored, scene, frame.overlay_mask[0], frame.overlay_mask[1], c, frame.overlay_mask[3]);
    }
    let invert = c.z;
    c.z = 0.0;
    var weight = mask_weight(stored, scene, frame.overlay_mask[0], frame.overlay_mask[1], c, frame.overlay_mask[3]);
    for (var j = 0u; j < parts; j = j + 1u) {
        let at = j * 5u;
        let mode = frame.overlay_parts[at + 4u].x;
        if mode > 0.5 && weight <= 0.0 {
            continue;
        }
        let part = mask_weight(
            stored,
            scene,
            frame.overlay_parts[at],
            frame.overlay_parts[at + 1u],
            frame.overlay_parts[at + 2u],
            frame.overlay_parts[at + 3u],
        );
        weight = combine_part(weight, part, mode);
    }
    if invert != 0.0 {
        return 1.0 - weight;
    }
    return weight;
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
    if frame.vignette_view.x != 0.0 {
        var shown = 0.0;
        if frame.vignette_view.x < 1.5 {
            if frame.lens_c.w != 0.0 {
                shown = min(lens_falloff(stored_at(input.position.xy)), 1.0);
            }
        } else if frame.vignette_c.w != 0.0 {
            shown = vignette_mask(input.position.xy);
        }
        return vec4<f32>(vec3<f32>(shown), 1.0);
    }
    if frame.lens_c.w != 0.0 {
        linear = linear * exp2(frame.lens_c.z * lens_falloff(stored_at(input.position.xy)));
    }
    // What range masks read (step 6): the exposed pixel before the camera
    // profile (#254) and any local edit, as the spatial stage's ranges and
    // the colour range eyedropper read it.
    let scene = linear * frame.final_pass.x;
    let profiled = frame.profile[0].x != 0.0;
    if profiled {
        linear = profile_scene(linear);
    }
    var exposed = linear * frame.final_pass.x;
    // Masked local adjustments (#198): the masks' weights at the stored
    // point, their edits summed; exactly the global path while every
    // weight is 0 (`image_domain::MaskFields::apply`).
    var tone_a = frame.tone_a;
    var tone_b = frame.tone_b;
    let mask_count = u32(frame.masks_info.x);
    if mask_count != 0u {
        let stored = stored_at(input.position.xy);
        var edits = vec4<f32>(0.0);
        // [saturation, temperature, tint, 0]
        var colour = vec4<f32>(0.0);
        for (var i = 0u; i < mask_count; i = i + 1u) {
            let base = i * 6u;
            let weight = frame_mask_weight(i, stored, scene);
            if weight > 0.0 {
                edits = edits + frame.masks[base + 4u] * weight;
                colour = colour + vec4<f32>(frame.masks[base + 5u].xyz, 0.0) * weight;
            }
        }
        // Temp and Tint: a cone-space adaptation that keeps a neutral's
        // luminance (`image_domain::LocalEdits::adapt`).
        if any(colour.yz != vec2<f32>(0.0)) {
            let shift = clamp(colour.yz, vec2<f32>(-LOCAL_COLOUR_MAX), vec2<f32>(LOCAL_COLOUR_MAX))
                / LOCAL_COLOUR_MAX;
            let gain = exp2(shift.x * TEMPERATURE_LOG2 + shift.y * TINT_LOG2);
            let white = WHITE_LUMINANCE.x * gain.x + WHITE_LUMINANCE.y * gain.y
                + WHITE_LUMINANCE.z * gain.z;
            let cones = vec3<f32>(
                dot(RGB_TO_LMS_0, exposed),
                dot(RGB_TO_LMS_1, exposed),
                dot(RGB_TO_LMS_2, exposed),
            ) * (gain / white);
            exposed = vec3<f32>(
                dot(LMS_TO_RGB_0, cones),
                dot(LMS_TO_RGB_1, cones),
                dot(LMS_TO_RGB_2, cones),
            );
        }
        if edits.x != 0.0 {
            let stops = clamp(edits.x, -LOCAL_EXPOSURE_MAX, LOCAL_EXPOSURE_MAX);
            exposed = exposed * local_exposure_gain(exposed, 1.0, vec3<f32>(stops, 0.0, 2.0));
        }
        if any(edits.yzw != vec3<f32>(0.0)) || colour.x != 0.0 {
            let values = frame.masks_global + vec4<f32>(edits.yzw, colour.x);
            let units = clamp(values, vec4<f32>(-100.0), vec4<f32>(100.0)) / 100.0;
            tone_a = vec4<f32>(
                exp2(units.x) - 1.0,
                units.y * HIGHLIGHTS_AMOUNT,
                units.z * SHADOWS_AMOUNT,
                tone_a.w,
            );
            var enabled = tone_b.w;
            if any(values != vec4<f32>(0.0)) {
                enabled = 1.0;
            }
            tone_b = vec4<f32>(tone_b.x, 1.0 + units.w, tone_b.z, enabled);
        }
    }
    // After the film (#479) the Exposure style works on the film's
    // display values instead.
    let filmed = frame.film[0].x > 1.5;
    let vignetted_scene = frame.vignette_c.w != 0.0 && frame.vignette_c.y != 0.0 && !filmed;
    if vignetted_scene {
        let weight = vignette_mask(input.position.xy);
        let exposure = vec3<f32>(frame.vignette_b.w, frame.vignette_c.x, frame.vignette_c.z);
        exposed = exposed * local_exposure_gain(exposed, weight, exposure);
    }
    let signed = frame.curve_b.w > 0.5;
    let calibrated = calibrate(exposed, frame.colour, signed);
    let grey = black_white(calibrated, frame.bw_a, frame.bw_b, frame.bw_c, signed);
    let mixed = colour_mix(grey, frame.colour, signed);
    var adjusted = adjust(mixed, tone_a, tone_b, signed);
    if frame.film[0].x == 1.0 {
        // Process 19 hands the film the signed value.
        if signed {
            return vec4<f32>(adjusted, 1.0);
        }
        return vec4<f32>(max(adjusted, vec3<f32>(0.0)), 1.0);
    }
    let p3 = frame.final_pass.y > 0.5;
    var encoded: vec3<f32>;
    if filmed {
        // The LUT reads display values after the film (`lut_after_film`).
        encoded = film_at(input.position.xy);
        adjusted = encoded;
    } else if profiled {
        encoded = profile_display(adjusted, &adjusted, p3);
    } else {
        encoded = display_in(adjusted, frame.curve_a, frame.curve_b, p3);
    }
    var shown = look(lut_table, encoded, adjusted, frame.lut_a, frame.lut_b, frame.lut_c);
    if frame.curves_info.x != 0.0 {
        shown = tone_curves(shown);
    }
    if frame.grading[3].w != 0.0 {
        shown = grade(shown);
    }
    if frame.vignette_c.w != 0.0 && !vignetted_scene {
        let weight = vignette_mask(input.position.xy);
        if filmed && frame.vignette_c.y != 0.0 {
            // `PostCropField::apply_after_film`.
            let exposure = vec3<f32>(frame.vignette_b.w, frame.vignette_c.x, frame.vignette_c.z);
            let display_linear = srgb_to_linear(shown);
            shown = linear_to_srgb(
                display_linear * local_exposure_gain(display_linear, weight, exposure),
            );
        } else {
            shown = vignetted(shown, weight);
        }
    }
    if frame.grain[1].z != 0.0 {
        shown = grain(shown, input.position.xy);
    }
    if frame.overlay_tint.w != 0.0 {
        let weight = overlay_weight(stored_at(input.position.xy), scene) * frame.overlay_tint.w;
        if weight > 0.0 {
            shown = shown + (frame.overlay_tint.rgb - shown) * weight;
        }
    }
    return vec4<f32>(shown, 1.0);
}
