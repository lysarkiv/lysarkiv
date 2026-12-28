//! `cargo xtask bench`: the stage benchmark (#29). Runs every stage on the
//! public RAW fixtures, appends one JSON line per stage and input to the
//! local history and compares the run with a baseline.
//!
//! The stages themselves are measured by two release-built programs, each
//! printing JSON lines: `preview-service`'s `stage_bench` example (decode,
//! Develop view renders, readback, export) and the desktop's ignored
//! `stage_bench_ui_tick` test (the slider move in the real window). This
//! module adds what they cannot know (revision, machine, time), keeps the
//! history and writes the report.

use std::collections::BTreeMap;
use std::error::Error;
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

/// The history of every run on this machine (gitignored).
pub const HISTORY: &str = "bench/history.jsonl";
/// The committed reference run, replaced only with `--save-baseline`.
pub const BASELINE: &str = "bench/baseline.jsonl";
/// The record layout; bump it when a field changes meaning.
const SCHEMA: u64 = 1;
/// The default inputs: the 51 MP GFX 50R RAF first, then X-Trans and a
/// small Bayer PEF.
const FIXTURES: [&str; 3] = [
    "fixtures/raw/fujifilm-gfx-50r-iso100-compressed.raf",
    "fixtures/raw/fujifilm-x-pro2-iso500-compressed.raf",
    "fixtures/raw/pentax-k10d-iso100.pef",
];
/// Differences below this many milliseconds are never flagged: they are
/// timer and scheduler noise, whatever their percentage.
const NOISE_FLOOR_MS: f64 = 0.1;
/// Above this 1-minute load average per core when a stage starts, other
/// processes slow even its CPU time (shared caches, memory bandwidth,
/// clock), so a slower stage is shown but not counted as a regression.
const BUSY_LOAD_PER_CORE: f64 = 2.0;

#[derive(Debug, PartialEq)]
pub struct Options {
    strict: bool,
    baseline: Option<String>,
    save_baseline: bool,
    record: bool,
    repeats: u32,
    threshold: f64,
    inputs: Vec<PathBuf>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            strict: false,
            baseline: None,
            save_baseline: false,
            record: true,
            repeats: 5,
            threshold: 20.0,
            inputs: Vec::new(),
        }
    }
}

impl Options {
    pub fn parse(arguments: impl Iterator<Item = String>) -> Result<Self, Box<dyn Error>> {
        let mut options = Self::default();
        let mut arguments = arguments.peekable();
        while let Some(argument) = arguments.next() {
            let mut value = |name: &str| {
                arguments
                    .next()
                    .ok_or_else(|| format!("bench: {name} needs a value"))
            };
            match argument.as_str() {
                "--strict" => options.strict = true,
                "--save-baseline" => options.save_baseline = true,
                "--no-record" => options.record = false,
                "--baseline" => options.baseline = Some(value("--baseline")?),
                "--repeats" => {
                    options.repeats = value("--repeats")?
                        .parse()
                        .ok()
                        .filter(|repeats| *repeats > 0)
                        .ok_or("bench: --repeats needs a positive whole number")?;
                }
                "--threshold" => {
                    options.threshold = value("--threshold")?
                        .trim_end_matches('%')
                        .parse()
                        .ok()
                        .filter(|threshold: &f64| *threshold > 0.0)
                        .ok_or("bench: --threshold needs a positive percentage")?;
                }
                "--input" => options.inputs.push(PathBuf::from(value("--input")?)),
                other => return Err(format!("bench: unknown argument `{other}`").into()),
            }
        }
        Ok(options)
    }
}

