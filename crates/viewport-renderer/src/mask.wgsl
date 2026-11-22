// Masks and masked local exposure (#197), shared by the final pass's
// post-crop vignette and masked local adjustments (#198). Mirrors
// `image_domain::mask` and `image_domain::MaskField` operation for
// operation; the arguments are the `uniform()` values of `RadialMask`,
// `LocalExposure` and `MaskField`.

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
