use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use develop_settings::film::{FilmData, FilmModel};
use film_model::data::{
    filter::{FilterCurve, Scale},
    presets::{CouplerPresets, GrainPresets, NeutralFilters},
    profile::{Polarity, Profile, ProfileInfo, Stage},
    table::SpectralTable,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub(super) type Files = BTreeMap<String, Vec<u8>>;
type Result<T> = super::store::Result<T>;

const PACK_LIMIT: usize = 128 << 20;
const FILE_LIMIT: usize = 16 << 20;
const ENTRY_LIMIT: usize = 2048;

#[derive(Debug, Deserialize, Serialize)]
pub(super) struct Manifest {
    pub format: u32,
    pub id: String,
    pub version: String,
    pub name: String,
    pub model: String,
    #[serde(default)]
    pub credits: Vec<String>,
    #[serde(default)]
    pub tables: Tables,
    #[serde(default)]
    pub filters: Filters,
}

#[derive(Debug, Default, Deserialize, Serialize)]
pub(super) struct Tables {
    pub default: Option<String>,
}

#[derive(Debug, Default, Deserialize, Serialize)]
pub(super) struct Filters {
    pub illuminant: Option<String>,
    pub neutral_solved_for: Option<String>,
}

#[derive(Debug, Deserialize, Serialize)]
pub(super) struct Sources {
    pub format: u32,
    #[serde(rename = "file")]
    pub files: Vec<Source>,
}

#[derive(Debug, Deserialize, Serialize)]
pub(super) struct Source {
    pub path: String,
    pub sha256: String,
    #[serde(default)]
    pub authors: Vec<String>,
    pub licence: Option<String>,
    pub licence_note: Option<String>,
    pub copyright: Option<String>,
    pub repository: Option<String>,
    pub change: Option<String>,
}

impl Source {
    fn licence_label(&self) -> &str {
        match self.licence.as_deref() {
            None | Some("" | "NOASSERTION") => "Licence not confirmed; for your own use.",
            Some(licence) => licence,
        }
    }

    fn short_credit(&self) -> String {
        if self.authors.is_empty() {
            self.licence_label().to_owned()
        } else {
            format!("{}, {}", self.authors.join(", "), self.licence_label())
        }
    }

    pub fn credit(&self) -> String {
        let mut credit = vec![self.path.clone()];
        credit.push(self.short_credit());
        credit.extend(
            [
                &self.repository,
                &self.copyright,
                &self.change,
                &self.licence_note,
            ]
            .into_iter()
            .flatten()
            .cloned(),
        );
        credit.join(" — ")
    }
}

#[derive(Clone, Debug)]
pub(super) enum Kind {
    Profile(ProfileInfo),
    Table {
        identifier: String,
        metadata_hash: String,
    },
}

#[derive(Clone, Debug)]
pub(super) struct Entry {
    pub data: FilmData,
    pub path: String,
    pub kind: Kind,
    pub credit: String,
}

#[derive(Debug)]
pub(super) struct Pack {
    pub manifest: Manifest,
    pub entries: Vec<Entry>,
    pub sources: Sources,
    pub presets: Option<FilmData>,
    pub neutral: Option<NeutralFilters>,
}

pub(super) fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

pub(super) fn key(manifest: &Manifest) -> String {
    format!("{}-{}", manifest.id, manifest.version)
}

fn safe_path(path: &str) -> bool {
    !path.is_empty()
        && path.split('/').all(|part| {
            !part.is_empty()
                && !matches!(part, "." | "..")
                && !part.ends_with(['.', ' '])
                && !part.contains(['\\', ':', '<', '>', '"', '|', '?', '*'])
                && !part.chars().any(char::is_control)
                && !windows_device(part)
        })
}

fn windows_device(part: &str) -> bool {
    let base = part
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    matches!(
        base.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || ["COM", "LPT"].iter().any(|prefix| {
        base.strip_prefix(prefix).is_some_and(|suffix| {
            matches!(suffix, "¹" | "²" | "³")
                || suffix.len() == 1 && suffix.as_bytes()[0].is_ascii_digit()
        })
    })
}

fn safe_id(text: &str, version: bool) -> bool {
    !text.is_empty()
        && text.len() <= 80
        && text.as_bytes()[0].is_ascii_alphanumeric()
        && !text.ends_with('.')
        && text.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || version && b == b'.'
        })
}

