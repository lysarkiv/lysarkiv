# Viability Checkpoint and Next Milestones

## Decision

As of 2026-08-19, the initial technical viability work supports a
**conditional go**. Rust, Slint, wgpu, and narrow project-owned processing
boundaries can support the proposed application. No current evidence requires
replacing the stack.

The repository is now a browse-to-edit technical demonstrator, not yet a usable
photo workflow. The principal unanswered risk has moved from joining catalog
selection to RAW-to-GPU development toward representative large-source
performance, scalable full-resolution editing, and understandable
cross-platform product interaction. Off-UI-thread incremental indexing with
generation-tagged cancellation/replacement safety is now implemented and
exercised end to end through the real Slint browser (`--browse WORK_ROOT
SOURCE_ROOT`, `--native-check`); see the browse-to-edit milestone status below.

## Evidence status

| Track | Accepted evidence | Remaining condition |
|---|---|---|
| Slint UI | Visual direction, responsive panels, explicit Library/Develop modes identified by stable asset id, mode-specific shortcuts, hover/selection/focus state, simulated edits, an automated native-check synthetic pointer-click regression check for tile selection, and a standalone fixed-row `ListView` implementation at generated 1,000-record scale with deterministic model bounds and a runtime delegate counter | Headless live-delegate assertion, broader UI automation coverage, visible cross-platform review, sustained scroll/frame-time evidence, and photographer feedback |
| CPU pipeline | Typed stages, deterministic reference operations, progressive quality, cancellation, and stale-result rejection | Cache policy and durable progressive rendering integration |
| RAW and color | Reviewed PEF plus Bayer/X-Trans RAF development, typed color boundaries, and a prototype ICC/JPEG comparison | Broad camera support, trusted visual comparison, production demosaic/color quality, monitor profiles, export, and shipping-license review |
| GPU viewport | CPU/GPU agreement, explicit tolerance, identity preservation, and measured Metal behavior | Vulkan, DX12, GLES, device-loss, and broader hardware evidence |
| Slint/wgpu integration | Project-owned textures display through Slint without CPU pixel readback | Unstable wgpu-major coupling, surface/device recovery, dependency breadth, and distribution choice |
| Durable RAW slice | Off-thread decode/development, finite unbounded working RGB, retained GPU source, exposure edits, exact-current admission, diagnostics, and reuse from the catalog adapter | Standalone durable app remains single-file; no full-resolution tiling, broad controls, or export |
| Browse-to-edit adapter | One authoritative migrated catalog/cache, virtualized grid, bounded thumbnail/development scheduling, cached-first display, exact developed replacement, persistent culling/exposure, explicit offline/synthetic gating, and a bounded background incremental indexing service with generation-tagged cancellation/replacement safety and visible progress reachable from the real Slint browser | Isolated spike adapter; no filesystem watcher, filtering breadth, cache repair/eviction, or reviewed (non-automated) cross-platform interaction |
| Tiled full-resolution Develop | Physical-pixel Fit/100%/zoom/pan geometry, screen-density level choice, stable neighbor-aware tiles, bounded visible-first replacement scheduling, exact frame+view admission, byte-bounded CPU/GPU tile caches, immutable viewport composition from small RGBA32F textures, deterministic lazy 100.7 MP evidence, interactive Slint delivery, and two private different-camera RAF observations | Isolated spike; rawler still requires whole-frame mosaic decode/development and complete RGB-f32 retention before tiles, private evidence is single-host only, and no region-capable RAW backend, disk tile store, neighborhood edit, export, or cross-platform evidence exists |
| Region-capable RAW development | LibRaw 0.22.2 metadata/full-half discovery without unpack, one retained format mosaic plus bounded cropbox development, checked CFA/demosaic margins, exact scene-linear cores, bit-exact seams, cancellation/admission, and an 87.6% same-fixture GFX peak-RSS reduction versus rawler | Isolated native spike; full-resolution regions pass, but compressed RAF unpack cancellation, repeated X-Trans half-size output, GFX half-size consistency, production quality, packaging, broader cameras, and cross-platform evidence remain open |

Disposable spike packages remain historical evidence. Their validated contracts
may be rewritten behind durable boundaries, but the packages themselves are not
the application architecture.

## Rendering artifact boundaries

The product needs distinct derived artifacts rather than one generic preview:

| Artifact | Purpose | Lifetime and source |
|---|---|---|
| Thumbnail | Fast grid browsing | Small display-referred cache entry, preferably sourced from an embedded RAW preview when available |
| Quick preview | Immediate single-image display | Larger display-referred embedded or cached image, replaceable by current development |
| Live develop source | Responsive editing and zoom | Transient, versioned scene-linear data retained at the resolution or tiles required by the current view |
| Export | Final output | Fresh full-resolution evaluation of the original plus current edit parameters |

