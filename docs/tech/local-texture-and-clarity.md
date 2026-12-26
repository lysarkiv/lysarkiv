### Local Texture and Clarity (#198, step 4)

> Historical note: this page refers to the former `pwl` tool, removed in #503.

Step 4 of [the design](../design/local-adjustments.md): a mask's **Texture**
and **Clarity** (`mask.texture`, `mask.clarity`, −100…100, in the panel's
Presence group between Colour and the radial shape) for softening skin in a
radial or adding clarity to a foreground.

- **Where.** In the spatial stage (#128, #172), with the global presence,
  not in the final pass: the detail bands only exist there. Each plane
  carries an `image_domain::LocalDetail`: the masks with Texture or Clarity
  that reach it (`MaskFields::restricted` to the rectangle of its pixel
  centres, resolved in the developed frame as the final pass resolves
  them), the global controls, and where its pixels are in that frame
  (`first + (x, y)·step`).
- **The amount.** At a pixel the masks' weighted sum `s` (in control
  units) gives `gain · clamp(global + s, ±100) / 100`, the global
  formula on the sum. Where `s` is 0 the kernel's own amount is used, so a
  pixel outside every mask is computed exactly as without masks, and at
  full weight a mask equals the global slider (a render with a radial
  Texture 60 / Clarity 30 is byte-identical at its centre to one with the
  global sliders at 60/30).
- **The local kernel.** `SpatialLook::with_local(LocalTerms)` turns on a
  band the global look would skip (Texture or Clarity at 0 globally), so
  the bands are computed only on planes a mask reaches. Clarity's base is
  read whenever the photo or any mask has Clarity (`has_clarity`).
  `apply_local` and `finish_row_local` are the CPU paths; `apply` and
  `finish_row` call them with no detail.
- **The key.** `SpatialKey.masks` is `MaskFields::detail_key` of the masks
  that reach the plane: their shape, box, Texture and Clarity only, so a
  mask's Exposure or Temp never re-runs the stage, and a plane no mask
  reaches keeps exactly main's key, kernel and pipeline. A drag re-runs the
  planes under the mask's old and new support and no others.
- **GPU.** Two more column-pass modules, `spatial_local.wgsl` (the rich
  kernel, #128) and `spatial_presence_local.wgsl` (process 9's bands and
  cells, #152), with `columns_*_local_main` entry points, two more
  `SpatialKind`s (`RichLocal`, `PresenceLocal`) and a uniform at binding 6
  (`LocalDetail::uniform`: three vec4s and five per mask, 1 328 bytes).
  They are copies of the global columns with the amount taken per pixel;
  `unroll.rs`'s `local_columns_mirror_the_global_ones` checks that each
  differs from its global twin only by those substitutions, so a later
  change to one cannot silently miss the other. Keeping them separate
  leaves the global pipelines' code, and so their output and cost, as on
  main.
- **Process.** No new process: no stored setting renders differently.
  Local Texture and Clarity follow the global controls' minimum, process
  6: below it the look has no presence and the masks' values do nothing
  (`pwl render --process 5` is byte-identical with or without them), and
  the panel's Presence rows are disabled with "Needs process 6", like the
  global ones. From process 9 they use process 9's bands and cells, with
  the photo's Threshold and Size (no local Threshold or Size).
- **Export.** `render-core` resolves one plane for the whole frame, so an
  export with any detail mask runs the local kernel everywhere; on the CPU
  that is exact outside the masks. The axis-aligned path maps each output
  row's pixels to the developed frame by the clarity step it already
  used; the rotated path passes each developed point.
- **Exact no-op.** Masks without Texture or Clarity are filtered out of
  the spatial stage (`LocalEdits::changes_detail`), so photos without
  them keep main's keys, pipelines and bytes; the pinned hashes and steps
  1–3's no-op tests are unchanged.
- **No schema bump.** `MaskEdits.texture` and `.clarity` are omitted
  while 0 and default to 0 when absent (schema 17), as step 3's fields.
- **Commands and CLI.** `develop.mask.set {texture?, clarity?}` ("Mask
  Texture", "Mask Clarity"), `ui.inspect`'s mask edits and `pwl
  render`/`pwl export --mask …,texture=…,clarity=…` come from the mask
  registry.
- **Cost** (`stage_bench` on the M2 Ultra, an X-Pro2 RAF, 2560×1600
  viewport at 1:2, medians of 30 ticks). `mask_presence_drag_frame`, a
  radial mask with Texture 60 and Clarity 40 moving each tick: 4.3 ms,
  re-running 9 spatial planes a tick, against 12.0 ms for a global Presence
  tick (`presence_drag_frame`, 24 planes) and 4.2 ms for `mask_drag_frame`
  (16 final-pass masks). Every other bench is as on main within noise
  (`drag_frame` 1.69/1.70 ms, `mask_drag_frame` 4.16/4.18 ms). Exports at
  6000×4000 (median of 3): plain 1 122 ms, one mask 1 660 ms and 16 masks
  1 863 ms as on main (and the same JPEG sizes), and with Texture and Clarity
  on them 1 912 ms and 2 205 ms (+13 and +14 ns per pixel of develop),
  the cost of a global Presence edit.
- **Region exactness.** The develop view's regions, tiles and binned
  levels match the CPU twin as before. `render-core`'s crops are, as on
  main, not bit-exact against the full render for global Clarity (rarely
  one code) or process 9's presence (its cells follow the crop); the
  export test checks local Texture exactly and Texture with Clarity within
  one code on a crop's interior, under process 6.
- **Tests.** Engine: the amount rule, outside-mask exactness, the key
  ignoring non-detail edits, `restricted`. GPU (`tiled_gpu.rs`): the local
  columns against `apply_local` for processes 6 and 9, three mask sets,
  four plane placements; outside the masks equal to the global run.
  Develop view: only the planes under a mask re-run, the frame matches the
  CPU twin, nothing changes far from the mask, a mask's Exposure re-runs
  nothing. Export: Texture and Clarity reach full, cropped, binned and
  straightened renders and nothing below the mask changes. Desktop: the
  Presence rows (13" fit), their process gate, `develop.mask.set` labels
  and ranges. The control demo's masks step sets Texture 80 and Clarity 60
  on its mask and checks the export's top changes and the bottom does not.
