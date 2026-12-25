# Spike Strategy

## Purpose

This repository is both the project laboratory and the likely home of the
eventual application. Experimental and durable work remain visibly separated
so that useful evidence can accumulate without turning prototypes into
production architecture by accident.

## Time box

The initial viability phase is time-boxed to four to six weeks of focused work.
It should end with a written go, redirect, or stop decision. An extension should
answer one specific unresolved risk rather than add general polish.

## Spike tracks

### Slint UI

Location: `spikes/slint-ui/`

Questions:

- Can Slint provide a polished, dense desktop interface?
- Do resizing, focus, shortcuts, scrolling, and selection behave naturally?
- Can a large virtualized grid and custom image viewport remain responsive?
- Is the boundary between Slint and application/rendering code narrow?

The original mock covers visual direction and basic interaction. The separate
archive-browser spike now supplies fixed-row `ListView` virtualization evidence;
automated interaction, sustained visible performance, and custom viewport
integration remain open.

### Image pipeline

Location: `spikes/image-pipeline/`

Questions:

- Can a selected image move through typed processing stages predictably?
- Can low-resolution previews appear immediately and be replaced by higher
  quality results?
- Can obsolete work be cancelled or discarded using image and revision IDs?
- Can CPU reference behavior and GPU previews agree within stated tolerances?
- Can preview caching and viewport rendering avoid blocking the UI thread?

The initial scope should use a small number of JPEG fixtures and only basic
exposure, contrast, and resampling operations.

The completed spike supports the typed-domain, deterministic-reference,
progressive-quality, cancellation, and exact-admission ideas. Narrow identity,
admission, and scheduling contracts have been rewritten durably; cache policy
and durable progressive quality remain open.

### RAW and color management

Location: `spikes/raw-color/`

Questions:

- Do available decoders provide a technically and legally viable base?
- Can representative RAW files from multiple vendors be decoded reliably?
- Are camera, working, display, and export color domains explicit?
- Can white balance and exposure produce credible reference results?
- Can an ICC-managed display path and exported JPEG or TIFF agree with trusted
  reference software closely enough to justify continued investment?

This spike is not expected to produce production-quality RAW development. It
must demonstrate that quality can improve incrementally without replacing the
architecture.

The completed spike supports replaceable RAW/color adapters and explicit color
domains. The durable slice has promoted and expanded RAW development to reviewed
PEF plus Bayer/X-Trans RAF paths. ICC display/export evidence remains
prototype-only.

### GPU viewport

Location: `spikes/gpu-viewport/`

Questions:

- Can a typed offscreen texture operation agree with a deterministic CPU
  reference within an explicit tolerance?
- Do image and edit revision identities remain visible at the GPU boundary?
- Can upload, GPU work, and readback costs be separated repeatably for
  viewport-sized inputs?
- Can the renderer contract remain project-owned and independent of Slint?

The initial headless exposure experiment answers these questions on one Apple M2
Metal system with exact observed agreement and separate 1080p/4K timings. Other
backends, retained textures, device-loss recovery, and actual Slint texture
integration remain open.

### Slint / wgpu viewport integration

Location: `spikes/slint-wgpu-viewport/`

Questions:

- Can Slint present a project-produced wgpu texture without a CPU pixel round
  trip?
- Can resize, zoom, pan, and explicit image/revision admission remain behind a
  narrow project boundary?
- Which pixel copies, uniform updates, surface ownership, backend constraints,
  and wgpu-version coupling are required?

