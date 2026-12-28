use std::error::Error;
use std::fs;
use std::io::{self, Write};
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};

use develop_settings::{DevelopSettings, FilmData, FilmLook};
use image::RgbImage;
use image_domain::ProcessVersion;
use lightroom_import::delta_e::delta_e_stats;
use render_core::{RenderControl, RenderRequest, render_with};
use serde_json::json;

use crate::raw_corpus;

enum Input {
    Fixture(&'static str),
    Corpus(&'static str),
    SyntheticBias,
}

const X_PRO2: &str = "fujifilm-x-pro2-iso500-compressed.raf";
const REFERENCE: [(&str, Input); 5] = [
    ("K10D", Input::Fixture("pentax-k10d-iso100.pef")),
    ("X-Pro2", Input::Fixture(X_PRO2)),
    (
        "GFX 50R",
        Input::Fixture("fujifilm-gfx-50r-iso100-compressed.raf"),
    ),
    (
        "XF10",
        Input::Corpus("0486676fdbbdc7f3f4c63cd45aa76581cbc1316f4c9baef8781bced0fbc137db"),
    ),
    ("X-Pro2 (synthetic bias)", Input::SyntheticBias),
];
/// SHA-256s of the starter pack's files (`lysarkiv/film-profiles`,
/// `packs/starter-1.0.0/SOURCES.toml`); the table by its `.npy`.
const STARTER_PORTRA_400: &str = "eb8b733fd8f79223b93ee389f1f32774378ea1905364ed658e4ce1d46ec1c069";
const STARTER_ENDURA: &str = "e3450fd941155c88e63060dcf202542ccb6da151e9ab6c56c295d7b2d4837969";
const STARTER_ARCTIC: &str = "cf5b3dafad6470cdd3981038149374c967820654b94142332808681d364083a6";
const MEAN_LIMIT: f64 = 0.5;
const MAX_LIMIT: f64 = 2.0;

pub fn run(mut args: impl Iterator<Item = String>) -> Result<(), Box<dyn Error>> {
    let old = process(args.next(), "old")?;
    let new = process(args.next(), "new")?;
    if old >= new {
        return Err("the old process must be lower than the new process".into());
    }
    let mut only = None;
    let mut offline = false;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--only" if only.is_none() => {
                only = Some(args.next().ok_or("--only needs a camera name")?);
            }
            "--offline" => offline = true,
            _ => return Err(format!("unknown or repeated look-drift argument `{arg}`").into()),
        }
    }
    if let Some(camera) = &only
        && !REFERENCE
            .iter()
            .any(|(name, _)| name.eq_ignore_ascii_case(camera))
    {
        let names = REFERENCE.map(|(name, _)| name).join(", ");
        return Err(format!("unknown reference case `{camera}`; use one of: {names}").into());
    }
    install_film_stage();
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../fixtures/raw");
    let control = RenderControl {
        workers: NonZeroUsize::new(4),
        ..RenderControl::default()
    };
    let mut rows = Vec::new();
    for (camera, input) in REFERENCE {
        if only
            .as_ref()
            .is_some_and(|only| !camera.eq_ignore_ascii_case(only))
        {
            continue;
        }
        let (path, _scratch) =
            input_path(input, &fixtures, offline).map_err(|error| format!("{camera}: {error}"))?;
        for recipe in ["defaults", "typical", "film"] {
            eprintln!("look-drift: {camera}, {recipe}");
            let mut settings = DevelopSettings {
                process_version: old,
                ..DevelopSettings::default()
            };
            if recipe != "defaults" {
                settings.adjustments.light.exposure_ev = 0.5;
                settings.adjustments.light.contrast = 15.0;
                settings.adjustments.light.highlights = -25.0;
                settings.adjustments.light.shadows = 20.0;
                settings.adjustments.color.saturation = 10.0;
                settings.adjustments.effects.vignette = -15.0;
            }
            if recipe == "film" {
                settings.adjustments.film = Some(film_look());
            }
            let film = settings.film_status().and_then(|status| status.message());
            let before = render(&path, &settings, &control)
                .map_err(|error| format!("{camera} {recipe}, {old}: {error}"))?;
            settings.process_version = new;
            let after = render(&path, &settings, &control)
                .map_err(|error| format!("{camera} {recipe}, {new}: {error}"))?;
            let (mean, max) = delta_e_stats(&before, &after).ok_or_else(|| {
                format!(
                    "{camera} {recipe}: cannot compare render sizes {:?} and {:?}",
                    before.dimensions(),
                    after.dimensions()
                )
            })?;
            rows.push(json!({
                "camera": camera,
                "file": path.file_name().and_then(|name| name.to_str()),
                "recipe": recipe,
                "width": before.width(),
                "height": before.height(),
                "byte_identical": before.as_raw() == after.as_raw(),
                "mean_delta_e00": mean,
                "max_delta_e00": max,
                "within_tolerance": mean < MEAN_LIMIT && max < MAX_LIMIT,
                "film_not_rendered": film,
            }));
        }
    }
    let mut out = io::stdout().lock();
    serde_json::to_writer_pretty(
        &mut out,
        &json!({
            "old_process": old.number(),
            "new_process": new.number(),
            "mean_delta_e00_limit": MEAN_LIMIT,
            "max_delta_e00_limit": MAX_LIMIT,
            "rows": rows,
        }),
    )?;
    writeln!(out)?;
    Ok(())
}

