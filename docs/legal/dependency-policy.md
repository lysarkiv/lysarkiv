# Dependency Policy and Review Record

## Purpose

This policy governs third-party code, native libraries, Rust crates, data sets, profiles, fonts, tools, and generated artifacts used by Lysarkiv.

The goals are to maintain clear provenance, compatible distribution terms, narrow trust boundaries, and a dependency set that agents and humans can understand and test.

## Selection principles

Prefer dependencies that have:

- clear copyright and license information using recognizable SPDX identifiers where possible;
- identifiable maintainers and an authoritative upstream source;
- active maintenance or a well-understood stable status;
- documented releases and security reporting practices;
- tests and, for untrusted input parsing, preferably fuzzing;
- an API that can be isolated behind a project-owned interface;
- no unnecessary network service, telemetry, or cloud requirement;
- behavior grounded in public specifications or documentation.

Avoid or escalate dependencies that have:

- missing, ambiguous, custom, or conflicting license terms;
- unclear provenance or unofficial repackaging;
- bundled profiles, models, fixtures, fonts, or assets with separate unknown terms;
- abandoned parsers exposed directly to untrusted files;
- invasive platform hooks or unnecessary privileges;
- a large transitive graph for a narrow use case;
- terms incompatible with the intended project or distribution license.

## Established implementations

For complex codecs, metadata formats, color management, RAW parsing, camera profiles, and lens databases, prefer evaluating established implementations before writing a replacement.

This preference is based on engineering maturity, test coverage, and traceability. It is not a representation that an established dependency eliminates third-party patent risk.

Use narrow adapter crates for:

- native C or C++ libraries;
- unsafe Rust;
- parsers of untrusted or malformed files;
- platform-specific APIs;
- components that may need replacement;
- libraries with complex object-lifetime or threading rules.

Objects owned by a native dependency should not escape its adapter unless the ownership and safety contract is explicit and tested.

## Required review information

Record the following before accepting a material runtime dependency:

| Field | Required information |
|---|---|
| Package/component | Exact package and upstream project name |
| Purpose | Capability it provides and why it is needed |
| Version policy | Pinning, semver range, update strategy, or system-library policy |
| Upstream | Authoritative repository or website |
| License | SPDX expression plus any separate notices or exceptions |
| Bundled material | Data, profiles, models, fonts, fixtures, or generated code with separate terms |
| Maintenance | Release history, maintainers, and known support status |
| Security | Advisory process, parser exposure, fuzzing, and sandbox considerations |
| Alternatives | Reasonable options evaluated |
| Boundary | Adapter crate/module and unsafe/native containment |
| Distribution | Required notices, source obligations, relinking concerns, or platform conditions |
| Decision | Proposed, approved, conditional, rejected, or needs review |

Material technology decisions should also appear in the [technology register](technology-register.md).

## License compatibility

Project code is licensed under [GPL-3.0-or-later](../../LICENSE). Dependencies
combined with the app must be compatible with GPL version 3. Examples include
MIT, BSD-2-Clause, BSD-3-Clause, zlib, Apache-2.0, and GPL-3.0-only. LGPL
dependencies can be used where their terms permit the combination and their
obligations are met. GPL-2.0-only is not compatible with GPL version 3.

GPL-3.0 section 11 includes a patent license for contributors' essential
patent claims as defined there. It does not grant rights under patents held
by unrelated third parties.

We use Slint under its GPL-3.0-only option. The combined app is distributed
under GPL version 3; the project code's GPL-3.0-or-later license is unchanged.
Choosing this option does not clear builds for distribution: applicable
source and notice obligations still need to be met.

## Dependency categories

### Runtime libraries

Require full review, including transitive dependencies that affect distribution or attack surface.

### Build and development tools

Record their license and source. Distinguish tools that merely run during development from code or assets embedded into distributed artifacts.

