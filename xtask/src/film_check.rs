//! `film-check`: checks every film stock in a folder of film packs against
//! rules we can source, so a profile that renders wrongly shows up before
//! someone notices it on a photo.
//!
//! Each stock renders the ColorChecker chart in `film-check.json` through
//! `film-model` at the app's Film defaults, without grain or spatial
//! effects, with its mid-grey matched: Camera exposure for a slide, Print
//! exposure on its usual paper for a negative, as the Film panel's match
//! does. It reports three things:
//!
//! - **Grey balance:** the colour left in mid-grey (CIELAB chroma).
//! - **Grey crossover:** how far the lighter and darker greys drift in
//!   colour from mid-grey (yellow highlights and blue shadows, say).
//! - **Saturation:** the chart's colour patches' total chroma out over in.
//! - **Order:** sourced statements such as "Velvia 50 is more saturated than
//!   Provia 100F", checked between every installed version of each stock.
//!
//! With `--fotufilm BIN` it also renders the stocks that came from Fotufilm
//! through Fotufilm's own engine and compares. That says whether we agree
//! with the source engine, not which of the two is right.

use std::collections::{BTreeMap, HashMap};
use std::error::Error;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

use film_model::data::filter::{FilterCurve, Scale};
use film_model::data::presets::{CouplerPresets, NeutralFilters};
use film_model::data::profile::{ChannelModel, Polarity, Profile, Stage};
use film_model::data::table::SpectralTable;
use film_model::look::Scanner;
use film_model::{ColourSpace, EnlargerFilters, Look, Output, Plan, StockData};
use lightroom_import::delta_e::ciede2000;
use serde_json::{Value, json};

/// The chart: each patch's name and sRGB value (0 to 1).
type Chart = Vec<(String, [f64; 3])>;
/// A render's CIELAB value per patch.
type Labs = Vec<[f64; 3]>;

const RULES: &str = include_str!("../film-check.json");
const DEFAULT_TABLE: &str = "arctic2026beta04";
/// The chart's colour patches and its greys between white and black, by index.
const COLOURS: std::ops::Range<usize> = 0..18;
const GREYS: std::ops::Range<usize> = 19..23;
/// The ColorChecker's patches, before any `--extra-patches`.
const CHECKER: usize = 24;
/// Neutral 5, whose brightness the match keeps.
const MID_GREY: usize = 21;
/// Fotufilm's chart: patches and the gap around them, in pixels.
const PATCH: usize = 40;
const GAP: usize = 8;

pub struct Options {
    packs: PathBuf,
    table: String,
    only: Option<String>,
    fotufilm: Option<PathBuf>,
    unmix: Option<Unmix>,
    slide_gain: bool,
    crosstalk: bool,
    grey_referenced: bool,
    out: PathBuf,
    trace: Option<PathBuf>,
    continue_from: Option<(TraceStage, PathBuf)>,
    extra_patches: Option<PathBuf>,
}

/// Where a trace from another engine takes over (`--continue`).
#[derive(Clone, Copy, PartialEq)]
enum TraceStage {
    LogExposure,
    StatusA,
}

/// An experiment: read a slide's curves as Status A densities and turn
/// them into dye amounts, per pixel (as Fotufilm does) or once along the
/// grey axis (what a converted profile's curves could carry).
#[derive(Clone, Copy, PartialEq)]
enum Unmix {
    Pixel,
    Grey,
}

impl Options {
    pub fn parse(mut arguments: impl Iterator<Item = String>) -> Result<Self, String> {
        let mut packs = std::env::var_os("FILM_PACKS")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from);
        let mut table = DEFAULT_TABLE.to_owned();
        let mut only = None;
        let mut fotufilm = None;
        let mut unmix = None;
        let mut slide_gain = true;
        let mut crosstalk = false;
        let mut grey_referenced = true;
        let mut out = PathBuf::from("target/film-check/summary.json");
        let mut trace = None;
        let mut continue_from = None;
        let mut extra_patches = None;
        while let Some(arg) = arguments.next() {
            let mut value = |name: &str| {
                arguments
                    .next()
                    .ok_or_else(|| format!("{name} needs a value"))
            };
            match arg.as_str() {
                "--table" => table = value("--table")?,
                "--only" => only = Some(value("--only")?),
                "--fotufilm" => fotufilm = Some(PathBuf::from(value("--fotufilm")?)),
                "--out" => out = PathBuf::from(value("--out")?),
                "--no-slide-gain" => slide_gain = false,
                "--crosstalk" => crosstalk = true,
                "--no-grey-referenced" => grey_referenced = false,
                "--trace" => trace = Some(PathBuf::from(value("--trace")?)),
                "--extra-patches" => extra_patches = Some(PathBuf::from(value("--extra-patches")?)),
                "--continue" => {
                    let v = value("--continue")?;
                    let (stage, dir) = v
                        .split_once('=')
                        .ok_or("--continue takes STAGE=DIR, for example status_a=traces")?;
                    let stage = match stage {
                        "log_exposure" => TraceStage::LogExposure,
                        "status_a" => TraceStage::StatusA,
                        other => {
                            return Err(format!(
                                "--continue starts at log_exposure or status_a, not `{other}`"
                            ));
                        }
                    };
                    continue_from = Some((stage, PathBuf::from(dir)));
                }
                "--unmix-status-a" => {
                    unmix = Some(match value("--unmix-status-a")?.as_str() {
                        "pixel" => Unmix::Pixel,
                        "grey" => Unmix::Grey,
                        other => {
                            return Err(format!(
                                "--unmix-status-a takes pixel or grey, not `{other}`"
                            ));
                        }
                    })
                }
                _ if !arg.starts_with("--") => packs = Some(PathBuf::from(arg)),
                _ => return Err(format!("unknown film-check argument `{arg}`")),
            }
        }
        let packs = packs.ok_or("film-check needs a folder of film packs (or FILM_PACKS)")?;
        Ok(Self {
            packs,
            table,
            only,
            fotufilm,
            unmix,
            slide_gain,
            crosstalk,
            grey_referenced,
            out,
            trace,
            continue_from,
            extra_patches,
        })
    }
}

/// One installed film pack.
struct Pack {
    name: String,
    dir: PathBuf,
    data: StockData,
    filters: EnlargerFilters,
    illuminant: String,
    neutral_solved_for: Option<String>,
    profiles: Vec<Profile>,
}

