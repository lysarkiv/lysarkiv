@group(0) @binding(0) var<storage, read> film: array<vec4<f32>>;
@group(0) @binding(1) var preview: texture_storage_2d<rgba16float, write>;

@compute @workgroup_size(16, 16)
fn film_output_main(@builtin(global_invocation_id) at: vec3<u32>) {
    let size = textureDimensions(preview);
    if (any(at.xy >= size)) {
        return;
    }
    textureStore(preview, at.xy, quantizeToF16(film[at.y * size.x + at.x]));
}