`cargo xtask fetch-fixtures` uses the RAW corpus command's `curl` transport.
It reuses the already locked [tempfile 3.27.0](https://crates.io/crates/tempfile/3.27.0)
(MIT OR Apache-2.0) to stage downloads. This use is only in the development
tool, not in the app.

### Test-only dependencies and fixtures

Review licenses and redistribution rights even when material is not shipped to end users. Private test use and public repository redistribution are different permissions.

### System libraries

Document supported versions, platform availability, linking model, and packaging assumptions.

### Data, profiles, and models

Review separately from the code that reads them. A library’s software license may not cover its database, profile collection, model weights, training data, or sample files.

## Automation plan

When the Rust workspace is created, add automated checks where practical:

- `cargo-deny` for license, advisory, source, and duplicate-dependency policy;
- `cargo-about` or an equivalent tool for third-party attribution generation;
- Dependabot or Renovate for controlled updates;
- GitHub dependency review where available for the repository’s plan and configuration;
- CI verification that required notices can be generated;
- checks that prohibit unreviewed Git or path dependencies in release builds.

Automation supports review but does not replace reading license terms or inspecting bundled material.

## Initial review record

| Component | Purpose | License | Decision | Notes/action |
|---|---|---|---|---|
| Slint | Desktop UI | GPL-3.0-only (chosen upstream option) | Accepted license choice | Meet the source and notice obligations before shipping builds |
| `image` 0.25.10 and locked JPEG dependency graph | JPEG fixture decode and generation in the disposable image-pipeline spike | MIT OR Apache-2.0 for `image`; see review below for transitive expressions | Prototype | Default features are disabled and only `jpeg` is enabled; repeat the review before promotion or distribution |
| `wgpu` 30.0.0, `pollster` 1.0.1, and locked native backend graph | Headless GPU texture upload, compute exposure, and readback in the disposable viewport spike | MIT OR Apache-2.0 for wgpu; Apache-2.0/MIT for pollster; resolved expressions summarized below | Prototype | Project code is safe and Slint-free; repeat backend, driver, notice, device-loss, and distribution review before promotion |
| Slint 1.19.1, wgpu 30.0.2, pollster 1.0.1, and locked UI/native backend graph | Shared-device wgpu texture presentation in the durable app (the original spike stays on Slint 1.17.1 and wgpu 29.0.4) | Slint framework: GPL-3.0-only (chosen upstream option); wgpu: MIT OR Apache-2.0; pollster: Apache-2.0/MIT | Conditional | Accepted for this source-level architecture only; meet Slint's distribution obligations and repeat backend/surface/device-loss evidence before binary distribution |
| SQLite and Rust adapter | Local archive | Verify adapter; SQLite core is public domain | Proposed | Select adapter and bundled/system strategy |
| `rusqlite` 0.40.2 with bundled SQLite 3.53.2, Slint 1.17.1, and the accepted wgpu 29 durable graph | SQLite, virtualized archive browsing, and isolated browse-to-edit viability in the archive/preview spike | MIT for rusqlite; SQLite public domain; Slint GPL-3.0-only and wgpu terms as above | Prototype | Exact versions avoid host/runtime variance; review Slint distribution obligations, backup, migration, corruption, concurrency, and distribution policy before promotion |
| `rusqlite` 0.40.2 with bundled SQLite 3.53.2, `uuid` 1.24.1, `serde` 1.0.229, and `serde_json` 1.0.151 | Durable per-photo develop state and undo history (`catalog-sqlite`) and the versioned settings document (`develop-settings`) | MIT for rusqlite; SQLite public domain; uuid, serde, and serde_json MIT OR Apache-2.0 | Conditional | First durable use; see the edit model and archive review below. Repeat bundled-SQLite notice and distribution review before shipping binaries |
| `rawler` 0.7.2 and locked RAW dependency graph | Camera RAW decode and metadata for every format in the project registry (NEF/PEF/RAF and the CR2/CRW fixtures reviewed) plus Bayer demosaic and scaling behind the durable `raw-loader` boundary; X-Trans interpolation and unclipped as-shot white-balance/camera-matrix application are project-owned | LGPL-2.1 for `rawler`; resolved expressions summarized below | Conditional | Accepted for this source-level slice only; review the Fujifilm development workaround, project calibration, LGPL relinking/source obligations, bundled camera data, parser scope, and LibRaw before binary distribution |
| `image` 0.25.10 (direct, default features off, `jpeg` only) in durable `library-index` | Downscale embedded RAW previews and encode/decode cached grid thumbnails as JPEG | MIT OR Apache-2.0 | Conditional | Already in the durable graph through `rawler` with a superset of features, so the lockfile gains no package; see the library indexing review below |
| Metadata library | EXIF/IPTC/XMP | TBD | Needs review | Compare Exiv2 and alternatives; prioritize malformed-input handling |
| `lcms2` 6.1.1 / `lcms2-sys` 4.0.7 / Little CMS 2.19 | Bounded linear-working to sRGB display/output transforms in the disposable RAW/color spike | MIT for wrapper, sys crate, and Little CMS | Prototype | Current macOS evidence dynamically links Homebrew Little CMS; verify every supported platform and packaging mode before distribution |
| `bytemuck` 1.25.2 | Cast the one-time finite RGB-f32/RGBA32F source staging slice to bytes for wgpu upload after deterministic device-limit fitting | Zlib OR Apache-2.0 OR MIT | Conditional | Narrow durable use in `viewport-renderer`; required RGBA32F usages are validation-probed and unsupported devices fail explicitly; regenerate target notices before distribution |
| `half` 2.7.1 (default features off) and optional `libc` 0.2.189 | `half`: pack scene-linear f32 tiles and planes into RGBA16F texels for wgpu upload in durable `viewport-renderer`. `libc`: read current/peak process RSS (`proc_pid_rusage`/`getrusage` on macOS, `getrusage` on Linux) for the desktop diagnostics overlay, and on macOS set the desktop export thread's and its strip workers' QoS class (`pthread_set_qos_class_self_np`, #62) | `half`: MIT OR Apache-2.0; `libc`: MIT OR Apache-2.0 | Conditional | Both were already in the locked graph transitively; now direct, exact-pinned workspace dependencies. `libc` is compiled on macOS, and elsewhere on Unix only with the `diagnostics-overlay` feature; its unsafe calls are confined to `apps/desktop/src/diagnostics.rs` and the one QoS call (plus a test-only query) in `apps/desktop/src/export.rs`. Regenerate target notices before distribution |
| Existing Slint 1.17.1, wgpu 29.0.4, pollster 1.0.1, bytemuck 1.25.2, rawler 0.7.2, and durable path crates reused by `spikes/tiled-develop` | Disposable physical-pixel pyramid/tile geometry, bounded scheduling/caches, small-texture GPU composition, Slint presentation, and explicit whole-frame RAW boundary measurement | Existing expressions and obligations recorded above | Prototype | Adds no new third-party component; standalone lockfile pins the reused graph. Generated 100.7 MP evidence is project-authored and private RAFs/derived output are not committed. Do not promote the package or infer RAW scalability |
| System LibRaw 0.22.2 plus `cc` 1.2.43 and `pkg-config` 0.3.32 in `spikes/raw-region` | Focused metadata/full-half discovery, cropbox region development, cancellation, and RAW source-memory viability | LibRaw: CDDL-1.0 OR LGPL-2.1; `cc`: MIT OR Apache-2.0; `pkg-config`: MIT | Prototype | Build/runtime require exact LibRaw 0.22.2. The native bridge is isolated, no LibRaw source or new media is committed, and no binary distribution or durable replacement is approved |
| `libc` 0.2.189 and `png` 0.18.1 plus existing durable path crates in `spikes/binned-draft` | `getrusage` process CPU/peak-RSS measurement and optional local PNG review crops in the binned-draft spike | `libc`: MIT OR Apache-2.0; `png`: MIT OR Apache-2.0 | Prototype | Both already appear transitively in the root lockfile; the standalone spike lockfile pins them exactly. No new media is committed and crops stay under ignored `target/` |
| `png` 0.18.1, first in `apps/render-cli` (removed in #503) | Encoded the headless CLI's 8-bit sRGB renders; now encodes control-channel and check screenshots | MIT OR Apache-2.0 | Conditional | Exact workspace requirement; already in the root lockfile through the Slint graph, so the lockfile gains only the new package entry. See the render CLI review below |
| `image` 0.25.10 (default features off, `jpeg` only) and `moxcms` 0.8.1 (default features off) in durable `render-core` | `image`: the export's baseline JPEG encoder. `moxcms`: build the embedded sRGB IEC 61966-2-1 ICC profile in code | `image`: MIT OR Apache-2.0; `moxcms`: BSD-3-Clause OR Apache-2.0 | Conditional | Both were already in the locked graph (`moxcms` through `image`); `moxcms` is now a direct, exact-pinned workspace dependency. No profile file is bundled. See the JPEG export review below |
| Existing wgpu 29.0.4, pollster 1.0.1, bytemuck 1.25.2, rawler 0.7.2 (through `raw-loader`), and direct `libc` 0.2.189 in `spikes/zoom-edit` | Disposable stage-keyed level pyramid, final-pass GPU editing, CPU references, and process CPU/RSS measurement | Existing expressions recorded above; `libc`: MIT OR Apache-2.0 | Prototype | Adds no new third-party component: `libc` and `bytemuck_derive` were already in the locked graph. The only unsafe code is one `getrusage` call. Do not promote the package |
| Existing `resvg` 0.49.0 (default features off) in the `xtask` build tool, plus macOS `ditto` and the desktop app's `dup2` call | `cargo xtask bundle-mac` renders the project-authored Lysarkiv SVG to an `.icns` in an unsigned local `.app` and optionally copies it with `ditto`; a bundled launch redirects its standard streams to `~/Library/Logs/Lysarkiv/` through libSystem `dup2` | MIT OR Apache-2.0 for `resvg`; `ditto` and libSystem are macOS system components | Conditional | The `resvg` version is already locked through Slint. This use only affects the development packager, not the desktop executable. No third-party artwork is added. The one `dup2` call in `apps/desktop/src/launch.rs` is the app's only `unsafe` FFI. The bundle is ad-hoc linker-signed, not notarized, and for local use only: it inherits every Slint, rawler, SQLite, and native-backend distribution obligation above, so it must not be shared |
| Existing `i-slint-core` 1.19.1 (direct, default features off), `png` 0.18.1 and `serde_json` 1.0.151 in `apps/desktop`, `serde_json` in `xtask`, and the `NSProcessInfo` feature of `objc2-foundation` 0.3.2 | The loopback control channel (#30): the widget list from Slint's accessibility tree, PNG screenshots, the JSON-lines protocol, and opting out of App Nap while it is open; the `control-demo` xtask client | `i-slint-core`: GPL-3.0-only OR LicenseRef-Slint-Royalty-free-2.0 OR LicenseRef-Slint-Software-3.0 (as Slint); `png`, `serde_json`: MIT OR Apache-2.0; `objc2-foundation`: MIT | Conditional | Adds no package: every crate was already compiled into the app. See the control channel review below |
| Existing `slint` 1.19.1 (with `renderer-software`), `slint-build`, `png` 0.18.1 and the project's `develop-settings` and `slint-render-bridge` in the `apps/style-lab` tool; Inter 4.1 fonts and Phosphor 2.1.1 icons as data in `assets/` | The style lab (#260): candidate UI styles drawn headless through the software renderer and exported as PNG, or live on the app's renderer; ffmpeg, if installed, is run as a separate program to encode its recordings | Slint as the app; `png` MIT OR Apache-2.0; Inter SIL OFL-1.1; Phosphor MIT | Conditional | Development tool only, never shipped; adds no package (the software renderer was already compiled for the desktop app's UI checks), so the lockfile gains only the tool's own entry. Provenance, checksums and the Inter Num recipe are in their folders' READMEs. Since #264 the desktop app embeds Inter as well, and its bundle carries the OFL (see the technology register); the icons are still the lab's alone, and if they are adopted the app must carry the MIT notice |
| `miniz_oxide` 0.8.9 (direct, default features off, `with-alloc`) and existing `rusqlite` 0.40.2 in durable `lightroom-import` | Inflate the zlib-compressed XMP packets a Lightroom Classic catalog stores per image (#185); read the catalog through bundled SQLite opened immutable and read-only | `miniz_oxide`: MIT OR Zlib OR Apache-2.0; rusqlite MIT; SQLite public domain | Conditional | No new package: `miniz_oxide` 0.8.9 was already locked through `flate2`, `png` and `backtrace`. See the Lightroom catalog import review below |
| `jxl-oxide` 0.12.6 and `jxl-color` 0.11.0 (direct, exact) in durable `raw-loader` | Decode a JPEG XL-compressed LinearRaw DNG's tiles (ProRAW, iPhone 14 Pro and later) to scene-linear RGB from their XYB samples under process 15 (#290), and back to rawler's tone-mapped encoding with jxl-color's own transform | MIT OR Apache-2.0 | Conditional | No new package: both were already locked through `rawler` 0.7.2 at these versions, so the lockfile gains dependency edges only. Parses the same untrusted codestreams rawler already decodes; a panic is caught and reported as a develop error. See `crates/raw-loader/README.md` |
| `icu_normalizer` 2.3.0 with `icu_normalizer_data` 2.3.0 (workspace, exact, default features off, `compiled_data`) in durable `catalog-sqlite` and `develop-settings` | Unicode NFC normalisation: `catalog-sqlite` normalises keyword names (`keywords::nfc`), and `develop-settings` compares develop and mask preset names and file names in NFC, case aside (`presets::fold`, #417), so "Café" typed with "é" and with a combining accent is one name, as it is one file name on macOS's APFS | Unicode-3.0 (both crates; upstream [unicode-org/icu4x](https://github.com/unicode-org/icu4x)) | Conditional | No new package: already locked and compiled into the app through Slint (`i-slint-core`, `i-slint-compiler`; 1.17.1 when reviewed, 1.19.1 now) and used directly by `catalog-sqlite`; `develop-settings` adds a dependency edge only. Bundled material: the Unicode normalisation data compiled into `icu_normalizer_data` (Unicode-3.0). Pure safe Rust over in-memory strings, no parser of files and no I/O; called only through the two helpers above. Maintained by the Unicode Consortium's ICU4X project with regular releases. Alternative considered: `unicode-normalization` (MIT OR Apache-2.0), not in the graph, so it would add a package. Carry the Unicode-3.0 notice with the other notices before distribution |
| Film packs: spektrafilm 28bf883 profiles and tables, Negs 0.22.1 conversions, Athanor 2027, in the private `lysarkiv/film-profiles` repository | Film and paper data for film simulation (#336), installed by the user from Settings, not built into the app | CC BY-SA 4.0 (profiles, presets); enlarger curves and the Arctic and Mallett tables not confirmed; the model port is GPL-3.0-only | Conditional | No Hanatos table. Licence files unchanged, `CHANGELOG.txt` and `SOURCES.toml` in every pack. See the film simulation review below |
| Lens correction and database | Lens models and profile data | TBD | Needs review | Review implementation and data licensing separately |

### Archive and preview-cache spike dependency review

| Field | Review |
|---|---|
| Package/component | Exact external dependencies `rusqlite` 0.40.2 with `bundled`, `image` 0.25.10 with JPEG/PNG/TIFF only, `rawler` 0.7.2, `sha2` 0.10.9, `uuid` 1.24.1, `pollster` 1.0.1, wgpu 29.0.4, and `slint`/`slint-build` 1.17.1, plus project path dependencies `image-domain`, `preview-service`, and `slint-render-bridge`. Slint defaults are disabled; direct runtime features are `std`, `backend-winit`, `renderer-femtovg-wgpu`, `unstable-wgpu-29`, and `compat-1-2`. The standalone lockfile records 667 target-inclusive entries including this package |
| Purpose | Persist migrated archive/culling/exposure/scan state in SQLite; extract embedded RAW previews; decode ordinary raster inputs; encode/decode cached JPEG thumbnails; derive cache/source digests; assign stable project-owned asset identifiers; compile/run the virtualized native browser; and adapt exact eligible selections to the durable off-thread wgpu viewport |
| Version policy | Every direct requirement is exact and `spikes/catalog-preview/Cargo.lock` is committed. Updates require repeated migration, fixture extraction, cache invalidation, restart, license, advisory, and transitive review |
| Upstream | <https://github.com/rusqlite/rusqlite>, <https://sqlite.org/>, <https://github.com/image-rs/image>, <https://github.com/dnglab/dnglab>, <https://github.com/RustCrypto/hashes>, <https://github.com/uuid-rs/uuid>, <https://github.com/gfx-rs/wgpu>, <https://github.com/zesterer/pollster>, and <https://github.com/slint-ui/slint> |
| License | `rusqlite`: MIT; SQLite core: public domain; `image`, `sha2`, `uuid`, and wgpu: MIT OR Apache-2.0; `pollster`: Apache-2.0/MIT; `rawler`: LGPL-2.1. Slint framework/runtime packages use GPL-3.0-only OR LicenseRef-Slint-Royalty-free-2.0 OR LicenseRef-Slint-Software-3.0; GPL-3.0-only is the chosen option. The expanded target-inclusive lockfile is an inventory, not a claim that every transitive obligation has been reviewed |
| Bundled material | `libsqlite3-sys` compiles the pinned SQLite 3.53.2 C amalgamation rather than using a host library. `rawler` compiles its separately reviewable camera definitions and decoder data. No new photo fixture, profile, model, font, or private corpus file is committed |
| Maintenance | SQLite and the direct Rust projects are established upstreams with authoritative releases. This source-level experiment does not approve a product support window or binary distribution |
| Security | RAW and raster codecs parse untrusted files; SQLite parses the project database; Slint/winit/font/window/GPU backends add native UI surfaces. Errors propagate, symlinks are skipped, cache writes use flushed temporary files plus atomic publication, incomplete scans cannot publish availability, and project worker/result queues/caches are bounded. Synthetic and unavailable records are gated before RAW decode. There is no sandbox, fuzzing claim, cache-corruption repair, multi-process writer policy, hostile-library-size limit, or surface/device-loss claim yet |
| Alternatives | A flat manifest was rejected because migration, indexed query, transactions, and culling durability are named questions. System SQLite reduces binary size but introduces host-version variance. Sidecar-only or database-BLOB previews complicate cache replacement. LibRaw remains the focused RAW alternative; narrower codec crates and demand-driven raster engines remain candidates when measured requirements justify them |
| Boundary | `catalog.rs` owns the one SQLite schema/migrations; `preview.rs` owns rawler/image extraction and encoded cache files; `thumbnail.rs` owns fixed workers and decoded pixels; `writer.rs` owns serialized background culling/exposure edits; `browser.rs` owns virtual-grid math and typed selection admission; the binary is an isolated adapter to durable `FrameSession`, `PreviewService`, and Slint/wgpu bridge contracts. Archive types do not enter durable processing crates. Project code contains no `unsafe` |
| Distribution | The bundled SQLite C code and LGPL rawler graph require exact target notice/source/relinking review before binaries are distributed. The committed lockfile is an inventory, not generated attribution or legal approval |
| Decision | Conditional disposable-spike use only. Promote no dependency or schema automatically; repeat malformed-input, concurrency, recovery, packaging, and alternatives review for a durable archive |

### Durable edit model and archive dependency review

| Field | Review |
|---|---|
| Package/component | Exact workspace requirements `rusqlite` 0.40.2 with `bundled` (locked `libsqlite3-sys` 0.38.2 compiling SQLite 3.53.2), `uuid` 1.24.1 with `v4`, `serde` 1.0.229 with `derive`, and `serde_json` 1.0.151; `sha2` 0.10.9 was already a durable dependency of `raw-loader`. The desktop test build additionally enables Slint's existing `renderer-software` feature as a dev-dependency for the headless panel check |
| Purpose | `develop-settings` serializes the versioned settings document and history snapshots (serde/serde_json) and hashes a render key (sha2). `catalog-sqlite` stores per-photo settings and bounded history transactionally (rusqlite) and assigns new photo ids (uuid) |
| Version policy | Exact workspace versions and the committed root lockfile. These are the same rusqlite/SQLite/uuid versions already reviewed for the archive spike, so the durable and spike graphs do not diverge. Updates require the settings round-trip, migration, persistence, and legacy-import tests plus license and advisory review |
| Upstream | <https://github.com/rusqlite/rusqlite>, <https://sqlite.org/>, <https://github.com/uuid-rs/uuid>, <https://github.com/serde-rs/serde>, <https://github.com/serde-rs/json>, and <https://github.com/RustCrypto/hashes> |
| License | `rusqlite`: MIT; SQLite core: public domain; `uuid`, `serde`, `serde_json`, and `sha2`: MIT OR Apache-2.0 |
| Bundled material | `libsqlite3-sys` compiles the SQLite C amalgamation into the binary instead of using a host library. No data set, profile, model, font, or fixture is added |
| Maintenance | SQLite, rusqlite, serde, serde_json, and uuid are established, actively maintained upstreams. This is not a product support-window commitment |
| Security | SQLite parses the project-owned archive file; serde_json parses settings documents from it. Settings decoding rejects newer schemas, unknown processes, and non-finite values and clamps out-of-range values; history is validated against its cursor; a newer archive component version is refused. Writes are single transactions with a busy timeout and WAL. There is no fuzzing claim, corruption repair, or multi-process writer policy yet. Project code contains no `unsafe` |
| Alternatives | A JSON or sidecar file per photo was rejected because history pruning and multi-photo saves need transactions, and the archive direction is already SQLite. System SQLite would add host-version variance. A binary encoding was rejected in favor of inspectable, migratable JSON for small settings documents. Hand-rolled serialization would duplicate serde without benefit |
| Boundary | Only `catalog-sqlite` depends on rusqlite and uuid; only `develop-settings` and `catalog-sqlite` see the JSON. Render crates receive validated `EditParameters`, never settings documents or archive types |
| Distribution | Bundled SQLite C code requires exact target notice generation before binaries are distributed. This record is not distribution approval |
| Decision | Conditional durable source-level use for develop state and history. The spike's archive schema and other spike dependencies are not promoted by this change |

### Durable library indexing dependency review

| Field | Review |
|---|---|
| Package/component | Exact workspace requirement `image` 0.25.10 with default features disabled and only `jpeg` enabled, used directly by `crates/library-index`; `sha2` 0.10.9 and the `catalog-sqlite`/`raw-loader` path crates are reused. `image` 0.25.10 was already compiled into every durable binary through `rawler` 0.7.2 (with more features), so no package is added to the root lockfile |
| Purpose | Area-average downscaling of a RAW file's embedded preview, JPEG encoding of the grid thumbnail into the cache directory, and decoding it for display. `sha2` hashes cache keys and the head/tail file fingerprint |
| Version policy | Exact workspace version matching the version `rawler` resolves, so the two uses cannot diverge. Updates require the library-index fixture tests plus license and advisory review |
| Upstream | <https://github.com/image-rs/image> (JPEG decode through `zune-jpeg`, encode in-crate) |
| License | `image`: MIT OR Apache-2.0; `zune-jpeg`: MIT OR Apache-2.0 OR Zlib |
| Bundled material | None. Thumbnails are written only to the caller's cache directory; no image, profile, or fixture is added |
| Maintenance | `image` is the established Rust imaging crate. This is not a product support-window commitment |
| Security | JPEG bytes come from untrusted RAW containers (via `rawler`, whose panics `raw-loader` contains) and from the project's own cache files; cache reads may fail and are regenerated. Decoded preview sizes are bounded by the container. No fuzzing claim. Project code contains no `unsafe` |
| Alternatives | `zune-jpeg` alone would need a separate encoder; `rawler` already decodes previews through `image`, so using it directly adds nothing. PNG/WebP thumbnails were rejected as larger or slower for photographic content |
| Boundary | Only `library-index` uses `image` directly; `rawler` types never leave `raw-loader` (previews arrive as project-owned `EmbeddedPreview` RGB8) |
| Distribution | Permissive notices must be generated with the rest of the graph before binaries are distributed. This record is not distribution approval |
| Decision | Conditional durable source-level use for thumbnail generation and display |

### Library folder picker dependency review

The asynchronous panels (#334) also directly use the existing `block2`
0.6.2 package (exact pin, MIT, <https://github.com/madsmtm/objc2>) and
enable `objc2-app-kit`'s `block2` feature. No package is added to the
resolved graph: Slint/winit already use this version. This is the same
maintained Objective-C binding family, with no bundled assets, network
access or new parser exposure. Its safe `RcBlock` owns the native
completion callback in `library/picker.rs`; the callback queues the
chosen path back to a main-thread future. The existing conditional
source-use decision and distribution-notice requirements apply. The
alternative synchronous `runModal` path is not safe inside winit event
handlers, including when started by a Slint timer.

| Field | Review |
|---|---|
| Package/component | Exact workspace requirements `objc2` 0.6.5 (default features off, `std`), `objc2-app-kit` 0.3.2 (default features off; `std`, `NSAccessibility`, `NSApplication`, `NSColor`, `NSEvent`, `NSOpenPanel`, `NSPanel`, `NSResponder`, `NSRunningApplication`, `NSSavePanel`, `NSView`, `NSWindow`, `NSWorkspace`, `objc2-core-foundation`), and `objc2-foundation` 0.3.2 (default features off; `std`, `NSFileManager`, `NSProcessInfo`, `NSString`, `NSURL`; `NSProcessInfo` is for the control channel, see below; `NSFileManager` (#316, a Cargo feature only, so no lockfile change) is for Move to Trash's `trashItemAtURL:resultingItemURL:error:`). They are direct dependencies of `apps/desktop` on macOS only. All three were already compiled into the desktop app at the same versions through Slint (`i-slint-backend-winit`, `i-slint-core`) and muda, so the root lockfile gains dependency edges but no packages. The listed AppKit features add the `NSOpenPanel`/`NSSavePanel` bindings to code that was already built. `NSEvent` (#53, already enabled by winit, so no lockfile change) lets culling read the Caps Lock state for auto-advance. `NSWorkspace` and `NSAccessibility` (#71, Cargo features only, so no lockfile change) read the system's Reduce Motion setting (`accessibilityDisplayShouldReduceMotion`), under which zooms jump instead of gliding. The desktop crate also uses the existing `library-index` path crate and, as a test-only dependency, the existing `image` 0.25.10 workspace requirement |
| Purpose | The native folder dialog (`NSOpenPanel` limited to directories) behind the Import sheet's **Choose Folder…** (#305; File ▸ Open Folder… in #48) |
| Version policy | Exact versions matching the ones Slint and muda resolve, so the graph keeps one copy of each. Update them together with Slint |
| Upstream | <https://github.com/madsmtm/objc2> |
| License | `objc2` 0.6.5: MIT; `objc2-foundation` 0.3.2: MIT; `objc2-app-kit` 0.3.2: Zlib OR Apache-2.0 OR MIT |
| Bundled material | None |
| Maintenance | `objc2` is the Objective-C binding family that winit, muda and wgpu's Metal path already rely on. This is not a product support-window commitment |
| Security | Calls only safe generated bindings on the main thread (`MainThreadMarker`). The picker's one `unsafe` is in `ns_window` (`library/picker.rs`): it casts winit's AppKit `ns_view` pointer to `&NSView` to find the app window a panel is a sheet on. That is sound because it runs on the main thread, inside the `with_winit_window` borrow that keeps the view alive, and `view.window()` returns a retained `NSWindow`, so nothing outlives the borrow. The dialog returns a path the user chose; the Library only reads it. Move to Trash (#316) only calls `trashItemAtURL:resultingItemURL:error:` on a file the archive knows, after checking it is a regular file of the recorded size; nothing is ever deleted, and a volume without a Trash is reported, not worked around |
| Alternatives | `rfd` would add a crate plus its own picker backends (and portal/GTK paths on Linux) to run the same `NSOpenPanel`. Slint 1.19 has no folder picker. Other platforms get a folder argument on the command line until a picker is reviewed for them |
| Boundary | Native picker calls stay in `apps/desktop/src/library/picker.rs`, behind asynchronous `pick_*` functions returning `Result<Option<PathBuf>, String>` |
| Distribution | Permissive notices must be generated with the rest of the graph before binaries are distributed. This record is not distribution approval |
| Decision | Conditional durable use on macOS for the Library's folder picker |

### Control channel dependency review

| Field | Review |
|---|---|
| Package/component | `i-slint-core` 1.19.1 (1.17.1 when reviewed) as an exact workspace requirement with default features off, now a direct dependency of `apps/desktop`. `png` 0.18.1 is now a direct dependency of `apps/desktop`, and `serde_json` 1.0.151 of `xtask`; both are existing workspace requirements. `objc2-foundation` 0.3.2 also gains its `NSProcessInfo` feature, which needs only `bitflags`, already one of its dependencies. All of these were already compiled into the desktop app (`i-slint-core` through `slint`, at the same version). The lockfile gains dependency edges but no packages |
| Purpose | `i-slint-core` lets the control channel (#30) walk the window's item tree. It reads the same accessibility properties a screen reader sees (role, label, `accessible-id`, value) and each item's window rectangle, so widgets have semantic ids without Slint debug information. `png` encodes the in-process screenshots. `serde_json` carries the protocol and the demo's client. `NSProcessInfo` activities keep a hidden app out of App Nap while the channel is open |
| Version policy | `i-slint-core` is pinned exactly to the `slint` version and must be updated with it. Its item-tree API is internal to Slint and may change in any release. The project uses it only in `apps/desktop/src/control/widgets.rs` |
| Upstream | <https://github.com/slint-ui/slint>, <https://github.com/image-rs/image-png>, <https://github.com/serde-rs/json>, <https://github.com/madsmtm/objc2> |
| License | As above; we use `i-slint-core` under the same GPL-3.0-only option as Slint |
| Bundled material | None |
| Maintenance | All four are already maintained as part of the existing graph |
| Security | The channel is off unless `--control DIR` or `LYSARKIV_CONTROL` is given, and never starts from the app bundle. It binds `127.0.0.1` only, on an OS-chosen port, and requires a 128-bit token, compared in constant time, from `DIR/control.json` (mode 0600). Requests are limited to four connections and 1 MiB per line, and every request has a bounded timeout. Screenshot names are plain file names inside `DIR`. Any local process that can read the user's files can read the token, so the channel is for development and testing only. It has one new `unsafe` call, `NSProcessInfo.endActivity` with the token from `beginActivity`, in `apps/desktop/src/window_chrome.rs` |
| Alternatives | `i-slint-backend-testing` (Slint's element search) needs Slint debug information (`SLINT_EMIT_DEBUG_INFO`). That information also turns off Slint's empty-rectangle optimisation, so the shipped item tree would change. OS accessibility (AXUIElement) or screen capture is not available to agent sessions, and a separate automation framework would add packages |
| Boundary | `apps/desktop/src/control/` and `keep_responsive` in `apps/desktop/src/window_chrome.rs` |
| Distribution | The channel is compiled into every build but stays dormant unless asked for. The bundle refuses it. This record is not distribution approval |
| Decision | Conditional durable use for development and test automation |

### Tiled Develop spike dependency review

| Field | Review |
|---|---|
| Package/component | Exact external dependencies `bytemuck` 1.25.2, `pollster` 1.0.1, wgpu 29.0.4, and `slint`/`slint-build` 1.17.1, plus project path dependencies `image-domain`, `raw-loader`, and `slint-render-bridge`. The path crates reuse the existing exact rawler 0.7.2 and Slint/wgpu graph. Slint defaults are disabled; direct runtime features remain `std`, `backend-winit`, `renderer-femtovg-wgpu`, `unstable-wgpu-29`, and `compat-1-2`. The standalone lockfile records 650 target-inclusive entries |
| Purpose | Prove physical-pixel full-resolution navigation, screen-density pyramid selection, explicit tile/margin identity, bounded visible-first scheduling and CPU/GPU caches, small RGBA32F tile composition, deterministic headless agreement, interactive Slint presentation, and honest measurement of the current whole-frame RAW source boundary |
| Version policy | Every direct requirement is exact and `spikes/tiled-develop/Cargo.lock` is committed. Updates require repeated geometry, cancellation/admission, cache-bound, generated 100.7 MP, GPU agreement, Slint import, RAW memory, license, advisory, and transitive review |
| Upstream | Existing authoritative sources recorded above: <https://github.com/dnglab/dnglab>, <https://github.com/gfx-rs/wgpu>, <https://github.com/zesterer/pollster>, <https://github.com/slint-ui/slint>, and <https://github.com/Lokathor/bytemuck> |
| License | `rawler`: LGPL-2.1; wgpu: MIT OR Apache-2.0; pollster: Apache-2.0/MIT; bytemuck: Zlib OR Apache-2.0 OR MIT; Slint framework/runtime: GPL-3.0-only OR LicenseRef-Slint-Royalty-free-2.0 OR LicenseRef-Slint-Software-3.0. GPL-3.0-only is the chosen option. The target-inclusive lockfile is an inventory, not legal approval |
| Bundled material | Reuses rawler camera definitions and the Slint/native backend graph already under review. The 100.7 MP source and WGSL are generated from project-authored arithmetic. No photo, profile, model, font, private original, screenshot, readback, tile cache, or derived image is added |
| Maintenance | Direct projects and versions are the same established upstreams accepted conditionally for existing source-level architecture evidence. This spike adds no product support or binary distribution decision |
| Security | rawler parses untrusted private/fixture RAFs and remains unsandboxed; wgpu/Slint add native GPU/window surfaces. The spike validates dimensions/rectangles/payload lengths, probes RGBA32F usage, keeps workers/queues/results/caches bounded, cancels obsolete work, and requires exact frame plus view admission before cache/display mutation. Device/surface loss, hostile dimensions, fuzzing, and cross-platform behavior remain open |
| Alternatives | One full-resolution RGBA32F texture is the rejected baseline. A monolithic atlas would remain bounded only with explicit slots but adds relocation/fragmentation complexity before viability is known. LibRaw, RawSpeed, libvips, and OpenImageIO remain focused source/large-raster comparison candidates when tested against the documented region/margin/cancellation/memory contract |
| Boundary | Pure geometry/planning has no Slint/wgpu/RAW dependency. `source.rs` owns lazy and whole-frame adapters; `scheduler.rs` owns fixed workers, exact generations, and CPU LRU; `gpu.rs` owns tile textures/composition/readback; `main.rs` alone coordinates CLI and Slint. Project code contains no unsafe |
| Distribution | Existing Slint choice, rawler LGPL obligations/data, native backend notices, and exact target packaging remain unresolved. The private evidence is local-only and contributes no distributable asset |
| Decision | Conditional disposable-spike use only. Continue the project-owned tiled navigation/display contract, but promote nothing automatically and replace or extend the RAW source capability before claiming scalable RAW memory |

### Region-capable RAW spike dependency review

| Field | Review |
|---|---|
| Package/component | System LibRaw 0.22.2, build-only `cc` 1.2.43 and `pkg-config` 0.3.32, `sha2` 0.10.9, and project path dependency `image-domain` |
| Purpose | Discover RAW metadata/full-half dimensions without unpack, retain one format mosaic, develop bounded cropbox regions, exercise decode/demosaic cancellation, and return exact project-owned scene-linear cores |
| Version policy | Build-time pkg-config and runtime checks require LibRaw 0.22.2; Cargo direct versions and the standalone lockfile are exact. Updates require repeated fixture checksums, seams, reduction, cancellation, memory, ABI, license, and packaging review |
| Upstream | <https://www.libraw.org/>, <https://github.com/LibRaw/LibRaw>, <https://github.com/rust-lang/cc-rs>, <https://github.com/rust-lang/pkg-config-rs>, and <https://github.com/RustCrypto/hashes> |
| License | LibRaw is dual CDDL-1.0 OR LGPL-2.1; no distribution choice is made. `cc`, `sha2`, and transitive Rust dependencies are permissive; exact target inventory remains in the lockfile |
| Bundled material | No LibRaw source, camera data, profile, media, screenshot, readback, or derived image is committed. The spike dynamically links the separately installed system library and reuses the three reviewed CC0 fixtures |
| Security | LibRaw parses untrusted native RAW input without sandboxing. The bridge catches exceptions, uses checked fixed-layout copies, serializes each instance, exposes only the documented fast cancel call concurrently, redacts private identifiers, and surfaces typed errors. Fuzzing, hostile allocation, ABI skew beyond exact version checks, and process isolation remain open |
| Alternatives | RawSpeed was rejected for this experiment because it supplies whole-mosaic unpack without regional demosaic. OpenImageIO was rejected because its RAW plugin delegates to LibRaw and would mix RAW evidence with general demand-driven raster behavior already isolated by PR #19 |
| Boundary | `native/libraw_bridge.cpp` is the only C++ boundary; `libraw_backend.rs` is the only unsafe Rust module. No native type, pointer, borrowed buffer, exception, or path-bearing private identifier escapes |
| Distribution | System-library discovery, CDDL/LGPL choice, relinking/source/notices, supported-platform packages, and ABI policy require review before any shipped binary |
| Decision | Disposable prototype only. Continue with LibRaw as the leading replacement candidate; do not promote until reduced-resolution, production quality, packaging, broader camera, and cross-platform gates pass |

### Binned draft spike dependency review

| Field | Review |
|---|---|
| Package/component | Exact external dependencies `libc` 0.2.189 and `png` 0.18.1, plus project path dependencies `image-domain` and `raw-loader` (which reuse the existing exact rawler 0.7.2 graph) |
| Purpose | `libc` reads `getrusage` process CPU time and peak RSS for the spike's per-process measurements; `png` writes optional local reference/binned/difference crops for visual review |
| Version policy | Direct requirements are exact and `spikes/binned-draft/Cargo.lock` is committed. Updates require repeated determinism, gate, timing, license, and advisory review |
| Upstream | <https://github.com/rust-lang/libc> and <https://github.com/image-rs/image-png> |
| License | `libc`: MIT OR Apache-2.0; `png`: MIT OR Apache-2.0; `rawler`: LGPL-2.1 as already recorded. The lockfile is an inventory, not legal approval |
| Bundled material | None. The spike reuses the three reviewed CC0 fixtures; crops are written only below ignored `target/` and are not committed |
| Security | rawler parses the reviewed fixtures as before; `png` only encodes project-generated pixels. The `getrusage` wrapper in `measure.rs` is the spike's only `unsafe` code |
| Alternatives | `/usr/bin/time` would not separate stages or cross-check checksums; the `image` crate would pull more codecs than one PNG encoder |
| Boundary | Spike-only. Durable crates do not depend on the spike; the only durable change is the read-only `raw-loader` mosaic/calibration accessor |
| Decision | Disposable prototype only. Promote nothing automatically |

### Zoom-level editing spike dependency review

| Field | Review |
|---|---|
| Package/component | Exact external dependencies wgpu 29.0.4, `pollster` 1.0.1, `bytemuck` 1.25.2 (`derive`), and `libc` 0.2.189, plus project path dependencies `image-domain`, `raw-loader`, and `viewport-renderer` |
| Purpose | Measure editing latency at fit/1:2/1:1 with a pre-edit level pyramid, stage-keyed GPU planes, and a final per-pixel pass; `libc` supplies `getrusage` for process CPU time and peak RSS |
| Version policy | Every direct requirement is exact and `spikes/zoom-edit/Cargo.lock` is committed. Updates require repeated stage-counter, agreement, consistency, and timing evidence |
| Upstream | Existing sources recorded above plus <https://github.com/rust-lang/libc> |
| License | wgpu and `libc`: MIT OR Apache-2.0; `pollster`: Apache-2.0/MIT; `bytemuck`: Zlib OR Apache-2.0 OR MIT; `rawler` (through `raw-loader`): LGPL-2.1 |
| Bundled material | None added. WGSL is project-authored; only the existing reviewed CC0 fixtures are read; no readback or derived image is committed |
| Maintenance | Same established upstreams already reviewed; `libc` is the Rust project's own platform binding crate |
| Security | rawler parses the fixture RAFs unsandboxed, as in the durable loader. The spike validates tile and region rectangles and keeps kernel radii below the fixed halo |
| Alternatives | Measuring RSS only externally with `/usr/bin/time` was also done, but cannot attribute peak memory to phases or give per-tick CPU time, which `std` does not expose |
| Boundary | `metrics.rs` holds the single `unsafe` block (`getrusage` into a zeroed struct). `gpu.rs` alone owns wgpu objects; `engine.rs` owns keys, caches, and presentation; `source.rs` owns the RAW boundary |
| Distribution | Source-level experiment only; no binary distribution |
| Decision | Conditional disposable-spike use only. Promote nothing automatically |

### Edit demo regional develop dependency review

| Field | Review |
|---|---|
| Package/component | A direct exact `rawler = "=0.7.2"` requirement in `spikes/edit-demo`, already in its graph through the `raw-loader` path dependency. No new crate enters the lockfile; only the direct edge is added |
| Purpose | Call rawler's public Bayer `PPGDemosaic`, `CFA` and `PixF32` on margin-expanded regions of the retained mosaic. A regional tile is then bit-identical with the whole-frame develop that `raw-loader` runs through rawler |
| Version policy | Exact, with `spikes/edit-demo/Cargo.lock` committed. The regional path depends on rawler internals (PPG reach, scaling, CFA shift) through public items, so any rawler update requires `--compare` to stay bit-exact on every reviewed fixture, for tiles at 1:1 and 1:2, seams and the proxy |
| Upstream | <https://github.com/dnglab/dnglab> (as already recorded) |
| License | `rawler`: LGPL-2.1, as already recorded for `raw-loader`; no distribution option is selected |
| Bundled material | None. The three reviewed CC0 fixtures are read; no readback, tile or derived image is committed |
| Security | rawler still parses the fixture RAWs unsandboxed. Region rectangles are validated against the developed frame and the interpolation rectangle; tile errors surface as events, not panics. `alloc_track.rs` adds the spike's only new `unsafe`, a `GlobalAlloc` impl that forwards every call to `System` and records sizes in atomics |
| Alternatives | LibRaw cropbox regions (`spikes/raw-region`) were rejected for this question: they use a different demosaic (no match with the current path), carry CDDL/LGPL packaging, and have a non-cancellable compressed-RAF unpack. A project-owned Bayer demosaic would also not match the whole-frame path |
| Boundary | `regional.rs` alone calls rawler directly; `loader.rs` selects regional or whole-frame sources; durable crates gain only the read-only `CfaMosaic::interpolation_rect()` accessor |
| Decision | Conditional disposable-spike use only. Promote nothing automatically |

### Durable raw-loader region and binning promotion review

| Field | Review |
|---|---|
| Package/component | No new package and no lockfile change. `crates/raw-loader` now also calls rawler 0.7.2's public `PPGDemosaic`, `CFA::shift`, `PixF32`, `Rect`/`Point`/`Dim2` on margin-expanded regions, the items the #36 spike proved |
| Purpose | `MosaicSource::develop_region` (regions bit-identical with the whole-frame develop) and `MosaicSource::bin` (binned coarse levels with a clip mask) from the retained `u16` mosaic, so callers never need a whole-frame RGB buffer |
| Version policy | rawler stays exact `=0.7.2`. The region path relies on PPG's reach (4 samples, covered by `BAYER_DEMOSAIC_MARGIN` = 8) and border handling, so any rawler update must keep `crates/raw-loader/tests/region.rs` at 0 differing values on every reviewed fixture, plus its seam, binning-gate and allocation tests |
| License | `rawler`: LGPL-2.1, as already recorded; the binary-distribution review is unchanged and still open |
| Bundled material | None. Tests read the three reviewed CC0 fixtures; nothing derived is committed |
| Security | No new parser surface: regions and bins read the already decoded mosaic. Rectangles and bin factors are validated and return `InvalidRegion`/`UnsupportedBinFactor`; the source validates that the developed rectangle lies inside the interpolation rectangle and the mosaic. The crate's library code still contains no `unsafe`; `tests/region_memory.rs` adds a test-only forwarding `GlobalAlloc` to bound the largest allocation |
| Alternatives | LibRaw cropbox regions (`spikes/raw-region`) use a different demosaic, add CDDL/LGPL native packaging, and do not cancel compressed RAF unpack. A project-owned Bayer demosaic would not match the current whole-frame output. Both remain comparison candidates, not adopted |
| Boundary | Only `raw-loader` calls rawler. `MosaicSource`, `PixelRect`, `CfaLayout`, `BinGrid`, `BinnedLevel` and `ClipMask` are project-owned; no rawler type is public |
| Decision | Accepted for durable source-level use behind `raw-loader`, with the same distribution conditions as the existing rawler record |

### Headless render CLI dependency review

Historical review: the CLI was removed in #503 at the Lysarkiv rename.
The desktop control channel still uses `png` for screenshots.

| Field | Review |
|---|---|
| Package/component | Exact workspace requirement `png` 0.18.1, plus project path dependencies `develop-settings`, `raw-loader` (rawler 0.7.2) and `render-core`. `render-core` (#62) depends on the project crates `develop-pyramid`, `develop-settings`, `image-domain`, `raw-loader` and `viewport-renderer` (wgpu 30.0.2 graph, compiled but unused at run time: only its CPU operators are called), and for export on `image` and `moxcms` (see the JPEG export review) |
| Purpose | `apps/render-cli` (`pwl render`, #31) writes renders of the durable develop path as PNG files for window-free checks, bug reports and behavioural tests |
| Version policy | Exact, through the committed root lockfile; `png` 0.18.1 was already resolved there through the Slint graph. Updates require the render tests to stay green |
| Upstream | <https://github.com/image-rs/image-png> |
| License | `png`: MIT OR Apache-2.0; other components as already recorded |
| Bundled material | None. Tests read the three reviewed CC0 fixtures and write only to the system temp directory; no render is committed |
| Security | `png` encodes project-generated pixels; the test decodes only the CLI's own output. rawler parses the input RAW unsandboxed, as in the desktop app. The CLI has no `unsafe` code. Arguments are validated: unknown controls, out-of-range values, malformed or out-of-frame crops and a zero size are errors |
| Alternatives | The `image` crate would add codecs the CLI does not need; the spike-only binned-draft writer is not a durable dependency |
| Boundary | The CLI and `render-core` compose durable crates only and depend on no spike; `render-core` has no `unsafe` code. `raw-loader` gains a project-owned `ExifOrientation` read from rawler's EXIF metadata; no rawler type crosses its boundary |
| Distribution | Source-level tool; no binary distribution |
| Decision | Conditional durable use for the render CLI |

### JPEG export dependency review

| Field | Review |
|---|---|
| Package/component | Exact workspace requirements `image` 0.25.10 (default features off, `jpeg` only) and `moxcms` 0.8.1 (default features off) in `crates/render-core`; `image` was also a dev-dependency of `apps/render-cli` until #503 removed it. The desktop app gains the `render-core` path dependency and, on macOS, a non-optional `libc` 0.2.189. The lockfile gains no package: `moxcms` 0.8.1 was already resolved through `image` |
| Purpose | `render_core::export` (#62): `image`'s `JpegEncoder` encodes the 8-bit sRGB render; `moxcms::ColorProfile::new_srgb().encode()` builds the embedded ICC profile once per process. The EXIF block is project-written (TIFF 6.0 / EXIF 2.32 structure) from `raw-loader`'s capture metadata; no metadata library is added |
| Version policy | Exact, through the committed root lockfile; updates require the export tests to stay green |
| Upstream | <https://github.com/image-rs/image> and <https://github.com/awxkee/moxcms> |
| License | `image`: MIT OR Apache-2.0; `moxcms`: BSD-3-Clause OR Apache-2.0 (and its `pxfm` dependency: BSD-3-Clause OR Apache-2.0), as already recorded for the image pipeline spike |
| Bundled material | None: the ICC profile is generated from the IEC 61966-2-1 primaries and transfer curve at run time. Tests read the three reviewed CC0 fixtures and write only to the system temp directory |
| Security | The encoder and the profile builder see only project-generated pixels and constants; exports are written through a hidden temporary file in the destination and renamed (hard-linked without replacing under `skip` and `number`, so an existing file is never clobbered). File-name templates reject path separators, `:`, control characters, unknown `{}` tokens and a leading `.` |
| Alternatives | `lcms2` (spike-only) adds native code for a fixed profile; a bundled `.icc` file adds a separately licensed asset. `mozjpeg` would encode smaller files but adds native code; `image`'s encoder quality at 90 was adequate on the fixtures and private photos, and the 1.1 s full-size GFX encode is a fifth of the export |
| Boundary | No `image` or `moxcms` type crosses `render_core::export`'s public API except the ICC profile as bytes. `render-core` has no `unsafe` code |
| Distribution | Permissive licences; regenerate notices before distributing binaries |
| Decision | Conditional durable use for JPEG export |

### Image pipeline spike dependency review

| Field | Review |
|---|---|
| Package/component | `image` 0.25.10 from the authoritative `image-rs/image` project, resolved through the committed Cargo lockfile |
| Purpose | Decode one project-authored JPEG fixture and encode its reproducible source pattern; using a real JPEG boundary answers the named spike question without adding RAW or native code |
| Version policy | Cargo requirement `0.25.8` with the lockfile currently pinning 0.25.10; update only with release, advisory, license, transitive, and repeatability review |
| Upstream | <https://github.com/image-rs/image> and crates.io |
| License | `image`: MIT OR Apache-2.0; `bytemuck`: Zlib OR Apache-2.0 OR MIT; `byteorder-lite`: Unlicense OR MIT; `moxcms`: BSD-3-Clause OR Apache-2.0; `num-traits`: MIT OR Apache-2.0; `pxfm`: BSD-3-Clause OR Apache-2.0; `zune-core` and `zune-jpeg`: MIT OR Apache-2.0 OR Zlib; build dependency `autocfg`: Apache-2.0 OR MIT |
| Bundled material | No profiles, photographs, fonts, models, databases, or third-party fixtures are added. The committed JPEG is generated from project-authored arithmetic pixels and documented separately |
| Maintenance | The resolved packages were available from their authoritative crates.io sources when the spike was built. This prototype record does not accept them for a shipped product |
| Security | JPEG is untrusted parser input. Decoder use is isolated behind `CpuPipeline::open_jpeg`; decode failures propagate as errors. The spike makes no broader malformed-input or fuzzing claim |
| Alternatives | A synthetic in-memory or PPM fixture avoided parsing but did not test the repository's stated JPEG boundary. A lower-level JPEG-only crate could reduce abstraction but would still require parser review; `image` provides a replaceable typed boundary and fixture encoder |
| Boundary | Default features are disabled; only `jpeg` is enabled. No dependency types escape the decoder function, and project processing uses owned domain types. Project code contains no `unsafe` |
| Distribution | The resolved licenses are permissive SPDX expressions, but notices and exact obligations must be regenerated and reviewed before distributing binaries |
| Decision | Conditional prototype use only. Reassess decoder security, transitive color-conversion code, performance, notices, and alternatives before promotion |

### RAW and color spike dependency review

| Field | Review |
|---|---|
| Package/component | `rawler` 0.7.2 from `dnglab/dnglab`, resolved through the committed spike lockfile |
| Purpose | Decode reviewed Nikon NEF (Z 50, #274), Pentax PEF and Fujifilm RAF inputs, expose camera metadata, scale/demosaic Bayer through rawler, and supply scaled X-Trans samples plus white-balance/calibration data to project-owned unclipped RGB conversion paths |
| Version policy | Exact `=0.7.2`; update only with fixture-reference, supported-camera-data, release, advisory, license, and transitive review |
| Upstream | <https://github.com/dnglab/dnglab>, crates.io checksum recorded by Cargo |
| License | LGPL-2.1 as declared by the crate and upstream license file |
| Bundled material | Approximately 15 MB of camera definitions and decoder data is compiled into the crate. It is treated as separately reviewable material even though upstream distributes it with the LGPL code |
| Maintenance | 0.7.2 was released 2026-02-26; upstream includes decoder tests and fuzz-oriented entry points, but this repository has not audited their coverage |
| Security | Parses untrusted camera files and uses memory mapping, compression, JPEG XL, TIFF-family, and vendor decoders. The durable boundary accepts only the extensions in the project's RAW registry (`photo_metadata::formats`), refuses Sigma X3F, Nikon film-scan NEFs, non-CFA (LinearRaw) layouts and frames over 500 megapixels before or around rawler (whose decoders panic on them; `inspect` contains panics), validates returned dimensions/data and X-Trans active-area bounds, converts failures to explicit errors, and does not route 6x6 CFA data through rawler's Bayer-only development branch. No sandbox or fuzzing claim is made |
| Alternatives | LibRaw offers broader established support but adds C/C++ FFI and CDDL/LGPL packaging choices. RawSpeed adds C++ and external camera XML. `rawloader` is narrower and older. Reimplementation was rejected |
| Boundary | Only `raw_adapter` owns a `rawler::RawImage`; dependency types do not escape. Project source contains no unsafe code |
| Distribution | Pure-Rust static linkage requires review of LGPL-2.1 source, notice, modification, and relinking obligations. No binary-distribution approval is granted |
| Decision | Conditional source-level durable use behind `raw-loader`. Reconsider LibRaw and the obligations/data provenance before binary distribution or broader RAW support |

| Field | Review |
|---|---|
| Package/component | `lcms2` 6.1.1 and `lcms2-sys` 4.0.7, wrapping Little CMS 2 |
| Purpose | Convert bounded scene-linear sRGB-primary/D65 floats to sRGB display and output bytes using a fixed relative-colorimetric intent |
| Version policy | Exact wrapper version; sys crate is lockfile-pinned. Re-run output references and native-link inspection for every update |
| Upstream | <https://github.com/kornelski/rust-lcms2>, <https://github.com/kornelski/rust-lcms2-sys>, and <https://www.littlecms.com/> |
| License | MIT for the Rust wrapper, sys crate, and Little CMS |
| Bundled material | `lcms2-sys` includes Little CMS 2.19 source as a static fallback. Profiles are created programmatically; no external ICC asset is committed |
| Maintenance | Rust bindings identify as actively developed; Little CMS is an established ICC engine |
| Security | ICC parsing is not exercised because the spike creates profiles in code. The adapter uses the safe wrapper and no project-authored unsafe code. Native implementation risk remains behind `color_adapter` |
| Alternatives | Handwritten matrix/transfer conversion would not answer the ICC viability question. Platform APIs would couple the spike to an OS. Other Rust color crates are not equivalent ICC engines |
| Boundary | Only `color_adapter` creates LCMS profiles and transforms. No handle or dependency type escapes |
| Distribution | The measured macOS binary dynamically linked `/opt/homebrew/opt/little-cms2/lib/liblcms2.2.dylib` from Homebrew Little CMS 2.19. Other systems may use the bundled static fallback; notices and packaging must match the actual mode |
| Decision | Conditional prototype use. Validate dynamic and bundled-static builds on supported targets before promotion |

| Field | Review |
|---|---|
| Package/component | `image` 0.25.10 with only JPEG enabled, and `sha2` 0.10.9 |
| Purpose | Encode/decode the bounded JPEG comparison and verify the reviewed fixture SHA-256 |
| Version policy | Exact direct versions and committed lockfile |
| Upstream/license | `image-rs/image` and RustCrypto hashes; both MIT OR Apache-2.0. The JPEG transitive expressions remain those recorded for the image-pipeline spike |
| Bundled material | No profiles, photographs, databases, or models beyond the separately reviewed RAW fixtures |
| Boundary | JPEG is isolated in `export`; SHA-256 is used in the self-checking binary before RAW decode |
| Decision | Conditional prototype reuse; no broader codec acceptance |

The lockfile resolves 150 target-inclusive runtime/build packages. Cargo
metadata reports one LGPL-2.1 package (`rawler`) and otherwise permissive
expressions: MIT, Apache-2.0, BSD-2-Clause, BSD-3-Clause, Zlib, Unlicense, 0BSD,
Unicode-3.0, CC0-1.0, MIT-0, and allowed combinations. Notable native or data
surfaces are `lcms2-sys`/Little CMS, `rawler` camera definitions, JPEG/JPEG XL
decoders, compression libraries, memory mapping, and platform support crates.
The committed lockfile is the exact package/version inventory; this summary is
prototype review evidence, not generated shipping attribution or legal advice.

### GPU viewport spike dependency review

| Field | Review |
|---|---|
| Package/component | `wgpu` 30.0.0 and its 30.0.0 `wgpu-core`, `wgpu-hal`, `wgpu-types`, `wgpu-naga-bridge`, `naga`, `naga-types`, and target dependency packages; `pollster` 1.0.1 |
| Purpose | Select a headless native adapter/device, validate `Rgba8Unorm` texture usages, parse project-authored WGSL, upload pixels, dispatch one exposure compute pass, copy/map results, and synchronously collect repeatable evidence |
| Version policy | Exact direct versions and committed spike lockfile. Update only with CPU/GPU agreement, shader validation, backend, license, advisory, and timing review |
| Upstream | <https://github.com/gfx-rs/wgpu>, <https://github.com/gfx-rs/naga>, and <https://github.com/zesterer/pollster> |
| License | `wgpu` family and Naga: MIT OR Apache-2.0; `pollster`: Apache-2.0/MIT. Cargo metadata over all 118 target-inclusive locked upstream packages reports 72 `MIT OR Apache-2.0`, 13 MIT, 8 `Zlib OR Apache-2.0 OR MIT`, 8 `Apache-2.0 OR MIT`, 5 Apache-2.0, 2 Zlib, 2 MIT/Apache-2.0, 2 `MIT OR Apache-2.0 OR Zlib`, 2 `BSD-2-Clause OR Apache-2.0 OR MIT`, 2 Apache-2.0/MIT, 1 ISC, and 1 `(MIT OR Apache-2.0) AND Unicode-3.0`; no missing license expression was reported |
| Bundled material | No third-party shader, image, profile, model, font, database, or windowing asset. WGSL and generated RGBA fixture arithmetic are project-authored |
| Maintenance | wgpu 30.0.0 was the current crates.io release when measured. This record does not approve a shipping support window |
| Security | WGSL parsing and native GPU driver interaction cross complex upstream boundaries. Shader text is compile-time project input rather than untrusted input. Adapter, device, format, GPU allocation, validation, polling, and map failures are surfaced. Device-loss recovery, denial-of-service limits, and driver advisories remain unreviewed |
| Alternatives | CPU-only code cannot answer GPU agreement or transfer-cost questions. Direct Metal/Vulkan/DX12 code would multiply unsafe and platform boundaries. A render pass would add presentation concerns; one compute pass is the smallest headless experiment |
| Boundary | `gpu.rs` is the only project module that owns wgpu objects. `ViewportRenderer` exposes only project types and has no Slint dependency. Project source contains no unsafe; `wgpu-hal` and platform bindings contain the upstream native/unsafe implementation |
| Backend/native implications | Direct features enable native Metal, Vulkan, DX12, and GLES plus WGSL; browser WebGPU is disabled. The lockfile therefore includes target-specific Objective-C/Metal, Ash/Vulkan, GPU allocator, EGL/GL, Android, Windows, and WebAssembly support crates even when they are not linked on macOS. The measured arm64 binary used Apple system Metal, QuartzCore, CoreGraphics, Foundation, CoreFoundation, Objective-C, `libSystem`, and `libiconv` components |
| Distribution | All declared crate expressions are permissive, but exact notices and target-specific linked components must be regenerated per shipped target. OS graphics APIs and drivers are system components with platform terms. No binary-distribution approval is granted |
| Decision | Conditional prototype use. Continue with a replaceable project-owned renderer boundary; validate Vulkan, DX12, and GLES, device loss, notice generation, retained textures, and Slint integration before promotion |

### Slint / wgpu viewport integration dependency review

| Field | Review |
|---|---|
| Package/component | `slint` 1.19.1, `slint-build` 1.19.1, Slint's locked 1.19.1 internal runtime/compiler/backend crates, `wgpu` family 30.0.2, and `pollster` 1.0.1 (reviewed on Slint 1.17.1 and wgpu 29.0.4; moved to Slint 1.19.1 and wgpu 30.0.2 in #338) |
| Purpose | Create a native winit/Slint window, obtain Slint's exact device and queue through `RenderingNotifier`, upload one RAW-derived source, render immutable exposure results, import them through `Image::try_from`, and run deterministic headless agreement tests |
| Version policy | Exact direct versions and committed root lockfile. Slint 1.19.1 exposes import only behind an unstable wgpu-major feature (`unstable-wgpu-29` or `unstable-wgpu-30`). The project uses `unstable-wgpu-30` with wgpu 30.0.2, the version Slint's FemtoVG renderer uses, so the graph holds one wgpu and project textures are Slint's own type. Update only with texture-import, fixture-agreement, surface/backend, license, and visual evidence |
| Upstream | <https://github.com/slint-ui/slint>, <https://github.com/gfx-rs/wgpu>, <https://github.com/femtovg/femtovg>, <https://github.com/rust-windowing/winit>, and <https://github.com/zesterer/pollster> |
| License | Fifteen locked Slint framework/runtime packages declare `GPL-3.0-only OR LicenseRef-Slint-Royalty-free-2.0 OR LicenseRef-Slint-Software-3.0`; the royalty-free option excludes embedded systems and includes disclosure conditions. wgpu 30.0.2 is MIT OR Apache-2.0; pollster is Apache-2.0/MIT. At the Slint 1.19.1 upgrade (#338) the root lockfile holds 603 upstream packages, all targets. Apart from the Slint packages and the separately reviewed `rawler` (LGPL-2.1), they report recognized permissive or Unicode expressions, including two optional target packages with `MIT OR Apache-2.0 OR LGPL-2.1-or-later`; no upstream package lacks a Cargo license expression |
| Selected Slint option | GPL-3.0-only for distribution with the app. This is a source/local durable slice; meet the applicable source and notice obligations and review the intended platforms before distributing binaries |
| Features | Slint defaults disabled; enabled `std`, `backend-winit`, `renderer-femtovg-wgpu`, `unstable-wgpu-30`, `compat-1-2`. Direct wgpu defaults disabled with `std`, `parking_lot`, `dx12`, `metal`, `gles`, `vulkan`, `wgsl`; however Slint's FemtoVG wgpu dependency enables wgpu defaults transitively, including WebGPU in the target-inclusive graph |
| Bundled material | The only third-party image is the separately reviewed CC0 PEF. No third-party shader, icon, font, profile, model, or database is added. Slint compiler/runtime dependencies include format, SVG, text, and system-font implementations; exact package inventory is the lockfile. Durable WGSL is project-authored |
| Security | Project shader text is compile-time trusted input. Native window, font, clipboard/menu, WGPU validation, and GPU driver boundaries are complex upstream surfaces. Dimensions/transforms are validated; texture format/usage import errors, device/adapter/format/poll/map errors, Slint backend/run errors, and stale identity rejection are explicit. Surface/device-loss recovery and hostile font/image parsing are not established |
| Alternatives | CPU `SharedPixelBuffer` would require a pixel buffer plus renderer upload and was rejected as the primary path; it remains only a conceptual baseline. A device from a different wgpu major than Slint's cannot share Slint's typed texture. Direct Metal/OpenGL child surfaces would add unsafe platform ownership and compositing complexity. Slint's supported wgpu texture import is the narrowest honest integration |
| Boundary | `slint-render-bridge` owns unstable Slint setup/import; `viewport-renderer` owns wgpu resources; `raw-loader` owns rawler; domain and admission remain independent. Each result owns an immutable output texture. Project code contains no `unsafe` |
| Copy path | One-time source preparation expands RGB f32 to RGBA32F on the worker, deterministically fits oversized sources without clamping, and performs one CPU-to-GPU upload. Each edit writes one 32-byte uniform and one fresh render target; handle import adds no CPU pixels or explicit texture copy, and Slint performs normal GPU sampling/composition. Tests alone add texture-to-buffer copy/map |
| Backend/native implications | Slint/winit owns window creation and the WGPU surface; on measured macOS the code requests Metal and Slint presents through its surface/CAMetalLayer path. With Slint 1.19.1 the desktop binary dynamically links Apple AppKit, ApplicationServices, Carbon, ColorSync, CoreFoundation, CoreGraphics, CoreServices, CoreText, CoreVideo, DiskArbitration, Foundation, Metal, QuartzCore, Objective-C, `libSystem`, and `libiconv` (on Slint 1.17.1 it also linked Accessibility, CloudKit, CoreData, and CoreImage). Target-inclusive dependencies add Wayland/X11/Vulkan/GLES, Windows/DX12, Android, and WebAssembly/WebGPU surfaces |
| Distribution | Generate exact target notices and review Slint's selected license/disclosure requirements, optional LGPL expressions, window-system components, and OS graphics terms before any binary distribution. This record is not distribution approval |
| Decision | Conditional durable source-level use. Keep the shared-device project boundary, but require a wgpu-major policy, real visible multi-platform runs, surface/device-loss behavior, dependency reduction, and compliance with Slint's GPL-3.0 distribution obligations before binary distribution |

### Lightroom catalog import dependency review

| Field | Review |
|---|---|
| Package/component | Exact workspace requirement `miniz_oxide` =0.8.9 (default features off; `with-alloc`), plus the existing `rusqlite` 0.40.2 with bundled SQLite and `serde_json`, in the new durable crate `crates/lightroom-import` (#185) |
| Purpose | Lightroom Classic stores each image's XMP packet zlib-compressed behind a 4-byte length; the title is only there. `miniz_oxide::inflate::decompress_to_vec_zlib_with_limit` inflates it with a size cap; `compress_to_vec_zlib` writes the synthetic test catalog's packets |
| Version policy | The exact version already resolved in the root lockfile through `flate2`, `png` and `backtrace`, so the graph keeps one copy; update with them |
| Upstream | <https://github.com/Frommi/miniz_oxide> |
| License | MIT OR Zlib OR Apache-2.0 |
| Bundled material | None |
| Maintenance | Widely used pure-Rust deflate implementation behind `flate2` and `png`. This is not a product support-window commitment |
| Security | Input is a user-chosen archive; decompression is limited (4 MiB per packet) and a malformed packet only loses that image's title. The project code has no `unsafe` |
| Alternatives | `flate2` would add a wrapper crate for one call; a project-written inflater would be new untrusted parser code. Shelling out to `sqlite3`/`zlib` tools is not portable |
| Boundary | Only `crates/lightroom-import/src/xmp.rs` uses it |
| Distribution | Permissive notices must be generated with the rest of the graph before binaries are distributed. This record is not distribution approval |
| Decision | Conditional durable use for the Lightroom catalog import |

### Film simulation review

The findings of #336 (`docs/design/film-simulation.md`, section 6), recorded when the first film data landed (#476). This covers the data. The film crate (#477) gets its own entry when it lands. Not legal advice.

| Field | Review |
|---|---|
| Package/component | Film packs in the private repository `lysarkiv/film-profiles`: `starter-1.0.0` (5 films, 2 papers, the Arctic 2026 (beta04) table), `spektrafilm-1.0.0` (spektrafilm's 31 profiles) and `negs-stocks-0.22.1` (the 90 profiles Negs ships). Sources: spektrafilm `experimental` at `28bf883e1672e884307edc75852549376e13644e`, Negs tag `v0.22.1` (`f822008fb2a87f85e8ffcb58d3c22fcba6b16f4a`), Athanor at `64ce7c0313ecce074afcf529a268c5d8192e42fc` |
| Purpose | Film and paper profiles, DIR coupler and grain presets, neutral print filters, enlarger filter curves and spectral tables for the film model |
| Version policy | Every file is pinned by commit and SHA-256 in the pack's `SOURCES.toml`. A pack changes only with a new version and a `CHANGELOG.txt` entry. Nothing is bundled into the app build, and builds need no network. Bundling the starter pack at a fixed version, checked by its SHA-256, is a later issue, before the app goes public |
| Upstream | <https://github.com/andreavolpato/spektrafilm>, <https://github.com/noahhaasis/negs>, <https://github.com/alchemy-color/athanor>, and Fotufilm (<https://fotufilm.com>, through Negs's conversions) |
| License | Data: CC-BY-SA-4.0 for the profiles, presets and neutral print filters; the enlarger filter curves and the Arctic and Mallett tables are not confirmed (see Bundled material). spektrafilm's `SPEKTRAFILM_LICENSE.txt` (CC BY-SA 4.0 with a "Preamble v1.1") covers the profiles and their direct derivatives, LUTs included. Fotufilm's profiles and Negs's conversions of them are CC BY-SA 4.0 (`FOTUFILM_LICENSE.txt`). Athanor's tables are CC BY-SA 4.0 (`LICENSE-DATA.md`). Code, for the record: spektrafilm and spektrafilm-rs are GPL-3.0-only (spektrafilm's `CITATION.cff` says GPL-3.0-or-later, which conflicts with its README; we follow the README), Negs is GPL-3.0-only, Fotufilm's code is Apache-2.0. We copy no code from Negs or spektrafilm-rs |
| Bundled material | Not confirmed: Arctic 2026 (beta04) and Mallett 2019 have no licence line of their own. spektrafilm's README says its "JSON profiles and LUTs" are CC BY-SA 4.0, which may cover them, and Negs ships them that way, but the licence file names only the profiles and their derivatives. The enlarger filter curves (Schott KG3, a Canon lens, Thorlabs dichroics) are manufacturers' measured curves, as collected in spektrafilm's data folder, and no licence covers them clearly. The packs' `SOURCES.toml` marks these files `licence = "NOASSERTION"` with a `licence_note`, and the courtesy note asks Andrea Volpato about both. These files are fine for our own private use and testing; their licence must be confirmed (or the files replaced) before any public release.. Some Negs profiles are prepared from manufacturers' datasheets and say "Measurement data (c)" the maker in their copyright line. The Hanatos 2025 table has no stated licence and is in no pack; a user can add it from a file for their own use |
| Maintenance | spektrafilm is actively developed by one author; its profile layout changes without the profile `version` changing (Negs 0.22.1 fixed an axis order). We pin one commit and our loader checks shapes. No support is expected from any upstream |
| Security | Packs and added files are untrusted input. The loader (#477) parses with limits (2 MB per profile, 16 MB per table, finite numbers only, no allocation before the size is known), refuses unknown data fields and is fuzzed. A pack is refused if a file is not in `SOURCES.toml` or its SHA-256 differs |
| Alternatives | Fotufilm's profiles directly (Negs already did the fitting to spektrafilm's model); the Hanatos table (no licence; spektrafilm's filters were tuned with it, so the starter pack's filters were solved again for Arctic instead); bundling data in the app build (deferred, see Version policy) |
| Boundary | The film crate reads the data; the app's pack installer (#481) copies a pack into the app's data folder and checks it. No profile data is committed to this repository; small test vectors derived from the profiles may be, with the CC BY-SA credit |
| Distribution | Keep every upstream licence file unchanged, record changes in `CHANGELOG.txt`, and credit "spektrafilm by Andrea Volpato, https://github.com/andreavolpato/spektrafilm, Licensed CC BY-SA 4.0" (and "Modified by …" when changed) on every copy and in the app's credits; credit Fotufilm, Negs and Athanor the same way. spektrafilm's preamble also asks, beyond the licence: don't use "spektrafilm" or the author's name in product branding without asking (a factual "uses spektrafilm profiles" is welcome), don't sell the LUTs as a pack, don't train commercial AI models on them. Film names only describe stocks: no logos, no suggestion of endorsement. Rendered photos carry no obligation. An exported film LUT would be a direct derivative: CC BY-SA 4.0 with the credit lines in its header |
| Decision | Conditional. Fine for development and for packs a user installs. Before the app goes public: send the courtesy notes to Andrea Volpato (crate name, the tables' and filter curves' licence, optionally "or later") and Noah Haasis, and confirm the tables' and filter curves' licence (or replace the files) before the starter pack is bundled or any pack is made public |

### Film pack ZIP reader

| Field | Review |
|---|---|
| Package/component | `zip` 4.6.1 from [zip-rs](https://github.com/zip-rs/zip2); pinned exactly, only `deflate-flate2` enabled |
| Purpose | Read locally chosen ZIP packs without a platform unzip tool; installed folders don't need the reader |
| License and bundled material | MIT; the app bundles no film data |
| Maintenance and security | Use the upstream issue tracker and RustSec advisories when updating. The app accepts one relative root, regular files only, and bounds entry count and uncompressed size before passing the bytes to the film loader. The reader never extracts a user ZIP to disk |
| Alternatives and boundary | A system unzip tool would add a platform dependency and duplicate path policy. ZIP handling stays in the desktop film pack reader; no archive handle leaves it |
| Decision | Use for user-installed film packs only |

## Updating dependencies

A dependency update should include:

- release and security notes for material changes;
- changed license or notice files;
- changes to bundled data or generated artifacts;
- relevant compatibility and performance tests;
- updated lockfiles and attribution output;
- review of newly introduced transitive dependencies.

## Removal and replacement

Design adapters so a dependency can be replaced when it becomes unmaintained, insecure, incompatible, or unsuitable. Remove unused dependencies promptly and update attribution and technology records accordingly.
