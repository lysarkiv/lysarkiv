### The exposure vignette and the reusable mask (#197)

> Historical note: this page refers to the former `pwl` tool, removed in #503.

Thomas, on #189's vignette: "It looks to just be a dark/white overlaid
mask? That might work for darkening an image, but for brightening it I'd
like vignetting to actually raise the exposure level (preferably in a
clever way) of the parts exposed by the mask." The Effects vignette's
default style is now an exposure change under its mask.

- **Where.** In the final pass, on the exposed scene-linear values (after
  `2^EV` exposure and process 10's lens vignetting), before black & white,
  the tone controls, the tone curve and the LUT. Like exposure, it is a
  per-pixel gain that keeps hue (every channel is scaled alike), so the
  tone controls, the curve and an F-Log LUT see an exposure-shifted scene
  rather than a painted picture. The shape and placement are the Paint
  style's (`RadialMask` over the cropped frame), so nothing about the
  shape sliders changed.
- **Offset.** `e = 2 EV · amount/100 · mask`. The gain is measured on the
  pixel's largest channel `u` as a fraction of white (`LOCAL_WHITE`, 1.0
  in exposed scene-linear, where the raw clips and the base curve shows
  about 98 %).
- **Brightening with highlight protection.** With `g = 2^e` and a knee
  `p = 2^(1 − highlights/100)`: `gain = g / (1 + (gᵖ − 1)·uᵖ)^(1/p)` below
  white, 1 at or above it. It is a family of soft-clip
  curves that map 0…1 onto 0…1: deep shadows gain the full offset, mid
  grey about 1.7 EV of +2 EV (1.4 EV with Highlights 100, the softer
  knee), and nothing below white is pushed past it, so brightened corners
  roll off through the curve and add no clipping. Pixels already at or
  over white are left alone. It is monotonic in `u`, so no inversion.
- **Darkening keeps the Highlights control's intent.** `gain =
  2^(e · (1 − highlights/100 · S(log₂ u)))`, where `S` is a smoothstep
  from mid grey (log₂ 0.18) to white: at Highlights 0 the whole edge goes
  down by the full offset (exactly ¼ at −100 in the corners); at 100 a
  bright sky in the corner keeps its exposure while the shadows and mid
  tones darken. Also monotonic.
- **Amount 0** is no field at all, so it is an exact no-op under every
  process in both styles (`tiled_gpu.rs`'s off case, render-core's
  process-10-at-zero test).
- **No process gate (decision).** The vignette is an Effect, outside the
  develop process (it applies under every process, like the LUT). Schema
  15 adds the style and migrates every schema 14 document with a non-zero
  vignette to Paint, which is #189's code path unchanged, so no existing
  photo changes ([Look stability](process-versions.md#look-stability-199): "no silent
  changes" for effects outside the process); new vignettes, and
  schema 14 documents at Amount 0, get Exposure. A process bump would
  instead have kept two meanings of the same setting alive. The render key
  changes only for migrated documents (they gain `"vignette_style":
  "paint"`), which just re-renders their cached previews once.
- **Reusable piece for #198.** `image_domain::mask` holds the radial shape
  (`RadialShape`), the mask (`RadialMask`: a shape plus its smoothstep
  transition), the local exposure (`LocalExposure`: stops plus highlight
  protection) and the two together (`MaskedExposure`). The post-crop
  vignette is a `MaskedExposure` whose mask is resolved over the crop;
  local masks (#198) can place the same piece anywhere and add brushes or
  gradients as other mask kinds. `viewport-renderer/src/mask.wgsl` is the
  WGSL twin (`radial_mask`, `local_exposure_gain`), prepended to the
  tiled shader, and takes the pieces' `uniform()` values directly.
- **Measured** (`pwl render --size 1200`, corner patches against the
  centre in linear light, and the share of pixels with a channel at 255 in
  the outer ring, d > 0.75; private before/after in
  `~/Desktop/pwl-quality-check/p197`): at +50, #189's vignette moved the
  corners +2.3…+5.4 EV (it blends towards white, so it reads as fog), the
  exposure vignette +0.9…+1.05 EV; at +100, 4.8–6.0 % of the outer ring
  clipped with Paint and 0.00 % with Exposure (the GFX 50R DSCF1753, with a
  bright sky, kept its 0.05 % unchanged). At −50 both darken about 1 EV
  (Exposure −1.0…−1.1, Paint −0.98); at −100 Paint crushes the corners
  (−6 to −7 EV, near black) and Exposure is the stated −2 EV (−2.0…−2.2).
  Paint renders byte for byte as main's vignette on all five test photos
  at ±50 and ±100.
- **Cost.** The CPU final pass (one core, 2000×1500, base curve) is
  93 ns a pixel without a vignette, 117 ns darkening, 142 ns brightening
  (its `powf`s) and 122 ns darkening with Highlights, against 159 ns for
  Paint (its sRGB decode and re-encode): the exposure style is cheaper
  than the vignette it replaces. On the GPU it is a handful of ALU
  operations in a pass that is bandwidth-bound.
