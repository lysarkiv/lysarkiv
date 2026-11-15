// The linear stage: a 3x3 matrix on scene-linear RGB, written to a new
// RGBA16F plane of the same size.

struct Linear {
    rows: array<vec4<f32>, 3>,
}

@group(0) @binding(0)
var<uniform> linear_stage: Linear;

@group(1) @binding(0)
var plane: texture_2d<f32>;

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
    let rgb = textureLoad(plane, vec2<i32>(input.position.xy), 0).rgb;
    return vec4<f32>(
        dot(linear_stage.rows[0].xyz, rgb),
        dot(linear_stage.rows[1].xyz, rgb),
        dot(linear_stage.rows[2].xyz, rgb),
        1.0,
    );
}
