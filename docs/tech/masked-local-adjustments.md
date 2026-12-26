### Masked local adjustments (#198)

> Historical note: this page refers to the former `pwl` tool, removed in #503.

Step 1 of [the local adjustments design](../design/local-adjustments.md): the
engine and the schema, without the Masks tool (step 2). A mask is a weight
from 0 to 1 at every point plus five edits that apply in proportion to it.
Masks are made by command (`develop.mask.add/set/shape/remove`), pasted with
Copy Photo ▸ Masks, and render everywhere: the Develop view, its CPU
fallback, `pwl render`, exports and developed thumbnails.

- **Shapes.** `image_domain::mask` generalises #197's radial mask:
  `MaskShape::Radial` takes a 2×2 matrix (a turned ellipse, `d =
  ‖M·(p − c)‖ₙ`) and `MaskShape::Linear` a signed distance along the
  gradient (0 at `start`, 1 at `end`). The vignette's matrix is
  `diag(sx, sy)` and keeps its own branch on the GPU, so its bytes and the
  pinned hashes are unchanged. A radial's weight falls over the outer
  `feather` share of its radius; `roundness` 100 is the ellipse and lower
  values raise the norm's exponent (`2·4^(1 − r)`) towards a rounded
  rectangle. Invert flips the weight.
- **The as-shot frame.** Points are fractions of the stored frame under its
  EXIF orientation, radii fractions of its long side. `FinalParams`
  resolves them into the stored frame by the orientation's affine
  (`LocalMasks::fields`), and the final pass evaluates each pixel's stored
  point, so crop, straighten, quarter turns, flip, perspective and
  distortion all carry a mask with the content, exactly, in every region,
  tile and binned level.
- **Edits, summed and clamped.** At each pixel `wᵢ` is evaluated once per
  mask. Exposure is `Σ wᵢ·EVᵢ`, clamped to ±4 EV, and applied as #197's
  `LocalExposure` (highlight protection at 0, so brightening rolls off below
  white) after the photo's exposure and before the post-crop vignette.
  Contrast, Highlights, Shadows and Saturation add `Σ wᵢ·pᵢ` to the global
  control (in control units, sent with the masks), clamped to ±100, and run
  the tone step's own formulas, so a mask at weight 1 matches the same global
  edit. Amount scales every edit when the settings are converted.
- **No masks is an exact no-op.** `LocalMasks` is a fixed-capacity list of
  16, so `EditParameters` stays `Copy`; a mask without edits is left out of
  it. With none, the final pass takes today's code path byte for byte (the
  pinned hashes are unchanged), so there is no process bump. A pixel every
  mask leaves at weight 0 renders as without masks.
- **GPU and CPU.** The masks ride in `Vignettes`, the bundle of
  position-dependent final-pass steps, so every path that applies the
  vignettes applies the masks. On the GPU they are part of the frame uniform
  (`MASK_UNIFORM_LEN`: a count, the global tone and six `vec4`s per mask;
  the uniform grew from 400 to 1568 bytes), not a storage buffer as the
  design proposed: no new binding, and 16 masks fit the uniform limits of
  every backend. `mask.wgsl`'s `local_mask` and `MaskField::weight` evaluate
  the same values in the same order; `tiled_gpu.rs` compares them within one
  code for both kinds, invert, rotation and stacking.
- **Culling.** A radial carries its outer box (plus one pixel of margin);
  outside it the weight is the constant 0 (or 1 inverted) without
  evaluating the shape. The test is per pixel, not per tile or strip as the
  design suggested: the box test is a few comparisons, and per-tile lists
  would need a key per tile for no measured gain.
- **Settings, schema 17.** `develop_settings::Mask` (see the schema table).
  `render_key()` keeps only the masks that render (visible, Amount above 0,
  some edit), without names, so naming or hiding an inert mask changes no
  key. The mask controls (`mask.exposure`, `mask.contrast`, …, `mask.amount`)
  are their own registry (`MASK_CONTROLS`) with labels, ranges and
  precision, for step 2's panel.
- **Copy, paste and sync.** `Section::Masks`, unticked by default like Crop
  & Rotate and Spot Removal; ticked, it replaces the target's masks. Reset
  All clears them.
- **Commands.** `develop.mask.add {kind, …shape, …edits}`, `develop.mask.set
  {index, exposure, contrast, highlights, shadows, saturation, amount,
  invert, visible, name}`, `develop.mask.shape {index, …shape}` and
  `develop.mask.remove {index}`; `index` defaults to the Masks tool's
  selected mask, else the last. Each is one undo step ("Add Linear Mask",
  "Mask Exposure", "Move Mask", "Delete Mask", …). Values outside a range
  are clamped; a shape parameter of the other kind is an error.
  `pwl render` and `pwl export` take `--mask linear,X0,Y0,X1,Y1,…` or
  `--mask radial,CX,CY,RX,RY,…` with `KEY=VALUE` edits and options.
  `ui.inspect` reports `masks` in order, each with its name, kind, shape,
  visibility, Amount, Invert, whether it renders, and edits. The control demo's masks step adds
  a linear mask by command and checks that the top band of the photo
  changed and the bottom did not.
- **Cost.** `stage_bench` on the K10D, Mac Studio (M2 Ultra), three
  interleaved runs of main and this branch:
  - **Drag tick** (`mask_drag_frame`: the first of 16 masks dragged, final
    pass only, no source, linear or spatial run): 0.50–0.61 ms of CPU per
    tick (median of runs; one outlier at 1.3 ms), against the vignette
    drag's 0.31–0.50 ms in the same runs and the design's 0.33–0.38 ms
    reference. The wall time per tick is 1.82–1.94 ms with 16 masks, 1.74–2.10
    with one, against 1.71–1.93 ms plain. Other ticks (pan, spot, zoom,
    histogram) are unchanged within the noise.
  - **Export** (`export_full`, `export_masks_1`, `export_masks_16`; JPEG,
    whole frame): without masks it is unchanged (358 ms wall, the same
    bytes as main). One linear mask over the top 30 % with Exposure and
    three tone edits costs 545 ms wall (+0.76 s of summed CPU); 16 masks
    over the frame 607 ms (+2.5 s of CPU).
  - **Why.** On the CPU final pass (`final_pass_at_rgb8`, one full-frame
    mask, single thread on the laptop), a mask with Exposure alone adds
    40–70 ns per pixel, as the design estimated; evaluating a mask's weight
    is about 10 ns of that. A tone edit (Contrast, Highlights, Shadows or
    Saturation) runs the tone step's formulas at each masked pixel, about
    200–300 ns more, which a global Contrast already costs over the whole
    frame today. The design's estimate did not count the tone step. A
    cheaper tone path would help global and local edits alike and is left
    for its own change.
- **Tests.** Settings: round trip, clamping, the cap, the 16 → 17
  migration, the render key. Engine: GPU against the CPU twin; no masks and
  masks without edits byte-identical; the vignette's pinned hashes.
  Render-core: a mask darkens the top of an export and nothing beyond its
  reach, a region equals the whole frame's crop, a binned level stays exact,
  a quarter turn carries the mask with the content, Reset All clears it.
  Desktop: each command is one undo step and reaches the render;
  `settings_sync` keeps Masks opt-in.
