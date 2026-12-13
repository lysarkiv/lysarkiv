### Tone Curve

The Tone Curve shapes the finished picture's tones, after the Light
sliders and any LUT, the way Lightroom's does, so a Lightroom or VSCO
preset's curves can be typed in and look the same. It sits last in the
panel and starts collapsed, so a 13" screen still shows every other
section. Its tabs choose what the plot shows:

- **Parametric**: four region sliders under the plot, **Highlights**,
  **Lights**, **Darks** and **Shadows** (−100 to +100), each raising or
  lowering its part of the curve smoothly. The three handles under the
  plot are the splits between the regions (25 %, 50 % and 75 % of the
  input by default); drag one to move it, double-click it to put it back.
  Drag on the plot to move the region beneath the pointer: the curve at
  the input where you pressed follows the pointer up and down, as far as
  that region can bend it (a region bends most at its centre). The ends
  of the curve are pinned at black and white, so a press right at either
  end takes the curve a little way in, where the region can still bend
  it. A click without a drag changes nothing. While you
  hover or drag, the region is shaded and named with its amount
  ("Lights +23"), and a dot marks where you took the curve.
- **RGB**, **R**, **G** and **B**: point curves. **RGB** applies to all
  three channels (Lightroom's master curve); **R**, **G** and **B** to one
  channel each, after RGB. Drag a point to move it (between its
  neighbours); drag anywhere else on the plot to add a point where you
  pressed and move it with the pointer; drag a point well off the plot, or
  double-click it, to remove it. Double-click an end point to send it
  back to its corner, and double-click the plot away from the points to
  straighten the curve. A curve holds up to 16 points. While you drag,
  the plot shows the point's input and output ("64 → 80").

A tab with a dot is edited. The parametric curve applies first, then RGB,
then the colour channels; all of them together are one curve per channel.
Every press and drag is one undo step.

**Target adjustment.** The button at the right of the tabs arms the
target adjustment tool: drag up or down on the photo and the shown curve
moves where the tone under the pointer falls (the region of the
parametric curve, or a point of a point curve, added if none is near),
one curve step per point of the drag on any screen.
On **R**, **G** and **B** it reads that channel; otherwise the
brightness, each as it reaches the shown curve (after the curves before
it). The point never leaves the plot. Hovering the photo marks the tone on the plot. **Esc** or the
button ends it; it has no key of its own, and the white balance
eyedropper ends it.

Each curve is also a command (`develop.tone_curve.points`,
`.splits`, `.reset`, `.channel` and `.target`), and the parametric amounts
are ordinary settings (`tone_curve.highlights` and so on). Points are
written `X:Y,X:Y` in 0–255, the numbers Lightroom's point curve shows.
