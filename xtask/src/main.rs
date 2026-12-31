//! Repository automation, run as `cargo xtask <command>`.

mod alignment;
mod bench;
mod bundle;
mod control_demo;
mod docs_tables;
mod fetch_fixtures;
mod film_check;
mod format_drift;
mod help;
mod icon;
mod look_drift;
mod raw_corpus;
mod verify_health;

use std::error::Error;
use std::path::{Path, PathBuf};

const HELP: &str = "\
Usage: cargo xtask <command>

Commands:
  verify-health preflight
  verify-health run PHASE --seconds N -- COMMAND [ARG...]
      Check this checkout for leftover app/demo processes and the Mac's
      disks and kernel I/O errors, or run one phase with a watchdog.
      See docs/tech/verify-health.md for scope, budgets and exit codes.
  bench [--strict] [--baseline REV|FILE] [--save-baseline] [--no-record]
        [--repeats N] [--threshold PCT] [--input RAW]...
      Benchmark each stage on the public fixtures (#29): the UI tick of a
      slider move with no pixels, Develop view draft, settled and 100 %
      renders, a drag frame, GPU readback, RAW decode cold and warm, and a
      full-resolution export. Prints process CPU and wall time per stage
      (medians of N repeats, default 5), appends a JSON line per stage and
      input to bench/history.jsonl and compares with a baseline: by default
      the committed bench/baseline.jsonl if it is from this machine (else
      this machine's previous run), or the latest clean run at REV in the
      history, or a JSONL FILE. A stage is flagged when its CPU time is over
      PCT % (default 20) slower; --strict then exits with an error. Results
      from another machine, or measured at a load average over 2 per core,
      are shown but never flagged. --save-baseline replaces
      bench/baseline.jsonl with this run; --no-record leaves the history
      alone. Takes about two minutes after the release build.
  bundle-mac [--install] [-- <cargo build arguments>]
      Build the desktop app in release mode and assemble an unsigned
      `target/bundle/Lysarkiv.app` for local use on this Mac.
      --install also replaces `~/Applications/Lysarkiv.app`.
      Arguments after `--` go to the app's `cargo build`, e.g.
      `-- --features diagnostics-overlay`. The bundle includes the User
      Guide for offline reading in Contents/Resources/Help.
  help-html [DIR]
      Render the User Guide as the bundle's offline help into DIR
      (target/help by default), to preview it without a bundle.
  docs-tables [--check]
      Update the guide's menu table and the control method table. --check
      reports stale tables without writing them.
  style-lab [--run] [all|export|measure|record] [--out DIR] [--size 13in|27in]
      The style lab (#260): candidate fonts, sliders, buttons, focus,
      icons, section rhythm, std widgets and motion for the Develop UI
      (#158), as variants A, B and C, drawn by Slint from the app's theme.
      By default measures the motion variants on a headless Develop bench
      (feel.md, feel.json), exports every page in Graphite and Warm at the
      13\" and 27\" window sizes at 2x with a contact sheet each, and
      records the motion variants as mp4 (with ffmpeg), into
      target/style-lab. --run opens the lab as a live window on the app's
      renderer instead (1-8 pages, T theme, S saves a snapshot).
  control-demo [--no-build] [--debug] [--keep-open] [--folder PATH]
        [--only offline|relink|lightroom-offline|presets-help|looks|nef|tiers|export-profiles
               |sidecar-writing|relaunch]
      Launch the desktop app, built with the demo profile (optimised, with
      debug assertions and overflow checks, into target/demo; --debug uses
      the unoptimised debug build in target/debug), with its control
      channel (#30) in target/control-demo and walk through v0.1 as a
      person would: open the
      folder (links to the validated fixtures in fixtures/raw by default;
      only read), cull, filter the grid,
      open a photo in Develop, raise exposure and contrast, click the zoom
      bar by widget id, export a JPEG. Each step saves an in-process screenshot (01-library.png
      … 05-exported.png) and checks `ui.inspect`. Works whether or not macOS
      shows the window. Prints each step's time as it ends and a table of
      them, longest first, at the end. --keep-open leaves the app running afterwards.
      --only offline runs only the offline previews step (#227), on a disk
      image standing in for a share; --only relink runs only the relinking
      step (#227), the rsync-to-the-NAS-then-Trash workflow;
      --only lightroom-offline runs only the Lightroom import of a root on a
      volume that is not connected (#227 step 5), adopted when a disk image
      of that name mounts; --only presets-help runs only the preset imports
      (formats read by content and the problem banner)
      (#175, #255); --only looks runs only Import from Lightroom / Camera
      Raw…, the Profile section's notes and the LUTs panel (#368), on
      synthetic files; --only nef runs only the Nikon Z 50 NEF step (#274);
      --only tiers runs only the support tiers step (#275): an Opens-tier
      camera's Info note and develop, and a Validated CR2's;
      --only export-profiles runs only the export profiles step (#298): a
      saved profile, a {YYYY}/{MM}/{date}-{original} template, output
      sharpening for Screen (#300) with the Custom sliders and
      File > Export with, then the NEF step, whose exports follow it;
      --only relaunch runs only step 09's two launches (#315): one leaves
      Develop open on a photo, the next, without a folder, reopens it.
  fetch-fixtures [--dest DIR]
      Download RAW test fixtures into fixtures/raw (or DIR).
      Try lysarkiv/sample-raws first, then fall back to RawDB.
      Verify their sizes and SHA-256 hashes before installing them.
  raw-corpus [--also LIST] [--only TEXT] [--offline] [--cache DIR] [--out FILE]
             [--source BASE]...
      Check every camera in the RAW corpus (#275): the CC0 files listed in
      xtask/raw-corpus.json, downloaded by SHA-256 from each --source BASE,
      $LYSARKIV_RAW_CORPUS_SOURCE and the manifest's mirrors (as
      BASE/SHA256.EXT), then the DNGLab RawDB, into
      ~/Library/Caches/lysarkiv-raw-corpus (or --cache DIR, or
      $LYSARKIV_RAW_CORPUS_CACHE), never into the repository. Each file is
      inspected (metadata and embedded preview), decoded and binned (a
      coarse scene-linear develop), and its tier (validated, opens or
      unsupported with the reason) is compared with the one the manifest
      expects; a validated body's pinned process-4 develop (#281) must
      match its dimensions and checksum. --also LIST adds local files (one path per line, relative to
      the list; only read, and failing only on an error rather than a clean
      refusal), --only keeps the corpus files whose maker, model or
      path contains TEXT, --offline uses the cache alone. Prints a line per
      file and writes a JSON summary to target/raw-corpus/summary.json (or
      --out FILE). Runs from a release build.
  look-drift OLD NEW [--only CASE] [--offline]
      Compare two process numbers on the K10D, X-Pro2, GFX 50R, XF10 and
      an X-Pro2 with synthetic bias at defaults and with typical edits.
      Prints byte equality and mean and max CIEDE2000 as JSON. Use a
      release build for full-size renders:
      cargo run --release --locked -p xtask -- look-drift OLD NEW
  film-check [PACKS] [--table NAME] [--only TEXT] [--fotufilm BIN] [--out FILE]
      Check every film stock in a folder of film packs (PACKS, or
      $FILM_PACKS) on the ColorChecker chart in xtask/film-check.json, with
      mid-grey matched: grey stays neutral, and the sourced saturation order
      holds (for example Velvia 50 above Provia 100F). --table picks the
      spectral table (default arctic2026beta04); --no-slide-gain and
      --no-grey-referenced turn off those Film defaults; --crosstalk adds
      crosstalk development, a lab model the app does not use (it only
      counts with grey-referenced couplers off); --fotufilm BIN also renders
      the stocks that came from Fotufilm through Fotufilm's own command line
      and compares. Prints a table and writes target/film-check/summary.json
      (or --out FILE); fails if a check fails.
  control DIR METHOD [PARAMS-JSON]
      Send one request to the running app whose control directory is DIR,
      e.g. `cargo xtask control target/control-demo ui.inspect` or
      `... commands.execute '{\"id\":\"view.zoom\",\"params\":{\"preset\":\"full\"}}'`.

The bundle is for local testing only; binary distribution is blocked until
the Slint and rawler obligations in docs/legal/dependency-policy.md are met.";

/// Runs the style lab (#260) in release mode with `arguments`.
fn style_lab(arguments: impl Iterator<Item = String>) -> Result<(), Box<dyn Error>> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .ok_or("xtask is not inside the workspace")?;
    let status =
        std::process::Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()))
            .current_dir(root)
            .args([
                "run",
                "--release",
                "--locked",
                "-q",
                "-p",
                "lysarkiv-style-lab",
                "--",
            ])
            .args(arguments)
            .status()?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("the style lab failed: {status}").into())
    }
}

fn main() {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    if arguments.first().is_some_and(|arg| arg == "verify-health") {
        std::process::exit(verify_health::main(&arguments[1..]));
    }
    if let Err(error) = run(arguments) {
        eprintln!("xtask error: {error}");
        std::process::exit(1);
    }
}

fn run(arguments: Vec<String>) -> Result<(), Box<dyn Error>> {
    let mut arguments = arguments.into_iter();
    match arguments.next().as_deref() {
        Some("bench") => bench::run(bench::Options::parse(arguments)?),
        Some("bundle-mac") => bundle::run(bundle::Options::parse(arguments)?),
        Some("control-demo") => control_demo::run(control_demo::Options::parse(arguments)?),
        Some("control") => control_demo::request(arguments),
        Some("docs-tables") => docs_tables::run(arguments),
        Some("film-check") => film_check::run(film_check::Options::parse(arguments)?),
        Some("look-drift") => look_drift::run(arguments),
        Some("fetch-fixtures") => fetch_fixtures::run(arguments),
        Some("raw-corpus") => raw_corpus::run(arguments),
        Some("style-lab") => style_lab(arguments),
        Some("help-html") => {
            let root = Path::new(env!("CARGO_MANIFEST_DIR"))
                .parent()
                .ok_or("xtask is not inside the workspace")?;
            let out = arguments
                .next()
                .map_or_else(|| root.join("target/help"), PathBuf::from);
            help::write(&root.join("docs"), &out)?;
            println!("wrote {}", out.join(help::USER_GUIDE).display());
            Ok(())
        }
        None | Some("-h" | "--help" | "help") => {
            println!("{HELP}");
            Ok(())
        }
        Some(other) => Err(format!("unknown command `{other}`\n\n{HELP}").into()),
    }
}
