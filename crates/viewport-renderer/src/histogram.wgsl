// The histogram of a composed display frame (#144): counts of the 8-bit
// display codes of red, green, blue and luminance over the pixels that show
// the photo (not the letterbox). Mirrors `histogram::histogram_reference`.
//
// A workgroup of 16x16 invocations bins a 64x64 block of the frame into
// workgroup-local counters (each invocation 4x4 pixels, strided so the
// loads stay together), then adds the non-zero ones to the global counts.

struct Region {
    // As tiled.wgsl's Frame: screen pixel -> stored (developed) pixel.
    row_x: vec4<f32>,
    row_y: vec4<f32>,
    // screen clip rectangle (x0, y0, x1, y1): the crop
    clip: vec4<f32>,
    warp_x: vec4<f32>,
    warp_y: vec4<f32>,
    warp_w: vec4<f32>,
    warp_k: vec4<f32>,
    // xy: the developed frame's size in stored pixels; zw: the frame's size
    bounds: vec4<f32>,
}

const BINS: u32 = 256u;
const BLOCK: u32 = 64u;
const OUTSIDE: vec2<f32> = vec2<f32>(-1.0e9, -1.0e9);

@group(0) @binding(0)
var<uniform> region: Region;

@group(0) @binding(1)
var frame: texture_2d<f32>;

// Red, green, blue and luminance, 256 bins each.
@group(0) @binding(2)
var<storage, read_write> counts: array<atomic<u32>, 1024>;

var<workgroup> local_counts: array<atomic<u32>, 1024>;

// tiled.wgsl's stored_at, on the region's map.
fn stored_at(screen: vec2<f32>) -> vec2<f32> {
    var point = screen;
    if region.warp_w.w != 0.0 {
        let p = vec3<f32>(screen, 1.0);
        let w = dot(region.warp_w.xyz, p);
        if !(w > 0.0) {
            return OUTSIDE;
        }
        let n = vec2<f32>(dot(region.warp_x.xyz, p), dot(region.warp_y.xyz, p)) / w;
        let r2 = dot(n, n);
        if !(r2 <= region.warp_x.w) {
            return OUTSIDE;
        }
        let k = region.warp_k;
        point = n * (1.0 + r2 * (k.x + r2 * (k.y + r2 * k.z)));
    }
    return vec2<f32>(
        dot(region.row_x.xy, point) + region.row_x.z,
        dot(region.row_y.xy, point) + region.row_y.z,
    );
}

fn shows_photo(pixel: vec2<u32>) -> bool {
    let centre = vec2<f32>(pixel) + vec2<f32>(0.5);
    if any(centre < region.clip.xy) || any(centre >= region.clip.zw) {
        return false;
    }
    let stored = stored_at(centre);
    return all(stored >= vec2<f32>(0.0)) && all(stored < region.bounds.xy);
}

@compute @workgroup_size(16, 16)
fn histogram_main(
    @builtin(workgroup_id) group: vec3<u32>,
    @builtin(local_invocation_id) local: vec3<u32>,
    @builtin(local_invocation_index) index: u32,
) {
    for (var bin = index; bin < 4u * BINS; bin = bin + 256u) {
        atomicStore(&local_counts[bin], 0u);
    }
    workgroupBarrier();
    let size = vec2<u32>(region.bounds.zw);
    let origin = group.xy * BLOCK + local.xy;
    for (var j = 0u; j < 4u; j = j + 1u) {
        for (var i = 0u; i < 4u; i = i + 1u) {
            let pixel = origin + vec2<u32>(16u * i, 16u * j);
            if any(pixel >= size) || !shows_photo(pixel) {
                continue;
            }
            let rgb = vec3<u32>(round(textureLoad(frame, vec2<i32>(pixel), 0).rgb * 255.0));
            // Rec. 709 weights in 1/256ths, rounded.
            let luminance = (54u * rgb.r + 183u * rgb.g + 19u * rgb.b + 128u) >> 8u;
            atomicAdd(&local_counts[rgb.r], 1u);
            atomicAdd(&local_counts[BINS + rgb.g], 1u);
            atomicAdd(&local_counts[2u * BINS + rgb.b], 1u);
            atomicAdd(&local_counts[3u * BINS + luminance], 1u);
        }
    }
    workgroupBarrier();
    for (var bin = index; bin < 4u * BINS; bin = bin + 256u) {
        let count = atomicLoad(&local_counts[bin]);
        if count > 0u {
            atomicAdd(&counts[bin], count);
        }
    }
}