pub fn run(options: Options) -> Result<(), Box<dyn Error>> {
    // Canonical paths, so an input names the same file in every run
    // however it was spelt (`..`, symbolic links).
    let root = workspace_root()?.canonicalize()?;
    let inputs: Vec<PathBuf> = if options.inputs.is_empty() {
        FIXTURES.iter().map(|path| root.join(path)).collect()
    } else {
        options.inputs.clone()
    };
    let inputs = inputs
        .iter()
        .map(|input| match input.canonicalize() {
            Ok(path) if path.is_file() => Ok(path),
            _ => Err(format!("bench: input {} not found", input.display())),
        })
        .collect::<Result<Vec<_>, _>>()?;

    let started = SystemTime::now();
    let run = rfc3339(started);
    let git_rev = git(&root, &["rev-parse", "HEAD"])?;
    // The bench folder is excluded: saving a baseline must not dirty the
    // next run.
    let git_dirty = !git(
        &root,
        &["status", "--porcelain", "--", ".", ":(exclude)bench"],
    )?
    .is_empty();
    let mut machine = machine();
    eprintln!(
        "bench: run {run} at {}{} on {}",
        short(&git_rev),
        if git_dirty { " (dirty)" } else { "" },
        machine_label(&machine)
    );

    let scratch = std::env::temp_dir().join(format!("lysarkiv-bench-{}", std::process::id()));
    std::fs::create_dir_all(&scratch)?;
    let measured = measure(&root, &scratch, &inputs, options.repeats);
    let _ = std::fs::remove_dir_all(&scratch);
    let measured = measured?;

    if let Some(gpu) = measured
        .iter()
        .find_map(|record| record.get("gpu").and_then(Value::as_str))
    {
        machine["gpu"] = json!(gpu);
    }
    let records: Vec<Value> = measured
        .into_iter()
        .map(|mut record| {
            let object = record.as_object_mut().expect("records are objects");
            object.remove("gpu");
            if let Some(input) = object.get("input").and_then(Value::as_str) {
                let input = relative_to(&root, Path::new(input));
                object.insert("input".into(), json!(input));
            }
            object.insert("schema".into(), json!(SCHEMA));
            object.insert("run".into(), json!(run));
            object.insert("git_rev".into(), json!(git_rev));
            object.insert("git_dirty".into(), json!(git_dirty));
            object.insert("machine".into(), machine.clone());
            record
        })
        .collect();

    let history = root.join(HISTORY);
    let earlier = read_records(&history)?;
    if options.record {
        append_records(&history, &records)?;
        eprintln!("bench: appended {} records to {HISTORY}", records.len());
    }
    let baseline = choose_baseline(&root, options.baseline.as_deref(), &earlier, &machine)?;
    if options.save_baseline {
        write_records(&root.join(BASELINE), &records)?;
        eprintln!("bench: saved this run as {BASELINE}");
    }
    let report = compare(&records, baseline.as_ref(), options.threshold);
    print!("{}", report.text);
    if options.strict && report.regressions > 0 {
        return Err(format!(
            "bench: {} regression(s) above {} % (--strict)",
            report.regressions, options.threshold
        )
        .into());
    }
    Ok(())
}

/// Runs both measuring programs and returns their records, the UI tick
/// first.
fn measure(
    root: &Path,
    scratch: &Path,
    inputs: &[PathBuf],
    repeats: u32,
) -> Result<Vec<Value>, Box<dyn Error>> {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let ui_out = scratch.join("ui_tick.jsonl");
    let joined: Vec<String> = inputs
        .iter()
        .map(|path| path.to_string_lossy().into_owned())
        .collect();
    eprintln!("bench: UI tick (desktop, release)");
    let status = Command::new(&cargo)
        .current_dir(root)
        .args([
            "test",
            "--release",
            "--locked",
            "-q",
            "-p",
            "lysarkiv",
            "--test",
            "checks",
            "ui_check::stage_bench_ui_tick",
            "--",
            "--ignored",
            "--exact",
            "--nocapture",
        ])
        .env("LYSARKIV_BENCH_OUT", &ui_out)
        .env("LYSARKIV_BENCH_INPUTS", joined.join("\n"))
        .env("LYSARKIV_BENCH_REPEATS", repeats.to_string())
        .stdout(Stdio::null())
        .status()?;
    if !status.success() {
        return Err(format!("bench: the UI tick stage failed ({status})").into());
    }
    let mut records = read_records(&ui_out)?;
    if !has_stage(&records, "ui_tick") {
        return Err(format!(
            "bench: the UI tick stage wrote no ui_tick record to {}",
            ui_out.display()
        )
        .into());
    }

    eprintln!("bench: decode, Develop view, readback and export (stage_bench, release)");
    let output = Command::new(&cargo)
        .current_dir(root)
        .args([
            "run",
            "--release",
            "--locked",
            "-q",
            "-p",
            "preview-service",
            "--example",
            "stage_bench",
            "--",
            "--repeats",
            &repeats.to_string(),
        ])
        .args(inputs)
        .stderr(Stdio::inherit())
        .output()?;
    if !output.status.success() {
        return Err(format!("bench: stage_bench failed ({})", output.status).into());
    }
    records.extend(parse_records(&String::from_utf8_lossy(&output.stdout))?);
    Ok(records)
}

/// The workspace root: the parent of this crate.
fn workspace_root() -> Result<PathBuf, Box<dyn Error>> {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .map(Path::to_path_buf)
        .ok_or_else(|| "bench: no workspace root".into())
}