/// A stock's result.
struct Measured {
    pack: String,
    stock: String,
    name: String,
    route: String,
    exposure_ev: f64,
    grey_balance: f64,
    grey_crossover: f64,
    saturation: Option<f64>,
    lab: Vec<[f64; 3]>,
}

pub fn run(options: Options) -> Result<(), Box<dyn Error>> {
    let rules: Value = serde_json::from_str(RULES)?;
    let mut chart = chart(&rules)?;
    if let Some(path) = &options.extra_patches {
        let extra: Value = serde_json::from_str(&fs::read_to_string(path)?)?;
        chart.extend(patches(&extra)?);
    }
    let packs = load_packs(&options.packs)?;
    if packs.is_empty() {
        return Err(format!("no film packs in {}", options.packs.display()).into());
    }
    let table = find_table(&packs, &options.table)?;
    let balance_limit = rules["limits"]["grey_balance"].as_f64().unwrap_or(2.0);
    let crossover_limit = rules["limits"]["grey_crossover"].as_f64().unwrap_or(6.0);
    let fotufilm_limit = rules["limits"]["fotufilm_saturation"]
        .as_f64()
        .unwrap_or(0.1);

    let mut measured = Vec::new();
    let mut failures = Vec::new();
    println!(
        "{:<28} {:<36} {:<32} {:>6} {:>6} {:>6} {:>6}",
        "pack", "stock", "route", "EV", "mid", "cross", "sat"
    );
    for pack in &packs {
        for film in &pack.profiles {
            if film.info.stage != Stage::Filming
                || options.only.as_deref().is_some_and(|only| {
                    !film.info.stock.contains(only) && !film.info.name.contains(only)
                })
            {
                continue;
            }
            let result = match measure(pack, film, &packs, &table, &chart, &options) {
                Ok(result) => result,
                Err(error) => {
                    println!("{:<28} {:<36} skipped: {error}", pack.name, film.info.stock);
                    continue;
                }
            };
            let creative = rules["not_neutral"][result.stock.as_str()].is_string();
            let balanced = creative || result.grey_balance <= balance_limit;
            let even = creative || result.grey_crossover <= crossover_limit;
            println!(
                "{:<28} {:<36} {:<32} {:>+6.2} {:>6.2} {:>6.2} {:>6}{}{}",
                result.pack,
                result.stock,
                result.route,
                result.exposure_ev,
                result.grey_balance,
                result.grey_crossover,
                result
                    .saturation
                    .map_or("-".to_owned(), |s| format!("{s:.2}")),
                if balanced {
                    ""
                } else {
                    "  mid-grey is not neutral"
                },
                if even { "" } else { "  greys cross over" }
            );
            if !balanced {
                failures.push(format!(
                    "{}/{}: mid-grey chroma {:.2} is over {balance_limit}",
                    result.pack, result.stock, result.grey_balance
                ));
            }
            if !even {
                failures.push(format!(
                    "{}/{}: greys drift {:.2} from mid-grey, over {crossover_limit}",
                    result.pack, result.stock, result.grey_crossover
                ));
            }
            measured.push(result);
        }
    }

    println!("\nSaturation order:");
    let mut order_rows = Vec::new();
    for rule in rules["order"].as_array().into_iter().flatten() {
        let (Some(more), Some(less)) = (rule["more"].as_str(), rule["less"].as_str()) else {
            continue;
        };
        for a in measured.iter().filter(|m| m.stock == more) {
            for b in measured.iter().filter(|m| m.stock == less) {
                let (Some(sa), Some(sb)) = (a.saturation, b.saturation) else {
                    continue;
                };
                let pass = sa > sb;
                println!(
                    "  {} {}/{} {sa:.2} > {}/{} {sb:.2}",
                    if pass { "ok  " } else { "FAIL" },
                    a.pack,
                    a.stock,
                    b.pack,
                    b.stock
                );
                if !pass {
                    failures.push(format!(
                        "{}/{} ({sa:.2}) should be more saturated than {}/{} ({sb:.2}): {}",
                        a.pack,
                        a.stock,
                        b.pack,
                        b.stock,
                        rule["source"].as_str().unwrap_or("")
                    ));
                }
                order_rows.push(json!({
                    "more": format!("{}/{}", a.pack, a.stock),
                    "less": format!("{}/{}", b.pack, b.stock),
                    "more_saturation": sa,
                    "less_saturation": sb,
                    "pass": pass,
                    "source": rule["source"],
                }));
            }
        }
    }

    let mut fotufilm_rows = Vec::new();
    if let Some(bin) = &options.fotufilm {
        println!("\nAgainst Fotufilm (same chart, mid-grey matched in each engine):");
        let scratch =
            std::env::temp_dir().join(format!("lysarkiv-film-check-{}", std::process::id()));
        fs::create_dir_all(&scratch)?;
        let input = scratch.join("chart.png");
        write_chart(&input, &chart)?;
        let wanted = |m: &Measured| {
            (m.route == "scan")
                .then(|| rules["fotufilm"][m.stock.as_str()].as_str())
                .flatten()
        };
        let mut ids: Vec<&str> = measured.iter().filter_map(wanted).collect();
        ids.sort_unstable();
        ids.dedup();
        let rendered = fotufilm_all(bin, &ids, &input, &scratch, &chart);
        for m in &measured {
            let Some(id) = wanted(m) else {
                continue;
            };
            match &rendered[id] {
                Ok((ev, lab)) => {
                    let ev = *ev;
                    let theirs = saturation(&chart, lab);
                    let ours = m.saturation.unwrap_or(f64::NAN);
                    // Over the ColorChecker only, so extra patches don't
                    // change it.
                    let de = lab
                        .iter()
                        .zip(&m.lab)
                        .take(CHECKER)
                        .map(|(a, b)| ciede2000(*a, *b))
                        .sum::<f64>()
                        / CHECKER as f64;
                    let close = (ours - theirs).abs() <= fotufilm_limit;
                    println!(
                        "  {}/{}: ours {ours:.2}, Fotufilm {theirs:.2} (EV {ev:+.2}), mean ΔE00 {de:.1}{}",
                        m.pack,
                        m.stock,
                        if close { "" } else { "  look into this" }
                    );
                    fotufilm_rows.push(json!({
                        "stock": format!("{}/{}", m.pack, m.stock),
                        "fotufilm_stock": id,
                        "ours": ours,
                        "fotufilm": theirs,
                        "fotufilm_exposure_ev": ev,
                        "mean_delta_e00": de,
                        "lab": lab,
                        "within_limit": close,
                    }));
                }
                Err(error) => println!("  {}/{}: Fotufilm failed: {error}", m.pack, m.stock),
            }
        }
        let _ = fs::remove_dir_all(&scratch);
    }

    let stocks: Vec<Value> = measured
        .iter()
        .map(|m| {
            json!({
                "pack": m.pack,
                "stock": m.stock,
                "name": m.name,
                "route": m.route,
                "exposure_ev": m.exposure_ev,
                "grey_balance": m.grey_balance,
                "grey_crossover": m.grey_crossover,
                "saturation": m.saturation,
                "greys_ab": GREYS.map(|i| [m.lab[i][1], m.lab[i][2]]).collect::<Vec<_>>(),
                "lab": m.lab,
            })
        })
        .collect();
    if let Some(dir) = options.out.parent() {
        fs::create_dir_all(dir)?;
    }
    let mut file = fs::File::create(&options.out)?;
    serde_json::to_writer_pretty(
        &mut file,
        &json!({
            "table": options.table,
            "stocks": stocks,
            "order": order_rows,
            "fotufilm": fotufilm_rows,
            "failures": failures,
        }),
    )?;
    writeln!(file)?;
    println!("\nWrote {}", options.out.display());
    if failures.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "{} check(s) failed:\n  {}",
            failures.len(),
            failures.join("\n  ")
        )
        .into())
    }
}

