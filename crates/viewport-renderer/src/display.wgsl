// The display transform shared by the final passes: Calibration and the
// Colour Mixer (#249), black & white (#130),
// the tone controls (#56), the base tone curve (#55), the linear-to-sRGB
// encoding and the 3D LUT look (#81). Mirrors `image_domain::ToneCurve`
// operation for operation; `curve_a` and `curve_b` hold
// `ToneCurve::uniform()`, and `curve_b.z` is 0 when the process has no curve.

const LUMINANCE: vec3<f32> = vec3<f32>(0.2126, 0.7152, 0.0722);
const TONE_INPUT_MAX: f32 = 65504.0;

fn tone(value: f32, curve_a: vec4<f32>) -> f32 {
    let lifted = curve_a.x * value * pow((value + curve_a.z) * curve_a.w, curve_a.y);
    let cubed = lifted * lifted * lifted;
    return lifted * pow(1.0 + cubed, -1.0 / 3.0);
}

fn base_curve(rgb: vec3<f32>, curve_a: vec4<f32>, curve_b: vec4<f32>) -> vec3<f32> {
    let x = clamp(rgb, vec3<f32>(0.0), vec3<f32>(TONE_INPUT_MAX));
    let high = max(max(x.r, x.g), x.b);
    let low = min(min(x.r, x.g), x.b);
    let tone_high = tone(high, curve_a);
    let tone_low = tone(low, curve_a);
    var mapped = vec3<f32>(tone_high);
    if high > low {
        let slope = (tone_high - tone_low) / (high - low);
        mapped = vec3<f32>(tone_low) + (x - vec3<f32>(low)) * slope;
    }
    // Luminance never exceeds the largest channel, so below the
    // desaturation start the weight is zero and tone(Y) is skipped.
    if tone_high <= curve_b.x {
        return mapped;
    }
    let ramp = clamp((tone(dot(x, LUMINANCE), curve_a) - curve_b.x) * curve_b.y, 0.0, 1.0);
    let weight = ramp * ramp;
    return mix(mapped, vec3<f32>(tone_high), weight);
}

// The tone and colour controls (#56), before the base curve. Mirrors
// `image_domain::ToneAdjustments` operation for operation; `tone_a` and
// `tone_b` hold `ToneAdjustments::uniform()`, and `tone_b.w` is 0 when every
// control is neutral (the pixel is then passed through untouched).
const MID_GREY: f32 = 0.18;
const CONTRAST_RANGE: f32 = 2.5;
// amount is in the uniform; centre and width in stops from mid grey
const HIGHLIGHTS_CENTRE: f32 = 1.25;
const HIGHLIGHTS_WIDTH: f32 = 0.6;
const SHADOWS_CENTRE: f32 = -2.0;
const SHADOWS_WIDTH: f32 = 0.6;
const WHITES_CENTRE: f32 = 2.5;
const WHITES_WIDTH: f32 = 0.4;
const BLACKS_REACH: f32 = 0.02;
const INTENSITY_FLOOR: f32 = 1e-10;

fn tone_mask(t: f32) -> f32 {
    return 1.0 / (1.0 + exp(-clamp(t, -30.0, 30.0)));
}

