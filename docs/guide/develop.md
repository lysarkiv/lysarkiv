## Develop

![Develop](../img/develop.jpg)

Develop (**D**) shows the photo with its edits and the develop panel. A
draft of the whole photo appears first, then sharp tiles for what is on
screen; a **DRAFT** badge shows until the view has settled at full
quality.

- **Left** and **Right** step to the previous and next photo of the grid,
  skipping missing ones, each with its own
  settings and history. The embedded preview shows at once, then the developed photo;
  the neighbours are decoded ahead, so stepping is quick.
- The filmstrip below follows the grid's filter; click a thumbnail to open
  that photo.
- **Esc** or **G** returns to the grid; **E** opens the Loupe and **C**
  Compare.

### Photo versions

**Photo ▸ New Version** (**Cmd-'**) makes another look of the same RAW.
It starts with the open or selected look's edits, has its own edit
history, and becomes the version the Library grid shows. Flags, stars,
colour labels and keywords still belong to the photo, not to the look.

The Develop header shows the version's name. **Photo ▸ Rename Version…**
changes it. **Open Version…** opens another look without changing the
grid; **Make Current** makes the open look the one the grid shows.
**Compare Versions…** puts the open or selected look beside another of
the same file. **Delete Version** removes that look, not the RAW; a photo
always keeps at least one version. **Photo ▸ Undo Library Step** takes
back these version changes, including restoring a deleted look's edits,
history and collection places.

#### Stacks in the grid

A photo with more than one version shows one tile in the grid, with the
number of versions in its bottom right corner. Press **S** (or click the
number, or choose **Photo ▸ Open Stack**) to open the stack: each version
gets a tile of its own, side by side and tinted, named "Version · file",
with "2/3" in the corner. **S** again (**Photo ▸ Close Stack**) closes it.

In an open stack:

- Click, **Shift**-click and the arrow keys select single versions.
  Flags, stars and labels still apply to the whole photo.
- **D** opens the selected version in Develop without making it the
  current one, and **Left**/**Right** step through the versions too.
  Culling with auto-advance moves on to the next photo, past the rest of
  the stack. The
  filmstrip shows the same tiles.
- **B**, **Add to Collection…** and **Remove from Collection** put exactly
  the selected versions in a collection, or take them out. On a closed stack, **B** adds the current version, and
  the collection keeps that version even if you make another current
  later.
- **Backspace** or **Delete** deletes the selected versions (never the
  RAW file) without asking; **Photo ▸ Undo Library Step** brings them
  back. If you select every version of a photo, nothing is deleted and
  **Remove Photo…** asks about the photo instead. If other photos are
  selected too, no version is deleted: **Remove Photo…** asks about those
  photos (and any stack with every version selected). In a collection,
  **Delete** takes just those versions out of the collection.
- **File ▸ Export…** exports the selected versions.

A collection shows only the versions it holds, so a stack there counts
just those. Smart collections can match **Version name** and **Develop
settings** per version (a stack then shows just the matching versions),
and **Has versions** finds photos with more than one.

### Status chip

A small chip at the top left of the photo, in Develop, the Loupe and each
side of Compare, says only what you need to know: **Decoding RAW** and
then **Developing** while the photo loads, **Read-only** for an offline
photo shown from its offline preview, or why the photo is unavailable.
Once the photo shows, there is no chip. Your edits are listed in the
develop panel, not on the photo; the camera is the info overlay's
`{camera}`.
