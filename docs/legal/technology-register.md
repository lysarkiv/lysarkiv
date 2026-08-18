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
| GPU | Interactive viewport and accelerated processing | wgpu | WebGPU model and upstream documentation | Upstream project | Apache-2.0/MIT; verify exact dependency set | Cross-platform abstraction over modern graphics APIs | Proposed | Build an isolated viewport spike and CPU/GPU comparison strategy |
| Catalog | Local photo catalog | SQLite through a Rust adapter | SQLite public documentation | Upstream project and adapter crate | Public domain for SQLite core; verify adapter license | Mature local transactional storage | Proposed | Define minimal schema and migration policy |
| JPEG | JPEG fixture decoding and generation | Rust `image` 0.25.10 with only its JPEG feature; locked decoder path uses `zune-jpeg` 0.5.15 | JPEG format and upstream `image-rs`/`zune-image` documentation | Upstream crates; project-authored generated fixture | `image`: MIT OR Apache-2.0; transitive expressions recorded in dependency policy | Exercises a real JPEG boundary without native code or unrelated codecs | Prototype | Reassess malformed-input testing, fuzzing, performance, notices, and a narrower decoder before promotion |
| PNG | PNG decoding and encoding | TBD | PNG specification and candidate library documentation | TBD | TBD | Prefer mature, well-tested implementation | Needs review | Compare candidates and malformed-input handling |
| RAW | RAW decoding and embedded previews | RawSpeed, LibRaw, or another evaluated adapter | Public camera-format knowledge and upstream documentation | Upstream library plus narrow adapter | TBD per selected library | Broad camera support is impractical to recreate initially | Proposed | Evaluate compatibility, licensing, maintenance, safety boundary, and preview extraction |
| Metadata | EXIF/IPTC/XMP parsing and writing | Exiv2 or another evaluated adapter | Public metadata specifications and upstream documentation | Upstream library plus narrow adapter | TBD per selected library | Prefer established parsing over a new untrusted parser | Proposed | Evaluate supported formats, fuzzing, write safety, and licensing |
| Color management | ICC transforms | Little CMS or another evaluated adapter | ICC specifications and upstream documentation | Upstream library plus narrow adapter | TBD per selected library | Mature color-management implementation | Proposed | Validate license, threading, deterministic tests, and display integration |
| Profiles | Camera/development profile support | TBD | Public specifications and legally usable profile data | TBD | TBD | Needed for accurate RAW development | Needs review | Separate format implementation from redistribution of profile data |
| Lens | Lens metadata and correction | Lensfun or another evaluated implementation | Published lens models and upstream documentation | Upstream code and database | TBD per selected components | Established models and community lens data | Proposed | Review code and database licenses separately; validate provenance and update mechanism |
| Pipeline | Typed CPU processing stages | Original Rust spike with distinct decoded, working, exposed, contrasted, resampled, and preview image types | Documented project contracts and exact integer arithmetic rules | Project-authored | Project license TBD | Tests whether stage domains and deterministic references remain explicit before production design | Prototype | Evaluate fractional controls, real color domains, cache boundaries, and CPU/GPU agreement separately |
| Scheduling | Progressive previews and stale-result admission | Original bounded-channel worker spike with image/revision IDs, cooperative cancellation, and a display-side admission gate | Repository preview-scheduling contract | Project-authored | Project license TBD | Proves stale work cannot replace a newer image, revision, or quality even after cancellation is no longer possible | Prototype | Re-evaluate priorities, backpressure, cache interaction, and UI/viewport boundary without promoting the worker implementation |
| Exposure and contrast | Deterministic normalized-RGB reference adjustments | Original whole-stop exposure and midpoint contrast using documented integer rounding and clamping | Elementary integer scaling; exact rules documented in the spike | Project-authored | Project license TBD | Supplies byte-repeatable reference behavior for scheduling and stage-contract tests | Prototype | This is unprofiled normalized RGB, not a scene-linear quality claim; define fractional and color-managed behavior later |
| Geometry | Deterministic preview resampling | Original endpoint-aligned fixed-point bilinear resampler | Standard bilinear interpolation with project-documented coordinates, rounding, and edge behavior | Project-authored | Project license TBD | Provides dimension-changing typed behavior without an additional runtime dependency | Prototype | Compare filters, quality, performance, crop conventions, and GPU tolerances in later work |
| Testing | Image-pipeline fixture | Project-authored 640x480 arithmetic gradient/checker JPEG with generator and SHA-256 | Fixture generator and provenance record committed beside the fixture | Project-authored; no external photograph, profile, or metadata | Project license TBD | Legally and technically traceable ordinary fixture for the pre-RAW spike | Prototype | Keep checksum and generator synchronized; add external fixtures only after separate redistribution review |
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