fn adjust(rgb: vec3<f32>, tone_a: vec4<f32>, tone_b: vec4<f32>) -> vec3<f32> {
    if tone_b.w < 0.5 {
        return rgb;
    }
    let x = min(max(rgb, vec3<f32>(0.0)), vec3<f32>(TONE_INPUT_MAX));
    let high = max(max(x.r, x.g), x.b);
    let intensity = 0.5 * (dot(x, LUMINANCE) + high);

    let stops = log2(max(intensity, INTENSITY_FLOOR) / MID_GREY);
    let pivot = clamp(stops / CONTRAST_RANGE, -10.0, 10.0);
    var toned = stops + tone_a.x * CONTRAST_RANGE * tanh(pivot);
    toned = toned + tone_a.y * tone_mask((toned - HIGHLIGHTS_CENTRE) / HIGHLIGHTS_WIDTH);
    toned = toned + tone_a.z * tone_mask((SHADOWS_CENTRE - toned) / SHADOWS_WIDTH);
    toned = toned + tone_a.w * tone_mask((toned - WHITES_CENTRE) / WHITES_WIDTH);
    let gain = exp2(toned - stops);
    var y = min(x * gain, vec3<f32>(TONE_INPUT_MAX));
    let level = intensity * gain;

    let blacks = tone_b.x;
    let reach = BLACKS_REACH * exp(-level / BLACKS_REACH);
    if blacks > 0.0 {
        y = y + vec3<f32>(0.5 * blacks * reach);
    } else if blacks < 0.0 && level > 0.0 {
        let crushed = max(level + blacks * reach, 0.0);
        y = y * (crushed / level);
    }

    let top = max(max(y.r, y.g), y.b);
    if top <= 0.0 {
        return y;
    }
    let low = min(min(y.r, y.g), y.b);
    let saturation = (top - low) / top;
    var skin = 0.0;
    if y.r >= y.g && y.g >= y.b && y.r > y.b {
        let hue = (y.g - y.b) / (y.r - y.b);
        skin = clamp(1.0 - abs(hue - 0.5) / 0.2, 0.0, 1.0);
    }
    let weight = (1.0 - saturation) * (1.0 - saturation) * (1.0 - 0.5 * skin);
    let factor = tone_b.y * (1.0 + tone_b.z * weight);
    let luminance = dot(y, LUMINANCE);
    return max(vec3<f32>(luminance) + (y - vec3<f32>(luminance)) * factor, vec3<f32>(0.0));
}

// Black & white (#130), before the tone controls. Mirrors
// `image_domain::BlackWhite` operation for operation; `bw_a` and `bw_b` hold
// the eight slider gains of `BlackWhite::uniform()` and `bw_c.x` is 0 while
// black & white is off (the pixel is then passed through untouched).
const HALF_STEP: f32 = 0.21404114;

fn black_white(rgb: vec3<f32>, bw_a: vec4<f32>, bw_b: vec4<f32>, bw_c: vec4<f32>) -> vec3<f32> {
    if bw_c.x < 0.5 {
        return rgb;
    }
    let x = clamp(rgb, vec3<f32>(0.0), vec3<f32>(TONE_INPUT_MAX));
    let high = max(max(x.r, x.g), x.b);
    let low = min(min(x.r, x.g), x.b);
    let luminance = x.r * LUMINANCE.r + x.g * LUMINANCE.g + x.b * LUMINANCE.b;
    if high <= low {
        return vec3<f32>(luminance);
    }
    // The hexcone hue, in sectors [0, 6).
    let chroma = high - low;
    var h: f32;
    if x.r >= high {
        h = (x.g - x.b) / chroma;
        if h < 0.0 {
            h = h + 6.0;
        }
    } else if x.g >= high {
        h = 2.0 + (x.b - x.r) / chroma;
    } else {
        h = 4.0 + (x.r - x.g) / chroma;
    }
    // The slider centres and their pure colours' luminances, red repeated
    // at 6 to close the circle.
    var centres = array<f32, 9>(0.0, HALF_STEP, 1.0, 2.0, 3.0, 4.0, 4.0 + HALF_STEP, 5.0, 6.0);
    var weights = array<f32, 9>(
        LUMINANCE.r,
        LUMINANCE.r + LUMINANCE.g * HALF_STEP,
        LUMINANCE.r + LUMINANCE.g,
        LUMINANCE.g,
        LUMINANCE.g + LUMINANCE.b,
        LUMINANCE.b,
        LUMINANCE.b + LUMINANCE.r * HALF_STEP,
        LUMINANCE.r + LUMINANCE.b,
        LUMINANCE.r,
    );
    var gains = array<f32, 9>(bw_a.x, bw_a.y, bw_a.z, bw_a.w, bw_b.x, bw_b.y, bw_b.z, bw_b.w, bw_a.x);
    var index = 7;
    while index > 0 && h < centres[index] {
        index = index - 1;
    }
    let start = centres[index];
    let t = clamp((h - start) / (centres[index + 1] - start), 0.0, 1.0);
    let a = (1.0 - t) * weights[index];
    let b = t * weights[index + 1];
    let gain = (a * gains[index] + b * gains[index + 1]) / (a + b);
    return vec3<f32>(max(low + (luminance - low) * gain, 0.0));
}