fn git(root: &Path, arguments: &[&str]) -> Result<String, Box<dyn Error>> {
    let output = Command::new("git")
        .current_dir(root)
        .args(arguments)
        .output()?;
    if !output.status.success() {
        return Err(format!(
            "bench: git {} failed: {}",
            arguments.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        )
        .into());
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

fn short(rev: &str) -> &str {
    &rev[..rev.len().min(7)]
}

/// `path` relative to `root` with `/` separators when inside it.
fn relative_to(root: &Path, path: &Path) -> String {
    let Ok(path) = path.strip_prefix(root) else {
        return path.to_string_lossy().into_owned();
    };
    path.components()
        .map(|part| part.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

/// What identifies this machine for comparisons (no host name: the
/// baseline is committed).
fn machine() -> Value {
    let cores = std::thread::available_parallelism().map_or(0, |count| count.get());
    let mut machine = json!({
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "cores": cores,
    });
    let command = |program: &str, arguments: &[&str]| {
        Command::new(program)
            .args(arguments)
            .output()
            .ok()
            .filter(|output| output.status.success())
            .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_owned())
            .filter(|text| !text.is_empty())
    };
    if cfg!(target_os = "macos") {
        let sysctl = |name: &str| command("sysctl", &["-n", name]);
        machine["model"] = json!(sysctl("hw.model"));
        machine["cpu"] = json!(sysctl("machdep.cpu.brand_string"));
        machine["memory_gb"] = json!(
            sysctl("hw.memsize")
                .and_then(|bytes| bytes.parse::<u64>().ok())
                .map(|bytes| bytes / (1 << 30))
        );
        machine["os_version"] = json!(command("sw_vers", &["-productVersion"]));
    } else {
        let cpu = std::fs::read_to_string("/proc/cpuinfo")
            .ok()
            .and_then(|info| {
                info.lines()
                    .find(|line| line.starts_with("model name"))
                    .and_then(|line| line.split_once(':'))
                    .map(|(_, name)| name.trim().to_owned())
            });
        machine["cpu"] = json!(cpu);
        machine["os_version"] = json!(command("uname", &["-r"]));
    }
    machine
}

fn machine_label(machine: &Value) -> String {
    let text = |key: &str| machine.get(key).and_then(Value::as_str).map(str::to_owned);
    let mut label = text("cpu")
        .or_else(|| text("model"))
        .unwrap_or_else(|| text("arch").unwrap_or_default());
    if let Some(cores) = machine.get("cores").and_then(Value::as_u64) {
        let _ = write!(label, ", {cores} cores");
    }
    if let Some(gpu) = text("gpu") {
        let _ = write!(label, ", {gpu}");
    }
    label
}

/// Two machines are the same for comparison when CPU, cores, memory and
/// GPU agree (the OS version may change).
fn same_machine(a: &Value, b: &Value) -> bool {
    ["cpu", "cores", "memory_gb", "gpu", "arch"]
        .iter()
        .all(|key| a.get(key) == b.get(key))
}

fn parse_records(text: &str) -> Result<Vec<Value>, Box<dyn Error>> {
    text.lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            let value: Value = serde_json::from_str(line)
                .map_err(|error| format!("bench: bad record `{line}`: {error}"))?;
            if value.is_object() {
                Ok(value)
            } else {
                Err(format!("bench: record is not an object: `{line}`").into())
            }
        })
        .collect()
}

/// Whether any of `records` is for `stage`.
fn has_stage(records: &[Value], stage: &str) -> bool {
    records
        .iter()
        .any(|record| record.get("stage").and_then(Value::as_str) == Some(stage))
}

/// The records of a JSONL file; none when it does not exist.
fn read_records(path: &Path) -> Result<Vec<Value>, Box<dyn Error>> {
    match std::fs::read_to_string(path) {
        Ok(text) => parse_records(&text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(format!("bench: reading {}: {error}", path.display()).into()),
    }
}

fn append_records(path: &Path, records: &[Value]) -> Result<(), Box<dyn Error>> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    for record in records {
        writeln!(file, "{record}")?;
    }
    Ok(())
}

fn write_records(path: &Path, records: &[Value]) -> Result<(), Box<dyn Error>> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut text = String::new();
    for record in records {
        let _ = writeln!(text, "{record}");
    }
    std::fs::write(path, text)?;
    Ok(())
}

/// The baseline records and where they came from.
struct Baseline {
    source: String,
    records: Vec<Value>,
}

