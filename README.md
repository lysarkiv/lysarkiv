# Photo Workflow Lab

> Working concept — not yet an active product commitment.

An independent, open-source application for organizing, reviewing, and nondestructively developing photographs.

The goal is a fast, focused desktop experience for photographers with large JPEG, PNG, and RAW libraries. It should feel polished and responsive on macOS and Linux, with Windows support if practical.

The project is inspired by workflows and ideas found across photography applications such as Adobe Lightroom, Apple Aperture, RawTherapee, darktable, Capture One, and others. It will use an original implementation and visual design.

## Current status

This repository is the shared home for product direction, disposable technical
spikes, and components that have demonstrated enough value to become durable.

The repository now contains a first durable native application slice alongside
the completed disposable spikes. The app opens one supported PEF or RAF,
develops it off the UI thread, preserves finite negative and greater-than-one
scene-linear working values in a retained RGBA32F source on Slint's shared wgpu
device, and applies revisioned exposure edits on the GPU. Values clip only in
the final linear-to-sRGB display conversion:

```sh
cargo run --release --locked -p photo-workflow-desktop -- \
  fixtures/raw/pentax-k10d-iso100.pef
```

The initial technical viability phase now supports a **conditional go**. A
standalone catalog-browser spike now proves migrated catalog/cache reuse,
bounded off-thread thumbnail delivery, persistent culling, and a virtualized
Slint row grid at generated 1,000-record scale. It emits a typed selected-image
handoff; it does not yet embed the durable developed viewport. See the
[viability checkpoint and next milestones](docs/viability-checkpoint.md).

The path is optional and defaults to the reviewed Pentax fixture. Reviewed
Fujifilm X-Pro2 and GFX 50R examples exercise X-Trans and Bayer RAF imports:

```sh
cargo run --release --locked -p photo-workflow-desktop -- \
  fixtures/raw/fujifilm-x-pro2-iso500-compressed.raf
cargo run --release --locked -p photo-workflow-desktop -- \
  fixtures/raw/fujifilm-gfx-50r-iso100-compressed.raf
cargo run --release --locked -p photo-workflow-desktop -- --help
```

The earlier evidence remains independently runnable:

Developers can compile a project diagnostics overlay into the optimized app:

```sh
cargo run --release --locked -p photo-workflow-desktop \
  --features diagnostics-overlay -- fixtures/raw/pentax-k10d-iso100.pef
```

The header button shows separate RAW decode, development, RGBA32F packing
(including a device-limit source fit when required), CPU-to-GPU source upload,
viewport render, and request-to-accepted timings, plus worker stage/thread,
actual uploaded dimensions, device limits, request identity, and
admission/coalescing counters. Upload and viewport render values are host
wall-clock measurements through wgpu device completion, not GPU timestamp
queries. The overlay performs no pixel readback, telemetry, persistent logging,
CPU pixel conversion, or CPU-utilization estimation. Use Instruments or `perf`
for true thread utilization.

Slint's independent repaint diagnostics can be enabled alongside the project
overlay:

```sh
SLINT_DEBUG_PERFORMANCE=refresh_lazy,overlay \
  cargo run --release --locked -p photo-workflow-desktop \
  --features diagnostics-overlay -- fixtures/raw/pentax-k10d-iso100.pef
```

Without `diagnostics-overlay`, collection and diagnostics UI updates are
compiled out and no diagnostics control or panel is visible.

`WorkingLinearRgb` contains the full finite range produced by the current
decode, scaling, interpolation, white-balance, and calibration stages. It is not
the untouched sensor mosaic, and those earlier stages can still discard or
transform sensor information. RGBA32F retained textures cost 16 bytes per
uploaded pixel; device-limit scaling can reduce very large retained sources,
but the transient CPU developed image still costs 12 bytes per pixel before
allocator overhead and coexists with decoder/development allocations.

```sh
cargo run --manifest-path spikes/slint-ui/Cargo.toml
cargo run --manifest-path spikes/image-pipeline/Cargo.toml --locked -- \
  spikes/image-pipeline/fixtures/generated-gradient.jpg
cargo run --manifest-path spikes/raw-color/Cargo.toml --locked -- \
  fixtures/raw/pentax-k10d-iso100.pef \
  target/raw-color-evidence
cargo run --release --manifest-path spikes/gpu-viewport/Cargo.toml --locked
cargo run --release --manifest-path \
  spikes/slint-wgpu-viewport/Cargo.toml --locked -- --self-check
cargo run --release --manifest-path spikes/catalog-preview/Cargo.toml \
  --locked -- --self-check fixtures/raw target/catalog-preview 1000
cargo run --release --manifest-path spikes/catalog-preview/Cargo.toml \
  --locked -- --browse target/catalog-preview
```

