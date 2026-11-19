
// Process 9's Texture and Clarity (#172, #152): the rich passes with the
// coarse band carried as moments on a grid of cells, compiled after
// spatial.wgsl and spatial_rich.wgsl into a module of their own, so the
// earlier processes' pipelines are unchanged. The CPU reference is
// `image_domain::SpatialKernel::finish_row_with` for a kernel with
// moments; this file mirrors it operation for operation.
//
// - `rows_presence_main` (plane size) writes the plain row sums and an
//   RGBA32F `aux`: the mask moments (zero while unmasked) and the row blur
//   of the sharpening log at Texture's fine radius.
// - `cell_rows_main` (cells across × plane rows) averages `l` and `l^2`
//   over each row's pixels in a cell (`step` across, the first `step -
//   phase`), then blurs them along the row of cells by the coarse taps.
// - `cell_columns_main` (cells across × cells down) averages those over a
//   cell's rows, then blurs them down the column of cells.
// - `columns_presence_main` (plane size) completes the plain sums and the
//   fine band down the column, reads the coarse moments back bilinearly,
//   and adds Texture (the fine-minus-coarse band, gated by the local
//   variance against the noise) and Clarity (the coarse mean moved towards
//   the fine band where the variance is detail, against the photo's base)
//   to the sharpening stops.

// The cells' moments, from `cell_columns_main`.
@group(3) @binding(3)
var cells: texture_2d<f32>;

// `[gate_noise, adaptive_noise, adaptive_max, 0]` of `rich.presence`;
// `[edge_scale, phase_x, phase_y, step]` of `rich.edge`.
fn coarse_step() -> i32 {
    return i32(rich.edge.w);
}

@fragment
fn rows_presence_main(input: VertexOutput) -> RichRows {
    let size = vec2<i32>(textureDimensions(plane));
    let p = vec2<i32>(input.position.xy);
    var moments = vec2<f32>(0.0);
    if spatial.mask_params.z > 0.0 {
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
        moments = vec2<f32>(mean / tap_sum, square / tap_sum);
    }
    let fine_radius = i32(rich.texture.x);
    var fine_sum = 0.0;
    var fine = 0.0;
    for (var t = -fine_radius; t <= fine_radius; t++) { // unrolled over FINE_REACH
        let q = p.x + t;
        if abs(t) <= fine_radius && q >= 0 && q < size.x {
            let value = prepare(textureLoad(plane, vec2<i32>(q, p.y), 0).rgb).sharpen_log;
            let tap = fine_tap(u32(abs(t)));
            fine_sum += tap;
            fine += tap * value;
        }
    }
    return RichRows(row_sums(p), vec4<f32>(moments, fine / fine_sum, 0.0));
}

// The mean `l` and `l^2` over row `y`'s pixels in cell `cell`. A cell is
// one or two pixels across; the two are written out, as a loop bounded by
// the uniform step stays a loop and costs as #152's tap loops did.
fn cell_mean(cell: i32, y: i32, width: i32) -> vec2<f32> {
    let x = cell * coarse_step() - i32(rich.edge.y);
    var sum = 0.0;
    var square = 0.0;
    var pixels = 0.0;
    if x >= 0 && x < width {
        let log = prepare(textureLoad(plane, vec2<i32>(x, y), 0).rgb).sharpen_log;
        sum += log;
        square += log * log;
        pixels += 1.0;
    }
    if coarse_step() > 1 && x + 1 >= 0 && x + 1 < width {
        let log = prepare(textureLoad(plane, vec2<i32>(x + 1, y), 0).rgb).sharpen_log;
        sum += log;
        square += log * log;
        pixels += 1.0;
    }
    return vec2<f32>(sum / pixels, square / pixels);
}

@fragment
fn cell_rows_main(input: VertexOutput) -> @location(0) vec2<f32> {
    let width = i32(textureDimensions(plane).x);
    let p = vec2<i32>(input.position.xy);
    let count = (width + i32(rich.edge.y) + coarse_step() - 1) / coarse_step();
    let radius = i32(rich.texture.y);
    var tap_sum = 0.0;
    var mean = 0.0;
    var square = 0.0;
    for (var t = -radius; t <= radius; t++) { // unrolled over COARSE_REACH
        let q = p.x + t;
        if abs(t) <= radius && q >= 0 && q < count {
            let tap = coarse_tap(u32(abs(t)));
            let value = cell_mean(q, p.y, width);
            tap_sum += tap;
            mean += tap * value.x;
            square += tap * value.y;
        }
    }
    return vec2<f32>(mean / tap_sum, square / tap_sum);
}

// The mean of `cell_rows_main`'s moments over cell row `j`'s plane rows
// (`rows` is its target here), written out like `cell_mean`.
fn cell_row_mean(i: i32, j: i32, height: i32) -> vec2<f32> {
    let y = j * coarse_step() - i32(rich.edge.z);
    var mean = 0.0;
    var square = 0.0;
    var count = 0.0;
    if y >= 0 && y < height {
        let value = textureLoad(rows, vec2<i32>(i, y), 0).xy;
        mean += value.x;
        square += value.y;
        count += 1.0;
    }
    if coarse_step() > 1 && y + 1 >= 0 && y + 1 < height {
        let value = textureLoad(rows, vec2<i32>(i, y + 1), 0).xy;
        mean += value.x;
        square += value.y;
        count += 1.0;
    }
    return vec2<f32>(mean / count, square / count);
}

