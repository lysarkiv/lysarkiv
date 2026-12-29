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
# Download the RAW samples used below:
cargo xtask fetch-fixtures

# Develop one RAW file (the reviewed Pentax fixture without a path):
cargo run --release --locked -p lysarkiv -- \
  fixtures/raw/pentax-k10d-iso100.pef

# Open a folder in the Library with a throwaway archive:
cargo run --release --locked -p lysarkiv -- \
  --catalog /tmp/try.lysarkiv fixtures/raw

# The command-line options:
cargo run --release --locked -p lysarkiv -- --help

# Formatting and the tests:
cargo fmt --check
cargo test --release --locked -q --workspace --no-fail-fast
```

### Desktop build units

The desktop has three Rust compilation boundaries:

- `crates/desktop-ui` (`lysarkiv-ui`) owns the Slint sources,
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
`lysarkiv::test_support::enable()`, which `tests/checks.rs`
turns on as its binary loads. It does this with a constructor in the init
section on macOS, Linux and Android (ELF) and Windows; other targets fail to
compile. The check wrapper, `Harness::start` and the `test_mode_is_on` test
assert that test mode is on. There is no Cargo feature for it, so the app
binary that `cargo test` builds behaves like the shipped one.
`diagnostics-overlay` stays on `lysarkiv`.

```sh
cargo test --release --locked -p lysarkiv --test checks
cargo test --release --locked -p lysarkiv white_balance_pick
cargo clippy --workspace --all-targets -- -D warnings
cargo clippy -p lysarkiv --all-targets \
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

### RAW test fixtures

The nine CC0 RAW test files are not tracked in Git. Checking out a revision
that removes them from Git can remove the files from an existing worktree.
Run `cargo xtask fetch-fixtures` to get them back or to set up a fresh checkout.
It uses `curl` to try the `lysarkiv/sample-raws` mirror first and falls back
to RawDB if the mirror is private, unavailable, or fails verification. It
checks each file's size and SHA-256 before installing it in `fixtures/raw`.
It leaves existing files alone and reports any mismatch.

Tests that need a missing file skip and print the fetch command (pass
`--nocapture` to see the message). For a full verification, fetch the files
first and set `LYSARKIV_REQUIRE_FIXTURES=1` when running tests. A missing
fixture then fails the test instead of skipping it.

