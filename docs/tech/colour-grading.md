### Colour Grading (#267)

> Historical note: this page refers to the former `pwl` tool, removed in #503.

Lightroom's Colour Grading (and the split toning it replaced), so a
Lightroom or VSCO preset's tints can be typed in and imported: four
ranges, **Shadows**, **Midtones**, **Highlights** and **Global**, each
with Hue (0…360°), Saturation (0…100) and Luminance (−100…100), plus
**Blending** (0…100, default 50) and **Balance** (−100…100). The maths
is the project's own (`image_domain::colour_grading`, module doc);
Lightroom's behaviour was only observed, through its previews.

```
… Tone Curve (#248) → Colour Grading → post-crop vignette (Paint style) → film grain (#265)
```

It runs in the final pass on the encoded display values, after the Tone
Curve, so a grade sees the photo's finished tones and a change re-runs
only the per-pixel final pass. In OKLab:

- **Tonal position.** The pixel's OKLab lightness is remapped piecewise
  linearly so that the pivot lands on 0.5: mid-grey's lightness (0.6),
  lowered by up to 0.3 at Balance +100 (more of the photo counts as
  highlights) and raised at −100.
- **Masks.** Highlights weigh a smoothstep across the pivot whose half
  width grows with Blending (0.05 → 0.5), Shadows the rest, so the two
  sum to 1. Midtones weigh a bell around the pivot (half width 0.15 →
  0.5). Global weighs 1.
- **Tint.** A range's hue is the OKLab hue of the fully saturated sRGB
  colour at that HSV hue, so the slider's hue track and the result
  agree; Saturation 100 adds 0.08 of OKLab chroma that way. The weighted
  tints are summed and faded out towards black (over 0.45 of lightness)
  and white (0.1), so blacks and whites stay neutral.
- **Luminance** moves lightness by up to 0.12 at ±100, weighted the same
  way and shaped by `4·L·(1 − L)` so black and white stay put.

`tiled.wgsl`'s `grade()` is the GPU twin, fed by four uniform `vec4`s
that `PreparedGrading` builds once per render (each range's tint and
lightness step, the pivot and widths). All saturations and luminances at
0 skip the stage, so default output is bit-identical. It applies in black
& white too (split-toned black and white is its classic use).

- **No process bump**, settings schema 23 (on #265's grain, 22).
- **Parity:** `tiled_gpu.rs` grades the hue wheel (a split tone, a
  three-way grade at extremes, and Blending 0) at three exposures, with
  and without the Tone Curve, against the CPU reference within one code.
  The image-domain tests check the identity, that hue directions follow
  the wheel, that each range tints its own tones, that Shadows and
  Highlights sum to one and Balance moves the split, that black and white
  keep their ends, Luminance, and smoothness over a lightness ramp.
- **Presets.** The section is its own preset part ("Grading"). The
  Amount blends Saturation, Luminance, Blending and Balance linearly and
  a hue along the shorter arc when both ends tint (saturation above 0);
  otherwise the hue of the end that tints, so fading in a tint never
  sweeps through other hues.
- **Desktop.** One section after the Tone Curve (Lightroom's order, and
  above Calibration so its heading fits a 13" screen), collapsed by
  default; the heading's note names the ranges that tint
  ("Shadows, Highlights"). A row of four range buttons, each with a dot
  while its range grades, shows one range's Hue, Saturation and
  Luminance at a time (per session), then Blending and Balance; Hue
  sliders show a hue track. Colour wheels are a follow-up once the UI
  rollout (#264) has restyled the sliders. The command
  `develop.color_grading.view` {view} and `ui.inspect`'s
  `color_grading` object ({view, changed}) drive and report it.
- **CLI.** `pwl render --grade RANGE=HUE,SAT[,LUM]` (RANGE shadows,
  midtones, highlights or global; repeatable); Blending and Balance with
  `--set color_grading.blending=…`.

**Measured against Lightroom.** On two virtual copies in Thomas's catalog
that differ from their masters by a grade (and white balance), the
predicted Lightroom render (its master plus our grade's change) falls
from a mean CIEDE2000 of 3.35 and 2.61 without the grade to 2.21 and 1.57
with it; that measurement set the chroma (0.08) and the dark fade (0.45).
Directly against Lightroom's previews, the grade closes 14–16 % of the
remaining error on those photos. The images are private.
