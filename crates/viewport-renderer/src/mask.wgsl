// Masks and masked local exposure (#197), shared by the final pass's
// post-crop vignette and masked local adjustments (#198). Mirrors
// `image_domain::mask`, `image_domain::range` and `image_domain::MaskField`
// operation for operation; the arguments are the `uniform()` values of
// `RadialMask`, `LocalExposure`, `ShapeField` and `MaskField`.

// `image_domain::LOCAL_WHITE` and `SPARE_FROM_STOPS` (log2 of mid grey).
const LOCAL_WHITE: f32 = 1.0;
const SPARE_FROM_STOPS: f32 = -2.4739312;
const LEVEL_FLOOR: f32 = 1e-10;

// `image_domain::RadialMask::at`: `shape` is `[cx, cy, sx, sy]`, `edge`
// `[exponent, centre, width, _]`.
fn radial_mask(point: vec2<f32>, shape: vec4<f32>, edge: vec4<f32>) -> f32 {
    let q = abs((point - shape.xy) * shape.zw);
    let n = edge.x;
    var d: f32;
    if n == 2.0 {
        d = sqrt(q.x * q.x + q.y * q.y);
    } else {
        let r = max(q, vec2<f32>(1e-12));
        d = pow(pow(r.x, n) + pow(r.y, n), 1.0 / n);
    }
    let half = edge.z * 0.5;
    return smoothstep(edge.y - half, edge.y + half, d);
}

// A brush mask's weight (#198, step 5): its raster, layer `b.z` of
// `brush_rasters` (declared by each module that includes this file),
// sampled bilinearly with texel centres at .5 and clamped at its edges, as
// `image_domain::BrushRaster::sample`. `a` is `[e, f, m00, m01]` and `b`
// `[m10, m11, layer, 3]`, the map from the frame to texels, and `c`
// `[width, height, invert, bounded]` (`image_domain::BrushField::uniform`).
fn brush_weight(point: vec2<f32>, a: vec4<f32>, b: vec4<f32>, c: vec4<f32>) -> f32 {
    let texel = vec2<f32>(dot(a.zw, point), dot(b.xy, point)) + a.xy - 0.5;
    let base = floor(texel);
    let t = texel - base;
    let last = vec2<f32>(c.xy) - 1.0;
    let low = vec2<i32>(clamp(base, vec2<f32>(0.0), last));
    let high = vec2<i32>(clamp(base + 1.0, vec2<f32>(0.0), last));
    let layer = i32(b.z);
    let s00 = textureLoad(brush_rasters, low, layer, 0).r;
    let s10 = textureLoad(brush_rasters, vec2<i32>(high.x, low.y), layer, 0).r;
    let s01 = textureLoad(brush_rasters, vec2<i32>(low.x, high.y), layer, 0).r;
    let s11 = textureLoad(brush_rasters, high, layer, 0).r;
    let top = s00 + (s10 - s00) * t.x;
    let bottom = s01 + (s11 - s01) * t.x;
    let weight = top + (bottom - top) * t.y;
    if c.z != 0.0 {
        return 1.0 - weight;
    }
    return weight;
}

// `image_domain::MaskField::weight` (#198): `a` is `[ox, oy, m00, m01]`,
// `b` `[m10, m11, exponent, kind]` (1 radial, 2 linear, 3 brush), `c`
// `[centre, width, invert, bounded]` and `bounds` `[x0, y0, x1, y1]`,
// outside which a bounded mask is its constant (support culling).
fn local_mask(point: vec2<f32>, a: vec4<f32>, b: vec4<f32>, c: vec4<f32>, bounds: vec4<f32>) -> f32 {
    if c.w != 0.0 && !(all(point >= bounds.xy) && all(point <= bounds.zw)) {
        return c.z;
    }
    if b.w > 2.5 {
        return brush_weight(point, a, b, c);
    }
    let delta = point - a.xy;
    var d: f32;
    if b.w > 1.5 {
        d = dot(a.zw, delta);
    } else {
        let q = abs(vec2<f32>(dot(a.zw, delta), dot(b.xy, delta)));
        let n = b.z;
        if n == 2.0 {
            d = sqrt(q.x * q.x + q.y * q.y);
        } else {
            let r = max(q, vec2<f32>(1e-12));
            d = pow(pow(r.x, n) + pow(r.y, n), 1.0 / n);
        }
    }
    let half = c.y * 0.5;
    let outside = smoothstep(c.x - half, c.x + half, d);
    if c.z != 0.0 {
        return outside;
    }
    return 1.0 - outside;
}

