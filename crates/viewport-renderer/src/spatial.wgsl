// The spatial stage (process 6, #55; controls #127): luminance sharpening
// and edge-aware chroma noise reduction, as two separable passes. The CPU
// reference is `image_domain::SpatialKernel::apply`; this file mirrors it
// operation for operation.
//
// `rows_main` writes, per texel, the row-wise joint bilateral average of the
// chroma `rgb - Y` and the row-wise Gaussian average of `log2(Y + floor)` to
// an RGBA32F intermediate. `columns_main` averages those down the columns,
// with range weights from the original plane, and writes the result to a
// new RGBA16F plane. Taps outside the plane are dropped.
//
// With Masking (#127), `rows_masked_main` also writes the row-wise
// Gaussian moments `E[l]`, `E[l^2]` of the sharpening log to an RG32F
// target, and `columns_masked_main` completes them down the columns into
// the local contrast `sqrt(E[l^2] - E[l]^2)` that the edge mask is a
// smoothstep of. The unmasked entry points never read the moments, so a
// kernel without a mask costs what it did before.
//
// Each tap loop marked `// unrolled over NAME` is, once a kernel's passes
// are specialised, written out in full over the kernel's radius `NAME`
// (`unroll.rs`, #152), its body unchanged; until then, and on a compositor
// that does not specialise, the loops run as written.

struct Spatial {
    chroma: array<vec4<f32>, 4>,
    sharpen: array<vec4<f32>, 4>,
    // range_scale, chroma_floor, sharpen_floor, amount
    params: vec4<f32>,
    // threshold, limit, chroma_radius, sharpen_radius
    limits: vec4<f32>,
    mask: array<vec4<f32>, 4>,
    // mask_radius, mask_low, mask_high, preview (0 off, 1 mask, 2 detail)
    mask_params: vec4<f32>,
}

@group(0) @binding(0)
var<uniform> spatial: Spatial;

@group(1) @binding(0)
var plane: texture_2d<f32>;

@group(2) @binding(0)
var rows: texture_2d<f32>;

@group(3) @binding(0)
var moments: texture_2d<f32>;

const LUMINANCE = vec3<f32>(0.2126, 0.7152, 0.0722);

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

struct Prepared {
    luma: f32,
    chroma_log: f32,
    sharpen_log: f32,
}

fn prepare(rgb: vec3<f32>) -> Prepared {
    let luma = rgb.r * LUMINANCE.r + rgb.g * LUMINANCE.g + rgb.b * LUMINANCE.b;
    let positive = max(luma, 0.0);
    return Prepared(
        luma,
        log2(positive + spatial.params.y),
        log2(positive + spatial.params.z),
    );
}

fn chroma_tap(distance: u32) -> f32 {
    return spatial.chroma[distance / 4u][distance % 4u];
}

fn sharpen_tap(distance: u32) -> f32 {
    return spatial.sharpen[distance / 4u][distance % 4u];
}

fn mask_tap(distance: u32) -> f32 {
    return spatial.mask[distance / 4u][distance % 4u];
}

fn range_weight(other: f32, centre: f32) -> f32 {
    let difference = other - centre;
    return exp(-(difference * difference) * spatial.params.x);
}

@fragment
fn rows_main(input: VertexOutput) -> @location(0) vec4<f32> {
    return row_sums(vec2<i32>(input.position.xy));
}

struct MaskedRows {
    @location(0) rows: vec4<f32>,
    @location(1) moments: vec2<f32>,
}

@fragment
fn rows_masked_main(input: VertexOutput) -> MaskedRows {
    let size = vec2<i32>(textureDimensions(plane));
    let p = vec2<i32>(input.position.xy);
    let radius = i32(spatial.mask_params.x);
    var tap_sum = 0.0;
    var mean = 0.0;
    var square = 0.0;
    for (var t = -radius; t <= radius; t++) { // unrolled over MASK_REACH
        let q = p.x + t;
        if abs(t) <= radius && q >= 0 && q < size.x {
            let value = prepare(textureLoad(plane, vec2<i32>(q, p.y), 0).rgb).sharpen_log;
            let tap = mask_tap(u32(abs(t)));
            tap_sum += tap;
            mean += tap * value;
            square += tap * (value * value);
        }
    }
    return MaskedRows(row_sums(p), vec2<f32>(mean / tap_sum, square / tap_sum));
}

