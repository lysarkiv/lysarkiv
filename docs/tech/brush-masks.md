### Brush masks (#198, step 5)

> Historical note: this page refers to the former `pwl` tool, removed in #503.

Step 5 of [the design](../design/local-adjustments.md): a third mask kind,
**Brush**, painted by hand (**K** in the Masks tool), with the same edits as
the gradients.

- **Strokes as data.** `MaskShape::Brush { strokes }` holds
  `image_domain::BrushStrokes`: each stroke's points on a 1/65535 grid of
  the as-shot frame (at most 4 096), its radius (0.001…0.5 of the long
  side), feather and flow (0…100) and whether it erases; at most 2 048
  strokes per mask. The list is interned (`brush.rs`): each stroke is stored
  once, linked to the strokes before it, and never freed, so the handle is
  `Copy` and `EditParameters` stays `Copy`; equal lists are one pointer.
  Memory grows with the distinct strokes painted in a session
  (`interned_bytes`), not with the undo states sharing them.
- **Coverage.** Within a stroke a texel's coverage is the largest dab
  falloff over its segments (1 within `radius·(1 − feather)` of the
  polyline, a smoothstep to 0 at `radius`) times the flow, so a stroke does
  not build up over itself. Across strokes painting is `w + c − w·c` and
  erasing `w·(1 − c)`, in order.
- **The raster.** Strokes are rasterised into an 8-bit raster over the
  as-shot frame, 2 048 texels on the long side (2.8 MB at 3:2), accumulated
  in `f32` and quantised once. A global LRU cache of 192 MB holds rasters
  by the strokes' hash and size. The CPU (`BrushField::sample`) and
  `mask.wgsl` sample it bilinearly with texel centres at .5 and clamped
  edges, through the same as-shot → developed-frame affine the gradients
  use; so a brush follows the photo through crop, straighten, turns and
  flips, and regions, tiles, binned levels and exports sample one fixed
  function of position and stay exact.
- **Painting.** `BrushPainter` keeps the committed strokes' accumulator and
  the new stroke's coverage and updates only the texels the new segment
  reaches; each step is published under a live handle
  (`LiveStroke`, written as `{"live":[id, step]}` in the render key and
  skipped on load), and finishing yields the interned strokes with the
  raster already cached, bit for bit what rasterising afresh gives (tested).
  Each drag is one undo step ("Brush Stroke", "Erase Stroke").
- **GPU.** A brush mask occupies a gradient's slot in the final pass's
  uniform with its affine and a layer index into one R8
  `texture_2d_array` (`brush_layers.rs`), at most 34 layers (every mask of
  a frame, the overlay, and as many kept for later frames), reused LRU by
  `RasterKey`. Uploads are recorded in the compositor's pending encoder, so
  they reach the GPU in order with the runs around them; a live tick
  replaces its previous tick's layer (one 2.8 MB upload a tick). The local
  detail columns (step 4) bind the same array.
- **Support culling.** A brush's support is its painting strokes' box
  grown by their radius (`BrushStrokes::bounds`); a brush that paints
  nothing renders nothing unless inverted (`Mask::renders`), so it leaves
  the render key and the bytes as without it.
- **Exact no-op and no schema bump.** Photos without brush masks keep
  main's keys, pipelines and bytes; the pinned hashes and steps 1–4's no-op
  tests are unchanged. The schema is not bumped (18 is Defringe's, #173):
  a brush mask is `"kind": "brush"` with a `strokes` list (`{"radius", "feather", "flow",
  "erase"?, "points": [x, y, …]}`), which an older build rejects as an
  unknown kind, as it would a newer schema.
- **The tool.** **K** (or **+ Brush**) arms the brush, which stays armed
  until K or Esc: a drag paints on the selected brush mask, or adds one
  ("Brush N") when none is selected. **X** (**Erase**) toggles erasing,
  **-** and **+**/**=** scale the size by 0.8 and 1.25 (no `[`/`]`, which
  need Alt on a Danish keyboard). The panel's BRUSH rows (Size, Feather,
  Flow) are the tool's settings for the next strokes, not a mask's; the
  pointer's ring shows the full-effect radius and the feather's end, red
  while erasing. Brush masks are selected by their pin (the first point)
  and are not moved. The 13" fit test covers the panel with the brush
  rows.
- **Commands and CLI.** `develop.mask.stroke {index?, points, radius?,
  feather?, flow?, erase?}` (points `"x,y x,y …"` in the as-shot frame),
  `develop.mask.brush {radius?, feather?, flow?, erase?, factor?}`,
  `develop.mask.erase`, `develop.mask.add {kind: "brush"}`; `ui.inspect`
  reports each brush mask's stroke count and the tool's brush. `pwl
  render`/`pwl export --mask brush,X0,Y0,X1,Y1,…` paints one stroke
  (`radius=`, `feather=`, `flow=` and the usual edits); repeat `--mask` for
  more.
- **Cost.** `stage_bench` on the M2 Ultra (an X-Pro2 RAF, 2560×1600
  viewport at 1:2, medians of 30 ticks; the Studio was shared, load 9–15).
  *Stroke tick* (`brush_stroke_frame`, a stroke growing by a segment each
  tick on the last of 16 brush masks): 3.96 ms, of which the painter's
  incremental update is 0.20 ms; 2.44 ms with one brush mask, against a
  plain tick of 2.02 ms and 4.2–4.7 ms for 16 gradients moving
  (`mask_drag_frame`, the same on main and the branch when run
  interleaved). With Texture and Clarity on the brush
  (`brush_presence_stroke_frame`) 4.82 ms, re-running 7.6 spatial planes a
  tick (step 4's radial drag: 4.64 ms, 9 planes). *Memory per photo*: a
  brush mask's raster is 2.8 MB (2048×1365 bytes), so 16 brush masks
  cache 44.7 MB and hold as much again in GPU layers while shown; the
  painter holds 25.2 MB (two `f32` planes and the raster) only while a
  stroke is drawn; 16 one-stroke masks intern 2 964 bytes of strokes; the
  shared cache stops at 192 MB (64 such rasters). *Export* at 6000×4000
  (median of 3): plain 1 110 ms (main 1 120 ms), one brush mask 1 300 ms
  (+7.7 ns per pixel of develop) and 16 brush masks 1 664 ms (+21 ns),
  cheaper than 16 gradients (1 830 ms); rasterising cold takes 1.5 ms for
  one mask and 12.1 ms for 16. Every other stage is as on main within
  noise, and the exports without brush masks have main's byte sizes.
- **Tests.** Engine: stroke sanitising and grid, coverage and erase rules,
  the painter equal to a fresh raster, cache keys, the field's sampling,
  culling, empty brushes. GPU (`tiled_gpu.rs`): brush masks against the
  CPU twin in the final pass and the detail columns, layers reused and
  replaced. Develop view: live ticks match the CPU twin, Texture under a
  brush re-runs only its planes, an erased-away brush is byte-identical to
  none. Export: brush masks reach full, cropped and binned renders
  exactly, and erasing a brush away changes no byte. Settings: the stroke list round trip, a live stroke not
  written, the shared fixture with a brush (presets, copy and sync).
  Desktop: the tool's K/drag/X/- keys and undo labels, the commands, the
  13" fit. The control demo's masks step paints a band with the brush,
  checks the export changes under it only, then erases it and checks the
  export is byte-identical to before.
