### Durable Develop view (#51)

The desktop Develop view now runs that design end to end, rewritten from the
`spikes/edit-demo`, `spikes/zoom-edit` and `spikes/tiled-develop` evidence
into durable crates (production code does not depend on `spikes/`):

- `develop-pyramid` (pure logic, no GPU or RAW dependencies) owns the view
  geometry in level-0 developed coordinates, including the EXIF orientation
  affine; the click-versus-drag gesture; level choice; tile grids with
  sampling margins; stage keys; and byte-bounded LRU planning. A view
  draws from a binned draft plane (Bayer k = 2/4, X-Trans k = 3/6: the
  finest binned level within a pixel and texture-size budget), then the
  1:2 or 1:1 level whose density matches the screen. 1:2 and 1:1 are regional `develop_region`
  tiles (1:2 is box-reduced from 1:1 regions); no level ever holds a
  whole-frame RGB image.
- `viewport-renderer`'s `TiledCompositor` keeps every plane and tile as an
  RGBA16F texture. Layers are drawn coarse to fine with one global
  screen-to-source affine, so tiles meet without seams at fractional zoom.
  Lower layers are skipped once the target level covers the viewport. A
  final GPU pass applies the edit (exposure, then the tone and colour
  controls of #56), the process's base tone curve
  (process 4, #55) and the linear-to-sRGB display conversion into a fresh
  immutable texture per frame. The curve is per pixel with no neighbourhood,
  so it is final-pass-only and costs the same at every zoom level.
- `preview-service::develop` runs the decode and binning on one open
  thread and regional develops on tile workers, nearest-visible first.
  Stage keys are source, linear, spatial and final. An exposure change
  reruns only the final GPU pass (the final key also carries the tone
  curve, so a V3 ↔ V4 difference is final-pass-only in the keys too; the
  V5 vignetting gain is part of the source, so V4 ↔ V5 is a source change); a white balance change
  is a source change too (see "White balance while dragging" below); a linear-stage change re-encodes
  resident tiles once and is cached. Process 6's spatial stage runs once per
  drawn plane or tile into a new cached plane (`TiledCompositor::apply_spatial`),
  keyed by its linear key (with the white balance the plane was developed
  under) and look, so exposure ticks never rerun it; with
  a non-identity stage each source keeps two planes resident, and the
  visible-tile budget is shared accordingly. Results for a superseded view or
  source are dropped. A frame is presented only when its edit identity is
  still exact-current in the #38 `FrameSession` (stale identities are
  rejected), and quality is reported as draft (moving, or visible
  target tiles still pending) or settled. CPU and GPU caches are
  byte-bounded LRUs (GPU 256 MiB by default). If the visible tiles of
  the matching level would not fit the GPU budget left after the draft
  plane (a very large viewport just above 1:2), the view settles on the
  next coarser level instead of thrashing.
- Eviction protects the binned planes, the visible tiles and only those
  stage outputs that the current edits draw from them; the outputs of
  earlier edits (for example spatial planes under an earlier white
  balance) go first. A refused insert leaves the entry it would have
  replaced in place, and a refused tile is requested once more. Until #115,
  stale outputs of visible tiles stayed protected, so after a few white
  balance changes the budget filled. A redeveloped tile was then refused
  and never asked for again, and the view reported settled with tiles
  missing. Refused spatial outputs were also filtered again on every frame.
- The GPU cache ranks what it protects. The tiles only a film's margin
  reads (and their stage outputs) rank below the visible tiles, so a
  visible tile pushes them out instead of being refused. The margin counts
  against the visible-tile budget too: when it does not fit at the view's
  level it is read from a coarser level, or from the plane under the
  tiles, and the visible tiles keep their level. The overscan prefetch
  around the view is cut to what fits beside them, so it does not evict
  itself and get asked for again forever. If a visible tile is refused all
  the same, the next compose of that view plans just below the bytes of
  the refused plan's visible tiles: one level coarser per compose, however
  many tiles were refused, so the view settles on the finest level that
  fits and only uses the plane when no tiled level does. A refusal only
  counts for the view its plan was made for (a tile refused just after a
  pan belongs to the view before it), and new edits plan afresh. Before this, at 1:1 in a wide 2x window on a 50 MP
  photo with a film look, the margin was 74 tiles beside 28 visible ones
  (about 526 MB of planes in a 256 MiB cache). A visible tile could then be
  refused twice, was never asked for again, and the badge stayed on Draft
  with nothing queued.
- A zoom glide asks for its landing tiles at the start, while the tiles it
  starts from are still drawn and protected, so in a full cache the landing
  tiles can be refused twice. When it lands, those refusals are forgotten
  and the tiles asked for once more. Before this, gliding from 1:1 back to
  a Fit made of 1:2 tiles (a wide crop of a 50 MP photo) could stay on
  Draft with some tiles missing and nothing queued.
- A source is one file under one process version. The view opens the
  photo with its stored process (`MosaicSource::for_process`: V1
  unclipped, V2 reconstructed highlights, V3 also the residual X-Trans
  demosaic, V4 the same develop as V3 plus the base tone curve, V5 also
  the embedded lens-vignetting gain, V6 the same source plus the spatial
  stage, V7 V6's source with the lens profile in framing, V8 also the
  as-shot dynamic range baseline, V9 V8's source with the second Presence
  model in the spatial stage, V12 also the lateral chromatic aberration
  correction of #167, V13 also the hue-preserving highlight reconstruction
  of #213, V14 also a LinearRaw DNG's ProfileGainTableMap of #284), and an edit that changes the process (for example undoing a
  process update) re-opens the photo under a new source id, so no tile
  developed under another process is reused.
- `apps/desktop` drives it from the Slint rendering notifier on the shared
  wgpu device. Click toggles Fit and 100 % anchored on the clicked pixel,
  drag pans and never zooms, and a two-finger trackpad drag or a mouse
  wheel pans too (#119), clamped to the image like a drag, with Shift
  turning a plain wheel sideways; there is no modifier+scroll zoom. Pinch
  zooms around the pointer, and Z / F / Cmd-0 / Cmd-1 / Cmd-2 and the Fit /
  1:2 / 100% buttons cover the same actions. Linked Compare panes follow
  every pan and zoom. The diagnostics overlay shows level, reruns, pending tiles, GPU
  bytes and RSS. Left and Right step between photos (see below).

Animated zoom (#71): click-to-zoom, Z, F, Cmd-0/1/2 and the zoom bar glide
to where they used to jump, over `Metrics.zoom-ease` (200 ms, in
`ui/theme.slint`), easing out (cubic). Pinch, scroll and drags stay direct.
`develop_pyramid::ViewEase` interpolates the zoom geometrically and moves
the centre so that the point the jump keeps fixed stays fixed all the way:
the clicked pixel stays under the pointer, the viewport centre for keys and
buttons. Its first and last views are exactly the jump's ends, so the view
it lands on is the one the jump showed (the ui_check
`animated_zooms_land_exactly_where_the_jumps_do` compares them). While it
glides, `DevelopView` (`apply_preset_over`, `toggle_at_over`) composes at
draft quality from what is resident: it plans the landing view once,
settled, and requests its tiles at the start, so no tile of a level it
passes through is developed; each frame draws the Fit plane and only those
resident tiles whose stage outputs are already cached or that belong to
the landing view (staged once, as they arrive). No histogram is counted
until it lands, and the frame that lands is the settled frame. A new click,
key or preset turns it round from wherever it has got to (Z, Z returns);
a drag, pinch or scroll takes over from there; a resize, a new frame mode
or the crop tool's fit bounds land it at once. Linked Compare panes glide
together: the follower eases to the leader's landing view with the same
start and length (`DevelopView::follow_over`). With macOS Reduce Motion
(`NSWorkspace.accessibilityDisplayShouldReduceMotion`, read per gesture)
zooms jump as before, and so does the crop tool's fit ease. The zoom bar
shows where a zoom is heading. `ui.inspect` reports `motion
{zoom_ease_ms, reduced}`; the control demo checks that a round trip with
both ends resident runs no source, linear or spatial stage and that every
composition fits in a 60 Hz frame.

White balance while dragging (#59): a white balance change re-develops
tiles, about 11 ms per 1:1 tile, which is too slow per drag tick. So for
`SETTLE_DELAY` (150 ms) after the last change the view requests nothing and
draws every resident plane with a per-draw 3×3 correction in the tile pass:
the diagonal ratio of the new to the plane's multipliers, conjugated by the
camera matrix (`CameraWhiteBalance::correction`). That is exact for every
pixel except reconstructed highlights (the reconstruction depends on the
multipliers) and is reported as draft quality. From process 6 the corrected
plane is the spatial stage's output, so the correction follows the
sharpening and chroma averaging instead of preceding them; the chroma
bilateral's range weights and the sharpening act on luminance, which the
correction barely moves, so this draft differs from the settled frame by
well under a display code on average (`develop_view.rs`). Once the change has settled,
the stale planes and visible tiles are re-developed nearest-visible first and
replace the corrected ones as they arrive; a stale arrival never replaces a
current one. Measured on the reviewed fixtures (2560x1600, release, M2), the
white balance tick is the same as the exposure tick, and settling includes
the 150 ms delay:

| Fixture | Level at Fit / 1:2 / 100 % | WB tick median (max) | Settled after release |
|---|---|---|---|
| GFX 50R | binned k=4 / 1:2 / 1:1 | 3.1 (3.2) / 4.8 (6.7) / 4.8 (5.3) ms | 0.24 / 0.66 / 0.38 s |
| X-Pro2 | 1:2 / 1:2 / 1:1 | 6.2 (8.3) / 4.4 (4.7) / 4.7 (5.7) ms | 1.7 / 1.7 / 1.0 s |
| K10D | 1:1 / 1:1 / 1:1 | 6.3 (7.5) / 6.2 (6.3) / 4.7 (4.8) ms | 0.42 / 0.43 / 0.33 s |

X-Pro2 settles slowest because the residual X-Trans demosaic dominates a
regional develop. `develop_bench` prints these lines after the exposure ticks.

The first 1:2 zoom on the X-Pro2 (#109) cost about 1.45 s: at Fit the 1:2
view covers nearly the whole frame, so it develops all 24 MP through the
residual demosaic. That demosaic now does the same arithmetic in the same
order with far less memory traffic (`raw_loader::xtrans`): box sums stream
through row ring buffers, each worker reuses its scratch across tiles,
each pass computes only the pixels later passes read, and the site counts
are `u8` planes. Its output is bit-identical (the golden developed
checksums and the region-versus-whole-frame tests are unchanged). In
interleaved `develop_bench` runs at load about 27 (X-Pro2, 1280x800, where
Fit is binned k=3), the first 1:2 settles in 0.48–0.62 s against 1.0–1.3 s
before and the first 100 % in 0.16–0.18 s against 0.28–0.46 s; regions
develop about 1.9× faster and the whole frame about 1.5×. Developing 1:2
from a cheaper half-size interpolation or warming it while idle would go
further, but the first changes 1:2 pixels and the second costs CPU and
cache budget on every open, so neither is done. The zoom glide (#71) shows
the resident levels meanwhile.

Tone controls while dragging (#56): every tone and colour control is in the
final pass, so a drag re-runs only that pass at every level, with no source,
linear or tile work (`develop_bench` prints the source and linear rerun
counts during the drag: both +0). Measured on a busier machine than the
table above (2560x1600, release, M2, process 5), with all seven controls moving every
tick against the exposure tick measured in the same run:

| Fixture | Exposure tick median, Fit / 1:2 / 100 % | Tone tick median (max) |
|---|---|---|
| GFX 50R | 5.1 / 6.5 / 6.2 ms | 6.4 (7.7) / 7.2 (26.3) / 7.4 (12.7) ms |
| X-Pro2 | 8.4 / 5.4 / 6.7 ms | 8.8 (15.7) / 6.5 (13.6) / 6.6 (10.1) ms |
| K10D | 8.1 / 8.4 / 6.2 ms | 8.9 (14.0) / 8.8 (15.3) / 6.9 (9.1) ms |

There is no separate settle: the frame after the last tick is final.

On the reviewed GFX 50R fixture at a 2560x1600 viewport (release build,
loaded M2 with 16 GB), the binned draft is visible after about 0.56 s (decode
about 0.41 s). The exposure tick (edit to composed frame to GPU idle) has a
median of about 3.1 ms at Fit, 1:2 and 100 %. Peak RSS is about 0.55 GB and
the peak memory footprint is about 0.83 GB. Use
`cargo run --release --locked -p preview-service --example develop_bench --
fixtures/raw/fujifilm-gfx-50r-iso100-compressed.raf 2560x1600` to repeat the
measurement (wrap the built example in `/usr/bin/time -l` for peak RSS).
