// The camera profile (#254), the GPU twin of `image_domain::ProfileStage`
// operation for operation (Adobe's DNG specification 1.7.1.0, chapter 6):
// `profile_scene` (the profile's matrices and HueSatMap, before exposure),
// `profile_look` (its LookTable, after the tone controls) and
// `profile_tone` (its tone curve, in place of the base curve;
// `profile_tone_signed` from process 19). The
// constants are `frame.profile` (`ProfileStage::uniform`); the tables are
// `profile_table`'s texels (`CameraProfile::texels`), row-major,
// `PROFILE_TEXTURE_WIDTH` wide. Prepended to `tiled.wgsl`.

const PROFILE_TEXTURE_WIDTH: u32 = 1024u;
const PROFILE_TONE_SAMPLES: u32 = 1025u;

// `image_domain::WORKING_TO_PROPHOTO` and `PROPHOTO_TO_WORKING`, by rows.
const W2P_0: vec3<f32> = vec3<f32>(0.5292804, 0.330153, 0.1405666);
const W2P_1: vec3<f32> = vec3<f32>(0.09836622, 0.873464, 0.028169824);
const W2P_2: vec3<f32> = vec3<f32>(0.016875341, 0.11765941, 0.8654652);
const P2W_0: vec3<f32> = vec3<f32>(2.0343675, -0.7276345, -0.30673307);
const P2W_1: vec3<f32> = vec3<f32>(-0.2288268, 1.2317534, -0.002926598);
const P2W_2: vec3<f32> = vec3<f32>(-0.008558424, -0.1532682, 1.1618266);

fn rows3(r0: vec3<f32>, r1: vec3<f32>, r2: vec3<f32>, rgb: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(
        r0.x * rgb.x + r0.y * rgb.y + r0.z * rgb.z,
        r1.x * rgb.x + r1.y * rgb.y + r1.z * rgb.z,
        r2.x * rgb.x + r2.y * rgb.y + r2.z * rgb.z,
    );
}

fn to_prophoto(rgb: vec3<f32>) -> vec3<f32> {
    return rows3(W2P_0, W2P_1, W2P_2, rgb);
}

fn from_prophoto(rgb: vec3<f32>) -> vec3<f32> {
    return rows3(P2W_0, P2W_1, P2W_2, rgb);
}

fn lerp3(low: vec3<f32>, high: vec3<f32>, t: f32) -> vec3<f32> {
    return low + (high - low) * t;
}

fn profile_texel(index: u32) -> vec4<f32> {
    let at = vec2<i32>(i32(index % PROFILE_TEXTURE_WIDTH), i32(index / PROFILE_TEXTURE_WIDTH));
    return textureLoad(profile_table, at, 0);
}

fn profile_srgb(value: f32) -> f32 {
    if value <= 0.0031308 {
        return value * 12.92;
    }
    return 1.055 * pow(value, 1.0 / 2.4) - 0.055;
}

fn profile_srgb_decode(encoded: f32) -> f32 {
    if encoded <= 0.04045 {
        return encoded / 12.92;
    }
    return pow((encoded + 0.055) / 1.055, 2.4);
}

// `scale_value`: the value scale in the sRGB-encoded value for such a
// table with more than one value division, else linear.
fn profile_scale_value(dims: vec4<f32>, value: f32, scale: f32) -> f32 {
    if dims.w != 0.0 && dims.z > 1.0 {
        return profile_srgb_decode(profile_srgb(value) * scale);
    }
    return value * scale;
}

// One table's entry at (value, hue, saturation) division.
fn hsv_entry(offset: u32, dims: vec4<f32>, v: u32, h: u32, s: u32) -> vec3<f32> {
    let hues = u32(dims.x);
    let saturations = u32(dims.y);
    return profile_texel(offset + (v * hues + h) * saturations + s).xyz;
}

