// Process 9's columns with local Texture and Clarity (#198, step 4),
// compiled after spatial_presence.wgsl, mask.wgsl and spatial_local.wgsl.
// `columns_presence_local_main` is `columns_presence_main` with
// `rich.texture.z` and `rich.clarity.x` read per pixel from
// `local_amounts`; a test keeps the two in step.

@fragment
fn columns_presence_local_main(input: VertexOutput) -> @location(0) vec4<f32> {
    let p = vec2<i32>(input.position.xy);
    let size = vec2<i32>(textureDimensions(plane));
    let amounts = local_amounts(p, vec2<f32>(rich.texture.z, rich.clarity.x));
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
    let texture = amounts.x * soft_limit(band, rich.texture.w);
    var clarity = 0.0;
    if amounts.y != 0.0 {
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
        clarity = amounts.y * (weight * soft_limit(signal - base, rich.clarity.y));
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
