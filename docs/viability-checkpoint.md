# Viability Checkpoint and Next Milestones

This checkpoint predates the Lysarkiv name and the removal of `pwl` (#503).

## Decision

As of 2026-08-19, the initial technical viability work supports a
**conditional go**. Rust, Slint, wgpu, and narrow project-owned processing
boundaries can support the proposed application. No current evidence requires
replacing the stack.

The repository is now a browse-to-edit technical demonstrator, not yet a usable
photo workflow. The principal unanswered risk has moved from joining archive
selection to RAW-to-GPU development toward representative large-source
performance, scalable full-resolution editing, and understandable
cross-platform product interaction. Off-UI-thread incremental indexing with
generation-tagged cancellation/replacement safety is now implemented and
exercised end to end through the real Slint browser (`--browse WORK_ROOT
SOURCE_ROOT`, `--native-check`); see the browse-to-edit milestone status below.

Since 2026-11-11, zoom-level editing has a validated design (level pyramid,
stage keys, final pass) and a durable whole-frame-free RAW source: binned
coarse levels and regional develop from the retained mosaic, bit-identical
with the whole-frame develop. The remaining scalable-RAW risks are
whole-mosaic, non-cancellable decode and GPU stage-cache memory. See the
[decision record](#zoom-level-editing-and-regional-raw-decision-record).

## Evidence status

| Track | Accepted evidence | Remaining condition |
|---|---|---|
| Slint UI | Visual direction, responsive panels, explicit Library/Develop modes identified by stable asset id, mode-specific shortcuts, hover/selection/focus state, simulated edits, an automated native-check synthetic pointer-click regression check for tile selection, and a standalone fixed-row `ListView` implementation at generated 1,000-record scale with deterministic model bounds and a runtime delegate counter | Headless live-delegate assertion, broader UI automation coverage, visible cross-platform review, sustained scroll/frame-time evidence, and photographer feedback |
| CPU pipeline | Typed stages, deterministic reference operations, progressive quality, cancellation, and stale-result rejection | Cache policy and durable progressive rendering integration |
| RAW and color | Reviewed PEF plus Bayer/X-Trans RAF development, typed color boundaries, and a prototype ICC/JPEG comparison | Broad camera support, trusted visual comparison, production demosaic/color quality, monitor profiles, export, and shipping-license review |
| GPU viewport | CPU/GPU agreement, explicit tolerance, identity preservation, and measured Metal behavior | Vulkan, DX12, GLES, device-loss, and broader hardware evidence |
| Slint/wgpu integration | Project-owned textures display through Slint without CPU pixel readback | Unstable wgpu-major coupling, surface/device recovery, dependency breadth, and distribution choice |
| Durable RAW slice | Off-thread decode/development, finite unbounded working RGB, retained GPU source, exposure edits, exact-current admission, diagnostics, and reuse from the archive adapter | Standalone durable app remains single-file; no full-resolution tiling, broad controls, or export. `raw-loader` now also offers regional develop and binned levels from the retained mosaic, not yet used by the app |
| Browse-to-edit adapter | One authoritative migrated archive/cache, virtualized grid, bounded thumbnail/development scheduling, cached-first display, exact developed replacement, persistent culling/exposure, explicit offline/synthetic gating, and a bounded background incremental indexing service with generation-tagged cancellation/replacement safety and visible progress reachable from the real Slint browser | Isolated spike adapter; no filesystem watcher, filtering breadth, cache repair/eviction, or reviewed (non-automated) cross-platform interaction |
| Durable archive and indexing | One SQLite archive (`catalog-sqlite`) unifying the #38 develop component with the spike-proven library schema (roots, scans, file identity, availability, index state, capture metadata, preview-cache index, M2 culling fields and SQL filters); backed-up, forward-only, per-component migrations that keep #38 photo ids and edits; `library-index` background indexing with generation-tagged cancellation, visible-first priorities, and oriented embedded-preview thumbnails (first thumbnail ~0.1 s, warm 1,002-file reopen 10 ms; see [library-and-catalog](library-and-catalog.md#library-indexing)). `apps/desktop` shows it (#48): Open Folder…/recent/CLI folder, a virtualised recycled-slot grid with off-thread thumbnail decode and a bounded image LRU, keyboard navigation, and Library ↔ Develop round trips by `PhotoId` through the Develop view's own open path. Headless end-to-end checks and a scroll-while-indexing bench: first thumbnail drawn after 0.10–0.14 s cold and 0.03–0.04 s warm on 1,002 files; p95 frame 6.8 ms while wheel-scrolling with the software renderer ([The Library view](library-and-catalog.md#the-library-view)) | No move detection, path remapping, integrity/repair tooling, or cache eviction |
| Tiled full-resolution Develop | Physical-pixel Fit/100%/zoom/pan geometry, screen-density level choice, stable neighbor-aware tiles, bounded visible-first replacement scheduling, exact frame+view admission, byte-bounded CPU/GPU tile caches, immutable viewport composition from small RGBA32F textures, deterministic lazy 100.7 MP evidence, interactive Slint delivery, and two private different-camera RAF observations | Isolated spike; rawler still decodes the whole mosaic before tiles (development is now regional through `raw-loader` `MosaicSource`, not yet wired in), private evidence is single-host only, and no disk tile store, neighborhood edit, export, or cross-platform evidence exists |
| Zoom-level editing and regional RAW source | Level pyramid with stage keys and a final pass (#34), binned coarse levels (#33), an interactive non-blocking demo (#35), and regional develop from the retained `u16` mosaic, bit-identical with the whole-frame develop at 0.74 vs 2.28 GiB GFX window peak RSS (#36); region develop and binned levels are now durable in `raw-loader` with fixture tests | Not yet wired into `apps/desktop`; GPU stage planes are still RGBA32F; decode is still whole-mosaic and non-cancellable; see the decision record below |
| Fast stepping in Develop (#52) | `DevelopPool` keeps the open photo's view plus its two nearest neighbours (mosaic, draft and Fit tiles) under a 640 MiB mosaic budget; the visible photo's non-cancellable decode always goes first, prefetch runs one job at a time, and a held arrow key delays decodes until a photo is dwelt on. Oriented embedded-preview stand-ins (or the grid thumbnail) show at the step. Prefetched draft in 6–35 ms, settled in 6–87 ms; a held key through ten private RAFs peaks at 712 MiB RSS (`step_bench`, [Stepping between photos](tech/stepping-between-photos.md#stepping-between-photos-52)) | The first photo's cold embedded-preview decode (0.1–0.2 s on GFX) is covered only by the 512 px grid thumbnail; in-app timings need a by-hand trace run |
| Side-by-side compare (#57) | The compare candidate is the `DevelopPool` companion: a second visible view with its own develop source and pane texture; its decode may run beside the open photo's, and prefetch (the next candidates) waits for both drafts. `ViewState::follow` syncs zoom and pan (pixel for pixel at 100 %); swap exchanges the views without decoding. Two GFX views plus a prefetched third peak at 0.92 GiB RSS and 205 MiB of GPU planes; a synced 100 % drag has no frame over 16 ms except 1–3 of 120 on X-Trans while a prefetch decode overlaps; a prefetched candidate draws in 0–8 ms (`compare_bench`, [Comparing two photos](tech/comparing-two-photos-side-by-side.md#comparing-two-photos-side-by-side-57-106)) | The two cold decodes are not cancellable and run in parallel (0.8–1.1 s for two GFX); in-app frame pacing with two panes needs a by-hand check |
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

The archive should store cache identity and metadata without requiring preview
bytes to live in the archive database. Begin behind a `PreviewStore`-style
boundary with a sharded encoded-file cache and SQLite records. Compare SQLite
BLOBs or packed cache files later if evidence shows that filesystem scale,
transactions, or eviction require a different implementation.

## Browse-to-edit milestone status

The focused browse-to-edit slice now covers:

1. Open and index one folder through the existing self-check, or start a
   bounded background incremental scan of a live source folder directly from
   the browser UI (`--browse WORK_ROOT SOURCE_ROOT`), publishing usable rows
   in small committed batches while the scan continues off the UI thread.
2. Persist a minimal migrated SQLite archive with stable asset identity, source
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

The spike should use generated archive scale plus a separately reviewed or local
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
viewport adapter were implemented in the
`catalog-preview` experiment (since removed). On one 2026-08-19 optimized macOS run over the three
reviewed RAW fixtures, the check populated 1,003 archive/preview records and
completed an unchanged restart scan in 20 ms with zero source hashing or image
decode. Archive reopen to usable took 1.859 ms and cached selected JPEG delivery
took 2.213 ms. These are local wall-clock observations, not product budgets or
broad throughput claims.

On a final focused release self-check, archive reopen to usable took 1.621 ms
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
confirmed `available = 0` in the archive rather than deleted. These are small
local functional observations confirming the incremental/cancellation/
warm-cache contracts hold end to end through the real UI, not a large-corpus
performance claim.

## Scalable full-resolution editing spike status

The isolated `tiled-develop` experiment (since removed) established:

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
rather than full image dimensions. The exact contracts and evidence were in
the spike's README, which was removed with its code.

## Region-capable RAW development spike status

The focused `raw-region` experiment (since removed) tested only LibRaw 0.22.2 at the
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

Superseded for the region question on 2026-11-11: the pure-Rust regional
develop below meets the region memory and exactness need on the existing
rawler decode, so LibRaw is deferred to a later backend comparison (camera
coverage, production quality, cancellable decode). See the decision record.

## Zoom-level editing and regional RAW decision record

Recorded 2026-11-11 from PRs #33 (binned draft), #34 (editing across zoom
levels), #35 (interactive edit demo) and #36 (regional develop), and the
durable `raw-loader` promotion that follows them. Measurements are single-host
Apple M2/Metal observations on the three reviewed fixtures, not product
budgets.

| # | Decision | Evidence | Status |
|---|---|---|---|
| 1 | Edit across zoom levels with a pre-edit level pyramid (fit proxy, 1:2, 1:1 tiles), the stage-key chain `Source → Linear → Spatial` with fixed per-level halos, and a non-keyed final per-pixel pass (exposure, later look/display edits). Compose only current stage outputs; the immediate fallback is the finest already-current level, else the pinned proxy | #34: exposure ticks are final-pass-only at every level (1.6–3.2 ms), zoom-out after an edit re-develops nothing, WB invalidates only linear/spatial stages (about 11 ms for 15 visible tiles). #35: the same predictions hold through a real non-blocking Slint window under `--self-test` | **Adopted** and durable in the desktop Develop view (#51): `develop-pyramid` stage keys, `preview-service::develop` and the `viewport-renderer` final pass; exposure ticks measure about 3.1 ms median at Fit, 1:2 and 100 % on the GFX fixture |
| 2 | Fit and coarse levels come from mosaic-domain binning: Bayer k = 2/4 with the bilinear-registered kernel, X-Trans k = 3/6 per-colour means, plus a per-channel clip mask. No highlight promotion | #33: deterministic, seam-exact, inside the draft gates on every fixture (GFX k = 2 pooled/display/chroma p99 0.0187/7.9/0.0302 against 0.025/10/0.04); GFX peak RSS 2.01 GB → 257 MB at k = 4. #35: the first (binned) GFX frame is on screen in about 0.4–0.5 s | **Adopted**; durable as `raw-loader` `MosaicSource::bin` |
| 3 | 1:2 and 1:1 tiles (and the exact fit proxy) are developed per region from the retained `u16` mosaic: rawler's own PPG per region for Bayer (8-sample margin) and the project nearest-shell X-Trans interpolation per region (6-sample margin), with the whole-frame calibration | #36: bit-identical with the whole-frame develop for every tile, seam and proxy on GFX 50R, X-Pro2 and K10D (max/mean/p99 difference 0). GFX window peak RSS 2.28 GiB → about 0.74 GiB (headless 2201 → 451 MiB; X-Pro2 723 → 337; K10D 548 → 306); largest allocation = the mosaic. Cold tiles cost 1.3–1.7× more (Bayer 3.1 ms, X-Trans 7.9 ms per 1:1 tile) | **Adopted**; durable as `raw-loader` `MosaicSource::develop_region` with fixture tests at 0 differing values. Wired into `apps/desktop` by #51 (1:2 tiles box-reduced from 1:1 regions). Process 3 (#60) replaces nearest-shell with the project residual X-Trans demosaic per region (24-sample margin, still 0 differing values; about 20 ms per 544² X-Pro2 tile against 6 ms) |
| 4 | Every spatial operator resamples its kernel to the level (level response), not just its pixel radius, and each level carries a halo at least the largest kernel radius | #34: scaling the radius alone is insufficient; level-resampled unsharp-mask kernels keep fit within p99 ≤ 2 codes of a reduced 1:1 render | **Adopted** as a rule for every spatial operator; process 6's sharpening and chroma noise reduction (#55) are the first, with variance-matched Gaussian taps per level and a 12-pixel reach inside the 16-pixel tile halo. Measured on fixture regions against a 4×4 scene-linear reduction of the 1:1-filtered region (`render_core.rs`): p99 3–4 codes on the K10D and X-Pro2 (an unfiltered level: 3–16) and 8 on the GFX 50R (unfiltered 9). The p99 ≤ 2 target is not reached by sharpening thin dark lines on a bright ground: at 1:1 they cannot darken below black while their flanks brighten, so the reduced 1:1 gains mean brightness that no level kernel sees; chroma noise reduction is matched |
| 5 | Store GPU stage planes as RGBA16F, fuse or drop the identity linear plane, and evict before allocation | #35/#36: on Apple unified memory the 512 MiB RGBA32F stage cache is now the largest RSS item (RSS 346 → 668 MiB as GPU bytes go 97 → 683 MiB). f16 or fused stages should roughly halve it. f16 precision against the f32 reference, especially above 1.0 before exposure, is unmeasured | **Adopted** in #51: every plane and tile is RGBA16F behind byte-bounded CPU/GPU LRUs (GPU 256 MiB by default); K10D 100 % frames match the f32 `develop_region` reference within 1 display code. GFX fixture peak RSS about 0.55 GB at 2560x1600 |
| 6 | RAW decode stays whole-mosaic and non-cancellable for now | rawler 0.7.2 decodes the whole compressed GFX RAF (about 0.3 s, 199 MiB RSS after decode for a 109 MiB mosaic) before any region exists, and cannot be interrupted; LibRaw (the `raw-region` experiment) also ignores cancellation in compressed RAF unpack. The mosaic is the memory floor of every path | **Continue (open risk)**: region-capable or strip decode and mid-decode cancellation remain #21 work; stale results are rejected by admission after decode |
| 7 | Click-to-zoom is the main zoom gesture: a click toggles Fit ↔ 100 % anchored on the clicked pixel; dragging pans and never zooms (small movement threshold); Z, buttons and wheel zoom stay secondary | Hand-testing the #35 demo (#22 comment, 2026-11-11). The demo itself does not implement it | **Adopted** and implemented in #51 (4 logical px click slop), with a headless Slint test of click, drag, wheel, buttons and keys |

Consequences:

- The whole-frame `RawDeveloper::develop_as_shot` remains the reference
  oracle (and the browse-to-edit adapter and `render-cli` path). The
  desktop Develop view now uses `MosaicSource` (binned levels for
  fit/overview, `develop_region` for 1:2 and 1:1) with the #34 stage keys
  and RGBA16F planes (#51); see the
  [technical direction](tech/durable-develop-view.md#durable-develop-view-51).
- Any rawler update must keep `crates/raw-loader/tests/region.rs` at 0
  differing values; the regional path depends on PPG's reach and border
  handling.
- LibRaw is deferred, not rejected: revisit it for camera coverage,
  production demosaic/color quality, or cancellable decode.
- White balance (#59) landed as a *source* calibration rather than the
  linear stage the #34 spike modelled, because custom multipliers must apply
  before highlight reconstruction and the camera matrix. Its drag stays
  final-pass cheap anyway: while it settles, resident planes are drawn with a
  per-draw 3×3 correction (WB tick 3–6 ms at Fit, 1:2 and 100 % on the three
  fixtures, the same as the exposure tick), and tiles re-develop after
  150 ms; see the
  [technical direction](tech/white-balance.md#white-balance-59).
- The tone and colour controls (#56: contrast, highlights, shadows, whites,
  blacks, vibrance, saturation) confirm the final-pass split: they are
  per-pixel functions in the final pass, so a drag of all seven re-develops
  nothing and its tick stays within about 1.3 ms of the exposure tick at
  every level. Highlights and shadows are global tone-range masks for v0.1;
  a local (spatial) mask is the proposed follow-up; see the
  [technical direction](tech/tone-and-colour-controls.md#tone-and-colour-controls-56).

## Implementation comparison policy

Do not run a broad backend contest before the archive/preview workload and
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
