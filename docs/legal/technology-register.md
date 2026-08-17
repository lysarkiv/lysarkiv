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
| JPEG | JPEG decoding and encoding | TBD | JPEG standards and candidate library documentation | TBD | TBD | Prefer mature SIMD-enabled implementation | Needs review | Compare Rust and native candidates, maintenance, fuzzing, licensing, and performance |
| PNG | PNG decoding and encoding | TBD | PNG specification and candidate library documentation | TBD | TBD | Prefer mature, well-tested implementation | Needs review | Compare candidates and malformed-input handling |
| RAW | RAW decoding and embedded previews | RawSpeed, LibRaw, or another evaluated adapter | Public camera-format knowledge and upstream documentation | Upstream library plus narrow adapter | TBD per selected library | Broad camera support is impractical to recreate initially | Proposed | Evaluate compatibility, licensing, maintenance, safety boundary, and preview extraction |
| Metadata | EXIF/IPTC/XMP parsing and writing | Exiv2 or another evaluated adapter | Public metadata specifications and upstream documentation | Upstream library plus narrow adapter | TBD per selected library | Prefer established parsing over a new untrusted parser | Proposed | Evaluate supported formats, fuzzing, write safety, and licensing |
| Color management | ICC transforms | Little CMS or another evaluated adapter | ICC specifications and upstream documentation | Upstream library plus narrow adapter | TBD per selected library | Mature color-management implementation | Proposed | Validate license, threading, deterministic tests, and display integration |
| Profiles | Camera/development profile support | TBD | Public specifications and legally usable profile data | TBD | TBD | Needed for accurate RAW development | Needs review | Separate format implementation from redistribution of profile data |
| Lens | Lens metadata and correction | Lensfun or another evaluated implementation | Published lens models and upstream documentation | Upstream code and database | TBD per selected components | Established models and community lens data | Proposed | Review code and database licenses separately; validate provenance and update mechanism |
| Pipeline | Typed processing graph | Original Rust implementation | Published color science, image-processing literature, and documented project contracts | Project-authored | Project license TBD | Supports modular stages, focused tests, and CPU/GPU implementations | Proposed | Define color domains, stage contracts, revision handling, and provenance fields |
| Exposure | Scene-linear exposure adjustment | Original reference implementation | Standard multiplicative exposure model documented in project design | Project-authored | Project license TBD | Small, independently testable foundational transform | Proposed | Cite the selected technical reference and add identity/range tests |
| Geometry | Crop, rotation, and resampling | Original orchestration with evaluated resampling implementation | Published sampling literature and public specifications | Project-authored and/or selected dependency | TBD | Foundational nondestructive geometry support | Proposed | Select filters, edge behavior, coordinate conventions, and references |
| Testing | Image and RAW test corpus | Original fixtures plus redistributable public samples | Fixture manifests and upstream permissions | Per-fixture provenance required | Per-fixture | Durable reference behavior for agentic development | Proposed | Create fixture manifest format; do not commit files with uncertain redistribution rights |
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