pub(super) fn read_bounded(reader: impl Read, limit: usize) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    reader.take(limit as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err(format!("Film data exceeds the {limit}-byte file limit.").into());
    }
    Ok(bytes)
}

#[derive(Default)]
struct Input {
    files: Files,
    names: std::collections::BTreeSet<String>,
    size: usize,
}

impl Input {
    fn add(&mut self, path: String, reader: impl Read) -> Result<()> {
        if !safe_path(&path)
            || self.files.len() >= ENTRY_LIMIT
            || !self.names.insert(path.to_lowercase())
        {
            return Err(format!("Invalid, repeated or excess film pack path: {path}").into());
        }
        let bytes = read_bounded(reader, FILE_LIMIT.min(PACK_LIMIT - self.size))?;
        self.size += bytes.len();
        self.files.insert(path, bytes);
        Ok(())
    }

    fn folder(&mut self, dir: &Path, prefix: &str, depth: usize) -> Result<()> {
        if depth > 12 {
            return Err("Film pack folders are nested too deeply.".into());
        }
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let name = entry
                .file_name()
                .into_string()
                .map_err(|_| "Film pack paths must be UTF-8.")?;
            let path = format!("{prefix}{name}");
            let ty = entry.file_type()?;
            if !safe_path(&path) {
                return Err(format!("Invalid film pack path: {path}").into());
            }
            if ty.is_dir() {
                self.folder(&entry.path(), &format!("{path}/"), depth + 1)?;
            } else if ty.is_file() {
                self.add(path, fs::File::open(entry.path())?)?;
            } else {
                return Err(format!("Not a regular film pack file: {path}").into());
            }
        }
        Ok(())
    }
}

pub(super) fn read(path: &Path) -> Result<(String, Files)> {
    let mut input = Input::default();
    let ty = fs::symlink_metadata(path)?.file_type();
    let name = if ty.is_dir() {
        input.folder(path, "", 0)?;
        path.file_name()
            .and_then(|name| name.to_str())
            .ok_or("Invalid film pack folder name.")?
            .to_owned()
    } else if ty.is_file()
        && path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"))
    {
        let file = fs::File::open(path)?;
        if file.metadata()?.len() > PACK_LIMIT as u64 {
            return Err("Film pack ZIP is too large.".into());
        }
        let mut zip = zip::ZipArchive::new(file)?;
        if zip.len() > ENTRY_LIMIT {
            return Err("Film pack ZIP has too many entries.".into());
        }
        let mut root = None;
        for index in 0..zip.len() {
            let entry = zip.by_index(index)?;
            let name = std::str::from_utf8(entry.name_raw())?.trim_end_matches('/');
            if !safe_path(name) || entry.is_symlink() {
                return Err(format!("Invalid film pack ZIP path: {name}").into());
            }
            let (first, rest) = name.split_once('/').unwrap_or((name, ""));
            if root.get_or_insert_with(|| first.to_owned()) != first {
                return Err("The film pack ZIP must contain exactly one folder.".into());
            }
            if !entry.is_dir() {
                input.add(rest.to_owned(), entry)?;
            }
        }
        root.ok_or("The film pack ZIP is empty.")?
    } else {
        return Err("Choose a film pack folder or ZIP.".into());
    };
    Ok((name, input.files))
}

fn parsed<T: serde::de::DeserializeOwned>(files: &Files, path: &str) -> Result<T> {
    let bytes = files
        .get(path)
        .ok_or_else(|| format!("Film pack is missing {path}."))?;
    toml::from_str(std::str::from_utf8(bytes)?).map_err(|err| format!("{path}: {err}").into())
}