// Calibration and the Colour Mixer (#249), before black & white and the
// tone controls. Mirrors `image_domain::Calibration` and
// `image_domain::ColourMixer` operation for operation; `colour` holds
// `ToneAdjustments::colour_uniform()`. Calibration is off while
// calibration[0].w and calibration[1].w are 0, the mixer while mix[8].xyz
// is 0 (the pixel is then passed through untouched).
struct Colour {
    // the hue map's centres and slopes, the saturation factors, the
    // luminance stops, then [hue on, saturation on, luminance on, 0]
    mix: array<vec4<f32>, 9>,
    // the matrix rows (xyz); [0].w primaries on, [1].w the Shadows Tint's
    // green stops at full shadow
    calibration: array<vec4<f32>, 3>,
}

fn calibrate(rgb: vec3<f32>, colour: Colour) -> vec3<f32> {
    let rows = colour.calibration;
    if rows[0].w == 0.0 && rows[1].w == 0.0 {
        return rgb;
    }
    var y = clamp(rgb, vec3<f32>(0.0), vec3<f32>(TONE_INPUT_MAX));
    if rows[0].w != 0.0 {
        let x = y;
        y = vec3<f32>(dot(rows[0].xyz, x), dot(rows[1].xyz, x), dot(rows[2].xyz, x));
        // Out of gamut: towards grey at the same luminance (see
        // `calibrate_with` in image-domain).
        let luminance = max(dot(y, LUMINANCE), 0.0);
        let low = min(min(y.r, y.g), y.b);
        if low < 0.0 {
            let scale = luminance / (luminance - low);
            y = max(vec3<f32>(luminance) + (y - vec3<f32>(luminance)) * scale, vec3<f32>(0.0));
        }
    }
    let tint = rows[1].w;
    if tint != 0.0 {
        let luminance = dot(y, LUMINANCE);
        let high = max(max(y.r, y.g), y.b);
        let intensity = 0.5 * (luminance + high);
        let stops = log2(max(intensity, INTENSITY_FLOOR) / MID_GREY);
        let weight = tone_mask((SHADOWS_CENTRE - stops) / SHADOWS_WIDTH);
        let tinted = vec3<f32>(y.r, y.g * exp2(tint * weight), y.b);
        let after = dot(tinted, LUMINANCE);
        if after > 0.0 {
            y = tinted * (luminance / after);
        }
    }
    return min(y, vec3<f32>(TONE_INPUT_MAX));
}

// `image_domain::HUE_RESTORE_LIMIT` and `MIXER_LUMINANCE_CHROMA`.
const HUE_RESTORE_LIMIT: f32 = 4.0;
const MIXER_LUMINANCE_CHROMA: f32 = 0.6;

fn mix_entry(table: ptr<function, array<vec4<f32>, 9>>, index: u32) -> f32 {
    return (*table)[index / 4u][index % 4u];
}

// The pure colour (largest channel 1, smallest 0) at hexcone hue `h`.
fn pure_hue(shifted: f32) -> vec3<f32> {
    let h = shifted - 6.0 * floor(shifted / 6.0);
    let sector = min(floor(h), 5.0);
    let f = h - sector;
    if sector < 0.5 {
        return vec3<f32>(1.0, f, 0.0);
    } else if sector < 1.5 {
        return vec3<f32>(1.0 - f, 1.0, 0.0);
    } else if sector < 2.5 {
        return vec3<f32>(0.0, 1.0, f);
    } else if sector < 3.5 {
        return vec3<f32>(0.0, 1.0 - f, 1.0);
    } else if sector < 4.5 {
        return vec3<f32>(f, 0.0, 1.0);
    }
    return vec3<f32>(1.0, 0.0, 1.0 - f);
}

