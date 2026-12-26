### Importing presets

**Import Presets…** (the Presets heading's **⋯**, or the **Photo**
menu) imports develop presets: Lysarkiv's own (exported from another Mac, say)
and Lightroom Classic and Camera Raw presets, which become Lysarkiv presets.
Choose a preset file or a folder (read with its subfolders, where files
ending `.json`, `.lrtemplate` or `.xmp` are considered). Each file's format
is read from its content, not its name: a preset pack whose Lightroom
templates are named `.json` imports like any `.lrtemplate`. The formats:

- **Lysarkiv**: a preset saved or exported by Lysarkiv (`.json`).
- **lrtemplate**: Lightroom Classic's own presets (its presets folder, or a
  preset pack), whatever the file is named.
- **XMP**: Camera Raw's `Settings` folder, or presets exported from newer
  Lightroom.

The files are only read: nothing in them is run, and they are never
changed. A file that is none of these (JSON that is not a preset, say) is
listed as **unknown** with why it cannot be read.

A review opens before anything is written, also when nothing can be
imported: a folder without presets, or a file that cannot be read, says
why at the top of the review.

- **Presets**: how many were found, how many will be imported, and how
  many have nothing to import (they only set tools Lysarkiv does not have, or
  nothing at all) or were imported already.
- **Profiles**: choices for presets that use an
  Adobe profile, a film profile made only for other cameras, or a film
  profile that isn't available. By default, Adobe profiles use Lysarkiv colour,
  presets made only for other cameras are skipped, and presets missing a
  profile keep their other settings without it. With no photos that name a
  camera, presets made for other cameras are kept. A film preset stays if
  its profile works with at least one camera in the archive; it can still
  show a note on photos from the other cameras. Choose **Show all** to see
  the full list when there are more names than shown.
- **Groups**: each pack becomes a group, named after its folder (an `.xmp`
  preset's own group, if it names one; a lone Lysarkiv preset goes into **My
  Looks**). Each preset's row shows its format. Click a group to see its presets
  and a preset to see every field it holds: its value, and whether it was
  **mapped** onto a Lysarkiv control, **approximated** (with why, such as a
  value outside Lysarkiv's range), **skipped** (with why: a tool Lysarkiv does not
  have yet, a per-photo value such as a crop or a lens profile), or
  **neutral** (a tool Lysarkiv lacks, left at the value that changes nothing).
- **Missing tools**: the tools Lysarkiv does not have yet that the presets use,
  and how many presets use each (creative profiles, dehaze, …).
- **Into group** puts every preset in one group of your choosing instead.

A large folder takes a moment to read, and thousands of presets take a
while to write: the review shows how far it is ("Importing: 800 of
3,065…"), and **Cancel** stops before the next preset. The presets written
before you cancel stay; in the Library, the status line says how many. Until the
import is done, presets can't be saved, renamed or deleted, and no other
import starts.

**Import N Presets** writes them as normal Lysarkiv presets. If the selected
folder contains DCPs that the new presets need, Import copies those to
**Settings › Profiles** first. Undo removes the presets, not the shared
profiles. A preset sets
only what the Lightroom preset held, so a preset that only lifts the
blacks leaves the rest of the photo alone, and a Tone Curve preset that
holds only the RGB curve leaves the colour curves alone. The same preset
is never imported twice; a different preset with a name already in the
group gets a " 2". The import is one Library undo step (**Cmd-Z** in the
Library, or **Photo ▸ Undo Import Presets** anywhere), which
removes the presets it wrote unless you have changed them since; redo
writes them again.

What carries across: the Basic panel (white balance, Exposure, Contrast,
Highlights, Shadows, Whites, Blacks, Texture, Clarity, Vibrance,
Saturation), the Tone Curve (parametric and point curves, RGB and per
channel), HSL / Colour Mixer and Black & White mix, Colour Grading and split
toning (an older preset's split toning tint gets Blending 100, as Lightroom
gives it), Calibration,
sharpening, Defringe's amounts, lens vignetting and the post-crop
vignette, grain (Amount, Size and Roughness), and the Black & White
switch. The Lightroom fields' names (such as
`ToneCurvePV2012Red` or `HueAdjustmentOrange`) are shown as written, so
you can check them against the preset.

When a preset action fails (a file that is not a preset, a folder that
cannot be written), a red banner at the bottom of the window says why,
in the Library and in Develop alike, until you dismiss it (**×**) or the
next preset action works. The log has it too.

From the command line, `pwl presets import <file or folder> --dry-run`
prints a review without changing profile references, and without
`--dry-run` imports the presets
(`--group NAME`, `--to FOLDER`, `--verbose` for every field); see
[Command line](help-and-the-command-line.md#command-line) and
[`apps/render-cli`](../../apps/render-cli/README.md).

#### Import from Lightroom / Camera Raw

**File › Import from Lightroom / Camera Raw…** brings over everything you
made or bought for Lightroom or Camera Raw in one go: camera profiles,
develop presets and curves, from Adobe's usual folders on this Mac (or a
folder you choose, such as a backup). A review lists what it found by
kind, with how many are new: tick **Camera profiles**, **Develop
presets**, **Curves** and **Local adjustment presets** to import them
(curves become presets in a **Curves** group; local adjustment presets
become [mask presets](masks.md#mask-presets), in a group named after
the folder they are in, or **Lightroom** when they sit straight in the
folder you chose). The same **Profiles** choices apply to develop presets.
Unticking **Camera profiles** leaves out those DCPs unless they're already
installed, and the review updates the preset choices accordingly.
The review names the local adjustments Lysarkiv's masks do
not have yet, with how many presets use each, such as "Dehaze (3),
Sharpness (1)"; those are left out. Some things
are listed but not imported, with why: Adobe's `.xmp` profiles and Looks
(a format Lysarkiv does not read), Adobe's own profiles and other files. Nothing is copied until you click **Import**; the originals
are never changed, and running it again imports only what is new.

