# Photo Workflow Lab

A fast, nondestructive RAW photo organiser and developer, written in Rust
with [Slint](https://slint.dev) and [wgpu](https://wgpu.rs).

> **Early development, macOS only.** Photo Workflow Lab is not released
> yet: there are no signed builds, no license has been chosen, and the
> catalog and develop formats can still change.

![The Library: a grid of RAW thumbnails with flags, star ratings and colour labels](docs/img/library.jpg)

Open a folder of RAW files and the grid shows the first thumbnails within a
fraction of a second, from the files' embedded previews. Cull from the keyboard, look at photos large in
the Loupe, develop them on the GPU, and export JPEGs. Originals are only ever
read: edits, ratings and flags live in a local SQLite catalog. The one
exception is **Move to Trash**, which you choose in Photo ▸ Delete Rejected
Photos… or Remove Photo…: it moves files to the Trash, never deletes them, and
can be undone.

- **Fast browsing.** Thumbnails come from embedded previews, then are
  replaced by developed ones; folders index in the background.
- **Keyboard culling.** Flags, stars and colour labels, a filter bar,
  side-by-side Compare and an N-up Survey; **B** gathers photos into
  collections.
- **GPU develop.** A draft appears first, then full-quality tiles for only
  what is on screen, and slider drags update the photo live.
- **Nondestructive edits.** Every change is one undo step, kept per photo
  with its history. Edits name the process version that renders them, so
  an update never silently changes an edited photo.
- **Local.** No account, no cloud, no telemetry.

| Loupe with Info | Develop |
|---|---|
| ![The Loupe: one photo large with its read-only metadata beside it](docs/img/loupe-info.jpg) | ![Develop: the photo with the histogram and the develop panel](docs/img/develop.jpg) |

## Supported cameras and files

Photo Workflow Lab opens the camera RAW files that
[rawler](https://github.com/dnglab/dnglab) decodes: Canon CR2, CR3 and CRW,
Nikon NEF, Fujifilm RAF, Pentax PEF, Sony ARW, Olympus ORF, Panasonic RW2,
DNG and others (the desktop app's and `pwl render`'s `--help` list every
extension). Each camera has a support tier:

- **Validated**: the camera has a pinned CC0 reference file and develop,
  in that file's format, checked by the test suite or by the RAW corpus
  (`cargo xtask raw-corpus`), and gets the lens corrections its maker
  records in the file where the app reads them (Fujifilm and Nikon; Canon's
  are not read yet). The same camera's DNG, converted or demosaiced, opens.
- **Opens**: any other camera or format whose file decodes to a colour
  filter array mosaic (Bayer or X-Trans), or a demosaiced (LinearRaw) DNG such as Apple
  ProRAW or a film scanner's DNG (#279). It develops fully, without in-file
  lens corrections except Fujifilm's (every RAF's embedded profile is
  applied, as before the tiers), and the Info
  panel says **Camera not validated**. A LinearRaw DNG develops with its
  colour matrix and its `BaselineExposure`, and from process 14 with
  Apple's ProfileGainTableMap and the DNG's embedded profile and tone
  curve (#284), which from process 15 also apply to JPEG XL-compressed
  ProRAW (iPhone 14 Pro and later), now decoded scene-linear rather than
  tone-mapped (#290); a monochrome scan develops in grey. Floating-point (HDR
  merge) DNGs open too, and a LinearRaw DNG over 500 megapixels, such as a
  large film scan, opens at an integer fraction of its size (#285). A
  file with no embedded preview (ProRAW, most scanner DNGs) shows its
  developed look in the grid, rendered when first shown rather than at
  index time, and keeps the last one made while its volume is away
  (#291).
- **Unsupported**: the Library lists the file and the photo says why it
  cannot be developed, such as Sigma X3F (Foveon, #280), Nikon Coolscan
  film scans saved as NEF, Canon sRAW and mRAW, other frames over 500
  megapixels, and High Efficiency NEFs.
  When the file carries a picture (an embedded JPEG, an X3F's preview, or
  a film scan's RGB image) the grid shows it marked **UNSUPPORTED**, and
  the Loupe and Develop show it read-only; it cannot be edited or exported
  (#282).

Canon CRW files have no EXIF that rawler reads; their capture time,
orientation and exposure (ISO, aperture, shutter speed and focal length)
come from the CRW's own (CIFF) records, so portrait frames stand upright,
sort by date and show their settings in Info. From process 16 the noise
reduction follows that ISO too (#288); before, a CRW is denoised as base
ISO.

These cameras are validated:

| Camera | File | Sensor |
|---|---|---|
| Canon EOS-1D Mark III | CR2 | Bayer, APS-H |
| Canon EOS 20D | CR2 | Bayer, APS-C |
| Canon EOS 30D | CR2 | Bayer, APS-C |
| Canon EOS 5D | CR2 | Bayer, full frame |
| Canon EOS 5D Mark II | CR2 | Bayer, full frame |
| Canon EOS 5D Mark III | CR2 | Bayer, full frame |
| Canon EOS 6D | CR2 | Bayer, full frame |
| Fujifilm GFX 50R | RAF | Bayer, medium format |
| Fujifilm GFX 50S | RAF | Bayer, medium format |
| Fujifilm X-Pro1 | RAF | X-Trans |
| Fujifilm X-Pro2 | RAF | X-Trans |
| Fujifilm XF10 | RAF | Bayer, APS-C |
| Nikon Z 50 | NEF (12- and 14-bit lossless) | Bayer, DX |
| Pentax K10D | PEF | Bayer |

For Fujifilm files, the lens's embedded distortion and vignetting profile
and the as-shot dynamic range setting (DR 200 % and 400 %) are applied. For
the Nikon Z 50, the distortion correction the camera records in the NEF is
applied (its kit lens relies on it); other Nikon bodies open without it
until each is validated. JPEG, PNG, TIFF and HEIC are not supported yet; the
Library skips them. Export writes sRGB JPEGs.

## Build and run

You need macOS, a recent stable Rust (edition 2024) and Git.

```sh
git clone https://github.com/tkjaer/photo-workflow-lab.git
cd photo-workflow-lab

# Open a folder in the Library, with a throwaway catalog:
cargo run --release --locked -p photo-workflow-desktop -- \
  --catalog /tmp/try.sqlite3 fixtures/raw

# Or build a local app bundle and install it in ~/Applications:
cargo xtask bundle-mac --install
```

The bundle is unsigned and for local use; launched from Finder it opens the
Library (**File ▸ Import Photos…**, Shift-Cmd-I). Without `--catalog` the catalog is
`~/Library/Application Support/Photo Workflow Lab/catalog.sqlite3`.
The bundle also holds the command line tool, `pwl`, in
`Contents/MacOS/pwl` (**Help ▸ Command Line Tool…** links it into
`~/.local/bin`), and the User Guide for offline reading (**Help ▸ Photo
Workflow Lab User Guide**).
See [Development](docs/development.md) for tests, the app bundle,
benchmarks and the headless `pwl` renderer.

## The workflow

**Library → Loupe → Develop → Export.** The header's **Library**, **Loupe**
and **Develop** buttons switch views; so do the keys.

| Step | What you do | Keys |
|---|---|---|
| **Library** | Open a folder and select photos in the grid. Narrow it with the filter bar. | Arrows, Shift to extend, Cmd-A · Esc keeps one photo |
| **Cull** (any view) | Pick, reject, rate and label. With **Photo ▸ Auto Advance** the next photo follows. Put photos in the target collection. | **P** pick · **X** reject · **U** unflag · **0**–**5** stars · **6**–**9** labels · **B** collection |
| **Loupe** | Look at one photo large, with its metadata. Compare two or survey several. | **E**, Space or Enter · **I** info · **C** compare · **N** survey · ← → step |
| **Develop** | Adjust white balance, light, colour, detail, lens and effects. Crop, straighten and remove dust. | **D** · **R** crop · **Q** spots · **W** white balance · **J** clipping · **Y** before/after |
| **Export** | Write the selection, or the photo in Develop, as JPEGs in the background. | **Shift-Cmd-E** |

**G** or **Esc** returns to the grid. **Z** (and **Space** in the Loupe)
toggles Fit and 100 % or the last zoom used, **Tab**
hides the side panel and **Shift-Tab** every panel. Cmd-Z undoes. Copy,
paste and sync settings with **Shift-Cmd-C**, **Shift-Cmd-V** and
**Shift-Cmd-S**.

The [user guide](docs/user-guide.md) describes every view, tool, menu and key.

## Documentation

- [User guide](docs/user-guide.md): views, tools, menus and keyboard shortcuts
- [Development](docs/development.md): building, testing, the app bundle, benchmarks and tooling
- [Product vision](docs/product-vision.md): goals, pillars and priorities
- [Technical direction](docs/technical-direction.md): architecture, develop settings, process versions and rendering
- [Library and catalog](docs/library-and-catalog.md): the catalog, indexing, culling and metadata
- [Questions, decisions and risks](docs/questions-and-risks.md)
- Design proposals: [local adjustments](docs/design/local-adjustments.md) (#198), [presets](docs/design/presets.md) (#188), [folders and volumes](docs/design/folders-and-volumes.md) (#227) and [collections and keywords](docs/design/collections-and-keywords.md) (#228)
- [Viability checkpoint](docs/viability-checkpoint.md) and [spike strategy](docs/spike-strategy.md)
- [Contributing](CONTRIBUTING.md), [dependency policy](docs/legal/dependency-policy.md) and [IP and provenance policy](docs/legal/ip-and-provenance-policy.md)

## Independence and trademarks

This is an independent project and is not affiliated with, sponsored by, or endorsed by Adobe, Apple, RawTherapee, darktable, Capture One, or their respective contributors or owners.

Adobe and Lightroom are trademarks of Adobe. Apple and Aperture are trademarks of Apple Inc. Other names may be trademarks of their respective owners.