The reviewed fixtures are the Pentax K10D PEF (Bayer), the Fujifilm X-Pro2
RAF (X-Trans), the Fujifilm GFX 50R RAF (Bayer), the Nikon Z 50's 12-
and 14-bit lossless NEFs (Bayer), and the Canon EOS 5D Mark II's and EOS 5D's
CR2s (Bayer); see [their provenance](../fixtures/raw/README.md). The Canon
EOS 10D's CRW and the Apple iPhone 16 Pro Max's ProRAW DNG (LinearRaw,
#279) are Opens-tier fixtures.

`cargo xtask raw-corpus` checks a wider set of CC0 files from the DNGLab
RawDB, listed with their sha256 in `xtask/raw-corpus.json`, without
committing them. It downloads each file once into
`~/Library/Caches/lysarkiv-raw-corpus` (or `$LYSARKIV_RAW_CORPUS_CACHE`; `--cache DIR`),
verifies its sha256, and for each file reports the tier, the preview size,
the decode time and a binned develop's mean, failing if a tier or refusal
differs from the manifest's `expect` or a `validated` entry's full
process-4 develop differs from its `develop` pin (dimensions and checksum). `--also LIST` adds local files (one
path per line, relative to the list; never copied or uploaded) for the same
report, failing on an error other than a clean refusal, `--only TEXT`
filters by name, `--offline` uses the cache alone, and the JSON summary goes
to `target/raw-corpus/summary.json` (`--out FILE`). Files are fetched by sha256 from
mirrors first (`--source BASE`, repeatable, then `$LYSARKIV_RAW_CORPUS_SOURCE`,
then the manifest's `mirrors`; each holds `{base}/{sha256}.{ext}`), then
from RawDB, waiting out a rate limit's `Retry-After` and retrying
connection errors within 15 minutes of wall-clock time per file.
Only CC0 files belong in the manifest; a body is promoted to Validated
either by committing one as a fixture with a pinned develop, or by pinning
its corpus entry's develop (#281). A cold run downloads 24 files (453 MB);
a cached one takes about 25 s.

`lysarkiv --commands` prints every command (id, label, menu,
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

Use `LYSARKIV_DATA_DIR=/path/to/scratch` for isolated app data and a
default archive at `/path/to/scratch/Lysarkiv.lysarkiv`. The desktop
and developer tools prefer `LYSARKIV_*` variables and still accept the
matching `PHOTO_WORKFLOW_*` names for existing scripts.

The app bundle identifier is `io.github.lysarkiv.lysarkiv`. It registers
`io.github.lysarkiv.archive` as a `com.apple.package` with the `.lysarkiv`
extension, and receives Finder's Open Documents event when opening one.

An archive bundle contains:

| Entry | What it holds |
| --- | --- |
| `archive.sqlite3` | Catalog and edits; SQLite may also write `-wal` and `-shm` files. |
| `lock` | The OS lock that prevents two instances opening the same archive. |
| `previews/` | Offline previews and thumbnails that must be kept. |
| `thumbnails/` | Thumbnails the app can rebuild. On macOS only this folder is excluded from Time Machine. |
| `luts/` | LUTs in this archive. |
| `settings/` | Session, layout, export settings, import settings and crop presets. |

Open and create archives using the bundle path, not the path to the database
inside it. The app does not move or convert the old `.sqlite3` archives or
read their thumbnail caches.

The bundle holds, besides the app:

- `Contents/Resources/AppIcon.icns`, the Finder and Dock icon. The packager
  renders [`apps/desktop/assets/icon/lysarkiv.svg`](../apps/desktop/assets/icon/lysarkiv.svg)
  at macOS icon sizes (16–1024 px) using `resvg`. No generated icon files
  are checked in.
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

## Control channel and screenshots

`--control DIR` (or `LYSARKIV_CONTROL=DIR`) opens a loopback control
channel for scripts and agents: JSON lines on a port written, with a token,
to `DIR/control.json`. It runs commands, lists widgets and clicks or drags
them by id, reports render status and timings, and saves settled
screenshots rendered in-process to `DIR`, even when the window is hidden.
It is off unless asked for, and the app bundle never opens it.
`cargo xtask control-demo` drives the app through it step by step. See
[Control channel](tech/control-channel.md#control-channel-30). The demo
builds Lysarkiv with the `demo` profile (#312) into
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

The README's screenshots in [`docs/img`](img) were taken this way, by
[`docs/tools/readme-shots/readme_shots.py`](tools/readme-shots/readme_shots.py).
They show 12 sample RAFs from a Fujifilm XF10, published as CC0 files in
the `photos-1` release of
[`lysarkiv/sample-raws`](https://github.com/lysarkiv/sample-raws/releases/tag/photos-1): `DSCF9887` (forest path), `DSCF9909` (dune grass), `DSCF9936`
(jellyfish in seaweed), `DSCF9953` (backlit shells), `DSCF9957` (sun over
wet ripples), `DSCF9970` (smooth sea), `DSCF0289` (mosaic door),
`DSCF0299` (shuttered window), `DSCF0338` (scooter), `DSCF0347` (lane),
`DSCF0352` (graffiti rock) and `DSCF0354` (cliffs and sea, the Film
shot).

| Image | Shows | Window (logical px) |
|---|---|---|
| `grid.jpg` | The sample folder with `DSCF9953` selected, plus the Archive sidebar | 1280 × 740 |
| `develop.jpg` | `DSCF0289` in Develop | 1280 × 800 |
| `film.jpg` | `DSCF0354` with Kodak Portra 400 on Portra Endura, Film panel open | 1280 × 800 |

Each is saved as a JPEG at half the Retina resolution.
Both fresh and existing runs set up the Mallorca and Beach collections for
the sidebar. The grid still shows all 12 photos from the sample folder.
[`samples.json`](tools/readme-shots/samples.json) holds each photo's flag,
stars, colour label and develop settings, with a short note on the edit.
The script needs Pillow, the demo build (`cargo build --locked --profile
demo -p lysarkiv`, or one `cargo xtask control-demo` run), and
`LYSARKIV_FILM_PACK` set to the film starter pack ZIP. Run it from the
repository root:

```sh
# Fresh run: a new archive with samples.json's culling and edits.
python3 docs/tools/readme-shots/readme_shots.py \
  docs/tools/readme-shots/samples.json target/readme-shots \
  --photos PATH/TO/sample-raws
# Shots only, from an archive already in the work folder.
python3 docs/tools/readme-shots/readme_shots.py \
  docs/tools/readme-shots/samples.json target/readme-shots --existing
```

The app opens a window while it runs. It uses its own control channel,
preferences, data folder and Trash folder, all inside the work folder,
`/Users/Shared/lysarkiv-readme` unless `--work` says otherwise. A fresh
run deletes the work folder first, but only one it made itself (marked
with a `.readme-shots-work` file) or an empty one; it refuses any other
folder, and photos or output inside the work folder. The default is a
shared path because an archive stores each folder's path on its volume:
an archive edited on another Mac, with the photos at the same path
there, comes back and opens with every photo found, without **Find
Missing Folder…**. `--pack TAR`
writes the archive and photos to a tarball for that, and `--existing
--culling` applies only samples.json's flags, stars and labels to such an
archive. `--no-export` skips the 1600 px exports and the contact sheet of
all 12 edited photos (made by `sheet.py`). `--grid-only` takes only the grid
screenshot.

The current shots come from an archive edited by hand on another Mac.
samples.json's `source` names it (`Samples-edited.tar`) with its sha256,
and its develop values are copied into samples.json. The shots were
taken with `--existing --culling`.

The status chip at the top left of the Loupe and Develop viewports shows
only the edit summary, and nothing for an unedited photo (#314); the
frame's image, revision and sequence are in the develop trace, the
diagnostics overlay and `ui.inspect`'s `render.presented_frame`.

## Diagnostics

Set `LYSARKIV_DEVELOP_TRACE=1` to print, for each photo, when the
stand-in, the first (draft) frame and the first settled frame reach the
screen (and, on macOS, the window's `isOpaque`, `backgroundColor`,
`titlebarAppearsTransparent` and `styleMask` at startup and on each
Library ↔ Develop switch).

Developers can compile a project diagnostics overlay into the optimized app:

```sh
cargo run --release --locked -p lysarkiv \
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
  cargo run --release --locked -p lysarkiv \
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

xtask/                   `cargo xtask` automation: bundle-mac, bench, control-demo

docs/                    User guide, product, architecture, and spike decisions
```

Promoting experimental code into `crates/` is an explicit review decision,
not an automatic cleanup step. See [Spike strategy](spike-strategy.md).

## Spikes

The technical viability phase ended in a **conditional go**; see the
[viability checkpoint](viability-checkpoint.md) and the
[spike strategy](spike-strategy.md) for what each spike proved. The spike
code has since been removed from the repository; those documents keep the
findings as a record. In short:

- The **Slint mock** used generated fixtures and simulated its adjustments.
- The **pipeline** spike proved deterministic basic transforms, progressive
  previews and stale-result rejection.
- The **RAW/color** spike used one checksum-verified CC0 Pentax PEF to test
  typed color domains, repeatable white-balance/exposure references, Little
  CMS display/output agreement and a bounded JPEG export comparison.
- The **GPU viewport** spike compared an offscreen wgpu exposure pass with
  a CPU reference and separated upload, GPU-work and readback timing.
- The **Slint/wgpu** spike proved that Slint can sample a project-produced
  wgpu texture through a shared device and queue with no pixel readback,
  upload or CPU conversion in the visible path; the wgpu-major coupling
  remains a risk.
- The **archive/browser** spike measured migrated SQLite state, embedded
  preview extraction, sharded thumbnail storage, warm-cache reuse, offline
  originals, visible-first decode, `ListView` virtualization at 1,000
  records, bounded background incremental indexing, and the browse-to-edit
  seam.

`WorkingLinearRgb` contains the full finite range produced by the decode,
scaling, interpolation, white-balance and calibration stages. It is not
the untouched sensor mosaic, and those stages can still discard or
transform sensor information.
