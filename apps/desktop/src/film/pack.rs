use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use develop_settings::film::{FilmData, FilmModel};
use film_model::data::{
    filter::{FilterCurve, Scale},
    presets::{CouplerPresets, GrainPresets, NeutralFilters},
    profile::{ChannelModel, Polarity, Profile, ProfileInfo, Stage},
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
    pub(super) fn licence_label(&self) -> &str {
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
        credit.extend(self.details().map(str::to_owned));
        credit.join("; ")
    }

    pub(super) fn details(&self) -> impl Iterator<Item = &str> {
        [
            self.repository.as_deref(),
            self.copyright.as_deref(),
            self.change.as_deref(),
            self.licence_note.as_deref(),
        ]
        .into_iter()
        .flatten()
    }
}

#[derive(Clone, Debug)]
pub(super) enum Kind {
    Profile {
        info: ProfileInfo,
        monochrome: bool,
        graded: bool,
        development: Option<DevelopmentTimes>,
    },
    Table {
        identifier: String,
        normalized_descriptor: String,
    },
}

#[derive(Clone, Debug)]
pub(crate) struct DevelopmentTimes {
    pub minutes: Vec<f64>,
    pub default: Option<f64>,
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

/// Files Finder, macOS archiving or Windows Explorer add to folders and
/// ZIPs. They are never pack data, so reading skips them and installing
/// never copies them.
pub(super) fn is_system_file(path: &str) -> bool {
    path.split('/').any(|part| part == "__MACOSX")
        || path
            .rsplit('/')
            .next()
            .is_some_and(|name| matches!(name, ".DS_Store" | "Thumbs.db") || name.starts_with("._"))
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
            if is_system_file(&path) {
                continue;
            }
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
            if is_system_file(name) {
                continue;
            }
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
                    let profile = Profile::load(bytes)?;
                    let name = profile.info.name.clone();
                    let kind = Kind::Profile {
                        monochrome: profile.has_monochrome_density(),
                        graded: profile.has_calibrated_print_grades(),
                        development: development_times(&profile),
                        info: profile.info,
                    };
                    return Ok(Some((name, kind)));
                }
                path if path.starts_with("luts/spectral_upsampling/") && path.ends_with(".npy") => {
                    let sibling = path.strip_suffix(".npy").ok_or("Not an NPY path.")?;
                    let descriptor_path = format!("{sibling}.toml");
                    let metadata = files
                        .get(&descriptor_path)
                        .ok_or("Missing table descriptor (.toml).")?;
                    let table = SpectralTable::load(bytes, metadata)?;
                    let descriptor: toml::Table = parsed(files, &descriptor_path)?;
                    return Ok(Some((
                        table.title,
                        Kind::Table {
                            identifier: table.identifier,
                            normalized_descriptor: toml::to_string(&descriptor)?,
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

/// The measured development times offered for a B&W film stock, when it
/// has more than one.
fn development_times(profile: &Profile) -> Option<DevelopmentTimes> {
    let minutes = profile.development_time.clone()?;
    (is_stock(&profile.info)
        && profile.info.channel_model == ChannelModel::Bw
        && profile.channels() == 1
        && minutes.len() > 1)
        .then_some(DevelopmentTimes {
            minutes,
            default: profile.default_development_time,
        })
}

#[cfg(test)]
pub(super) mod tests {
    //! Small made-up packs: a synthetic profile and a flat 4×4 table, no
    //! spektrafilm data.

    use std::io::Write;

    use super::*;

    const WAVELENGTHS: usize = 81;

    fn norm_cdf(x: f64) -> f64 {
        // Abramowitz and Stegun 7.1.26; close enough for test curves.
        let z = x.abs() / std::f64::consts::SQRT_2;
        let t = 1.0 / (1.0 + 0.3275911 * z);
        let poly = t
            * (0.254829592
                + t * (-0.284496736 + t * (1.421413741 + t * (-1.453152027 + t * 1.061405429))));
        let erf = 1.0 - poly * (-z * z).exp();
        0.5 * (1.0 + x.signum() * erf)
    }

    pub(crate) fn profile_json(name: &str) -> Vec<u8> {
        let wavelength = |i: usize| 380.0 + 5.0 * i as f64;
        let bands = |f: &dyn Fn(f64, usize) -> f64| -> Vec<Vec<f64>> {
            (0..WAVELENGTHS)
                .map(|i| (0..3).map(|c| f(wavelength(i), c)).collect())
                .collect()
        };
        let sensitivity = bands(&|w, c| {
            -((w - [610.0, 540.0, 450.0][c]) / 40.0).powi(2) * 0.5 / std::f64::consts::LN_10
        });
        let density = bands(&|w, c| (-((w - [650.0, 550.0, 440.0][c]) / 50.0).powi(2)).exp());
        let log_exposure: Vec<f64> = (0..64).map(|i| -3.0 + 7.0 * i as f64 / 63.0).collect();
        let parts = [(-0.5, 0.8, 0.4), (0.4, 0.7, 0.5), (1.3, 0.6, 0.6)];
        let curves: Vec<Vec<f64>> = log_exposure
            .iter()
            .map(|x| {
                let d = parts
                    .iter()
                    .map(|(c, a, s)| a * norm_cdf((x - c) / s))
                    .sum::<f64>();
                vec![d; 3]
            })
            .collect();
        let rows = |v: [f64; 3]| vec![v.to_vec(); 3];
        serde_json::json!({
            "info": {"stock": "synthetic", "name": name, "type": "negative", "support": "film",
                     "stage": "filming", "use": "still", "antihalation": "weak",
                     "channel_model": "color", "reference_illuminant": "D55",
                     "viewing_illuminant": "D50"},
            "data": {"wavelengths": (0..WAVELENGTHS).map(wavelength).collect::<Vec<_>>(),
                     "log_sensitivity": sensitivity, "channel_density": density,
                     "base_density": vec![0.05; WAVELENGTHS], "log_exposure": log_exposure,
                     "density_curves": curves,
                     "density_curves_model": {"model_type": "norm_cdfs",
                       "centers": rows([-0.5, 0.4, 1.3]), "amplitudes": rows([0.8, 0.7, 0.6]),
                       "sigmas": rows([0.4, 0.5, 0.6]), "alphas": null}}
        })
        .to_string()
        .into_bytes()
    }

    pub(crate) fn table_toml(title: &str) -> Vec<u8> {
        format!(
            r#"identifier = "flat"
file = "flat.npy"
kind = "reflectance"
title = "{title}"

[array]
lut_size = 4
bands = 81
spectral_shape = [380, 780, 5]
dtype = "float32"

[reflectance]
scene_illuminant = "D65"
"#
        )
        .into_bytes()
    }

    /// A valid pack `<id>-1.0.0`: one stock and one table titled `table`.
    pub(crate) fn files(id: &str, table: &str) -> Files {
        let mut files = Files::from([
            (
                "profiles/synthetic.json".to_owned(),
                profile_json("Synthetic 100"),
            ),
            (
                "luts/spectral_upsampling/flat.npy".to_owned(),
                film_model::data::npy::write_f32(&[4, 4, 81], &[0.5; 4 * 4 * 81]),
            ),
            (
                "luts/spectral_upsampling/flat.toml".to_owned(),
                table_toml(table),
            ),
        ]);
        let mut sources = String::from("format = 1\n");
        for (path, bytes) in &files {
            sources += &format!(
                "\n[[file]]\npath = \"{path}\"\nsha256 = \"{}\"\nauthors = [\"Test\"]\nlicence = \"NOASSERTION\"\n",
                hash(bytes)
            );
        }
        files.insert(
            "pack.toml".to_owned(),
            format!(
                "format = 1\nid = \"{id}\"\nversion = \"1.0.0\"\nname = \"Synthetic {id}\"\nmodel = \"spektrafilm-{}\"\ncredits = [\"Made-up test data.\"]\n\n[tables]\ndefault = \"flat\"\n",
                FilmModel::CURRENT_SPEKTRAFILM
            )
            .into_bytes(),
        );
        files.insert("SOURCES.toml".to_owned(), sources.into_bytes());
        files
    }

    /// Writes `files` as the folder `parent/name` and returns its path.
    pub(crate) fn folder(parent: &Path, name: &str, files: &Files) -> PathBuf {
        let dir = parent.join(name);
        fs::create_dir_all(&dir).unwrap();
        write(&dir, files).unwrap();
        dir
    }

    fn zip(path: &Path, entries: &[(&str, &[u8])]) {
        let mut zip = zip::ZipWriter::new(fs::File::create(path).unwrap());
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        for (name, bytes) in entries {
            zip.start_file(*name, options).unwrap();
            zip.write_all(bytes).unwrap();
        }
        zip.finish().unwrap();
    }

    fn zip_of(files: &Files, root: &str) -> Vec<(String, Vec<u8>)> {
        files
            .iter()
            .map(|(path, bytes)| (format!("{root}/{path}"), bytes.clone()))
            .collect()
    }

    #[test]
    fn development_times_are_offered_for_bw_film_stocks_only() {
        let mut json: serde_json::Value =
            serde_json::from_slice(&profile_json("Synthetic B&W")).unwrap();
        json["info"]["channel_model"] = "bw".into();
        for key in ["log_sensitivity", "channel_density"] {
            for row in json["data"][key].as_array_mut().unwrap() {
                *row = serde_json::json!([row[0]]);
            }
        }
        json["data"]["development_time"] = serde_json::json!([5.0, 7.0, 11.0]);
        json["data"]["default_development_time"] = 7.0.into();
        let bw = Profile::load(&serde_json::to_vec(&json).unwrap()).unwrap();
        let times = development_times(&bw).expect("B&W film with three times");
        assert_eq!(times.minutes, [5.0, 7.0, 11.0]);
        assert_eq!(times.default, Some(7.0));

        // The loader refuses development times on a colour film, so build
        // one in memory to check the gate does not rely on that.
        let mut colour = bw.clone();
        colour.info.channel_model = ChannelModel::Colour;
        assert!(development_times(&colour).is_none());
        let mut paper = bw.clone();
        paper.info.stage = Stage::Printing;
        assert!(development_times(&paper).is_none());
        let mut single = bw;
        single.development_time = Some(vec![7.0]);
        assert!(development_times(&single).is_none());
    }

    #[test]
    fn a_synthetic_pack_validates() {
        let files = files("synthetic", "Flat");
        let pack = validate("synthetic-1.0.0", &files).unwrap();
        assert_eq!(pack.entries.len(), 2);
        assert!(
            pack.sources
                .files
                .iter()
                .all(|source| source.credit().contains("Licence not confirmed"))
        );
    }

    #[test]
    fn finder_and_explorer_files_are_skipped_in_folders() {
        let temp = tempfile::tempdir().unwrap();
        let dir = folder(temp.path(), "synthetic-1.0.0", &files("synthetic", "Flat"));
        for junk in [
            ".DS_Store",
            "profiles/.DS_Store",
            "profiles/._synthetic.json",
            "Thumbs.db",
        ] {
            fs::write(dir.join(junk), b"junk").unwrap();
        }
        fs::create_dir_all(dir.join("__MACOSX/profiles")).unwrap();
        fs::write(dir.join("__MACOSX/profiles/._synthetic.json"), b"junk").unwrap();
        let (name, read) = read(&dir).unwrap();
        assert_eq!(read, files("synthetic", "Flat"));
        validate(&name, &read).unwrap();
    }

    #[test]
    fn a_finder_compressed_zip_installs() {
        let temp = tempfile::tempdir().unwrap();
        let mut entries = zip_of(&files("synthetic", "Flat"), "synthetic-1.0.0");
        for junk in [
            "synthetic-1.0.0/.DS_Store",
            "__MACOSX/synthetic-1.0.0/._pack.toml",
            "__MACOSX/._synthetic-1.0.0",
            ".DS_Store",
        ] {
            entries.push((junk.to_owned(), b"junk".to_vec()));
        }
        let path = temp.path().join("pack.zip");
        let entries: Vec<_> = entries
            .iter()
            .map(|(name, bytes)| (name.as_str(), bytes.as_slice()))
            .collect();
        zip(&path, &entries);
        let (name, read) = read(&path).unwrap();
        assert_eq!(name, "synthetic-1.0.0");
        assert_eq!(read, files("synthetic", "Flat"));
    }

    #[test]
    fn escaping_and_odd_paths_are_refused() {
        for path in [
            "../evil", "a/../b", "/abs", "a//b", "a\\b", "C:x", "nul.txt", "a/.",
        ] {
            assert!(!safe_path(path), "{path}");
        }
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("escape.zip");
        zip(&path, &[("synthetic-1.0.0/../evil.txt", b"x")]);
        assert!(read(&path).is_err());
        zip(&path, &[("a/pack.toml", b"x"), ("b/pack.toml", b"x")]);
        let err = read(&path).unwrap_err().to_string();
        assert!(err.contains("exactly one folder"), "{err}");
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_entries_are_refused() {
        let temp = tempfile::tempdir().unwrap();
        let outside = temp.path().join("secret.txt");
        fs::write(&outside, b"secret").unwrap();
        let dir = folder(temp.path(), "synthetic-1.0.0", &files("synthetic", "Flat"));
        std::os::unix::fs::symlink(&outside, dir.join("notes.txt")).unwrap();
        assert!(
            read(&dir)
                .unwrap_err()
                .to_string()
                .contains("Not a regular")
        );

        let path = temp.path().join("link.zip");
        let mut zip = zip::ZipWriter::new(fs::File::create(&path).unwrap());
        zip.add_symlink(
            "synthetic-1.0.0/notes.txt",
            "../../secret.txt",
            zip::write::SimpleFileOptions::default(),
        )
        .unwrap();
        zip.finish().unwrap();
        assert!(read(&path).is_err());

        let linked = temp.path().join("linked-1.0.0");
        std::os::unix::fs::symlink(&dir, &linked).unwrap();
        assert!(read(&linked).is_err());
    }

    #[test]
    fn size_caps_hold() {
        assert!(read_bounded(&[0u8; 10][..], 10).is_ok());
        assert!(read_bounded(&[0u8; 11][..], 10).is_err());
        let temp = tempfile::tempdir().unwrap();
        let dir = folder(temp.path(), "synthetic-1.0.0", &files("synthetic", "Flat"));
        let big = fs::File::create(dir.join("big.txt")).unwrap();
        big.set_len(FILE_LIMIT as u64 + 1).unwrap();
        assert!(read(&dir).unwrap_err().to_string().contains("limit"));
    }

    #[test]
    fn every_file_must_be_listed_and_match() {
        let mut extra = files("synthetic", "Flat");
        extra.insert("notes.txt".to_owned(), b"hello".to_vec());
        assert!(validate("synthetic-1.0.0", &extra).is_err());
        let mut changed = files("synthetic", "Flat");
        changed.insert(
            "luts/spectral_upsampling/flat.toml".to_owned(),
            table_toml("Other"),
        );
        assert!(validate("synthetic-1.0.0", &changed).is_err());
        assert!(validate("other-1.0.0", &files("synthetic", "Flat")).is_err());
    }
}