fn colour_mix(rgb: vec3<f32>, colour: Colour) -> vec3<f32> {
    var table = colour.mix;
    let flags = table[8];
    if all(flags.xyz == vec3<f32>(0.0)) {
        return rgb;
    }
    let x = clamp(rgb, vec3<f32>(0.0), vec3<f32>(TONE_INPUT_MAX));
    let high = max(max(x.r, x.g), x.b);
    let low = min(min(x.r, x.g), x.b);
    if high <= low {
        return x;
    }
    let chroma = high - low;
    var h: f32;
    if x.r >= high {
        h = (x.g - x.b) / chroma;
        if h < 0.0 {
            h = h + 6.0;
        }
    } else if x.g >= high {
        h = 2.0 + (x.b - x.r) / chroma;
    } else {
        h = 4.0 + (x.r - x.g) / chroma;
    }
    var centres = array<f32, 9>(0.0, HALF_STEP, 1.0, 2.0, 3.0, 4.0, 4.0 + HALF_STEP, 5.0, 6.0);
    var index = 7u;
    while index > 0u && h < centres[index] {
        index = index - 1u;
    }
    let gap = centres[index + 1u] - centres[index];
    let t = clamp((h - centres[index]) / gap, 0.0, 1.0);
    let next = (index + 1u) % 8u;
    let w = t * t * (3.0 - 2.0 * t);
    var y = x;
    if flags.x != 0.0 {
        let start = mix_entry(&table, index);
        var end = mix_entry(&table, next);
        if next == 0u {
            end = end + 6.0;
        }
        let t2 = t * t;
        let t3 = t2 * t;
        let shifted = (2.0 * t3 - 3.0 * t2 + 1.0) * start
            + (t3 - 2.0 * t2 + t) * gap * mix_entry(&table, 8u + index)
            + (-2.0 * t3 + 3.0 * t2) * end
            + (t3 - t2) * gap * mix_entry(&table, 8u + next);
        y = vec3<f32>(low) + chroma * pure_hue(shifted);
        let before = dot(x, LUMINANCE);
        let after = dot(y, LUMINANCE);
        if after > 0.0 {
            y = y * clamp(before / after, 1.0 / HUE_RESTORE_LIMIT, HUE_RESTORE_LIMIT);
        }
    }
    if flags.y != 0.0 {
        var factor = mix_entry(&table, 16u + index) * (1.0 - w) + mix_entry(&table, 16u + next) * w;
        let luminance = dot(y, LUMINANCE);
        // Within the gamut: see `within_gamut` in image-domain.
        if factor > 1.0 {
            let room = min(min(y.r, y.g), y.b) / max(luminance - min(min(y.r, y.g), y.b), 1e-12);
            if room <= 1e-6 {
                factor = 1.0;
            } else {
                factor = 1.0 + room * (1.0 - exp(-(factor - 1.0) / room));
            }
        }
        y = max(vec3<f32>(luminance) + (y - vec3<f32>(luminance)) * factor, vec3<f32>(0.0));
    }
    if flags.z != 0.0 {
        let stops = mix_entry(&table, 24u + index) * (1.0 - w) + mix_entry(&table, 24u + next) * w;
        let s = clamp(chroma / high / MIXER_LUMINANCE_CHROMA, 0.0, 1.0);
        y = y * exp2(stops * s * s * (3.0 - 2.0 * s));
    }
    return min(y, vec3<f32>(TONE_INPUT_MAX));
}

fn linear_to_srgb(value: vec3<f32>) -> vec3<f32> {
    let bounded = clamp(value, vec3<f32>(0.0), vec3<f32>(1.0));
    let linear = bounded * 12.92;
    let nonlinear = 1.055 * pow(bounded, vec3<f32>(1.0 / 2.4)) - 0.055;
    return select(nonlinear, linear, bounded <= vec3<f32>(0.0031308));
}

// Exposed scene-linear RGB to encoded sRGB, through the curve if enabled.
fn display(exposed: vec3<f32>, curve_a: vec4<f32>, curve_b: vec4<f32>) -> vec3<f32> {
    if curve_b.z > 0.5 {
        return linear_to_srgb(base_curve(exposed, curve_a, curve_b));
    }
    return linear_to_srgb(exposed);
}

// The 3D LUT look (#81), after `display`. Mirrors `image_domain::LookLut`
// and `Lut3d::apply` operation for operation. `lut_a` holds the mode (0
// off, so the pixel passes through untouched; 1 display input; 2 F-Log; 3
// F-Log2), the strength and the table size; `lut_b.xyz` and `lut_c.xyz`
// the table's domain. The table is `size³` RGBA32F texels, red along x,
// green along y and blue along z, read with tetrahedral interpolation.
const LOG10_2: f32 = 0.30102999566398120;

fn log_encode(x: vec3<f32>, abcd: vec4<f32>, ef_cut: vec3<f32>) -> vec3<f32> {
    let logged = abcd.z * (log2(max(abcd.x * x + abcd.y, vec3<f32>(1e-30))) * LOG10_2) + abcd.w;
    let straight = ef_cut.x * x + ef_cut.y;
    return select(straight, logged, x >= vec3<f32>(ef_cut.z));
}

