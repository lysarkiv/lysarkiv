//! The style lab (#260): candidate styles for the Develop UI overhaul
//! (#158), side by side, drawn by Slint from the app's own theme.
//!
//! `lysarkiv-style-lab` (and `cargo xtask style-lab`) measures the motion
//! variants, exports the gallery as PNGs and records the motion variants
//! as mp4, into `target/style-lab`. `--run` opens the lab as a live window
//! on the app's renderer instead.

mod data;
mod export;
mod feel;
mod headless;

use std::path::{Path, PathBuf};

use slint::ComponentHandle;

slint::include_modules!();

const HELP: &str = "\
lysarkiv-style-lab: the style lab (#260)

usage: lysarkiv-style-lab [all|export|measure|record|run] [--out DIR] [--size 13in|27in]

  all      measure, export and record (the default)
  export   the gallery pages as PNGs, both themes, 13\" and 27\", at 2x
  measure  the motion variants' feel on the Develop bench (feel.md, feel.json)
  record   the motion variants as mp4 (needs ffmpeg; LYSARKIV_FFMPEG overrides)
  run      the lab as a live window on the app's renderer
           (1-8 pages, T theme, S saves a snapshot); --run does the same

  --out DIR   where files go (default target/style-lab)
  --size S    export only one window size (repeatable)
";

struct Options {
    command: String,
    out: PathBuf,
    sizes: Vec<String>,
}

fn options() -> Result<Options, String> {
    let mut command = None;
    let mut out = None;
    let mut sizes = Vec::new();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                print!("{HELP}");
                std::process::exit(0);
            }
            "--out" => out = Some(PathBuf::from(args.next().ok_or("--out needs a folder")?)),
            "--size" => {
                let size = args.next().ok_or("--size needs 13in or 27in")?;
                if !export::SIZES.iter().any(|(name, _, _)| *name == size) {
                    return Err(format!("unknown size {size}"));
                }
                sizes.push(size);
            }
            "--run" if command.is_none() => command = Some("run".to_string()),
            "all" | "export" | "measure" | "record" | "run" if command.is_none() => {
                command = Some(arg);
            }
            other => return Err(format!("unexpected argument {other}")),
        }
    }
    if sizes.is_empty() {
        sizes = export::SIZES
            .iter()
            .map(|(name, _, _)| (*name).to_string())
            .collect();
    }
    Ok(Options {
        command: command.unwrap_or_else(|| "all".to_string()),
        out: out.unwrap_or_else(default_out),
        sizes,
    })
}

/// `target/style-lab` in the workspace.
fn default_out() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .map_or_else(|| PathBuf::from("target"), |root| root.join("target"))
        .join("style-lab")
}

fn measure(out: &Path) -> std::io::Result<Vec<String>> {
    let feel: Vec<feel::Feel> = (0..feel::VARIANTS.len()).map(feel::measure).collect();
    feel::write_report(out, &feel)?;
    let lines: Vec<String> = feel.iter().map(feel::Feel::line).collect();
    for line in &lines {
        println!("{line}");
    }
    Ok(lines)
}

/// The Motion page's lines before anything is measured.
fn unmeasured() -> Vec<String> {
    feel::VARIANTS
        .iter()
        .map(|variant| format!("{variant}: not measured (lysarkiv-style-lab measure)"))
        .collect()
}

fn export(out: &Path, feel: &[String], sizes: &[String]) -> std::io::Result<()> {
    let sizes: Vec<&str> = sizes.iter().map(String::as_str).collect();
    for path in export::export(out, feel, &sizes)? {
        println!("{}", path.display());
    }
    Ok(())
}

fn record(out: &Path) -> std::io::Result<()> {
    for variant in 0..feel::VARIANTS.len() {
        if let Some(path) = feel::record(out, variant)? {
            println!("{}", path.display());
        }
    }
    Ok(())
}

fn run(out: PathBuf) -> Result<(), Box<dyn std::error::Error>> {
    slint_render_bridge::select_wgpu_backend()?;
    let lab = StyleLab::new()?;
    data::install(&lab.global::<LabData>());
    data::set_feel(&lab.global::<LabData>(), &unmeasured());
    let state = lab.global::<LabState>();
    state.set_live(true);
    state.set_size_label("Live · the app's renderer".into());
    let window = lab.as_weak();
    lab.on_snapshot(move || {
        let Some(lab) = window.upgrade() else {
            return;
        };
        let frame = match lab.window().take_snapshot() {
            Ok(frame) => frame,
            Err(error) => {
                eprintln!("style-lab: no snapshot: {error}");
                return;
            }
        };
        let page = usize::try_from(lab.global::<LabState>().get_page())
            .ok()
            .and_then(|page| export::PAGES.get(page))
            .copied()
            .unwrap_or("page");
        let path = out.join(format!("live-{page}.png"));
        let saved = std::fs::create_dir_all(&out).and_then(|()| {
            headless::write_png(&path, (frame.width(), frame.height()), frame.as_bytes())
        });
        match saved {
            Ok(()) => println!("{}", path.display()),
            Err(error) => eprintln!("style-lab: {}: {error}", path.display()),
        }
    });
    lab.run()?;
    Ok(())
}

fn main() {
    let options = match options() {
        Ok(options) => options,
        Err(error) => {
            eprintln!("lysarkiv-style-lab: {error}\n\n{HELP}");
            std::process::exit(2);
        }
    };
    let out = options.out;
    let result: Result<(), Box<dyn std::error::Error>> = match options.command.as_str() {
        "run" => run(out),
        "measure" => measure(&out).map(drop).map_err(Into::into),
        "export" => export(&out, &unmeasured(), &options.sizes).map_err(Into::into),
        "record" => record(&out).map_err(Into::into),
        _ => measure(&out)
            .and_then(|lines| export(&out, &lines, &options.sizes))
            .and_then(|()| record(&out))
            .map_err(Into::into),
    };
    if let Err(error) = result {
        eprintln!("lysarkiv-style-lab: {error}");
        std::process::exit(1);
    }
}
