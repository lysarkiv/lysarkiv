### Film grain (#265)

> Historical note: this page refers to the former `pwl` tool, removed in #503.

Film grain is the tool a real preset collection uses most (2685 of 3074 in the #175
inventory), and Fujifilm recipes name it (Grain Weak/Strong, Small/Large).
Effects ▸ **Grain** has Lightroom's three sliders: **Amount** (0…100, 0 is
off), **Size** (0…100, default 25) and **Roughness** (0…100, default 50).

- **Where.** In the final pass, after the Tone Curve, the profile's look
  table, the LUT, Colour Grading (#267) and the painted post-crop vignette, on the display-encoded
  (sRGB) values, before the Masks overlay tint and the 8-bit encode. Grain
  is texture on the finished picture: placed earlier, Contrast, the Tone
  Curve or a LUT would reshape it, and a preset's grain would look different
  on every photo. (The #188 design sketched it in scene-linear before the
  base curve; perceptual values keep its strength per slider value the same
  on every photo and tone, which is what a preset needs.) It is the same
  offset on R, G and B (luminance grain, no colour noise), scaled by
  `sqrt(4Y(1 − Y))` of the pixel's Rec. 709 luma `Y`, so it is strongest in
  the mid-tones and fades to nothing at black and white as film's does,
  and the result is clamped to 0…1. The falloff and vignette previews show
  no grain.
- **The noise.** Value noise on a square lattice, anchored in the stored
  (full-resolution, developed) frame's pixels: each lattice node holds a
  hashed value, uniform in −1…1 (MurmurHash3's 32-bit finaliser over the
  node's coordinates, the seed and the lattice; the top 24 bits, so the
  value is exact in `f32` on both the CPU and the GPU), interpolated with
  the quadratic B-spline (C¹, so no lattice-aligned creases) and divided by
  the interpolation's own standard deviation at that sub-node position, so
  the grain has the same strength everywhere rather than pulsing at the
  lattice's period. **Size** sets the lattice pitch, `2^(size/40)` stored
  pixels: 1 px at 0, about 1.5 px at the default 25, 2.4 px at 50 and
  5.7 px at 100. **Roughness** adds a second lattice at twice the pitch,
  weighted `roughness/100`, the sum renormalised to the same strength:
  smooth, even grain at 0, clumpier, blotchier grain at 100. Amount scales
  it linearly; Amount 100 is an RMS of 0.07 (about 18 levels in 8 bits) on
  mid-grey, a project choice not yet measured against Lightroom.
- **Deterministic.** The seed is the RAW's content fingerprint (FNV-1a over
  its make, model, dimensions and 4096 of its mosaic samples, computed at
  decode), so the same photo always gets the same grain, a copy of the file
  the same grain, and two photos different grain. No randomness at render
  time.
- **Resolution-aware.** The pattern lives in stored pixels, so the preview
  at 1:1, a 1:1 crop of it and a full-size export show the same grain pixel
  for pixel (render-core's and the viewport's twins are equal at a
  footprint of 1). Below 1:1, each screen or output pixel covers a
  footprint of `f` stored pixels; the grain is the field as it would look
  averaged over that footprint: the lattice coarsens by octaves (the pitch
  times `2^k` while the footprint exceeds it, blended between the two
  nearest octaves like a mip chain) and the strength falls by
  `(1 + (f/(1.7·pitch))^1.8)^(−1/1.8)`, a fit of the RMS of box-averaged
  value noise. So Fit, thumbnails and a reduced export show a finer, softer
  version of the same grain rather than full-strength noise at screen
  pixels, and panning or zooming never makes it swim: it is anchored in the
  photo, not the screen. The footprint is each pixel's own: the local
  scale `√|det J|` of its screen (or output) to stored map at its centre.
  Under an affine map (zoom, rotation, straighten, crop) that is one
  number, passed to the shader in the uniform; through a lens or keystone
  warp (#121) it changes across the frame, and both the shader and the
  CPU twins measure it per pixel by central differences half a pixel
  either side (`SourceMap::scale_at`; the shader calls `stored_at` four
  times, since `dpdx`/`dpdy` give one value per 2×2 quad and need uniform
  control flow, and the fragment has already discarded by then) and plan
  the octaves from it (`GrainPlans`, `grain_noise` in `tiled.wgsl`). A
  frame-wide footprint, such as the densest over the visible part, would
  redraw the grain on every pan of a keystoned photo and make a warped
  export differ from its 1:1 view; per pixel, the grain at a stored point
  depends only on the map there, so panning keeps it and a 1:1 view of a
  warped photo shows the full-size export's grain (`warped_grain_*` tests
  in viewport-renderer and render-core). The cost is within the noise of
  a loaded machine: a 2560×1600 warped compose and a warped 10 MP export
  take as long as before.
