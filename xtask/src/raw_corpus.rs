//! `cargo xtask raw-corpus` (#275): runs every camera in the downloaded RAW
//! corpus through the checks the app depends on, and reports what tier each
//! one is at.
//!
//! The corpus is `xtask/raw-corpus.json`: CC0 files from the DNGLab RawDB
//! (<https://rawdb.dnglab.org>), each pinned by SHA-256 with the tier it is
//! expected at. They are downloaded once into a cache outside the
//! repository (`~/Library/Caches/lysarkiv-raw-corpus`, or `--cache DIR`, or
//! `LYSARKIV_RAW_CORPUS_CACHE`) and never committed.
//!
//! The SHA-256 is a file's identity; where it comes from is not. Each file
//! is fetched from the first source that has it: every mirror (`--source
//! BASE`, repeatable, then `LYSARKIV_RAW_CORPUS_SOURCE`, whitespace-separated,
//! then the manifest's `mirrors`), as `BASE/<sha256>.<extension>`, the
//! cache's own layout, and last RawDB. A mirror is the cache's files
//! uploaded as they are, for example as release assets; only CC0 files may
//! be mirrored, and the manifest admits no others.
//!
//! An entry may pin its whole-frame develop (`develop`: the process,
//! dimensions and the FNV-1a RGB-f32 checksum, as `fixtures/raw` pins its
//! fixtures), or several, one a process (`develop` as a list); process 4
//! is what the fixtures are pinned at, and a later one pins what it
//! changes for that file (the iPhone 15 Pro's JPEG XL decode, #290). A pinned
//! `validated` entry is how a body in `raw_loader::VALIDATED_BODIES` is
//! validated without a fixture in the repository (#281); a test holds every
//! body to one or the other. `--also LIST` adds local
//! files (one path per line, `#` comments), which are only read and have no
//! expectation: Thomas's own samples go through the same checks without
//! leaving his machine.
//!
//! Each file is inspected (metadata and embedded preview, as a Library scan
//! does), decoded, and binned at the layout's coarsest factor (a whole-frame
//! scene-linear develop at 1/4 or 1/6 size). A refusal is the Unsupported
//! tier with its reason. The summary goes to `target/raw-corpus/summary.json`
//! (or `--out FILE`), and the run fails if a corpus file is not at its
//! expected tier, misses its preview, does not develop, or develops other
//! than its pin, or if a local
//! file errors (rather than being cleanly refused) or develops non-finite
//! or black.

use std::collections::BTreeMap;
use std::error::Error;
use std::fs;
use std::io::Read;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use image_domain::ProcessVersion;
use raw_loader::{
    InspectOptions, JpegXlDecoding, MosaicSource, RawDecodeError, RawDecoder, RawDeveloper,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const MANIFEST: &str = "raw-corpus.json";
const CACHE_VARIABLE: &str = "LYSARKIV_RAW_CORPUS_CACHE";
const SOURCE_VARIABLE: &str = "LYSARKIV_RAW_CORPUS_SOURCE";
/// The process an unpinned corpus file is developed at, as the fixtures
/// are pinned.
const DEFAULT_PROCESS: ProcessVersion = ProcessVersion::V4;
/// Set by the debug build when it reruns itself in release.
const RELEASE_VARIABLE: &str = "LYSARKIV_RAW_CORPUS_RELEASE";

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
    /// Mirrors to fetch from before the manifest's (base URLs).
    sources: Vec<String>,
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
                "--source" => options
                    .sources
                    .push(value("--source")?.trim_end_matches('/').to_owned()),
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
    /// Its pinned develops, at most one a process.
    develop: Vec<DevelopPin>,
}

/// A corpus file's develop at one process.
#[derive(Debug, Clone, PartialEq, Eq)]
struct DevelopPin {
    process: ProcessVersion,
    dimensions: [u32; 2],
    /// FNV-1a over the RGB-f32 pixels, 16 hex digits.
    checksum: String,
}