fn chart(rules: &Value) -> Result<Chart, Box<dyn Error>> {
    patches(&rules["chart"])
}

/// `{"patches": [[name, [r, g, b]], ...]}`, sRGB-encoded on 0 to 255.
fn patches(chart: &Value) -> Result<Chart, Box<dyn Error>> {
    chart["patches"]
        .as_array()
        .ok_or("a chart needs patches")?
        .iter()
        .map(|p| {
            let name = p[0].as_str().ok_or("a patch needs a name")?.to_owned();
            let rgb = std::array::from_fn(|c| p[1][c].as_f64().unwrap_or(0.0) / 255.0);
            Ok((name, rgb))
        })
        .collect()
}

fn load_packs(root: &Path) -> Result<Vec<Pack>, Box<dyn Error>> {
    let mut dirs = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        if dir.join("pack.toml").is_file() {
            dirs.push(dir);
            continue;
        }
        for entry in fs::read_dir(&dir)?.flatten() {
            if entry.path().is_dir() {
                stack.push(entry.path());
            }
        }
    }
    dirs.sort();
    dirs.into_iter().map(|dir| load_pack(&dir)).collect()
}

fn load_pack(dir: &Path) -> Result<Pack, Box<dyn Error>> {
    let manifest: toml::Table = fs::read_to_string(dir.join("pack.toml"))?.parse()?;
    let filters_section = manifest.get("filters").and_then(|f| f.as_table());
    let text = |key: &str| {
        filters_section
            .and_then(|f| f.get(key))
            .and_then(|v| v.as_str())
            .map(str::to_owned)
    };
    let optional = |path: &str| fs::read(dir.join(path)).ok();
    let data = StockData {
        couplers: optional("presets/couplers.toml")
            .map(|b| CouplerPresets::load(&b))
            .transpose()?,
        grain: None,
        neutral_filters: optional("filters/neutral_print_filters.json")
            .map(|b| NeutralFilters::load(&b))
            .transpose()?,
    };
    let filters = EnlargerFilters {
        kg3: optional("filters/heat_absorbing/schott/KG3.csv")
            .map(|b| FilterCurve::from_csv(&b, Scale::Fraction))
            .transpose()?,
        ..Default::default()
    };
    let mut profiles = Vec::new();
    if let Ok(entries) = fs::read_dir(dir.join("profiles")) {
        let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        paths.sort();
        for path in paths
            .into_iter()
            .filter(|p| p.extension().is_some_and(|e| e == "json"))
        {
            profiles.push(
                Profile::load(&fs::read(&path)?).map_err(|e| format!("{}: {e}", path.display()))?,
            );
        }
    }
    Ok(Pack {
        name: dir
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned()),
        dir: dir.to_path_buf(),
        data,
        filters,
        illuminant: text("illuminant").unwrap_or_else(|| "TH-KG3".to_owned()),
        neutral_solved_for: text("neutral_solved_for"),
        profiles,
    })
}

fn find_table(packs: &[Pack], name: &str) -> Result<SpectralTable, Box<dyn Error>> {
    for pack in packs {
        let base = pack
            .dir
            .join("luts/spectral_upsampling")
            .join(format!("{name}_reflectance_xy_tc"));
        if let (Ok(npy), Ok(toml)) = (
            fs::read(base.with_extension("npy")),
            fs::read(base.with_extension("toml")),
        ) {
            return Ok(SpectralTable::load(&npy, &toml)?);
        }
    }
    Err(format!("no pack has the table {name}").into())
}

/// The stock's usual paper, from its own pack first (the Film panel's
/// choice).
fn usual_paper<'a>(
    film: &Profile,
    own: &'a Pack,
    packs: &'a [Pack],
) -> Option<(&'a Pack, &'a Profile)> {
    let target = film
        .info
        .target_print
        .clone()
        .or_else(|| (film.info.stock == "kodak_doublex").then(|| "kodak_2302".to_owned()))?;
    std::iter::once(own)
        .chain(packs)
        .flat_map(|pack| pack.profiles.iter().map(move |p| (pack, p)))
        .find(|(_, p)| p.info.stage == Stage::Printing && p.info.stock == target)
}

