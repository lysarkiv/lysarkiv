# Development

How to build, test, bundle and measure Lysarkiv. For using the
app, see the [user guide](user-guide.md); for the architecture, see the
[technical direction](technical-direction.md).

## Build, run and test

For shared-Mac verify scripts, use the repository's
[health preflight and per-phase watchdog](tech/verify-health.md) before
tests, corpus checks and the control demo.

You need macOS, a recent stable Rust (edition 2024) and Git.

```sh
# Develop one RAW file (the reviewed Pentax fixture without a path):
cargo run --release --locked -p photo-workflow-desktop -- \
  fixtures/raw/pentax-k10d-iso100.pef

# Open a folder in the Library with a throwaway archive:
cargo run --release --locked -p photo-workflow-desktop -- \
  --catalog /tmp/try.sqlite3 fixtures/raw

# The command-line options:
cargo run --release --locked -p photo-workflow-desktop -- --help

# Formatting and the tests:
cargo fmt --check
cargo test --release --locked -q --workspace --no-fail-fast
```

### Desktop build units

The desktop has three Rust compilation boundaries:

- `crates/desktop-ui` (`photo-workflow-desktop-ui`) owns the Slint sources,
  icon generator and build script. Its generated code is compiled once per
  profile and dependency feature set, then reused by the app and tests.
  Rust-only app changes do not rerun the Slint compiler or rebuild this crate.
  It is the largest compile: rustc needs about 0.13–0.15 GB per MB of
  generated code. Dev, test and `demo` builds compile it without debug
  info, which saves about 1.5 GB at that peak; backtraces still name its
  functions. `generated_ui_checks` fails when the generated module
  passes its size or `if`/`for` body limit; its comment lists what makes the
  code grow (#338).
- `apps/desktop/src/lib.rs` holds the app logic and its private unit tests.
  `src/main.rs` only calls the library entry point. The library's unit-test
  build does not include another copy of the generated UI.
- `apps/desktop/tests/checks.rs` is an integration-test crate. Its
  `ui_check/` modules use the app library and the same generated UI.
  Existing fully qualified test names and filters are unchanged.

The headless hooks (synthetic photos and profiles, pinned motion) are plain
library functions that do nothing until a check calls them. Test mode
(isolated preferences, no Trash, no browser or Finder) is a runtime switch,
`photo_workflow_desktop::test_support::enable()`, which `tests/checks.rs`
turns on as its binary loads. It does this with a constructor in the init
section on macOS, Linux and Android (ELF) and Windows; other targets fail to
compile. The check wrapper, `Harness::start` and the `test_mode_is_on` test
assert that test mode is on. There is no Cargo feature for it, so the app
binary that `cargo test` builds behaves like the shipped one.
`diagnostics-overlay` stays on `photo-workflow-desktop`.

```sh
cargo test --release --locked -p photo-workflow-desktop --test checks
cargo test --release --locked -p photo-workflow-desktop white_balance_pick
cargo clippy --workspace --all-targets -- -D warnings
cargo clippy -p photo-workflow-desktop --all-targets \
  --features diagnostics-overlay -- -D warnings
```

For build measurements, use Cargo's `--timings` report to separate generated
UI work from app logic, and sample the RSS of `rustc` and `clippy-driver`
processes belonging to this checkout about every two seconds. Report both
the largest single process and the simultaneous compiler total: they are
different limits. Warm a profile first, then make a one-line Rust-only
change in the app library and measure the rebuild, checking that the UI
crate stays fresh. A generated icon file can cause one extra build-script
run just after its first creation; a second no-op build should be cached.
The extracted UI is still a large compilation unit; isolation removes its
duplicate test compile but does not by itself bring its peak below 3 GB.

The reviewed fixtures are the Pentax K10D PEF (Bayer), the Fujifilm X-Pro2
RAF (X-Trans), the Fujifilm GFX 50R RAF (Bayer), the Nikon Z 50's 12-
and 14-bit lossless NEFs (Bayer), and the Canon EOS 5D Mark II's and EOS 5D's
CR2s (Bayer); see [their provenance](../fixtures/raw/README.md). The Canon
EOS 10D's CRW and the Apple iPhone 16 Pro Max's ProRAW DNG (LinearRaw,
#279) are Opens-tier fixtures.

`cargo xtask raw-corpus` checks a wider set of CC0 files from the DNGLab
RawDB, listed with their sha256 in `xtask/raw-corpus.json`, without
committing them. It downloads each file once into
`~/Library/Caches/pwl-raw-corpus` (or `$PWL_RAW_CORPUS_CACHE`; `--cache DIR`),
verifies its sha256, and for each file reports the tier, the preview size,
the decode time and a binned develop's mean, failing if a tier or refusal
differs from the manifest's `expect` or a `validated` entry's full
process-4 develop differs from its `develop` pin (dimensions and checksum). `--also LIST` adds local files (one
path per line, relative to the list; never copied or uploaded) for the same
report, failing on an error other than a clean refusal, `--only TEXT`
filters by name, `--offline` uses the cache alone, and the JSON summary goes
to `target/raw-corpus/summary.json` (`--out FILE`). Files are fetched by sha256 from
mirrors first (`--source BASE`, repeatable, then `$PWL_RAW_CORPUS_SOURCE`,
then the manifest's `mirrors`; each holds `{base}/{sha256}.{ext}`), then
from RawDB, waiting out a rate limit's `Retry-After` and retrying
connection errors within 15 minutes of wall-clock time per file.
Only CC0 files belong in the manifest; a body is promoted to Validated
either by committing one as a fixture with a pinned develop, or by pinning
its corpus entry's develop (#281). A cold run downloads 24 files (453 MB);
a cached one takes about 25 s.

`photo-workflow-desktop --commands` prints every command (id, label, menu,
keys and parameters) as JSON; see [Desktop
commands](tech/desktop-commands.md#desktop-commands-32).

The [User Guide](user-guide.md) and [Technical direction](technical-direction.md)
are indexes into `docs/guide/` and `docs/tech/`. Put new prose in its topic
and link the topic from the index. Run `cargo xtask docs-tables` after
changing a menu or control method; `cargo xtask docs-tables --check` checks
both tables without writing. `cargo xtask help-html` renders all indexed
guide topics as one offline page with a separate shortcuts page.

## Library schema versions

When starting a lane that needs a library schema migration, the
orchestrator assigns it the next unused version. Use that number in the
migration list and `LIBRARY_COMPONENT_VERSION` in
[`crates/catalog-sqlite/src/schema.rs`](../crates/catalog-sqlite/src/schema.rs).
If more than one migration is in flight, land them in version order and
recheck the assignment after rebasing. Do not have two lanes independently
pick the next number from `main`.

## macOS app for local testing

One command builds the desktop app in release mode and wraps it in an unsigned
`target/bundle/Lysarkiv.app` with the Lysarkiv icon and
the workspace version (`CFBundleShortVersionString`) and git hash
(`CFBundleVersion`, with `-dirty` for uncommitted changes) in its `Info.plist`:

```sh
cargo xtask bundle-mac             # build target/bundle/Lysarkiv.app
cargo xtask bundle-mac --install   # also replace ~/Applications/Lysarkiv.app
open "target/bundle/Lysarkiv.app"
```

Use `LYSARKIV_DATA_DIR=/path/to/scratch` for an isolated catalog and app
data root. This also bypasses the macOS rename migration. The desktop
and developer tools prefer `LYSARKIV_*` variables and still accept the
matching `PHOTO_WORKFLOW_*` names for existing scripts.

The bundle holds, besides the app:

- `Contents/Resources/AppIcon.icns`, the Finder and Dock icon. The packager
  renders [`apps/desktop/assets/icon/lysarkiv.svg`](../apps/desktop/assets/icon/lysarkiv.svg)
  at macOS icon sizes (16–1024 px) using `resvg`. No generated icon files
  are checked in.
- `Contents/MacOS/pwl`, the command line tool (below), built in its own
  release `cargo build` of `photo-workflow-render-cli`. **Help ▸ Command
  Line Tool…** shows its path and links it as `~/.local/bin/pwl` (a
  symbolic link, so it follows a rebuilt bundle; never with `sudo`, and
  never over a file that is not a link).
- `Contents/Resources/Help`, the User Guide rendered from
  `docs/user-guide.md` to HTML (with GitHub's heading anchors, the images
  in `docs/img`, and links to other repository files pointing at GitHub),
  plus its Keyboard shortcuts section on a page of its own. The **Help**
  menu opens them in the default browser, offline. A build that is not a
  bundle opens `docs/user-guide.md` instead. `cargo xtask help-html [DIR]`
  renders the same pages (into `target/help` by default) to preview them.
- `Contents/Resources/Licenses/Inter-OFL.txt`, the SIL Open Font License
  of the Inter fonts the app embeds (#264).
- `Contents/Resources/Licenses/Phosphor-MIT.txt`, the MIT License of the
  Phosphor icons the app embeds (#264).

Arguments after `--` go to the app's `cargo build`, for example
`cargo xtask bundle-mac -- --features diagnostics-overlay`. To install by hand,
copy the bundle with `ditto "target/bundle/Lysarkiv.app"
"$HOME/Applications/Lysarkiv.app"` after removing any older copy.

Launched from Finder, the app opens the Library: choose **File ▸ Import
Photos…** to bring in a card or folder. It never reaches back into the source checkout
for the fixture. To open a RAW file or a folder through the bundle, pass it as
an argument:

```sh
open -a "Lysarkiv" --args "$PWD/fixtures/raw/pentax-k10d-iso100.pef"
```

A bundled launch appends its output, warnings, errors and panics to
`~/Library/Logs/Lysarkiv/lysarkiv.log` (one
`--- launch` header per run, rotated to `.log.1` past 8 MB); open it in
Console.app or `tail -f` it.

The app is not signed with a Developer ID or notarized. A bundle built on the
same Mac is not quarantined and opens with a double-click. A copy that arrives
by download, AirDrop or another machine is quarantined by Gatekeeper; either
Control-click it in Finder and choose **Open** (on macOS 15 and later, try to
open it once and then choose **Open Anyway** in System Settings → Privacy &
Security), or clear the attribute:

```sh
xattr -dr com.apple.quarantine "$HOME/Applications/Lysarkiv.app"
```

Each rebuild changes the ad-hoc code signature, so macOS may ask again for
folder access. The bundle is for local use only: distributing binaries stays
blocked until the Slint and rawler obligations in the
[dependency policy](legal/dependency-policy.md) are resolved.

## Headless rendering: `pwl`

A headless CLI renders the same develop as the app (the RAW develop with
the photo's settings, the base tone curve and sRGB display) through
`crates/render-core`, the shared final-render path, to a PNG, with fit, 1:1
crop, EXIF orientation and the crop and straighten settings, for
window-free checks and reproducible bug reports. `pwl export` writes the
same pixels as sRGB JPEGs with an embedded sRGB ICC profile and minimal
EXIF, as the app's **File ▸ Export…** does. See
[`apps/render-cli`](../apps/render-cli/README.md):

The bundle ships it as `Contents/MacOS/pwl`; a build of the workspace puts
it in `target/<profile>/pwl`, beside the app, where **Help ▸ Command Line
Tool…** finds it too. `pwl --help` lists the commands, and
`pwl <command> --help` (`render`, `export`, `presets`) a command's options.
`pwl presets import` reads each file's format from its content, as the
app's **Import Presets…** does.

```sh
cargo run --release --locked -p photo-workflow-render-cli -- render \
  fixtures/raw/pentax-k10d-iso100.pef --set exposure=0.5 --size 2048 -o /tmp/k10d.png
cargo run --release --locked -p photo-workflow-render-cli -- export \
  fixtures/raw/pentax-k10d-iso100.pef --size 2048 --quality 90 -d /tmp/pwl-export
```

`pwl render` and `pwl export` can take `--catalog ARCHIVE_PATH` to read
the current version of each original already in that archive. With it,
`pwl export --name '{original}-{version}'` uses the saved version name.
The archive is read-only and develop overrides such as `--set` are not
accepted in this mode. Without `--catalog` these commands work on files
alone as before.

## Control channel and screenshots

`--control DIR` (or `LYSARKIV_CONTROL=DIR`) opens a loopback control
channel for scripts and agents: JSON lines on a port written, with a token,
to `DIR/control.json`. It runs commands, lists widgets and clicks or drags
them by id, reports render status and timings, and saves settled
screenshots rendered in-process to `DIR`, even when the window is hidden.
It is off unless asked for, and the app bundle never opens it.
`cargo xtask control-demo` drives the app through it step by step. See
[Control channel](tech/control-channel.md#control-channel-30). The demo
builds the app and `pwl` with the `demo` profile (#312) into
`target/demo`: optimised like `release`, so full-size renders take
seconds, but with debug assertions, overflow checks and line-level
backtraces. `--debug` builds and runs the unoptimised debug build in
`target/debug` instead, as before #312 (several times slower; the full
demo took about an hour). As each step ends the demo prints
`step NAME: SECONDS s` (a Develop sub-step as `03 develop/NAME`), and at
the end a table of the steps, longest first, with their share of the run.
With `LYSARKIV_NO_OPEN` set (the demo sets it), the **Help** menu records
the page it would open (`ui.inspect`'s `help.last_opened`) instead of
opening a browser; `ui.inspect`'s `problem` is the problem banner's
message, or null.

The README's screenshots in [`docs/img`](img) were taken this way, on
copies of the author's own photos in a folder named `Photos/City walks`,
at 1000 × 560 (Library) and 1280 × 800 (Loupe and Develop) logical
pixels, and saved as JPEGs at half the Retina resolution. The status
chip at the top left of the Loupe and Develop viewports, which then also
showed the frame's identity, has no switch, so for these shots it was
hidden with a local, uncommitted `visible: false;` on `StatusLine` in
`crates/desktop-ui/ui/develop-viewport.slint`. It now shows only the edit
summary, and nothing for an unedited photo (#314); the frame's image,
revision and sequence are in the develop trace, the diagnostics overlay
and `ui.inspect`'s `render.presented_frame`.

## Diagnostics

Set `LYSARKIV_DEVELOP_TRACE=1` to print, for each photo, when the
stand-in, the first (draft) frame and the first settled frame reach the
screen (and, on macOS, the window's `isOpaque`, `backgroundColor`,
`titlebarAppearsTransparent` and `styleMask` at startup and on each
Library ↔ Develop switch).

Developers can compile a project diagnostics overlay into the optimized app:

```sh
cargo run --release --locked -p photo-workflow-desktop \
  --features diagnostics-overlay -- fixtures/raw/pentax-k10d-iso100.pef
```

The header button shows the Develop view's state: zoom, target level and
quality, the source pyramid (binned draft factor, tile grid per level), stage
reruns (source, linear, spatial, final), visible tiles resident versus pending,
CPU and GPU cache bytes against their budgets, decode / draft / first-frame /
tile timings, and the process's current and peak resident memory. Timings are
host wall-clock measurements, not GPU timestamp queries. The overlay performs
no pixel readback, telemetry, persistent logging, or CPU-utilization
estimation. Use Instruments or `perf` for true thread utilization.

Slint's independent repaint diagnostics can be enabled alongside the project
overlay:

```sh
SLINT_DEBUG_PERFORMANCE=refresh_lazy,overlay \
  cargo run --release --locked -p photo-workflow-desktop \
  --features diagnostics-overlay -- fixtures/raw/pentax-k10d-iso100.pef
```

Without `diagnostics-overlay`, collection and diagnostics UI updates are
compiled out and no diagnostics control or panel is visible.

## Benchmarks

A window-free benchmark reports the same milestones as the develop trace,
exposure-tick latency at each zoom level, and cache sizes:

```sh
cargo run --release --locked -p preview-service --example develop_bench -- \
  fixtures/raw/fujifilm-gfx-50r-iso100-compressed.raf 2560x1600
```

`step_bench` measures stepping through a folder of RAW files in the same way
(stand-in, draft and settled time per step, with prefetch, without it, or with
a held arrow key):

```sh
cargo run --release --locked -p preview-service --example step_bench -- \
  --mode steps fixtures/raw/*.raf fixtures/raw/*.pef
```

`compare_bench` measures comparing two photos (both sides' first and
settled frames, a synced pan at 100 %, swapping, and advancing to a third
photo, prefetched):

```sh
cargo run --release --locked -p preview-service --example compare_bench -- \
  fixtures/raw/fujifilm-x-pro2-iso500-compressed.raf \
  fixtures/raw/pentax-k10d-iso100.pef \
  fixtures/raw/fujifilm-gfx-50r-iso100-compressed.raf
```

`cargo xtask bench` times each stage separately on the three fixtures: UI
tick, RAW decode cold and warm, draft, settled and 100 % renders, a drag
frame, GPU readback and a full-size export. It reports process CPU time and
wall time (medians of repeats) and appends the results to the gitignored
`bench/history.jsonl`. It compares them with the committed
`bench/baseline.jsonl` and flags stages whose CPU time is more than 20 %
slower; `--strict` makes those fail. See
[Stage benchmarks](tech/stage-benchmarks.md#stage-benchmarks-29).

On 1,002 RAW files the Library draws its first thumbnail in about 0.1 s
(see [The Library view](library-and-catalog.md#the-library-view)).

## Repository structure

```text
apps/
  desktop/               The desktop app: Library, Loupe, Develop, Compare, Survey
  render-cli/            Headless `pwl render` and `pwl export` through render-core

crates/
  image-domain/          Image/color types, process version, identities, and admission
  develop-settings/      Settings document, control registry, and undo history
  catalog-sqlite/        The durable archive: library, metadata, previews, culling, edits
  library-index/         Background folder indexing and embedded-preview thumbnails
  raw-loader/            rawler adapter, format registry and support tiers; develops
  viewport-renderer/     Slint-free wgpu renderer
  render-core/           The one RAW + settings to output pixels path (render, export)
  preview-service/       Off-thread decode/render scheduling
  slint-render-bridge/   Narrow unstable Slint/wgpu integration

fixtures/
  raw/                   CC0 RAW fixtures (CRW, NEF, PEF, RAF) and provenance

spikes/                  Disposable experiments (see below)

xtask/                   `cargo xtask` automation: bundle-mac, bench, control-demo

docs/                    User guide, product, architecture, and spike decisions
```

Code under `spikes/` is exploratory and may be rewritten or deleted. Moving
code into `crates/` is an explicit review decision, not an automatic cleanup
step. See [Spike strategy](spike-strategy.md) and
[CONTRIBUTING](../CONTRIBUTING.md).

## Spikes

The technical viability phase ended in a **conditional go**; see the
[viability checkpoint](viability-checkpoint.md) and the
[spike strategy](spike-strategy.md) for what each spike proved. The
earlier evidence remains independently runnable:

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
cargo run --release --manifest-path spikes/catalog-preview/Cargo.toml \
  --locked -- --browse target/catalog-preview-live fixtures/raw
cargo run --release --manifest-path spikes/catalog-preview/Cargo.toml \
  --locked -- --native-check fixtures/raw target/catalog-preview-native-check
```

- The **Slint mock** uses generated fixtures and simulates its adjustments.
- The **pipeline** spike proves deterministic basic transforms, progressive
  previews and stale-result rejection.
- The **RAW/color** spike uses one checksum-verified CC0 Pentax PEF to test
  typed color domains, repeatable white-balance/exposure references, Little
  CMS display/output agreement and a bounded JPEG export comparison.
- The **GPU viewport** spike compares an offscreen wgpu exposure pass with
  a CPU reference and separates upload, GPU-work and readback timing.
- The **Slint/wgpu** spike proves that Slint can sample a project-produced
  wgpu texture through a shared device and queue with no pixel readback,
  upload or CPU conversion in the visible path; the wgpu-major coupling
  remains a risk.
- The spikes keep their own lockfiles and still pin Slint 1.17.1 and
  wgpu 29.0.4; the app moved to Slint 1.19.1 and wgpu 30.0.2 (#338). The
  spikes that use the app's crates (`binned-draft`, `catalog-preview`,
  `edit-demo`, `tiled-develop`, `zoom-edit`) no longer resolve with
  `--locked`; they had already drifted from those crates before that.
- The **archive/browser** spike measures migrated SQLite state, embedded
  preview extraction, sharded thumbnail storage, warm-cache reuse, offline
  originals, visible-first decode, `ListView` virtualization at 1,000
  records, bounded background incremental indexing, and the browse-to-edit
  seam. Run `--self-check` first to index the fixtures and create the
  archive, then `--browse`; a second `SOURCE_ROOT` starts a live
  background scan. `--native-check` opens the browser in a real window,
  clicks a tile with a synthetic pointer event, asserts that the
  selection changed, and exits.

`WorkingLinearRgb` contains the full finite range produced by the decode,
scaling, interpolation, white-balance and calibration stages. It is not
the untouched sensor mosaic, and those stages can still discard or
transform sensor information.
