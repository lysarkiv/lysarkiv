### Histogram and clipping (#144)

The Develop panel opens with a **Histogram** section (heading id
`histogram`, collapsible like the others). The header selector offers
Colour (the default RGB overlay), Luminance, and RGB Parade (side-by-side
channels on a shared scale). The clipping triangles stay put: shadows
at the left and highlights at the right. **J** (develop scope), **View ▸
Show Clipping** and a click on a triangle turn on a clipping overlay in the
viewport.

- **What is counted.** The composed, output-referred viewport frame after
  every stage and the final pass: the display codes the screen shows, never
  scene-linear values. 256 bins per channel, one per 8-bit code, plus a
  luminance bin from Rec. 709 weights on the codes
  (`(54 R + 183 G + 19 B + 128) >> 8`). Only pixels that show the photo
  count: the letterbox and anything outside the crop do not (the same
  screen-to-developed mapping, crop rectangle and warp as `tiled.wgsl`).
  The histogram therefore describes what is on screen: the whole photo at
  Fit, the visible part when zoomed in. That is a deliberate,
  cheap choice; a whole-photo histogram at 100 % would need a separate
  render.
- **GPU path.** `histogram.wgsl` is a compute pass over the composed
  frame: a 16×16 workgroup bins a 64×64 block into workgroup-local atomic
  counters and adds the non-zero ones to 4 × 256 global `u32`s, which are
  copied to a mapped buffer. Like a compose, it is one queue submit that
  takes along any stage runs still recorded (#138). The readback is 4 KiB
  and asynchronous
  (`TiledCompositor::histogram` returns a `PendingHistogram`;
  `DevelopView::poll_histogram` collects finished ones, at most four in
  flight, newest wins), so a drag tick never waits for it. It counts only
  frames that passed the presentation gate, and never during a sharpening
  mask/detail preview (the histogram keeps the photo's last one). The CPU
  fallback (#25) counts its own composed frame with
  `histogram::histogram_reference`, the GPU pass's reference;
  `tiled_gpu.rs` checks they agree up to the pixels on the photo's edge
  (a sub-pixel rounding difference there), and that the GPU overlay
  equals the CPU one byte for byte.
- **No reruns.** The pass reads the frame the compositor already drew, so a
  slider tick costs one more small compute dispatch and no source, linear or
  spatial run; frame readbacks stay zero (histogram readbacks are counted
  apart, `stats().histogram_readbacks`). `develop_view.rs`, the ui_check
  exposure drag to +3, the control demo and the `histogram_frame` bench
  check this. The UI check waits for a fresh histogram after each exposure
  change before moving again. This checks for live updates while the pointer
  is held without assuming how fast the GPU readback finishes.
- **Clipping.** A channel clips at display code 255 (highlights) or 0
  (shadows). The triangles light up when any photo pixel clips on that
  side, in the colour of the clipped channels (white when all three); their
  labels give the share per channel ("Highlight clipping: red 5.00 %, …").
- **Colours and sizes.** They are design tokens in `theme.slint` (#150):
  Palette's `histogram-*` and `clipping-*` colours, and DevelopMetrics'
  `histogram-height` and `clipping-*` sizes. The overlay shader's pure
  red, green and blue match `clipping-red`, `clipping-green` and
  `clipping-blue`.
- **Overlay.** `clipping.wgsl` draws the composed frame into a second
  pooled frame with the clipped pixels marked: solid red where every
  channel is at 255, solid blue where every channel is at 0, and where only
  some channels clip, diagonal stripes in the colour of the clipped
  channels (highlights `/`, shadows `\`) with the photo showing between
  them. The histogram reads the clean frame, so the overlay never changes
  it. It is a viewport display mode like `view.detail_preview`: render-core
  never sees it, so exports are always the photo.
- **Commands.** `develop.histogram_type` takes `{"type": "colour" |
  "luminance" | "parade"}` and saves it in app-wide preferences.
  `view.clipping` (`{"shown": bool?, "side": "both" |
  "highlights" | "shadows"?}`): with no `shown` it toggles (J: off if any
  side shows, otherwise both), and a triangle click toggles its own side.
  Hovering a triangle shows that side while the pointer is there. The
  setting stays on across photos until turned off. `ui.inspect` reports
  `histogram_type`, `histogram` (pixels, means, per-side counts and clipped channels, and a
  16-bin summary) and `clipping` (what clips and what the overlay shows).
- **Panel.** Rust smooths the 256-bin curves and passes their outlines to
  Slint as vector paths. Slint draws them at the current screen resolution,
  including on Retina. Clipping bins do not set the vertical scale or
  spill into neighbouring bins during smoothing. The 86 px plot sits
  above the scrolling controls and cannot be reordered. Folding the
  histogram or hiding it in the panel checklist stops counting. Hiding it
  saves `histogram` in the app-wide `develop.panel.hidden` list without
  changing the fold or type. Reset Panel Layout shows it again; clipping
  does not need the histogram counts.
