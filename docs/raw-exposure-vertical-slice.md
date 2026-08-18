# Durable RAW Exposure Vertical Slice

## Scope

The first durable application slice opens one Pentax PEF, develops it with the
camera's as-shot white balance away from the UI thread, and presents interactive
exposure changes in a native Slint viewport. It deliberately excludes catalog
storage, file picking, thumbnails, export, crop/rotation, broad controls,
production caching, and visual polish.

Run the reviewed fixture:

```sh
cargo run --release --locked -p photo-workflow-desktop -- \
  fixtures/raw/pentax-k10d-iso100.pef
```

The path is optional for developer convenience; without it the executable uses
that same fixture. User-supplied input is currently restricted to `.pef`.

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
| Development | Host wall-clock around as-shot rawler development and construction of the bounded RGB-f32 working image |
| RGBA16F pack | Host wall-clock for the one-time project-owned RGB-f32 to RGBA16F staging allocation and conversion |
| CPU-to-GPU source upload through device completion | Host wall-clock for source texture creation, `Queue::write_texture`, submission, validation scopes, and `Device::poll` completion |
| Viewport through device completion | Host wall-clock for uniform upload, immutable output texture creation, command encoding/submission, validation scopes, and `Device::poll` completion |
| Request-to-accepted | Host wall-clock from successful latest-mailbox submission until exact UI admission and successful Slint texture import |

The panel also reports the named worker's current stage, source and viewport
dimensions, source format and estimated source bytes, the device's maximum 2D
texture edge, current image/revision/sequence/exposure, latest frame latency,
and deterministic submitted/coalesced/worker-rejected/UI-rejected/accepted
counters. `coalesced` increments only when a successful submission replaces
pending work in the latest-request mailbox. Worker rejection counts requests
superseded before or after rendering; UI rejection counts completed frames that
fail exact-current admission.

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
| `image-domain` | Image/revision/sequence identity, dimensions, exposure parameters, bounded scene-linear pixels, frame requests, admission | RAW, wgpu, Slint |
| `raw-loader` | PEF-only `rawler` adapter, project metadata, as-shot development | wgpu, Slint |
| `viewport-renderer` | One scene-linear source upload, exposure/display shader, immutable output textures | RAW, Slint |
| `preview-service` | Worker lifecycle, latest-request coalescing, explicit events and failures | Slint |
| `slint-render-bridge` | Slint wgpu 29 setup, shared device/queue extraction, texture import | RAW and edit policy |
| `photo-workflow-desktop` | CLI, Slint callbacks, revision creation, resize sequencing, admission, status/error UI | Decoder internals |

The Slint source is split by responsibility:

- `theme.slint` owns palette and metric tokens;
- `primitives.slint` owns shared header and status surfaces;
- `viewport.slint` owns the image and loading/error overlay;
- `adjustments.slint` owns the exposure control;
- `diagnostics.slint` owns the feature-gated development diagnostics panel and
  show/hide control;
- `app-window.slint` composes the root window.

## Threading and revision behavior

Slint creates the window and exposes its exact wgpu 29 device and queue during
renderer setup. The desktop app clones those handles into one preview worker.
PEF reading, decode, demosaic, crop, as-shot white balance, calibration, source
packing/upload, and viewport rendering all happen on that worker.

Each real exposure change advances `EditRevision` exactly once. Initial display,
exposure edits, and viewport resizes also advance a checked `Sequence`; resize
does not change the edit revision. The request mailbox retains only the newest
queued request. Coalescing is an optimization, not the correctness boundary:
the UI-side admission gate imports only the exact current
`ImageId`/`EditRevision`/`Sequence`.

Each completed request owns a fresh output texture. A rejected stale result is
dropped and therefore cannot mutate a texture that Slint is already sampling.
This intentionally favors correctness over output-texture pooling.

## Copies and ownership

1. `raw-loader` creates one CPU `Vec<[f32; 3]>` bounded scene-linear image.
2. `viewport-renderer` converts it once to CPU RGBA16F staging memory.
3. `Queue::write_texture` performs one CPU-to-GPU upload into a retained
   `Rgba16Float` source texture; the CPU image and staging allocation are then
   released.
4. Each request uploads one 32-byte uniform and runs one render pass. The shader
   fits the source, applies `2^EV`, applies the standard linear-to-sRGB transfer,
   and writes a fresh `Rgba8Unorm` output texture.
5. `slint::Image::try_from` wraps the accepted texture handle. It does not move
   image pixels through CPU memory.
6. Slint samples that texture while composing its own window surface.

After the one-time RGB-f32-to-RGBA16F source conversion and upload, the
per-edit visible path has no GPU-to-CPU readback, image upload, CPU pixel
conversion, or explicit GPU texture-to-texture copy. Test-only GPU agreement
uses a `COPY_SRC` output and explicit readback; production output textures omit
that usage.

## Spike disposition

Retained and rewritten:

- typed dimensions, bounded scene-linear pixels, exposure validation, and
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
not depend on a disposable package. The RAW spike still consumes the shared
fixture and remains independently runnable.

## Deterministic evidence

- The PEF remains exactly 9,561,139 bytes with SHA-256
  `e35ae4154a468be3154f5f462e884ba5941f010d3e8f23d347fbec14809f44d3`.
- Repeated as-shot development retains the spike reference checksum
  `141176fb1d91cffc`.
- Domain tests pin bounds, checked identifiers, and stale admission.
- Scheduler tests pin latest-request coalescing, non-monotonic rejection, and
  shutdown.
- A real-fixture worker test reaches a current GPU frame off-thread.
- A test-only headless readback compares the production shader path against the
  CPU exposure/transfer reference with at most one byte of RGB error and exact
  alpha.

## Known limitations

- One Pentax K10D PEF and one compile-time decoder backend do not establish broad
  RAW compatibility or production development quality.
- Rawler's bounded working result clips values outside `0..1`; highlight
  headroom and an unbounded scene-linear pipeline remain future work.
- As-shot white balance is fixed. There is no DCP, monitor profile discovery,
  ICC display transform, HDR, lens correction, export, or trusted-application
  visual comparison.
- The one-time full-resolution RGBA16F upload has substantial transient CPU and
  GPU memory cost.
- Every accepted request allocates an output texture. A future pool must retain
  immutable ownership until Slint releases each imported frame.
- Slint 1.17.1 uses an unstable wgpu 29 API. Device/surface loss, scale-factor
  and monitor changes, non-Metal backends, and visible automated UI validation
  remain open.
- Diagnostics timings are single latest host wall-clock samples, not
  distributions, GPU timestamps, CPU utilization, or a benchmark harness.
- Slint distribution terms and rawler LGPL obligations remain unresolved. This
  source-level slice is not approval to distribute binaries.
