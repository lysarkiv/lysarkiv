// Spot removal (#131): blending a spot's patch over a plane. Each fragment
// reads the patch texel at its own, shifted by `offset` (the patch's texel
// (0, 0) in the plane's texels); the pipeline blends by the patch's opacity
// and keeps the plane's alpha. A scissor keeps it to the patch.

struct Blend {
    offset: vec2<i32>,
    _padding: vec2<i32>,
}

@group(0) @binding(0)
var<uniform> blend: Blend;

@group(1) @binding(0)
var patch_plane: texture_2d<f32>;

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

@fragment
fn fragment_main(input: VertexOutput) -> @location(0) vec4<f32> {
    return textureLoad(patch_plane, vec2<i32>(input.position.xy) - blend.offset, 0);
}