Originals and edit parameters are authoritative. Thumbnails, quick previews,
developed intermediates, GPU resources, and encoded previews are replaceable,
versioned derivatives.

The catalog should store cache identity and metadata without requiring preview
bytes to live in the catalog database. Begin behind a `PreviewStore`-style
boundary with a sharded encoded-file cache and SQLite records. Compare SQLite
BLOBs or packed cache files later if evidence shows that filesystem scale,
transactions, or eviction require a different implementation.

## Browse-to-edit milestone status

The focused browse-to-edit slice now covers:

1. Open and index one folder through the existing self-check, or start a
   bounded background incremental scan of a live source folder directly from
   the browser UI (`--browse WORK_ROOT SOURCE_ROOT`), publishing usable rows
   in small committed batches while the scan continues off the UI thread.
2. Persist a minimal migrated SQLite catalog with stable asset identity, source
   location, core metadata, rating/flag, availability, and cache records.
3. Extract metadata and embedded RAW thumbnails/previews without full RAW
   development when the source supports them.
4. Generate versioned thumbnails and quick previews asynchronously, prioritizing
   visible records and the selected image.
5. Present at least 1,000 records through a genuinely virtualized Slint grid.
6. Support keyboard selection, pick/reject, star rating, basic filtering, and
   restart persistence without rereading originals.
7. Show an embedded or cached quick preview immediately, then replace it with
   only the exact current developed viewport result.
8. Open the selected reviewed RAW through the existing durable exposure path and
   persist its validated edit parameter in transactional schema version 4.
9. Keep cached browsing useful when an original is offline or missing.

Measure at least:

- launch-to-usable and time-to-first-visible-thumbnail;
- cold extraction/generation throughput and warm cache-hit latency;
- visible-grid scrolling and selection response;
- metadata query and filter latency;
- selected-image quick-preview and developed-preview latency;
- decode, development, packing, upload, render, and request-to-accepted time;
- peak memory, queue depth, cancellation/coalescing, and stale-result rejection;
- restart behavior and interrupted-index recovery.

The spike should use generated catalog scale plus a separately reviewed or local
representative image corpus. Include the available approximately 8k x 8k,
16-bit TIFF medium-format film scans from a Nikon Coolscan 9000 as private local
evidence. These files exercise large high-bit-depth raster decode, thumbnail
generation, cache behavior, memory, and viewport delivery without involving RAW
demosaic. They therefore help distinguish RAW-backend cost from general image
pipeline cost.

Also include representative approximately 100-megapixel Fujifilm RAW files as
private or separately reviewed evidence. Where available, cover compressed and
uncompressed variants and record the camera, CFA, dimensions, bit depth, and
source encoding. These cases stress RAW decode/development, full-resolution
working memory, resolution selection, tile delivery, GPU limits, and export at a
scale materially beyond the committed 26 and 51-megapixel Fujifilm fixtures.

Do not commit private photographs or derived visual output without a separate
provenance and permission decision. Benchmark records may identify dimensions,
bit depth, encoding characteristics, timing, memory, and non-reversible
aggregate results. The milestone must not claim broad RAW or TIFF performance
from the small committed fixture set.

The standalone storage/extraction/browser increment and its isolated durable
viewport adapter are now implemented in
`spikes/catalog-preview/`. On one 2026-08-19 optimized macOS run over the three
reviewed RAW fixtures, the check populated 1,003 catalog/preview records and
completed an unchanged restart scan in 20 ms with zero source hashing or image
decode. Catalog reopen to usable took 1.859 ms and cached selected JPEG delivery
took 2.213 ms. These are local wall-clock observations, not product budgets or
broad throughput claims.

On a final focused release self-check, catalog reopen to usable took 1.621 ms
and cached selected JPEG delivery took 2.240 ms. The Pentax selected RAW
measured 97.088 ms decode, 124.432 ms development, 17.484 ms RGBA32F packing,
51.243 ms source upload through device completion, 5.939 ms viewport rendering
through device completion, and 8.278 ms from selected frame request to exact
admission. The background culling and exposure write/reopen round trips measured
1.511 ms and 1.507 ms respectively.
The 251-row model reported a deterministic 28-tile viewport/overscan bound; the
thumbnail queue peaked at 32 of 32 and decoded cache at 16 of 16 while 1,005
submissions produced two coalesces and 970 low-priority evictions. The bounded
thumbnail result channel dropped zero events; the durable result channel is
bounded at eight. A→B admission rejected stale A and admitted current B, and a
same-image exposure sequence rejected the obsolete frame. The headless check
validates project model/scheduler bounds; the interactive UI separately exposes
actual `ListView` row-delegate creation. These are single-host wall-clock and
deterministic-bound observations, not frame-time, corpus, or product-budget
claims.

