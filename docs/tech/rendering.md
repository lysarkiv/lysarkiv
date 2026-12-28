## Derived images and live rendering

Thumbnail, quick-preview, live-develop, and export artifacts have different
responsibilities:

- thumbnails are small display-referred cache entries for grid browsing;
- quick previews provide immediate single-image display from an embedded or
  cached image;
- live-develop sources are transient, versioned scene-linear data used for
  current edits and zoom;
- exports freshly evaluate the original and current parameters at final
  resolution and quality.

Original files and nondestructive edit parameters remain authoritative. Every
derived artifact must identify its source fingerprint, edit revision,
dimensions or resolution level, color/pipeline version, and encoding version.
Cache storage and archive records belong behind a project-owned boundary so
encoded files, SQLite BLOBs, or packed stores can be compared without changing
application policy.

The current whole-image RGB-f32 and retained RGBA32F implementation proves one
correct rendering path. It is not the final full-resolution memory strategy.
Fit views should use a suitable resolution level; 100% views should request
full-resolution visible tiles with operation-specific neighbor margins; export
should evaluate the complete image. Preview and export share edit parameters
and stage definitions but can use distinct resolution and quality policies.

The disposable tiled Develop spike now validates that downstream model in
isolation. View centers remain in level-0 source coordinates; level selection
matches physical screen density; stable spatial tiles carry checked half-open
core/expanded rectangles and an explicit level-pixel neighbor radius; fixed
workers, queues, result channels, and byte-bounded CPU/GPU LRUs prioritize
visible tiles and reject non-exact frame/view generations. Small RGBA32F tile
textures compose into immutable viewport-sized Slint images, so level-0 100%
view does not require a full-resolution GPU texture. A lazy generated 100.7 MP
source proves the navigation/display memory bound.

Interactive presentation is layered after a complete backing exists. Incomplete
generations remain offscreen; each newly complete submitted generation may
advance the transformed exact viewport during sustained input, even when a newer
desired view is pending. Zero missing visible tiles with no newer desired input
marks final settle. This avoids checkerboard/map-load arrival without mutating a
texture Slint may still sample.

Input response uses a retained viewport-sized full-image backing preview beneath
the last exact tiled viewport. Click, slider, mouse-drag, and trackpad input
transform both immediately around the interaction anchor: retained exact pixels
remain sharp, while the backing covers only newly exposed regions. The current
exact generation refines asynchronously and advances the exact layer when complete. The
backing is display-only, never a full-resolution texture, processing source, or
authoritative cache artifact. This layered two-rate contract is the intended
product direction: frame-rate interaction from retained display surfaces, then
exact screen-density tiles.

Exact refinement is input-coalesced and GPU-asynchronous: rapid click, slider,
mouse-drag, and trackpad events update the proxy immediately, while tile
generations are submitted at a controlled cadence and CPU results are admitted
one GPU-sized upload batch at a time. Every tile samples from one global
source-to-screen equation; tile bounds only clip ownership, avoiding
fractional-zoom edge distortion. One viewport composition may be in flight; a
nonblocking device poll dispatches completion before another submission, keeping
driver work bounded without stalling interaction.

That spike deliberately does not promote a durable tile architecture.
At the time, `raw-loader` supplied only a complete `WorkingLinearRgb`: rawler 0.7.2 has
no RAF/PEF reduced-resolution or region decode parameter, materializes the whole
mosaic, and clones/scales/demosaics whole-frame data. Private 51 and 24 MP RAF
cases drove whole-process peak RSS to approximately 2.09 and 1.02 GB despite
bounded post-preparation tile caches. A later RAW capability must discover
levels without full development, return deterministic scene-linear requested
regions plus stage-specific margins/exact cores, cancel during decode/demosaic,
and document concurrent memory proportional to regions/workers. Do not infer
scalable RAW memory from the validated tiled GPU delivery boundary.

The follow-up isolated `raw-region` experiment (since removed) established a
plausible upstream replacement shape. LibRaw 0.22.2 discovers full/half output
sizes without unpack, retains one complete format mosaic, and applies `cropbox`
before its processing image and demosaic. Project-owned checked regions, CFA
alignment/halos, exact core trimming, f32 as-shot calibration, source/pipeline/
frame identity, cancellation, and memory ownership sit outside the native
boundary. On the same reviewed 51 MP GFX fixture, whole-process peak RSS fell
from 2,078,916,608 bytes through rawler's whole-frame path to 258,211,840 bytes
through the region harness; a 1024-square core followed 636.109 ms prepare in
12.909 ms, and repeated pan-like cores took about 1 ms. Preparation includes
before/after source-byte hashing to reject path changes across LibRaw's opens.

This is a **continue**, not promotion or immediate backend replacement.
Full-resolution cores are bit-deterministic and seam-exact and retain negative/
greater-than-one scene-linear values. LibRaw's native half-size path is not
viable as-is: repeated X-Trans requests differ by up to 0.127783, while GFX
misses the proposed cross-level p99 consistency bound (0.109510 versus 0.05).
Both reviewed compressed RAF decoders also ignore the fast cancellation flag
during unpack. Production demosaic/color quality, reduced-level policy,
system-library packaging, and broader platform/camera evidence remain open. The
result does not justify a demand-driven raster engine: format unpack is still
whole-mosaic, while PR #19 already proved the general downstream tiled-raster
model.

The durable answer to the regional-development requirement is now pure Rust
on the existing decode. `raw-loader`'s `MosaicSource` retains the decoded
`u16` mosaic and the as-shot calibration and serves:

- `develop_region(rect)`: any developed-frame rectangle from the rectangle
  plus a declared demosaic margin (Bayer 8 samples; X-Trans 24 for the
  process 3 residual demosaic, 6 for the nearest-shell interpolation of
  processes 1 and 2), bit-identical with the same crop of the whole-frame
  develop. Bayer runs rawler's own PPG per region; X-Trans runs the project's
  own demosaic per region.
- `bin(k)`: deterministic binned levels for fit and overview zoom (Bayer
  k = 2/4 with a bilinear-registered kernel, X-Trans k = 3/6) with a
  per-channel clip mask, inside the #33 draft gates.

Neither path allocates a whole-frame RGB buffer; the mosaic is the memory
floor. Decode itself is still whole-mosaic and not cancellable, which remains
the open #21 risk. LibRaw cropbox regions are deferred to a later backend
comparison. See the
[decision record](../viability-checkpoint.md#zoom-level-editing-and-regional-raw-decision-record)
and `crates/raw-loader/README.md`.
