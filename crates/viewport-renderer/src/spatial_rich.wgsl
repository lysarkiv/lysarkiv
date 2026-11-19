
// Texture and Clarity (#128): the spatial stage's "rich" passes, compiled
// after spatial.wgsl into their own module, so the plain and masked
// pipelines above are unchanged. The CPU reference is
// `image_domain::SpatialKernel::finish_row_with`; this file mirrors it
// operation for operation.
//
// `rows_rich_main` writes the plain row sums and an RGBA32F `aux` target:
// the mask moments (zero while unmasked) and the row blurs of the
// sharpening log at Texture's fine and coarse radii. `columns_rich_main`
// completes the sums down the columns, then adds Texture (the soft-limited
// fine-minus-coarse band) and Clarity (the coarse blur against the photo's
// low-resolution base, sampled edge-aware) to the sharpening stops.

struct Rich {
    fine: array<vec4<f32>, 4>,
    coarse: array<vec4<f32>, 4>,
    // fine_radius, coarse_radius, texture_amount, texture_softness
    texture: vec4<f32>,
    // clarity_amount, clarity_softness, midtone_scale, guide_scale
    clarity: vec4<f32>,
    // edge_scale and, for process 9's cells (#152), phase_x, phase_y, step
    edge: vec4<f32>,
    // Process 9 (#172): gate_noise, adaptive_noise, adaptive_max, 0
    presence: vec4<f32>,
}

@group(0) @binding(1)
var<uniform> rich: Rich;

// Per cell: the guide (mean log luminance) and the base.
@group(3) @binding(1)
var base_grid: texture_2d<f32>;

struct Placement {
    // u0, du, v0, dv: plane pixel (x, y) reads cell (u0 + x du, v0 + y dv).
    grid: vec4<f32>,
    // midtone, 0, 0, 0
    midtone: vec4<f32>,
}

@group(3) @binding(2)
var<uniform> placement: Placement;

// `image_domain::CLARITY_GUIDE_FLOOR`.
const GUIDE_FLOOR = 1e-3;

fn fine_tap(distance: u32) -> f32 {
    return rich.fine[distance / 4u][distance % 4u];
}

fn coarse_tap(distance: u32) -> f32 {
    return rich.coarse[distance / 4u][distance % 4u];
}

fn soft_limit(x: f32, softness: f32) -> f32 {
    return x / sqrt(1.0 + (x * x) * softness);
}

struct RichRows {
    @location(0) rows: vec4<f32>,
    @location(1) aux: vec4<f32>,
}

@fragment
fn rows_rich_main(input: VertexOutput) -> RichRows {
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
    let coarse_radius = i32(rich.texture.y);
    let reach = max(fine_radius, coarse_radius);
    var fine_sum = 0.0;
    var fine = 0.0;
    var coarse_sum = 0.0;
    var coarse = 0.0;
    for (var t = -reach; t <= reach; t++) { // unrolled over BAND_REACH
        let q = p.x + t;
        if abs(t) <= reach && q >= 0 && q < size.x {
            let value = prepare(textureLoad(plane, vec2<i32>(q, p.y), 0).rgb).sharpen_log;
            let distance = u32(abs(t));
            if abs(t) <= fine_radius {
                let tap = fine_tap(distance);
                fine_sum += tap;
                fine += tap * value;
            }
            if abs(t) <= coarse_radius {
                let tap = coarse_tap(distance);
                coarse_sum += tap;
                coarse += tap * value;
            }
        }
    }
    return RichRows(row_sums(p), vec4<f32>(moments, fine / fine_sum, coarse / coarse_sum));
}

// `ClarityBase::sample`: the joint bilateral upsampling of the four nearest
// cells around grid point (u, v) for a pixel whose smoothed log is `guide`.
fn sample_base(u: f32, v: f32, guide: f32) -> f32 {
    let size = vec2<i32>(textureDimensions(base_grid));
    let uc = clamp(u, 0.0, f32(size.x - 1));
    let vc = clamp(v, 0.0, f32(size.y - 1));
    let i0 = i32(floor(uc));
    let j0 = i32(floor(vc));
    let i1 = min(i0 + 1, size.x - 1);
    let j1 = min(j0 + 1, size.y - 1);
    let fu = uc - f32(i0);
    let fv = vc - f32(j0);
    let cells = array<vec2<i32>, 4>(
        vec2<i32>(i0, j0),
        vec2<i32>(i1, j0),
        vec2<i32>(i0, j1),
        vec2<i32>(i1, j1),
    );
    let bilinear = array<f32, 4>(
        (1.0 - fu) * (1.0 - fv),
        fu * (1.0 - fv),
        (1.0 - fu) * fv,
        fu * fv,
    );
    var weight_sum = 0.0;
    var sum = 0.0;
    for (var corner = 0; corner < 4; corner++) {
        let cell = textureLoad(base_grid, cells[corner], 0).xy;
        let difference = cell.x - guide;
        let weight = bilinear[corner]
            * (exp(-(difference * difference) * rich.clarity.w) + GUIDE_FLOOR);
        weight_sum += weight;
        sum += weight * cell.y;
    }
    return sum / weight_sum;
}

@fragment
fn columns_rich_main(input: VertexOutput) -> @location(0) vec4<f32> {
    let p = vec2<i32>(input.position.xy);
    let size = vec2<i32>(textureDimensions(plane));
    let columns = column_sums(p);
    var mask = 1.0;
    if spatial.mask_params.z > 0.0 {
        mask = edge_mask(p);
    }
    let fine_radius = i32(rich.texture.x);
    let coarse_radius = i32(rich.texture.y);
    let reach = max(fine_radius, coarse_radius);
    var fine_sum = 0.0;
    var fine = 0.0;
    var coarse_sum = 0.0;
    var coarse = 0.0;
    for (var t = -reach; t <= reach; t++) { // unrolled over BAND_REACH
        let q = p.y + t;
        if abs(t) <= reach && q >= 0 && q < size.y {
            let bands = textureLoad(moments, vec2<i32>(p.x, q), 0).zw;
            let distance = u32(abs(t));
            if abs(t) <= fine_radius {
                let tap = fine_tap(distance);
                fine_sum += tap;
                fine += tap * bands.x;
            }
            if abs(t) <= coarse_radius {
                let tap = coarse_tap(distance);
                coarse_sum += tap;
                coarse += tap * bands.y;
            }
        }
    }
    let fine_blur = fine / fine_sum;
    let coarse_blur = coarse / coarse_sum;
    let texture = rich.texture.z * soft_limit(fine_blur - coarse_blur, rich.texture.w);
    var clarity = 0.0;
    if rich.clarity.x != 0.0 {
        let u = placement.grid.x + f32(p.x) * placement.grid.y;
        let v = placement.grid.z + f32(p.y) * placement.grid.w;
        let base = sample_base(u, v, coarse_blur);
        let difference = base - placement.midtone.x;
        let centre = prepare(textureLoad(plane, p, 0).rgb).sharpen_log;
        let straddle = centre - coarse_blur;
        let weight = exp(-(difference * difference) * rich.clarity.z)
            * exp(-(straddle * straddle) * rich.edge.x);
        clarity = rich.clarity.x * (weight * soft_limit(coarse_blur - base, rich.clarity.y));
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
