//! `cargo xtask raw-corpus` (#275): runs every camera in the downloaded RAW
//! corpus through the checks the app depends on, and reports what tier each
//! one is at.
//!
//! The corpus is `xtask/raw-corpus.json`: CC0 files from the DNGLab RawDB
//! (<https://rawdb.dnglab.org>), each pinned by SHA-256 with the tier it is
//! expected at. They are downloaded once into a cache outside the
//! repository (`~/Library/Caches/pwl-raw-corpus`, or `--cache DIR`, or
//! `PWL_RAW_CORPUS_CACHE`) and never committed. `--also LIST` adds local
//! files (one path per line, `#` comments), which are only read and have no
//! expectation: Thomas's own samples go through the same checks without
//! leaving his machine.
//!
//! Each file is inspected (metadata and embedded preview, as a Library scan
//! does), decoded, and binned at the layout's coarsest factor (a whole-frame
//! scene-linear develop at 1/4 or 1/6 size). A refusal is the Unsupported
//! tier with its reason. The summary goes to `target/raw-corpus/summary.json`
//! (or `--out FILE`), and the run fails if a corpus file is not at its
//! expected tier, misses its preview, or does not develop, or if a local
//! file errors (rather than being cleanly refused) or develops non-finite
//! or black.

use std::collections::BTreeMap;
use std::error::Error;
use std::fs;
use std::io::Read;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

use raw_loader::{InspectOptions, MosaicSource, RawDecodeError, RawDecoder};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const MANIFEST: &str = "raw-corpus.json";
const CACHE_VARIABLE: &str = "PWL_RAW_CORPUS_CACHE";
/// Set by the debug build when it reruns itself in release.
const RELEASE_VARIABLE: &str = "PWL_RAW_CORPUS_RELEASE";

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Options {
    /// Local files to check too, from a list file.
    also: Option<PathBuf>,
    /// Where the downloads are kept.
    cache: Option<PathBuf>,
    /// Only the corpus files whose maker, model or path contains this.
    only: Option<String>,
    /// Do not download; a file not in the cache is skipped.
    offline: bool,
    /// Where the JSON summary goes.
    out: Option<PathBuf>,
}

impl Options {
    pub fn parse(arguments: impl Iterator<Item = String>) -> Result<Self, String> {
        let mut options = Self::default();
        let mut arguments = arguments;
        while let Some(argument) = arguments.next() {
            let mut value = |name: &str| {
                arguments
                    .next()
                    .ok_or_else(|| format!("{name} needs a value"))
            };
            match argument.as_str() {
                "--also" => options.also = Some(PathBuf::from(value("--also")?)),
                "--cache" => options.cache = Some(PathBuf::from(value("--cache")?)),
                "--only" => options.only = Some(value("--only")?),
                "--out" => options.out = Some(PathBuf::from(value("--out")?)),
                "--offline" => options.offline = true,
                other => return Err(format!("unknown raw-corpus argument `{other}`")),
            }
        }
        Ok(options)
    }
}

/// One corpus file, as the manifest lists it.
#[derive(Debug)]
struct CorpusFile {
    maker: String,
    model: String,
    path: String,
    size: u64,
    sha256: String,
    license: String,
    expect: String,
    /// For an Unsupported file, words its refusal must contain.
    reason: Option<String>,
    /// Whether the file has an embedded preview the Library can show.
    preview: bool,
}

impl CorpusFile {
    fn from_json(value: &Value) -> Result<Self, String> {
        let text = |key: &str| {
            value[key]
                .as_str()
                .map(str::to_owned)
                .ok_or_else(|| format!("a corpus entry has no `{key}`: {value}"))
        };
        let file = Self {
            maker: text("maker")?,
            model: text("model")?,
            path: text("path")?,
            size: value["size"]
                .as_u64()
                .ok_or_else(|| format!("a corpus entry has no `size`: {value}"))?,
            sha256: text("sha256")?,
            license: text("license")?,
            expect: text("expect")?,
            reason: value["reason"].as_str().map(str::to_owned),
            preview: value["preview"].as_bool().unwrap_or(true),
        };
        if !matches!(file.expect.as_str(), "validated" | "opens" | "unsupported") {
            return Err(format!("{}: unknown tier `{}`", file.path, file.expect));
        }
        if file.license != "CC0 1.0" {
            return Err(format!(
                "{}: only CC0 files belong in the corpus",
                file.path
            ));
        }
        if file.sha256.len() != 64 || !file.sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(format!("{}: not a SHA-256: {}", file.path, file.sha256));
        }
        Ok(file)
    }

    fn extension(&self) -> String {
        Path::new(&self.path)
            .extension()
            .and_then(|extension| extension.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase()
    }

    fn url(&self) -> String {
        format!(
            "https://rawdb.dnglab.org/api/download/{}/{}/{}",
            encode(&self.maker, false),
            encode(&self.model, false),
            encode(&self.path, true)
        )
    }

    fn name(&self) -> String {
        format!("{} {}: {}", self.maker, self.model, self.path)
    }
}

