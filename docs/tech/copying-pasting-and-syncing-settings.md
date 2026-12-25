### Copying, pasting and syncing settings (#58)

A transfer is a `SettingsTransfer`: a snapshot of the source photo's
adjustments plus the registry sections chosen to carry. The groups in the
copy and sync checklist are the registry's `Section`s, so a new section
shows up without UI work. `Section::copy` moves every registry control of
the section through its setter, then an exhaustive match copies the
section's structured values (Crop & Rotate copies `geometry`, normalised to
the oriented frame, so it means the same framing on any photo). A section
that adds structured state must add its arm there, or the build fails; for
example white balance copies its mode, so As Shot and Auto resolve per
target photo and Custom copies its values, while Light and Colour (#56)
hold only registry controls and have empty arms. Crop & Rotate and Spot
Removal (#131) are unticked by default (`Section::copied_by_default`): one
is per-photo composition, the other retouches what one frame shows. Ticked,
Spot Removal replaces the target's spots with the source's, which land on
the same sensor pixels (they are kept in the stored frame), so dust healed
on one frame of a shoot is healed on the rest whatever their orientation,
crop or warp. LUT (#81) is ticked: a look travels, like a profile; it
copies the LUT's id, name, input and strength (or its absence). Film
(#478) is ticked too and copies the whole film look, or its absence
([Film look](film-look.md#film-look-the-edit-model-478)). The
checklist choice is remembered
for the session.

Pasting builds the target's new adjustments with `SettingsTransfer::apply_to`
and commits them through `apply_adjustments`, so **the target keeps its own
process version**: a transfer never moves a photo to another process, and
the values are interpreted under the target's process. A target whose
settings would not change records nothing.

Each chosen section carries its switch state as well as its values.
**Detail** copies Sharpening, Presence and Noise Reduction together, and
**Crop & Rotate** carries Transform. **Colour** and **Colour Mixer** share
one switch, so choosing either copies that switch.

Guided perspective's guides (#136) never travel: they describe what one
photo shows, so copy, paste, sync and presets carry only the values they
solved (Vertical, Horizontal and the straighten angle, with Crop & Rotate).
`transfer::guides_after` decides what the target keeps: its own guides,
unless the paste changes the framing values they were solved into
(Vertical, Horizontal, straighten, distortion, quarter turns or flip; a
crop alone does not), in which case they no longer match and are dropped
in the same step.

- **Paste** in Develop applies to the open photo as one step of its own
  history. In the Library it applies to the selection.
- **Sync** applies the current photo's settings (the Library's current
  photo, or the one open in Develop) to the rest of the Library selection.
- **Reset All (#118)** (`develop.reset_all`, Shift-Cmd-R) commits
  `DevelopSettings::default()` whole (`EditDocument::reset_all`), so every
  section, including fields added later, returns to a never-edited photo's
  values under `ProcessVersion::LATEST` and renders byte for byte like one.
  It is one step of the open photo's history, or a grouped Library step on
  the selection like a paste; the history is kept, so undo restores.
- **Reset Geometry (#169)** (`develop.reset_geometry`, Photo menu
  "Reset Geometry", "Reset Geometry of Selection" in the Library, and the
  crop panel's Crop heading; no shortcut, Shift-Cmd-R being Reset All) returns the
  framing to as shot and keeps everything else
  (`EditDocument::reset_geometry`, `Geometry::reset_keeping_orientation`):
  the crop (back to `None`, the default crop) and its aspect, straighten
  (and so the ruler's line), the guided-perspective guides, Vertical,
  Horizontal and Distortion go, and Profile corrections is on
  again (Lens ▸ Vignetting stays: it is tone, not geometry, #189); the quarter turns and the flip stay, as do tone, colour, detail,
  black & white, the LUT and the spots. It is one "Reset Geometry" step,
  or one grouped Library step "Reset Geometry (N Photos)" over the
  selection that skips photos already as shot. In the crop tool, the
  Crop heading has **Reset Crop** (the crop and straighten only, keeping
  Transform and Lens, as Reset was) and **Reset Geometry**; both are part
  of the session (Done commits one "Crop" step, Esc takes them back). The
  Transform and Lens section resets stay per-section.
- **Update to Current Process (#140)** (`develop.update_process`, Photo
  menu, no shortcut) moves the photo to `ProcessVersion::LATEST` and keeps
  its adjustments exactly (`EditDocument::update_to_latest_process`, history
  label "Update Process"). In the Library it applies to every selected photo
  on an older process, as a grouped step like a paste ("Update Process
  (N Photos)"); it is disabled when no target is on an older process. The
  look changes with the processes it crosses (3: X-Trans demosaic, 4: base
  tone curve, 5: RAF vignetting, 6: default sharpening and chroma noise
  reduction), which is why it is never automatic. Controls the photo's
  process does not run are greyed out (`ControlSpec::applies_to`); their
  section then says "Needs process N" (`ControlSpec::minimum_process`) below
  its heading. The first offers Update (`develop.update_process`), and
  the Develop title shows "Process N" ("Process 2 of 6" when older).
  `ui.inspect` reports `process_version` (the open photo's in Develop, the
  grid's current photo's in the Library) and `latest_process`.
- **Grouped undo (#26).** A Library paste, sync, reset or process update is one transaction in the
  archive (`EditCatalog::apply_group`): every changed photo gets one entry in
  its own persisted history, and the members (photo and entry sequence
  number) are one step on the Library's session undo stack, which it shares
  with culling. Undoing that step (`undo_group`) is again one transaction and
  undoes each member only while that entry is still at the top of the
  photo's history; a photo edited since is skipped and keeps its newer edit,
  and redo works the same way. If any photo is missing, the whole group rolls
  back. Because each photo has the step in its own history, a photo can still
  undo it in Develop after a relaunch, when the session stack is gone. A
  photo open in Develop is reloaded from the archive after a group step
  changes it.

**Before** (`EditDocument::before`) is the photo's default adjustments under
its own committed process version: what the photo looks like with no edits,
developed the same way. It keeps the live geometry, so the framing does not
jump while toggling. Showing it records nothing, and any edit, opening the
crop tool, or opening another photo returns to *after*. A side-by-side
before/after split is not implemented yet.