// `image_domain::LUMINANCE` (Rec. 709 Y) and `image_domain::range`'s
// constants (#198, step 6).
const RANGE_LUMINANCE: vec3<f32> = vec3<f32>(0.2126, 0.7152, 0.0722);
const COLOUR_DARK: f32 = 0.02;
const COLOUR_LIGHT: f32 = 0.12;
const COLOUR_LIGHTNESS_FLOOR: f32 = 0.05;
const OKLAB_LMS_0: vec3<f32> = vec3<f32>(0.41222146, 0.53633255, 0.051445995);
const OKLAB_LMS_1: vec3<f32> = vec3<f32>(0.2119035, 0.6806995, 0.10739696);
const OKLAB_LMS_2: vec3<f32> = vec3<f32>(0.08830246, 0.28171885, 0.6299787);
const OKLAB_LAB_0: vec3<f32> = vec3<f32>(0.21045426, 0.7936178, -0.004072047);
const OKLAB_LAB_1: vec3<f32> = vec3<f32>(1.9779985, -2.4285922, 0.4505937);
const OKLAB_LAB_2: vec3<f32> = vec3<f32>(0.025904037, 0.78277177, -0.80867577);

// `image_domain::lightness`: CIE L* of the pixel's Y, `0..=100`.
fn range_lightness(rgb: vec3<f32>) -> f32 {
    let y = dot(RANGE_LUMINANCE, rgb);
    var star: f32;
    if y > 216.0 / 24389.0 {
        star = 116.0 * pow(y, 1.0 / 3.0) - 16.0;
    } else {
        star = y * (24389.0 / 27.0);
    }
    if star >= 0.0 {
        return min(star, 100.0);
    }
    return 0.0;
}

fn signed_cbrt(value: f32) -> f32 {
    let root = pow(abs(value), 1.0 / 3.0);
    if value < 0.0 {
        return -root;
    }
    return root;
}

// `image_domain::oklab`.
fn oklab(rgb: vec3<f32>) -> vec3<f32> {
    let cones = vec3<f32>(
        signed_cbrt(dot(OKLAB_LMS_0, rgb)),
        signed_cbrt(dot(OKLAB_LMS_1, rgb)),
        signed_cbrt(dot(OKLAB_LMS_2, rgb)),
    );
    return vec3<f32>(dot(OKLAB_LAB_0, cones), dot(OKLAB_LAB_1, cones), dot(OKLAB_LAB_2, cones));
}

// `image_domain::LuminanceRange::weight`: `a` is `[low, high, ramp, gain]`.
fn luminance_weight(rgb: vec3<f32>, a: vec4<f32>) -> f32 {
    let star = range_lightness(rgb * a.w);
    return smoothstep(a.x - a.z, a.x, star) * (1.0 - smoothstep(a.y, a.y + a.z, star));
}

// `image_domain::ColourRange::weight`: `a` is `[u, v, radius, ramp]`, the
// reference chroma over lightness.
fn colour_weight(rgb: vec3<f32>, a: vec4<f32>) -> f32 {
    let lab = oklab(rgb);
    let ratio = lab.yz / max(lab.x, COLOUR_LIGHTNESS_FLOOR);
    let delta = ratio - a.xy;
    let distance = sqrt(delta.x * delta.x + delta.y * delta.y);
    let weight = (1.0 - smoothstep(a.z, a.z + a.w, distance))
        * smoothstep(COLOUR_DARK, COLOUR_LIGHT, lab.x);
    if weight > 0.0 {
        return weight;
    }
    return 0.0;
}

// `image_domain::ShapeField::weight` (step 6): a range (`b.w` 4 luminance,
// 5 colour) reads the pixel's exposed scene-linear `rgb`, inverted when
// `c.z` is 1; anything else is `local_mask`.
fn mask_weight(
    point: vec2<f32>,
    rgb: vec3<f32>,
    a: vec4<f32>,
    b: vec4<f32>,
    c: vec4<f32>,
    bounds: vec4<f32>,
) -> f32 {
    if b.w > 3.5 {
        var weight: f32;
        if b.w > 4.5 {
            weight = colour_weight(rgb, a);
        } else {
            weight = luminance_weight(rgb, a);
        }
        if c.z != 0.0 {
            return 1.0 - weight;
        }
        return weight;
    }
    return local_mask(point, a, b, c, bounds);
}

// `image_domain::MaskMode::combine`: `mode` 0 add, 1 subtract, 2
// intersect.
fn combine_part(weight: f32, part: f32, mode: f32) -> f32 {
    if mode > 1.5 {
        return weight * part;
    }
    if mode > 0.5 {
        return weight * (1.0 - part);
    }
    return max(weight, part);
}

// `image_domain::LocalExposure::gain` on exposed scene-linear RGB at a
// mask weight; `exposure` is `[stops, highlights, p]`.
fn local_exposure_gain(exposed: vec3<f32>, weight: f32, exposure: vec3<f32>) -> f32 {
    let stops = exposure.x * weight;
    if stops == 0.0 {
        return 1.0;
    }
    let peak = max(max(exposed.r, exposed.g), exposed.b);
    var level = LEVEL_FLOOR;
    if peak > LEVEL_FLOOR * LOCAL_WHITE {
        level = peak / LOCAL_WHITE;
    }
    if stops > 0.0 {
        if level >= 1.0 {
            return 1.0;
        }
        let g = exp2(stops);
        let p = exposure.z;
        return g / pow(1.0 + (pow(g, p) - 1.0) * pow(level, p), 1.0 / p);
    }
    let spared = exposure.y * smoothstep(SPARE_FROM_STOPS, 0.0, log2(level));
    return exp2(stops * (1.0 - spared));
}