fn measure(
    pack: &Pack,
    film: &Profile,
    packs: &[Pack],
    table: &SpectralTable,
    chart: &[(String, [f64; 3])],
    options: &Options,
) -> Result<Measured, Box<dyn Error>> {
    let print = film.info.polarity == Polarity::Negative;
    let unmix = options
        .unmix
        .filter(|_| !print && film.info.channel_model == ChannelModel::Colour);
    let (output, route, paper_pack) = if print {
        let (paper_pack, paper) =
            usual_paper(film, pack, packs).ok_or("its usual paper is not installed")?;
        (
            Output::Print(Box::new(paper.clone())),
            paper.info.stock.clone(),
            Some(paper_pack),
        )
    } else {
        (Output::Scan, "scan".to_owned(), None)
    };
    let filters = if pack.filters.kg3.is_some() {
        pack.filters.clone()
    } else {
        packs
            .iter()
            .find(|p| p.filters.kg3.is_some())
            .map(|p| p.filters.clone())
            .unwrap_or_default()
    };
    let mut look = Look::new(film.clone(), output, &pack.data)?
        .without_spatial_effects()
        .without_grain();
    look.input_space = ColourSpace::Srgb;
    if options.slide_gain && !print {
        look.scanner.view_gain = Scanner::SLIDE_VIEW_GAIN;
    }
    look.develop_crosstalk(options.crosstalk);
    look.develop_grey_referenced(options.grey_referenced)?;
    look.enlarger.illuminant = pack.illuminant.clone();
    look.apply_neutral_filters(pack.data.neutral_filters.as_ref());
    if let Output::Print(paper) = &look.output {
        if paper.has_monochrome_density() {
            let lookup = |pack: &Pack| {
                pack.data.neutral_filters.as_ref()?.get(
                    &paper.info.stock,
                    &look.enlarger.illuminant,
                    &film.info.stock,
                )
            };
            if let Some(base) = lookup(pack).or_else(|| paper_pack.and_then(lookup)) {
                look.enlarger.neutral_filters = base;
            }
        } else if film.info.channel_model == ChannelModel::Colour
            && pack.neutral_solved_for.as_deref() != Some(options.table.as_str())
        {
            let shifts = look.solve_neutral_filter_shifts(table, &filters)?;
            look.enlarger.neutral_filters[1] += shifts.m_filter_shift;
            look.enlarger.neutral_filters[2] += shifts.y_filter_shift;
        }
    }
    let base_print = look.enlarger.print_exposure;
    let target = luminance(decode_rgb(chart[MID_GREY].1));
    let set = |look: &mut Look, ev: f64| {
        if print {
            look.enlarger.print_exposure = base_print * 2f64.powf(ev);
        } else {
            look.exposure_ev = ev;
        }
    };
    let ev = bisect(
        |ev| {
            let mut look = look.clone();
            set(&mut look, ev);
            let plan = look.plan(table, &filters).map_err(|e| e.to_string())?;
            let unmixer = unmix.map(|mode| Unmixer::new(&plan, mode));
            Ok(luminance(render(
                &plan,
                chart[MID_GREY].1,
                unmixer.as_ref(),
            )))
        },
        target,
    )?;
    set(&mut look, ev);
    let plan = look.plan(table, &filters)?;
    let unmixer = unmix.map(|mode| Unmixer::new(&plan, mode));
    let unmixer = unmixer.as_ref();
    // With unmixing, white-balance on mid-grey as Fotufilm does for slides,
    // keeping its brightness.
    let gains = match unmixer {
        Some(_) => {
            let grey = render(&plan, chart[MID_GREY].1, unmixer);
            let y = luminance(grey);
            grey.map(|v| y / v.max(1e-9))
        }
        None => [1.0; 3],
    };
    let dyes = film_dyes(&plan);
    let own: Vec<Stages> = chart
        .iter()
        .map(|(_, rgb)| trace(&plan, &dyes, *rgb, unmixer, None))
        .collect();
    let (stages, from) = match &options.continue_from {
        None => (own, None),
        Some((stage, dir)) => {
            if *stage == TraceStage::StatusA && dyes.len() < 3 * 81 {
                return Err("continuing from status_a needs three dyes".into());
            }
            let input = read_trace(dir, &film.info.stock, chart)?;
            // Engines put log E 0 in different places: line the input's
            // mid-grey up with ours, per layer.
            let offset: [f64; 3] = std::array::from_fn(|c| {
                own[MID_GREY].log_exposure[c] - input[MID_GREY].log_exposure[c]
            });
            let stages = input
                .iter()
                .zip(chart)
                .map(|(given, (_, rgb))| {
                    let inject = match stage {
                        TraceStage::LogExposure => Inject::LogExposure(std::array::from_fn(|c| {
                            given.log_exposure[c] + offset[c]
                        })),
                        TraceStage::StatusA => Inject::StatusA(given.status_a),
                    };
                    let mut ours = trace(&plan, &dyes, *rgb, unmixer, Some(inject));
                    if *stage == TraceStage::StatusA {
                        ours.log_exposure = given.log_exposure;
                        ours.curve_density = given.curve_density;
                    }
                    ours
                })
                .collect();
            (stages, Some((*stage, offset)))
        }
    };
    let lab: Vec<[f64; 3]> = stages
        .iter()
        .map(|s| lab_of_linear(std::array::from_fn(|c| s.rgb[c] * gains[c])))
        .collect();
    if let Some(dir) = &options.trace {
        write_trace(dir, pack, film, ev, chart, &stages, &lab, from)?;
    }
    let colour = film.info.channel_model == ChannelModel::Colour;
    Ok(Measured {
        pack: pack.name.clone(),
        stock: film.info.stock.clone(),
        name: film.info.name.clone(),
        route,
        exposure_ev: ev,
        grey_balance: chroma(lab[MID_GREY]),
        grey_crossover: GREYS
            .map(|i| (lab[i][1] - lab[MID_GREY][1]).hypot(lab[i][2] - lab[MID_GREY][2]))
            .fold(0.0, f64::max),
        saturation: colour.then(|| saturation(chart, &lab)),
        lab,
    })
}

