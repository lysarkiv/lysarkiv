### The Masks tool (#198, step 2)

Step 2 of [the design](../design/local-adjustments.md): **M** in Develop (or
Photo ▸ Masks, or the title bar's Masks button with the photo's count)
swaps the side panel for the masks' list and the selected mask's sliders,
and draws the masks over the photo. Like the crop and spot tools, the
session is one stretch of the photo's history: each change is its own step
("Add Linear Mask", "Move Mask", "Resize Mask", "Rotate Mask", "Mask
Feather", "Mask Exposure", "Invert Mask", "Hide Mask", "Rename Mask",
"Duplicate Mask", "Delete Mask", …), Done keeps them and Cancel (Esc)
undoes back to where the tool opened. The tool swaps with Crop & Straighten
and Spot Removal, and leaving Develop finishes it.

- **`develop_pyramid::MaskTool`** is the tool without Slint: the selection,
  the armed kind (L, E), the drag, hit-testing and what to draw
  (`MaskMarks`: pins, handles, solid and dashed lines, the hatching on a
  linear mask's full side). It works on `image_domain::LocalShape`s (the
  renderer's form) through `MaskFrame`, which maps the as-shot frame to
  the screen through the live framing (orientation, crop, straighten,
  perspective, distortion and the view), so lines and handles sit on the
  content at any zoom. `MaskShape::from_local` brings an edited shape back
  to the settings' form. Its tests cover drawing both kinds, every handle,
  Shift's constraints and a turned, flipped frame.
- **Drawing.** Arming lasts for one mask. A linear drag runs from full
  (the press) to none (the release); a click without a drag draws
  nothing. A radial drag is drawn from its centre, aligned with the
  screen; a click places a circle a quarter of the photo's short side
  across. Shift snaps a linear line to 45°, a turn to 15°, and a radial
  to a circle (or keeps its proportions when resizing). A press on the
  photo that hits no mask, with nothing armed, deselects; with nothing
  selected it falls through to the view (a click zooms, a drag pans).
- **The overlay.** Option held, O (kept for the app session), or dragging
  one of the selected mask's sliders for a moment tints the photo where
  the selected mask reaches (its shape weight with Invert, ignoring
  Amount, visibility and the edits) in `Palette.mask-overlay`. It is a
  display-only `MaskOverlay` in the final pass's `Vignettes`, after the
  post-crop vignette, in display values; `tiled.wgsl` and the CPU twin
  share it, and `tiled_gpu.rs` compares them. It never reaches an export,
  a thumbnail or the render key; the histogram holds and clipping pauses
  while it shows, as with the other previews.
- **Panel.** `masks.slint`: the list (five rows, then it scrolls to keep
  the selection in view; each row's eye and ⋯ menu: Rename, Duplicate,
  Invert, Reset Edits, Delete; a double-click renames), + Linear (L),
  + Radial (E), Overlay (O), the selected mask's heading (Invert, Reset,
  Delete), Amount, Light and Colour, a radial mask's Shape (Feather,
  Roundness), and the pinned Cancel / Done footer. The sliders are the
  Develop panel's `ControlLine` (moved to `control-line.slint`), so they
  preview while dragged and commit on release. It fits the 13" window
  with 16 masks.
  - The panel scrolls in a `PanelScrollView`, as the Develop panel does
    (#226). An interactive `Flickable` took a slider's drag over once the
    pointer had moved a few pixels, so only a fast pull's first move
    counted.
  - `masks.rs` updates the rows in place (`set_rows`, only the rows that
    differ): the mask list, the brush, the edit and shape sliders and the
    Components list. A new model on every change recreated the sliders, so the
    one being dragged lost the keyboard focus and arrow keys stopped
    nudging it.
  - `mask_sliders_follow_the_pointer_through_a_drag_like_develop_sliders`
    drags every slider (Amount, Light, Colour, Presence, Shape, the
    Luminance and Colour Range components', and the Brush's Size, Feather
    and Flow) in 5 px moves. Each must land where
    the pointer puts it, within 1 % of its span, as Exposure in the
    Develop panel does, with one undo step per drag; three arrow-key
    nudges after a drag move it three steps.
- **Keys.** In the tool (scope `mask`): L, E, I (invert), H (hide/show),
  O, Backspace/Delete, Return or M (done), Esc (disarm, then cancel), R and
  Q (the other tools), Z, F, Tab, Shift-Tab. Option is read as a key
  (`Key.Alt`), never needed to type anything.
- **Commands.** `develop.mask.toggle`, `.done`, `.cancel`, `.draw {kind}`,
  `.disarm`, `.select {index}`, `.invert`, `.visible`, `.duplicate`,
  `.reset_edits`, `.reset` (Photo ▸ Reset Masks) and `.overlay
  {enabled?, held?}`, beside step 1's add/set/shape/remove.
- **Inspect.** `ui.inspect`'s `mask_tool` (null while closed): `selected`,
  `mode` (the armed kind), `dragging`, `overlay {kept, held, shown}` and
  `on_screen` (each mask's pin, handles and line count in physical
  viewport pixels).
- **Tests.** `ui_check`: drawing both kinds by pointer, the pin drag, the
  sliders, I/H/O/Option, Delete, Esc undoing the session, Return keeping
  it, swapping with the other tools; the panel replacing the Develop panel
  and fitting 13" with 16 masks. The control demo's mask-tool step draws
  both kinds by pointer, checks the export darkens where the linear mask
  is, that the overlay is neither an edit nor exported, and that Cancel
  gives the export before it byte for byte.

**Mask presets (#417).** `develop_settings::mask_presets` saves a mask's
edits (`MaskEdits`, not its shape, Amount, inversion or visibility) as a
JSON file, `{"format":"photo-workflow-lab-mask-preset","version":1,
"name","edits"}`, in `Mask Presets/<group>/<name>.json` under the app's
presets folder, beside the develop presets and like them app-wide, so
every archive sees them. Values are clamped to each slider's range on
read. The panel's PRESETS section and the commands
`develop.mask.preset.{list,save,apply,rename,delete,close}` are in
`apps/desktop/src/mask_presets.rs`; applying is one undo step ("Apply
Mask Preset ‘Name’") and does nothing when the edits are already the
preset's. Delete asks first: one click arms it (`MaskState.delete-armed`,
a status line), a second deletes, and every other publish of the rows
disarms it: an edit, Amount, inverting, another mask or photo, a view
change or another preset action. A rename that only changes case
(on macOS's case-insensitive disk, the same file) rewrites the file in
place and renames it, as develop presets do. Names and file names
compare case aside and in Unicode NFC (`presets::fold`, with
`icu_normalizer`), so "Café" typed with "é" and with a combining accent
is one name, as it is one file on APFS: a save or rename to the other
spelling is refused as a duplicate. As a safety net, a file name the
disk already has for another file is never written over. The name field
is a fresh editor each time it opens (#424), and
Esc in it runs `develop.mask.preset.close` before the tool's own Esc.
`ui.inspect`'s `mask_presets` lists the groups, the open name field and
the preset last applied or saved.
