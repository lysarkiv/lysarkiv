// The spatial stage (process 6, #55): light luminance sharpening and
// edge-aware chroma noise reduction, as two separable passes. The CPU
// reference is `image_domain::SpatialKernel::apply`; this file mirrors it
// operation for operation.
//
// `rows_main` writes, per texel, the row-wise joint bilateral average of the
// chroma `rgb - Y` and the row-wise Gaussian average of `log2(Y + floor)` to
// an RGBA32F intermediate. `columns_main` averages those down the columns,
// with range weights from the original plane, and writes the result to a
// new RGBA16F plane. Taps outside the plane are dropped.

struct Spatial {
    chroma: array<vec4<f32>, 4>,
    sharpen: array<vec4<f32>, 4>,
    // range_scale, chroma_floor, sharpen_floor, amount
    params: vec4<f32>,
    // threshold, limit, chroma_radius, sharpen_radius
    limits: vec4<f32>,
}

@group(0) @binding(0)
var<uniform> spatial: Spatial;

@group(1) @binding(0)
var plane: texture_2d<f32>;

@group(2) @binding(0)
var rows: texture_2d<f32>;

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

fn range_weight(other: f32, centre: f32) -> f32 {
    let difference = other - centre;
    return exp(-(difference * difference) * spatial.params.x);
}

@fragment
fn rows_main(input: VertexOutput) -> @location(0) vec4<f32> {
    let size = vec2<i32>(textureDimensions(plane));
    let p = vec2<i32>(input.position.xy);
    let centre = prepare(textureLoad(plane, p, 0).rgb);
    let chroma_radius = i32(spatial.limits.z);
    let sharpen_radius = i32(spatial.limits.w);
    let reach = max(chroma_radius, sharpen_radius);
    var weight_sum = 0.0;
    var chroma = vec3<f32>(0.0);
    var tap_sum = 0.0;
    var detail = 0.0;
    for (var t = -reach; t <= reach; t++) {
        let q = p.x + t;
        if q < 0 || q >= size.x {
            continue;
        }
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
    return vec4<f32>(chroma / weight_sum, detail / tap_sum);
}

fn gain(detail: f32) -> f32 {
    let magnitude = clamp(abs(detail) - spatial.limits.x, 0.0, spatial.limits.y);
    let signed = select(magnitude, -magnitude, detail < 0.0);
    return exp2(spatial.params.w * signed);
}

@fragment
fn columns_main(input: VertexOutput) -> @location(0) vec4<f32> {
    let size = vec2<i32>(textureDimensions(plane));
    let p = vec2<i32>(input.position.xy);
    let centre = prepare(textureLoad(plane, p, 0).rgb);
    let chroma_radius = i32(spatial.limits.z);
    let sharpen_radius = i32(spatial.limits.w);
    let reach = max(chroma_radius, sharpen_radius);
    var weight_sum = 0.0;
    var chroma = vec3<f32>(0.0);
    var tap_sum = 0.0;
    var blurred = 0.0;
    for (var t = -reach; t <= reach; t++) {
        let q = p.y + t;
        if q < 0 || q >= size.y {
            continue;
        }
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
    let scale = gain(centre.sharpen_log - blurred / tap_sum);
    return vec4<f32>((vec3<f32>(centre.luma) + chroma / weight_sum) * scale, 1.0);
}
