// The display transform shared by the final passes: the base tone curve
// (#55) and the linear-to-sRGB encoding. Mirrors `image_domain::ToneCurve`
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