/// `--baseline FILE` (any JSONL of records), `--baseline REV` (this
/// machine's latest clean run at that revision in the history, else its
/// latest dirty one), or by default the committed baseline when it is from
/// this machine, else this machine's previous run, else the committed
/// baseline from another machine.
fn choose_baseline(
    root: &Path,
    requested: Option<&str>,
    history: &[Value],
    machine: &Value,
) -> Result<Option<Baseline>, Box<dyn Error>> {
    let on_this_machine = |record: &&Value| {
        record
            .get("machine")
            .is_some_and(|other| same_machine(other, machine))
    };
    match requested {
        Some(requested) if Path::new(requested).is_file() => Ok(Some(Baseline {
            source: requested.to_owned(),
            records: read_records(Path::new(requested))?,
        })),
        Some(requested) => {
            let rev = git(
                root,
                &["rev-parse", "--verify", &format!("{requested}^{{commit}}")],
            )
            .map_err(|_| {
                format!("bench: --baseline {requested} is neither a file nor a revision")
            })?;
            let at_rev: Vec<&Value> = history
                .iter()
                .filter(on_this_machine)
                .filter(|record| record.get("git_rev").and_then(Value::as_str) == Some(&rev))
                .collect();
            // A dirty run measured uncommitted changes on top of REV, not
            // REV itself; use one only when there is no clean run.
            let clean: Vec<&Value> = at_rev
                .iter()
                .copied()
                .filter(|record| record.get("git_dirty") == Some(&json!(false)))
                .collect();
            let (at_rev, dirty) = if clean.is_empty() {
                (at_rev, true)
            } else {
                (clean, false)
            };
            let Some(run) = at_rev.iter().filter_map(|record| run_of(record)).max() else {
                return Err(format!(
                    "bench: no run at {} on this machine in {HISTORY}; check it out and run \
                     `cargo xtask bench` there first",
                    short(&rev)
                )
                .into());
            };
            Ok(Some(Baseline {
                source: format!(
                    "{HISTORY} at {}{}",
                    short(&rev),
                    if dirty {
                        ", only runs with uncommitted changes"
                    } else {
                        ""
                    }
                ),
                records: at_rev
                    .into_iter()
                    .filter(|record| run_of(record) == Some(run))
                    .cloned()
                    .collect(),
            }))
        }
        None => {
            // The committed baseline if it was measured on this machine,
            // else this machine's previous run, else the committed baseline
            // for information (regressions don't count across machines).
            let committed = root.join(BASELINE);
            let committed = if committed.is_file() {
                Some(Baseline {
                    source: BASELINE.to_owned(),
                    records: read_records(&committed)?,
                })
            } else {
                None
            };
            if let Some(committed) = &committed
                && committed
                    .records
                    .iter()
                    .any(|record| on_this_machine(&record))
            {
                return Ok(Some(Baseline {
                    source: committed.source.clone(),
                    records: committed.records.clone(),
                }));
            }
            let Some(run) = history
                .iter()
                .filter(on_this_machine)
                .filter_map(run_of)
                .max()
            else {
                return Ok(committed);
            };
            Ok(Some(Baseline {
                source: format!("{HISTORY}, previous run"),
                records: history
                    .iter()
                    .filter(|record| run_of(record) == Some(run))
                    .cloned()
                    .collect(),
            }))
        }
    }
}

fn run_of(record: &Value) -> Option<&str> {
    record.get("run").and_then(Value::as_str)
}

struct Report {
    text: String,
    regressions: usize,
}

/// The stage, input and the median times of one record.
fn key(record: &Value) -> Option<(String, String)> {
    Some((
        record.get("stage")?.as_str()?.to_owned(),
        record.get("input")?.as_str()?.to_owned(),
    ))
}

fn number(record: &Value, field: &str) -> Option<f64> {
    record.get(field).and_then(Value::as_f64)
}

