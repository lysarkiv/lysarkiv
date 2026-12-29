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

use std::collections::BTreeMap;
use std::error::Error;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

use film_model::data::filter::{FilterCurve, Scale};
use film_model::data::presets::{CouplerPresets, NeutralFilters};
use film_model::data::profile::{ChannelModel, Polarity, Profile, Stage};
use film_model::data::table::SpectralTable;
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
    out: PathBuf,
}

impl Options {
    pub fn parse(mut arguments: impl Iterator<Item = String>) -> Result<Self, String> {
        let mut packs = std::env::var_os("FILM_PACKS")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from);
        let mut table = DEFAULT_TABLE.to_owned();
        let mut only = None;
        let mut fotufilm = None;
        let mut out = PathBuf::from("target/film-check/summary.json");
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
            out,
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
    let chart = chart(&rules)?;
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
            let result = match measure(pack, film, &packs, &table, &options.table, &chart) {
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
        for m in &measured {
            let Some(id) = rules["fotufilm"][m.stock.as_str()].as_str() else {
                continue;
            };
            if m.route != "scan" {
                continue;
            }
            match fotufilm_lab(bin, id, &input, &scratch, &chart) {
                Ok((ev, lab)) => {
                    let theirs = saturation(&chart, &lab);
                    let ours = m.saturation.unwrap_or(f64::NAN);
                    let de = lab
                        .iter()
                        .zip(&m.lab)
                        .map(|(a, b)| ciede2000(*a, *b))
                        .sum::<f64>()
                        / lab.len() as f64;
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
    let patches = rules["chart"]["patches"]
        .as_array()
        .ok_or("film-check.json has no chart")?;
    patches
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
        .find(|(_, p)| {
            p.info.stage == Stage::Printing
                && p.info.stock == target
                && p.info.channel_model == film.info.channel_model
        })
}

fn measure(
    pack: &Pack,
    film: &Profile,
    packs: &[Pack],
    table: &SpectralTable,
    table_name: &str,
    chart: &[(String, [f64; 3])],
) -> Result<Measured, Box<dyn Error>> {
    let print = film.info.polarity == Polarity::Negative;
    let (output, route) = if print {
        let (paper_pack, paper) =
            usual_paper(film, pack, packs).ok_or("its usual paper is not installed")?;
        let _ = paper_pack;
        (
            Output::Print(Box::new(paper.clone())),
            paper.info.stock.clone(),
        )
    } else {
        (Output::Scan, "scan".to_owned())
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
    look.enlarger.illuminant = pack.illuminant.clone();
    look.apply_neutral_filters(pack.data.neutral_filters.as_ref());
    if print
        && film.info.channel_model == ChannelModel::Colour
        && pack.neutral_solved_for.as_deref() != Some(table_name)
    {
        let shifts = look.solve_neutral_filter_shifts(table, &filters)?;
        look.enlarger.neutral_filters[1] += shifts.m_filter_shift;
        look.enlarger.neutral_filters[2] += shifts.y_filter_shift;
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
            Ok(luminance(render(&plan, chart[MID_GREY].1)))
        },
        target,
    )?;
    set(&mut look, ev);
    let plan = look.plan(table, &filters)?;
    let lab: Vec<[f64; 3]> = chart
        .iter()
        .map(|(_, rgb)| lab_of_linear(render(&plan, *rgb)))
        .collect();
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
    let rises = brightness(hi)? > brightness(lo)?;
    let below = |b: f64| (b < target) == rises;
    if below(brightness(hi)?) || !below(brightness(lo)?) {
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

/// One sRGB-encoded patch through the plan, to linear sRGB.
fn render(plan: &Plan, encoded: [f64; 3]) -> [f64; 3] {
    plan.pixel(decode_rgb(encoded)).map(decode)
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
    let (w, h) = (6 * (PATCH + GAP) + GAP, 4 * (PATCH + GAP) + GAP);
    let grey = chart[MID_GREY].1;
    let mut data = Vec::with_capacity(w * h * 6);
    for y in 0..h {
        for x in 0..w {
            let rgb = patch_at(x, y).map_or(grey, |i| chart[i].1);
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

fn patch_at(x: usize, y: usize) -> Option<usize> {
    let (cx, cy) = (x.checked_sub(GAP)?, y.checked_sub(GAP)?);
    let (col, row) = (cx / (PATCH + GAP), cy / (PATCH + GAP));
    (cx % (PATCH + GAP) < PATCH && cy % (PATCH + GAP) < PATCH && col < 6 && row < 4)
        .then_some(row * 6 + col)
}

/// Each patch's mean colour (the middle half of the patch) in a rendered
/// chart, as CIELAB.
fn read_chart(path: &Path) -> Result<Vec<[f64; 3]>, Box<dyn Error>> {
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
            let Some(i) = patch_at(x, y) else { continue };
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
        .map(|(sum, n)| lab_of_linear(sum.map(|v| v / n)))
        .collect())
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
        read_chart(&output).map_err(|e| e.to_string())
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
        let chart = chart(&rules).unwrap();
        let path =
            std::env::temp_dir().join(format!("film-check-chart-{}.png", std::process::id()));
        write_chart(&path, &chart).unwrap();
        let lab = read_chart(&path).unwrap();
        let _ = fs::remove_file(&path);
        assert_eq!(lab.len(), chart.len());
        for (read, (_, rgb)) in lab.iter().zip(&chart) {
            assert!(ciede2000(*read, lab_of_linear(decode_rgb(*rgb))) < 0.01);
        }
    }

    #[test]
    fn every_order_rule_names_its_source() {
        let rules: Value = serde_json::from_str(RULES).unwrap();
        for rule in rules["order"].as_array().unwrap() {
            assert!(rule["more"].is_string() && rule["less"].is_string());
            assert!(!rule["source"].as_str().unwrap_or("").is_empty());
        }
    }
}
