# Photo Workflow Lab

> Working concept — not yet an active product commitment.

An independent, open-source application for organizing, reviewing, and nondestructively developing photographs.

The goal is a fast, focused desktop experience for photographers with large JPEG, PNG, and RAW libraries. It should feel polished and responsive on macOS and Linux, with Windows support if practical.

The project is inspired by workflows and ideas found across photography applications such as Adobe Lightroom, Apple Aperture, RawTherapee, darktable, Capture One, and others. It will use an original implementation and visual design.

## Current status

This repository is the shared home for product direction, disposable technical
spikes, and components that have demonstrated enough value to become durable.

The repository now contains a first durable native application slice alongside
the completed disposable spikes. The durable app opens one supported PEF or RAF
in a zoomable **Develop view** (#51): a binned draft of the whole photo appears
first, then a level pyramid of regional 1:2 and 1:1 tiles develops only what is
on screen (never a whole-frame RGB image). Tiles are kept as scene-linear
RGBA16F planes on Slint's shared wgpu device, so negative and greater-than-one
values survive. Process 6 runs a keyed GPU spatial stage once per plane
(luminance sharpening with Amount, Radius, Detail and Masking controls,
Texture and Clarity, and ISO-scaled chroma noise reduction, resampled to
each level), and a final GPU pass applies revisioned exposure, tone, black & white and LUT edits without
re-developing anything. Values clip only in the final display conversion
(process 4's base tone curve with a soft highlight shoulder, then sRGB):

```sh
cargo run --release --locked -p photo-workflow-desktop -- \
  fixtures/raw/pentax-k10d-iso100.pef
```

Develop settings are a versioned document with an explicit process version,
driven by a declarative control registry, and every interaction is one undo
step: drag the exposure slider and release it, double-click it to reset, and
undo/redo with Cmd-Z / Shift-Cmd-Z (Ctrl elsewhere) or the Edit menu. Settings
and history are saved per photo in a SQLite edit catalog and survive restart;
pass `--catalog /tmp/try.sqlite3` to use a throwaway one. White balance sits
above Light: choose As Shot, Auto, a preset or Custom from the menu, drag Temp
and Tint, or press **W** (or **Pick**) and click something neutral in the
photo to balance on it (Escape cancels). Light also has Contrast,
Highlights, Shadows, Whites and Blacks, and Colour has Vibrance and
Saturation; these run in the final GPU pass, so dragging them is as cheap as
exposure at every zoom (the panel scrolls when the window is short). See
[Develop settings, controls, and process versions](docs/technical-direction.md#develop-settings-controls-and-process-versions).

The window starts in the **Library** when it has no photo to develop (always
for the macOS app bundle). Open a folder with **File ▸ Open Folder…**
(Cmd-O), **File ▸ Open Recent**, or pass a folder instead of a RAW file:

```sh
cargo run --release --locked -p photo-workflow-desktop -- --catalog /tmp/try.sqlite3 fixtures/raw
```

The folder is indexed in the background into the catalog. Thumbnails come
from the RAW files' embedded previews and are cached in the platform cache
directory, never next to the originals. The grid shows them as they arrive,
cropped and rotated like the developed photo (a RAF shot at an in-camera
aspect such as 1:1 shows that crop until it is changed).
Arrow keys, Home/End and PageUp/PageDown move the selection; Shift extends
it, Cmd-click (Ctrl elsewhere) adds a photo and Cmd-A selects all. **D**
or a double-click opens the photo in Develop with its saved settings,
**E**, **Space** or **Enter** opens it in the Loupe, and **Esc** or **G**
returns to the grid with the same scroll position and selection.

The **Loupe** (**E**, or **View ▸ Loupe**) shows one photo large with its
edits applied and no develop controls, for looking and culling: zoom and
pan as in Develop, **Left** and **Right** step in the grid's filtered
order (the neighbours are prefetched, so a cached preview shows at once),
the filmstrip sits below and the **Info** panel on the right shows the
photo's read-only metadata (**Tab** or **I** hides it; **I**, or **View ▸
Show Info**, also shows it beside the grid). **Space**,
**Enter**, **Esc** or **G** returns to the grid, **D** opens the photo in
Develop and **C** compares it with the next. E opens the Loupe from
Develop, Compare and Survey too.
On 1,002 RAW files the first thumbnail is drawn in about 0.1 s (see
[The Library view](docs/library-and-catalog.md#the-library-view)).

Culling works from the keyboard in the Library (on the selection), the
Loupe and Develop (on the open photo), with Lightroom-like keys:

- **P** picks, **X** rejects, **U** unflags.
- **0**–**5** set the star rating (0 clears it).
- **6**–**9** toggle the red, yellow, green and blue colour labels.
- With **Photo ▸ Auto Advance** or Caps Lock on, the next photo follows each
  key; Shift with P, X or U advances once.
- Badges show on the grid and filmstrip tiles and at the bottom left in
  the Loupe; in Develop a short toast says what the key did. Rejected
  photos are dimmed in the grid.
- Culling is saved in the catalog immediately and survives relaunch.
  **Cmd-Z** in the Library (or **Photo ▸ Undo**, Alt-Cmd-Z, anywhere) undoes
  the last culling change or settings paste. That undo is kept for the
  session only and is separate from Develop's per-photo history.

The filter bar above the grid narrows it to picked, unflagged or rejected
photos, a minimum star rating, colour labels and photos never culled; the
groups combine; **View ▸ Filter** has the same choices. The filtered grid is the photo sequence: the arrow keys in
the grid and in Develop, auto-advance and Develop's **filmstrip** (under the photo; **View ▸ Show
Filmstrip** hides it) follow it. Click a filmstrip thumbnail to open that
photo. The filter is kept per folder until the app quits.

The layout fits a 13" laptop (the window's minimum is 900x560): a slim
header with **Library**, **Loupe** and **Develop** buttons (**D** opens the selected
photo in Develop, **G** or **Esc** returns), the filter bar in the Library,
and a compact filmstrip. **Tab** hides or shows the Loupe's or Develop's side panel and
**Shift-Tab** every panel (header, side panel and filmstrip); **View ▸ Show
Header**, **Show Side Panel** and **Show Filmstrip** pick them one by one.
The Library, Compare, the Loupe and Develop each remember their own panels, next to
the catalog. Click a heading in the Develop panel (**Light**,
**Sharpening**, …) to collapse or expand its sliders; the app remembers
which are collapsed. **Undo** and **Redo** sit at the top of the panel.
Hold **Option** (⌥, Alt elsewhere) while dragging a Sharpening slider to
preview it in greys: **Masking** shows the edge mask (white is sharpened)
and **Amount**, **Radius** and **Detail** the sharpening detail around mid
grey. The preview shows only while Option is held, so pressing or letting
go of it mid-drag switches between the preview and the photo. Hovering a
Sharpening slider for a moment says so ("⌥-drag to preview the mask"), and
**View ▸ Show Sharpening Mask** keeps the mask on. The preview is never
exported.

**Presence**, below Sharpening, holds **Texture** (medium-scale surface
detail: positive brings it out, negative smooths it, e.g. skin) and
**Clarity** (large-scale midtone contrast, edge-aware so strong edges get
no halo). Both run from −100 to 100, need process 6, and Option-dragging
either previews the detail it adds.

**Lens ▸ Vignetting** (behind the Lens heading's **Vignetting** disclosure,
process 10) removes a lens's vignetting: +100 lifts the corners 2 EV, and
Midpoint, Hardness, Roundness and Centre shape it. **Effects ▸ Vignette**
darkens or lightens the edges of the cropped picture as a creative effect.
Its default **Style**, **Exposure**, changes the edges' exposure in the
scene (up to ±2 EV), before the tone sliders, the curve and the LUT:
brightened edges roll off below white instead of clipping, and
**Highlights** keeps bright skies from darkening. **Paint**, the vignette
of earlier versions, paints the finished picture darker or towards white;
photos edited with it keep it. Style, Midpoint, Roundness, Feather and
Highlights sit behind Effects' **Detail** disclosure. Dragging any of these
sliders renders the photo with the new shape; hold Option while dragging
to see the falloff or mask in greys instead.

**LUT**, below Black & White (collapsed until you open it), applies a
`.cube` 3D LUT as a look. **Import…** copies a LUT into a library next to
the catalog (`CATALOG_PATH.luts/`, by content hash), so moving or deleting
the original never breaks a photo; the menu lists the imported LUTs.
**Input** says what the LUT expects: **Display** (most creative LUTs)
grades the finished picture, while **F-Log** and **F-Log2** (Fujifilm's
camera-log LUTs, such as ETERNA) take the photo after white balance,
exposure and the tone sliders, in place of the base tone curve.
**Strength** blends it in, and 0 % is exactly no LUT. If the library file
goes missing the photo shows without the LUT and the section says so until
the same file is imported again. No LUTs are bundled.

The **Histogram** at the top of the Develop panel shows the red, green,
blue and luminance of what the viewport shows, updating while you drag. Its
triangles light up when shadows (left) or highlights (right) clip, in the
colour of the clipped channels. **J** (or **View ▸ Show Clipping**) marks
clipped pixels in the photo: blown highlights red, crushed shadows blue,
and stripes in the channel's colour where only some channels clip. Click a
triangle to show one side, or hover it to peek. Exports never show it.
On a 13" screen the last sections scroll beneath the histogram; collapse
it (click its heading) and every control fits.

Zooming and panning in the Develop view:

- **Click** the photo to zoom to 100 % with the clicked pixel kept under the
  pointer; click again to return to Fit. **Drag** pans and never zooms.
- **Trackpad pinch** zooms around the pointer.
- A **two-finger trackpad drag** or the **mouse wheel** pans, like a drag
  (never past the photo's edges); **Shift** turns a plain wheel sideways.
  Scrolling never zooms, with or without a modifier. Linked Compare panes
  pan together.
- **Z** toggles Fit/100 % at the pointer, **F** or **Cmd-0** fits, **Cmd-2**
  is 1:2 and **Cmd-1** is 100 % (Ctrl elsewhere); the **Fit / 1:2 / 100%**
  buttons and the **View** menu do the same. The bare digits are star ratings.
- A **DRAFT** badge shows while the view moves or visible tiles are still
  developing; it disappears once the frame has settled at full quality.
- 100 % means one developed pixel per device pixel. EXIF orientation is applied
  on screen.

**Left** and **Right** in Develop step to the previous and next photo of the
grid, skipping offline and unsupported ones, with each photo's own settings
and undo history. The photo's embedded preview (or its grid thumbnail) shows
at once, then the developed draft, then settled tiles. The next and previous
photos are decoded ahead in the background, so stepping to them shows the
developed photo in a few tens of milliseconds (see
[Stepping between photos](docs/technical-direction.md#stepping-between-photos-52)).

**C** (or **View ▸ Compare**) compares two photos side by side in the
Library, as Lightroom's Compare view does: the two selected in the grid, or
the selected (or open) photo and the next. Zoom and pan stay in sync, pixel
for pixel at 100 % (**L** unlinks). **Left** and **Right** bring in another
candidate on the right, **Shift-Left** and **Shift-Right** (or **Tab**, or
a click) choose the active side (outlined), which culling keys apply to,
**S** swaps the sides, and **Return** picks the active side, keeps it on the
left and brings in the next candidate. **D** opens the active side in
Develop; **Esc**, **G** or **C** returns to the grid with both photos
selected. The header's **Swap**, **Linked**, **Pick**, **Develop** and
**Done** buttons do the same (see
[Comparing two photos](docs/technical-direction.md#comparing-two-photos-side-by-side-57-106)).

**N** (or **View ▸ Survey**) surveys the photos selected in the grid, for
culling a burst: all of them tiled to fit the stage, each as large as the
layout allows (Fit only; one selected photo shows alone). The arrows (and
**Home**/**End**) move the active photo (outlined), which the culling keys
apply to; **/** (Shift-7 on a Danish keyboard), **Backspace**, **Delete**
or the × on a hovered tile takes a photo out of the survey while it stays
selected in the grid. A click makes a photo active. **D** opens the active
photo in Develop; **G**, **Esc** or **N** returns to the grid with the
active photo current. Tiles show the photo's stored edits (see
[Survey](docs/technical-direction.md#survey-n-up-132)).

**R** (or **Photo ▸ Crop & Straighten**) opens the crop tool on the whole
frame: drag the handles or move the crop, pick an aspect (Original, 1:1, 4:5,
7:5, 3:2, 16:9, 2:1, 65:24, Free, or type any ratio such as 2.39:1 and
**Save** it as a preset; **X** swaps landscape and portrait), and straighten
with the slider, by dragging outside the crop, or with the **Ruler** (**L**):
drag a line along something that should be level or plumb, and on release
the photo turns so it is, whichever is closer (**Esc** leaves the ruler).
**Guided** (**G**) corrects converging lines: drag guides along up to two
things that should be plumb and two that should be level, and Vertical,
Horizontal and the straighten angle are set so they are; drag a guide's
end to adjust it (the photo follows), drag it off the photo or press
**Backspace** to delete it, and **Esc** leaves guided mode. The guides are
kept with the photo's edit: **G** in a later visit (or after a relaunch)
shows them again to adjust, they turn and flip with the photo, and Reset
drops them; copy and paste carry only the values they set.
**Enter** or **R** commits one undo step and **Esc** cancels. A RAF shot at an in-camera aspect (1:1 on a GFX,
say) opens cropped to it; the tool's Reset returns to the full frame.
**,** and **.** (or **Cmd-[** and **Cmd-]**) rotate a quarter turn and **Photo ▸ Flip Horizontal**
mirrors the photo. The tool fits the photo as turned (and corrected) at the
largest angle so far, so it shows about as large as in Develop; the view holds
still while you drag and fits again when you let go. Pinch zooms about the
pointer and a two-finger drag pans; **Z** toggles Fit and 100 %, **F** fits,
and **Cmd-0**, **Cmd-1** and **Cmd-2** work as in Develop. Clicks stay with
the handles, ruler and guides, which keep their size at any zoom (see
[Crop and rotate](docs/technical-direction.md#crop-and-rotate-61)).

**Y** (or **\\**, or **Settings ▸ Before / After**) toggles the photo's *before*: its
as-shot defaults under its own process version, keeping the crop, with a
**Before** badge; any edit returns to *after*. The **Settings** menu copies,
pastes and syncs develop settings:

- **Shift-Cmd-C** copies the current photo's settings after asking which
  groups to take. The checklist is built from the control registry; Crop &
  Rotate is unticked by default, and the choice is remembered for the session.
- **Shift-Cmd-V** pastes them to the photo open in Develop (one step of its
  history) or, in the Library, to every selected photo.
- **Shift-Cmd-S** syncs the current photo's settings to the rest of the
  Library selection, with the same checklist.
- **Shift-Cmd-R** (**Reset All Settings**) returns every develop setting
  (white balance, light, colour, crop & rotate) of the photo open in Develop,
  or of every selected photo in the Library, to a never-edited photo's, under
  the current process. It is one undo step and keeps the history.
- **Settings ▸ Reset Geometry** (`develop.reset_geometry`, "Reset Geometry of
  Selection" in the Library) returns the crop, aspect, straighten angle,
  ruler line, perspective guides, Transform and Lens (Distortion, profile
  corrections on) to as shot, keeping the 90° turns, flip and every other
  setting, as one undo step (#169). The crop tool has it too, beside
  **Reset Crop** (the whole frame, level, keeping Transform and Lens).
- **Settings ▸ Update to Current Process** (`develop.update_process`) moves
  the photo open in Develop, or every selected photo in the Library, to the
  current process (6) and keeps every adjustment. It is one undo step, and
  each photo also keeps it in its own history. A photo edited under an older
  process shows "Process 2 of 6" beside the Develop title, and its
  Sharpening heading says "Needs process 6" with an **Update** button that
  runs the same command (#140). The photo's look changes with the process
  (process 4's base tone curve, process 6's default sharpening and chroma
  noise reduction), so this is never done silently.
- A paste, sync, reset or process update onto many photos is saved atomically and is one undo step
  (**Cmd-Z** in the Library, **Photo ▸ Undo** anywhere). Each photo also
  keeps the step in its own history, so it can be undone there after a
  relaunch. Pasting never changes a photo's process version (see
  [Copying, pasting and syncing settings](docs/technical-direction.md#copying-pasting-and-syncing-settings-58)).

Set `PHOTO_WORKFLOW_DEVELOP_TRACE=1` to print, for each photo, when the
stand-in, the first (draft) frame and the first settled frame reach the
screen (and, on macOS, the window's
`isOpaque`, `backgroundColor`, `titlebarAppearsTransparent` and `styleMask`
at startup and on each Library ↔ Develop switch). A window-free benchmark
reports the same milestones, exposure-tick latency at each zoom level, and
cache sizes:

```sh
cargo run --release --locked -p preview-service --example develop_bench -- \
  fixtures/raw/fujifilm-gfx-50r-iso100-compressed.raf 2560x1600
```

`step_bench` measures stepping through a folder of RAW files in the same way
(stand-in, draft and settled time per step, with prefetch, without it, or with
a held arrow key):

```sh
cargo run --release --locked -p preview-service --example step_bench -- \
  --mode steps fixtures/raw/*.raf fixtures/raw/*.pef
```

`compare_bench` measures comparing two photos (both sides' first and
settled frames, a synced pan at 100 %, swapping, and advancing to a third
photo, prefetched):

```sh
cargo run --release --locked -p preview-service --example compare_bench -- \
  fixtures/raw/fujifilm-x-pro2-iso500-compressed.raf \
  fixtures/raw/pentax-k10d-iso100.pef \
  fixtures/raw/fujifilm-gfx-50r-iso100-compressed.raf
```

`cargo xtask bench` times each stage separately on the three fixtures: UI
tick, RAW decode cold and warm, draft, settled and 100 % renders, a drag
frame, GPU readback and a full-size export. It reports process CPU time and
wall time (medians of repeats) and appends the results to the gitignored
`bench/history.jsonl`. It compares them with the committed
`bench/baseline.jsonl` and flags stages whose CPU time is more than 20 %
slower; `--strict` makes those fail. See *Stage benchmarks (#29)* in
[docs/technical-direction.md](docs/technical-direction.md).

The initial technical viability phase now supports a **conditional go**. The
catalog-browser spike remains the one authoritative catalog/cache experiment and
now acts as an isolated browse-to-edit adapter: bounded off-thread thumbnail
delivery provides the cached selection immediately, available reviewed originals
enter the durable RAW/wgpu path, and only an exact current asset/selection/frame
identity replaces the cache image. Exposure edits persist per stable real asset.
Offline originals and synthetic scale records remain explicit cache-only states
and never enter RAW development. See the
[viability checkpoint and next milestones](docs/viability-checkpoint.md).

A headless CLI renders the same develop (RAW develop with the photo's white
balance, exposure, the tone and colour controls, the
base tone curve, and sRGB display) through `crates/render-core`, the shared
final-render path, to a PNG, with fit, 1:1 crop, EXIF orientation and the
crop and straighten settings, for window-free checks and reproducible bug
reports. `pwl export` writes the same pixels as sRGB JPEGs with an embedded
sRGB ICC profile and minimal EXIF, as the desktop app's File ▸ Export…
(Shift-Cmd-E) does for the Library selection or the photo in Develop, in the
background with progress and cancel. See
[`apps/render-cli`](apps/render-cli/README.md):

```sh
cargo run --release --locked -p photo-workflow-render-cli -- render \
  fixtures/raw/pentax-k10d-iso100.pef --set exposure=0.5 --size 2048 -o /tmp/k10d.png
cargo run --release --locked -p photo-workflow-render-cli -- export \
  fixtures/raw/pentax-k10d-iso100.pef --size 2048 --quality 90 -d /tmp/pwl-export
```

The path is optional and defaults to the reviewed Pentax fixture when run from
a source checkout. Reviewed
Fujifilm X-Pro2 and GFX 50R examples exercise X-Trans and Bayer RAF imports:

```sh
cargo run --release --locked -p photo-workflow-desktop -- \
  fixtures/raw/fujifilm-x-pro2-iso500-compressed.raf
cargo run --release --locked -p photo-workflow-desktop -- \
  fixtures/raw/fujifilm-gfx-50r-iso100-compressed.raf
cargo run --release --locked -p photo-workflow-desktop -- --help
```

The earlier evidence remains independently runnable:

Developers can compile a project diagnostics overlay into the optimized app:

```sh
cargo run --release --locked -p photo-workflow-desktop \
  --features diagnostics-overlay -- fixtures/raw/pentax-k10d-iso100.pef
```

The header button shows the Develop view's state: zoom, target level and
quality, the source pyramid (binned draft factor, tile grid per level), stage
reruns (source, linear, spatial, final), visible tiles resident versus pending,
CPU and GPU cache bytes against their budgets, decode / draft / first-frame /
tile timings, and the process's current and peak resident memory. Timings are
host wall-clock measurements, not GPU timestamp queries. The overlay performs
no pixel readback, telemetry, persistent logging, or CPU-utilization
estimation. Use Instruments or `perf` for true thread utilization.

Slint's independent repaint diagnostics can be enabled alongside the project
overlay:

```sh
SLINT_DEBUG_PERFORMANCE=refresh_lazy,overlay \
  cargo run --release --locked -p photo-workflow-desktop \
  --features diagnostics-overlay -- fixtures/raw/pentax-k10d-iso100.pef
```

Without `diagnostics-overlay`, collection and diagnostics UI updates are
compiled out and no diagnostics control or panel is visible.

`WorkingLinearRgb` contains the full finite range produced by the current
decode, scaling, interpolation, white-balance, and calibration stages. It is not
the untouched sensor mosaic, and those earlier stages can still discard or
transform sensor information. RGBA32F retained textures cost 16 bytes per
uploaded pixel; device-limit scaling can reduce very large retained sources,
but the transient CPU developed image still costs 12 bytes per pixel before
allocator overhead and coexists with decoder/development allocations.

```sh
cargo run --manifest-path spikes/slint-ui/Cargo.toml
cargo run --manifest-path spikes/image-pipeline/Cargo.toml --locked -- \
  spikes/image-pipeline/fixtures/generated-gradient.jpg
cargo run --manifest-path spikes/raw-color/Cargo.toml --locked -- \
  fixtures/raw/pentax-k10d-iso100.pef \
  target/raw-color-evidence
cargo run --release --manifest-path spikes/gpu-viewport/Cargo.toml --locked
cargo run --release --manifest-path \
  spikes/slint-wgpu-viewport/Cargo.toml --locked -- --self-check
cargo run --release --manifest-path spikes/catalog-preview/Cargo.toml \
  --locked -- --self-check fixtures/raw target/catalog-preview 1000
cargo run --release --manifest-path spikes/catalog-preview/Cargo.toml \
  --locked -- --browse target/catalog-preview
cargo run --release --manifest-path spikes/catalog-preview/Cargo.toml \
  --locked -- --browse target/catalog-preview-live fixtures/raw
cargo run --release --manifest-path spikes/catalog-preview/Cargo.toml \
  --locked -- --native-check fixtures/raw target/catalog-preview-native-check
```

Run the self-check first to index the reviewed fixtures and create the catalog,
then open the browser. It opens in a grid-first Library mode; click a tile (or
use the arrow keys) to select it, then press Enter or the header's `Develop ▶`
button to open Develop for that exact asset — Develop gives the cached JPEG
then the developed GPU viewport most of the window, with the exposure slider
and selected metadata in a compact side panel; use the exposure slider to
persist a nondestructive `-5..=5 EV` edit. Escape or `◀ Library` returns to
Library with the same tile still selected. Passing a second `SOURCE_ROOT` to
`--browse` starts a bounded-worker background scan of that live folder — an
empty or brand-new work root is accepted — and the window shows indexing
progress while rows for new, changed, and cached-unchanged assets keep
appearing as small batches commit, without blocking browsing, culling, or
development; both view modes resolve the selection by stable asset id, so an
incremental batch reordering rows can never make Develop show a different
photo than the one it was opened for.
`--native-check` launches the same real browser in an actual native Slint
window against a source folder, asserts (through in-process state, no
screenshots) that progress and usable rows were observed by completion,
dispatches a genuine synthetic pointer click at a real tile's on-screen
position and asserts it changed the selection (an end-to-end regression check
for click-to-select), and auto-exits.

The standalone durable app remains intentionally single-image and limited to
reviewed PEF and RAF paths. Exact
image/revision/sequence admission prevents stale worker results from being
imported, and immutable per-result textures prevent rejected work from mutating
the displayed frame. The Slint mock uses generated fixtures and keeps its
adjustment rendering simulated. The pipeline spike separately proves deterministic basic transforms,
progressive previews, and stale-result rejection. The RAW/color spike uses one
checksum-verified CC0 Pentax PEF to test typed color domains, repeatable
white-balance/exposure references, Little CMS display/output agreement, and a
bounded JPEG export comparison without claiming production image quality. The
GPU viewport spike compares one offscreen wgpu exposure pass with a CPU
reference, preserves image/revision identity, and separates upload, GPU-work,
and readback timing without coupling the renderer boundary to Slint. The
Slint/wgpu integration spike separately proves that Slint 1.17.1 can sample a
project-produced wgpu 29.0.4 texture through a shared device/queue with no image
pixel readback, upload, or CPU conversion in the visible path; its unstable
wgpu-major coupling and cross-platform surface behavior remain prototype risks.
The catalog/browser spike measures migrated SQLite state, embedded RAW preview
extraction, versioned sharded thumbnail storage, warm-cache reuse,
offline-original behavior, bounded visible-first decode, background writes,
fixed-row Slint `ListView` virtualization at 1,000-record scale, a bounded
background incremental indexing service (fixed worker count, bounded
request/result/event queues, generation-tagged events with exact-generation
admission, deterministic traversal, small committed batches published while
scanning continues, and cancellation/replacement safety), and the narrow
browse-to-edit seam. Its cached selected JPEG is the immediate quick display;
the durable developed texture supersedes it only through exact stable asset,
selection generation, and image/revision/sequence admission.

## macOS app for local testing

One command builds the desktop app in release mode and wraps it in an unsigned
`target/bundle/Photo Workflow Lab.app` with a generated placeholder icon and
the workspace version (`CFBundleShortVersionString`) and git hash
(`CFBundleVersion`, with `-dirty` for uncommitted changes) in its `Info.plist`:

```sh
cargo xtask bundle-mac             # build target/bundle/Photo Workflow Lab.app
cargo xtask bundle-mac --install   # also replace ~/Applications/Photo Workflow Lab.app
open "target/bundle/Photo Workflow Lab.app"
```

Arguments after `--` go to `cargo build`, for example
`cargo xtask bundle-mac -- --features diagnostics-overlay`. To install by hand,
copy the bundle with `ditto "target/bundle/Photo Workflow Lab.app"
"$HOME/Applications/Photo Workflow Lab.app"` after removing any older copy.

Launched from Finder, the app opens the Library: choose **File ▸ Open
Folder…** or a recent folder. It never reaches back into the source checkout
for the fixture. To open a RAW file or a folder through the bundle, pass it as
an argument:

```sh
open -a "Photo Workflow Lab" --args "$PWD/fixtures/raw/pentax-k10d-iso100.pef"
```

A bundled launch appends its output, warnings, errors and panics to
`~/Library/Logs/Photo Workflow Lab/photo-workflow-lab.log` (one
`--- launch` header per run, rotated to `.log.1` past 8 MB); open it in
Console.app or `tail -f` it.

The app is not signed with a Developer ID or notarized. A bundle built on the
same Mac is not quarantined and opens with a double-click. A copy that arrives
by download, AirDrop or another machine is quarantined by Gatekeeper; either
Control-click it in Finder and choose **Open** (on macOS 15 and later, try to
open it once and then choose **Open Anyway** in System Settings → Privacy &
Security), or clear the attribute:

```sh
xattr -dr com.apple.quarantine "$HOME/Applications/Photo Workflow Lab.app"
```

Each rebuild changes the ad-hoc code signature, so macOS may ask again for
folder access. The bundle is for local use only: distributing binaries stays
blocked until the Slint and rawler obligations in the
[dependency policy](docs/legal/dependency-policy.md) are resolved.

## Repository structure

```text
apps/
  desktop/               Durable native RAW exposure application
  render-cli/            Headless `pwl render` RAW-to-PNG through render-core

crates/
  image-domain/          Image/color types, process version, identities, and admission
  develop-settings/      Settings document, control registry, and undo history
  catalog-sqlite/        The durable catalog: library, metadata, previews, culling, edits
  library-index/         Background folder indexing and embedded-preview thumbnails
  raw-loader/            PEF/RAF rawler adapter; whole-frame, regional and binned develop
  viewport-renderer/     Slint-free wgpu upload and exposure renderer
  render-core/           The one RAW + settings to output pixels path (render, export)
  preview-service/       Off-thread decode/render scheduling
  slint-render-bridge/   Narrow unstable Slint/wgpu integration

fixtures/
  raw/                   Reviewed PEF/RAF fixtures and provenance

spikes/
  slint-ui/             Disposable UI and interaction prototype
  image-pipeline/       Disposable CPU pipeline and scheduling experiment
  raw-color/            Disposable RAW decoding and color-management experiment
  gpu-viewport/          Disposable headless wgpu viewport experiment
  slint-wgpu-viewport/    Disposable native texture integration experiment
  catalog-preview/        Disposable virtualized catalog-browser experiment

xtask/                  `cargo xtask` automation, e.g. the local macOS app bundle

docs/                   Product, architecture, and spike decisions
```

Code under `spikes/` is exploratory and may be rewritten or deleted. Moving
code into `crates/` is an explicit review decision, not an automatic cleanup
step. See [Spike strategy](docs/spike-strategy.md).

The first milestone is not a complete photo editor. It is a polished, interactive UI prototype used to answer:

- Can the interface feel fast, sleek, and professional?
- Does the proposed workflow make sense?
- Can the UI support both casual organization and serious editing?
- Is the proposed Rust and Slint stack suitable?
- Which features are essential, and which should be deferred?

## Initial product pillars

1. **Fast browsing**  
   Large libraries should remain fluid while importing, filtering, sorting, and scrolling.

2. **Responsive development**  
   Editing controls should update the image quickly without blocking the interface.

3. **Nondestructive by default**  
   Originals remain untouched. Edits are stored as parameters and can be revised or removed.

4. **Local and user-controlled**  
   The application should not require a cloud service or subscription.

5. **Modular image processing**  
   Decoders, transformations, profiles, and output stages should be independently understandable and testable.

6. **Agent-friendly development**  
   Architecture, tests, fixtures, and performance budgets should make focused agentic contributions practical and reviewable.

## Next milestone

The isolated adapter now covers indexing/cache reuse, generated catalog scale,
virtualized browsing, prioritized thumbnail decode, offline cached previews,
persistent rating/flag/exposure edits, exact developed replacement through
the durable viewport crates, and bounded background incremental indexing of a
live source folder with visible progress and cross-platform-shaped interactive
evidence (`--native-check`, no screenshots). The remaining catalog work is
filtering/metadata breadth, cache repair/eviction, and representative-corpus
evidence over the private 8k-image, ~100 MP RAW library used for realistic
validation.

This milestone establishes the workload and performance budgets needed before a
broad RAW-backend comparison. A tiled resolution-pyramid experiment follows
before full-resolution zoom and memory scalability become product claims.

## Documents

- [Product vision](docs/product-vision.md)
- [Mock UI spike](docs/mock-ui-spike.md)
- [Spike strategy](docs/spike-strategy.md)
- [Tentative technical direction](docs/technical-direction.md)
- [Questions, decisions, and risks](docs/questions-and-risks.md)
- [Viability checkpoint and next milestones](docs/viability-checkpoint.md)

## Non-goals for the first prototype

- Production-quality RAW development
- Lightroom catalog import
- Cloud synchronization
- Mobile applications
- AI editing features
- External plugin loading
- Pixel-perfect imitation of another application

## Independence and trademarks

This is an independent project and is not affiliated with, sponsored by, or endorsed by Adobe, Apple, RawTherapee, darktable, Capture One, or their respective contributors or owners.

Adobe and Lightroom are trademarks of Adobe. Apple and Aperture are trademarks of Apple Inc. Other names may be trademarks of their respective owners.