/// Percent-encodes a URL path segment (`/` kept when `keep_slash`).
fn encode(text: &str, keep_slash: bool) -> String {
    let mut encoded = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric()
            || matches!(byte, b'-' | b'.' | b'_' | b'~')
            || (keep_slash && byte == b'/')
        {
            encoded.push(char::from(byte));
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

fn sha256(path: &Path) -> Result<String, Box<dyn Error>> {
    let mut file = fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0_u8; 1 << 20];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

fn default_cache() -> Result<PathBuf, Box<dyn Error>> {
    if let Some(cache) = std::env::var_os(CACHE_VARIABLE) {
        return Ok(PathBuf::from(cache));
    }
    let home = std::env::var_os("HOME").ok_or("HOME is not set")?;
    Ok(PathBuf::from(home).join("Library/Caches/pwl-raw-corpus"))
}

/// The cached copy of `file`, downloaded (with `curl`) and checked against
/// its SHA-256 if it is not there yet; `None` when offline and missing.
fn fetch(
    file: &CorpusFile,
    cache: &Path,
    offline: bool,
) -> Result<Option<PathBuf>, Box<dyn Error>> {
    let target = cache.join(format!("{}.{}", file.sha256, file.extension()));
    if target.is_file() {
        if sha256(&target)? == file.sha256 {
            return Ok(Some(target));
        }
        eprintln!(
            "raw-corpus: {} changed in the cache; downloading again",
            target.display()
        );
        fs::remove_file(&target)?;
    }
    if offline {
        return Ok(None);
    }
    fs::create_dir_all(cache)?;
    let part = target.with_extension(format!("{}.part", file.extension()));
    eprintln!(
        "raw-corpus: downloading {} ({:.1} MB)",
        file.name(),
        file.size as f64 / 1e6
    );
    let status = Command::new("curl")
        .args([
            "--fail",
            "--silent",
            "--show-error",
            "--location",
            "--retry",
            "3",
            // RawDB's Retry-After runs to minutes; past this budget, or on a
            // stalled connection, the file fails and the next run resumes.
            "--retry-max-time",
            "600",
            "--connect-timeout",
            "30",
            "--speed-limit",
            "1024",
            "--speed-time",
            "60",
        ])
        .arg("--output")
        .arg(&part)
        .arg(file.url())
        .status()?;
    if !status.success() {
        let _ = fs::remove_file(&part);
        return Err(format!("downloading {} failed: {status}", file.url()).into());
    }
    let digest = sha256(&part)?;
    if digest != file.sha256 {
        let _ = fs::remove_file(&part);
        return Err(format!(
            "{}: downloaded SHA-256 {digest}, expected {}",
            file.name(),
            file.sha256
        )
        .into());
    }
    fs::rename(&part, &target)?;
    Ok(Some(target))
}

fn milliseconds(started: Instant) -> f64 {
    (started.elapsed().as_secs_f64() * 1e4).round() / 10.0
}

fn refusal(error: &RawDecodeError) -> Option<String> {
    match error {
        RawDecodeError::UnsupportedCamera { message } => Some(message.clone()),
        RawDecodeError::UnsupportedFormat { .. } => Some(error.to_string()),
        _ => None,
    }
}

/// Inspects, decodes and bins `path`. The tier is `validated`, `opens`,
/// `unsupported` (refused, with the reason) or `error` (anything else).
fn check(path: &Path) -> Value {
    let mut result = BTreeMap::<&str, Value>::new();
    let decoder = RawDecoder;
    let started = Instant::now();
    let inspection = decoder.inspect(
        path,
        InspectOptions {
            embedded_preview: true,
        },
    );
    result.insert("inspect_ms", json!(milliseconds(started)));
    let inspection = match inspection {
        Ok(inspection) => inspection,
        Err(error) => {
            let tier = if refusal(&error).is_some() {
                "unsupported"
            } else {
                "error"
            };
            result.insert("tier", json!(tier));
            result.insert(
                "reason",
                json!(refusal(&error).unwrap_or(error.to_string())),
            );
            return json!(result);
        }
    };
    let capture = &inspection.capture;
    result.insert("make", json!(capture.make));
    result.insert("model", json!(capture.model));
    result.insert(
        "preview",
        json!(inspection.preview.as_ref().map(|preview| {
            let size = preview.dimensions();
            [size.width(), size.height()]
        })),
    );
    let started = Instant::now();
    let camera = match decoder.decode(path) {
        Ok(camera) => camera,
        Err(error) => {
            result.insert("decode_ms", json!(milliseconds(started)));
            let tier = if refusal(&error).is_some() {
                "unsupported"
            } else {
                "error"
            };
            result.insert("tier", json!(tier));
            result.insert(
                "reason",
                json!(refusal(&error).unwrap_or(error.to_string())),
            );
            return json!(result);
        }
    };
    result.insert("decode_ms", json!(milliseconds(started)));
    result.insert("tier", json!(camera.support_tier().as_str()));
    let started = Instant::now();
    let binned = MosaicSource::new(camera).and_then(|source| {
        let factor = *source
            .layout()
            .bin_factors()
            .last()
            .expect("every layout bins");
        let level = source.bin(factor)?;
        Ok((source, factor, level))
    });
    result.insert("bin_ms", json!(milliseconds(started)));
    match binned {
        Ok((source, factor, level)) => {
            let image = level.image();
            let pixels = image.pixels();
            let mut mean = [0.0_f64; 3];
            let mut non_finite = 0_usize;
            for pixel in pixels {
                for (sum, value) in mean.iter_mut().zip(pixel) {
                    if value.is_finite() {
                        *sum += f64::from(*value);
                    } else {
                        non_finite += 1;
                    }
                }
            }
            let count = pixels.len().max(1) as f64;
            let mean = mean.map(|sum| (sum / count * 1e4).round() / 1e4);
            let size = image.dimensions();
            let frame = source.camera().metadata();
            result.insert("cfa", json!(format!("{:?}", source.layout())));
            result.insert(
                "bin",
                json!({
                    "factor": factor,
                    "size": [size.width(), size.height()],
                    "mean": mean,
                    "non_finite": non_finite,
                    "checksum": format!("{:016x}", image.checksum()),
                }),
            );
            result.insert("make", json!(frame.make));
            result.insert("model", json!(frame.model));
        }
        Err(error) => {
            result.insert("tier", json!("error"));
            result.insert("reason", json!(format!("binning: {error}")));
        }
    }
    json!(result)
}

/// [`check`], with a panic reported as an `error` rather than ending the run.
fn check_contained(path: &Path) -> Value {
    catch_unwind(AssertUnwindSafe(|| check(path))).unwrap_or_else(|panic| {
        let message = panic
            .downcast_ref::<String>()
            .cloned()
            .or_else(|| panic.downcast_ref::<&str>().map(|text| (*text).to_owned()))
            .unwrap_or_else(|| "panic".to_owned());
        json!({ "tier": "error", "reason": format!("panicked: {message}") })
    })
}

/// What is wrong with a corpus file's result, against its expectation.
fn problems(file: &CorpusFile, result: &Value) -> Vec<String> {
    let mut problems = Vec::new();
    let tier = result["tier"].as_str().unwrap_or("error");
    if tier != file.expect {
        problems.push(format!(
            "expected {}, got {tier}{}",
            file.expect,
            result["reason"]
                .as_str()
                .map(|reason| format!(" ({reason})"))
                .unwrap_or_default()
        ));
        return problems;
    }
    if tier == "unsupported" {
        if let Some(words) = &file.reason {
            let reason = result["reason"].as_str().unwrap_or_default();
            if !reason.contains(words.as_str()) {
                problems.push(format!("the refusal does not say `{words}`: {reason}"));
            }
        }
        return problems;
    }
    if file.preview && result["preview"].is_null() {
        problems.push("no embedded preview".to_owned());
    }
    problems.extend(develop_problems(result));
    problems
}

/// What is wrong with a local (`--also`) file's result: it has no
/// expectation, so a clean refusal is fine but an error is not.
fn local_problems(result: &Value) -> Vec<String> {
    match result["tier"].as_str().unwrap_or("error") {
        "unsupported" => Vec::new(),
        "validated" | "opens" => develop_problems(result),
        _ => vec![format!(
            "error: {}",
            result["reason"].as_str().unwrap_or("no reason")
        )],
    }
}

/// What is wrong with a binned develop: a channel that is not finite, or
/// an image that is black.
fn develop_problems(result: &Value) -> Vec<String> {
    let mut problems = Vec::new();
    let bin = &result["bin"];
    let non_finite = bin["non_finite"].as_u64();
    if non_finite != Some(0) {
        problems.push(format!(
            "the binned develop has {} non-finite samples",
            non_finite.map_or_else(|| "uncounted".to_owned(), |count| count.to_string())
        ));
    }
    let mean: Option<Vec<f64>> = bin["mean"]
        .as_array()
        .and_then(|mean| mean.iter().map(Value::as_f64).collect());
    match mean {
        Some(mean) if mean.len() == 3 && mean.iter().all(|value| value.is_finite()) => {
            if !mean.iter().any(|value| *value > 0.0) {
                problems.push("the binned develop is black".to_owned());
            }
        }
        _ => problems.push("the binned develop has no finite channel means".to_owned()),
    }
    problems
}

fn line(name: &str, result: &Value, problems: &[String]) -> String {
    let size = |value: &Value| {
        value
            .as_array()
            .map(|size| format!("{}x{}", size[0], size[1]))
            .unwrap_or_else(|| "-".to_owned())
    };
    let status = if problems.is_empty() { "ok" } else { "FAIL" };
    let detail = match result["tier"].as_str() {
        Some("unsupported" | "error") => result["reason"].as_str().unwrap_or_default().to_owned(),
        _ => format!(
            "{} {}, preview {}, bin {} {}, inspect {} ms, decode {} ms, bin {} ms",
            result["make"].as_str().unwrap_or_default(),
            result["model"].as_str().unwrap_or_default(),
            size(&result["preview"]),
            result["bin"]["factor"],
            size(&result["bin"]["size"]),
            result["inspect_ms"],
            result["decode_ms"],
            result["bin_ms"],
        ),
    };
    let mut text = format!(
        "{status:4} {:11} {name}: {detail}",
        result["tier"].as_str().unwrap_or("error")
    );
    for problem in problems {
        text.push_str(&format!("\n       {problem}"));
    }
    text
}

fn read_manifest(xtask: &Path) -> Result<Vec<CorpusFile>, Box<dyn Error>> {
    let manifest: Value = serde_json::from_str(&fs::read_to_string(xtask.join(MANIFEST))?)?;
    let files = manifest["files"]
        .as_array()
        .ok_or("raw-corpus.json has no `files`")?
        .iter()
        .map(CorpusFile::from_json)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(files)
}

/// The paths in an `--also` list; a relative one is relative to the list.
fn read_also(list: &Path) -> Result<Vec<PathBuf>, Box<dyn Error>> {
    let text = fs::read_to_string(list).map_err(|error| format!("{}: {error}", list.display()))?;
    let base = list.parent().unwrap_or(Path::new(""));
    Ok(text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| base.join(line))
        .collect())
}

/// Reruns this command from a release build: a debug decode is many times
/// slower. It runs in the same directory, so relative `--also`, `--cache`
/// and `--out` paths mean the same.
fn rerun_in_release(arguments: &[String]) -> Result<(), Box<dyn Error>> {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .ok_or("xtask is not inside the workspace")?
        .join("Cargo.toml");
    let status = Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()))
        .env(RELEASE_VARIABLE, "1")
        .arg("run")
        .arg("--manifest-path")
        .arg(manifest)
        .args([
            "--release",
            "--locked",
            "-q",
            "-p",
            "xtask",
            "--",
            "raw-corpus",
        ])
        .args(arguments)
        .status()?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("raw-corpus failed: {status}").into())
    }
}

