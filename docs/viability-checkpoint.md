# Viability Checkpoint and Next Milestones

## Decision

As of 2026-08-19, the initial technical viability work supports a
**conditional go**. Rust, Slint, wgpu, and narrow project-owned processing
boundaries can support the proposed application. No current evidence requires
replacing the stack.

The repository is now a strong single-image technical demonstrator, not yet a
usable photo workflow. The principal unanswered risk has moved from RAW-to-GPU
feasibility to fast catalog browsing, thumbnail delivery, persistent culling,
and understandable product interaction.

## Evidence status

| Track | Accepted evidence | Remaining condition |
|---|---|---|
| Slint UI | Visual direction, responsive panels, modes, shortcuts, selection, simulated edits, and a standalone fixed-row `ListView` implementation at generated 1,000-record scale with deterministic model bounds and a runtime delegate counter | Headless live-delegate assertion, UI automation, visible cross-platform review, sustained scroll/frame-time evidence, and photographer feedback |
| CPU pipeline | Typed stages, deterministic reference operations, progressive quality, cancellation, and stale-result rejection | Cache policy and durable progressive rendering integration |
| RAW and color | Reviewed PEF plus Bayer/X-Trans RAF development, typed color boundaries, and a prototype ICC/JPEG comparison | Broad camera support, trusted visual comparison, production demosaic/color quality, monitor profiles, export, and shipping-license review |
| GPU viewport | CPU/GPU agreement, explicit tolerance, identity preservation, and measured Metal behavior | Vulkan, DX12, GLES, device-loss, and broader hardware evidence |
| Slint/wgpu integration | Project-owned textures display through Slint without CPU pixel readback | Unstable wgpu-major coupling, surface/device recovery, dependency breadth, and distribution choice |
| Durable RAW slice | Off-thread decode/development, finite unbounded working RGB, retained GPU source, exposure edits, exact-current admission, and diagnostics | Single-file only; no catalog, thumbnails, persistence, full-resolution tiling, broad controls, or export |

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

## Next milestone: catalog and preview-cache viability

Build one focused browse-to-edit slice using the current RAW backend:

1. Open and incrementally index one folder away from the UI thread.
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
   the current developed viewport result.
8. Open the selected reviewed RAW through the existing durable exposure path and
   persist its edit parameters.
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

The standalone storage/extraction/browser increment is now implemented in
`spikes/catalog-preview/`. On one 2026-08-19 optimized macOS run over the three
reviewed RAW fixtures, it extracted 640x428, 1920x1280, and 4000x3000 embedded
previews in 132 ms total, populated 1,003 catalog/preview records, queried all
1,003 records in 0.705 ms, and completed an unchanged restart scan in 15 ms with zero
source hashing or image decode. These are local wall-clock observations, not
product budgets or broad throughput claims. The package now adds a fixed-worker,
bounded visible-first thumbnail service, a bounded catalog writer, genuine
four-tile-row Slint `ListView` virtualization, runtime delegate instrumentation,
and exact-identity typed selected-image handoff. The selected cache image is only
the immediate quick display: durable viewport integration, off-UI-thread
incremental indexing, ordinary metadata normalization, visible cross-platform
performance, and exact developed-result replacement remain in the milestone.

On a release self-check in the same 2026-08-19 macOS environment, catalog reopen
to 1,003 usable records took 1.277 ms, the first selected/visible worker delivery
took 1.794 ms, and the background culling write/reopen round trip took 1.255 ms.
The 251-row model reported a deterministic 28-tile viewport/overscan bound; the
exercised queue peaked at its 32-request limit and the decoded cache at 8 of 16
entries while 1,005 submissions produced 2 coalesces and 970 low-priority
evictions. The bounded result channel dropped zero events. Exact handoff
admission accepted the current request and rejected one stale request. The
headless check validates project model/scheduler bounds; the interactive UI
separately exposes actual `ListView` row-delegate creation. These are
single-host wall-clock and deterministic-bound observations, not frame-time,
corpus, or product-budget claims.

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