The durable slice is intentionally single-image and limited to reviewed PEF and
RAF paths. Exact
image/revision/sequence admission prevents stale worker results from being
imported, and immutable per-result textures prevent rejected work from mutating
the displayed frame. The Slint mock uses generated fixtures and keeps its
adjustment rendering simulated. The pipeline spike separately proves deterministic basic transforms,
progressive previews, and stale-result rejection. The RAW/color spike uses one
checksum-verified CC0 Pentax PEF to test typed color domains, repeatable
white-balance/exposure references, Little CMS display/output agreement, and a
bounded JPEG export comparison without claiming production image quality. The
GPU viewport spike compares one offscreen wgpu exposure pass with a CPU
reference, preserves image/revision identity, and separates upload, GPU-work,
and readback timing without coupling the renderer boundary to Slint. The
Slint/wgpu integration spike separately proves that Slint 1.17.1 can sample a
project-produced wgpu 29.0.4 texture through a shared device/queue with no image
pixel readback, upload, or CPU conversion in the visible path; its unstable
wgpu-major coupling and cross-platform surface behavior remain prototype risks.
The catalog/browser spike measures migrated SQLite state, embedded RAW preview
extraction, versioned sharded thumbnail storage, warm-cache reuse,
offline-original behavior, bounded visible-first decode, background writes,
and fixed-row Slint `ListView` virtualization at 1,000-record scale. Its cached
selected thumbnail is the immediate quick display. A later developed result
must supersede it through exact asset/request admission.

## Repository structure

```text
apps/
  desktop/               Durable native RAW exposure application

crates/
  image-domain/          Image/color types, identities, and admission
  raw-loader/            PEF/RAF rawler adapter
  viewport-renderer/     Slint-free wgpu upload and exposure renderer
  preview-service/       Off-thread decode/render scheduling
  slint-render-bridge/   Narrow unstable Slint/wgpu integration

fixtures/
  raw/                   Reviewed PEF/RAF fixtures and provenance

spikes/
  slint-ui/             Disposable UI and interaction prototype
  image-pipeline/       Disposable CPU pipeline and scheduling experiment
  raw-color/            Disposable RAW decoding and color-management experiment
  gpu-viewport/          Disposable headless wgpu viewport experiment
  slint-wgpu-viewport/    Disposable native texture integration experiment
  catalog-preview/        Disposable virtualized catalog-browser experiment

docs/                   Product, architecture, and spike decisions
```

Code under `spikes/` is exploratory and may be rewritten or deleted. Moving
code into `crates/` is an explicit review decision, not an automatic cleanup
step. See [Spike strategy](docs/spike-strategy.md).

The first milestone is not a complete photo editor. It is a polished, interactive UI prototype used to answer:

- Can the interface feel fast, sleek, and professional?
- Does the proposed workflow make sense?
- Can the UI support both casual organization and serious editing?
- Is the proposed Rust and Slint stack suitable?
- Which features are essential, and which should be deferred?

## Initial product pillars

1. **Fast browsing**  
   Large libraries should remain fluid while importing, filtering, sorting, and scrolling.

2. **Responsive development**  
   Editing controls should update the image quickly without blocking the interface.

3. **Nondestructive by default**  
   Originals remain untouched. Edits are stored as parameters and can be revised or removed.

4. **Local and user-controlled**  
   The application should not require a cloud service or subscription.

5. **Modular image processing**  
   Decoders, transformations, profiles, and output stages should be independently understandable and testable.

6. **Agent-friendly development**  
   Architecture, tests, fixtures, and performance budgets should make focused agentic contributions practical and reviewable.

## Next milestone

The standalone spike now covers indexing/cache reuse, generated catalog scale,
virtualized browsing, prioritized thumbnail decode, offline cached previews,
persistent rating/flag edits, and typed selection handoff. The remaining focused
boundary is to consume that concept in durable code: incrementally index away
from the UI thread and open the exact selected reviewed RAW through the existing
durable viewport, replacing the cached quick display only with the exact-current
developed result.

This milestone establishes the workload and performance budgets needed before a
broad RAW-backend comparison. A tiled resolution-pyramid experiment follows
before full-resolution zoom and memory scalability become product claims.

## Documents

- [Product vision](docs/product-vision.md)
- [Mock UI spike](docs/mock-ui-spike.md)
- [Spike strategy](docs/spike-strategy.md)
- [Tentative technical direction](docs/technical-direction.md)
- [Questions, decisions, and risks](docs/questions-and-risks.md)
- [Viability checkpoint and next milestones](docs/viability-checkpoint.md)

## Non-goals for the first prototype

- Production-quality RAW development
- Lightroom catalog import
- Cloud synchronization
- Mobile applications
- AI editing features
- External plugin loading
- Pixel-perfect imitation of another application

## Independence and trademarks

This is an independent project and is not affiliated with, sponsored by, or endorsed by Adobe, Apple, RawTherapee, darktable, Capture One, or their respective contributors or owners.

Adobe and Lightroom are trademarks of Adobe. Apple and Aperture are trademarks of Apple Inc. Other names may be trademarks of their respective owners.
