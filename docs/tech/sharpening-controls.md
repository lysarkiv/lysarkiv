### Sharpening controls (#127)

> Historical note: this page refers to the former `pwl` tool, removed in #503.

Process 6's sharpening was fixed (#55). Four registry controls now set it,
in a Detail section (panel heading "Sharpening", sliders
`slider.detail.sharpen_amount`, `…_radius`, `…_detail`, `…_masking`):

| Control | Range (default) | Maps to the operator |
|---|---|---|
| Amount | 0…150 (40) | gain `1.2 · A / 40` on the log-luminance detail; 0 turns sharpening off, the chroma noise reduction stays |
| Radius | 0.5…3.0 px (1.0) | blur `σ = 0.9 · R` developed pixels |
| Detail | 0…100 (25) | `f = 2^((D − 25) / 25)`: halo limit `0.3 · f` stops and noise threshold `0.03 / √f` stops, so low values suppress halos on strong edges and high values let fine, low-contrast detail through |
| Masking | 0…100 (0) | an edge mask multiplied into the detail (below); 0 sharpens everywhere |

- **Defaults are process 6 bit for bit.** `SpatialLook::for_edits` maps
  the defaults onto exactly the constants #55 shipped, and with Masking at
  0 the arithmetic is the old one, operation for operation (no mask term
  is evaluated). So no process bump: a test pins the default kernel to
  `SpatialLook::for_process(V6)`, render-core renders equal the plain
  process 6 bytes, and `pwl render` on all three fixtures (full size,
  `--size`, `--process 5` and an edited, rotated render) is byte-identical
  to main before the change.
- **Masking.** An edge-strength mask from the same log luminance `ℓ`: the
  local standard deviation `√(E[ℓ²] − E[ℓ]²)` over a Gaussian window
  (σ 1.5 developed px at the default radius, `0.9 · R + 0.6` otherwise, so
  the window covers the blur), mapped by `smoothstep(0.5 c, 1.5 c, ·)` with
  `c = (M / 100) · 10 · 0.015 · 2^(ISO stops / 2)` stops, which follows the
  ISO's noise. Flat areas (only noise) fall below `0.5 c` and get no
  sharpening; edges and texture above `1.5 c` get all of it. The window
  sums are two more separable passes over the same rows (an RG32F moments
  target next to the row intermediate on the GPU), run only when Masking
  is above 0, so unmasked renders cost what they did. The mask stays
  within the kernel's 12-pixel reach. A unit test sharpens a step edge and
  a flat patch with 0.06 stops of noise at Amount 100: Masking 100 changes
  the patch by under a thousandth of a stop on average (under a tenth of
  the unmasked change) while the edge keeps over 90 % of its gain.
- **Preview.** Alt/Option-dragging Masking shows the mask (white =
  sharpened), and Amount, Radius or Detail shows the detail (mid grey plus
  the change in stops), in greys, while Alt/Option is held (#197: letting
  go of it mid-drag shows the photo again). Hovering one of these
  sliders for 400 ms shows the hint "⌥-drag to preview the mask" (or "the
  detail"; "Alt-drag" off macOS) above it, and the slider's accessible
  description says the same (#143). View ▸ Show Sharpening
  Mask toggles the mask. Both run `view.detail_preview`
  (`{"mode": "off" | "mask" | "detail"}`), a viewport display mode:
  `StageParams::with_preview` keys a preview spatial plane and neutralises
  the final pass (exposure 0, no tone curve, no tones) so the greys show
  as computed, and the session drops the white balance correction while
  previewing. render-core never sees it, so exports are always the photo.
  Opening another photo or a process change ends it; `ui.inspect`
  reports `detail_preview`.
- **Levels.** Radii are in developed pixels, as for the rest of the stage:
  a level at scale `s` uses `σ · s` with the variance-matched taps, and
  the mask window and its thresholds follow the same rule (the window at
  least one level pixel), so sharpening looks alike at Fit, 1:2 and 100 %.
  On a heavily binned level the window spans many developed pixels and
  sees mostly structure, so Masking matters less there, as it should: the
  binning has already averaged the noise away.
- **Stage keys.** The four values are in the spatial stage's key only
  (`SpatialKey`), so a slider tick re-runs the spatial stage and the final
  pass, never source or linear (`develop_view.rs`, the control demo and
  the `sharpen_drag_frame` bench check this). Processes 1–5 have no
  spatial stage: the sliders are disabled and `ControlSpec::applies_to`
  says so.
- **Registry.** Ordinary rows: a drag previews live and commits one undo
  step, double-click resets, `develop.set`/`develop.reset` and
  `pwl render --set sharpen_amount=120` (or `detail.sharpen_amount`) take
  them, and `Section::Detail` copies all four on copy/paste. The edit
  summary lists them only when changed.
- **Parity.** The GPU and CPU twins agree within 2e-3 relative on six
  control sets and both previews (`tiled_gpu.rs`), a 1:1 Develop frame
  within one display code (`develop_view.rs`), and render-core equals
  `SpatialKernel::apply` exactly (`render_core.rs`).

**For #128 (Texture, Clarity).** Keep `SpatialLook` the one description of
the stage and add terms to it, each with its CPU and WGSL twin and its
values in `SpatialKey`. Texture (a medium radius, a few pixels) fits this
stage as is: a second band of the same log-luminance difference of
Gaussians, with its own amount, inside the 12-pixel reach. Clarity needs
tens to hundreds of pixels, which no tile halo can carry: build a small
low-resolution base of `ℓ` per photo (a Gaussian or guided-filter pyramid
on a reduced plane, like the binned draft), key it by its own parameters,
sample it bilinearly in the spatial pass of every level and tile, and add
`k · (ℓ − base)` with a midtone weight and a halo-limiting edge-aware
filter. render-core would build the same base from its own reduced
render first. Both would reuse the mask and the preview mode.