pub fn run(arguments: impl Iterator<Item = String>) -> Result<(), Box<dyn Error>> {
    let arguments: Vec<String> = arguments.collect();
    let options = Options::parse(arguments.iter().cloned())?;
    if cfg!(debug_assertions) && std::env::var_os(RELEASE_VARIABLE).is_none() {
        return rerun_in_release(&arguments);
    }
    let xtask = Path::new(env!("CARGO_MANIFEST_DIR"));
    let root = xtask.parent().ok_or("xtask is not inside the workspace")?;
    let cache = match options.cache {
        Some(cache) => cache,
        None => default_cache()?,
    };
    let files: Vec<CorpusFile> = read_manifest(xtask)?
        .into_iter()
        .filter(|file| {
            options.only.as_deref().is_none_or(|only| {
                let only = only.to_lowercase();
                file.name().to_lowercase().contains(&only)
            })
        })
        .collect();
    let also = match &options.also {
        Some(list) => read_also(list)?,
        None => Vec::new(),
    };
    eprintln!(
        "raw-corpus: {} corpus files (cache {}), {} local files",
        files.len(),
        cache.display(),
        also.len()
    );

    let mut corpus = Vec::new();
    let mut failures = 0;
    let mut skipped = 0;
    for file in &files {
        let (result, problems) = match fetch(file, &cache, options.offline) {
            Ok(Some(path)) => {
                let result = check_contained(&path);
                let problems = problems(file, &result);
                (result, problems)
            }
            Ok(None) => {
                eprintln!("skip {}: not in the cache (offline)", file.name());
                skipped += 1;
                continue;
            }
            // RawDB rate-limits downloads (HTTP 429 with a Retry-After of
            // minutes); what was fetched stays cached for the next run.
            Err(error) => (
                json!({ "tier": "error", "reason": format!("download: {error}") }),
                vec![format!("not downloaded: {error}")],
            ),
        };
        println!("{}", line(&file.name(), &result, &problems));
        failures += usize::from(!problems.is_empty());
        let mut entry = json!({
            "maker": file.maker,
            "model": file.model,
            "path": file.path,
            "sha256": file.sha256,
            "expect": file.expect,
            "ok": problems.is_empty(),
            "problems": problems,
        });
        entry["result"] = result;
        corpus.push(entry);
    }

    let mut local = Vec::new();
    for path in &also {
        let (result, digest) = if path.is_file() {
            (check_contained(path), sha256(path).ok())
        } else {
            (json!({ "tier": "error", "reason": "not a file" }), None)
        };
        let problems = local_problems(&result);
        println!("{}", line(&path.display().to_string(), &result, &problems));
        failures += usize::from(!problems.is_empty());
        local.push(json!({
            "path": path.display().to_string(),
            "sha256": digest,
            "bytes": fs::metadata(path).map(|metadata| metadata.len()).ok(),
            "ok": problems.is_empty(),
            "problems": problems,
            "result": result,
        }));
    }

    let mut tiers = BTreeMap::<String, usize>::new();
    for entry in corpus.iter().chain(&local) {
        *tiers
            .entry(
                entry["result"]["tier"]
                    .as_str()
                    .unwrap_or("error")
                    .to_owned(),
            )
            .or_default() += 1;
    }
    let summary = json!({
        "rawler": "0.7.2",
        "corpus": corpus,
        "also": local,
        "tiers": tiers,
        "failures": failures,
        "skipped": skipped,
    });
    let out = options
        .out
        .unwrap_or_else(|| root.join("target/raw-corpus/summary.json"));
    if let Some(parent) = out.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(&out, serde_json::to_string_pretty(&summary)? + "\n")?;
    eprintln!(
        "raw-corpus: {} checked, {failures} failed, {skipped} skipped; tiers {tiers:?}; summary {}",
        corpus.len() + local.len(),
        out.display()
    );
    if failures > 0 {
        return Err(format!("{failures} files are not as expected").into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_parse() {
        let parse = |text: &str| Options::parse(text.split_whitespace().map(str::to_owned));
        assert_eq!(parse("").unwrap(), Options::default());
        assert_eq!(
            parse("--also list.txt --cache /c --only 5D --offline --out s.json").unwrap(),
            Options {
                also: Some("list.txt".into()),
                cache: Some("/c".into()),
                only: Some("5D".into()),
                offline: true,
                out: Some("s.json".into()),
            }
        );
        assert!(parse("--also").is_err());
        assert!(parse("--release").is_err());
    }

    #[test]
    fn urls_are_encoded_per_segment() {
        let file = CorpusFile {
            maker: "Canon".into(),
            model: "EOS 5D Mark II".into(),
            path: "raw_modes/Canon EOS 5D Mark II_ISO_100_RAW.CR2".into(),
            size: 1,
            sha256: "0".repeat(64),
            license: "CC0 1.0".into(),
            expect: "opens".into(),
            reason: None,
            preview: true,
        };
        assert_eq!(
            file.url(),
            "https://rawdb.dnglab.org/api/download/Canon/EOS%205D%20Mark%20II/\
             raw_modes/Canon%20EOS%205D%20Mark%20II_ISO_100_RAW.CR2"
        );
        assert_eq!(file.extension(), "cr2");
    }

    #[test]
    fn the_manifest_is_cc0_pinned_and_covers_every_validated_body() {
        let files = read_manifest(Path::new(env!("CARGO_MANIFEST_DIR"))).unwrap();
        assert!(!files.is_empty());
        let mut seen = std::collections::BTreeSet::new();
        for file in &files {
            assert!(seen.insert(&file.sha256), "{} is listed twice", file.path);
            if file.expect == "validated" {
                assert_eq!(
                    raw_loader::camera_tier(&file.maker, &file.model, &file.extension()),
                    raw_loader::SupportTier::Validated,
                    "{}",
                    file.name()
                );
            }
        }
        for body in raw_loader::VALIDATED_BODIES {
            let listed = files.iter().any(|file| {
                file.expect == "validated"
                    && file.maker.eq_ignore_ascii_case(body.make)
                    && file.model.eq_ignore_ascii_case(body.model)
            });
            let fixture = body.fixtures.iter().all(|name| {
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("../fixtures/raw")
                    .join(name)
                    .is_file()
            });
            assert!(
                listed || fixture,
                "{} {} has neither a corpus file nor a fixture",
                body.make,
                body.model
            );
        }
    }

    #[test]
    fn a_wrong_tier_is_a_problem() {
        let file = CorpusFile {
            maker: "Canon".into(),
            model: "EOS 5D Mark II".into(),
            path: "x.cr2".into(),
            size: 1,
            sha256: "0".repeat(64),
            license: "CC0 1.0".into(),
            expect: "unsupported".into(),
            reason: Some("sRAW".into()),
            preview: true,
        };
        let refused = json!({ "tier": "unsupported", "reason": "Canon sRAW and mRAW" });
        assert!(problems(&file, &refused).is_empty());
        let other = json!({ "tier": "unsupported", "reason": "Foveon" });
        assert_eq!(problems(&file, &other).len(), 1);
        let opens = json!({
            "tier": "opens",
            "preview": [1, 1],
            "bin": { "mean": [0.1, 0.1, 0.1], "non_finite": 0 }
        });
        assert_eq!(problems(&file, &opens).len(), 1);
        let file = CorpusFile {
            expect: "opens".into(),
            reason: None,
            ..file
        };
        assert!(problems(&file, &opens).is_empty());
        let black = json!({
            "tier": "opens",
            "preview": null,
            "bin": { "mean": [0.0, 0.0, 0.0], "non_finite": 0 }
        });
        assert_eq!(problems(&file, &black).len(), 2);
        // `json!` writes a NaN mean as `null`.
        let nan = json!({
            "tier": "opens",
            "preview": [1, 1],
            "bin": { "mean": [f64::NAN, 0.1, 0.1], "non_finite": 4 }
        });
        assert_eq!(problems(&file, &nan).len(), 2);
    }

    #[test]
    fn a_local_file_fails_on_an_error_but_not_a_refusal() {
        let refused = json!({ "tier": "unsupported", "reason": "a film scan" });
        assert!(local_problems(&refused).is_empty());
        for error in [
            json!({ "tier": "error", "reason": "panicked: too large" }),
            json!({ "tier": "error", "reason": "not a file" }),
            json!({}),
        ] {
            assert_eq!(local_problems(&error).len(), 1, "{error}");
        }
        let opens = json!({ "tier": "opens", "bin": { "mean": [0.1, 0.1, 0.1], "non_finite": 0 } });
        assert!(local_problems(&opens).is_empty());
        let inf =
            json!({ "tier": "validated", "bin": { "mean": [0.1, 0.1, 0.1], "non_finite": 1 } });
        assert_eq!(local_problems(&inf).len(), 1);
    }

    #[test]
    fn also_paths_are_relative_to_their_list() {
        let directory = std::env::temp_dir().join(format!("pwl-also-{}", std::process::id()));
        fs::create_dir_all(&directory).unwrap();
        let list = directory.join("list.txt");
        fs::write(&list, "# samples\nlocal.cr2\n\n/elsewhere/x.nef\n").unwrap();
        let paths = read_also(&list).unwrap();
        fs::remove_dir_all(&directory).unwrap();
        assert_eq!(
            paths,
            [
                directory.join("local.cr2"),
                PathBuf::from("/elsewhere/x.nef")
            ]
        );
    }
}
