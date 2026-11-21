
// Process 9's Texture and Clarity (#172, #152): the rich passes with the
// coarse band carried as moments on a grid of cells, compiled after
// spatial.wgsl and spatial_rich.wgsl into a module of their own, so the
// earlier processes' pipelines are unchanged. The CPU reference is
// `image_domain::SpatialKernel::finish_row_with` for a kernel with
// moments; this file mirrors it operation for operation.
//
// - `rows_presence_main` (plane size) writes the plain row sums, the row
//   blur of the sharpening log at Texture's fine radius (R32F) and, when
//   masked, the mask moments (RG32F). One loop over the widest of the
//   three radii loads and prepares each tap once for all of them (#184);
//   each sum still takes its own taps in the same order.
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
//
// The two cell steps are compute dispatches in one pass (#184), between
// the two render passes: a workgroup sums each cell of its run once into
// workgroup memory, and every tap of the run reads the sums from there.
// The sums are shared before their division, which each tap still does as
// before, so every value is the one the per-tap loop computed.

// The cells' moments, from `cell_columns_main`.
@group(3) @binding(3)
var cells: texture_2d<f32>;

// The fine band's row blur, from `rows_presence_main`.
@group(3) @binding(4)
var fine_band: texture_2d<f32>;

// The cell steps' targets: the moments by row of cells, then per cell.
@group(2) @binding(1)
var cell_rows_out: texture_storage_2d<rg32float, write>;
@group(3) @binding(5)
var cells_out: texture_storage_2d<rg32float, write>;

// A cell step's run of cells per workgroup, along a row or down a column
// (`PRESENCE_CELL_RUN` in `tiled.rs`), and the most taps either side of it
// (`MAX_KERNEL_RADIUS`; the coarse radius is at most `HALF_COARSE_RADIUS`).
const CELL_RUN = 64u;
const CELL_HALO = 12u;
var<workgroup> run_sums: array<vec3<f32>, CELL_RUN + 2u * CELL_HALO>;

// `[gate_noise, adaptive_noise, adaptive_max, 0]` of `rich.presence`;
// `[edge_scale, phase_x, phase_y, step]` of `rich.edge`.
fn coarse_step() -> i32 {
    return i32(rich.edge.w);
}

struct PresenceRows {
    @location(0) rows: vec4<f32>,
    @location(1) fine: f32,
    // Without a mask the pass has no target here, and nothing reads it.
    @location(2) moments: vec2<f32>,
}

@fragment
fn rows_presence_main(input: VertexOutput) -> PresenceRows {
    let size = vec2<i32>(textureDimensions(plane));
    let p = vec2<i32>(input.position.xy);
    let centre = prepare(textureLoad(plane, p, 0).rgb);
    let chroma_radius = i32(spatial.limits.z);
    let sharpen_radius = i32(spatial.limits.w);
    let masked = spatial.mask_params.z > 0.0;
    let mask_radius = i32(spatial.mask_params.x);
    let fine_radius = i32(rich.texture.x);
    let reach = max(max(chroma_radius, sharpen_radius), max(fine_radius, select(0, mask_radius, masked)));
    var weight_sum = 0.0;
    var chroma = vec3<f32>(0.0);
    var tap_sum = 0.0;
    var detail = 0.0;
    var mask_sum = 0.0;
    var mean = 0.0;
    var square = 0.0;
    var fine_sum = 0.0;
    var fine = 0.0;
    for (var t = -reach; t <= reach; t++) { // unrolled over PRESENCE_REACH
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
            if masked && abs(t) <= mask_radius {
                let tap = mask_tap(distance);
                mask_sum += tap;
                mean += tap * other.sharpen_log;
                square += tap * (other.sharpen_log * other.sharpen_log);
            }
            if abs(t) <= fine_radius {
                let tap = fine_tap(distance);
                fine_sum += tap;
                fine += tap * other.sharpen_log;
            }
        }
    }
    var moments = vec2<f32>(0.0);
    if masked {
        moments = vec2<f32>(mean / mask_sum, square / mask_sum);
    }
    return PresenceRows(vec4<f32>(chroma / weight_sum, detail / tap_sum), fine / fine_sum, moments);
}

