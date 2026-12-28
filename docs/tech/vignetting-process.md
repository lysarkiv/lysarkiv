### Vignetting, process 10 (#189)

> Historical note: this page refers to the former `pwl` tool, removed in #503.

From #189: "Vignetting probably needs more than one slider: some vignettes are
small but hard, and depending on the image shape they might have different
shapes." Two controls answer it: a manual lens correction for lenses the
embedded profile does not cover (the K10D, manual lenses, an over- or
under-correcting profile) and a creative post-crop vignette. Both are this
project's own shapes (`image_domain::vignette`); nothing is taken from
another editor's code.

- **Shape.** Both measure a distance `d` from a centre in frame-centred
  coordinates, 1 at the frame's corners: `d = (|sx·Δx|ⁿ + |sy·Δy|ⁿ)^(1/n)`.
  Roundness blends the axis scales between the ellipse through the frame's
  corners (the frame's aspect) and a circle; for the post-crop vignette,
  negative Roundness raises `n` towards a rounded rectangle. `d` is clamped
  before the falloff, so an offset centre cannot lift the far corner
  without bound.
- **Falloff.** `f(d) = (1 − h)·d^p + h·(S(d) − S(0))/(S(1) − S(0))`: a power
  law that reaches ½ at the midpoint (`p = ln ½ / ln m`), blended by
  Hardness `h` into a smoothstep band around the midpoint that narrows as
  `h` rises. 0 at the centre and exactly 1 at the corners, monotonic. That
  covers soft, wide fall-off (Hardness 0) and the small, hard vignettes
  of a hood or a stacked filter (Midpoint high, Hardness high).
- **Lens ▸ Vignetting (process 10).** Amount −100…100 (−200…200 since
  #204, as Vignetting Correction, and −400…400 since #384, see
  [below](#wider-range-for-cropped-photos-384)), Midpoint, Hardness,
  Roundness (0 frame-aspect ellipse … 100 circle, default 100: lenses are
  round) and Centre X/Y (−100…100 % of the half-size, in the EXIF as-shot
  frame, so "up" is up whatever the orientation). The gain is
  `2^(amount/100 · 2 · f(d))`: +100 lifts the corners exactly 2 EV, which
  ui.inspect reports as `lens.vignetting.corner_ev`. At the defaults
  (Midpoint 50) `f(d) = d²`, the shape of the GFX 50R's embedded profile.
  It is scene-linear, in the developed (stored, sensor) frame, before
  exposure, and multiplies on top of process 5's profile gain, so it
  works with the profile on or off, or without one.
- **Placement.** The issue suggested the source stage. The gain is applied
  in the final pass instead, at each pixel's stored point before
  exposure. It is position-only, so this is the same image as a
  source-stage gain, but no stage re-runs while it is dragged: a source
  re-develop costs about 11 ms a tile, the final pass well under a frame.
  Regions, tiles and binned levels evaluate the same point, so they stay
  exact; the GPU and CPU twin agree within a code. It is process-gated:
  under processes 1–9 the controls are disabled ("Needs process 10") and
  ignored, and process 10 at Amount 0 is process 9 byte for byte (the
  pinned hashes are unchanged; render-core's export and the GPU's fitted
  and 1:1 Develop frames, the latter with Presence through #184's fused
  passes, are compared in `render_core.rs` and `develop_view.rs`).
- **Post-crop vignette (Effects).** Amount −100…100 (−200…200 since #204,
  as Post-Crop Vignette; negative darkens),
  Midpoint, Roundness −100…100 (0 the ellipse through the crop's corners,
  100 a circle, −100 nearly the rectangle), Feather (the transition's
  width), Highlights and, since #197, a Style. It is relative to the crop
  on screen (`output_clip`) and to the export's frame, so it follows a
  crop as a frame around the picture does. The default style, Exposure, is
  a scene-linear exposure offset of up to ±2 EV before the tone controls
  (see [the exposure vignette](the-exposure-vignette-and-the-reusable-mask.md#the-exposure-vignette-and-the-reusable-mask-197)).
  The Paint style is #189's original vignette, display-referred: the last
  step of the final pass, after the LUT; darkening scales linear light
  towards black and lightening blends towards white, and its Highlights
  spares bright pixels from darkening (a smoothstep over luma 0.5…1). It
  is not a process change: it is off by default, applies under every
  process and is an exact no-op at Amount 0 in either style.
- **Previews.** Holding Option (Alt) while dragging any Lens ▸ Vignetting
  slider shows its falloff in greys (black at the centre, white where the
  corners get the full amount), and the Effects vignette's Amount,
  Midpoint, Roundness or Feather its mask, as Sharpening's Masking and
  Presence's detail do. Since #197 a drag without Option renders the photo
  with the new shape (#189 previewed the shape sliders on every drag), and
  the preview follows Option during the drag: pressing it mid-drag shows
  the preview, letting go shows the photo. `view.detail_preview` takes
  `falloff` and `vignette`. The previews are not edits; the histogram and
  spot overlays pause while they show.
- **UI.** Develop ▸ Lens gains a **Vignetting** disclosure in its heading
  row (closed by default, id `develop.section.lens_vignetting`) over six
  compact rows; the profile checkbox is shortened to **Profile
  corrections** to make room. A new **Effects** section (the future home
  of grain, #188) holds the vignette's Amount, with its shape behind an
  Effects **Detail** disclosure. Effects and Transform start collapsed so
  the 13" panel still fits with the new heading (slack 9 → 38 px); a
  collapsed Effects heading names a changed vignette (and "(Paint)" for
  a painted one, #197). The vignette's Style menu heads the Detail
  disclosure, so it costs the 13" panel no row while closed. The crop tool's
  panel (#177) shows Lens's profile and Distortion but not Vignetting, and
  no vignette: neither is geometry. Copy Settings copies Lens ▸
  Vignetting with Lens and the vignette with Effects; Reset Geometry
  keeps them. #204 renamed both and moved the disclosure out of the
  heading row (see [below](vignetting-range-lens-groups-and-the-scroll-gutter.md#vignetting-range-lens-groups-and-the-scroll-gutter-204)).
- **Measured** (corner patches against the centre, linear light, 2048 px
  `pwl render`; content included): K10D, no profile, +0.35 EV plain,
  +1.23 EV with Vignetting +50, −0.64 EV with a −50 post-crop vignette;
  GFX 50R with its profile, −3.47 EV plain, −2.59 EV at +50, −4.46 EV with
  −50. A uniform plane darkened by a synthetic vignette is flattened to
  within one code by the matching correction on the GPU and the CPU twin,
  and a uniform plane without one stays exactly uniform
  (`tiled_gpu.rs`); render-core's binned thumbnail render with both
  vignettes on stays within its existing tolerance of the exact render
  (`render_core.rs`).
- **Cost.** Drag ticks re-run no stage (`stage_bench`'s
  `vignetting_drag_frame`: `stage_runs` source, linear and spatial 0): a
  Lens ▸ Vignetting tick with the post-crop vignette on took 6.2 ms wall
  and 0.33 ms CPU on the GFX 50R and 4.8 ms / 0.38 ms on the K10D, against
  3.2–6.2 ms for a plain exposure tick (this was measured at a load
  average of about 120 on the M2, so the wall times are mostly
  contention; the CPU times are the signal). In an export, the CPU final
  pass costs about 136 ns a pixel on one core without vignettes (exactly
  the old path: render-core skips the vignette code while both are off),
  +40 ns with Lens ▸ Vignetting, +70 ns with the post-crop vignette (its
  sRGB decode and re-encode) and +97 ns with both: about 1 s of summed CPU
  on a 10 MP K10D export (+21 % of its 4.6 s) and 5 s on the 51 MP GFX
  (+18 % of 28 s), spread over the strip workers.

#### Wider range for cropped photos (#384)

Vignetting Correction works over the uncropped sensor frame, so a photo
shot at an in-camera 1:1 aspect (a default, non-destructive crop) never
shows the frame's corners. Its own corners sit at `d ≈ 0.78` (3:2 sensors)
or `0.85` (4:3, GFX) and get `f(d) ≈ 0.61` or `0.72` of the corner stops
at Midpoint 50: at most about 2.5 or 2.9 EV at +200. #384 widens the
amount to −400…400 (±8 EV at the uncropped corners, still 2 EV per 100)
with settings schema 26. Values within ±200 render byte for byte as
before; the post-crop vignette keeps ±200.

Measured on a GFX 50R RAF with a flat embedded profile (so the slider is
the only correction) and a 1:1 crop: same-material strips (pavement slabs,
cobbles, a wall), scene-linear through a per-region exposure ladder. The
pavement falls 2.96–3.12 EV from the middle of the frame out to the last
measured patches near the crop's corners (`d ≈ 0.79–0.81`), most of it
beyond `d ≈ 0.45`. Shapes that follow that fall-off need more than ±200:
Midpoint 50 with Hardness 50 about +220 (3.25–3.28 EV at the crop-corner
patches), or Midpoint 75 about +400 (3.37–3.41 EV). At the old maximum,
+200 at Midpoint 50, Hardness 50 left the pavement about 0.31 EV dark at
`d ≈ 0.8` (worst 0.37 EV), and Hardness 0 left it 0.7–0.85 EV dark. The
crop's corner pixel (`d = 0.849`) lies beyond the measured patches; the
3.7–4.1 EV those shapes give there is extrapolated. Lowering Midpoint
makes it worse: it lifts the middle of the frame (+0.46 EV at the centre
at Midpoint 0) and still leaves the pavement 1.4–1.7 EV dark. The measured lift matched the
formula within 0.06 EV up to +5.2 EV. After correction the corners show
about 1.7–1.8× the fine grain of the same surface nearer the centre at a
similar brightness (8-bit high-pass, 1:1 crops); Luminance noise reduction
barely changes that, since it runs before the gain and sees the darker,
un-lifted corners.
