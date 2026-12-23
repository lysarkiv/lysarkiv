## Export

**File ▸ Export…** (Shift-Cmd-E) writes the Library selection, or the
photo in Develop, as JPEGs with their develop settings:

- **Destination**: a folder (**Choose…**).
- **Size**: the original size or a long edge in pixels.
- **JPEG quality**; the output is sRGB, 8-bit, with an embedded sRGB
  profile.
- **Profile**: a saved set of all these choices (see
  [Export profiles](#export-profiles)).
- **File name**: a template for the name without `.jpg`, with tokens in
  braces; the line under it shows the first photo's name as an example.
  The default, `{original}`, is the original's name. A `/` makes a
  subfolder under the destination, created as needed. See
  [File-name templates](#file-name-templates).
- **If it exists**: skip the photo, add a number, or overwrite.
- **Metadata**: choose [what to include](#metadata-privacy).
- **Keywords** (with **All** or **All except location**):
  - **With hierarchy** (the default) writes each keyword the photo has,
    the keywords above it if its **Export parents** is on, and its
    synonyms if its **Export synonyms** is on, once each, as the flat
    keyword list (`dc:subject` and IPTC keywords) that every app reads.
    It also writes each keyword's path, such as `Places|Denmark|Copenhagen`,
    as `lr:hierarchicalSubject`, which Lightroom and other catalog apps use
    to file the photo under the right place in their own tree.
  - **Leaves only** writes just the keywords the photo has, without
    parents, synonyms or paths.

  A keyword whose **Include on export** is off (🔒) is never written, not
  even inside a path: the path stops above it. With Denmark left out,
  Copenhagen's path is written as `Places`, and Copenhagen itself is still
  a keyword. A path always starts at the top, whatever **Export parents**
  says; that choice only adds the parents to the flat list.

  If the metadata is too long for the JPEG's metadata block (64 KB), it is
  shortened in this order: paths from the end, then the caption, then
  keywords from the end, so synonyms go before parents and parents before
  the photo's own keywords. Each IPTC keyword is cut to 64 bytes.
- **Sharpening**: **Off** (the default), or **Screen** with a level. See
  [Output sharpening](#output-sharpening).

The export runs in the background; the strip at the bottom shows progress
and cancels it. The choices, and the profile last exported with, are
remembered for the archive. The same render is available from the command
line as `pwl export` (`--name` takes the same templates,
`--keywords hierarchy|leaves` and `--output-sharpen` the same sharpening;
see
[`apps/render-cli`](../../apps/render-cli/README.md)).

### Metadata privacy

| Choice | What goes into the JPEG |
|---|---|
| **All** (default) | Camera, lens, exposure, capture time, GPS, title, caption, keywords, creator, copyright, location, and the rating and colour label. Your [metadata edits](info-panel.md#editing-metadata) take precedence over the file's own values. |
| **All except location** | The same, minus GPS, the photo's location fields (such as city and country) and the creator's postal address. |
| **Copyright and contact only** | Only the creator name, copyright and any IPTC creator contact information. No camera, lens, capture time, GPS, keywords, caption, rating or colour label. |
| **None** | No photo metadata. |

Every JPEG keeps its sRGB colour profile. Camera and lens serial numbers,
maker notes and thumbnails are never included. Privacy choices don't
change the pixels, free text or file-name template. For example, a caption
or keyword might still name a place, and `{date}` can still put the date in
the file name. Old profiles with **Remove location** now use **All except
location**; old profiles with **Include metadata** off now use **None**.

On the command line, use `--metadata all`, `all-except-location`,
`copyright-and-contact-only` or `none`. The older `--strip-gps` and
`--no-metadata` flags still work.

### File-name templates

| Token | Is |
|---|---|
| `{original}` | The original's name without its extension (`DSCF1234`) |
| `{date}` | The capture date, `YYYYMMDD` (`20261203`) |
| `{YYYY}`, `{YY}`, `{MM}`, `{DD}` | The capture year, two-digit year, month and day |
| `{hh}`, `{mm}`, `{ss}` | The capture hour, minute and second |
| `{folder}` | The name of the original's folder |
| `{camera}` | The camera model (`X-Pro2`) |
| `{profile}` | The export profile's name (empty without one) |
| `{version}` | The photo version's name; nothing for the Original, and a `-` just before it goes too, so `{original}-{version}` gives `DSCF1234` or `DSCF1234-B&W` |

Export in Develop uses the open version's edits and name, even if it is
not current. Export from the Library grid uses each photo's current
version.

The capture time is the camera's own clock as the archive read it from
EXIF, with no time-zone conversion. A photo without one uses its file's
modification time on this Mac; with neither, the date tokens read
`unknown`. Tokens are case-sensitive; an unknown token, an unclosed `{`,
`..`, a name starting with `/`, an empty or hidden (`.name`) folder, or
more than 255 bytes in one part are refused, and the dialog says why.
Token values have `/`, `\`, `:` and control characters replaced with `_`,
so they never add folders; a part that comes out empty is named
`unknown`.

With the destination `~/Pictures/Web`, `{YYYY}/{MM}/{date}-{original}`
writes `~/Pictures/Web/2026/12/20261203-DSCF1234.jpg`. An archive that
remembered a suffix such as `-web` from an earlier version reads it as
`{original}-web`.

### Output sharpening

A photo made smaller for the web or a message, such as 2000 pixels on the
long edge, looks softer than it did at full size. Develop's **Detail ▸
Sharpening** works on the full-size photo, so it cannot make up for that.
**Sharpening ▸ Screen** sharpens the exported pixels after the resize,
for viewing on a screen. It sharpens brightness only, so colours are
kept, except for a slight loss of saturation along an edge where a
bright, saturated colour already reaches the end of its range; it also
keeps the halo along an edge to a few levels.

| Level | Amount | Radius | Threshold |
|---|---|---|---|
| **Low** | 40 % | 0.6 px | 2 |
| **Standard** | 70 % | 0.7 px | 2 |
| **High** | 110 % | 0.8 px | 2 |
| **Custom** | 0–150 % | 0.3–2.0 px | 0–20 |

- **Amount** is how much contrast an edge gains.
- **Radius** is the width of the edges sharpened, in pixels of the
  exported photo.
- **Threshold** leaves detail fainter than this many levels (of 255) alone,
  such as noise and clear sky.

**Custom** shows the three sliders, starting from the level chosen before
it, so a level is a starting point. With **Off** the JPEG is exactly what
it was without sharpening. Sharpening changes only exports, never the
photo in Develop or its develop settings.

### Export profiles

A profile stores every choice in the dialog: the destination, size,
quality, file name, what to do if it exists, metadata, keywords and
sharpening. Under the **Profile** row, the chosen profile's size, quality
and sharpening are summed up, such as "2000 px, JPEG 90, Sharpen for
Screen (Standard)". In the dialog's **Profile** row:

- **Save As…** saves the dialog's choices as a new profile; type its name
  and click **Save Profile**. Names are unique (ignoring case), up to 64
  characters.
- Choosing a profile fills the dialog with it; **No profile** keeps the
  fields as they are. Changing a field shows "Changed from …"; **Update**
  stores the changes in the profile, or **Save As…** makes a new one.
- **Rename…** and **Delete** rename and delete the chosen profile (its
  choices stay in the dialog).

**File ▸ Export with ▸ *profile*** exports the Library selection, or the
photo in Develop, with that profile at once, without the dialog and
without changing the dialog's remembered choices. If the profile's folder
is missing or cannot be written to, the dialog opens with the profile
chosen and says so; a missing folder is created when you click **Export**.

Profiles are yours, shared by every archive, in
`~/Library/Application Support/Photo Workflow Lab/Export Profiles.json`,
next to the [presets](presets.md#presets) folder. A profiles file written by a newer
version of the app is used but never changed (the dialog says it is
read-only), and an entry this version cannot read is kept as it is.
