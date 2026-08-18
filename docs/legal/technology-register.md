# Technology Register

## Purpose

This register records the engineering basis and provenance of material technologies used by Photo Workflow Lab. It is intended to support maintenance, dependency review, reproducibility, and any later legal review.

It is not a freedom-to-operate opinion, patent search, claim chart, or representation that any component is legally cleared.

## Status values

- **Proposed** — being considered; not adopted.
- **Prototype** — used experimentally.
- **Accepted** — approved for the current architecture.
- **Needs review** — missing information or requiring specialist review.
- **Deferred** — intentionally postponed.
- **Rejected** — evaluated and not selected.

## Register

| Area | Component or capability | Implementation or candidate | Technical basis | Code/data provenance | License | Why considered or selected | Status | Follow-up |
|---|---|---|---|---|---|---|---|---|
| UI | Desktop application UI | Slint | Upstream documentation and examples | Upstream project | To be reviewed against selected Slint licensing option | Rust-oriented declarative UI suitable for a focused prototype | Proposed | Validate polish, accessibility, desktop behavior, distribution terms, and wgpu integration |
| UI/GPU integration | Direct project wgpu texture inside a Slint viewport | Slint 1.17.1 `unstable-wgpu-29` + FemtoVG/wgpu + wgpu 29.0.4 texture import behind `main.rs` | Exact Slint API/source: shared device/queue through `RenderingNotifier`, validated `Image::try_from(wgpu::Texture)` format/usages, and WGPU texture-backed image storage | Upstream Slint/wgpu/windowing implementation; project-owned bridge, renderer, identity gate, fixture, and WGSL | Slint triple choice: GPL-3.0-only OR Slint Royalty-free 2.0 OR Slint Software 3.0; wgpu MIT OR Apache-2.0; full graph recorded in policy | Provides the narrowest supported no-CPU-pixel-round-trip path while keeping RAW/catalog/pipeline absent | Prototype | Select Slint distribution option; resolve unstable wgpu-major lag, broad dependency graph, visible multi-platform evidence, scale/color behavior, and surface/device loss before promotion |
| GPU | Headless viewport texture upload, compute, and readback | `wgpu` 30.0.0 behind `WgpuViewportRenderer` | WebGPU model, WGSL, and upstream wgpu documentation | Upstream project behind a project-owned Slint-free renderer boundary | MIT OR Apache-2.0; exact target-inclusive expressions recorded in dependency policy | Cross-platform abstraction gives one replaceable native boundary while surfacing adapter/device/format/validation failures | Prototype | Repeat agreement and timing on Vulkan, DX12, and GLES; test device loss, retained textures, notice generation, and isolated Slint integration |
| Catalog | Local photo catalog | SQLite through a Rust adapter | SQLite public documentation | Upstream project and adapter crate | Public domain for SQLite core; verify adapter license | Mature local transactional storage | Proposed | Define minimal schema and migration policy |
| JPEG | JPEG fixture decoding and generation | Rust `image` 0.25.10 with only its JPEG feature; locked decoder path uses `zune-jpeg` 0.5.15 | JPEG format and upstream `image-rs`/`zune-image` documentation | Upstream crates; project-authored generated fixture | `image`: MIT OR Apache-2.0; transitive expressions recorded in dependency policy | Exercises a real JPEG boundary without native code or unrelated codecs | Prototype | Reassess malformed-input testing, fuzzing, performance, notices, and a narrower decoder before promotion |
| PNG | PNG decoding and encoding | TBD | PNG specification and candidate library documentation | TBD | TBD | Prefer mature, well-tested implementation | Needs review | Compare candidates and malformed-input handling |
| RAW | One representative PEF decode and development path | `rawler` 0.7.2 behind `spikes/raw-color/src/raw_adapter.rs` | Upstream decoder/development behavior plus project-owned typed boundary | LGPL upstream code and bundled camera definitions; exact CC0 fixture recorded separately | LGPL-2.1; binary obligations need review | Exercises real camera RAW, metadata, Bayer demosaic, WB, and calibration without a new parser or project unsafe code | Prototype | Compare a second vendor and LibRaw; review LGPL relinking/source duties, bundled data, fuzz coverage, and quality before promotion |
| Metadata | EXIF/IPTC/XMP parsing and writing | Exiv2 or another evaluated adapter | Public metadata specifications and upstream documentation | Upstream library plus narrow adapter | TBD per selected library | Prefer established parsing over a new untrusted parser | Proposed | Evaluate supported formats, fuzzing, write safety, and licensing |
| Color management | Bounded working-to-display/output ICC transforms | `lcms2` 6.1.1 / `lcms2-sys` 4.0.7 / Little CMS 2.19 behind `color_adapter` | ICC model and upstream Little CMS documentation | MIT upstream code; programmatically created profiles; no external profile asset | MIT | Established engine produces separately typed display and output bytes with fixed profile and relative-colorimetric intent | Prototype | Validate supported targets, monitor-profile discovery, thread contexts, packaging mode, and external-profile parsing separately |
| Profiles | Camera/development profile support | TBD | Public specifications and legally usable profile data | TBD | TBD | Needed for accurate RAW development | Needs review | Separate format implementation from redistribution of profile data |
| Lens | Lens metadata and correction | Lensfun or another evaluated implementation | Published lens models and upstream documentation | Upstream code and database | TBD per selected components | Established models and community lens data | Proposed | Review code and database licenses separately; validate provenance and update mechanism |
| Pipeline | Typed CPU processing stages | Original Rust spike with distinct decoded, working, exposed, contrasted, resampled, and preview image types | Documented project contracts and exact integer arithmetic rules | Project-authored | Project license TBD | Tests whether stage domains and deterministic references remain explicit before production design | Prototype | Evaluate fractional controls, real color domains, cache boundaries, and CPU/GPU agreement separately |
| Scheduling | Progressive previews and stale-result admission | Original bounded-channel worker spike with image/revision IDs, cooperative cancellation, and a display-side admission gate | Repository preview-scheduling contract | Project-authored | Project license TBD | Proves stale work cannot replace a newer image, revision, or quality even after cancellation is no longer possible | Prototype | Re-evaluate priorities, backpressure, cache interaction, and UI/viewport boundary without promoting the worker implementation |
| Exposure and contrast | Deterministic normalized-RGB reference adjustments | Original whole-stop exposure and midpoint contrast using documented integer rounding and clamping | Elementary integer scaling; exact rules documented in the spike | Project-authored | Project license TBD | Supplies byte-repeatable reference behavior for scheduling and stage-contract tests | Prototype | This is unprofiled normalized RGB, not a scene-linear quality claim; define fractional and color-managed behavior later |
| Geometry | Deterministic preview resampling | Original endpoint-aligned fixed-point bilinear resampler | Standard bilinear interpolation with project-documented coordinates, rounding, and edge behavior | Project-authored | Project license TBD | Provides dimension-changing typed behavior without an additional runtime dependency | Prototype | Compare filters, quality, performance, crop conventions, and GPU tolerances in later work |
| Testing | Image-pipeline fixture | Project-authored 640x480 arithmetic gradient/checker JPEG with generator and SHA-256 | Fixture generator and provenance record committed beside the fixture | Project-authored; no external photograph, profile, or metadata | Project license TBD | Legally and technically traceable ordinary fixture for the pre-RAW spike | Prototype | Keep checksum and generator synchronized; add external fixtures only after separate redistribution review |
| Testing | RAW/color fixture | DNGLab RawDB Pentax K10D ISO 100 PEF, SHA-256 `e35ae415...f44d3` | RawDB set metadata and contribution policy | Published by RawDB as CC0 1.0; public record has no uploader identity | CC0-1.0 | One legally traceable real camera RAW is enough for a narrow parser/color boundary test | Prototype | Do not claim multi-vendor support; separately review every added fixture |
| White balance and exposure | Repeatable RAW reference parameters | `rawler` as-shot or explicit positive WB multipliers normalized to green; project-authored `2^EV` scene-linear scale bounded to -5..=5 EV | Upstream camera metadata/calibration plus documented project arithmetic | Upstream implementation and project-authored boundary/reference code | `rawler` LGPL-2.1; project license TBD | Produces distinct repeatable as-shot, neutral, and +1 EV references without a quality claim | Prototype | Compare against trusted software and define broader numerical tolerances before promotion |
| Export comparison | ICC display/output agreement and JPEG round trip | Identical LCMS profile/intent into separate byte types, then `image` JPEG quality 92 and decode comparison | Project-owned invariant and measured channel-error bounds | Project code plus reviewed upstream dependencies | Dependency expressions recorded in policy | Demonstrates explicit bounded export behavior: exact pre-encode agreement, max JPEG error <=48, mean <=2.5 | Prototype | Add perceptual/reference-tool comparisons and profile embedding separately |
| GPU exposure | CPU/wgpu agreement for one viewport operation | Project CPU `f32` reference and project-authored WGSL `Rgba8Unorm` storage-texture pass, carrying image/revision identity through project types | Elementary `2^EV` scale and clamp; one-byte RGB tolerance covers normalized texture conversion, alpha must match exactly | Project-authored Rust and WGSL | Project license TBD; wgpu licenses recorded separately | Observed exact agreement at 1080p and 4K on Apple M2 Metal while retaining an explicit cross-backend acceptance bound | Prototype | Re-run on other backends and redirect if any RGB error exceeds 1 or identity/alpha changes |
| Testing | GPU viewport generated fixture | Runtime horizontal/vertical gradients, 32x32 checker, `x XOR y` blue, and opaque alpha | Project-documented integer formulas | Project-authored; no committed third-party bytes | Project license TBD | Repeatable viewport-sized pixels without adding photograph or parser provenance | Prototype | Keep generator and fixture record synchronized |
| Testing | Slint/wgpu viewport generated fixture and shader | CPU/WGSL 2048x1365 gradients, 64x64 checker, revision-sensitive `x XOR y` blue, fixed background, and fit/zoom/pan mapping | Project-documented integer and geometry formulas with whole-output CPU/GPU comparison | Project-authored Rust and WGSL; no binary or third-party asset | Project license TBD | Makes texture import, geometry, identity visibility, and copy-path evidence deterministic | Prototype | Keep Rust/WGSL formulas and checksum synchronized; add real image content only under separately reviewed pipeline evidence |
| Performance | GPU viewport stage timing | Serialized host timings for upload, compute submission/wait, and readback/map on 1920x1080 and 3840x2160 RGBA8 inputs | Project-authored self-checking CLI with warmups and min/median/max evidence | Project-authored | Project license TBD; backend dependencies recorded separately | Separates transfer and GPU-work costs without claiming production throughput | Prototype | Add GPU timestamps, retained resources, realistic frame scheduling, and multi-platform measurements only in later focused work |
| Performance | Slint/wgpu viewport integration timing | Host uniform write/encode-submit/import and input-to-Slint-render proxy in the demo; serialized render completion and explicit readback baseline in `--self-check` | Project-authored retained-texture experiment with warmups, min/median/max, CPU/GPU checksum, and explicit exclusion of readback from display | Project-authored | Project license TBD; Slint/wgpu/backend expressions recorded separately | Two 640x360 Metal runs observed render-completion medians 1.582/1.596 ms and readback baselines 1.790/1.835 ms without making present-latency or product claims | Prototype | Collect visible non-occluded input/present proxies and repeat on Vulkan/DX12/GLES; consider GPU timestamps only if later questions require them |
| Plugins | External transformation plugins | None initially | Compile-time Rust crate composition | Project-authored | Project license TBD | Avoid premature ABI and trust-boundary commitments | Deferred | Revisit C ABI, WebAssembly, or isolated processes after contracts stabilize |

## Entry requirements

Add or update an entry when a change introduces:

- a material image transformation;
- a codec, parser, profile system, or data set;
- native or unsafe code;
- a GPU algorithm or shader family;
- a substantial external dependency;
- a machine-learning model or training data;
- a new externally sourced fixture collection;
- a plugin or extension mechanism.

Each entry should answer:

1. What behavior is provided?
2. What implementation is used?
3. Which public specification, publication, documentation, or original design supports it?
4. Where did its code, data, fixtures, and assets come from?
5. What licenses or distribution terms apply?
6. Why was this option selected?
7. What remains to be reviewed?

## Sensitive material

Do not place confidential legal advice, patent claim charts, infringement analysis, or privileged communications in this register. Record only neutral engineering facts and a private-review action where necessary.
