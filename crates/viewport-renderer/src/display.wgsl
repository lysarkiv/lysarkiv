// The display transform shared by the final passes: the tone controls
// (#56), the base tone curve (#55) and the linear-to-sRGB encoding. Mirrors `image_domain::ToneCurve`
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
