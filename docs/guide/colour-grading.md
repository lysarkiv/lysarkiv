### Colour Grading

Colour Grading tints the finished picture by tone, as Lightroom's Colour
Grading (and the split toning before it) does, so a preset's tints can be
typed in or imported and look the same: cool shadows and warm highlights,
a faded midtone tint, or one colour over everything. It sits after the
Tone Curve and starts collapsed; the heading names the ranges that tint,
such as "Shadows, Highlights".

- The row of four buttons chooses a range: **Shadows**, **Midtones**,
  **Highlights** or **Global** (the whole picture). A dot under a button
  means that range tints or changes brightness. The section shows the
  chosen range's sliders and remembers the choice while the app runs.
- **Hue** (0–360°, the slider shows the colours) picks the tint and
  **Saturation** (0–100) how strong it is; at 0 the Hue does nothing.
  **Luminance** (−100 to +100) makes the range lighter or darker.
- **Blending** (50 by default) sets how far the ranges overlap: low
  values give a sharp hand-over between shadows and highlights, 100 a
  gradual one. **Balance** moves the hand-over: + gives more of the
  picture to the highlights' tint, − to the shadows'.
- The tints fade out towards pure black and white, so they stay neutral,
  and greys take the chosen colour. It works on black & white
  photos too, the classic split-toned print.

Every slider is an ordinary setting (`color_grading.shadow_hue`,
`color_grading.blending` and so on); the range buttons are the command
`develop.color_grading.view`. `pwl render` grades with
`--grade shadows=220,25` (range, hue, saturation and optionally
luminance).