// `HsvTable::lookup`: hue in sixths, trilinear, hue wrapping.
fn hsv_lookup(offset: u32, dims: vec4<f32>, hue: f32, saturation: f32, value: f32) -> vec3<f32> {
    let hues = u32(dims.x);
    let saturations = u32(dims.y);
    let values = u32(dims.z);
    let hue_scaled = hue * (dims.x / 6.0);
    let hue_floor = floor(hue_scaled);
    let hue_fraction = hue_scaled - hue_floor;
    let h0 = u32(max(hue_floor, 0.0)) % hues;
    let h1 = (h0 + 1u) % hues;
    let saturation_scaled = clamp(saturation, 0.0, 1.0) * f32(saturations - 1u);
    let s0 = min(u32(floor(saturation_scaled)), saturations - 2u);
    let saturation_fraction = saturation_scaled - f32(s0);
    var v0 = 0u;
    var v1 = 0u;
    var value_fraction = 0.0;
    if values > 1u {
        var index = clamp(value, 0.0, 1.0);
        if dims.w != 0.0 {
            index = profile_srgb(index);
        }
        let value_scaled = index * f32(values - 1u);
        v0 = min(u32(floor(value_scaled)), values - 2u);
        v1 = v0 + 1u;
        value_fraction = value_scaled - f32(v0);
    }
    let a0 = lerp3(hsv_entry(offset, dims, v0, h0, s0), hsv_entry(offset, dims, v0, h0, s0 + 1u), saturation_fraction);
    let b0 = lerp3(hsv_entry(offset, dims, v0, h1, s0), hsv_entry(offset, dims, v0, h1, s0 + 1u), saturation_fraction);
    let low = a0 + (b0 - a0) * hue_fraction;
    let a1 = lerp3(hsv_entry(offset, dims, v1, h0, s0), hsv_entry(offset, dims, v1, h0, s0 + 1u), saturation_fraction);
    let b1 = lerp3(hsv_entry(offset, dims, v1, h1, s0), hsv_entry(offset, dims, v1, h1, s0 + 1u), saturation_fraction);
    let high = a1 + (b1 - a1) * hue_fraction;
    return low + (high - low) * value_fraction;
}

fn profile_hsv_to_rgb(hue_in: f32, saturation: f32, value: f32) -> vec3<f32> {
    let hue = hue_in - 6.0 * floor(hue_in / 6.0);
    let sector = clamp(floor(hue), 0.0, 5.0);
    let fraction = hue - sector;
    let p = value * (1.0 - saturation);
    let q = value * (1.0 - saturation * fraction);
    let t = value * (1.0 - saturation * (1.0 - fraction));
    switch u32(sector) {
        case 0u: { return vec3<f32>(value, t, p); }
        case 1u: { return vec3<f32>(q, value, p); }
        case 2u: { return vec3<f32>(p, value, t); }
        case 3u: { return vec3<f32>(p, q, value); }
        case 4u: { return vec3<f32>(t, p, value); }
        default: { return vec3<f32>(value, p, q); }
    }
}

// `map_hsv`: two tables blended by `weight` (the same one twice for one).
fn profile_map(rgb: vec3<f32>, first: u32, second: u32, dims: vec4<f32>, weight: f32) -> vec3<f32> {
    let high = max(rgb.x, max(rgb.y, rgb.z));
    if high <= 0.0 {
        return rgb;
    }
    let low = min(rgb.x, min(rgb.y, rgb.z));
    let chroma = high - low;
    var hue = 0.0;
    var saturation = 0.0;
    if chroma > 0.0 {
        if rgb.x == high {
            hue = (rgb.y - rgb.z) / chroma;
        } else if rgb.y == high {
            hue = 2.0 + (rgb.z - rgb.x) / chroma;
        } else {
            hue = 4.0 + (rgb.x - rgb.y) / chroma;
        }
        if hue < 0.0 {
            hue = hue + 6.0;
        }
        saturation = chroma / high;
    }
    var entry = hsv_lookup(first, dims, hue, saturation, high);
    if second != first {
        let other = hsv_lookup(second, dims, hue, saturation, high);
        entry = other + (entry - other) * weight;
    }
    let shifted = hue + entry.x * (6.0 / 360.0);
    let scaled = min(saturation * entry.y, max(saturation, 1.0));
    return profile_hsv_to_rgb(shifted, scaled, profile_scale_value(dims, high, entry.z));
}

// `ProfileStage::scene`: working RGB through the profile's matrices to
// ProPhoto, its HueSatMap and back, times `2^BaselineExposureOffset`.
fn profile_scene(rgb: vec3<f32>) -> vec3<f32> {
    var prophoto = rows3(frame.profile[1].xyz, frame.profile[2].xyz, frame.profile[3].xyz, rgb);
    let dims = frame.profile[4];
    if dims.x != 0.0 {
        let first = u32(frame.profile[5].x);
        var second = u32(frame.profile[5].y);
        if second == 0u {
            second = first;
        }
        prophoto = profile_map(prophoto, first, second, dims, frame.profile[0].y);
    }
    return from_prophoto(prophoto) * frame.profile[0].z;
}

