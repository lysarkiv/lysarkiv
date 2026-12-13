### Sharpening drag cost (#138)

A sharpening tick reruns the spatial stage on every drawn plane or tile
(24 at the X-Pro2's 1:2 Fit level, 48 at the K10D's 1:1 tiles). Each run
used to create its RGBA32F row intermediate (and, masked, the RG32F
moments target), a uniform buffer and four bind groups, and to submit its
own command buffer. Now:

- **Pooled intermediates.** `texture_pool::Pool` is the frame pool's
  logic made generic: entries keyed by size and kind, free once only the
  pool holds them, least recently used evicted under a byte cap. The
  spatial stage's intermediates (`ScratchKey`: width, height, masked)
  live in one with their bind groups, under `SPATIAL_SCRATCH_POOL_BYTES`
  (128 MiB: the masked set of a 50 MP photo's binned Fit plane plus the
  1:1 tiles). A tick at 1:1 reuses the one set of its tile size
  (`spatial_scratch_pool()` reports allocations and reuses). Leaving
  Develop trims it with the frame pool.
- **Cached parameters.** Stage uniforms are immutable buffers in a small
  cache keyed by their bytes (32 bind groups), so a tick makes one per
  kernel, not one per tile, and a repeated value makes none.
- **Batched submits.** Stage runs are recorded into one pending encoder.
  A compose, a readback or `wait_idle` submits it with its own work; so
  does every eighth run (`STAGE_RUNS_PER_SUBMIT`). One submit per compose
  was tried first: it left the GPU idle while all 48 tiles were recorded,
  and batches of 6 to 16 were 2–4 ms faster in wall time on the K10D and
  X-Pro2 in interleaved `stage_bench` runs. `TiledCompositor::submits()`
  counts them.
- **Fewer cache scans.** The session computes the stage outputs the
  current edits need once per compose instead of once per inserted plane.

Output is bit for bit what it was: the shaders are unchanged and every
pass clears its pooled target (`LoadOp::Clear`). A GPU test records six
mixed linear and spatial runs and compares them with runs submitted and
read back one at a time; outputs of 12 kernel and size combinations,
previews included, hashed the same before and after the change; and the
parity and pinned-hash tests are untouched.

Measured on an M2 at load average 30 to 115 (every stage marked busy).
Because the load swung so much, the table pairs four interleaved
`stage_bench` runs of main and the change (the same binary `cargo xtask
bench` runs, alternated so both see the same load); medians of CPU / wall
ms per tick:

| Stage | Photo | Before | After |
| --- | --- | --- | --- |
| `sharpen_drag_frame` | GFX 50R | 5.3 / 19.6 | 1.9 / 11.3 |
| `sharpen_drag_frame` | X-Pro2 | 22.9 / 20.4 | 10.9 / 19.9 |
| `sharpen_drag_frame` | K10D | 35.9 / 32.1 | 18.6 / 29.9 |
| `drag_frame` | GFX 50R | 0.27 / 3.2 | 0.34 / 3.2 |
| `drag_frame` | X-Pro2 | 0.46 / 5.9 | 0.38 / 5.5 |
| `drag_frame` | K10D | 0.43 / 4.6 | 0.41 / 4.1 |
| `ui_tick` | GFX 50R | 0.26 / 0.47 | 0.30 / 0.59 |
| `ui_tick` | X-Pro2 | 0.29 / 0.53 | 0.31 / 0.57 |
| `ui_tick` | K10D | 0.31 / 0.37 | 0.32 / 0.66 |

`cargo xtask bench` itself (three runs before, five after) agreed:
`sharpen_drag_frame` 6.2 / 20.0, 23.3 / 20.4 and 39.8 / 33.5 before
against 2.9 / 11.3, 13.2 / 21.0 and 18.6 / 30.4 after. `drag_frame` and
`ui_tick` do not run the spatial stage (`ui_tick` renders no pixels), and
their spread between runs (`drag_frame` wall 3 to 10 ms) is larger than
any difference between the two builds.

The CPU side of a sharpening tick fell by more than half. On the GFX 50R
(one Fit plane) the wall time followed. On the X-Pro2 and K10D it is now
bound by the GPU work of the spatial passes themselves: a microbenchmark
of 48 batched 544² tiles took about 7 ms for the linear pass, 20 ms for
unmasked and 30 ms for masked spatial passes, against 0.35 ms to record
them. Reaching the white balance drag's 3–6 ms there needs a cheaper
shader (shared-memory rows, fewer `log2` per tap), which can change the
output bits and so is left to a follow-up.