The bounded background incremental indexing service was exercised through
`--native-check`, which launches the real Slint `CatalogBrowser` window and
event/timer wiring (no screenshots) against a small live source folder (five
generated raster images plus the reviewed Pentax PEF and one Fujifilm RAF) and
asserts, purely from in-process state, that progress and usable rows were
observed by completion. A cold run over that seven-file folder reported
`discovered=7 processed=7 generated=7 cache_hits=0 committed=7
in_flight_high_water=7 event_queue_high_water=25`; an immediate warm re-run
over the unchanged folder reported `generated=0 cache_hits=7
in_flight_high_water=0`, confirming no re-hash/re-decode. Removing one file,
adding a new one, and touching a third's mtime, then re-running, reported
`generated=2 cache_hits=5 committed=7`, and the removed file's row was
confirmed `available = 0` in the catalog rather than deleted. These are small
local functional observations confirming the incremental/cancellation/
warm-cache contracts hold end to end through the real UI, not a large-corpus
performance claim.

## Scalable full-resolution editing spike status

The isolated `spikes/tiled-develop/` experiment now establishes:

- physical-pixel Fit, 100%, anchored zoom, pan, and letterbox geometry;
- screen-density resolution selection where 100% selects level 0;
- stable image/revision/pipeline/neighbor/spatial cache identity with half-open
  core and expanded source rectangles;
- fixed workers and request/result capacities, visible-center priority,
  lower-priority overscan, replacement cancellation/coalescing, exact frame plus
  view-generation admission, and byte-bounded CPU/GPU LRUs;
- per-tile RGBA32F textures composed into immutable viewport-sized RGBA8 output,
  with no full-resolution GPU source texture;
- complete submitted exact generations advancing over the retained interaction
  layers during sustained input, while incomplete generations remain offscreen;
- layered retained interaction surfaces: the last exact viewport remains sharp
  above a viewport-sized full-image backing preview during anchored
  click/zoom/pan, while newly complete exact generations advance above them;
- mouse-drag and trackpad pan input, frame-cadenced refinement coalescing,
  one-in-flight GPU-asynchronous interactive composition with nonblocking
  completion polling, one-upload-batch admission, and a global sampling equation
  that removes fractional tile-edge distortion;
- a 128 MiB bounded interactive GPU cache sized for an ordinary visible working
  set, while deterministic evidence keeps the 8 MiB stress configuration;
- a lazy generated 12,288 x 8,192 source that allocates no full CPU raster,
  reaches level-0 100% view, matches the GPU/CPU reference exactly, and remains
  within a 64 MiB CPU tile LRU, separately accounted 24 MiB final harness
  payload set, and 8 MiB project-owned GPU tile high-water;
- the same planner/scheduler/renderer through an interactive Slint path.

On the optimized Apple M2 Metal self-check, first/all-visible response samples
were 1.583/1.592 ms for Fit, 1.584/3.113 ms for 100%, a cache hit/1.561 ms for
pan, and 1.586/6.138 ms for replacement zoom. The queue/active/event high-water
marks were 48/2/24; obsolete interaction produced 36 pending and four active
cancellations plus eight UI stale rejections. These are single host-wall-clock
observations, not product budgets.

Two private different-camera RAFs provide the more important negative evidence.
The 8,256 x 6,192 case retained exactly 585.04 MiB of RGB-f32 after an estimated
109.16 MiB decoded mosaic and produced a 694.20 MiB decode+develop lower bound;
whole-process peak RSS was 2,085,322,752 bytes. A 6,000 x 4,000 different-camera
case retained 274.66 MiB, with a 320.72 MiB lower bound and 1,023,868,928-byte
peak RSS. Once prepared, both navigated through bounded tiles in 0-3.050 ms
samples, but that does not offset the whole-frame source cost.

The current whole-image RGB-f32 plus RGBA32F durable path remains correctness
evidence, not the long-term memory model. Tiled navigation/display is viable;
end-to-end scalable RAW is not established. rawler 0.7.2 exposes only an image
index at decode, materializes complete RAF/PEF mosaics, and develops whole-frame
buffers. The next backend experiment must provide metadata/level discovery
without full development, deterministic scene-linear requested regions,
stage-specific neighbor expansion with exact core geometry, mid-decode
cancellation, and concurrent memory bounds that scale with regions/workers
rather than full image dimensions. See the spike README for exact contracts and
evidence.

## Region-capable RAW development spike status

The focused `spikes/raw-region/` experiment tested only LibRaw 0.22.2 at the
replaceable RAW-development layer. RawSpeed was excluded because it supplies
whole-mosaic unpack without demosaic/regions; OpenImageIO was excluded because
its RAW plugin delegates to LibRaw and would mix this question with already
proven general tiled-raster behavior.