// `ProfileStage::look`: the LookTable in ProPhoto.
fn profile_look(rgb: vec3<f32>) -> vec3<f32> {
    let dims = frame.profile[6];
    if dims.x == 0.0 {
        return rgb;
    }
    let offset = u32(frame.profile[7].x);
    return from_prophoto(profile_map(to_prophoto(rgb), offset, offset, dims, 1.0));
}

fn profile_curve(value: f32) -> f32 {
    let last = f32(PROFILE_TONE_SAMPLES - 1u);
    let position = clamp(value, 0.0, 1.0) * last;
    let index = min(u32(floor(position)), PROFILE_TONE_SAMPLES - 2u);
    let fraction = position - f32(index);
    let at = u32(frame.profile[7].y) + index;
    let low = profile_texel(at).x;
    let high = profile_texel(at + 1u).x;
    return low + (high - low) * fraction;
}

// `ProfileStage::tone`: the tone curve on ProPhoto's largest and smallest
// channels, the middle one kept in proportion, to display-linear working
// RGB in 0..1.
fn profile_tone(rgb: vec3<f32>) -> vec3<f32> {
    let x = clamp(to_prophoto(rgb), vec3<f32>(0.0), vec3<f32>(1.0));
    let high = max(x.x, max(x.y, x.z));
    let low = min(x.x, min(x.y, x.z));
    let tone_high = profile_curve(high);
    let tone_low = profile_curve(low);
    var mapped = vec3<f32>(tone_high);
    if high > low {
        let slope = (tone_high - tone_low) / (high - low);
        mapped = vec3<f32>(tone_low) + (x - vec3<f32>(low)) * slope;
    }
    return clamp(from_prophoto(mapped), vec3<f32>(0.0), vec3<f32>(1.0));
}

// `profile_curve` continued above 1 with its last interval's slope.
fn profile_curve_extended(value: f32) -> f32 {
    if value > 1.0 {
        let at = u32(frame.profile[7].y) + PROFILE_TONE_SAMPLES - 1u;
        let end = profile_texel(at).x;
        let slope = (end - profile_texel(at - 1u).x) * f32(PROFILE_TONE_SAMPLES - 1u);
        return end + (value - 1.0) * slope;
    }
    return profile_curve(value);
}

// `ProfileStage::tone_signed` (process 19): `profile_tone` without the
// clips, the curve continued above 1, and a pixel with a negative ProPhoto
// channel toned by its neighbour towards grey at the same luminance.
fn profile_tone_signed(rgb: vec3<f32>) -> vec3<f32> {
    let signed = clamp(rgb, vec3<f32>(-TONE_INPUT_MAX), vec3<f32>(TONE_INPUT_MAX));
    let x = to_prophoto(signed);
    let low = min(x.x, min(x.y, x.z));
    if low < 0.0 {
        let luminance = signed.r * LUMINANCE.r + signed.g * LUMINANCE.g + signed.b * LUMINANCE.b;
        if luminance > 0.0 {
            let scale = luminance / (luminance - low);
            let inside = vec3<f32>(luminance) + (x - vec3<f32>(luminance)) * scale;
            let high = max(inside.x, max(inside.y, inside.z));
            let tone_zero = profile_texel(u32(frame.profile[7].y)).x;
            let slope = (profile_curve_extended(high) - tone_zero) / high;
            return from_prophoto(vec3<f32>(tone_zero) + x * slope);
        }
    }
    let y = max(x, vec3<f32>(0.0));
    let high = max(y.x, max(y.y, y.z));
    let low_y = min(y.x, min(y.y, y.z));
    let tone_high = profile_curve_extended(high);
    let tone_low = profile_curve_extended(low_y);
    var mapped = vec3<f32>(tone_high);
    if high > low_y {
        let slope = (tone_high - tone_low) / (high - low_y);
        mapped = vec3<f32>(tone_low) + (y - vec3<f32>(low_y)) * slope;
    }
    return from_prophoto(mapped);
}

// The display step with a profile: its LookTable, then its tone curve if
// it has one, else the process's, to encoded sRGB (or Display P3 when
// `p3`); `looked` receives the looked scene for the LUT's log inputs.
fn profile_display(adjusted: vec3<f32>, looked: ptr<function, vec3<f32>>, p3: bool) -> vec3<f32> {
    *looked = profile_look(adjusted);
    if frame.profile[0].w != 0.0 {
        if frame.curve_b.w > 0.5 {
            return linear_to_srgb(compress_gamut(profile_tone_signed(*looked), p3));
        }
        return linear_to_srgb(to_output(profile_tone(*looked), p3));
    }
    return display_in(*looked, frame.curve_a, frame.curve_b, p3);
}