pub(super) fn validate(folder: &str, files: &Files) -> Result<Pack> {
    let manifest: Manifest = parsed(files, "pack.toml")?;
    let sources: Sources = parsed(files, "SOURCES.toml")?;
    if manifest.format != 1
        || sources.format != 1
        || manifest.model != format!("spektrafilm-{}", FilmModel::CURRENT_SPEKTRAFILM)
    {
        return Err("Unsupported film pack format or film model.".into());
    }
    if !safe_id(&manifest.id, false)
        || !safe_id(&manifest.version, true)
        || key(&manifest) != folder
        || manifest.name.trim().is_empty()
    {
        return Err("Film pack folder must match its valid id and version.".into());
    }
    let mut listed = BTreeMap::new();
    for source in &sources.files {
        let path = &source.path;
        if path == "SOURCES.toml"
            || listed.insert(path.as_str(), source).is_some()
            || files
                .get(path)
                .is_none_or(|bytes| hash(bytes) != source.sha256)
        {
            return Err(format!(
                "Film pack source is repeated, missing or has a wrong SHA-256: {path}"
            )
            .into());
        }
    }
    let mut entries = Vec::new();
    let mut neutral = None;
    let mut has_presets = false;
    for (path, bytes) in files {
        if matches!(path.as_str(), "pack.toml" | "SOURCES.toml") {
            continue;
        }
        let source = listed
            .get(path.as_str())
            .ok_or_else(|| format!("Film pack file is not listed in SOURCES.toml: {path}"))?;
        let checked = || -> Result<Option<(String, Kind)>> {
            match path.as_str() {
                "presets/couplers.toml" => {
                    CouplerPresets::load(bytes)?;
                    has_presets = true;
                }
                "presets/grain.toml" => {
                    GrainPresets::load(bytes)?;
                    has_presets = true;
                }
                "filters/neutral_print_filters.json" => {
                    neutral = Some(NeutralFilters::load(bytes)?);
                    has_presets = true;
                }
                path if path.starts_with("profiles/") && path.ends_with(".json") => {
                    let info = Profile::load(bytes)?.info;
                    return Ok(Some((info.name.clone(), Kind::Profile(info))));
                }
                path if path.starts_with("luts/spectral_upsampling/") && path.ends_with(".npy") => {
                    let sibling = path.strip_suffix(".npy").ok_or("Not an NPY path.")?;
                    let metadata = files
                        .get(&format!("{sibling}.toml"))
                        .ok_or("Missing table descriptor (.toml).")?;
                    let table = SpectralTable::load(bytes, metadata)?;
                    return Ok(Some((
                        table.title,
                        Kind::Table {
                            identifier: table.identifier,
                            metadata_hash: hash(metadata),
                        },
                    )));
                }
                path if path.starts_with("luts/spectral_upsampling/")
                    && path.ends_with(".toml")
                    && files.contains_key(&format!("{}.npy", path.trim_end_matches(".toml"))) => {}
                path if path.starts_with("filters/") && path.ends_with(".csv") => {
                    let scale = if path.starts_with("filters/heat_absorbing/") {
                        Scale::Fraction
                    } else {
                        Scale::Percent
                    };
                    FilterCurve::from_csv(bytes, scale)?;
                    has_presets = true;
                }
                path if path.ends_with(".txt") || path.ends_with("_LICENSE-DATA.md") => {
                    std::str::from_utf8(bytes)?;
                }
                _ => return Err("Unsupported film pack file.".into()),
            }
            Ok(None)
        };
        let mut checked = checked;
        if let Some((name, kind)) = checked().map_err(|err| format!("{path}: {err}"))? {
            entries.push(Entry {
                data: FilmData::new(source.sha256.clone(), name),
                path: path.clone(),
                kind,
                credit: source.short_credit(),
            });
        }
    }
    if entries.is_empty() {
        return Err("Film pack has no profiles or tables.".into());
    }
    if let Some(default) = &manifest.tables.default
        && !entries.iter().any(
            |entry| matches!(&entry.kind, Kind::Table { identifier, .. } if identifier == default),
        )
    {
        return Err(format!("Default spectral table {default} is not in the pack.").into());
    }
    let presets = has_presets.then(|| {
        let mut digest = Sha256::new();
        digest.update(b"film-pack-v1\0");
        digest.update(Sha256::digest(&files["pack.toml"]));
        digest.update(Sha256::digest(&files["SOURCES.toml"]));
        FilmData::new(
            format!("{:x}", digest.finalize()),
            format!("{} presets", manifest.name),
        )
    });
    Ok(Pack {
        manifest,
        entries,
        sources,
        presets,
        neutral,
    })
}

pub(super) fn write(dir: &Path, files: &Files) -> Result<()> {
    for (path, bytes) in files {
        let dest: PathBuf = dir.join(path);
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(dest)?;
        io::copy(&mut bytes.as_slice(), &mut file)?;
    }
    Ok(())
}

pub(super) fn is_stock(info: &ProfileInfo) -> bool {
    info.stage == Stage::Filming
}

pub(super) fn can_print(info: &ProfileInfo) -> bool {
    is_stock(info) && info.polarity == Polarity::Negative
}
