// The film's input on the GPU (#336): the pass before the film, as RGBA
// pixels row by row in a storage buffer for film-gpu, counting the pixels
// no plane covered (alpha 0, as `read_film_input` does on the CPU).

@group(0) @binding(0)
var before: texture_2d<f32>;

@group(0) @binding(1)
var<storage, read_write> pixels: array<vec4<f32>>;

@group(0) @binding(2)
var<storage, read_write> uncovered: atomic<u32>;

var<workgroup> local_uncovered: atomic<u32>;

@compute @workgroup_size(16, 16)
fn film_input_main(
    @builtin(global_invocation_id) id: vec3<u32>,
    @builtin(local_invocation_index) index: u32,
) {
    let size = textureDimensions(before);
    if all(id.xy < size) {
        let texel = textureLoad(before, vec2<i32>(id.xy), 0);
        pixels[id.y * size.x + id.x] = texel;
        if texel.a == 0.0 {
            atomicAdd(&local_uncovered, 1u);
        }
    }
    workgroupBarrier();
    if index == 0u {
        let count = atomicLoad(&local_uncovered);
        if count > 0u {
            atomicAdd(&uncovered, count);
        }
    }
}