LibRaw metadata/full-half sizing requires no unpack. Its cropbox remains
post-unpack, so RAF/PEF decode still retains a source-sized mosaic, but the
processing image, demosaic, bridge copy, and exact scene-linear result scale with
the expanded requested region. All reviewed fixtures produce bit-identical
repeated cores and zero-bit adjacent-versus-bounding seam differences. Active
Bayer/X-Trans demosaic cancellation publishes no result, and PEF unpack observes
LibRaw's fast cancellation flag. Both reviewed compressed RAF decoders ignore
it, so those results can only be rejected as stale after decode completes. Exact
source/pipeline/frame/level/core admission rejects that obsolete result.

On the same reviewed GFX 50R fixture, the current rawler/tiled path measured
262.476 ms decode, 563.363 ms whole-frame development, 585.04 MiB retained RGB,
and 2,078,916,608-byte process peak RSS. LibRaw measured 288.402 ms metadata
discovery, 636.109 ms prepare/unpack, 12.909 ms first 1024-square core,
114,462,720 retained mosaic bytes, 17,973,248 accounted active native bytes,
12,582,912 exact returned-core bytes, and 258,211,840-byte process peak RSS.
Pan-like regions measured about 0.980/1.026 ms median/p95 after preparation.
Discovery and preparation include before/after source-byte hashing to reject a
changed path target before publishing source identity.

The result is **continue with LibRaw as the leading replacement candidate, but
do not replace or promote yet**. Full-resolution region correctness and memory
are viable. Native half-size output is not viable as-is: repeated X-Trans
requests differ by up to 0.127783, and GFX mean/p99 absolute difference from a
linear-light 2x2 level-0 reduction is 0.007416/0.109510, missing the proposed p99
0.05 refinement gate. Mid-unpack cancellation for compressed RAF, production
demosaic/color comparison, reduced-level policy, native packaging, broader
cameras, and cross-platform evidence remain required. Nothing in this result
justifies more viewport polish or adoption of a general raster engine.

## Implementation comparison policy

Do not run a broad backend contest before the catalog/preview workload and
budgets exist. Keep metadata reading, embedded-preview extraction, and RAW
development behind separate project-owned capabilities so one backend does not
unnecessarily own the whole pipeline.

Reuse the milestone harness for a focused comparison when the current backend
misses a requirement in camera support, embedded-preview extraction, latency,
memory, output quality, concurrency, malformed-input handling, cancellation,
licensing, or distribution.

A comparison must cover metadata-only work, embedded previews, full decode and
development, reduced-resolution or region support, batch throughput, peak
memory, trusted visual references, camera coverage, thread safety, failure
isolation, and legal/packaging cost. Final export must remain able to rebuild
from the original with the selected backend and current edit state.

The editing-performance spike should also compare selected alternative
implementations at the layer they could replace:

| Layer | Current direction | Focused comparison |
|---|---|---|
| RAW metadata and embedded previews | rawler behind project adapters | LibRaw and, if justified, a decode-focused backend such as RawSpeed |
| RAW development | rawler scaling/demosaic plus project calibration/interpolation | An established LibRaw-based development path or another documented candidate |
| Large raster and tiled evaluation | Project-owned resolution/tile design | A demand-driven implementation such as libvips or OpenImageIO |
| GPU edits | Project WGSL through wgpu | CPU references first; compare another GPU framework only if wgpu is measured as the constraint |

Use identical sources, edit parameters, output dimensions, quality checks, cache
states, hardware, and concurrency. Compare latency distributions, throughput,
peak memory, output quality, camera/format coverage, cancellation, error
behavior, integration complexity, maintenance, licensing, and packaging.

The shared workload should span ordinary-resolution Bayer and X-Trans RAWs, the
reviewed 51-megapixel Bayer RAW, representative approximately 100-megapixel
Fujifilm RAWs, and the 8k x 8k 16-bit TIFF scans. This range is intended to
separate format/backend behavior from megapixel and general pipeline scaling.

Keep the current design when it meets the interaction budget and alternatives
offer no material quality or memory advantage. Replace only the RAW backend when
decode/development is the failing layer. Adopt or learn from a tiled engine when
large-raster memory and navigation are the failing layer. Reconsider broader
pipeline ownership only when an alternative consistently wins without weakening
correctness, nondestructive source ownership, or replaceable boundaries.

## Deliberately deferred

- multi-library archive transfer and merge;
- broad RAW-format expansion;
- production demosaic, denoise, sharpening, and lens correction;
- local adjustments and masks;
- plugin ABI design;
- broad editing-control polish;
- final color-managed export;
- binary distribution before Slint and rawler obligations are resolved.