@fragment
fn cell_columns_main(input: VertexOutput) -> @location(0) vec2<f32> {
    let height = i32(textureDimensions(plane).y);
    let p = vec2<i32>(input.position.xy);
    let count = (height + i32(rich.edge.z) + coarse_step() - 1) / coarse_step();
    let radius = i32(rich.texture.y);
    var tap_sum = 0.0;
    var mean = 0.0;
    var square = 0.0;
    for (var t = -radius; t <= radius; t++) { // unrolled over COARSE_REACH
        let q = p.y + t;
        if abs(t) <= radius && q >= 0 && q < count {
            let tap = coarse_tap(u32(abs(t)));
            let value = cell_row_mean(p.x, q, height);
            tap_sum += tap;
            mean += tap * value.x;
            square += tap * value.y;
        }
    }
    return vec2<f32>(mean / tap_sum, square / tap_sum);
}

// The coarse moments at plane pixel `p`: the cells around it, bilinearly.
fn coarse_moments(p: vec2<i32>) -> vec2<f32> {
    let size = vec2<i32>(textureDimensions(cells));
    let step = rich.edge.w;
    let u = (f32(p.x + i32(rich.edge.y)) + 0.5) / step - 0.5;
    let v = (f32(p.y + i32(rich.edge.z)) + 0.5) / step - 0.5;
    let uc = clamp(u, 0.0, f32(size.x - 1));
    let vc = clamp(v, 0.0, f32(size.y - 1));
    let i0 = i32(floor(uc));
    let j0 = i32(floor(vc));
    let i1 = min(i0 + 1, size.x - 1);
    let j1 = min(j0 + 1, size.y - 1);
    let fu = uc - f32(i0);
    let fv = vc - f32(j0);
    var moments = vec2<f32>(0.0);
    moments += ((1.0 - fu) * (1.0 - fv)) * textureLoad(cells, vec2<i32>(i0, j0), 0).xy;
    moments += (fu * (1.0 - fv)) * textureLoad(cells, vec2<i32>(i1, j0), 0).xy;
    if fv > 0.0 {
        moments += ((1.0 - fu) * fv) * textureLoad(cells, vec2<i32>(i0, j1), 0).xy;
        moments += (fu * fv) * textureLoad(cells, vec2<i32>(i1, j1), 0).xy;
    }
    return moments;
}

@fragment
fn columns_presence_main(input: VertexOutput) -> @location(0) vec4<f32> {
    let p = vec2<i32>(input.position.xy);
    let size = vec2<i32>(textureDimensions(plane));
    let columns = column_sums(p);
    var mask = 1.0;
    if spatial.mask_params.z > 0.0 {
        mask = edge_mask(p);
    }
    let fine_radius = i32(rich.texture.x);
    var fine_sum = 0.0;
    var fine = 0.0;
    for (var t = -fine_radius; t <= fine_radius; t++) { // unrolled over FINE_REACH
        let q = p.y + t;
        if abs(t) <= fine_radius && q >= 0 && q < size.y {
            let tap = fine_tap(u32(abs(t)));
            fine_sum += tap;
            fine += tap * textureLoad(moments, vec2<i32>(p.x, q), 0).z;
        }
    }
    let fine_blur = fine / fine_sum;
    let coarse = coarse_moments(p);
    let variance = max(coarse.y - coarse.x * coarse.x, 0.0);
    var band = fine_blur - coarse.x;
    if rich.presence.x > 0.0 {
        band = band * (variance / (variance + rich.presence.x));
    }
    let texture = rich.texture.z * soft_limit(band, rich.texture.w);
    var clarity = 0.0;
    if rich.clarity.x != 0.0 {
        var adaptive = rich.presence.z;
        if rich.presence.y > 0.0 {
            adaptive = min(variance / (variance + rich.presence.y), rich.presence.z);
        }
        let signal = coarse.x + adaptive * (fine_blur - coarse.x);
        let u = placement.grid.x + f32(p.x) * placement.grid.y;
        let v = placement.grid.z + f32(p.y) * placement.grid.w;
        let base = sample_base(u, v, coarse.x);
        let difference = base - placement.midtone.x;
        let centre = prepare(textureLoad(plane, p, 0).rgb).sharpen_log;
        let straddle = centre - coarse.x;
        let weight = exp(-(difference * difference) * rich.clarity.z)
            * exp(-(straddle * straddle) * rich.edge.x);
        clarity = rich.clarity.x * (weight * soft_limit(signal - base, rich.clarity.y));
    }
    let total = stops(columns.detail, mask) + texture + clarity;
    let preview = spatial.mask_params.w;
    if preview == 1.0 {
        return vec4<f32>(vec3<f32>(preview_linear(mask)), 1.0);
    }
    if preview == 2.0 {
        return vec4<f32>(vec3<f32>(preview_linear(0.5 + total)), 1.0);
    }
    return vec4<f32>(columns.base * exp2(total), 1.0);
}