/// The exposure, in stops, at which `brightness` reaches `target`. More
/// camera exposure brightens a slide; more print exposure darkens a print.
fn bisect(
    mut brightness: impl FnMut(f64) -> Result<f64, String>,
    target: f64,
) -> Result<f64, Box<dyn Error>> {
    let (mut lo, mut hi) = (-6.0, 6.0);
    let (at_lo, at_hi) = (brightness(lo)?, brightness(hi)?);
    let rises = at_hi > at_lo;
    let below = |b: f64| (b < target) == rises;
    if below(at_hi) || !below(at_lo) {
        return Err("mid-grey cannot be matched within ±6 stops".into());
    }
    while hi - lo > 0.005 {
        let mid = (lo + hi) / 2.0;
        if below(brightness(mid)?) {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    Ok((lo + hi) / 2.0)
}

/// One sRGB-encoded patch through the plan, to linear sRGB. With `unmix`,
/// the developed slide's curve values are read as Status A densities and
/// turned into dye amounts before the scan, as Fotufilm does for slides.
fn render(plan: &Plan, encoded: [f64; 3], unmix: Option<&Unmixer>) -> [f64; 3] {
    let Some(unmix) = unmix else {
        return plan.pixel(decode_rgb(encoded)).map(decode);
    };
    let log_raw = plan.log_raw(plan.expose.expose(decode_rgb(encoded)));
    let (d, correction) = plan.develop_start(log_raw);
    let film = plan.develop_finish(log_raw, d, correction);
    plan.encode(plan.print_and_scan(unmix.apply(film)))
        .map(decode)
}

/// One chart patch at each stage of the model: the trace format both
/// engines write (see `docs/tech/film-check.md`).
struct Stages {
    /// log10 exposure of the red-, green- and blue-sensitive layers.
    log_exposure: [f64; 3],
    /// The density off the curves, before the couplers.
    curve_density: Option<[f64; 3]>,
    /// The amounts of the cyan, magenta and yellow dyes the scan sees.
    dye_amount: [f64; 3],
    /// The Status A density of those dyes, above the film base.
    status_a: [f64; 3],
    /// The slide's colour on the scanner (CIE XYZ, clear film at Y 1);
    /// none for a print.
    xyz: Option<[f64; 3]>,
    /// The linear sRGB output, before film-check's grey balance.
    rgb: [f64; 3],
}

/// A stage's values from another engine to continue from.
enum Inject {
    LogExposure([f64; 3]),
    StatusA([f64; 3]),
}

/// The film's dye spectra, channel-major, with missing values at zero.
fn film_dyes(plan: &Plan) -> Vec<f64> {
    plan.film_channel_density
        .iter()
        .map(|v| if v.is_finite() { *v } else { 0.0 })
        .collect()
}

/// One sRGB-encoded patch through the plan, keeping every stage.
fn trace(
    plan: &Plan,
    dyes: &[f64],
    encoded: [f64; 3],
    unmix: Option<&Unmixer>,
    inject: Option<Inject>,
) -> Stages {
    let own = plan.log_raw(plan.expose.expose(decode_rgb(encoded)));
    let (log_exposure, curve_density, dye_amount) = match inject {
        Some(Inject::StatusA(status_a)) => (own, None, status_a_unmix(dyes, status_a)),
        inject => {
            let log_exposure = match inject {
                Some(Inject::LogExposure(v)) => v,
                _ => own,
            };
            let (d, correction) = plan.develop_start(log_exposure);
            let film = plan.develop_finish(log_exposure, d, correction);
            let film = match unmix {
                Some(unmix) => unmix.apply(film),
                None => film,
            };
            (log_exposure, Some(d), film)
        }
    };
    let xyz = plan.print.is_none().then(|| {
        let clear = scan_xyz(plan, [0.0; 3]);
        scan_xyz(plan, dye_amount).map(|v| v / clear[1])
    });
    Stages {
        log_exposure,
        curve_density,
        dye_amount,
        status_a: status_a_of(dyes, dye_amount),
        xyz,
        rgb: plan.encode(plan.print_and_scan(dye_amount)).map(decode),
    }
}

/// The scanner's XYZ for a slide's dye amounts, as `print_and_scan` sums
/// it (before the view matrix and its gain).
fn scan_xyz(plan: &Plan, amount: [f64; 3]) -> [f64; 3] {
    let s = &plan.scan;
    let n = s.base_density.len();
    let t: Vec<f64> = (0..n)
        .map(|i| {
            let d: f64 = s.base_density[i]
                + (0..s.channels)
                    .map(|k| {
                        let dye = s.channel_density[k * n + i];
                        if dye.is_finite() {
                            amount[k] * dye
                        } else {
                            0.0
                        }
                    })
                    .sum::<f64>();
            let t = 10f64.powf(-d);
            if t.is_nan() { 0.0 } else { t }
        })
        .collect();
    std::array::from_fn(|k| {
        t.iter()
            .zip(&s.light_cmfs[k * n..(k + 1) * n])
            .map(|(a, b)| a * b)
            .sum()
    })
}

/// The Status A density of dye amounts, above the base.
fn status_a_of(dyes: &[f64], amount: [f64; 3]) -> [f64; 3] {
    let bands = status_a_bands();
    let channels = dyes.len() / 81;
    std::array::from_fn(|c| {
        let energy: f64 = bands[c]
            .iter()
            .enumerate()
            .map(|(i, b)| {
                let d: f64 = (0..channels).map(|k| amount[k] * dyes[k * 81 + i]).sum();
                b * 10f64.powf(-d)
            })
            .sum();
        -energy.max(1e-20).log10()
    })
}

fn triple(v: &Value) -> Option<[f64; 3]> {
    let a = v.as_array()?;
    (a.len() == 3).then_some(())?;
    Some([a[0].as_f64()?, a[1].as_f64()?, a[2].as_f64()?])
}

/// Another engine's trace of `stock` (`DIR/<stock>.json`), checked
/// against the chart.
fn read_trace(
    dir: &Path,
    stock: &str,
    chart: &[(String, [f64; 3])],
) -> Result<Vec<Stages>, Box<dyn Error>> {
    let path = dir.join(format!("{stock}.json"));
    let text = fs::read_to_string(&path)
        .map_err(|e| format!("no trace to continue from at {}: {e}", path.display()))?;
    let value: Value = serde_json::from_str(&text)?;
    let patches = value["patches"]
        .as_array()
        .ok_or_else(|| format!("{} has no patches", path.display()))?;
    if patches.len() != chart.len() {
        return Err(format!(
            "{} has {} patches, not {}",
            path.display(),
            patches.len(),
            chart.len()
        )
        .into());
    }
    patches
        .iter()
        .zip(chart)
        .map(|(p, (name, _))| {
            if p["name"].as_str() != Some(name.as_str()) {
                return Err(format!("{}: expected patch `{name}`", path.display()).into());
            }
            let need = |key: &str| {
                triple(&p[key]).ok_or_else(|| format!("{}: `{name}` has no {key}", path.display()))
            };
            Ok(Stages {
                log_exposure: need("log_exposure")?,
                curve_density: triple(&p["curve_density"]),
                dye_amount: need("dye_amount")?,
                status_a: need("status_a")?,
                xyz: triple(&p["xyz"]),
                rgb: [0.0; 3],
            })
        })
        .collect()
}

/// Writes `DIR/<pack>/<stock>.json` in the trace format.
#[allow(clippy::too_many_arguments)]
fn write_trace(
    dir: &Path,
    pack: &Pack,
    film: &Profile,
    ev: f64,
    chart: &[(String, [f64; 3])],
    stages: &[Stages],
    lab: &[[f64; 3]],
    from: Option<(TraceStage, [f64; 3])>,
) -> Result<(), Box<dyn Error>> {
    let notes = match from {
        None => "Lysarkiv film-model, as film-check renders it.".to_owned(),
        Some((TraceStage::StatusA, _)) => {
            "Continued from another engine's status_a: earlier stages are the input's.".to_owned()
        }
        Some((TraceStage::LogExposure, offset)) => format!(
            "Continued from another engine's log_exposure, shifted by {offset:?} per layer to line mid-grey up."
        ),
    };
    let patches: Vec<Value> = stages
        .iter()
        .zip(chart)
        .zip(lab)
        .map(|((s, (name, _)), lab)| {
            json!({
                "name": name,
                "log_exposure": s.log_exposure,
                "curve_density": s.curve_density,
                "dye_amount": s.dye_amount,
                "status_a": s.status_a,
                "xyz": s.xyz,
                "lab": lab,
            })
        })
        .collect();
    let dir = dir.join(&pack.name);
    fs::create_dir_all(&dir)?;
    let file = fs::File::create(dir.join(format!("{}.json", film.info.stock)))?;
    serde_json::to_writer_pretty(
        file,
        &json!({
            "engine": "lysarkiv",
            "stock": film.info.stock,
            "engine_stock": format!("{}/{}", pack.name, film.info.stock),
            "exposure_ev": ev,
            "patches": patches,
            "notes": notes,
        }),
    )?;
    Ok(())
}

/// Status A densities to dye amounts for one plan's slide film.
struct Unmixer {
    dyes: Vec<f64>,
    /// For the grey mode: per channel, (density, amount) along the grey
    /// axis, by rising density.
    grey: Option<[Vec<(f64, f64)>; 3]>,
}

impl Unmixer {
    fn new(plan: &Plan, mode: Unmix) -> Self {
        let dyes: Vec<f64> = plan
            .scan
            .channel_density
            .iter()
            .map(|v| if v.is_finite() { *v } else { 0.0 })
            .collect();
        let grey = (mode == Unmix::Grey).then(|| {
            let samples: Vec<([f64; 3], [f64; 3])> = (0..=900)
                .map(|i| {
                    let le = -4.0 + i as f64 * 0.01;
                    let d: [f64; 3] = std::array::from_fn(|c| plan.film_curves[c].eval(le));
                    (d, status_a_unmix(&dyes, d))
                })
                .collect();
            std::array::from_fn(|c| {
                let mut pairs: Vec<(f64, f64)> =
                    samples.iter().map(|(d, a)| (d[c], a[c])).collect();
                pairs.sort_by(|x, y| x.0.total_cmp(&y.0));
                pairs.dedup_by(|x, y| (x.0 - y.0).abs() < 1e-9);
                pairs
            })
        });
        Self { dyes, grey }
    }

    fn apply(&self, film: [f64; 3]) -> [f64; 3] {
        let Some(grey) = &self.grey else {
            return status_a_unmix(&self.dyes, film);
        };
        std::array::from_fn(|c| {
            let pairs = &grey[c];
            let d = film[c];
            let i = pairs.partition_point(|p| p.0 < d).clamp(1, pairs.len() - 1);
            let (lo, hi) = (pairs[i - 1], pairs[i]);
            let t = ((d - lo.0) / (hi.0 - lo.0)).clamp(0.0, 1.0);
            lo.1 + t * (hi.1 - lo.1)
        })
    }
}

/// Status A responsivities (ISO 5-3) on the 380-780 nm, 5 nm grid, each
/// band normalised to sum to one. Log products at 10 nm, as Fotufilm uses.
fn status_a_bands() -> [[f64; 81]; 3] {
    const TABLE: [&[(f64, f64)]; 3] = [
        &[
            (600.0, 2.568),
            (610.0, 4.638),
            (620.0, 5.000),
            (630.0, 4.871),
            (640.0, 4.604),
            (650.0, 4.286),
            (660.0, 3.900),
            (670.0, 3.551),
            (680.0, 3.165),
            (690.0, 2.776),
            (700.0, 2.383),
            (710.0, 1.970),
            (720.0, 1.551),
            (730.0, 1.141),
            (740.0, 0.741),
            (750.0, 0.341),
        ],
        &[
            (500.0, 1.650),
            (510.0, 3.822),
            (520.0, 4.782),
            (530.0, 5.000),
            (540.0, 4.906),
            (550.0, 4.644),
            (560.0, 4.221),
            (570.0, 3.609),
            (580.0, 2.766),
            (590.0, 1.579),
        ],
        &[
            (420.0, 3.602),
            (430.0, 4.819),
            (440.0, 5.000),
            (450.0, 4.912),
            (460.0, 4.620),
            (470.0, 4.040),
            (480.0, 2.989),
            (490.0, 1.566),
            (500.0, 0.165),
        ],
    ];
    TABLE.map(|band| {
        let mut out = [0.0; 81];
        for (i, v) in out.iter_mut().enumerate() {
            let nm = 380.0 + 5.0 * i as f64;
            *v = band
                .windows(2)
                .find(|w| nm >= w[0].0 && nm <= w[1].0)
                .map_or(0.0, |w| {
                    let t = (nm - w[0].0) / (w[1].0 - w[0].0);
                    let (a, b) = (10f64.powf(w[0].1 - 5.0), 10f64.powf(w[1].1 - 5.0));
                    a + t * (b - a)
                });
        }
        let sum: f64 = out.iter().sum();
        out.map(|v| v / sum)
    })
}

/// The dye amounts whose Status A densities are `target`, by Newton steps
/// kept at zero or more. `dyes` is channel-major, three by 81.
fn status_a_unmix(dyes: &[f64], target: [f64; 3]) -> [f64; 3] {
    let bands = status_a_bands();
    let dye = |k: usize, i: usize| dyes[k * 81 + i];
    let mut a = target.map(|v| v.max(0.0));
    for _ in 0..24 {
        let mut density = [0.0; 3];
        let mut jacobian = [[0.0; 3]; 3];
        for (c, band) in bands.iter().enumerate() {
            let (mut energy, mut moment) = (0.0, [0.0; 3]);
            for (i, b) in band.iter().enumerate() {
                let d: f64 = (0..3).map(|k| a[k] * dye(k, i)).sum();
                let w = b * 10f64.powf(-d);
                energy += w;
                for (k, m) in moment.iter_mut().enumerate() {
                    *m += dye(k, i) * w;
                }
            }
            let energy = energy.max(1e-20);
            density[c] = -energy.log10();
            jacobian[c] = moment.map(|m| m / energy);
        }
        let residual: [f64; 3] = std::array::from_fn(|c| density[c] - target[c]);
        if residual.iter().all(|r| r.abs() < 1e-7) {
            break;
        }
        let Some(step) = solve3(jacobian, residual) else {
            break;
        };
        for (v, s) in a.iter_mut().zip(step) {
            *v = (*v - s).max(0.0);
        }
    }
    a
}

fn solve3(m: [[f64; 3]; 3], b: [f64; 3]) -> Option<[f64; 3]> {
    let det = |m: [[f64; 3]; 3]| {
        m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
            - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
            + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0])
    };
    let d = det(m);
    if d.abs() < 1e-12 {
        return None;
    }
    Some(std::array::from_fn(|k| {
        let mut mk = m;
        for r in 0..3 {
            mk[r][k] = b[r];
        }
        det(mk) / d
    }))
}