impl DevelopPin {
    fn from_json(value: &Value) -> Result<Self, String> {
        let process = value["process"]
            .as_u64()
            .and_then(|number| u32::try_from(number).ok())
            .and_then(ProcessVersion::from_number)
            .ok_or_else(|| format!("a develop pin has no known `process`: {value}"))?;
        let dimensions = value["dimensions"]
            .as_array()
            .filter(|size| size.len() == 2)
            .and_then(|size| {
                Some([
                    u32::try_from(size[0].as_u64()?).ok()?,
                    u32::try_from(size[1].as_u64()?).ok()?,
                ])
            })
            .ok_or_else(|| format!("a develop pin has no `dimensions`: {value}"))?;
        let checksum = value["checksum"]
            .as_str()
            .filter(|text| text.len() == 16 && text.bytes().all(|b| b.is_ascii_hexdigit()))
            .ok_or_else(|| format!("a develop pin has no 16-digit `checksum`: {value}"))?
            .to_ascii_lowercase();
        Ok(Self {
            process,
            dimensions,
            checksum,
        })
    }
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
            develop: match &value["develop"] {
                Value::Null => Vec::new(),
                Value::Array(pins) => pins
                    .iter()
                    .map(DevelopPin::from_json)
                    .collect::<Result<_, _>>()?,
                pin => vec![DevelopPin::from_json(pin)?],
            },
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
        if !file.develop.is_empty() && file.expect == "unsupported" {
            return Err(format!("{}: an unsupported file has no develop", file.path));
        }
        for (index, pin) in file.develop.iter().enumerate() {
            if file.develop[..index]
                .iter()
                .any(|other| other.process == pin.process)
            {
                return Err(format!(
                    "{}: two develop pins at process {}",
                    file.path,
                    pin.process.number()
                ));
            }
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

    /// Where to fetch the file from, in order: each mirror, then RawDB.
    fn urls(&self, mirrors: &[String]) -> Vec<String> {
        mirrors
            .iter()
            .map(|base| {
                format!(
                    "{}/{}.{}",
                    base.trim_end_matches('/'),
                    self.sha256,
                    self.extension()
                )
            })
            .chain([self.url()])
            .collect()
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

    /// The processes it is developed at: its pins', or [`DEFAULT_PROCESS`].
    fn processes(&self) -> Vec<ProcessVersion> {
        if self.develop.is_empty() {
            vec![DEFAULT_PROCESS]
        } else {
            self.develop.iter().map(|pin| pin.process).collect()
        }
    }
}

/// Percent-encodes a URL path segment (`/` kept when `keep_slash`).
pub(crate) fn encode(text: &str, keep_slash: bool) -> String {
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

pub(crate) fn sha256(path: &Path) -> Result<String, Box<dyn Error>> {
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

struct Cache {
    current: PathBuf,
    legacy: Option<PathBuf>,
}

impl Cache {
    fn under(home: &Path) -> Self {
        let parent = home.join("Library/Caches");
        Self {
            current: parent.join("lysarkiv-raw-corpus"),
            legacy: Some(parent.join("pwl-raw-corpus")),
        }
    }
}

fn cache_for(path: Option<PathBuf>) -> Result<Cache, Box<dyn Error>> {
    if let Some(current) = path.or_else(|| lysarkiv_env::var_os(CACHE_VARIABLE).map(PathBuf::from))
    {
        return Ok(Cache {
            current,
            legacy: None,
        });
    }
    let home = std::env::var_os("HOME").ok_or("HOME is not set")?;
    Ok(Cache::under(Path::new(&home)))
}

/// The cached copy of `file`, downloaded (with `curl`) and checked against
/// its SHA-256 if it is not there yet; `None` when offline and missing.
fn fetch(
    file: &CorpusFile,
    cache: &Cache,
    mirrors: &[String],
    offline: bool,
) -> Result<Option<PathBuf>, Box<dyn Error>> {
    let name = format!("{}.{}", file.sha256, file.extension());
    let target = cache.current.join(&name);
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
    if let Some(legacy) = &cache.legacy {
        let path = legacy.join(&name);
        if path.is_file() {
            if sha256(&path)? == file.sha256 {
                return Ok(Some(path));
            }
            eprintln!("raw-corpus: ignoring {} (hash changed)", path.display());
        }
    }
    if offline {
        return Ok(None);
    }
    fs::create_dir_all(&cache.current)?;
    let part = target.with_extension(format!("{}.part", file.extension()));
    eprintln!(
        "raw-corpus: downloading {} ({:.1} MB)",
        file.name(),
        file.size as f64 / 1e6
    );
    let mut failures = Vec::new();
    for url in file.urls(mirrors) {
        match download(file, &url, &part) {
            Ok(()) => {
                fs::rename(&part, &target)?;
                return Ok(Some(target));
            }
            Err(error) => {
                let _ = fs::remove_file(&part);
                failures.push(error.to_string());
            }
        }
    }
    Err(failures.join("; ").into())
}

/// How long one file may take in all, counting waits for rate limits (HTTP
/// 429 or 503 with a `Retry-After`) and retries after connection errors:
/// RawDB asks for about nine minutes once a few hundred MB have been fetched.
/// Past it the file fails and the next run resumes.
const RETRY_BUDGET: Duration = Duration::from_secs(900);
/// Retries after a connection error (curl's own `--retry` is not used: it
/// also waits out a `Retry-After`, outside [`RETRY_BUDGET`]).
const TRANSPORT_RETRIES: u32 = 3;

/// How long to wait before trying a failed download again, if at all:
/// a rate limit's `Retry-After`, or a short back-off after a connection
/// error, as long as the file stays within [`RETRY_BUDGET`] since its first
/// attempt.
fn retry_wait(
    elapsed: Duration,
    http_code: &str,
    curl_exit: Option<i32>,
    retry_after: Option<u64>,
    transport_retries: u32,
) -> Option<Duration> {
    let http_error = http_code.starts_with('4') || http_code.starts_with('5');
    // Could not resolve or connect, timed out or stalled, or the connection
    // dropped mid-transfer.
    let transient =
        curl_exit.is_some_and(|code| matches!(code, 6 | 7 | 18 | 28 | 35 | 52 | 55 | 56));
    let wait = match http_code {
        "429" | "503" => Duration::from_secs(retry_after?),
        _ if !http_error && transient && transport_retries < TRANSPORT_RETRIES => {
            Duration::from_secs(1 << transport_retries)
        }
        _ => return None,
    };
    (elapsed.saturating_add(wait) <= RETRY_BUDGET).then_some(wait)
}

/// Downloads `url` to `part` and checks it is `file`, waiting out rate limits
/// and retrying connection errors within [`RETRY_BUDGET`].
fn download(file: &CorpusFile, url: &str, part: &Path) -> Result<(), Box<dyn Error>> {
    download_to("raw-corpus", url, part)?;
    let digest = sha256(part)?;
    if digest != file.sha256 {
        return Err(format!(
            "{url}: downloaded SHA-256 {digest}, expected {}",
            file.sha256
        )
        .into());
    }
    Ok(())
}

pub(crate) fn download_to(source: &str, url: &str, part: &Path) -> Result<(), Box<dyn Error>> {
    let headers = part.with_extension("headers");
    let started = Instant::now();
    let mut transport_retries = 0;
    let result = loop {
        let _ = fs::remove_file(&headers);
        let output = Command::new("curl")
            .args([
                "--fail",
                "--silent",
                "--show-error",
                "--location",
                // A stalled connection fails rather than hangs.
                "--connect-timeout",
                "30",
                "--speed-limit",
                "1024",
                "--speed-time",
                "60",
                "--write-out",
                "%{http_code}",
            ])
            .arg("--dump-header")
            .arg(&headers)
            .arg("--output")
            .arg(part)
            .arg(url)
            .output()?;
        if output.status.success() {
            break Ok(());
        }
        let code = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        let after = retry_after(&fs::read_to_string(&headers).unwrap_or_default());
        match retry_wait(
            started.elapsed(),
            &code,
            output.status.code(),
            after,
            transport_retries,
        ) {
            Some(wait) => {
                if matches!(code.as_str(), "429" | "503") {
                    eprintln!(
                        "{source}: {url} is rate-limited (HTTP {code}); waiting {} s",
                        wait.as_secs()
                    );
                } else {
                    transport_retries += 1;
                    eprintln!(
                        "{source}: {url} failed ({}); retrying in {} s",
                        output.status,
                        wait.as_secs()
                    );
                }
                std::thread::sleep(wait);
            }
            None => {
                break Err(format!(
                    "downloading {url} failed after {} s: HTTP {code}, {} ({})",
                    started.elapsed().as_secs(),
                    output.status,
                    String::from_utf8_lossy(&output.stderr).trim()
                ));
            }
        }
    };
    let _ = fs::remove_file(&headers);
    Ok(result?)
}

/// The last response's `Retry-After`, in seconds (at least one).
fn retry_after(headers: &str) -> Option<u64> {
    headers
        .lines()
        .rev()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.trim()
                .eq_ignore_ascii_case("retry-after")
                .then(|| value.trim().parse::<u64>().ok())
                .flatten()
        })
        .map(|seconds| seconds.max(1))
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

/// The checksum of `path` decoded for `process` and developed at it, which
/// must be `camera`'s fingerprint.
fn direct_develop(
    path: &Path,
    process: ProcessVersion,
    camera: &raw_loader::CameraRaw,
) -> Result<u64, String> {
    let direct = RawDecoder
        .decode_as(path, JpegXlDecoding::for_process(process), None)
        .map_err(|error| error.to_string())?;
    if direct.metadata().fingerprint != camera.metadata().fingerprint {
        return Err("the fingerprint differs".to_owned());
    }
    RawDeveloper
        .develop_for_process(&direct, process)
        .map(|image| image.checksum())
        .map_err(|error| error.to_string())
}

/// Inspects, decodes and bins `path`, and develops it whole at each of
/// `processes` (`develop`, one entry a process). The tier is `validated`,
/// `opens`, `unsupported` (refused, with the reason) or `error` (anything
/// else).
fn check(path: &Path, processes: &[ProcessVersion]) -> Value {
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
            if tier == "unsupported" {
                // What the Library shows instead (#282).
                let started = Instant::now();
                let preview = decoder.unsupported_preview(path);
                result.insert(
                    "preview",
                    json!(preview.map(|(preview, _)| {
                        let size = preview.dimensions();
                        [size.width(), size.height()]
                    })),
                );
                result.insert("preview_ms", json!(milliseconds(started)));
            }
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
    let mut develops = Vec::new();
    for &process in processes {
        let started = Instant::now();
        match RawDeveloper.develop_for_process(&camera, process) {
            Ok(image) => {
                let mut maximum = [f32::NEG_INFINITY; 3];
                for pixel in image.pixels() {
                    for (most, value) in maximum.iter_mut().zip(pixel) {
                        *most = most.max(*value);
                    }
                }
                let size = image.dimensions();
                let ms = milliseconds(started);
                let mut develop = json!({
                    "process": process.number(),
                    "dimensions": [size.width(), size.height()],
                    "checksum": format!("{:016x}", image.checksum()),
                    "maximum": maximum,
                    "ms": ms,
                });
                // A JPEG XL frame opened for its process decodes its
                // codestreams once (#296); it must develop the same.
                if camera.jpeg_xl_decoding().is_some() {
                    let started = Instant::now();
                    match direct_develop(path, process, &camera) {
                        Ok(checksum) if checksum == image.checksum() => {
                            develop["decode_as_ms"] = json!(milliseconds(started));
                        }
                        Ok(checksum) => {
                            result.insert("tier", json!("error"));
                            result.insert(
                                "reason",
                                json!(format!(
                                    "process {} develops {checksum:016x} decoded for it",
                                    process.number()
                                )),
                            );
                            return json!(result);
                        }
                        Err(error) => {
                            result.insert("tier", json!("error"));
                            result.insert(
                                "reason",
                                json!(format!("process {} decode: {error}", process.number())),
                            );
                            return json!(result);
                        }
                    }
                }
                develops.push(develop);
            }
            Err(error) => {
                result.insert("tier", json!("error"));
                result.insert(
                    "reason",
                    json!(format!("process {} develop: {error}", process.number())),
                );
                return json!(result);
            }
        }
    }
    if !develops.is_empty() {
        result.insert("develop", json!(develops));
    }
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
fn check_contained(path: &Path, processes: &[ProcessVersion]) -> Value {
    catch_unwind(AssertUnwindSafe(|| check(path, processes))).unwrap_or_else(|panic| {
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
    for pin in &file.develop {
        let develop = result["develop"]
            .as_array()
            .and_then(|develops| {
                develops.iter().find(|develop| {
                    develop["process"].as_u64() == Some(pin.process.number().into())
                })
            })
            .unwrap_or(&Value::Null);
        let dimensions = develop["dimensions"]
            .as_array()
            .map(|size| size.iter().filter_map(Value::as_u64).collect::<Vec<_>>());
        let checksum = develop["checksum"].as_str();
        if dimensions.as_deref() != Some(&pin.dimensions.map(u64::from)[..])
            || checksum != Some(pin.checksum.as_str())
        {
            problems.push(format!(
                "the process {} develop is {} {}, pinned {}x{} {}",
                pin.process.number(),
                dimensions.map_or_else(
                    || "-".to_owned(),
                    |size| size
                        .iter()
                        .map(u64::to_string)
                        .collect::<Vec<_>>()
                        .join("x")
                ),
                checksum.unwrap_or("-"),
                pin.dimensions[0],
                pin.dimensions[1],
                pin.checksum
            ));
        }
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
        Some("unsupported") => format!(
            "{}; preview {}",
            result["reason"].as_str().unwrap_or_default(),
            size(&result["preview"])
        ),
        Some("error") => result["reason"].as_str().unwrap_or_default().to_owned(),
        _ => format!(
            "{} {}, preview {}, bin {} {}, inspect {} ms, decode {} ms, bin {} ms{}",
            result["make"].as_str().unwrap_or_default(),
            result["model"].as_str().unwrap_or_default(),
            size(&result["preview"]),
            result["bin"]["factor"],
            size(&result["bin"]["size"]),
            result["inspect_ms"],
            result["decode_ms"],
            result["bin_ms"],
            result["develop"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|develop| format!(
                    ", process {} develop {} {} in {} ms",
                    develop["process"],
                    size(&develop["dimensions"]),
                    develop["checksum"].as_str().unwrap_or("-"),
                    develop["ms"]
                ))
                .collect::<String>(),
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

/// The manifest's files and its mirrors (base URLs).
fn read_manifest(xtask: &Path) -> Result<(Vec<CorpusFile>, Vec<String>), Box<dyn Error>> {
    let manifest: Value = serde_json::from_str(&fs::read_to_string(xtask.join(MANIFEST))?)?;
    let files = manifest["files"]
        .as_array()
        .ok_or("raw-corpus.json has no `files`")?
        .iter()
        .map(CorpusFile::from_json)
        .collect::<Result<Vec<_>, _>>()?;
    let mirrors = match &manifest["mirrors"] {
        Value::Null => Vec::new(),
        Value::Array(mirrors) => mirrors
            .iter()
            .map(|mirror| {
                mirror
                    .as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| format!("a mirror is not a URL: {mirror}"))
            })
            .collect::<Result<_, _>>()?,
        other => return Err(format!("raw-corpus.json `mirrors` is not a list: {other}").into()),
    };
    Ok((files, mirrors))
}

/// Every mirror, in the order they are tried: `--source`, then
/// `LYSARKIV_RAW_CORPUS_SOURCE`, then the manifest's.
fn mirrors(options: &[String], variable: Option<&str>, manifest: &[String]) -> Vec<String> {
    options
        .iter()
        .map(String::as_str)
        .chain(variable.into_iter().flat_map(str::split_whitespace))
        .chain(manifest.iter().map(String::as_str))
        .map(|base| base.trim_end_matches('/').to_owned())
        .filter(|base| !base.is_empty())
        .collect()
}

/// Resolve a pinned reference photo through the same cache and mirrors as the corpus check.
pub fn reference_file(sha256: &str, offline: bool) -> Result<PathBuf, Box<dyn Error>> {
    let (files, manifest_mirrors) = read_manifest(Path::new(env!("CARGO_MANIFEST_DIR")))?;
    let file = files
        .iter()
        .find(|file| file.sha256 == sha256)
        .ok_or_else(|| format!("RAW corpus has no entry for {sha256}"))?;
    let cache = cache_for(None)?;
    let variable = lysarkiv_env::var(SOURCE_VARIABLE);
    let mirrors = mirrors(&[], variable.as_deref(), &manifest_mirrors);
    fetch(file, &cache, &mirrors, offline)?
        .ok_or_else(|| format!("{} is not in the RAW corpus cache (offline)", file.name()).into())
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
    if cfg!(debug_assertions) && lysarkiv_env::var_os(RELEASE_VARIABLE).is_none() {
        return rerun_in_release(&arguments);
    }
    let xtask = Path::new(env!("CARGO_MANIFEST_DIR"));
    let root = xtask.parent().ok_or("xtask is not inside the workspace")?;
    let cache = cache_for(options.cache)?;
    let (files, manifest_mirrors) = read_manifest(xtask)?;
    let variable = lysarkiv_env::var(SOURCE_VARIABLE);
    let mirrors = mirrors(&options.sources, variable.as_deref(), &manifest_mirrors);
    let files: Vec<CorpusFile> = files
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
        "raw-corpus: {} corpus files (cache {}{}), {} local files",
        files.len(),
        cache.current.display(),
        if mirrors.is_empty() {
            String::new()
        } else {
            format!(", mirrors {}", mirrors.join(" "))
        },
        also.len()
    );

    let mut corpus = Vec::new();
    let mut failures = 0;
    let mut skipped = 0;
    for file in &files {
        let (result, problems) = match fetch(file, &cache, &mirrors, options.offline) {
            Ok(Some(path)) => {
                let result = check_contained(&path, &file.processes());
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
            (check_contained(path, &[]), sha256(path).ok())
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
    fn a_verified_old_cache_hit_is_read_without_moving_it() {
        let home = std::env::temp_dir().join(format!("lysarkiv-cache-{}", std::process::id()));
        let cache = Cache::under(&home);
        let old = home.join("Library/Caches/pwl-raw-corpus");
        fs::create_dir_all(&old).unwrap();
        let original = b"cached sample";
        let file = CorpusFile {
            maker: "Test".into(),
            model: "Camera".into(),
            path: "sample.dng".into(),
            size: original.len() as u64,
            sha256: format!("{:x}", Sha256::digest(original)),
            license: "CC0 1.0".into(),
            expect: "opens".into(),
            reason: None,
            preview: true,
            develop: Vec::new(),
        };
        let path = old.join(format!("{}.dng", file.sha256));
        fs::write(&path, original).unwrap();
        assert_eq!(fetch(&file, &cache, &[], true).unwrap(), Some(path.clone()));
        fs::write(&path, b"bad hash").unwrap();
        assert!(fetch(&file, &cache, &[], true).unwrap().is_none());
        assert_eq!(fs::read(&path).unwrap(), b"bad hash");
        assert!(!cache.current.exists());
        fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn options_parse() {
        let parse = |text: &str| Options::parse(text.split_whitespace().map(str::to_owned));
        assert_eq!(parse("").unwrap(), Options::default());
        assert_eq!(
            parse(
                "--also list.txt --cache /c --only 5D --offline --out s.json \
                 --source https://a/ --source https://b"
            )
            .unwrap(),
            Options {
                also: Some("list.txt".into()),
                cache: Some("/c".into()),
                only: Some("5D".into()),
                offline: true,
                out: Some("s.json".into()),
                sources: vec!["https://a".into(), "https://b".into()],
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
            develop: Vec::new(),
        };
        assert_eq!(
            file.url(),
            "https://rawdb.dnglab.org/api/download/Canon/EOS%205D%20Mark%20II/\
             raw_modes/Canon%20EOS%205D%20Mark%20II_ISO_100_RAW.CR2"
        );
        assert_eq!(file.extension(), "cr2");
        let mirror = format!("https://example.org/samples/{}.cr2", "0".repeat(64));
        assert_eq!(
            file.urls(&["https://example.org/samples/".into()]),
            [mirror, file.url()]
        );
    }

    #[test]
    fn a_rate_limit_says_how_long_to_wait() {
        let headers = "HTTP/2 302\r\nlocation: x\r\n\r\nHTTP/2 429 \r\n\
                       content-type: application/json\r\nRetry-After: 537\r\n\r\n";
        assert_eq!(retry_after(headers), Some(537));
        assert_eq!(retry_after("HTTP/2 429\r\nretry-after: 0\r\n"), Some(1));
        assert_eq!(retry_after("HTTP/2 429\r\n"), None);
        assert_eq!(
            retry_after("retry-after: Wed, 21 Oct 2015 07:28:00 GMT"),
            None
        );
    }

    #[test]
    fn retries_stay_within_the_wall_clock_budget() {
        let secs = Duration::from_secs;
        // A rate limit waits out its Retry-After while the file is within
        // budget, counting the time already spent, not just earlier waits.
        assert_eq!(
            retry_wait(secs(10), "429", Some(56), Some(537), 0),
            Some(secs(537))
        );
        assert_eq!(retry_wait(secs(400), "429", Some(56), Some(537), 0), None);
        assert_eq!(retry_wait(secs(0), "503", Some(22), Some(901), 0), None);
        assert_eq!(
            retry_wait(secs(0), "429", Some(22), Some(u64::MAX), 0),
            None
        );
        assert_eq!(retry_wait(secs(0), "429", Some(22), None, 0), None);
        // Connection errors back off a few times; HTTP errors never retry.
        assert_eq!(retry_wait(secs(5), "000", Some(7), None, 0), Some(secs(1)));
        assert_eq!(retry_wait(secs(5), "200", Some(56), None, 2), Some(secs(4)));
        assert_eq!(retry_wait(secs(5), "000", Some(28), None, 3), None);
        assert_eq!(retry_wait(secs(900), "000", Some(7), None, 0), None);
        assert_eq!(retry_wait(secs(5), "404", Some(22), None, 0), None);
        assert_eq!(retry_wait(secs(5), "500", Some(56), None, 0), None);
        assert_eq!(retry_wait(secs(5), "000", Some(3), None, 0), None);
        assert_eq!(retry_wait(secs(5), "000", None, None, 0), None);
    }

    #[test]
    fn mirrors_come_from_options_then_the_variable_then_the_manifest() {
        assert_eq!(
            mirrors(
                &["https://a/".into()],
                Some(" https://b  https://c "),
                &["https://d".into()]
            ),
            ["https://a", "https://b", "https://c", "https://d"]
        );
        assert!(mirrors(&[], Some("  "), &[]).is_empty());
    }

    #[test]
    fn the_manifest_is_cc0_pinned_and_covers_every_validated_body() {
        let (files, _) = read_manifest(Path::new(env!("CARGO_MANIFEST_DIR"))).unwrap();
        let fixture_hashes = crate::fetch_fixtures::hashes().unwrap();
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
        // Every validated body has a pinned reference: fixtures in the
        // repository, or a pinned corpus file in its format.
        for body in raw_loader::VALIDATED_BODIES {
            let pinned = files.iter().any(|file| {
                file.expect == "validated"
                    && !file.develop.is_empty()
                    && file.maker.eq_ignore_ascii_case(body.make)
                    && file.model.eq_ignore_ascii_case(body.model)
                    && body.validates(&file.extension())
            });
            let fixtures = !body.fixtures.is_empty()
                && body
                    .fixtures
                    .iter()
                    .all(|name| fixture_hashes.contains_key(name));
            assert!(
                pinned || fixtures,
                "{} {} has neither a fixture nor a pinned corpus file",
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
            develop: Vec::new(),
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
    fn a_develop_other_than_its_pin_is_a_problem() {
        let pin = json!({ "process": 4, "dimensions": [6, 4], "checksum": "00000000000000AB" });
        let file = CorpusFile {
            maker: "Canon".into(),
            model: "EOS 6D".into(),
            path: "x.cr2".into(),
            size: 1,
            sha256: "0".repeat(64),
            license: "CC0 1.0".into(),
            expect: "validated".into(),
            reason: None,
            preview: true,
            develop: vec![DevelopPin::from_json(&pin).unwrap()],
        };
        let result = |dimensions: [u32; 2], checksum: &str| {
            json!({
                "tier": "validated",
                "preview": [1, 1],
                "develop": [{ "process": 4, "dimensions": dimensions, "checksum": checksum }],
                "bin": { "mean": [0.1, 0.1, 0.1], "non_finite": 0 }
            })
        };
        assert!(problems(&file, &result([6, 4], "00000000000000ab")).is_empty());
        assert_eq!(
            problems(&file, &result([6, 4], "00000000000000ac")).len(),
            1
        );
        assert_eq!(
            problems(&file, &result([4, 6], "00000000000000ab")).len(),
            1
        );
        let undeveloped = json!({
            "tier": "validated",
            "preview": [1, 1],
            "bin": { "mean": [0.1, 0.1, 0.1], "non_finite": 0 }
        });
        assert_eq!(problems(&file, &undeveloped).len(), 1);
        // A develop at another process is not the pinned one.
        let other = json!({
            "tier": "validated",
            "preview": [1, 1],
            "develop": [{ "process": 15, "dimensions": [6, 4], "checksum": "00000000000000ab" }],
            "bin": { "mean": [0.1, 0.1, 0.1], "non_finite": 0 }
        });
        assert_eq!(problems(&file, &other).len(), 1);
        for wrong in [
            json!({ "process": 99, "dimensions": [6, 4], "checksum": "00000000000000ab" }),
            json!({ "dimensions": [6, 4], "checksum": "00000000000000ab" }),
            json!({ "process": 4, "dimensions": [6], "checksum": "00000000000000ab" }),
            json!({ "process": 4, "dimensions": [6, 4], "checksum": "ab" }),
        ] {
            assert!(DevelopPin::from_json(&wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn a_file_may_pin_one_develop_a_process() {
        let entry = |develop: Value| {
            json!({
                "maker": "Apple",
                "model": "iPhone 15 Pro",
                "path": "x.dng",
                "size": 1,
                "sha256": "0".repeat(64),
                "license": "CC0 1.0",
                "expect": "opens",
                "develop": develop
            })
        };
        let pin = |process: u32| json!({ "process": process, "dimensions": [6, 4], "checksum": "00000000000000ab" });
        let file = CorpusFile::from_json(&entry(json!([pin(14), pin(15)]))).unwrap();
        assert_eq!(file.processes(), [ProcessVersion::V14, ProcessVersion::V15]);
        let developed = json!({
            "tier": "opens",
            "preview": [1, 1],
            "develop": [
                { "process": 14, "dimensions": [6, 4], "checksum": "00000000000000ab" },
                { "process": 15, "dimensions": [6, 4], "checksum": "00000000000000ac" }
            ],
            "bin": { "mean": [0.1, 0.1, 0.1], "non_finite": 0 }
        });
        let problems = problems(&file, &developed);
        assert_eq!(problems.len(), 1);
        assert!(
            problems[0].starts_with("the process 15 develop"),
            "{problems:?}"
        );
        assert!(CorpusFile::from_json(&entry(json!([pin(15), pin(15)]))).is_err());
        let single = CorpusFile::from_json(&entry(pin(4))).unwrap();
        assert_eq!(single.processes(), [ProcessVersion::V4]);
        let unpinned = CorpusFile::from_json(&entry(Value::Null)).unwrap();
        assert_eq!(unpinned.processes(), [DEFAULT_PROCESS]);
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
        let directory = std::env::temp_dir().join(format!("lysarkiv-also-{}", std::process::id()));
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
