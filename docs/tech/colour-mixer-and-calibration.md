### Colour Mixer and Calibration (#249)

> Historical note: this page refers to the former `pwl` tool, removed in #503.

Two colour stages to match Lightroom and VSCO looks, both in the final
pass on exposed scene-linear RGB (linear sRGB primaries, D65), before the
tone controls:

```
… exposure → calibration → black & white | colour mixer → contrast … saturation → base curve → sRGB → LUT → Tone Curve (#248) → Colour Grading (#267)
```

`image_domain::colour_mixer` is the model (`ColourMixer`, `Calibration`,
carried in `ToneAdjustments`); `display.wgsl`'s `calibrate()` and
`colour_mix()` are the GPU twins, fed twelve more uniform `vec4`s
(`colour_uniform`: nine for the mixer, three for calibration) in the
viewport's and the tiled final pass. The maths is the project's own,
from first principles; Lightroom's behaviour was only observed (its
previews against ours on DSCF1577 and DSCF1659, see the PR).

- **Calibration** is a 3×3 matrix: each primary's chroma (the primary
  minus its BT.709 luminance) is turned about the grey axis (Hue, up to
  20°) and scaled (Saturation, 1 ± 0.5), and the matrix keeps every
  pixel's luminance, so neutrals stay neutral. A result with a channel
  below 0 moves towards grey at its luminance instead of being clipped.
  **Shadows Tint** is a green gain (up to ±¼ stop) weighted by the
  Shadows control's tone mask, luminance restored. Calibration runs
  before black & white too, as Lightroom's does.
- **The mixer** has eight bands at the black & white mix's hue centres,
  weighted by a smoothstep between neighbouring centres (C¹, summing to
  one). Hue builds one monotone hue map (cubic Hermite through the moved
  centres, Brodlie tangents, at least 20 % of each gap kept), so hues
  never swap or jump; the pixel keeps its largest and smallest channels
  and its luminance. Saturation scales chroma about luminance, a boost
  rolling off smoothly (`1 + F·(1 − e^(−(f−1)/F))`) before the gamut
  edge so no channel clips (clipping reversed hues at +100). Luminance is
  a gain of up to ±1.5 stops, so chromaticity and hue are unchanged,
  faded in with the pixel's saturation so greys and near-whites stay.
  It is off while black & white is on (the black & white mix replaces it).
- **CPU constants once per render.** `ToneAdjustments::prepare` builds
  calibration's matrix, the mixer's hue map and the controls' constants
  once; `final_pass_rgb8` / `final_pass_at_rgb8` take that
  `PreparedTone`, and a local mask (#198) only swaps the controls'
  (`PreparedTone::with_controls`). Output is bit-identical to the
  per-pixel path (DSCF1577 with #249's preset: CPU final pass 29 s → 24 s
  summed over workers).
- All-neutral values skip both, so default output is bit-identical:
  `pwl render` of DSCF1577 and DSCF1659 at defaults and with a local set of
  basic values gives byte-identical PNGs on main and this branch.
- **No process bump**: no existing photo changes. Settings schema 20, on
  top of the Tone Curve's 19 (#248): the migrations chain 18 → 19 → 20.
- **Parity:** `tiled_gpu.rs` checks the mixer and calibration over the
  hue wheel at extreme and preset values against the CPU reference within
  the existing tolerance. The image-domain tests check continuity over a
  hue ramp under #249's preset and at ±100, that luminance moves never
  shift hue, that boosts stay in gamut with hue and luminance kept, and
  that out-of-gamut calibration keeps luminance and hue.
- **Desktop.** `apps/desktop/src/colour_mixer.rs` owns the panel's view
  (a band, or one channel for all bands; per session) and the target
  tool: while armed, a drag on the viewport samples the pixel under the
  press (the mask colour pick's readback) and moves each band by
  `0.5 × points × weight / max weight`, as one undo step ("Saturation
  (Target)"). A drag ended early (Esc, another band or view, black &
  white turned on, another photo) drops its preview, so nothing reaches
  the photo or a later undo step. Commands `develop.color_mixer.view`,
  `.target` and `.target_cancel` (Esc), and `ui.inspect`'s `color_mixer` object, drive
  and report it. The mixer is a **Mixer** disclosure on the Colour
  heading (13" fit); Calibration is its own section, last (after
  Effects and the Tone Curve),
  collapsed by default.
