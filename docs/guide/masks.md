## Masks

Masks change part of the photo: darken a sky with a linear gradient, or
lift a face with a radial one. **M** (or **Photo ▸ Masks**, or the Masks
button beside Undo in the panel's title bar, which shows how many masks
the photo has) opens the Masks tool in place of the Develop panel. A photo
holds up to 16 masks.

- **L** (**+ Linear**) or **E** (**+ Radial**), then drag on the photo:
  a linear mask runs from full where you press to nothing where you let
  go; a radial mask is drawn from its centre outwards, and a click without
  a drag places a circle. **Shift** keeps the line at 45° steps or the
  ellipse a circle.
- **K** (**+ Brush**) paints a mask by hand: each drag on the photo adds a
  stroke to the selected brush mask, or starts a new one. The brush stays
  on until **K** or **Esc**, and its **Size**, **Feather** (how soft its
  edge is) and **Flow** (how much one stroke adds; paint over it again to
  build it up) are the BRUSH rows above the sliders. **-** and **+** make
  it smaller and larger; the ring around the pointer shows the full effect
  inside and where the feather ends outside. **X** (**Erase**) toggles
  erasing, which takes away from the mask instead (the ring turns red).
  A brush mask can be selected by its pin but not moved.
- The selected mask shows its lines and handles. Drag its pin to move it.
  For a linear mask, drag the centre line to turn it about the pin, and
  the outer lines (hatched on the full side, dashed where the effect ends)
  to widen or narrow the gradient. For a radial mask, drag the handles on
  the outer ellipse to resize
  (**Shift** keeps its proportions), the inner dashed one to soften the
  edge, and just outside the ellipse to turn it. Click a pin, or a row in
  the list, to select that mask; click off every mask to select none.
- The sliders edit the selected mask: **Amount**, then **Exposure**,
  **Contrast**, **Highlights**, **Shadows**, **Temp**, **Tint**,
  **Saturation**, **Texture** and **Clarity**, which add to the photo's
  own settings. A radial mask
  also has **Feather** and **Roundness**. Double-click a slider to reset
  it.
- **Temp** warms the mask's area (cools it below 0) and **Tint** turns it
  magenta (green below 0), keeping its brightness: warm a sunlit face or
  cool a shadow. At ±100 the shift is strong; 25–50 is a gentle one. It
  acts on the developed colours, after the photo's white balance, so
  highlights that were rebuilt from clipped channels keep the colour they
  were rebuilt with.
- **Texture** and **Clarity** (under Presence) work like the Develop
  panel's, in the mask's area only: lower Texture in a radial over a face
  to soften skin, or raise Clarity at the bottom of a landscape for a
  crisper foreground. On a photo whose own Texture is 0, a mask's Texture
  40 at full strength looks exactly like the panel's Texture 40 there. Like the panel's, they need process 6
  or later: on an older photo they are off and the heading says "Needs
  process 6" (**Photo ▸ Update to Current Process** moves it on).
  Dragging such a mask redraws the detail under it, so it updates a little
  less instantly than the other sliders.
- **Components** combine a mask with more shapes or with a range of
  brightness or colour, so a gradient can spare what crosses it: darken
  a sky with a linear gradient, then add a **Luminance Range** of the
  bright tones, and a tree reaching into the sky stays as it was. The
  **+** beside COMPONENTS adds a **Luminance Range**, a **Colour Range**,
  or another **Linear**, **Radial** or **Brush** (one brush per mask).
  Each row's mode button shows how it combines with the rows above it:
  **+** adds to the mask, **−** subtracts from it and **∩** keeps only
  what both cover. A range starts as ∩ and a shape as +; click the
  button to change it. Click a row to edit it (and to move or reshape it
  on the photo); its **×** deletes it.
- A **Luminance Range** selects by brightness: **Low** and **High** (0 is
  black, 100 white) and **Feather**, how gently it fades past them. A
  **Colour Range** selects a colour: **Hue**, **Saturation** (how strong a
  colour it centres on) and **Range** (how far from it still counts), and
  **Feather**. **Pick**, then click the photo, sets them to the colour
  there (an average of a small patch). Ranges read the photo's colours
  after its Exposure and white balance and before the masks' own edits,
  so a mask never changes what it selects. A mask can also be a range
  alone: delete its first shape and the range applies over the whole
  photo, for example to lift only the deepest shadows.
- **I** inverts the selected mask, **H** hides it, and **Backspace** or
  **Delete** removes it. Each row's eye button hides it and its **⋯**
  menu renames, duplicates, inverts, resets or deletes it; double-click a
  name to rename it.
- Hold **Option** to see the selected mask tinted on the photo (as
  dragging Amount or an edit for a moment does). **O** keeps the tint on.
  The tint is never exported, and the histogram holds while it shows.
  It shows the whole mask with its components combined, so it is the
  quickest way to see what a range keeps.
- **M** or **Enter** closes the tool keeping the masks; **Esc** stops
  drawing, then undoes everything done in the tool. Each change is one
  undo step. **Photo ▸ Reset Masks** removes them all.

### Mask presets

**PRESETS** in the Masks panel keeps mask edits you use again, such as a
dodge or a sky darkening. With a mask selected, **+** saves its edits
(Exposure, Contrast, Temp and the rest, not its shape or Amount) under a
name; **Enter** saves, **Esc** closes the name without saving. A click on
a preset applies it to the selected mask, as one undo step. Double-click
a preset to rename it. **×** deletes the preset just applied or saved,
on a second click (the first only asks, as a delete cannot be undone). Mask presets are kept for the whole app, in **Mask Presets** in
Photo Workflow Lab's folder (next to the develop presets), so they work
in every catalog; presets in a group fold under its heading, and a click
on a heading opens or closes it. Lightroom's local adjustment presets
come in as mask presets through **File › Import from Lightroom / Camera
Raw…** ([Importing presets](importing-presets.md)).

Masks follow the photo as shot, so they stay on the sky through a crop,
a turn or a flip; so do brush strokes. Copy Settings leaves them out unless you tick
**Masks**.
