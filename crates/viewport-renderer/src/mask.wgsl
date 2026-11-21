// Masks and masked local exposure (#197), shared by the final pass's
// post-crop vignette and, later, masked local adjustments (#198). Mirrors
// `image_domain::mask` operation for operation; the arguments are the
// `uniform()` values of `RadialMask` and `LocalExposure`.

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
