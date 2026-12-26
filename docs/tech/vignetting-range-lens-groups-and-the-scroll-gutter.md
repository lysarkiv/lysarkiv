### Vignetting range, Lens groups and the scroll gutter (#204)

> Historical note: this page refers to the former `pwl` tool, removed in #503.

Thomas, after #197: the vignetting amounts should go beyond 100, the Lens
section should read more clearly, the lens correction and the post-crop
vignette should be told apart, and the scroll bar covered controls in the
side panels.

- **Range.** Lens ▸ Vignetting Correction and Effects ▸ Post-Crop Vignette
  run −200…200. The scale is the same line extended, not a new curve: the
  lens gain stays `2^(amount/100 · 2 · f(d))` (±4 EV at the corners at
  ±200) and the Exposure style's offset `2 EV · amount/100 · mask` (±4 EV
  at the full mask), so a value within ±100 renders byte for byte as
  before (the pinned hashes and the GPU/CPU comparisons are unchanged) and
  needs no process bump. The Exposure style keeps its highlight
  protection at any amount (nothing below white is pushed past it). Paint
  is already black or white at the full mask at ±100; beyond it the same
  formula passes black or white sooner and the encoding clamps it, so the
  black or white reaches further into the picture. No shader changed:
  `tiled.wgsl`, `mask.wgsl` and render-core's twin take the amount as a
  number. Settings schema 16 records the range (see the schema table).
- **Lens groups.** No control sits in the Lens heading's row any more. The
  section shows three groups one under the other: **Profile corrections**
  (its own row, the checkbox), **Distortion**, and **Vignetting
  Correction**, a sub-heading (`edits::GROUPS`) that opens and closes its
  six controls (still `develop.section.lens_vignetting`, so layouts and
  scripts keep working) and, closed, names its amount when set (or "Needs
  process 10"). Beneath it the rows are named for themselves (Amount,
  Midpoint, …); their accessible labels stay full ("Vignetting Correction
  Midpoint"). Lens now starts collapsed, like Transform and Effects, and a
  collapsed Lens heading names what is changed ("Profile off · Distortion
  -12 · Vignetting +60"). The crop panel shows Profile corrections on its
  own row above Distortion too.
- **Two vignettes, two names.** The lens correction is **Vignetting
  Correction** (under Lens: it fixes the lens, over the whole uncropped
  frame, before exposure, in sensor coordinates, so a crop does not move
  it); the creative one is **Post-Crop Vignette** (under Effects: it
  follows the crop). Each group's sub-heading carries a hover hint and an
  accessible description that says so; the registry labels, undo labels,
  hover hints, `pwl render` help, the user guide and this document use
  the same names. The Post-Crop Vignette's sub-heading carries its
  **Detail** toggle, so Effects costs the panel the sub-heading's row.
- **Scroll gutter.** Slint's fluent `ScrollView` draws its bar over the
  content's right 14 px, which covered values and checkboxes in panels
  with 12 px padding. `primitives.slint`'s `PanelScrollView` (the Develop,
  Crop, Masks and Info panels) is this project's own: a non-interactive
  `Flickable` (the wheel scrolls it; a drag over the controls is the
  sliders') beside a `Metrics.scroll-gutter` (8 px) gutter that holds a
  slim thumb (4 px, 6 px while hovered or dragged, `Palette.scroll-thumb`).
  The thumb drags; a click in the gutter beside it brings that part into
  view; the wheel scrolls over the gutter too. The content's right padding
  is `space-xs`, so the controls are exactly as wide as before. The gutter
  stays while everything fits, so nothing moves when a section opens.
- **13" fit.** Opening Lens costs a row for Profile corrections and one
  for the Vignetting Correction sub-heading; collapsing Lens by default
  pays for them. With the histogram collapsed at 1440×891 the panel ends
  62 px above the filmstrip (was 38 px); with Lens open it fits exactly
  (0 px), down to the Vignetting Correction sub-heading and the Effects
  heading, which the fit test checks both ways.