/// Compares `records` with the latest baseline record of each stage and
/// input. CPU time decides; wall time decides only where either side has
/// no CPU time.
fn compare(records: &[Value], baseline: Option<&Baseline>, threshold: f64) -> Report {
    let mut text = String::new();
    let mut by_key: BTreeMap<(String, String), &Value> = BTreeMap::new();
    let mut elsewhere = false;
    if let Some(baseline) = baseline {
        for record in &baseline.records {
            if let Some(key) = key(record) {
                by_key.insert(key, record);
            }
        }
        let first = baseline.records.first();
        let describe = |field: &str| first.and_then(|record| record.get(field));
        let _ = writeln!(
            text,
            "\nBaseline: {} (run {} at {}{})",
            baseline.source,
            describe("run").and_then(Value::as_str).unwrap_or("?"),
            describe("git_rev")
                .and_then(Value::as_str)
                .map_or("?", short),
            if describe("git_dirty") == Some(&json!(true)) {
                ", dirty"
            } else {
                ""
            }
        );
        if let (Some(theirs), Some(ours)) = (
            describe("machine"),
            records.first().and_then(|record| record.get("machine")),
        ) && !same_machine(theirs, ours)
        {
            elsewhere = true;
            let _ = writeln!(
                text,
                "Warning: the baseline is from another machine ({}); slower stages are shown \
                 but not counted as regressions.",
                machine_label(theirs)
            );
        }
    } else {
        let _ = writeln!(text, "\nNo baseline: nothing to compare with yet.");
    }
    let cores = records
        .first()
        .and_then(|record| record.pointer("/machine/cores"))
        .and_then(Value::as_f64)
        .unwrap_or(f64::INFINITY);
    let busiest = records
        .iter()
        .chain(by_key.values().copied())
        .filter_map(|record| record.pointer("/load_avg/0").and_then(Value::as_f64))
        .fold(0.0_f64, f64::max);
    if busiest > cores {
        let _ = writeln!(
            text,
            "Note: load average up to {busiest:.1} on {cores} cores; wall times are inflated, CPU times less so."
        );
    }
    if records.iter().any(|record| {
        record
            .pointer("/load_avg/0")
            .and_then(Value::as_f64)
            .is_some_and(|load| load > BUSY_LOAD_PER_CORE * cores)
    }) {
        let _ = writeln!(
            text,
            "Note: stages started at a load average over {BUSY_LOAD_PER_CORE} per core are marked \
             \"slower (busy)\", not counted as regressions; run again on a quieter machine."
        );
    }
    let _ = writeln!(
        text,
        "Flagged when the median CPU time (wall time where CPU time is missing) is over {threshold} % and \
         {NOISE_FLOOR_MS} ms slower, and even the fastest sample is slower than the baseline's median.\n"
    );
    let _ = writeln!(
        text,
        "{:<15} {:<34} {:>10} {:>10} {:>8} {:>10} {:>10} {:>8}",
        "stage", "input", "CPU ms", "base", "Δ CPU", "wall ms", "base", "Δ wall"
    );
    let mut regressions = Vec::new();
    for record in records {
        let Some(key) = key(record) else {
            continue;
        };
        let base = by_key.get(&key).copied();
        let (cpu, wall) = (number(record, "cpu_ms"), number(record, "wall_ms"));
        let (base_cpu, base_wall) = (
            base.and_then(|base| number(base, "cpu_ms")),
            base.and_then(|base| number(base, "wall_ms")),
        );
        let change = |now: Option<f64>, then: Option<f64>| match (now, then) {
            (Some(now), Some(then)) if then > 0.0 => Some((now - then, (now / then - 1.0) * 100.0)),
            _ => None,
        };
        let cpu_change = change(cpu, base_cpu);
        let wall_change = change(wall, base_wall);
        let (decisive, field, base_median) = if cpu.is_some() && base_cpu.is_some() {
            (cpu_change, "cpu_ms", base_cpu)
        } else {
            (wall_change, "wall_ms", base_wall)
        };
        // A change only counts when every sample agrees: the fastest sample
        // is slower than the baseline's median (or the slowest faster). One
        // slow outlier on a busy machine can't move a median far, but with
        // few samples it can, and this guards against that.
        let fastest = number(record, &format!("{field}_min"));
        let slowest = number(record, &format!("{field}_max"));
        let consistently = |sample: Option<f64>, slower: bool| match (sample, base_median) {
            (Some(sample), Some(base)) => (sample > base) == slower,
            _ => true,
        };
        let slower = |delta: f64, percent: f64| {
            percent > threshold && delta >= NOISE_FLOOR_MS && consistently(fastest, true)
        };
        let faster = |delta: f64, percent: f64| {
            percent < -threshold && -delta >= NOISE_FLOOR_MS && consistently(slowest, false)
        };
        let busy = record
            .pointer("/load_avg/0")
            .and_then(Value::as_f64)
            .zip(record.pointer("/machine/cores").and_then(Value::as_f64))
            .is_some_and(|(load, cores)| load > BUSY_LOAD_PER_CORE * cores);
        let verdict = match decisive {
            Some((delta, percent)) if elsewhere && slower(delta, percent) => "slower",
            Some((delta, percent)) if busy && slower(delta, percent) => "slower (busy)",
            Some((delta, percent)) if slower(delta, percent) => {
                regressions.push(format!(
                    "{} on {}: {percent:+.0} %",
                    key.0,
                    input_label(&key.1)
                ));
                "REGRESSION"
            }
            Some((delta, percent)) if faster(delta, percent) => "faster",
            Some(_) => "",
            None if base.is_none() && baseline.is_some() => "new",
            None => "",
        };
        let value = |value: Option<f64>| value.map_or("-".to_owned(), format_ms);
        let percent = |change: Option<(f64, f64)>| {
            change.map_or("".to_owned(), |(_, p)| format!("{p:+.0} %"))
        };
        let row = format!(
            "{:<15} {:<34} {:>10} {:>10} {:>8} {:>10} {:>10} {:>8}  {verdict}",
            key.0,
            input_label(&key.1),
            value(cpu),
            value(base_cpu),
            percent(cpu_change),
            value(wall),
            value(base_wall),
            percent(wall_change),
        );
        let _ = writeln!(text, "{}", row.trim_end());
    }
    if baseline.is_some() {
        if regressions.is_empty() {
            let _ = writeln!(text, "\nNo regressions.");
        } else {
            let _ = writeln!(text, "\n{} regression(s):", regressions.len());
            for regression in &regressions {
                let _ = writeln!(text, "  {regression}");
            }
        }
    }
    Report {
        text,
        regressions: regressions.len(),
    }
}

