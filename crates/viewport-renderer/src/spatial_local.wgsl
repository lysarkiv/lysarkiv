// Local Texture and Clarity (#198, step 4): the rich columns with per-pixel
// amounts, compiled after spatial.wgsl, spatial_rich.wgsl and mask.wgsl
// into a module of their own, so the global pipelines are unchanged; a
// plane no such mask reaches runs those. The CPU reference is
// `image_domain::LocalDetail::amounts` in
// `SpatialKernel::finish_row_local`.
//
// `columns_rich_local_main` is `columns_rich_main` with `rich.texture.z`
// and `rich.clarity.x` read per pixel from `local_amounts`; a test keeps
// the two in step.

struct Local {
    // first.x, first.y, step.x, step.y: plane pixel (x, y) is at first +
    // (x step.x, y step.y) in the developed frame.
    frame: vec4<f32>,
    // count, global Texture, global Clarity (control units), terms (bit 0
    // Texture, bit 1 Clarity).
    counts: vec4<f32>,
    // TEXTURE_GAIN, CLARITY_GAIN, the controls' MAX, 0.
    gains: vec4<f32>,
    // Per mask (`DETAIL_MASK_FLOATS`): `MaskField::uniform`'s shape, edge
    // and box, then [texture, clarity, parts, 0].
    masks: array<vec4<f32>, 80>,
    // Each mask's further components (step 6, `DETAIL_PARTS_AT`): four
    // slots of five vec4s (`mask_weight`'s four and [mode, 0, 0, 0]).
    parts: array<vec4<f32>, 320>,
    // `image_domain::RangeScene` (`DETAIL_SCENE_AT`), which ranges read the
    // plane under: Lens ▸ Vignetting as `tiled.wgsl`'s lens_a..lens_c
    // (scene[2].w 1 when on), then [exposure, 0, 0, 0].
    scene: array<vec4<f32>, 4>,
}

@group(3) @binding(6)
var<uniform> local_detail: Local;

// The brush masks' rasters (#198, step 5), as `tiled.wgsl`'s.
@group(3) @binding(7)
var brush_rasters: texture_2d_array<f32>;

// One amount: the kernel's own while the term is off or the masks sum to
// 0, else the global formula on the clamped sum.
fn local_amount(on: bool, sum: f32, global: f32, own: f32, gain: f32) -> f32 {
    if !on || sum == 0.0 {
        return own;
    }
    let limit = local_detail.gains.z;
    return gain * (clamp(global + sum, -limit, limit) / limit);
}

// Mask `i`'s weight at `point`, whose input pixel is `rgb`, as
// `tiled.wgsl`'s `frame_mask_weight`.
fn detail_mask_weight(i: i32, point: vec2<f32>, rgb: vec3<f32>) -> f32 {
    let at = 5 * i;
    let parts = i32(local_detail.masks[at + 4].z);
    var c = local_detail.masks[at + 2];
    if parts == 0 {
        return mask_weight(point, rgb, local_detail.masks[at], local_detail.masks[at + 1], c, local_detail.masks[at + 3]);
    }
    let invert = c.z;
    c.z = 0.0;
    var weight = mask_weight(point, rgb, local_detail.masks[at], local_detail.masks[at + 1], c, local_detail.masks[at + 3]);
    for (var j = 0; j < parts; j++) {
        let slot = (i * 4 + j) * 5;
        let mode = local_detail.parts[slot + 4].x;
        if mode > 0.5 && weight <= 0.0 {
            continue;
        }
        let part = mask_weight(
            point,
            rgb,
            local_detail.parts[slot],
            local_detail.parts[slot + 1],
            local_detail.parts[slot + 2],
            local_detail.parts[slot + 3],
        );
        weight = combine_part(weight, part, mode);
    }
    if invert != 0.0 {
        return 1.0 - weight;
    }
    return weight;
}

// Texture's and Clarity's amounts at plane pixel `p`, the kernel's being
// `own`; range masks read the plane's own pixel there.
// `tiled.wgsl`'s `lens_falloff` on the scene's lens field, operation for
// operation, at a developed-frame point.
fn scene_lens_falloff(stored: vec2<f32>) -> f32 {
    let a = local_detail.scene[0];
    let b = local_detail.scene[1];
    let c = local_detail.scene[2];
    let q = (stored - a.xy) * a.zw;
    let d = clamp(sqrt(q.x * q.x + q.y * q.y), 0.0, 1.5);
    let soft = select(pow(d, b.x), 0.0, d <= 0.0);
    if b.w == 0.0 {
        return soft;
    }
    let m = b.y;
    let band = b.z;
    let hard = (smoothstep(m - band, m + band, d) - c.x) / (c.y - c.x);
    return soft + (hard - soft) * b.w;
}

// `image_domain::RangeScene::pixel`: the plane pixel as the final pass's
// ranges read it, after its lens gain and exposure.
fn scene_pixel(rgb: vec3<f32>, point: vec2<f32>) -> vec3<f32> {
    var linear = rgb;
    if local_detail.scene[2].w != 0.0 {
        linear = linear * exp2(local_detail.scene[2].z * scene_lens_falloff(point));
    }
    return linear * local_detail.scene[3].x;
}

fn local_amounts(p: vec2<i32>, own: vec2<f32>) -> vec2<f32> {
    let point = local_detail.frame.xy + vec2<f32>(p) * local_detail.frame.zw;
    let count = i32(local_detail.counts.x);
    let rgb = scene_pixel(textureLoad(plane, p, 0).rgb, point);
    var texture = 0.0;
    var clarity = 0.0;
    for (var i = 0; i < count; i++) {
        let at = 5 * i;
        let weight = detail_mask_weight(i, point, rgb);
        if weight > 0.0 {
            let edits = local_detail.masks[at + 4];
            texture += edits.x * weight;
            clarity += edits.y * weight;
        }
    }
    let terms = u32(local_detail.counts.w);
    return vec2<f32>(
        local_amount((terms & 1u) != 0u, texture, local_detail.counts.y, own.x, local_detail.gains.x),
        local_amount((terms & 2u) != 0u, clarity, local_detail.counts.z, own.y, local_detail.gains.y),
    );
}

@fragment
fn columns_rich_local_main(input: VertexOutput) -> @location(0) vec4<f32> {
    let p = vec2<i32>(input.position.xy);
    let size = vec2<i32>(textureDimensions(plane));
    let amounts = local_amounts(p, vec2<f32>(rich.texture.z, rich.clarity.x));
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
    let texture = amounts.x * soft_limit(fine_blur - coarse_blur, rich.texture.w);
    var clarity = 0.0;
    if amounts.y != 0.0 {
        let u = placement.grid.x + f32(p.x) * placement.grid.y;
        let v = placement.grid.z + f32(p.y) * placement.grid.w;
        let base = sample_base(u, v, coarse_blur);
        let difference = base - placement.midtone.x;
        let centre = prepare(textureLoad(plane, p, 0).rgb).sharpen_log;
        let straddle = centre - coarse_blur;
        let weight = exp(-(difference * difference) * rich.clarity.z)
            * exp(-(straddle * straddle) * rich.edge.x);
        clarity = amounts.y * (weight * soft_limit(coarse_blur - base, rich.clarity.y));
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