/// Installs the film stage (#479) over the film packs in the folder
/// `FILM_PACKS` names (for example the starter pack, downloaded with `gh
/// release download starter-1.0.0 -R lysarkiv/film-profiles`). Without it
/// the film recipe's rows say why the film did not render.
fn install_film_stage() {
    let Some(root) = std::env::var_os("FILM_PACKS").filter(|root| !root.is_empty()) else {
        return;
    };
    let resolver = render_core::film_stage::folder_resolver(Path::new(&root));
    render_core::film_stage::install(std::sync::Arc::new(
        render_core::film_stage::FilmAdapter::new(resolver),
    ));
}

/// The film recipe's look (#478): Kodak Portra 400 on Kodak Portra
/// Endura through Arctic 2026, from the starter pack, at the stock's own
/// settings with a little more exposure. Without its data (`FILM_PACKS`)
/// it renders as the typical recipe, and the row says why.
pub(crate) fn film_look() -> FilmLook {
    FilmLook {
        exposure_ev: 0.3,
        ..FilmLook::new(
            FilmData::new(STARTER_PORTRA_400, "Kodak Portra 400"),
            Some(FilmData::new(STARTER_ENDURA, "Kodak Portra Endura")),
            FilmData::new(STARTER_ARCTIC, "Arctic 2026"),
        )
    }
}

fn process(arg: Option<String>, name: &str) -> Result<ProcessVersion, String> {
    let arg =
        arg.ok_or_else(|| format!("missing {name} process number (usage: look-drift OLD NEW)"))?;
    arg.parse()
        .ok()
        .and_then(ProcessVersion::from_number)
        .ok_or_else(|| format!("unknown {name} process `{arg}`"))
}

fn input_path(
    input: Input,
    fixtures: &Path,
    offline: bool,
) -> Result<(PathBuf, Option<Scratch>), Box<dyn Error>> {
    match input {
        Input::Fixture(file) => Ok((fixtures.join(file), None)),
        Input::Corpus(sha256) => Ok((raw_corpus::reference_file(sha256, offline)?, None)),
        Input::SyntheticBias => {
            let mut bytes = fs::read(fixtures.join(X_PRO2))?;
            raw_loader::set_raw_exposure_bias(&mut bytes, -2.72)
                .ok_or("X-Pro2 fixture has no writable RAW exposure bias tag")?;
            let scratch = Scratch::new()?;
            let path = scratch.0.join("x-pro2-synthetic-exposure-bias.raf");
            fs::write(&path, bytes)?;
            Ok((path, Some(scratch)))
        }
    }
}

/// A temporary folder for a modified fixture copy, removed when dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> io::Result<Self> {
        let path = std::env::temp_dir().join(format!("lysarkiv-look-drift-{}", std::process::id()));
        if path.exists() {
            fs::remove_dir_all(&path)?;
        }
        fs::create_dir(&path)?;
        Ok(Self(path))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn render(
    path: &Path,
    settings: &DevelopSettings,
    control: &RenderControl<'_>,
) -> Result<RgbImage, Box<dyn Error>> {
    let rendered = render_with(path, &RenderRequest::for_settings(settings)?, control)
        .map_err(|error| format!("{}: {error}", path.display()))?;
    RgbImage::from_raw(
        rendered.dimensions.width(),
        rendered.dimensions.height(),
        rendered.rgb,
    )
    .ok_or_else(|| "invalid RGB buffer size".into())
}
