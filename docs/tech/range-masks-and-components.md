### Range masks and components (#198, step 6)

> Historical note: this page refers to the former `pwl` tool, removed in #503.

Step 6 of [the design](../design/local-adjustments.md): masks that select by
**brightness** or **colour**, and masks built from several **components**
that add, subtract or intersect.

- **Ranges.** Two more kinds of `MaskShape` (`image_domain::range`):
  - A **luminance range** selects CIE L\* (of linear sRGB's luminance)
    from `low` to `high` (0…100), each edge softened by a smoothstep over
    0.5 + 30·feather L\* units.
  - A **colour range** works on OKLab's chroma divided by its lightness
    (`a/L`, `b/L`, with L floored at 0.05), so the same colour selects
    the same in shade and in sun. It selects within `range`·0.3 of the
    point at `hue` (degrees) and `saturation` (1 is a ratio of 0.5),
    softened over 0.01 + 0.15·feather. Lightness below 0.02 selects
    nothing, fading in up to 0.12, so noise in the blacks has no colour.
  - A range is never culled: it can reach any pixel.
- **Components.** A mask is its first component plus up to four more
  (`MAX_PARTS`), each with a `MaskMode`, combined in order:
  - add is `max(w, c)`;
  - subtract is `w·(1 − c)`, like a brush's erase;
  - intersect is `w·c`.

  A narrowing mode is skipped where the weight is already 0. The invert
  applies to the result. A single component still carries its own invert,
  which is the path of steps 1–5 unchanged. A mask has at most one brush.
  Support culling follows the modes: a plane is left out where the first
  component and every added one are zero, or where any intersected one
  is. A subtracted component never culls, and neither does an inverted
  combined mask.
- **Where ranges sample.** The final pass reads a range on the *exposed
  scene-linear* pixel: after demosaic, the camera matrix, the stale-WB
  correction, lens falloff and global Exposure, and before the masks'
  own edits and the tone curve. So a mask never changes its own
  selection, and global Exposure moves what a luminance range selects
  as the photo's brightness moves.
  - The Option/O overlay evaluates the same function on the same pixel,
    so what it tints is what the edits reach.
  - Pick (colour only) takes the mean of the full-resolution source
    pixels in a 17×17 patch, in the working space under the current white
    balance, leaving out pixels at the highlight roll-off. The colour's
    gain is irrelevant to a colour range. Luminance has no pick.
- **Tiles, regions and binned levels.** The range reads the pixel it
  edits and nothing else, so a tile, a region and an export strip compute
  exactly what the whole frame does at that pixel. Tests check this at
  the latest process (below). A binned level (1:2, 1:4…) reads the
  binned pixel, so a feathered edge is as smooth as the level and a
  1-pixel speck the size of one source pixel can fall out of a range at
  fit. This is the same trade the global controls make; the 1:1 view
  and exports read full resolution.
- **The spatial stage.** A component with Texture or Clarity is
  evaluated in the spatial stage too, and it reads the same pixel
  definition as the final pass. Each plane takes its *input* pixel
  (linear, after Defringe, #173) through `image_domain::RangeScene`: the
  Lens ▸ Vignetting gain at that point, then global Exposure, the final
  pass's two steps in its order and operations.
  - `spatial_local.wgsl` carries the scene at the end of its uniform
    (`DETAIL_SCENE_AT`, 16 floats). Its lens falloff is a copy of
    `tiled.wgsl`'s, which stays untouched.
  - The scene is identity on a plane unless a mask that reaches it has a
    range (luminance or colour: the colour range's L floor and dark fade
    are not gain-invariant). Only then do Exposure and Lens ▸ Vignetting
    join that plane's spatial key (`SpatialPlane::key`), so they never
    rerun the stage otherwise. With such a mask, which reaches every
    plane (below), an Exposure or Lens ▸ Vignetting drag reruns the
    stage everywhere, at the cost of a range drag
    (`range_presence_drag_frame`).
  - Three differences remain:
    - The final pass reads the stage's *output*: after sharpening, noise
      reduction and the plane's own Texture/Clarity. The stage cannot
      read its own output. The difference is at texture scale; at
      Texture ±100 on a strongly textured plane, a 4 L\* wide range's
      weight moves by 0.03 on average and 0.31 at worst
      (`the_stage_s_own_output_is_the_one_difference_in_a_range_s_sample`
      pins the bounds). So the Option overlay, which the final pass
      draws, can differ that much from where Texture/Clarity apply.
    - During a white-balance drag the final pass applies the stale-WB
      correction to planes not yet redeveloped. The stage does not, and
      it is not keyed on it, so a drag does not rerun the stage per
      tick. The planes are redeveloped when it settles.
    - The final pass resamples the plane at screen pixels (supersampled
      across warps); the stage reads plane pixel centres.
  - Because a range is never culled, a detail mask with a range reaches
    every plane, and a drag of its range reruns all of them
    (`range_presence_drag_frame`). A plain gradient drag still reruns
    only the planes under it.
- **GPU.** Each mask's `local_mask` slots in `tiled.wgsl` take kind 4
  (luminance) or 5 (colour), with the parameters in the first vec4.
  - The further components sit after the 16 masks in the final pass's
    uniform: four slots of 20 floats per mask. That makes the uniform
    1 672 floats, and the detail columns' (`spatial_local.wgsl`) take the
    same.
  - `mask.wgsl` evaluates ranges with the CPU twin's constants. GPU and
    CPU agree within one 8-bit code (tests).
  - A mask without components skips the parts loop. A frame without
    ranges keeps main's pipelines, keys and bytes.
- **Settings (no schema bump).**
  - A range on its own is `{"kind": "luminance", "low", "high",
    "feather"}` or `{"kind": "colour", "hue", "saturation", "range",
    "feather"}`.
  - A mask with components is `{"kind": "combined", "components":
    [first, {"mode": "add"|"subtract"|"intersect", …shape}…]}`, the
    first without a mode.
  - An older build rejects these as an unknown kind, as it would a newer
    schema. Masks without ranges or components write and hash exactly as
    before, so the pinned hashes are unchanged, and schema 18 (Defringe)
    stays current.
- **The tool.**
  - The panel's COMPONENTS list shows each row's mode button (+, −, ∩;
    a click turns it), its kind and a delete button. Selecting a row
    selects that component, its handles on the canvas and its sliders:
    LUMINANCE RANGE has Low, High and Feather; COLOUR RANGE has Hue,
    Saturation, Range, Feather and **Pick**.
  - **+** adds a Luminance Range, a Colour Range, a Linear, a Radial or
    (if the mask has none) a Brush. A new range intersects and a new
    shape adds.
  - Deleting the first component makes the next one the first, so a
    range alone is a whole-photo mask.
  - The undo labels are "Add Luminance Component", "Component Mode",
    "Delete Mask Component", "Luminance Range", "Colour Range" and
    "Pick Mask Colour".
  - The 13" fit test covers the panel with its Components section and
    add button; the UI check `range_masks_and_components` covers a mask of
    three components, the mode buttons and Pick.
- **Commands and CLI.**
  - The commands are `develop.mask.component.add {index?, kind, mode?}`,
    `develop.mask.component.set {index?, component?, mode?, …shape}`,
    `develop.mask.component.remove {index?, component?}` and
    `develop.mask.pick {index?, component?, x, y}` (or `{armed}`).
  - `develop.mask.add` and `.shape` take `kind: "luminance"|"colour"`
    and their parameters, and `ui.inspect` lists each combined mask's
    components with their modes.
  - `pwl render`/`pwl export --mask luminance,LOW,HIGH,…` or
    `--mask colour,HUE,SAT,RANGE,…` add a range mask, with `feather=` and
    the usual edits.
  - `--mask-component MODE,KIND,…` (a shape, or a range without edits)
    appends a component to the `--mask` before it.
- **Cost.** `stage_bench` on the M2 Ultra uses an X-Pro2 RAF and a
  2560×1600 viewport at 1:2, with medians of 30 ticks. Branch and main
  were run five times interleaved on a shared Studio (load 4–32), three
  before the CPU fix below and two after.
  - *Range drag tick* (`range_mask_drag_frame`, the Low of a luminance
    range intersected with each of 16 gradients moving): 5.6 ms (3.3–6.0
    over five runs), and 1.96 ms with one mask, against 1.73 ms for a
    plain tick and 3.89 ms for 16 gradients moving (main 3.78 ms). The
    extra is one L\* per mask per pixel on the GPU.
  - With Texture and Clarity on a range-only mask
    (`range_presence_drag_frame`): 12.4 ms. It reruns all 720 planes,
    as the global Texture drag does (`presence_drag_frame`, 12.1 ms).
  - *Export* at 6000×4000 (medians of 3):
    - one range mask: 1 444 ms (plain 1 130 ms);
    - 16 range-intersected gradients: 2 443 ms;
    - the same with Texture/Clarity: 3 177 ms;
    - against 16 plain gradients: 1 849 ms (main 1 833 ms).

    That is 1.5 ns per pixel per mask more than plain gradients:
    one L\* (a cube root) per mask per pixel.
  - The first runs showed 16-mask CPU exports 6–10 % slower than main:
    a branch per mask on its components spoiled the loop's code
    generation. `MaskFields` now records whether any mask has
    components, and keeps steps 1–5's loop when none does. The CPU
    micro-benchmark (`MaskFields::apply`, 16 gradients over 24 Mpx) went
    from +27 % to +5 % of main. The exports are now as on main within
    noise:
    - 16 gradients: 1 837–1 861 ms against 1 816–1 844 ms;
    - with Texture/Clarity: 2 185–2 196 ms against 2 152–2 200 ms;
    - 16 brushes: 1 653–1 668 ms against 1 600–1 701 ms.
  - Every stage without ranges is as on main within noise, and every
    export without ranges has main's byte size.
- **Exactness note.** Global Clarity at processes 9+ can differ by one
  code between a region export and the whole frame, with or without
  masks. This was so before step 6: the process 9+ cells do not follow
  the region, and Clarity's base sampling rounds. So the export test
  holds ranges in the final pass exact at the latest process, and
  Texture and Clarity under ranges exact and ±1 at process 6, as step
  4's test does.
- **Tests.**
  - Engine: L\* and OKLab against published values; the range ramps and
    their non-finite fallbacks; the modes and their order; skipping a
    narrowing mode at 0; culling with modes; the uniform layout (a mask
    without parts writes what step 5 wrote); the detail key following
    parts, ranges and the range scene; a range in the stage reading the
    plane under its scene; the bound on the stage's own output (above).
  - Keys (`develop-pyramid`): Exposure and Lens ▸ Vignetting key the
    stage only through a detail mask's range; the stage's weight of a
    plane pixel under its scene equals, bit for bit, the final pass's
    weight of that pixel after its lens gain and Exposure (a rotated
    frame, an off-centre lens, luminance and colour components).
  - GPU (`tiled_gpu.rs`): ranges, inverted ranges, every mode and 16
    masks of five components against the CPU twin, in the final pass and
    the detail columns (those under a scene with Lens ▸ Vignetting and
    Exposure).
  - Develop view: ranges and components at fit and 1:1 against the CPU
    twin, across tiles; a range with Texture/Clarity rerunning the
    spatial stage; the cached plain frame.
  - Export (`render_core.rs`): ranges reach full, cropped and binned
    renders exactly; disjoint ranges intersected (selecting nothing) are
    byte-identical to no mask.
  - Settings: the round trips, clamping, unknown kinds and modes, the
    shared fixture with a combined mask (presets, copy and sync).
  - Desktop: the components panel and commands, pick, undo labels and
    the 13" fit.
  - CLI: `--mask luminance/colour` and `--mask-component`.
  - The control demo intersects the gradient with a luminance range
    (and checks the export narrows), picks a colour by clicking the
    photo, adds a luminance-only mask, and screenshots each with the
    overlay on.
