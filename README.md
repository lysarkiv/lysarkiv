<h1><img src="docs/img/lysarkiv-stack.svg" width="84" align="left" hspace="10" alt="">Lysarkiv<br><sub><sub>Sort, keep and develop your photos</sub></sub></h1>

A digital photo archive with a nondestructive RAW editor, written in Rust
with [Slint](https://slint.dev) and [wgpu](https://wgpu.rs).

> [!NOTE]
> **Early development, macOS only.** Lysarkiv is shared as-is (see
> [Project status](#project-status)). There are no signed builds, and the
> archive and develop formats can still change. The project code is
> licensed under [GPL-3.0-or-later](LICENSE).

![The grid: RAW thumbnails with flags, star ratings and colour labels, alongside folders and collections in the Archive sidebar](docs/img/grid.jpg)

Lysarkiv is a digital photo archive with a RAW editor built in. It keeps
track of your photos wherever they live: on the internal disk, an external
drive or a share. You can sort and cull them, develop RAW and other photos,
and export the results. Edits never change your originals, and nothing is
deleted unless you ask. Ratings, edits and collections live in a local
archive file, so you can always change your mind.

- **Import and organise.** Bring photos in from a card or a folder, where
  they are or copied to a destination. Folders, collections and keywords
  keep them findable.
  [Lightroom Classic catalogs](docs/guide/lightroom.md#importing-a-lightroom-catalog)
  can be imported too, with ratings, keywords, collections and, if you
  like, develop settings as a starting point.
- **Cull from the keyboard.** Flags, stars and colour labels, a filter bar,
  side-by-side Compare and an N-up Survey.
- **Develop RAW files on the GPU.** Light, colour, detail, lens
  corrections, crop and film looks, with live sliders.
- **Nondestructive edits.** Every change is one undo step, kept per photo
  with its history. Edits name the process version that renders them, so
  an update never silently changes an edited photo.
- **Local.** No account, no cloud, no telemetry.

<table>
  <tr>
    <th width="50%">Develop</th>
    <th width="50%">Film</th>
  </tr>
  <tr>
    <td width="50%"><img src="docs/img/develop.jpg" width="100%" alt="Develop: an edited photo with the histogram and the develop panel"></td>
    <td width="50%"><img src="docs/img/film.jpg" width="100%" alt="Film: a photo with a Kodak Portra 400 look printed on paper, and the Film panel"></td>
  </tr>
</table>

## Why this exists

The photo software I used to buy upgrades for became a subscription. I
ended up paying every month just to be able to see my own photos, even when
my camera sat unused for months. I wanted something local that I own: no
account, no cloud, no subscription. Lysarkiv is that tool, built around how I
organise and develop my own photos.

I also wanted to see whether one person with AI coding agents could build
something like this. I decide what it should do, agents write the code, and
every change is reviewed and tested before it's merged.

## Project status

I built Lysarkiv for my own use and am sharing it in case it helps someone
else.

It comes as-is: no support, no roadmap, and no promises about what happens
next. At this time I'm not taking issues, pull requests, feature requests or questions
about how to use it, in any channel. That's a limit on my time, not a
judgement of you or your idea; it's how I keep this a hobby rather than a
second job.

**Please fork it** and make it your own.

If you're keeping an active fork and would like to work on this together,
I'm open to that: write to `lysarkiv@tkjaer.anonaddy.com`. That address is
only for this, not for help or requests, and I read it when I have time.

## Supported cameras and files

See [Supported cameras and files](docs/camera-support.md) for formats,
support tiers and the list of validated cameras.

Lysarkiv reads RAW files through [rawler](https://github.com/dnglab/dnglab).
If your camera's files don't open or look wrong, the fix almost certainly
belongs there rather than here. Contributing sample files to
[RawDB](https://rawdb.dnglab.org) helps every app that uses it.

## Build and run

You need macOS, a recent stable Rust (edition 2024) and Git.

```sh
git clone https://github.com/lysarkiv/lysarkiv.git
cd lysarkiv

# Download the sample RAW files for the example below:
cargo xtask fetch-fixtures

# Show the sample folder in the grid, with a throwaway archive:
cargo run --release --locked -p lysarkiv -- \
  --catalog /tmp/try.lysarkiv fixtures/raw

# Or build a local app bundle and install it in ~/Applications:
cargo xtask bundle-mac --install
```

The bundle uses the Lysarkiv icon, built from
[`apps/desktop/assets/icon/lysarkiv.svg`](apps/desktop/assets/icon/lysarkiv.svg)
when packaging. It is unsigned and for local use; launched from Finder it opens the
grid (**File ▸ Import Photos…**, Shift-Cmd-I). The default archive is
`~/Pictures/Lysarkiv.lysarkiv`. Finder shows each archive as one item;
double-click it to open it in Lysarkiv.
The bundle includes the offline guide (**Help ▸ Lysarkiv User Guide**).
See [Development](docs/development.md) for tests, bundling and benchmarks.

## The workflow

**Import → Grid → Loupe → Develop → Export.** The header's **Grid**, **Loupe**
and **Develop** buttons switch views; so do the keys.

| Step | What you do | Keys |
|---|---|---|
| **Import** | Bring photos in from a card or a folder, where they are or copied to a destination. | **Shift-Cmd-I** |
| **Grid** | Select photos in the grid. Narrow it with the filter bar. | Arrows, Shift to extend, Cmd-A; Esc keeps one photo |
| **Cull** (any view) | Pick, reject, rate and label. With **Photo ▸ Auto Advance** the next photo follows. Put photos in the target collection. | **P** pick, **X** reject, **U** unflag, **0**–**5** stars, **6**–**9** labels, **B** collection |
| **Loupe** | Look at one photo large, with its metadata. Compare two or survey several. | **E**, Space or Enter, **I** info, **C** compare, **N** survey, ← → step |
| **Develop** | Adjust white balance, light, colour, detail, lens and effects. Crop, straighten and remove dust. | **D**, **R** crop, **Q** spots, **W** white balance, **J** clipping, **Y** before/after |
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
- [Archive design](docs/library-and-catalog.md): indexing, culling and metadata
- [Questions, decisions and risks](docs/questions-and-risks.md)
- Design proposals: [local adjustments](docs/design/local-adjustments.md) (#198), [presets](docs/design/presets.md) (#188), [folders and volumes](docs/design/folders-and-volumes.md) (#227), [collections and keywords](docs/design/collections-and-keywords.md) (#228) and [film simulation](docs/design/film-simulation.md) (#336, exploration)
- [Viability checkpoint](docs/viability-checkpoint.md) and [spike strategy](docs/spike-strategy.md)
- [Contributing](CONTRIBUTING.md), [security](SECURITY.md), [dependency policy](docs/legal/dependency-policy.md) and [IP and provenance policy](docs/legal/ip-and-provenance-policy.md)

## Independence and trademarks

This is an independent project and is not affiliated with, sponsored by, or endorsed by Adobe, Apple, RawTherapee, darktable, Capture One, or their respective contributors or owners.

Adobe and Lightroom are trademarks of Adobe. Apple and Aperture are trademarks of Apple Inc. Other names may be trademarks of their respective owners.

Lightroom, camera and film names are used only to describe compatibility.
Their use doesn't mean any affiliation with, or endorsement by, their
owners.
