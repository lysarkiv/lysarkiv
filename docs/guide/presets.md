### Presets

A preset is a saved set of develop settings: some groups of them, such as
Tone and Colour, or all of them. Presets are yours, not the archive's:
they live in `~/Library/Application Support/Lysarkiv/Presets/`,
one `.json` file each, in a folder per group, so every archive sees the
same presets. A preset that uses a LUT keeps a copy of it next to the
presets, so the LUT follows the preset into another archive.

The **Presets** section is first in the Develop panel, under the
histogram. It lists the groups and their presets; click a group to open
or close it (the app remembers which are closed). Each preset says what
it sets in short, such as "Tone, Colour +4" (two groups of settings and
how many more), or **LUT missing** in red if its LUT cannot be found (the
rest of the preset still applies).

Scroll inside the list to see more presets. A fade at the bottom edge
means there are more rows below. Drag the grip to change the list's height;
the app remembers it separately from Film's.

- **Rest the pointer** on a preset to preview it on the photo. Nothing is
  recorded; moving from preset to preset keeps a preview on the photo,
  and moving off the list takes it away at once.
- **Click** a preset to apply it, as one undo step. The **Amount** slider
  that appears under the list blends it in from 0 % to 100 %, amending
  that same step; collapsed, the section's heading names the preset and
  its Amount. What can fade, fades in proportion: every slider, the white
  balance (in mireds), a LUT's strength (a preset without a LUT fades the
  photo's out), the Tone Curve, both its point curves (RGB, Red,
  Green, Blue) and its splits, and Colour Grading (a tint's hue turns
  the short way round the colour wheel, and a tint faded in from none
  keeps its own hue). A post-crop vignette takes the style of
  whichever end gives the most of it. Choices that cannot fade (Black &
  White, the camera Profile, the crop, Profile Corrections, Spot Removal,
  Masks, and a LUT that replaces the photo's other LUT) are the preset's
  at any Amount above 0, so a black & white preset turns a colour photo
  grey even at 1 % (its mix sliders still fade); a line under the slider
  names them, such as "Applied fully at any amount above 0: Black &
  White", and stays at 0 % so it warns you before you drag.
- **L** goes to the section (opening it, and the side panel, if needed)
  and puts the keys in its filter: type to filter the presets by name,
  **Up**/**Down** to preview them one by one, **Left**/**Right** to close
  and open a group, **Enter** to apply and return to the photo, and
  **Esc** to return without applying (closing the section again if **L**
  opened it).
- **＋** on the heading (or **Photo ▸ Save Current Settings as
  Preset…**, **Shift-Cmd-N**) saves the photo's settings as a preset: a
  name, a group (or **New Group…**) and the groups of settings to save.
  The look (Tone, Colour, Black & White, Film, LUT, Detail, Effects) is ticked;
  White Balance, Exposure, Lens, Crop, Spot Removal and Masks, which belong
  to one photo, are not, nor is Profile (tick it to save the camera
  profile). A name already in the group asks before replacing.
- A preset's **⋯** button at the end of its row (or a right-click) has **Rename**, **Move to Group…**,
  **Update from Current Settings…** (saves the photo's settings into the
  same groups it had), **Duplicate**, **Export…** and **Delete…**.
- The heading's **⋯** has **Import Presets…** (below) and **Show Presets
  Folder**.
- **Photo ▸ Apply Preset** lists every preset by group. In Develop it
  applies to the photo; in the grid, to every selected photo (one
  archive step, at 100 %).
