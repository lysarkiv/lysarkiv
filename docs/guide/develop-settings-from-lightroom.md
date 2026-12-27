### Develop settings from Lightroom

Tick **Import develop settings** in the dry run to bring each photo's
Lightroom develop along as a starting point. It is a close start in this
app's own tools, not a copy of Lightroom's rendering: adjust from there.

- The **DEVELOP SETTINGS** section says how many matched photos were
  edited in Lightroom, how many will be imported, what is carried (crops,
  masks and spots) and what is not. **Fields** counts the Lightroom fields
  met, and **Show Details (N)** lists each one with how many photos had it
  **mapped**, **approximated** or **skipped**, after the lines that are
  not carried.
- What comes: the global adjustments the [preset import](presets.md#presets) maps
  (white balance, including a custom one, tone, presence, HSL, colour
  grading, curves and the like), the **crop** and straightening, **lens
  corrections** on or off, **linear and radial gradient** masks with their
  local adjustments, and **spots** (healing and clone).
- If Lightroom turns off a section, its settings come over and the
  matching switch here is off: Tone Curve, Effects, Colour Grading (Split
  Toning), Calibration and Transform; Lightroom's Detail turns off
  Sharpening and Noise Reduction (not Presence); Lens Corrections turns
  off Lens. An off section renders with this app's defaults, so off
  Detail and Lens still get this app's normal sharpening, noise reduction
  and lens correction. You can turn a section back on here. Lightroom's
  HSL and B&W Mix switches are left out, because turning off the whole
  Colour section here would turn off more than Lightroom did.
- What does not: **AI masks** (Subject, Sky, People, Objects…) and **AI
  Denoise** are never brought, as this app does not use AI tools; brush
  masks and Upright are not carried yet. Noise reduction comes onto
  [this app's own sliders](the-develop-panel.md#noise-reduction),
  approximated, and renders from process 17. Each is listed
  in the report and on the imported version.
- The menu beside the option chooses what happens to a photo you have
  already developed in this app:
  - **Only photos not edited here** (the default): it keeps its edits;
    **Edited here** counts them.
  - **Also photos edited here**: Lightroom's develop replaces its edits
    whole; the note under the option turns red and says how many.
- The develop is written with the rest of the import, in the same single
  step: **Cmd-Z** takes the develop back too, and Develop shows the
  photo's previous settings.

Each imported version keeps its report: the **Info** panel's **Lightroom**
section shows **Develop** (what was carried), **Not carried** (what was
left out, or **Nothing**) and **ΔE**. After the import, a background task
renders each master photo at preview size and compares it with Lightroom's own
preview, which it reads into the reference cache (see *The Lightroom
reference*): **ΔE** is the mean CIEDE2000
difference, lower is closer (under about 2 is hard to see; Lightroom's
Creative profiles and AI masks add to it). The grid status bar shows the
mean over the import when it is done. A photo without a Lightroom preview,
or whose original was offline, says **Not measured**; the next import
that brings develop settings tries those again, unless the photo has been
edited here since.
