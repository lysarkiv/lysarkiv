### Spatial shader cost (#152)

After #138 a sharpening or Presence tick on many tiles was bound by the
spatial passes' GPU time. Profiling them (`viewport-renderer`'s
`spatial_bench` example: 96 batched 544² tiles, GPU timestamps around the
passes, compositors interleaved in one process because the shared M2's
GPU speed swings with other work) found the cost was not the taps'
arithmetic or texel loads but how naga compiles the tap loops for Metal.
Each loop is bounded by a uniform radius, so it stays a loop. It gets
naga's forced loop bound (two counters per iteration), and each tap
looks up its weight with a dynamic `[d / 4][d % 4]` index into a
uniform array. Replacing only that lookup with a constant cut a Texture
run by about 30 %. Removing the loads or the `log2` per tap saved
little.

- **Unrolled tap loops.** Each tap loop in `spatial.wgsl` and
  `spatial_rich.wgsl` is marked `// unrolled over NAME`, naming the
  radius that bounds it (`REACH`, `MASK_REACH`, `BAND_REACH`). Its body
  skips a tap by an `if` rather than `continue`. `unroll.rs`, a
  line-based preprocessor of about 100 lines, writes such a loop out once
  per tap from `-NAME` to `NAME`, each copy a block with the counter as a
  `const`. Every weight index then folds to a constant and the loop
  bookkeeping disappears. The copies are the loop's iterations in order,
  each skipping what it skipped, so the shader does the same arithmetic in
  the same order.
- **Per-kernel variants.** Unrolling every loop to the widest reach (12)
  was tried first. The copies a kernel never takes still cost: code
  size, and a uniform test each. A masked kernel then ran little faster
  than before. So each kernel gets passes unrolled over its own radii
  (`SpatialVariant`: plain, masked or rich, and the chroma/sharpening,
  mask and band reaches). A drag that changes only amounts (Amount,
  Masking's strength, Texture, Clarity) stays on one variant. Radius and
  Masking from zero move to another.
- **No hitch on a new variant.** A cold Metal compile of one variant's
  two pipelines took about 0.3 s, and 10–25 ms once the system's shader
  cache has it. The compositor therefore still compiles the generic
  passes at construction, like before: the loops as written, bounded by
  the uniform radii. A kernel's first run starts its own variant's
  compile on a background thread and runs the generic passes until it is
  done. `TiledCompositor::prepare_spatial` compiles a variant
  synchronously, for tests and benchmarks. Variants are kept for the
  compositor's life; there are a few dozen at most per session.

Tried and dropped:

- A compute-shader row pass staging the row in workgroup memory was
  about 5 ms slower per 96 tiles than the fragment pass, with 64×4 and
  64×1 workgroups alike.
- Storing one tap per `vec4` (a constant-stride lookup) gained about
  14 % on its own and nothing once the loops were unrolled.
- `create_shader_module_trusted` without runtime checks gained about
  20 % on the loops but was 5–10 % slower on the unrolled variants, and
  would have needed `unsafe`.

**Bits.** The unrolled variants compute what the generic passes compute,
bit for bit, so a drag that switches from generic to specialised passes
mid-way shows no change. This was not assumed: unrolling the 4-corner
loop in Clarity's base sampling let Metal reorder its `exp` weights and
moved a few values of a Clarity kernel by one half-float step, so that loop
stays a loop. `unrolled_tap_loops_render_the_rolled_loops_bit_for_bit`
(`tiled_gpu.rs`) compares a compositor that specialises with one that
never does (`with_rolled_spatial_loops`). It covers 48 kernels
(defaults; strong sharpening with Masking; Texture; sharpening, Masking,
Texture and Clarity together; at ISO 100, 3200 and none; level scales 1,
½ and ¼; the mask and detail previews), on 61×37, 130×71 and 9×5 planes.
GPU outputs of 240 kernel and size combinations, up to 300×200, also
hashed the same as main's for both kinds of passes. The CPU twin, the
uniforms and render-core are untouched, so exports, the parity
tolerances and every pinned hash are unchanged. Default settings render
exactly as before. #151's batched-versus-alone test is unchanged and
passes.

`spatial_bench`, median GPU ms per 96 tiles (main's shaders, then the
change, in alternated runs in the quietest of three rounds, load 12–16):

| Kernel | Before | After |
| --- | --- | --- |
| default (chroma 4, sharpen 3) | 42.9 | 23.5 |
| sharpening with Masking (mask 5) | 64.4 | 40.1 |
| Texture (fine 4, coarse 12) | 101.7 | 57.0 |
| Texture + Clarity | 107.3 | 64.7 |
| Texture + Clarity, masked | 125.8 | 78.5 |

`cargo xtask bench --no-record --repeats 5`, main and the change
alternated, median cpu / wall ms per drag tick at Fit (K10D is 48 tiles of
the full-resolution level). The load average was 17–36 throughout, above
the 10–20 of the figures in #152; main's K10D Presence tick measured 60 ms
here against about 50 there.

| Stage | Photo | main (3 runs) | change (3 runs) |
| --- | --- | --- | --- |
| `presence_drag_frame` | K10D | 13.7/59.9, 14.8/63.3, 23.2/59.8 | 14.0/32.2, 13.9/31.8, 19.3/34.3 |
| `presence_drag_frame` | X-Pro2 | 12.2/31.1, 11.9/32.2, 12.7/28.5 | 7.4/18.0, 7.7/18.2, 14.4/20.6 |
| `presence_drag_frame` | GFX | 1.1/9.2, 1.1/9.2, 1.3/9.2 | 2.1/10.8, 1.6/9.3, 3.5/8.5 |
| `sharpen_drag_frame` | K10D | 12.4/27.9, 12.8/28.4, 12.5/28.4 | 13.0/20.1, 17.4/21.1, 17.4/20.8 |
| `sharpen_drag_frame` | X-Pro2 | 11.4/19.8, 11.1/20.0, 9.8/19.5 | 8.4/17.0, 8.5/15.9, 11.3/18.3 |
| `sharpen_drag_frame` | GFX | 1.1/9.2, 1.1/6.1, 1.5/9.2 | 1.6/6.2, 2.0/9.5, 2.1/6.4 |

The K10D Presence tick roughly halves, the sharpening tick drops by about
a quarter, and other stages (`drag_frame` and the rest) are unchanged
within noise. GFX ticks spend little in the spatial stage at Fit. Scaled
by main's slowdown at this load, the K10D Presence tick lands near 26 ms
and sharpening near 17 ms at the load in #152.

Remaining cost. With the loops unrolled, removing the band loops' `log2`,
their plane loads in the rows pass or their moment loads in the columns
pass, or the bounds branches, each made no difference that stood out
from the noise. What is left of the Texture cost appears to be the
coarse band's 25 taps a pixel in each direction. Cutting that further
means computing a different blur (a downsampled coarse band, half-res
moments), which changes output bits and was left out of this change.
Process 9 does that (Presence detail, process 9, below): its coarse band
runs on 2 × 2 cells, and older processes keep this band bit for bit.