/// Total chroma out over total chroma in, over the colour patches.
fn saturation(chart: &[(String, [f64; 3])], lab: &[[f64; 3]]) -> f64 {
    let input: f64 = COLOURS
        .map(|i| chroma(lab_of_linear(decode_rgb(chart[i].1))))
        .sum();
    let output: f64 = COLOURS.map(|i| chroma(lab[i])).sum();
    output / input
}

fn decode(v: f64) -> f64 {
    let v = v.clamp(0.0, 1.0);
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

fn decode_rgb(rgb: [f64; 3]) -> [f64; 3] {
    rgb.map(decode)
}

fn luminance([r, g, b]: [f64; 3]) -> f64 {
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

/// CIELAB (D65 white) of linear sRGB.
fn lab_of_linear([r, g, b]: [f64; 3]) -> [f64; 3] {
    let x = (0.4124 * r + 0.3576 * g + 0.1805 * b) / 0.95047;
    let y = 0.2126 * r + 0.7152 * g + 0.0722 * b;
    let z = (0.0193 * r + 0.1192 * g + 0.9505 * b) / 1.08883;
    let f = |t: f64| {
        if t > 216.0 / 24389.0 {
            t.cbrt()
        } else {
            (24389.0 / 27.0 * t + 16.0) / 116.0
        }
    };
    let (fx, fy, fz) = (f(x), f(y), f(z));
    [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
}

fn chroma(lab: [f64; 3]) -> f64 {
    lab[1].hypot(lab[2])
}

/// The chart as a 16-bit sRGB PNG: six patches by four on mid-grey.
fn write_chart(path: &Path, chart: &[(String, [f64; 3])]) -> Result<(), Box<dyn Error>> {
    let n = chart.len();
    let (w, h) = (6 * (PATCH + GAP) + GAP, n.div_ceil(6) * (PATCH + GAP) + GAP);
    let grey = chart[MID_GREY].1;
    let mut data = Vec::with_capacity(w * h * 6);
    for y in 0..h {
        for x in 0..w {
            let rgb = patch_at(x, y, n).map_or(grey, |i| chart[i].1);
            for v in rgb {
                data.extend_from_slice(&((v * 65535.0).round() as u16).to_be_bytes());
            }
        }
    }
    let mut encoder = png::Encoder::new(fs::File::create(path)?, w as u32, h as u32);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Sixteen);
    encoder.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
    encoder.write_header()?.write_image_data(&data)?;
    Ok(())
}

/// The chart patch at a pixel: six to a row, `n` in all.
fn patch_at(x: usize, y: usize, n: usize) -> Option<usize> {
    let (cx, cy) = (x.checked_sub(GAP)?, y.checked_sub(GAP)?);
    let (col, row) = (cx / (PATCH + GAP), cy / (PATCH + GAP));
    (cx % (PATCH + GAP) < PATCH && cy % (PATCH + GAP) < PATCH && col < 6)
        .then_some(row * 6 + col)
        .filter(|&i| i < n)
}

/// Each patch's mean colour (the middle half of the patch) in a rendered
/// chart of `n` patches, as CIELAB. Fotufilm writes Display P3 (with the
/// sRGB curve), so `display_p3` reads its primaries rather than sRGB's.
fn read_chart(path: &Path, n: usize, display_p3: bool) -> Result<Vec<[f64; 3]>, Box<dyn Error>> {
    let mut decoder = png::Decoder::new(std::io::BufReader::new(fs::File::open(path)?));
    decoder.set_transformations(png::Transformations::EXPAND);
    let mut reader = decoder.read_info()?;
    let mut buf = vec![0; reader.output_buffer_size().ok_or("chart too large")?];
    let info = reader.next_frame(&mut buf)?;
    let channels = info.color_type.samples();
    let sixteen = info.bit_depth == png::BitDepth::Sixteen;
    let sample = |x: usize, y: usize, c: usize| -> f64 {
        let i = (y * info.width as usize + x) * channels + c;
        if sixteen {
            f64::from(u16::from_be_bytes([buf[2 * i], buf[2 * i + 1]])) / 65535.0
        } else {
            f64::from(buf[i]) / 255.0
        }
    };
    let mut sums: BTreeMap<usize, ([f64; 3], f64)> = BTreeMap::new();
    let margin = PATCH / 4;
    for y in 0..info.height as usize {
        for x in 0..info.width as usize {
            let Some(i) = patch_at(x, y, n) else { continue };
            let (px, py) = ((x - GAP) % (PATCH + GAP), (y - GAP) % (PATCH + GAP));
            if px < margin || py < margin || px >= PATCH - margin || py >= PATCH - margin {
                continue;
            }
            let entry = sums.entry(i).or_insert(([0.0; 3], 0.0));
            for c in 0..3 {
                entry.0[c] += decode(sample(x, y, c));
            }
            entry.1 += 1.0;
        }
    }
    Ok(sums
        .values()
        .map(|(sum, n)| {
            let rgb = sum.map(|v| v / n);
            lab_of_linear(if display_p3 { p3_to_srgb(rgb) } else { rgb })
        })
        .collect())
}

/// Linear Display P3 to linear sRGB (both D65).
fn p3_to_srgb([r, g, b]: [f64; 3]) -> [f64; 3] {
    [
        1.224_940_2 * r - 0.224_940_2 * g,
        -0.042_056_9 * r + 1.042_056_9 * g,
        -0.019_637_6 * r - 0.078_636_1 * g + 1.098_273_7 * b,
    ]
}

/// Renders each Fotufilm stock once, a few at a time. Each Fotufilm run is
/// mostly start-up, so running several side by side saves most of the time.
fn fotufilm_all<'a>(
    bin: &Path,
    ids: &[&'a str],
    input: &Path,
    scratch: &Path,
    chart: &[(String, [f64; 3])],
) -> HashMap<&'a str, Result<(f64, Labs), String>> {
    let workers = std::thread::available_parallelism()
        .map_or(2, |n| n.get() / 2)
        .clamp(1, ids.len().max(1));
    let next = std::sync::atomic::AtomicUsize::new(0);
    let results = std::sync::Mutex::new(HashMap::new());
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                loop {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some(&id) = ids.get(i) else { break };
                    let result =
                        fotufilm_lab(bin, id, input, scratch, chart).map_err(|e| e.to_string());
                    results.lock().unwrap().insert(id, result);
                }
            });
        }
    });
    results.into_inner().unwrap()
}