// Scene-linear Rec. 709 to F-Gamut (BT.2020) and the camera's log curve,
// from Fujifilm's F-Log and F-Log2 data sheets (`image_domain::F_LOG`).
fn camera_log(adjusted: vec3<f32>, mode: f32) -> vec3<f32> {
    let wide = vec3<f32>(
        dot(vec3<f32>(0.6274039, 0.32928304, 0.04331306), adjusted),
        dot(vec3<f32>(0.06909729, 0.9195404, 0.01136232), adjusted),
        dot(vec3<f32>(0.01639144, 0.08801331, 0.8955952), adjusted),
    );
    if mode > 2.5 {
        return log_encode(
            wide,
            vec4<f32>(5.555556, 0.064829, 0.245281, 0.384316),
            vec3<f32>(8.799461, 0.092864, 0.000889),
        );
    }
    return log_encode(
        wide,
        vec4<f32>(0.555556, 0.009468, 0.344676, 0.790453),
        vec3<f32>(8.735631, 0.092864, 0.00089),
    );
}

fn lut_entry(table: texture_3d<f32>, at: vec3<i32>) -> vec3<f32> {
    return textureLoad(table, at, 0).rgb;
}

fn lut_sample(table: texture_3d<f32>, rgb: vec3<f32>, lut_a: vec4<f32>, lut_b: vec4<f32>, lut_c: vec4<f32>) -> vec3<f32> {
    let last = lut_a.z - 1.0;
    let t = (rgb - lut_b.xyz) / (lut_c.xyz - lut_b.xyz);
    // NaN lands on the domain's low edge.
    let bounded = select(vec3<f32>(0.0), min(t, vec3<f32>(1.0)), t >= vec3<f32>(0.0));
    let scaled = bounded * last;
    let cell = min(floor(scaled), vec3<f32>(last - 1.0));
    let f = scaled - cell;
    let base = vec3<i32>(cell);
    var o1: vec3<i32>;
    var o2: vec3<i32>;
    var w: vec4<f32>;
    if f.x > f.y {
        if f.y > f.z {
            o1 = vec3<i32>(1, 0, 0);
            o2 = vec3<i32>(1, 1, 0);
            w = vec4<f32>(1.0 - f.x, f.x - f.y, f.y - f.z, f.z);
        } else if f.x > f.z {
            o1 = vec3<i32>(1, 0, 0);
            o2 = vec3<i32>(1, 0, 1);
            w = vec4<f32>(1.0 - f.x, f.x - f.z, f.z - f.y, f.y);
        } else {
            o1 = vec3<i32>(0, 0, 1);
            o2 = vec3<i32>(1, 0, 1);
            w = vec4<f32>(1.0 - f.z, f.z - f.x, f.x - f.y, f.y);
        }
    } else if f.z > f.y {
        o1 = vec3<i32>(0, 0, 1);
        o2 = vec3<i32>(0, 1, 1);
        w = vec4<f32>(1.0 - f.z, f.z - f.y, f.y - f.x, f.x);
    } else if f.z > f.x {
        o1 = vec3<i32>(0, 1, 0);
        o2 = vec3<i32>(0, 1, 1);
        w = vec4<f32>(1.0 - f.y, f.y - f.z, f.z - f.x, f.x);
    } else {
        o1 = vec3<i32>(0, 1, 0);
        o2 = vec3<i32>(1, 1, 0);
        w = vec4<f32>(1.0 - f.y, f.y - f.x, f.x - f.z, f.z);
    }
    let value = w.x * lut_entry(table, base)
        + w.y * lut_entry(table, base + o1)
        + w.z * lut_entry(table, base + o2)
        + w.w * lut_entry(table, base + vec3<i32>(1));
    return clamp(value, vec3<f32>(0.0), vec3<f32>(1.0));
}

// `encoded` is `display(adjusted, ...)`; `adjusted` the scene-linear pixel
// after the tone controls, which a camera-log LUT reads instead.
fn look(
    table: texture_3d<f32>,
    encoded: vec3<f32>,
    adjusted: vec3<f32>,
    lut_a: vec4<f32>,
    lut_b: vec4<f32>,
    lut_c: vec4<f32>,
) -> vec3<f32> {
    if lut_a.x < 0.5 {
        return encoded;
    }
    var input = encoded;
    if lut_a.x > 1.5 {
        // `lut_a.w` lifts the scene as the base curve lifts mid grey.
        input = camera_log(adjusted * lut_a.w, lut_a.x);
    }
    let looked = lut_sample(table, input, lut_a, lut_b, lut_c);
    return encoded + (looked - encoded) * lut_a.y;
}
