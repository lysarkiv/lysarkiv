# Design proposal: masked local adjustments (#198)

> Historical note: this page refers to the former `pwl` tool, removed in #503.

**Status:** reviewed. Thomas agreed with every recommended answer on
2026-11-21; they are recorded under [Decisions](#decisions). **Step 1 (engine
and schema) is implemented**; see [Masked local adjustments
(#198)](../tech/masked-local-adjustments.md#masked-local-adjustments-198) in the
technical direction for what it built and measured, and where it differs from
this proposal (schema 17, not 16; the masks ride in the final pass's uniform,
not a storage buffer; culling is a per-pixel box test). **Step 2 (the Masks
tool) is implemented**; see [The Masks tool (#198, step
2)](../tech/the-masks-tool.md#the-masks-tool-198-step-2). It follows this
proposal, adding a few commands (draw, disarm, select, invert, visible,
duplicate, reset_edits, overlay) and Rename in each row's menu; the list
holds five rows and scrolls. **Step 3 (local Temp and Tint) is
implemented**; see [Local Temp and Tint (#198, step
3)](../tech/local-temp-and-tint.md#local-temp-and-tint-198-step-3). It uses the
Bradford matrix in the final pass's linear sRGB space, keeps the proposed
scale (±40 mired, ±0.01 Duv at D65), sums the controls before turning them
into gains (the same as `Π gᵢ^wᵢ`, since the log gains are linear in them),
and needs no schema bump. **Step 4 (local Texture and Clarity) is
implemented**; see [Local Texture and Clarity (#198, step
4)](../tech/local-texture-and-clarity.md#local-texture-and-clarity-198-step-4). It
follows this proposal with no new process (the "process gating" is the
global controls' minimum, process 6) and no schema bump; the spatial key is
extended per plane by the masks that reach it, so a drag re-runs only the
planes under the mask, and exports run the local kernel over the whole
frame (exact outside the masks). **Step 5 (the brush) is implemented**; see
[Brush masks (#198, step 5)](../tech/brush-masks.md#brush-masks-198-step-5).
It follows the outline below with no schema bump (`kind: "brush"` and a
`strokes` list), a 2048 px 8-bit raster per brush mask in a 192 MB LRU
cache, an incremental painter while a stroke is drawn, and brush masks
that are selected by their pin but not moved. **Step 6 (range masks and
components) is implemented**; see [Range masks and components (#198, step
6)](../tech/range-masks-and-components.md#range-masks-and-components-198-step-6). It
needs no schema bump: a mask of one component is written as before, and a
combined mask is `kind: "combined"` with a `components` list (up to five,
one brush). Ranges sample the exposed scene-linear pixel before the local
edits, and the spatial stage (local Texture and Clarity) reads its input
under the same lens gain and exposure; luminance is L\* with no pick, colour is an OKLab chroma disc picked
from the full-resolution source. Ranges are never culled on their own, and
no smoothing pass was needed. With no ranges, renders are byte-identical.

Thomas, on #198: "maybe we also at some point need the masked edit-type
overlay (that also could be a pulled gradient) … and this could possibly use
the same underlying engine?" It can. A local adjustment is a **mask** (a
weight from 0 to 1 at every point of the photo) plus a small set of **edits**
that apply in proportion to that weight. The post-crop vignette that #197
rebuilt is already one such adjustment: a radial mask over the crop with an
exposure edit. This proposal generalises that piece into linear and radial
gradients that the user draws on the photo, and leaves room for a brush and
for range masks later.

## Contents

- [What we build on](#what-we-build-on)
- [User experience](#user-experience)
- [Data model and settings schema](#data-model-and-settings-schema)
- [Pipeline placement](#pipeline-placement)
- [Reusing the vignette engine](#reusing-the-vignette-engine)
- [Cost](#cost)
- [Copy, paste, sync and presets](#copy-paste-sync-and-presets)
- [Later: brush and range masks](#later-brush-and-range-masks)
- [Testing](#testing)
- [Phasing](#phasing)
- [Decisions](#decisions)

## What we build on

| Piece | Where | What it gives masks |
|---|---|---|
| `image_domain::mask` (#197) | `RadialShape`, `RadialMask`, `LocalExposure`, `MaskedExposure` | A position-only weight (shape distance, then a smoothstep transition) and a hue-keeping scene-linear exposure gain with highlight protection |
| `viewport-renderer/src/mask.wgsl` | `radial_mask`, `local_exposure_gain` | The GPU twin of both, fed the pieces' `uniform()` values |
| The final pass | `linear → exposure → lens vignetting → exposure vignette → black & white → tone & colour → base curve → sRGB → LUT → blend → paint vignette` | A scene-linear point where a per-pixel gain is cheap and keeps the tone controls, the curve and an F-Log LUT seeing a re-exposed scene |
| Tone and colour controls (#56) | `image_domain::tone_adjustments` | Per-pixel and parametric (no neighbourhood), so a per-pixel *amount* is a drop-in change |
| Spatial stage (#128, #172) | Texture and Clarity | Detail bands computed per tile; a per-pixel amount can weight them |
| Crop tool (#177, #187) | `develop_pyramid::CropTool`, `ui/crop.slint` | Handle hit-testing with an 8 px reach, the rotate band and `RotateCursor` glyph, hover hints, a tool that swaps the side panel and has Cancel and Done |
| Spot tool (#131) | `apps/desktop/src/spots.rs`, `ui/spots.slint` | A tool where each operation is one undo step and Esc undoes the whole session; on-canvas circles that follow the zoom but keep a minimum screen size |
| `Spots` | `image_domain::spots` | A fixed-capacity list, so `EditParameters` stays `Copy` |
| Copy, paste and sync (#58) | `SettingsTransfer`, `Section` | A new section is an exhaustive-match arm; the build fails until it is handled |

Two facts shape the design:

1. **A mask depends only on position.** A region, a tile, a binned level and an
   export strip all evaluate the same weight at the same point, so masks keep
   the exactness that tiles and exports rely on. A brush (raster) and range
   masks (pixel value) keep this property too, as long as the raster is a
   fixed function of position and the range test reads only the pixel itself.
2. **The final pass already knows each pixel's point** in the stored frame,
   because process 10's lens vignetting is evaluated there, and in the crop's
   frame, because the post-crop vignette is evaluated there. So masks need no
   new coordinate plumbing in the renderer.

## User experience

### The Masks tool

**M** (or **Photo ▸ Masks**, command `develop.mask.toggle`) opens the Masks
tool in Develop. It works like the crop tool: the side panel becomes the
tool's panel, nothing appears under the photo, and the Develop panel comes
back as it was when the tool closes. Only one tool is open at a time, so R
from the Masks tool opens the crop tool and Q opens the spot tool, each
finishing the other. **Enter** or **M** closes the tool and keeps the masks;
**Esc** undoes every step taken in the tool, as the spot tool does.

The panel, top to bottom:

```text
┌ MASKS ─────────────────────────── Undo  Redo ┐
│ ┌──────────────────────────────────────────┐ │
│ │ ◐ Sky             Linear      👁  ⋯      │ │  mask list: up to 5 rows,
│ │ ◉ Face            Radial      👁  ⋯      │ │  then it scrolls
│ └──────────────────────────────────────────┘ │
│ [＋ Linear (L)] [＋ Radial (E)]              │
│                                              │
│ SKY ───────────── Invert ☐  Reset  Delete   │
│ Amount       ────────●──────────  100 %     │
│ LIGHT                                        │
│ Exposure     ─────●─────────────  −0.70 EV  │
│ Contrast     ──────────●────────     0      │
│ Highlights   ───●───────────────   −40      │
│ Shadows      ──────────●────────     0      │
│ COLOUR                                       │
│ Temp         ──────────●────────     0      │
│ Tint         ──────────●────────     0      │
│ Saturation   ──────────●────────     0      │
│ PRESENCE                                     │
│ Texture      ──────────●────────     0      │
│ Clarity      ──────────●────────     0      │
│ SHAPE (radial only)                          │
│ Feather      ─────────●─────────    50      │
│ Roundness    ──────────────────●   100      │
├──────────────────────────────────────────────┤
│                      [Cancel (Esc)] [Done ⏎] │
└──────────────────────────────────────────────┘
```

- **Mask list.** One row per mask: a kind glyph, a name (double-click to
  rename; the default is "Linear 1", "Radial 2" and so on), the kind, a
  visibility toggle (the eye: a hidden mask is kept but does not render), and
  a ⋯ menu with Duplicate, Invert, Reset Edits and Delete. Clicking a row
  selects the mask and shows its handles on the photo. The list shows five
  rows and then scrolls.
- **Add buttons.** **＋ Linear** and **＋ Radial** arm the matching drawing
  mode (the next drag on the photo draws one); so do **L** and **E**. A
  **＋ Brush** button joins them in a later phase.
- **The selected mask's controls.** These are ordinary registry rows with the
  Develop panel's sliders, double-click reset and hover hints. **Amount**
  (0–100 %, default 100) scales every edit of the mask together, which makes
  a whole local look stronger or weaker without moving each slider. The edits
  are −100…100, default 0, apart from Exposure (−4…+4 EV). Controls that the
  photo's process does not run are greyed out with "Needs process N", as in
  the Develop panel.
- **Shape.** This section only shows the values that cannot be dragged on the
  photo. For a radial mask that is Feather and Roundness. A linear mask has no
  extra rows, because its feather is the distance between its two lines.
- **Footer.** Cancel (Esc) and Done (Enter), pinned below the scrolling
  content, as in the crop panel.

**13" fit.** Thomas's direction for panels (from the review of these
proposals) is room over cramming: a panel may scroll, and its sections
collapse, rather than rows being squeezed to fit. The masks panel fits the
side panel at 1440 × 891 without scrolling anyway, as the crop panel (#177)
does. The estimate below uses the `Metrics` row
heights (control rows 24 px, list rows 22 px):

| Part | Height |
|---|---|
| Header | 28 |
| List (5 rows) and add buttons | about 140 |
| Mask heading, Amount | 48 |
| Light (heading and 4 rows) | 120 |
| Colour (heading and 3 rows) | 96 |
| Presence (heading and 2 rows) | 72 |
| Shape (heading and 2 sub-rows) | 64 |
| Footer | 40 |
| **Total** | **about 610** |

That leaves well over 100 px of slack in the side panel above the filmstrip.
A new `ui_check` test, a sibling of
`crop_panel_replaces_the_develop_panel_and_fits_a_13_inch_screen`, pins the
layout at 13". If later edits (the brush's, range masks) make the panel
taller, it scrolls between its pinned header and footer; rows keep their
`Metrics` heights.
The Develop panel itself gains **no row**. Its title bar gets a small
**Masks** icon button with a count badge (for example "2") between the
process label and Undo. It opens the tool, and its hover hint names the key.
The title bar already holds the process label, Undo and Redo, and there is
room for one 24 px icon button at the default panel width. If the panel is
narrowed (#161), the badge goes first.

### Drawing and editing on the photo

The overlay is drawn by the desktop, like the crop overlay, from a
Slint-free `develop_pyramid::MaskTool`. `MaskTool` owns hit-testing, drags,
the constraint keys and the conversion between screen and mask coordinates.
Handles keep their screen size at every zoom, and shapes follow the photo.

**Linear gradient.**

- **Draw:** press where the full effect should start and drag to where it
  should end. Shift snaps the direction to multiples of 45°.
- **Shown as:** three parallel lines across the photo. The *start* line
  (solid) has the full effect, the *end* line (dashed) has none, and the
  *centre* line, between them, has a round pin. The full-effect side is
  lightly hatched while the mask is selected, so the direction is always
  clear.
- **Edit:** drag the pin to move the whole gradient. Drag the start or end
  line to widen or narrow the transition; the other line stays put. Drag
  anywhere on the centre line away from the pin to rotate it about the pin,
  with the crop tool's rotate glyph (#187); Shift snaps to 15°.

**Radial gradient.**

- **Draw:** press at the centre and drag outwards. The drag sets both radii
  (an ellipse of the drag's box) and Shift makes it a circle. A click without
  a drag places a default ellipse, a quarter of the frame's short side across.
- **Shown as:** the outer ellipse (solid; the mask reaches 0 there), the
  feather's inner ellipse (dashed; the full effect is inside it), a centre
  pin, and four square handles on the outer ellipse's axes.
- **Edit:** drag the pin to move. Drag an axis handle to change that radius;
  Shift keeps the proportions. Drag the dashed ellipse to change the feather.
  Drag just outside the outer ellipse (a band of `ROTATE_BAND` px, as at the
  crop's corners) to rotate, with the rotate glyph.
- **Inside by default:** a new radial mask affects its inside. **Invert**
  (the heading's checkbox, or **I**) affects the outside, which is how a
  local vignette or a darkened surround is made.

**Selecting and deleting.** Every mask shows its pin; only the selected one
shows its lines and handles. Clicking a pin selects that mask, and clicking
empty photo with no drawing mode armed deselects. Pins of overlapping masks
are resolved nearest-first, as spot circles are. **Backspace** or **Delete**
removes the selected mask. **Tab** hides the panel and keeps the tool, as in
the crop tool; zoom (Z, F, click, pinch) and pan work as everywhere else.

### Seeing the mask

#197 set the rule: the photo always renders with the edit, and **holding
Option (Alt)** shows the mask itself.

- **Hold Option** (while dragging or not) to tint the selected mask's weight
  over the photo. The tint uses `Palette.mask-overlay`, a new token
  (translucent red in Graphite and Warm alike, because red reads against most
  photos). With a colour tint the content stays visible, which matters when
  painting along an edge. A grey matte, like the vignette previews, would
  hide it.
- **O** (or the panel's overlay toggle, `develop.mask.overlay`) keeps the
  tint on until pressed again. It is kept for the session, not per photo.
- **Option-drag of a mask's slider** works as Option does elsewhere: it shows
  the tint during the drag, and letting go of Option mid-drag shows the photo
  again.
- The tint is a display-only overlay (in the same place as the sharpening
  mask preview): never exported, not counted in the histogram, and it pauses
  the clipping overlay while it shows.

### Keys

All of these are plain letters or named keys, so they work on a Danish
keyboard without Alt.

| Key | In the Masks tool |
|---|---|
| **M**, **Enter** | Done (keep the masks) |
| **Esc** | Leave the drawing mode, else cancel (undo the tool's steps) |
| **L** / **E** | Draw a linear / radial gradient next |
| **I** | Invert the selected mask |
| **H** | Hide or show the selected mask (the eye) |
| **O** | Keep the mask overlay on |
| **Option** (held) | Show the selected mask's overlay |
| **Backspace**, **Delete** | Delete the selected mask |
| **Shift** while dragging | Constrain: 45° (linear), circle or proportions (radial), 15° rotation |
| **R** / **Q** | Switch to the crop / spot tool |
| **Z**, **F**, **Tab** | Zoom, fit, side panel, as in Develop |

In Develop, **M** opens the tool. M is unbound in Develop today; P, X, U and
the digits are the culling keys.

### Undo, Before and Reset

- Each operation is one undo step, named for what changed: "Add Linear Mask",
  "Move Mask", "Resize Mask", "Rotate Mask", "Mask Feather", "Mask Exposure",
  "Invert Mask", "Delete Mask" and so on. A slider drag or a handle drag
  previews live and commits on release. Undo and redo keep the tool open.
- **Before** (Y) shows the photo without masks, as it shows it without any
  other edit.
- **Reset All** clears the masks. A new **Reset Masks** command
  (`develop.mask.reset`, in the panel's heading and in Settings) clears only
  the masks. **Reset Geometry** keeps them, because they are not geometry.

### Control channel and inspection

Every interaction runs a registered command, so a script and a click take
the same path:

- `develop.mask.toggle`, `develop.mask.done` and `develop.mask.cancel`;
- `develop.mask.add {kind, …shape}` (without a shape, the default for the
  kind);
- `develop.mask.select {index}`, `develop.mask.remove {index?}`,
  `develop.mask.reset`;
- `develop.mask.set {index?, amount?, exposure?, contrast?, highlights?,
  shadows?, temperature?, tint?, saturation?, texture?, clarity?, invert?,
  visible?, name?}`;
- `develop.mask.shape {index?, …}` (start and end, or centre, radii, angle,
  feather and roundness);
- `develop.mask.overlay {enabled?}`.

`ui.inspect` reports the open photo's `masks`, each with its shape and edits
and its `on_screen` handles in physical viewport pixels, and, while the tool
is open, `mask_tool` (`selected`, `mode`, `dragging`, `overlay`). The control
demo gains a masks step with screenshots in Graphite and Warm.

## Data model and settings schema

### Schema 17: `adjustments.masks`

A list in application order, at most `MAX_MASKS` (16, see the open
questions), omitted while empty. So a photo without masks keeps its document
shape, its `render_key()` and its pixels. An example with one mask of each
kind:

```json
{
  "masks": [
    {
      "name": "Sky",
      "kind": "linear",
      "start": { "x": 0.50, "y": 0.10 },
      "end":   { "x": 0.50, "y": 0.42 },
      "edits": { "exposure": -0.7, "highlights": -40 }
    },
    {
      "name": "Face",
      "kind": "radial",
      "centre": { "x": 0.61, "y": 0.38 },
      "radius": { "x": 0.08, "y": 0.11 },
      "angle": -12.0,
      "feather": 60,
      "invert": false,
      "amount": 80,
      "edits": { "exposure": 0.3, "texture": -25 }
    }
  ]
}
```

| Field | Range, default | Notes |
|---|---|---|
| `name` | up to 64 characters; default "Linear N", "Radial N" or "Brush N" | Shown only; not in `render_key()` |
| `kind` | `linear`, `radial`, `brush` (step 5) | An unknown kind fails the document, as an unknown LUT input does |
| `visible` | `true` | Written only while `false`; a hidden mask is skipped by the renderer and the render key |
| `amount` | 0…100 %, 100 | Scales every edit; written only while not 100 |
| `invert` | `false` | Written only while `true` |
| `start`, `end` (linear) | points | The full effect at `start`, none at `end`; points may lie outside the frame |
| `centre` (radial) | point | |
| `radius` (radial) | 0.002…2 of the long side, per axis | |
| `angle` (radial) | −180…180°, 0 | Clockwise, as the straighten angle |
| `feather` (radial) | 0…100, 50 | The share of the radius over which the weight falls |
| `roundness` (radial) | 0…100, 100 | 100 is the ellipse; lower values square it towards a rounded rectangle |
| `strokes` (brush, step 5) | up to 2048, each `{radius, feather, flow, erase?, points}` | `radius` 0.001…0.5 of the long side, `feather` and `flow` 0…100, `points` a flat `[x, y, …]` list on a 1/65535 grid of the as-shot frame (up to 4096 points); `erase` written only while true. No schema bump: an older build rejects `"kind":"brush"` as it would a newer schema |
| `edits.exposure` | −4…+4 EV, 0 | |
| `edits.contrast`, `highlights`, `shadows`, `saturation` | −100…100, 0 | |
| `edits.temperature`, `edits.tint` | −100…100, 0 | Relative shifts, not kelvin |
| `edits.texture`, `edits.clarity` | −100…100, 0 | |

Each edit is omitted while 0, and `edits` while all are. A mask with no
non-zero edit renders nothing and is skipped by the render key, so drawing a
shape before moving a slider changes no pixel.

**Coordinates: the as-shot frame.** Points are fractions of the as-shot frame
(the stored frame under the EXIF orientation, before the user's quarter turns
and flip). Radii are fractions of its long side, so a circle stays round on
any aspect. Guided perspective's guides (#136) use the same frame. This frame
was chosen over the others for these reasons:

- **Over the stored (sensor) frame.** Spots use the stored frame because dust
  sits on the sensor. A gradient describes the *scene*. If a "darken the sky"
  gradient were pasted from a landscape shot onto one taken in portrait
  orientation, it would land sideways in the stored frame. In the as-shot
  frame it stays at the top.
- **Over the output (cropped) frame.** A mask is on the content, so cropping,
  straightening, quarter turns, flips, perspective and distortion all carry
  the mask with the content. The final pass evaluates the mask at each
  pixel's stored point, mapped through the EXIF orientation (a cheap affine),
  so this holds exactly, even under a perspective warp. On screen the handles
  follow the same map, and a radial outline under a strong warp is drawn as
  the warped curve it really is, sampled as a polyline.
- **Unlike the post-crop vignette.** That vignette stays relative to the
  crop, as a frame around the picture does. A local radial set to Invert is a
  different tool: it stays on the content.

**Reading and migration.** The same rules as every schema bump apply:

- On read, values are clamped into range, non-finite values reset, names are
  cut to 64 characters, and the list is cut to `MAX_MASKS`.
- Migration 16 → 17 drops a stray `adjustments.masks` (schema 16 ignored it).
  (Written as schema 16 here first; #204 took 16 for the vignetting range.)
- The bump makes older builds refuse a document with masks that they would
  drop on re-save.

**In the code.** `develop_settings::Mask` is the document type, and
`image_domain::LocalMasks` is a fixed-capacity list (like `Spots`), so
`EditParameters` stays `Copy`. It holds each mask's resolved weight function
and its edit amounts already multiplied by Amount. Masks are edits: they are
in `EditParameters`, in `render_key()` (visible masks with a non-zero edit
only), in `edited_everywhere()`, and in Copy Settings (a new `Section::Masks`).
The mask controls are registered in the control registry under
`mask.exposure`, `mask.contrast`, … with their labels, ranges, steps and
formatting. The panel's rows come from the registry, so ranges and reset are
declared once, like every other control. These ids are never renamed or
reused.

## Pipeline placement

All shape-based masks act in **scene-linear light in the final pass**,
except Texture and Clarity, which act in the spatial stage where their
bands are computed. Nothing runs in the source stage, so no mask edit
re-develops a tile.

```mermaid
flowchart LR
  subgraph Source["Source (per tile, cached)"]
    D["develop: WB, highlights,<br/>matrix, lens profile, DR"]
  end
  subgraph Spatial["Spatial stage (keyed)"]
    S["sharpen, chroma NR,<br/>Texture and Clarity<br/>amount = global + Σ wᵢ·localᵢ"]
  end
  subgraph Final["Final pass (per pixel)"]
    direction LR
    E["2^EV exposure"] --> LV["lens vignetting<br/>(process 10)"]
    LV --> WB["local Temp/Tint<br/>Π gᵢ^wᵢ"]
    WB --> LE["local Exposure<br/>LocalExposure at Σ wᵢ·EVᵢ"]
    LE --> PV["post-crop vignette<br/>(Exposure style)"]
    PV --> BW["black and white"]
    BW --> TC["tone and colour<br/>params = global + Σ wᵢ·localᵢ"]
    TC --> C["base curve, sRGB"]
    C --> L["LUT, blend"]
    L --> PP["paint vignette"]
  end
  D --> S --> E
```

The masks' weights `wᵢ` are evaluated once per pixel and shared by every
local edit at that pixel.

| Edit | Where | How |
|---|---|---|
| **Exposure** | After the photo's exposure and lens vignetting, before the post-crop vignette | `LocalExposure` at `e = Σ wᵢ·EVᵢ`, unchanged from #197 with its Highlights protection fixed at 0. Brightening rolls off below white, so a brightened face adds no clipping; darkening is the plain gain. One gain per pixel keeps hue |
| **Temp, Tint** | Just before local Exposure | A chromatic adaptation in a cone space (the published Bradford or CAT16 matrix), each mask a diagonal gain normalised to keep luminance; masks combine as `Π gᵢ^wᵢ`, computed as `exp2(Σ wᵢ·log2 gᵢ)`. ±100 Temp is about ±40 mired, ±100 Tint about ±0.01 Duv, to be tuned by eye and recorded. This is not the source-stage white balance: highlights already reconstructed for the global neutral stay as they are, which is acceptable for a local tint and stated in the user guide |
| **Contrast, Highlights, Shadows, Saturation** | The tone and colour step | Per-pixel parameters `p(x) = p_global + Σ wᵢ·pᵢ`, clamped to the control's range, then the existing formulas. One evaluation per pixel, however many masks |
| **Texture, Clarity** | The spatial stage | Per-pixel amounts with the same rule; the detail bands are computed where any amount is non-zero |

**Why parameters are summed rather than masks applied one after another.**
Summing the parameters costs one tone evaluation per pixel, whatever the
number of masks, and two overlapping masks add as the user expects (−20 and
−20 Highlights give −40). The existing tone controls are proven monotonic
across their whole range, so clamping the sum to that range keeps the result
monotonic and needs no new proof. The cost is that a photo with global
Shadows +100 cannot be lifted further locally. Sequential application would
allow that, but it costs a tone evaluation per mask per pixel. See the open
questions.

**Process gate: none.** The rule in
[Process versions](../tech/process-versions.md#process-versions) asks for a
new process only when an *existing* stored setting would render differently.
Masks are a new control, and no masks (or masks with no non-zero edit) is an
exact no-op under every process, as the post-crop vignette is. So:

- masks work under every process;
- each local edit follows its global control's minimum process. Local Texture
  and Clarity need process 6 (process 9's band and cells where the photo is
  on 9 or later; local Threshold and Size are not offered). Exposure, tone,
  colour and Temp/Tint run everywhere. Processes 1–3 have no base curve, so
  there, as with the global controls, the values go straight to the encoding;
- later changes to a local formula for non-zero values follow the global
  controls' rule and add a process. This puts masks inside the
  [Look stability](../tech/process-versions.md#look-stability-199) policy,
  because they render through the process's tone controls. They are not an
  effect outside the process, as the vignette is.

## Reusing the vignette engine

#197 built `image_domain::mask` so that a radial mask with an exposure offset
could be placed anywhere. Masks generalise it in three small steps, each
checked against the vignette's bytes:

| Today | Generalised | Guard |
|---|---|---|
| `RadialShape { centre, scale: (sx, sy), exponent }`: axis-aligned | `MaskShape::Radial { centre, m: 2×2, exponent }`. A rotated ellipse is `d = ‖M·(p − c)‖ₙ`; the vignette's `M` is `diag(sx, sy)` | The off-diagonal products are exactly 0, so `x·sx + y·0` is `x·sx` in IEEE arithmetic and the vignette renders the same bits. Pinned by the existing hashes; if a backend's fused multiply-add ever changes a bit, the axis-aligned path stays as its own branch |
| — | `MaskShape::Linear { origin, direction }`: `d` is the signed distance along the gradient, scaled so that 0 is `start` and 1 is `end` | New |
| `RadialMask { shape, centre, width }`: smoothstep transition | `Mask { shape, centre, width, invert }`, the same smoothstep. A local radial's inner edge is `1 − feather` of the radius and its outer edge the radius; a linear's transition runs from `start` to `end`. The weight is `1 − smoothstep(…)` for "inside", and Invert flips it | The vignette keeps its own constructor and `uniform()` layout |
| `LocalExposure { stops, highlights }` | Used as it is, with `stops = Σ wᵢ·EVᵢ` | None needed |
| `MaskedExposure` (the vignette) | Unchanged | The vignette stays its own setting and code path, not a mask entry. Moving it into the list would change its migration story for no gain |

On the GPU, `mask.wgsl` gains `mask_distance(kind, …)` beside `radial_mask`.
The masks travel as one storage buffer of at most 16 entries, each three
`vec4`s of shape plus three `vec4`s of edits (96 bytes, so 1.5 KiB in all),
with a count in the final pass's uniform. (As built in step 1 they ride in
the final pass's uniform itself, 16 × 96 bytes plus a count and the global
tone, so no new binding: the frame uniform grew from 400 to 1568 bytes.) The CPU twin and the shader use the
same `uniform()` values and constants, as the vignette's do, and
`tiled_gpu.rs` compares them within the existing one-code tolerance.

**Support culling.** A radial mask is zero outside its outer ellipse, and the
inverse holds for an inverted one. So each mask carries a bounding box in
the as-shot frame:

- the final pass skips a mask for a tile or export strip that misses its box;
- a pixel outside every mask's support takes today's code path exactly;
- a linear gradient is constant (0 or 1) beyond its two lines, so only the
  band between them evaluates the smoothstep.

## Cost

**Per drag tick.** Any mask change (a handle drag, a slider other than
Texture or Clarity, Amount, Invert) changes `FinalParams` only. No source,
linear or spatial stage re-runs: the same path as a vignette or exposure tick.

- **Reference:** the vignette drag measured 0.33–0.38 ms of CPU per tick
  (`stage_bench`'s `vignetting_drag_frame`).
- **Target:** within 20 % of that with 16 masks.
- **GPU work** is a handful of ALU operations per mask per pixel, in a pass
  that is bandwidth-bound.
- **Exception:** a mask with Texture or Clarity re-runs the spatial stage for
  the tiles under its old and new support, at a Presence tick's cost (#184).
  That is about 10 ms on the Mac Studio and 27 ms on the laptop at 1:1 on the
  K10D. The existing input coalescing keeps the drag smooth while the exact
  tiles catch up.
- **New bench:** `mask_drag_frame` (handle drag, final pass only) and
  `mask_presence_drag_frame`, with `stage_runs` checked as zero for the
  stages that must not run.

**Per export.**

- **Final pass:** going by #197's measurements (93 ns/pixel plain, +24…49 ns
  for a radial exposure vignette), one full-frame mask with Exposure and a
  tone edit is expected to cost about **+40–70 ns/pixel** over the masked
  area. On a 51 MP GFX export that is about 2–3.5 s of summed CPU, about
  +7–12 % of its 28 s, spread over the strip workers.
- **Tone step:** tone evaluation is skipped today when every global tone
  control is 0. With masks, it is skipped only for pixels outside every
  mask's support.
- **Small masks** cost in proportion to their area, through support culling.
- **Texture and Clarity:** local amounts add their band computation where the
  global amount is 0. That is the cost of a global Presence edit over the
  masked area.

The cost is reported in the PR that adds each step, as #189 and #197 did.

## Copy, paste, sync and presets

- **Copy Settings** gets a **Masks** section. It is unticked by default, like
  Crop & Rotate and Spot Removal, because masks are drawn for one picture.
  When ticked, it replaces the target's masks with the source's, at the same
  relative places in the as-shot frame. For a burst or a series from a
  tripod, that is exactly the sky on every frame.
- **Sync** has the same checklist and default.
- **Presets** (#188) can carry masks when the section is ticked as the
  preset is saved, for example a "graduated sky" preset. The presets proposal
  keeps Masks unticked by default.
- **Reset Geometry** keeps masks; **Reset All** and **Reset Masks** clear
  them.
- **Guides** stay with their own rule; masks do not interact with them.

## Later: brush and range masks

These are designed in outline now so that the schema and the engine leave
room for them. Each becomes its own issue once the gradients have landed.

**Brush (K).**

- **Strokes as data.** A brush mask is a list of strokes in the as-shot
  frame. A stroke is points, a size, a feather, a flow, and add or erase. The
  settings hold the strokes, never pixels, so a document stays small and
  copy and paste keep working.
- **Raster cache.** The strokes are rasterised into a single-channel mask of
  fixed resolution (for example 2048 px on the as-shot frame's long side, to
  be measured). The cache is keyed by a hash of the strokes and resampled
  bilinearly by every tile, level and export strip. The raster is a fixed
  function of position, so tiles and exports stay exact.
- **Cost.** Rasterising happens per stroke change: incremental while
  painting, and complete when a photo opens.
- **Keys.** **K** selects the brush; `-` and `+` resize it (as the spot tool
  does, because `[` and `]` need Alt on a Danish keyboard). Erase is a
  toggle key (for example **X** inside the tool), because Option is taken by
  the overlay.

**Range masks.**

- A luminance or colour range that *intersects* a shape or brush. For
  example, the sky gradient only where it is bright, so a tree crossing the
  horizon is left alone.
- The range reads the pixel's own scene-linear value before local edits, so
  it stays per pixel. A short smoothing of the range weight may be needed to
  avoid noisy edges; that would make it a small spatial step, to be measured.

**Combining.** Several components per mask, each added, subtracted or
intersected, are the general form. The schema allows for it: a mask with a
single shape today becomes a mask whose `components` list has one entry. The
migration is mechanical.

## Testing

- **Settings:**
  - round trip, clamping, the 16 → 17 migration and the cap;
  - a schema 16 document is unchanged;
  - `render_key()` ignores names, hidden masks and masks without edits.
- **Engine:**
  - no masks renders the pinned hashes for every process;
  - a mask with no edits is byte-identical to none;
  - the vignette is byte-identical after the shape generalisation;
  - GPU against the CPU twin within one code for both kinds, invert, rotation
    and stacking;
  - a region, a tile and a binned level equal the whole frame at the same
    points;
  - local Exposure never lifts a pixel below white past it;
  - stacking clamps at the control's range.
- **Geometry:** a mask stays on the same content after a quarter turn, a
  flip, a crop, a straighten and a perspective change; pasting onto a
  portrait-oriented photo keeps a top gradient at the top.
- **UI (`ui_check`):**
  - the tool swaps the panel and restores the Develop panel on Done and
    Cancel;
  - the 13" fit;
  - drawing and editing each kind with the pointer, Shift constraints and
    the rotate band;
  - Option shows the overlay only while held;
  - each operation is one undo step and Esc undoes the session;
  - the keys work without Alt.
- **Render-core:** export, `pwl render` and developed thumbnails show masks.
  An export equals the Develop view's 1:1 within the existing tolerance.

## Phasing

Each step is one PR with its own gates, measurements and user-guide update.

```mermaid
flowchart LR
  P1["Step 1: engine and schema"] --> P2["Step 2: Masks tool,<br/>linear and radial"]
  P2 --> P3["Step 3: local Temp/Tint"]
  P2 --> P4["Step 4: local Texture/Clarity"]
  P3 --> P5["Step 5: brush"]
  P4 --> P5
  P5 --> P6["Step 6: range masks<br/>and components"]
```

| Step | Scope | Visible result |
|---|---|---|
| 1. Engine and schema | Schema 17 and migration; `MaskShape` generalisation (vignette bytes pinned); linear and radial weights on CPU and GPU with support culling; local Exposure, Contrast, Highlights, Shadows and Saturation; `EditParameters`, render key and render-core; `Section::Masks` in copy and sync; `develop.mask.add/set/shape/remove` commands; benches | Masks made by command and pasted onto photos render everywhere, including export |
| 2. Masks tool | M, the panel and its 13" fit test; on-canvas drawing and handles for both kinds; the Option overlay and O; undo labels; `ui.inspect`; control demo; title-bar button; user guide | Thomas draws gradients by hand |
| 3. Local Temp/Tint | The cone-space adaptation, its constants recorded, CPU and GPU, tests | Warm a sunset sky, cool a shadow |
| 4. Local Texture and Clarity | Per-pixel amounts in the spatial stage, its key extended, the drag bench, process gating | Smooth skin in a radial, add clarity to a foreground |
| 5. Brush | Strokes, raster cache, K, size, feather, flow and erase, cost measured | Free-form masks |
| 6. Range masks and components | Luminance and colour ranges; add, subtract and intersect | Gradients that spare what crosses them |

Steps 3 and 4 are independent and can be done in either order.

## Decisions

Thomas agreed with every recommended answer on 2026-11-21. Each is recorded
here with its reasoning.

1. **Tool or section?** Is the masks UI a modal tool that swaps the side
   panel (like the crop tool), or a section in the Develop panel?
   *Decided:* a tool. It needs the photo's full attention for its handles,
   it keeps per-mask edits apart from the global ones, and the crop panel
   has proved the pattern.
2. **Keys.** *Decided:* **M** opens the tool; inside it, **L** and **E**
   arm a linear or radial gradient, **I** inverts, **H** hides, **O** keeps
   the overlay, and **K** is the future brush. All work without Alt on a
   Danish keyboard.
3. **Coordinate frame.** *Decided:* the as-shot frame (EXIF orientation
   applied, before the user's turns), so masks stay on the content through
   any geometry edit, and a pasted sky gradient lands at the top of a
   portrait-oriented shot too.
4. **Copy Settings default for Masks.** *Decided:* unticked, like Crop &
   Rotate and Spot Removal.
5. **Stacking.** Sum the parameters and clamp to the control's range (one
   evaluation per pixel), or apply masks one after another (unbounded, one
   evaluation per mask)? *Decided:* sum and clamp. Revisit only if
   Thomas hits the limit in practice.
6. **Overlay look.** *Decided:* a translucent colour tint over the photo
   (Option held, O to keep it), rather than the vignette's grey matte, so the
   content stays visible while placing a mask.
7. **Masks per photo.** *Decided:* 16 (1.5 KiB of GPU buffer). Raise it
   later if needed; the cost is per masked area, not per mask.
8. **Edits in the first PR.** *Decided:* Exposure, Contrast, Highlights,
   Shadows and Saturation first; Temp/Tint and Texture/Clarity as steps 3
   and 4. Whites, Blacks and Vibrance are left out until asked for.
9. **Process gate.** *Decided:* no new process. Masks are a new control
   that is an exact no-op when absent. Each local edit takes its global
   control's minimum process, and future formula changes follow the global
   controls' rule.
