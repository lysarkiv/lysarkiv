# Durable RAW Exposure Vertical Slice

## Scope

The first durable application slice opens one supported PEF or RAF, develops it
with the camera's as-shot white balance away from the UI thread, and presents
interactive exposure changes in a native Slint viewport. Reviewed examples
cover a Pentax K10D PEF, Fujifilm X-Pro2 X-Trans RAF, and Fujifilm GFX 50R Bayer
RAF. Develop settings and their undo history persist per photo in a narrow
SQLite edit archive (see [Library and archive](library-and-catalog.md#durable-develop-state-and-history)).
The slice deliberately excludes library/archive browsing, file picking,
thumbnails, export, crop/rotation, broad controls, production caching, and
visual polish.

Run the reviewed fixture:

```sh
cargo run --release --locked -p photo-workflow-desktop -- \
  fixtures/raw/pentax-k10d-iso100.pef
```

The path is optional for developer convenience; without it the executable uses
that same fixture. User-supplied input is currently restricted to `.pef` and
`.raf`, matched case-insensitively.

Run either reviewed Fujifilm example through the same durable desktop path:

```sh
cargo run --release --locked -p photo-workflow-desktop -- \
  fixtures/raw/fujifilm-x-pro2-iso500-compressed.raf
cargo run --release --locked -p photo-workflow-desktop -- \
  fixtures/raw/fujifilm-gfx-50r-iso100-compressed.raf
```

Edits are saved to the platform data directory by default (on macOS
`~/Library/Application Support/Photo Workflow Lab/catalog.sqlite3`). Use a
throwaway archive to experiment:

```sh
cargo run --release --locked -p photo-workflow-desktop -- \
  --catalog /tmp/photo-workflow-try.sqlite3 fixtures/raw/pentax-k10d-iso100.pef
```

Drag the exposure slider (dragging is relative, so pressing never jumps the
value) and release: that is one undo step. Double-click the slider or its label
to reset it (one step). Arrow keys nudge the focused slider by its registry
step; a held key is one step. Undo/redo with Cmd-Z / Shift-Cmd-Z (Ctrl on other
platforms), the Edit menu, or the panel buttons. Quit and relaunch with the same
archive: the settings and the undo/redo history are restored.

Print the accepted CLI shape without launching the UI:

```sh
cargo run --release --locked -p photo-workflow-desktop -- --help
```

## Development diagnostics overlay

The diagnostics overlay is an explicit Cargo feature so normal builds do not
perform recurring metric collection or show diagnostics UI:

```sh
cargo run --release --locked -p photo-workflow-desktop \
  --features diagnostics-overlay -- fixtures/raw/pentax-k10d-iso100.pef
```

The `Diagnostics` header button shows or hides the panel. The feature is
intended for optimized builds because debug compilation materially changes the
RAW and rendering timings being inspected.

Metric definitions:

| Metric | Exact boundary |
|---|---|
| RAW decode | Host wall-clock around `RawDecoder::decode`, including file read and rawler decode |
| Development | Host wall-clock around rawler scaling/demosaic or project X-Trans interpolation, project-owned unclipped as-shot white balance/calibration, and construction of the finite, unbounded RGB-f32 working image |
| RGBA32F pack | Host wall-clock for the one-time project-owned RGB-f32 to RGBA32F staging allocation, including deterministic centered-nearest source fitting when either developed edge exceeds the device limit |
| CPU-to-GPU source upload through device completion | Host wall-clock for source texture creation, `Queue::write_texture`, submission, validation scopes, and `Device::poll` completion |
| Viewport through device completion | Host wall-clock for uniform upload, immutable output texture creation, command encoding/submission, validation scopes, and `Device::poll` completion |
| Request-to-accepted | Host wall-clock from successful latest-mailbox submission until exact UI admission and successful Slint texture import |

The panel also reports the named worker's current stage, actual uploaded source
and viewport dimensions, source format and estimated source bytes, the device's
maximum 2D texture edge, current image/revision/sequence/exposure, latest frame
latency, and deterministic submitted/coalesced/worker-rejected/UI-rejected/
accepted counters. `coalesced` increments only when a successful submission
replaces pending work in the latest-request mailbox. Worker rejection counts
requests superseded before or after rendering; UI rejection counts completed
frames that fail exact-current admission.

These are host measurements. There are no GPU timestamp queries, so upload and
viewport values include host work, scheduling, queue progress, and the wait for
device completion; they are not claimed as GPU execution time. The feature adds
no image readback, telemetry, persistent logs, CPU pixel conversion, or invented
CPU-utilization percentages. Use Instruments on macOS or `perf` on Linux for
true utilization and scheduling evidence.

Slint's built-in repaint overlay answers a different question and can be used
at the same time:

```sh
SLINT_DEBUG_PERFORMANCE=refresh_lazy,overlay \
  cargo run --release --locked -p photo-workflow-desktop \
  --features diagnostics-overlay -- fixtures/raw/pentax-k10d-iso100.pef
```

The Slint overlay describes UI refresh behavior; the project overlay describes
the RAW worker, retained source upload, viewport request lifecycle, and
admission. Neither overlay reads viewport pixels back to the CPU.

## Durable boundaries

| Package | Responsibility | Must not depend on |
|---|---|---|
| `image-domain` | Image/revision/sequence identity, dimensions, process version and exposure parameters, finite unbounded scene-linear pixels, shared per-selection `FrameSession`, frame requests, admission | RAW, wgpu, Slint |
| `develop-settings` | Versioned settings document and migration, declarative control registry, process-version policy, render key, snapshot undo history, `EditDocument` | SQLite, RAW, wgpu, Slint |
| `catalog-sqlite` | Per-photo identity, develop state, bounded persisted history, component schema version, one-time spike exposure import | RAW, wgpu, Slint |
| `raw-loader` | PEF/RAF `rawler` adapter, project metadata, guarded crop geometry, as-shot whole-frame development; later also regional develop and binned levels from the retained mosaic (`MosaicSource`) | wgpu, Slint |
| `viewport-renderer` | Device-limit source fit during RGBA32F packing, validated non-filterable scene-linear source upload, exposure/display shader and CPU reference matched exhaustively on process version, immutable output textures | RAW, Slint |
| `preview-service` | Worker lifecycle, latest-request coalescing, explicit events and failures | Slint |
| `slint-render-bridge` | Slint wgpu 30 setup, shared device/queue extraction, texture import | RAW and edit policy |
| `photo-workflow-desktop` | CLI, Slint callbacks, edit controller (preview/commit/reset/undo/redo and saving), revision creation, resize sequencing, admission, status/error UI | Decoder internals |

The Slint source is split by responsibility:

- `theme.slint` owns palette and metric tokens;
- `primitives.slint` owns shared header and status surfaces;
- `viewport.slint` owns the image and loading/unavailable overlay;
- `adjustments.slint` owns the registry-driven develop panel and its
  `DevelopSlider` (live `changed`, one `released` per interaction, double-click
  `reset`);
- `diagnostics.slint` owns the feature-gated development diagnostics panel and
  show/hide control;
- `app-window.slint` composes the root window and the Edit menu (Undo/Redo).

## Threading and revision behavior

Slint creates the window and exposes its exact wgpu 30 device and queue during
renderer setup. The desktop app clones those handles into one preview worker.
RAW reading, decode, demosaic/interpolation, crop, project-owned unclipped
as-shot white balance/calibration, source packing/upload, and viewport rendering
all happen on that worker. The Fujifilm
fixtures use rawler metadata whose default crop is not contained by its active
area. `raw-loader` routes 6x6 X-Trans through deterministic project-owned
nearest-shell interpolation and omits the invalid redundant default crop
instead of allowing rawler 0.7.2's Bayer-only development route to produce
unstable pixels and then panic during crop adaptation.

Each real exposure change advances `EditRevision` exactly once. Initial display,
exposure edits, and viewport resizes also advance a checked `Sequence`; resize
does not change the edit revision. The request mailbox retains only the newest
queued request and the worker-to-UI event queue is bounded to eight events.
Coalescing is an optimization, not the correctness boundary:
the UI-side admission gate imports only the exact current
`ImageId`/`EditRevision`/`Sequence`.

`FrameSession` is the promoted request-state boundary used by both the durable
single-file app and the archive adapter. Persisted edits initialize a new
selection without inventing an edit revision; real changes (live slider
previews, resets, undo, redo, or a process change) advance revision once,
including changes made while source development is still loading. Committing a
release does not change the rendered settings and so issues no new request.

Each completed request owns a fresh output texture. A rejected stale result is
dropped and therefore cannot mutate a texture that Slint is already sampling.
This intentionally favors correctness over output-texture pooling.

## Copies and ownership

1. `raw-loader` creates one CPU `Vec<[f32; 3]>` finite, unbounded developed scene-linear image.
2. `viewport-renderer` expands it once to CPU RGBA32F staging memory. If an
   edge exceeds `max_texture_dimension_2d`, packing selects deterministic
   centered-nearest samples into the largest aspect-preserving size within the
   limit; it does not allocate another RGB-f32 image.
3. `Queue::write_texture` performs one CPU-to-GPU upload into a retained
   `Rgba32Float` source texture after an explicit required-usage validation
   probe; unsupported devices fail rather than falling back to lossy storage.
   The CPU image and staging allocation are then released.
4. Each request uploads one 32-byte uniform and runs one render pass. The shader
   fits the source, applies `2^EV` to unbounded scene-linear values, maps
   negatives to black and clips values above one only in the standard
   linear-to-sRGB transfer, and writes a fresh `Rgba8Unorm` output texture.
5. `slint::Image::try_from` wraps the accepted texture handle. It does not move
   image pixels through CPU memory.
6. Slint samples that texture while composing its own window surface.

After the one-time RGB-f32-to-RGBA32F source fit/expansion and upload, the
per-edit visible path has no GPU-to-CPU readback, image upload, CPU pixel
conversion, or explicit GPU texture-to-texture copy. Test-only GPU agreement
uses a `COPY_SRC` output and explicit readback; production output textures omit
that usage.

## Spike disposition

Retained and rewritten:

- typed dimensions, finite unbounded scene-linear pixels, exposure validation, and
  image/edit identity from the image and RAW spikes;
- exact-current admission, with checked sequence identity added for resize and
  other same-revision requests;
- the narrow `rawler` boundary and explicit decoder/development errors;
- the project-owned exposure/reference equation and fit geometry;
- Slint's proven shared-device texture import path.

Intentionally discarded:

- every whole spike package and binary;
- JPEG scheduling types, progressive quality tiers, contrast, export, LCMS
  output, generated pattern rendering, timing harnesses, and demo automation;
- the integration spike's asynchronously unsafe retained output target.

The reviewed PEF and RawDB record moved to `fixtures/raw/` so durable tests do
not depend on a disposable package. Two separately reviewed RAF examples and
their exact RawDB records now extend that durable corpus. The RAW spike remains
PEF-only, consumes the shared Pentax fixture, and remains independently
runnable.

## Deterministic evidence

- The PEF remains exactly 9,561,139 bytes with SHA-256
  `e35ae4154a468be3154f5f462e884ba5941f010d3e8f23d347fbec14809f44d3`.
- The X-Pro2 RAF is exactly 26,801,696 bytes with SHA-256
  `9502fddca2d32341999e52c9aa7f5f47b32a03468b26b8fe54880c72a496cf5a`;
  it decodes as Fujifilm X-Pro2, 6048x4038, 16-bit, one-component X-Trans CFA.
- The GFX 50R RAF is exactly 52,148,704 bytes with SHA-256
  `35109fc20a849026c43c47674902431ef5a2d54b09b616995263dc75df17912f`;
  it decodes as Fujifilm GFX 50R, 9216x6210, 16-bit, one-component Bayer CFA.
- As-shot development produces exact `(dimensions, checksum, RGB minima, RGB
  maxima)` references: Pentax `(3872x2592, 51853970aa73694f,
  [-0.053466164, 0.000095111114, -0.008226205],
  [1.2172791, 1.0317949, 1.1882386])`; X-Pro2
  `(5920x4038, 701933d5a11a694e,
  [-0.07537613, -0.056249212, -0.4116848],
  [0.55193895, 1.5221708, 0.54942954])`; and GFX 50R
  `(8256x6192, 1628223c04136801,
  [-0.24397561, -0.07089579, -0.114919856],
  [2.0662582, 1.1503779, 2.3831391])`. Tests additionally pin exact f32 range
  bits and repeatability, and assert that every reviewed fixture retains at
  least one channel maximum above one.
- Domain tests pin bounds, checked identifiers, and stale admission.
- Edit-model tests pin the settings JSON, tolerant decoding, the legacy
  exposure migration, registry round-trip/clamp/format for every id, drag = one
  step, reset = one step, exact undo/redo, redo-branch truncation, bounded
  history, history surviving an archive reopen, and the one-time spike import.
- A headless desktop test drives the real `AppWindow` with synthetic pointer
  and key events: drag, click, double-click reset, Ctrl-Z / Shift-Ctrl-Z through
  the Edit menu, and arrow-key nudges. Set
  `PHOTO_WORKFLOW_UI_SNAPSHOT=/tmp/panel` to write BMP snapshots of each stage.
- Scheduler tests pin latest-request coalescing, non-monotonic rejection, and
  shutdown.
- A real-fixture worker test reaches a current GPU frame off-thread.
- The worker test runs the PEF and both RAFs through development, device-limit
  source fitting/upload, and exact-current immutable GPU frame production.
- A test-only headless readback proves that a `4.0` scene-linear channel remains
  recoverable at `-3 EV`, then compares the production shader path against the
  CPU exposure/transfer reference with at most one byte of RGB error and exact
  alpha.

## Known limitations

- Three reviewed files across Pentax/Fujifilm, Bayer/X-Trans, and PEF/RAF do
  not establish broad RAW compatibility or production development quality.
- The rawler 0.7.2 default-crop containment mismatch is guarded locally rather
  than patched upstream; dependency updates must revalidate this behavior and
  all exact development references.
- X-Trans used simple nearest-shell interpolation over the decoded 6x6 CFA,
  not a production-quality reconstruction algorithm or visual-quality claim.
  Process 3 (#60) replaces it with the project residual-interpolation
  demosaic; see `crates/raw-loader/README.md`.
- The retained range is the full finite output of the implemented development
  stages, not untouched sensor mosaic data. Decode, scaling, interpolation or
  demosaic, as-shot white balance, and calibration can still lose or transform
  sensor information before `WorkingLinearRgb`.
- As-shot white balance is fixed. There is no DCP, monitor profile discovery,
  ICC display transform, HDR, lens correction, export, or trusted-application
  visual comparison.
- RGBA32F costs 16 bytes per retained GPU source pixel and per staging pixel.
  The transient CPU RGB-f32 development buffer costs 12 bytes per pixel before
  allocator overhead and coexists with decoder/development allocations.
  Oversized sources are reduced with centered-nearest sampling solely to
  satisfy the active device limit; that lowers retained/staging cost but not
  transient full-resolution development cost. A production-quality resampler
  and user-visible resolution policy remain future work.
- Every accepted request allocates an output texture. A future pool must retain
  immutable ownership until Slint releases each imported frame.
- Slint 1.19.1 uses an unstable wgpu 30 API. Device/surface loss, scale-factor
  and monitor changes, non-Metal backends, and visible automated UI validation
  remain open. The develop panel's drag/reset/undo behavior is checked
  headlessly through Slint's software renderer (`ui_check`), which does not
  exercise the wgpu viewport or a native menu bar.
- Diagnostics timings are single latest host wall-clock samples, not
  distributions, GPU timestamps, CPU utilization, or a benchmark harness.
- Slint distribution terms and rawler LGPL obligations remain unresolved. This
  source-level slice is not approval to distribute binaries.