/// Renders the chart through Fotufilm's slide route (`--paper screen`)
/// with grain, halation and regional tone off, at the exposure that keeps
/// mid-grey's brightness.
fn fotufilm_lab(
    bin: &Path,
    stock: &str,
    input: &Path,
    scratch: &Path,
    chart: &[(String, [f64; 3])],
) -> Result<(f64, Labs), Box<dyn Error>> {
    let output = scratch.join(format!("{stock}.png"));
    let lab_at = |ev: f64| -> Result<Vec<[f64; 3]>, String> {
        let status = Command::new(bin)
            .arg(input)
            .arg(&output)
            .args([
                "--stock",
                stock,
                "--paper",
                "screen",
                "--grain",
                "0",
                "--halation",
                "0",
            ])
            .args([
                "--local-tone",
                "0",
                "--depth",
                "16",
                "--ev",
                &format!("{ev:.4}"),
            ])
            .output()
            .map_err(|e| e.to_string())?;
        if !status.status.success() {
            return Err(String::from_utf8_lossy(&status.stderr).trim().to_owned());
        }
        read_chart(&output, chart.len(), true).map_err(|e| e.to_string())
    };
    let target_l = lab_of_linear(decode_rgb(chart[MID_GREY].1))[0];
    // CIELAB L* rises with luminance, so matching it matches mid-grey.
    let target = lab_y(target_l);
    let ev = bisect(|ev| Ok(lab_y(lab_at(ev)?[MID_GREY][0])), target)?;
    Ok((ev, lab_at(ev)?))
}