fn row_sums(p: vec2<i32>) -> vec4<f32> {
    let size = vec2<i32>(textureDimensions(plane));
    let centre = prepare(textureLoad(plane, p, 0).rgb);
    let chroma_radius = i32(spatial.limits.z);
    let sharpen_radius = i32(spatial.limits.w);
    let reach = max(chroma_radius, sharpen_radius);
    var weight_sum = 0.0;
    var chroma = vec3<f32>(0.0);
    var tap_sum = 0.0;
    var detail = 0.0;
    for (var t = -reach; t <= reach; t++) { // unrolled over REACH
        let q = p.x + t;
        if abs(t) <= reach && q >= 0 && q < size.x {
            let rgb = textureLoad(plane, vec2<i32>(q, p.y), 0).rgb;
            let other = prepare(rgb);
            let distance = u32(abs(t));
            if abs(t) <= chroma_radius {
                let weight = chroma_tap(distance) * range_weight(other.chroma_log, centre.chroma_log);
                weight_sum += weight;
                chroma += weight * (rgb - vec3<f32>(other.luma));
            }
            if abs(t) <= sharpen_radius {
                let tap = sharpen_tap(distance);
                tap_sum += tap;
                detail += tap * other.sharpen_log;
            }
        }
    }
    return vec4<f32>(chroma / weight_sum, detail / tap_sum);
}

// The sharpening in stops, `amount * mask * D'` (`mask` 1 when unmasked).
fn stops(detail: f32, mask: f32) -> f32 {
    let magnitude = clamp(abs(detail) - spatial.limits.x, 0.0, spatial.limits.y);
    let signed = select(magnitude, -magnitude, detail < 0.0);
    return spatial.params.w * (signed * mask);
}

// The scene-linear value a preview grey is drawn as (inverse sRGB).
fn preview_linear(value: f32) -> f32 {
    let grey = clamp(value, 0.0, 1.0);
    return select(pow((grey + 0.055) / 1.055, 2.4), grey / 12.92, grey <= 0.04045);
}

struct Columns {
    // The luminance plus the denoised chroma.
    base: vec3<f32>,
    // The sharpening detail D, in stops.
    detail: f32,
}

fn column_sums(p: vec2<i32>) -> Columns {
    let size = vec2<i32>(textureDimensions(plane));
    let centre = prepare(textureLoad(plane, p, 0).rgb);
    let chroma_radius = i32(spatial.limits.z);
    let sharpen_radius = i32(spatial.limits.w);
    let reach = max(chroma_radius, sharpen_radius);
    var weight_sum = 0.0;
    var chroma = vec3<f32>(0.0);
    var tap_sum = 0.0;
    var blurred = 0.0;
    for (var t = -reach; t <= reach; t++) { // unrolled over REACH
        let q = p.y + t;
        if abs(t) <= reach && q >= 0 && q < size.y {
            let row = textureLoad(rows, vec2<i32>(p.x, q), 0);
            let distance = u32(abs(t));
            if abs(t) <= chroma_radius {
                let other = prepare(textureLoad(plane, vec2<i32>(p.x, q), 0).rgb);
                let weight = chroma_tap(distance) * range_weight(other.chroma_log, centre.chroma_log);
                weight_sum += weight;
                chroma += weight * row.rgb;
            }
            if abs(t) <= sharpen_radius {
                let tap = sharpen_tap(distance);
                tap_sum += tap;
                blurred += tap * row.a;
            }
        }
    }
    return Columns(
        vec3<f32>(centre.luma) + chroma / weight_sum,
        centre.sharpen_log - blurred / tap_sum,
    );
}

fn finish(columns: Columns, mask: f32) -> vec4<f32> {
    let sharpening = stops(columns.detail, mask);
    let preview = spatial.mask_params.w;
    if preview == 1.0 {
        return vec4<f32>(vec3<f32>(preview_linear(mask)), 1.0);
    }
    if preview == 2.0 {
        return vec4<f32>(vec3<f32>(preview_linear(0.5 + sharpening)), 1.0);
    }
    return vec4<f32>(columns.base * exp2(sharpening), 1.0);
}

@fragment
fn columns_main(input: VertexOutput) -> @location(0) vec4<f32> {
    return finish(column_sums(vec2<i32>(input.position.xy)), 1.0);
}

// The edge mask: a smoothstep of the local contrast between mask_low and
// mask_high, from the row moments completed down the column.
fn edge_mask(p: vec2<i32>) -> f32 {
    let size = vec2<i32>(textureDimensions(plane));
    let radius = i32(spatial.mask_params.x);
    var tap_sum = 0.0;
    var mean = 0.0;
    var square = 0.0;
    for (var t = -radius; t <= radius; t++) { // unrolled over MASK_REACH
        let q = p.y + t;
        if abs(t) <= radius && q >= 0 && q < size.y {
            let row = textureLoad(moments, vec2<i32>(p.x, q), 0).xy;
            let tap = mask_tap(u32(abs(t)));
            tap_sum += tap;
            mean += tap * row.x;
            square += tap * row.y;
        }
    }
    let average = mean / tap_sum;
    let contrast = sqrt(max(square / tap_sum - average * average, 0.0));
    let low = spatial.mask_params.y;
    let high = spatial.mask_params.z;
    let t = clamp((contrast - low) / (high - low), 0.0, 1.0);
    return t * t * (3.0 - 2.0 * t);
}

@fragment
fn columns_masked_main(input: VertexOutput) -> @location(0) vec4<f32> {
    let p = vec2<i32>(input.position.xy);
    return finish(column_sums(p), edge_mask(p));
}
