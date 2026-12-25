## Copying, pasting and resetting settings

The **Photo** menu contains per-photo and selection edits:

- **Copy Settings…** (Shift-Cmd-C) copies the current photo's settings
  after asking which groups to take. Crop & Rotate and Masks are unticked
  by default, and the choice is remembered for the session. **Lens** takes
  the profile switch, Distortion, Vignetting Correction and Defringe.
  **Film** takes the photo's film look, or its absence. Film simulation
  has no panel yet, so for now only presets bring a film look.
- **Paste Settings** (Shift-Cmd-V) pastes them onto the photo in Develop
  (one step of its history) or, in the Library, onto every selected photo.
- **Sync Settings to Selection…** (Shift-Cmd-S) copies the current photo's
  settings to the rest of the Library selection, with the same checklist.
- **Reset All Settings** (Shift-Cmd-R) returns every develop setting of
  the photo in Develop, or of every selected photo, to a never-edited
  photo's under the current process, keeping the history.
- **Reset Geometry** returns the crop, aspect, angle, ruler line, guides,
  Transform and Lens to as shot, keeping the quarter turns, flip and every
  other setting.
- **Update to Current Process** — see
  [Process versions](the-develop-panel.md#the-develop-panel).
- **Black & White** and **Lens Profile Corrections** toggle the photo's
  conversion and profile corrections. **View ▸ Before / After** (**Y**)
  changes the preview, not the photo's settings.

Each command is one undo step. A paste, sync, reset or update onto many
photos is saved atomically and undone with **Cmd-Z** in the Library (or
**Photo ▸ Undo Library Step** anywhere); each photo also keeps the step in
its own history. Pasting never changes a photo's process version.
