### Black & white (#130)

> Historical note: this page refers to the former `pwl` tool, removed in #503.

A Black & White treatment converts the photo to grey, mixed per hue, in
the final pass on exposed scene-linear RGB, **before** the tone controls
and the base curve:

```
… exposure → black & white → contrast … saturation → base curve → sRGB
```

So white balance still steers which colours read light or dark, the tone
controls shape the grey image, and vibrance and saturation do nothing to
it. `image_domain::BlackWhite` is the model (`black_white.rs`), carried in
`ToneAdjustments::black_white`; `display.wgsl`'s `black_white()` is its GPU
twin, called before `adjust()` in both final passes, with the eight slider
gains and the switch packed as three more uniform `vec4`s
(`BlackWhite::uniform`), so both evaluate the same constants.

The grey model is the project's own:

- **Neutral plus chromatic.** With `low = min(r, g, b)`, BT.709 luminance
  `Y` and the hexcone hue `h ∈ [0, 6)`, `grey = low + (Y − low) · gain(h)`.
  Only the chromatic part is scaled, so neutral pixels keep their
  luminance whatever the mix, the result is continuous as saturation goes
  to 0, it is linear in the pixel (exact under exposure), and never
  negative. With every slider at 0 it is plain BT.709 luminance.
- **Eight hues.** Red 0, orange 0.214, yellow 1, green 2, aqua 3, blue 4,
  purple 4.214 and magenta 5 on the linear hexcone; orange and purple sit
  at sRGB's half-way colours (display 0.5 is linear 0.214). A slider `s`
  is a gain `2^(4 s / 100)` on that colour's chromatic luminance, ±4 stops
  at ±100.
- **Smooth windows.** Between neighbouring centres `i`, `j` at fraction `t`,
  `gain = ((1 − t) Lᵢ gᵢ + t Lⱼ gⱼ) / ((1 − t) Lᵢ + t Lⱼ)`, with `L` each
  centre's pure-colour luminance: a tent per slider, fading to nothing at
  its neighbours' centres. Because the pure hue is linear within a hexcone
  sector, this reproduces any 3×3 channel mix with weights summing to 1
  exactly at every hue once the sliders hold its log ratios; a smoothstep
  window would miss saturated blues by up to 1.5 stops. A test sweeps the
  hue in 0.01° steps at ±100 for continuity.
- **Filter presets.** A coloured lens filter passes each band by a
  transmittance `T`; with exposure compensation keeping neutrals, the mix
  is `w = L∘T / (L·T)`. Neutral, Red (1, .08, .02), Orange (1, .35, .03),
  Yellow (1, .85, .15), Green (.3, 1, .25) and Blue (.05, .25, 1) are the
  project's own coarse three-band approximations, not measured data;
  `BlackWhiteFilter::mix` holds each as whole slider values, within 0.02
  stop of its channel mix at every hue (pinned by tests). The preset is
  not stored: choosing one sets the eight sliders and turns black & white
  on, and the panel shows whichever preset the sliders match, or Custom.

**UI and commands.** A Black & White heading (between Colour and
Sharpening) holds a checkable Black & White button
(`develop.black_white.enabled`) and a filter menu
(`develop.black_white.filter`); the eight sliders
(`slider.black_white.red` … `magenta`) show while the photo is black and
white, so the panel still fits a 13" screen in colour. Photo ▸ Black &
White toggles it too. They run `develop.black_white {enabled?}` and
`develop.black_white_filter {filter}`, one undo step each; `develop.set`
takes the sliders, and setting one turns black & white on. Off keeps the
mix, so on again restores it. `Section::BlackWhite` copies, pastes and
syncs the switch with the mix. `ui.inspect` reports
`black_white: {enabled, filter}`; `pwl render --black-white red` (or `off`,
`neutral`, …) and `--set black_white.blue=-40` render it.

**Stages.** It is per pixel, so it is in the final stage key only
(`FinalParams.tone`): a filter or slider change re-runs the final pass and
never source, linear or spatial (`develop_view.rs` and the control demo
count the stage runs). No new pass, so no new bench stage. Thumbnails
follow through the render key; render-core applies it in
`final_pass_rgb8`. **Parity:** `tiled_gpu.rs` checks every filter and an
extreme mix over the hue wheel, with and without the base curve, against
the CPU reference within the existing one-code tolerance, and that the
output is grey.