// The sums of `l` and `l^2` over row `y`'s pixels in cell `cell`, and
// their count. A cell is one or two pixels across; the two are written
// out, as a loop bounded by the uniform step stays a loop and costs as
// #152's tap loops did.
fn cell_sums(cell: i32, y: i32, width: i32) -> vec3<f32> {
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
    return vec3<f32>(sum, square, pixels);
}

@compute @workgroup_size(CELL_RUN, 1)
fn cell_rows_main(
    @builtin(global_invocation_id) id: vec3<u32>,
    @builtin(local_invocation_index) local: u32,
) {
    let width = i32(textureDimensions(plane).x);
    let size = vec2<i32>(textureDimensions(cell_rows_out));
    let p = vec2<i32>(id.xy);
    let count = (width + i32(rich.edge.y) + coarse_step() - 1) / coarse_step();
    let radius = i32(rich.texture.y);
    let first = p.x - i32(local) - radius;
    for (var k = i32(local); k < i32(CELL_RUN) + 2 * radius; k += i32(CELL_RUN)) {
        let q = first + k;
        if q >= 0 && q < count && p.y < size.y {
            run_sums[k] = cell_sums(q, p.y, width);
        }
    }
    workgroupBarrier();
    if p.x >= size.x || p.y >= size.y {
        return;
    }
    var tap_sum = 0.0;
    var mean = 0.0;
    var square = 0.0;
    for (var t = -radius; t <= radius; t++) { // unrolled over COARSE_REACH
        let q = p.x + t;
        if abs(t) <= radius && q >= 0 && q < count {
            let tap = coarse_tap(u32(abs(t)));
            let sums = run_sums[i32(local) + radius + t];
            let value = vec2<f32>(sums.x / sums.z, sums.y / sums.z);
            tap_sum += tap;
            mean += tap * value.x;
            square += tap * value.y;
        }
    }
    textureStore(cell_rows_out, p, vec4<f32>(mean / tap_sum, square / tap_sum, 0.0, 0.0));
}

// The sums of `cell_rows_main`'s moments over cell row `j`'s plane rows
// (`rows` is its target here), and their count, written out like
// `cell_sums`.
fn cell_row_sums(i: i32, j: i32, height: i32) -> vec3<f32> {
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
    return vec3<f32>(mean, square, count);
}

@compute @workgroup_size(1, CELL_RUN)
fn cell_columns_main(
    @builtin(global_invocation_id) id: vec3<u32>,
    @builtin(local_invocation_index) local: u32,
) {
    let height = i32(textureDimensions(plane).y);
    let size = vec2<i32>(textureDimensions(cells_out));
    let p = vec2<i32>(id.xy);
    let count = (height + i32(rich.edge.z) + coarse_step() - 1) / coarse_step();
    let radius = i32(rich.texture.y);
    let first = p.y - i32(local) - radius;
    for (var k = i32(local); k < i32(CELL_RUN) + 2 * radius; k += i32(CELL_RUN)) {
        let q = first + k;
        if q >= 0 && q < count && p.x < size.x {
            run_sums[k] = cell_row_sums(p.x, q, height);
        }
    }
    workgroupBarrier();
    if p.x >= size.x || p.y >= size.y {
        return;
    }
    var tap_sum = 0.0;
    var mean = 0.0;
    var square = 0.0;
    for (var t = -radius; t <= radius; t++) { // unrolled over COARSE_REACH
        let q = p.y + t;
        if abs(t) <= radius && q >= 0 && q < count {
            let tap = coarse_tap(u32(abs(t)));
            let sums = run_sums[i32(local) + radius + t];
            let value = vec2<f32>(sums.x / sums.z, sums.y / sums.z);
            tap_sum += tap;
            mean += tap * value.x;
            square += tap * value.y;
        }
    }
    textureStore(cells_out, p, vec4<f32>(mean / tap_sum, square / tap_sum, 0.0, 0.0));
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
            fine += tap * textureLoad(fine_band, vec2<i32>(p.x, q), 0).x;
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