- **Exactly off at 0.** At Amount 0 no field exists and the pass is the
  same code path as before: every pinned hash is unchanged and no process
  bump is needed. Settings schema 22 records the controls (see the schema
  table).
- **GPU and CPU.** `image_domain::grain` holds the algorithm and the CPU
  twin (`GrainPlan::apply`); `tiled.wgsl` ports it (`grain()` in the
  fragment shader, a 20-float uniform from `GrainPlan::uniform`), and
  `viewport-renderer`'s reference and render-core use the CPU twin. A GPU
  test compares the two in every view of the compositor tests (minified,
  1:1, magnified across tile seams, rotated, mirrored, straightened,
  keystoned and lens-corrected) for four grains, two seeds, with and without a painted vignette,
  within one 8-bit code.
- **UI.** Effects gains a **Grain** sub-heading (`edits::GROUPS`, like
  Post-Crop Vignette) whose rows open and close as the `effects_grain`
  disclosure (closed by default, so the 13" fit is unchanged); closed, it
  names its Amount. A collapsed Effects heading names both ("Post-Crop
  Vignette −30 (Paint), Grain 35"). The rows are named Amount, Size,
  Roughness; their accessible labels are full ("Grain Amount").
- **Presets.** Lightroom's `GrainAmount` and `GrainSize` map onto Amount and
  Size, same scale; `GrainFrequency` is the slider Lightroom shows as
  Roughness, and maps onto Roughness as is (an approximation in the import
  report until checked: if Lightroom stores it inverted, it is a one-line
  change in `preset-import`'s table). Grain is an Effects control, so it
  copies, syncs and saves with Effects, and a preset's Amount fades its
  grain: Amount blends; Size and Roughness blend too, except that against
  a photo without grain they come from the side that has it, so a preset's
  grain fades in with its own character.
- **CLI.** `pwl render --grain AMOUNT[,SIZE[,ROUGHNESS]]`, or
  `--set effects.grain_amount=…`.
- **Measured** (single thread, release build, on a loaded laptop): the CPU
  twin costs about 40 ns per pixel (a 51 MP full-resolution export about
  2 s of CPU, spread over the workers); on the GPU it is part of the final
  pass. At 1:1, Amount 100 on mid-grey is 17.9 levels RMS at every Size and
  Roughness (17.5 at Size 100, Roughness 0); its correlation length (the
  lag where the autocorrelation falls below 0.5) grows with Size, 1.0 px at
  Size 0, 1.5 at 25, 2.3 at 50, 3.6 at 75 and 5.5 at 100 (Roughness 50),
  and with Roughness, 1.4 → 1.8 px at Size 25 from Roughness 0 to 100.
  Reduced, Amount 100, Size 25 is 15.4 levels RMS at a footprint of 2,
  11.2 at 4 and 6.9 at 8.
- **Fujifilm recipes.** A suggested mapping, not yet calibrated against
  camera JPEGs: Grain **Weak** is Amount 25 and **Strong** Amount 50;
  **Small** is Size 25 and **Large** Size 50; Roughness stays 50. The
  recipe parser keeps the fields; the mapping is applied once it is
  measured (see [the presets design](../design/presets.md)).
- **Not yet.** Calibrating Amount and Size against Lightroom's exports
  (the private comparison asks for them) and against Fujifilm's camera
  JPEGs; colour grain.
