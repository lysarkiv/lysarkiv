// The clipping overlay (#144): a composed display frame with its clipped
// pixels marked. Mirrors `histogram::clipping_overlay_rgb8`.
//
// A pixel clips in a channel at display code 255 (highlights) or 0
// (shadows). Where every channel clips the pixel is solid red (highlights)
// or blue (shadows); where only some do, diagonal stripes in the colour of
// the clipped channels (highlight stripes run one way, shadow stripes the
// other) let the photo show between them. Highlights win over shadows.

struct Overlay {
    // x: show highlights, y: show shadows (1 or 0)
    sides: vec4<f32>,
}

@group(0) @binding(0)
var<uniform> overlay: Overlay;

@group(1) @binding(0)
var frame: texture_2d<f32>;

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
    let pixel = vec2<i32>(floor(input.position.xy));
    let colour = textureLoad(frame, pixel, 0);
    let codes = vec3<u32>(round(colour.rgb * 255.0));
    let high = codes == vec3<u32>(255u);
    let low = codes == vec3<u32>(0u);
    if overlay.sides.x != 0.0 && any(high) {
        if all(high) {
            return vec4<f32>(1.0, 0.0, 0.0, 1.0);
        }
        if ((pixel.x + pixel.y) & 7) < 4 {
            return vec4<f32>(select(vec3<f32>(0.0), vec3<f32>(1.0), high), 1.0);
        }
        return colour;
    }
    if overlay.sides.y != 0.0 && any(low) {
        if all(low) {
            return vec4<f32>(0.0, 0.0, 1.0, 1.0);
        }
        if ((pixel.x - pixel.y) & 7) < 4 {
            return vec4<f32>(select(vec3<f32>(0.0), vec3<f32>(1.0), low), 1.0);
        }
        return colour;
    }
    return colour;
}