fn lab_y(l: f64) -> f64 {
    let f = (l + 16.0) / 116.0;
    if f > 6.0 / 29.0 {
        f * f * f
    } else {
        3.0 * (6.0f64 / 29.0).powi(2) * (f - 4.0 / 29.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_chart_reads_back_as_written() {
        let rules: Value = serde_json::from_str(RULES).unwrap();
        let mut chart = chart(&rules).unwrap();
        // Extra patches start a part-filled row.
        chart.extend((0..7).map(|i| (format!("extra {i}"), [0.1 * i as f64, 0.5, 0.9])));
        let path =
            std::env::temp_dir().join(format!("film-check-chart-{}.png", std::process::id()));
        write_chart(&path, &chart).unwrap();
        let lab = read_chart(&path, chart.len(), false).unwrap();
        let _ = fs::remove_file(&path);
        assert_eq!(lab.len(), chart.len());
        for (read, (_, rgb)) in lab.iter().zip(&chart) {
            assert!(ciede2000(*read, lab_of_linear(decode_rgb(*rgb))) < 0.01);
        }
    }

    #[test]
    fn display_p3_red_reads_as_its_own_colour() {
        // Display P3 red has luminance Y = 0.2290 (L* 54.99); read as sRGB
        // red it would be Y = 0.2126.
        let lab = lab_of_linear(p3_to_srgb([1.0, 0.0, 0.0]));
        assert!((lab[0] - 54.99).abs() < 0.05, "{lab:?}");
    }

    #[test]
    fn every_order_rule_names_its_source() {
        let rules: Value = serde_json::from_str(RULES).unwrap();
        for rule in rules["order"].as_array().unwrap() {
            assert!(rule["more"].is_string() && rule["less"].is_string());
            assert!(!rule["source"].as_str().unwrap_or("").is_empty());
        }
    }

    #[test]
    fn status_a_unmixes_back_to_the_same_dyes() {
        // Three broad, overlapping dyes, like a slide's.
        let peak = |nm: f64, centre: f64, width: f64| (-((nm - centre) / width).powi(2)).exp();
        let dyes: Vec<f64> = [640.0, 545.0, 445.0]
            .iter()
            .flat_map(|&c| (0..81).map(move |i| peak(380.0 + 5.0 * i as f64, c, 60.0)))
            .collect();
        let amount = [1.2, 0.4, 0.9];
        let back = status_a_unmix(&dyes, status_a_of(&dyes, amount));
        for (a, b) in amount.iter().zip(back) {
            assert!((a - b).abs() < 1e-5, "{amount:?} came back as {back:?}");
        }
    }
}