Slint 1.17.1 can import a retained `Rgba8Unorm` wgpu 29.0.4 texture when project
rendering uses Slint's exact device and queue. The visible path updates one
32-byte uniform and has no image pixel upload, readback, CPU conversion, or
explicit texture copy; Slint samples the texture into its own surface. The
unstable wgpu-major API, Slint-owned surface/presentation, broad dependency
graph, occluded automation environment, device/surface recovery, and
cross-platform behavior remain explicit limitations. The spike keeps those
versions; the app does the same on Slint 1.19.1 and wgpu 30.0.2 (#338).

### Archive browser and preview cache

Location: `spikes/catalog-preview/`

Questions:

- Can one migrated SQLite archive retain offline/culling state and reuse a
  sharded encoded preview cache?
- Can fixed workers prioritize selected/visible thumbnails through bounded,
  coalescing queues without UI-thread decode or writes?
- Can Slint virtualize generated 1,000-record scale as fixed four-tile rows?
- Can selection produce a project-owned typed handoff and consume the durable
  viewport crates without duplicating archive or renderer implementations?

The spike now answers these questions at a deterministic headless and locally
runnable UI boundary. `ListView` owns row delegate virtualization; runtime
callbacks expose actual delegate creation and a viewport/row/overscan
calculation keeps the headless model bound independent of archive size. The
headless check does not instantiate or assert live Slint delegates. The cached
selection is the immediate quick display; available real RAW selections now
enter the durable off-thread development path and exact stable-asset/selection/
frame admission controls replacement. Exposure persists in transactional schema
version 4. A bounded-worker background indexing service now indexes a live
source folder incrementally off the UI thread, tags every event with an exact
scan generation so cancellation/replacement cannot admit stale progress, and
publishes small committed batches while scanning continues; a `--native-check`
mode drives the real browser in an actual native Slint window to assert
progress/usable-rows/completion were observed, with no screenshots. Visible
cross-platform interaction review, cache repair/eviction, and private-corpus
evidence remain open.

### Tiled full-resolution Develop

Location: `spikes/tiled-develop/`

Questions:

- Can Fit, 100%, zoom, and pan use physical-pixel geometry and a
  screen-density-matched resolution pyramid?
- Can stable tiles retain explicit core/source rectangles and future
  neighborhood margins without coupling cache identity to ephemeral view
  generations?
- Can visible-first work, cancellation/coalescing, exact admission, and CPU/GPU
  retention remain bounded during replacement-heavy navigation?
- Can Slint display 100% level-0 pixels through project-owned small wgpu tile
  textures without one oversized full-resolution texture?
- What source-preparation memory remains when the current rawler boundary must
  decode and develop the whole RAW before tiles exist?

The isolated spike answers the first four questions positively through pure
geometry/planning tests, a deterministic lazy 100.7 MP self-check, bounded
two-worker scheduling, a 64 MiB CPU tile LRU, a 128 MiB interactive GPU tile LRU
plus an 8 MiB deterministic stress configuration with immutable viewport
accumulation, exact frame plus view admission, CPU/GPU
agreement, and the real shared-device Slint path. After a complete backing
exists, incomplete generations remain offscreen while newly complete submitted
generations may advance the exact layer during sustained input; no newer pending
view plus zero missing tiles marks final settle. The last exact viewport
transforms immediately above a viewport-sized full-image backing preview for
anchored click/zoom/pan, preserving sharp retained regions and using the softer
backing only where movement exposes new pixels. This decouples input from exact
tile completion without retaining a full-resolution preview texture.
Mouse/trackpad pan and rapid zoom events are coalesced
before exact refinement; interactive GPU submissions do not wait for device
completion, and one global sampling equation prevents per-tile scaling seams.
Two private
different-camera RAF observations answer the fifth negatively: complete
RGB-f32 retention was 585.04 and 274.66 MiB, while process peak RSS reached
approximately 2.09 and 1.02 GB. Post-preparation navigation remained bounded
and responsive, but rawler 0.7.2 still exposes no reduced-resolution or regional
RAF/PEF decode/development capability.

Continue with the project-owned tiled navigation/display contract. Redirect the
RAW source boundary before claiming scalable full-resolution RAW editing. A
candidate backend must return deterministic scene-linear requested
level/regions with explicit stage margins/exact cores, cancellation inside
decode/demosaic, and concurrent memory proportional to requested regions and
workers. Do not promote the whole spike or add broad product controls around
the current whole-frame source.

### Region-capable RAW development

Location: `spikes/raw-region/`

Questions:

- Can metadata and usable levels be discovered without unpack/development?
- Can one retained mosaic serve deterministic scene-linear half-open regions
  with explicit CFA/demosaic margins and exact returned cores?
- Can decode/demosaic cancellation, stable identity, serialized ownership, and
  memory accounting remain project-owned?
- Does that boundary materially improve first-region latency and peak memory on
  the same reviewed 51 MP source?

The focused LibRaw 0.22.2 experiment answers the full-resolution region question
positively without running a backend contest. Metadata discovery performs no
unpack. Cropbox processing retains one format-required mosaic instead of a full
developed RGB image; adjacent exact cores match one bounding oracle bit-for-bit,
negative and greater-than-one scene-linear values survive, active Bayer/X-Trans
demosaic cancellation passes, and exact stale admission rejects obsolete work.
The reviewed compressed X-Trans decoder does not observe LibRaw's fast
cancellation flag during unpack, so the hard mid-decode requirement remains
open. On the reviewed GFX fixture,
process peak RSS fell from 2,078,916,608 bytes through rawler to 258,211,840
bytes, while first exact core became usable after about 493.550 ms prepare plus
region work rather than 825.839 ms whole-frame decode/develop.

Continue with LibRaw as the leading replacement candidate, but keep the spike
isolated. Its compressed RAF unpack cancellation, repeated X-Trans half-size
output, and native half-size GFX consistency miss required gates. Production
demosaic/color quality, packaging, and broader evidence also do not yet satisfy
promotion. Do not adopt OpenImageIO/libvips merely to wrap this source: PR #19
already distinguishes proven general tiled-raster behavior from the remaining
format/backend constraints.


### Mosaic-domain binned draft source

Location: `spikes/binned-draft/`

Questions:

- Can each k×k CFA block become one scene-linear RGB pixel (Bayer k = 2/4,
  X-Trans k = 3/6) through the same calibration as the full develop?
- How far is that draft from the full develop box-reduced on the same grid,
  overall and near edges and clipped highlights, and what gate does a draft
  need?
- Is it bit-deterministic, seam-exact, and able to stream from the u16 mosaic
  without a full-resolution f32 buffer?

The answer is a conditional yes. Bayer needs the project-owned bilinear kernel
because plain block averaging misregisters red/blue by half a sample and fringes
edges. X-Trans k = 3/6 grids are centroid-symmetric, so plain averaging passes.
Highlight value promotion is rejected in favour of plain means plus a
per-channel clip mask. Every recommended configuration passes its proposed
draft gate on the reviewed fixtures. All variants are bit-identical across
repeats, threads, processes and regions. On the GFX fixture, peak RSS falls from
2.01 GB with a full develop to the 257 MB decode floor at k = 4, and post-decode
work falls from about 640 ms to 21–154 ms. Feed the #22 pyramid's coarse levels
from binning; keep the full develop for zoom above one half.

### Interactive edit demo

Location: `spikes/edit-demo/`

This is a hand-testing harness, not a new viability question. It wires the
binned-draft source and the zoom-edit level pyramid into one non-blocking Slint
window, so the progressive-display and current-only editing contracts can be
felt interactively. A scripted `--self-test` asserts the same stage-counter
predictions as zoom-edit through the real window. On the GFX fixture, the
first (binned) frame is on screen in about 0.5 s and exposure ticks are
final-pass-only at every level. The default regional mode develops 1:2/1:1
tiles and the exact proxy per region straight from the retained `u16` mosaic,
using rawler's own PPG (Bayer) and `raw-loader`'s X-Trans interpolation. It is
bit-identical with the whole-frame develop on every reviewed fixture, tile and
seam. It never allocates more than the mosaic at once, and cuts the GFX
window peak RSS from 2.28 GiB (`--whole-frame`) to about 0.73 GiB. Cold tiles
cost 1.3–1.7× more. The remaining RSS is decode, the GPU tile cache and the
UI.

Promoted: the regional develop and the binned levels are rewritten as the
durable `raw-loader` `MosaicSource` contract (`develop_region`, `bin`), with
fixture tests for exactness, seams, draft gates and allocation bounds. The
edit demo itself stays a disposable harness.

## Shared vertical slice

Before the viability decision, the tracks should meet in one thin workflow:

1. Open a folder containing real JPEG and representative RAW fixtures.
2. Index metadata and generate thumbnails away from the UI thread.
3. Browse at least 1,000 archive records through a virtualized grid.
4. Open an image in a zoomable viewport.
5. Adjust exposure and white balance nondestructively.
6. Show progressive previews while rejecting stale render results.
7. Persist metadata and edit parameters in SQLite and restore them on restart.
8. Display and export through an explicit color-managed path.

## Promotion into durable code

Spike code is disposable by default. Promote a component into `crates/` only
when all of the following are true:

- the component has a narrow responsibility and documented inputs and outputs;
- important invariants and error behavior are explicit;
- the dependency and provenance records are current;
- deterministic behavior has reference tests;
- performance-sensitive behavior has a repeatable benchmark;
- unsafe or native integration is isolated and documented;
- downstream code can depend on the interface without depending on spike UI;
- the promotion PR explains what was retained, rewritten, and intentionally
  discarded.

Likely early promotion candidates are image and color-domain types, edit
revision identifiers, scheduling contracts, fixture discovery, and CPU
reference transformations. Whole spike applications should not be promoted.

The first durable promotion follows this rule: it rewrites narrow domain,
RAW-adapter, scheduling, wgpu-rendering, and Slint-import contracts under
`crates/`, while every spike package remains standalone. The reviewed PEF moved
to `fixtures/raw/` as shared evidence. The detailed retained, rewritten, and
discarded inventory is in
[the RAW exposure vertical slice](raw-exposure-vertical-slice.md).

A focused follow-up replaces the spike-compatible bounded checksum behavior
with an explicit finite, unbounded developed-RGB contract and retained RGBA32F
GPU source. This intentionally updates the durable PEF/RAF references rather
than preserving obsolete spike checksums through reclamping; the disposable
spikes remain unchanged historical evidence.

The regional RAW promotion follows the same rule. It **retains** the #36
contract (region plus a declared per-CFA demosaic margin clipped to the
interpolation rectangle, rawler PPG per region, bit-exact against the
whole-frame develop) and the #33 binning recommendations (phase-planned grid,
bilinear-registered Bayer kernel, X-Trans per-colour means, per-channel clip
mask, draft gates). It **rewrites** both as `raw-loader`'s `MosaicSource`
with typed regions, factor and region validation, per-alignment-class tap
tables, and fixture tests that replace the spikes' `--compare` and gate
harnesses. It **discards** the spike UI, LRU caches, streamed proxy,
measurement plumbing, plain-mean and highlight-promotion Bayer variants, and
the spike-only global allocator, which survives only as a test.