fn format_ms(value: f64) -> String {
    if value >= 100.0 {
        format!("{value:.0}")
    } else if value >= 1.0 {
        format!("{value:.2}")
    } else {
        format!("{value:.3}")
    }
}

/// The input's file stem.
fn input_label(input: &str) -> String {
    Path::new(input).file_stem().map_or_else(
        || input.to_owned(),
        |stem| stem.to_string_lossy().into_owned(),
    )
}

/// `time` as UTC `YYYY-MM-DDThh:mm:ssZ`.
fn rfc3339(time: SystemTime) -> String {
    let seconds = time
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    let (days, rest) = (seconds / 86_400, seconds % 86_400);
    let (year, month, day) = civil_from_days(days as i64);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rest / 3600,
        rest % 3600 / 60,
        rest % 60
    )
}

/// The proleptic Gregorian date `days` after 1970-01-01 (Howard Hinnant's
/// public-domain `civil_from_days`).
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let days = days + 719_468;
    let era = days.div_euclid(146_097);
    let day_of_era = days.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = (day_of_year - (153 * month_index + 2) / 5 + 1) as u32;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    } as u32;
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn record(stage: &str, cpu: Option<f64>, wall: f64) -> Value {
        json!({
            "stage": stage,
            "input": "fixtures/raw/fujifilm-gfx-50r-iso100-compressed.raf",
            "cpu_ms": cpu,
            "wall_ms": wall,
            "run": "2026-11-16T03:00:00Z",
            "git_rev": "fe80a1c0000000000000000000000000000000000",
            "git_dirty": false,
            "load_avg": [1.0, 1.0, 1.0],
            "machine": {"cpu": "Test CPU", "cores": 8, "gpu": "Test GPU"},
        })
    }

    fn baseline(records: Vec<Value>) -> Baseline {
        Baseline {
            source: "test".into(),
            records,
        }
    }

    #[test]
    fn options_parse_every_flag() {
        let options = Options::parse(
            [
                "--strict",
                "--baseline",
                "main",
                "--save-baseline",
                "--no-record",
                "--repeats",
                "3",
                "--threshold",
                "15%",
                "--input",
                "a.raf",
            ]
            .into_iter()
            .map(String::from),
        )
        .unwrap();
        assert_eq!(
            options,
            Options {
                strict: true,
                baseline: Some("main".into()),
                save_baseline: true,
                record: false,
                repeats: 3,
                threshold: 15.0,
                inputs: vec![PathBuf::from("a.raf")],
            }
        );
        assert_eq!(
            Options::parse(std::iter::empty()).unwrap(),
            Options::default()
        );
        for bad in [
            &["--repeats", "0"][..],
            &["--threshold", "x"],
            &["--baseline"],
            &["--fast"],
        ] {
            assert!(
                Options::parse(bad.iter().map(|text| text.to_string())).is_err(),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn a_missing_ui_tick_record_is_noticed() {
        assert!(!has_stage(&[], "ui_tick"));
        assert!(!has_stage(&[record("decode_warm", None, 1.0)], "ui_tick"));
        assert!(has_stage(&[record("ui_tick", None, 1.0)], "ui_tick"));
    }

    #[test]
    fn cpu_time_decides_and_small_or_noisy_changes_pass() {
        let base = baseline(vec![
            record("decode_warm", Some(100.0), 20.0),
            record("drag_frame", Some(0.20), 3.0),
            record("export_full", Some(1000.0), 300.0),
            record("ui_tick", None, 1.0),
        ]);
        let now = [
            // CPU +30 %: a regression, although wall time improved.
            record("decode_warm", Some(130.0), 15.0),
            // +50 % but only 0.1 ms: noise.
            record("drag_frame", Some(0.29), 3.0),
            // Wall +50 % on a busy machine, CPU +10 %: fine.
            record("export_full", Some(1100.0), 450.0),
            // No CPU time: wall decides, +25 %.
            record("ui_tick", None, 1.25),
            record("zoom_render", Some(5.0), 5.0),
        ];
        let report = compare(&now, Some(&base), 20.0);
        assert_eq!(report.regressions, 2, "{}", report.text);
        assert!(
            report
                .text
                .contains("decode_warm on fujifilm-gfx-50r-iso100-compressed: +30 %")
        );
        assert!(
            report
                .text
                .contains("ui_tick on fujifilm-gfx-50r-iso100-compressed: +25 %")
        );
        let zoom = report
            .text
            .lines()
            .find(|line| line.starts_with("zoom_render"))
            .unwrap();
        assert!(zoom.ends_with("new"), "{zoom}");
        // +30 % median, but one sample was as fast as before: noise.
        let mut spread = record("decode_warm", Some(130.0), 20.0);
        spread["cpu_ms_min"] = json!(95.0);
        let report = compare(&[spread.clone()], Some(&base), 20.0);
        assert_eq!(report.regressions, 0, "{}", report.text);
        spread["cpu_ms_min"] = json!(105.0);
        let report = compare(&[spread], Some(&base), 20.0);
        assert_eq!(report.regressions, 1, "{}", report.text);
        let report = compare(
            &[record("decode_warm", Some(70.0), 20.0)],
            Some(&base),
            20.0,
        );
        assert_eq!(report.regressions, 0);
        assert!(report.text.contains("faster"));
    }

    #[test]
    fn the_latest_baseline_record_of_a_stage_wins() {
        let base = baseline(vec![
            record("decode_warm", Some(10.0), 10.0),
            record("decode_warm", Some(100.0), 100.0),
        ]);
        let report = compare(
            &[record("decode_warm", Some(110.0), 110.0)],
            Some(&base),
            20.0,
        );
        assert_eq!(report.regressions, 0, "{}", report.text);
    }

    #[test]
    fn another_machine_is_called_out_and_never_a_regression() {
        let mut other = record("decode_warm", Some(100.0), 100.0);
        other["machine"]["cpu"] = json!("Other CPU");
        let report = compare(
            &[record("decode_warm", Some(200.0), 200.0)],
            Some(&baseline(vec![other])),
            20.0,
        );
        assert!(report.text.contains("another machine"), "{}", report.text);
        assert!(report.text.contains("slower"), "{}", report.text);
        assert_eq!(report.regressions, 0);
        let report = compare(&[record("decode_warm", Some(100.0), 100.0)], None, 20.0);
        assert!(report.text.contains("No baseline"));
    }

    #[test]
    fn default_baseline_is_the_previous_run_on_this_machine() {
        let root = std::env::temp_dir().join(format!("xtask-bench-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let machine = json!({"cpu": "Test CPU", "cores": 8, "gpu": "Test GPU"});
        let mut older = record("decode_warm", Some(1.0), 1.0);
        older["run"] = json!("2026-11-15T00:00:00Z");
        let newer = record("decode_warm", Some(2.0), 2.0);
        let mut elsewhere = record("decode_warm", Some(3.0), 3.0);
        elsewhere["run"] = json!("2026-11-17T00:00:00Z");
        elsewhere["machine"]["cores"] = json!(4);
        let history = vec![older, newer.clone(), elsewhere];
        let chosen = choose_baseline(&root, None, &history, &machine)
            .unwrap()
            .unwrap();
        assert_eq!(chosen.records, vec![newer.clone()]);

        // A committed baseline takes precedence; a file can be named.
        std::fs::create_dir_all(root.join("bench")).unwrap();
        let committed = record("export_full", Some(5.0), 5.0);
        write_records(&root.join(BASELINE), std::slice::from_ref(&committed)).unwrap();
        let chosen = choose_baseline(&root, None, &history, &machine)
            .unwrap()
            .unwrap();
        assert_eq!(chosen.records, vec![committed.clone()]);
        // ...unless it is from another machine and this one has a run.
        let mut foreign = committed.clone();
        foreign["machine"]["cores"] = json!(4);
        write_records(&root.join(BASELINE), std::slice::from_ref(&foreign)).unwrap();
        let chosen = choose_baseline(&root, None, &history, &machine)
            .unwrap()
            .unwrap();
        assert_eq!(chosen.records, vec![newer.clone()]);
        let chosen = choose_baseline(&root, None, &[], &machine)
            .unwrap()
            .unwrap();
        assert_eq!(chosen.records, vec![foreign]);
        write_records(&root.join(BASELINE), std::slice::from_ref(&committed)).unwrap();
        let file = root.join(BASELINE).to_string_lossy().into_owned();
        let chosen = choose_baseline(&root, Some(&file), &[], &machine)
            .unwrap()
            .unwrap();
        assert_eq!(chosen.records, vec![committed]);
        std::fs::remove_dir_all(&root).unwrap();
        assert!(
            choose_baseline(&root, None, &[], &machine)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn a_busy_machine_shows_slower_stages_without_counting_them() {
        let base = baseline(vec![record("export_full", Some(1000.0), 300.0)]);
        let mut busy = record("export_full", Some(1250.0), 400.0);
        busy["load_avg"] = json!([24.0, 20.0, 12.0]);
        let report = compare(std::slice::from_ref(&busy), Some(&base), 20.0);
        assert_eq!(report.regressions, 0, "{}", report.text);
        assert!(report.text.contains("slower (busy)"), "{}", report.text);
        busy["load_avg"] = json!([12.0, 20.0, 12.0]);
        let report = compare(&[busy], Some(&base), 20.0);
        assert_eq!(report.regressions, 1, "{}", report.text);
    }

    #[test]
    fn a_revision_baseline_prefers_clean_runs() {
        let root = workspace_root().unwrap();
        let head = git(&root, &["rev-parse", "HEAD"]).unwrap();
        let machine = json!({"cpu": "Test CPU", "cores": 8, "gpu": "Test GPU"});
        let mut clean = record("decode_warm", Some(1.0), 1.0);
        clean["git_rev"] = json!(head);
        clean["run"] = json!("2026-11-15T00:00:00Z");
        let mut dirty = clean.clone();
        dirty["git_dirty"] = json!(true);
        dirty["run"] = json!("2026-11-16T00:00:00Z");
        let history = vec![clean.clone(), dirty.clone()];
        let chosen = choose_baseline(&root, Some("HEAD"), &history, &machine)
            .unwrap()
            .unwrap();
        assert_eq!(chosen.records, vec![clean]);
        let chosen = choose_baseline(&root, Some("HEAD"), &[dirty.clone()], &machine)
            .unwrap()
            .unwrap();
        assert_eq!(chosen.records, vec![dirty]);
        assert!(chosen.source.contains("uncommitted"));
        assert!(choose_baseline(&root, Some("HEAD"), &[], &machine).is_err());
    }

    #[test]
    fn records_round_trip_through_jsonl() {
        let path = std::env::temp_dir().join(format!("xtask-bench-{}.jsonl", std::process::id()));
        let _ = std::fs::remove_file(&path);
        assert!(read_records(&path).unwrap().is_empty());
        let records = vec![record("a", Some(1.0), 1.0), record("b", None, 2.0)];
        append_records(&path, &records[..1]).unwrap();
        append_records(&path, &records[1..]).unwrap();
        assert_eq!(read_records(&path).unwrap(), records);
        std::fs::write(&path, "{\"stage\":1}\nnot json\n").unwrap();
        assert!(read_records(&path).is_err());
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn timestamps_are_utc_rfc3339() {
        assert_eq!(rfc3339(UNIX_EPOCH), "1970-01-01T00:00:00Z");
        let leap_day = UNIX_EPOCH + Duration::from_secs(951_782_400 + 3661);
        assert_eq!(rfc3339(leap_day), "2000-02-29T01:01:01Z");
        let later = UNIX_EPOCH + Duration::from_secs(1_794_800_000);
        assert_eq!(rfc3339(later), "2026-11-16T03:33:20Z");
    }

    #[test]
    fn inputs_are_recorded_relative_to_the_workspace() {
        let root = Path::new("/work/repo");
        assert_eq!(
            relative_to(root, Path::new("/work/repo/fixtures/raw/a.raf")),
            "fixtures/raw/a.raf"
        );
        assert_eq!(
            relative_to(root, Path::new("/elsewhere/b.pef")),
            "/elsewhere/b.pef"
        );
        assert_eq!(
            input_label("fixtures/raw/pentax-k10d-iso100.pef"),
            "pentax-k10d-iso100"
        );
    }
}
