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

## Following milestone: scalable full-resolution editing

Before promising 100% zoom, detailed sharpening/noise controls, or several
simultaneously warm images, test a resolution-pyramid and tiled viewport:

- choose the resolution level that matches current screen density;
- request visible tiles first and cancel obsolete pan/zoom work;
- retain neighbor margins required by demosaic and neighborhood operations;
- expose full-resolution pixels at 100% without one oversized GPU texture;
- share edit parameters and stage contracts across preview and export;
- measure first-visible-tile latency, pan/zoom response, peak CPU/GPU memory,
  cache invalidation, and repeated-image switching.

The current whole-image RGB-f32 plus RGBA32F path is correctness evidence, not
the long-term memory model.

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