The initial viability phase now records a conditional-go checkpoint through the
isolated browse-to-edit slice. The next focused experiment is a
resolution-pyramid/tiled viewport before full-resolution editing is claimed;
representative private-corpus evidence remains part of
the archive follow-through, alongside visible cross-platform interaction
review. Bounded off-UI-thread incremental indexing with generation-tagged
cancellation/replacement safety is now implemented and exercised through the
real Slint browser. Broad RAW-backend comparison waits for those workloads and budgets
unless the current backend first fails a concrete capability, quality,
performance, or distribution requirement. See
[Viability checkpoint and next milestones](viability-checkpoint.md).

## Decision gate

Continue into a real build when the evidence supports all of these statements:

- the desktop UI stack is responsive and maintainable;
- indexing, thumbnail generation, and preview rendering remain off the UI
  thread;
- the viewport remains interactive during processing;
- stale previews cannot replace newer edits;
- RAW dependencies and fixture provenance are acceptable;
- color-domain transitions can be explained and tested;
- CPU and GPU results can be compared within useful tolerances;
- no known platform limitation requires replacing a foundational choice.

If a statement remains uncertain at the end of the time box, document the
specific experiment needed to resolve it. Do not continue by default.

Current evidence supports a conditional go through the isolated browse-to-edit
slice, not a claim that the complete gate has passed. Bounded off-thread
thumbnail/development delivery, generated large-grid behavior, culling/exposure
persistence, exact developed replacement, and bounded off-thread incremental
indexing with generation-tagged cancellation/replacement safety are now
covered. The milestone
must still establish visible cross-platform
interaction review and representative private-corpus performance before broader
product implementation.
