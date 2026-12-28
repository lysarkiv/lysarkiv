## Info panel

**I** in the grid and **Shift-I** in the Loupe (**View ▸ Show Info
Panel**) show or hide the current photo's read-only metadata: beside the
grid (hidden at first), and as the Loupe's side panel. Its sections are **Camera & Lens**, **Exposure**,
**Capture**, the **Fujifilm Recipe** for a RAF (film simulation, grain,
colour chrome, white balance and shift, tone, sharpness, noise reduction
and dynamic range) or the **Nikon Picture Control** for a NEF (its name,
and the one a custom Picture Control is based on), **IPTC** when the file, its XMP sidecar or your edits
have any, and **File**. Its **Collections** row lists the
[collections](collections.md#collections) the photo is in. For a camera that opens but
has no pinned reference file, **Camera & Lens** has a
**Support: Camera not validated** row: the photo develops fully, but
without the in-file lens corrections a validated camera gets, except a
Fujifilm camera's, whose embedded lens profile applies to every RAF (see
[Supported cameras and files](../../README.md#supported-cameras-and-files)).

### Info overlay

In the Loupe and Develop, **I** (**View ▸ Info Overlay**) shows up to three
lines of the photo's metadata over the top left of the photo, under the
[status chip](develop.md#status-chip) while it shows, and cycles **Off**,
**Info 1** and **Info 2**. By
default it shows for a few seconds when you press **I** or move to another
photo, then fades (a cut with Reduce Motion on); choose **Always show** in
**Settings ▸ Info Overlay** to keep it up. It hides while the crop, spot or
mask tool is open, and in Compare and Survey. The choice of set lasts for
the session; the grid has no overlay, and its **I** stays the Info panel's.

**Settings ▸ Info Overlay ▸ Size** draws it **Small** (the original small
type, 11 points), **Medium** (the default: 14-point type, with padding to
match) or **Large** (18-point type, with the first line larger still). Each size
is wider at most (about 480, 750 and 1130 points), but never reaches the
zoom bar: in a narrow window it shortens its lines instead. The previews in
Settings show the chosen size.

**Settings ▸ Info Overlay** chooses each set's lines, with a live preview
of the current photo (a sample photo when there is none). Type text and
tokens: `{filename}`, `{folder}`, `{date}`, `{time}`, `{camera}`, `{lens}`,
`{focal}`, `{aperture}`, `{shutter}`, `{iso}`, `{exposure}` (shutter,
aperture, ISO and focal length), `{dimensions}`, `{rating}` (stars),
`{flag}` (Pick or Rejected), `{label}`, `{keywords}`, `{title}`,
`{caption}`, `{copyright}`, `{film_sim}` (a Fujifilm RAF's film
simulation) and `{process}` (the photo's process version); **Tokens…**
lists them all. The values are
the Info panel's. A token the photo has no value for drops out with the
separator before it (`{camera}, {lens}` is just the camera without a
lens), text before a line's first token goes with that token, and a line
with nothing to show leaves no gap. Press Return or leave the field to save.
An empty field says **No line** when you aren't editing it. The defaults are:

| Set | Line 1 | Line 2 | Line 3 |
|---|---|---|---|
| **Info 1** | `{filename}` | `{date} {time}` | `{dimensions}` |
| **Info 2** | `{camera}, {lens}` | `{exposure}` | `{rating} {flag}` |

### Editing metadata

**Edit Metadata** at the top of the Info panel (or **Photo ▸ Edit
Metadata**) opens fields for the **Title**, **Caption**, **Keywords**,
**Creator**, **Copyright** and the location (**Sublocation**, **City**,
**State**, **Country**, **Country code**). They edit the grid's selection,
or in the Loupe the photo it shows. Edits are kept in the archive by
default; the original photo is never changed. Exports embed those edits
(see [Export](export.md#export)).

- Type in a field and press **Return** (or click elsewhere) to store it;
  each stored field is one step that **Edit ▸ Undo** takes back. **Return**
  also gives the keys back to the grid, so culling keys work again; **Esc**
  drops what you typed. While you type, letters never cull, and **Cmd-Z**
  undoes the typing, not the archive.
- **Keywords** are comma-separated names or `>` paths in the
  [keyword tree](keywords.md#keywords). As you type one, keywords already in the
  archive are suggested below the field: click one, or press **Tab** for
  the first. A name in several places is suggested as its path. The paths
  of keywords in the tree show below the field.
- With several photos selected, a field whose value differs shows
  **Mixed**; typing a value sets it on all of them, and leaving it empty
  changes nothing. The Keywords field shows the keywords all of them share,
  and lists below it those only some have: a keyword added to the field is
  added to every photo, one removed is removed from every photo, and the
  others are kept.
- An empty field clears the value, also one the file had.

### Saving metadata to sidecars

Turn on **Settings ▸ This archive ▸ Save sidecars automatically** to
write metadata next to the originals in `.xmp` files. It's off for every
archive until you turn it on. Descriptive and keyword edits, including undo
and redo, save the latest archive values. Keyword paths, parents and
synonyms follow the same export settings as exported JPEGs.

**Archive ▸ Metadata ▸ Save to Sidecars** saves the whole archive now,
even with automatic saving off. Use it for photos you edited before
turning the switch on or photos that were offline at the time. Files
that are missing, offline, read-only or unreadable are skipped and
reported. Lysarkiv indexes RAW formats, including DNG, but not JPEGs.
A DNG beside another photo of the same name saves to `NAME.dng.xmp`,
leaving that other photo's `NAME.xmp` alone. Until the DNG has its own
file, it shows the shared `NAME.xmp`. Saving the other photo doesn't
change the DNG's metadata.

A save that hasn't happened yet is remembered with the archive: one that
failed, one for a photo on a disconnected volume, and any still queued
when you quit or switch archives. Settings and the status bar show how
many are waiting. With automatic saving on, the app tries them again when
it starts, when the volume comes back and when you turn the switch on.
With it off, use Save to Sidecars.

If a sidecar has changed since the app read or saved it, the app leaves
it alone by default and reports a conflict. In **Settings ▸ This archive**
you can **Merge Archive Values** for the reported photos or leave the
files as they are. Turn on **Merge changed sidecars** to prefer your
archive values automatically. **Merge other apps' sidecars** is on by
default: the app keeps other fields (such as develop settings), and keeps
the first copy as `.xmp.lysarkiv-backup` before changing the file. Older
`.xmp.pwl-backup` files are kept as the original backups. Turn this off
to write only new sidecars or ones this archive created and no other
app has changed.

Saving sidecars doesn't write develop settings, culling, GPS coordinates,
or serial numbers. It never writes metadata back into the photo itself.
