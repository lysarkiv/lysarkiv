//! Per-user film data. A store clone shares the index with the render stage.

use std::collections::BTreeMap;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use develop_settings::film::{FilmData, FilmLook, FilmStatus, PrintGrade};
use film_model::data::profile::{ChannelModel, Polarity, ProfileInfo};
use serde::Serialize;

use super::pack::{self, DevelopmentTimes, Entry, Files, Kind, Manifest, Pack, Source, Sources};

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

#[derive(Clone, Debug, Default)]
pub struct FilmStore {
    root: Option<PathBuf>,
    packs: Arc<RwLock<BTreeMap<String, Pack>>>,
}

#[derive(Debug, Serialize)]
pub struct FilmCredits {
    pub id: String,
    pub name: String,
    pub credits: Vec<String>,
    pub files: Vec<String>,
}

pub struct FilmAcknowledgements {
    pub id: String,
    pub name: String,
    pub credits: Vec<String>,
    pub files: Vec<FilmFileCredit>,
}

pub struct FilmFileCredit {
    pub name: String,
    pub attribution: String,
    pub details: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    Stock,
    Paper,
    Table,
}

pub(super) struct BrowserStock {
    pub id: String,
    pub data: FilmData,
    pub note: String,
    pub kind: super::browser::FilmType,
}

fn sort_choices(entries: &mut Vec<FilmData>) {
    entries.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.sha256.cmp(&b.sha256))
    });
    entries.dedup_by(|a, b| a.sha256 == b.sha256);
}

impl Choice {
    fn matches(self, kind: &Kind) -> bool {
        match kind {
            Kind::Profile { info, .. } if pack::is_stock(info) => self == Self::Stock,
            Kind::Profile { .. } => self == Self::Paper,
            Kind::Table { .. } => self == Self::Table,
        }
    }
}

impl FilmStore {
    pub fn in_dir(data_root: &Path) -> Self {
        let store = Self {
            root: Some(data_root.join("Film")),
            ..Self::default()
        };
        if let Err(error) = store.load() {
            eprintln!("lysarkiv warning: Film store: {error}");
        }
        store
    }

    pub(super) fn available(&self) -> bool {
        self.root.is_some()
    }

    fn root(&self) -> Result<&Path> {
        self.root
            .as_deref()
            .ok_or_else(|| "The Film store is not available.".into())
    }

    fn read(&self) -> std::sync::RwLockReadGuard<'_, BTreeMap<String, Pack>> {
        self.packs
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn write(&self) -> std::sync::RwLockWriteGuard<'_, BTreeMap<String, Pack>> {
        self.packs
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn load(&self) -> Result<()> {
        let root = self.root()?;
        let dirs = match fs::read_dir(root) {
            Ok(dirs) => dirs,
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(()),
            Err(err) => return Err(err.into()),
        };
        let mut dirs = dirs.collect::<std::io::Result<Vec<_>>>()?;
        dirs.sort_by_key(fs::DirEntry::file_name);
        let mut packs = self.write();
        for dir in dirs {
            let name = dir.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') || pack::is_system_file(&name) {
                continue;
            }
            let loaded = (|| -> Result<_> {
                if !dir.file_type()?.is_dir() {
                    return Err("Expected an installed film folder.".into());
                }
                let (name, files) = pack::read(&dir.path())?;
                let parsed = pack::validate(&name, &files)?;
                check_table_conflicts(&packs, &parsed)?;
                Ok((name, parsed))
            })();
            match loaded {
                Ok((name, parsed)) => {
                    packs.insert(name, parsed);
                }
                Err(error) => eprintln!(
                    "lysarkiv warning: Film pack {}: {error}",
                    dir.path().display()
                ),
            }
        }
        Ok(())
    }

    pub(crate) fn install(&self, path: &Path) -> Result<()> {
        let (name, files) = pack::read(path)?;
        self.install_files(&name, files)
    }

    fn install_files(&self, name: &str, files: Files) -> Result<()> {
        let validated = pack::validate(name, &files)?;
        let root = self.root()?;
        let mut packs = self.write();
        let dest = root.join(name);
        match dest.symlink_metadata() {
            Ok(_) => return Err(format!("Film data {name} is already installed.").into()),
            Err(err) if err.kind() == ErrorKind::NotFound => {}
            Err(err) => return Err(err.into()),
        }
        check_table_conflicts(&packs, &validated)?;
        fs::create_dir_all(root)?;
        let staging = tempfile::Builder::new()
            .prefix(".install-")
            .tempdir_in(root)?;
        pack::write(staging.path(), &files)?;
        fs::rename(staging.path(), dest)?;
        packs.insert(name.to_owned(), validated);
        Ok(())
    }

    pub(crate) fn add_file(&self, path: &Path) -> Result<()> {
        let read = |path: &Path, limit| pack::read_bounded(fs::File::open(path)?, limit);
        use film_model::data::limits;
        let (name, contents, primary) = match path.extension().and_then(|ext| ext.to_str()) {
            Some("json") => {
                let bytes = read(path, limits::PROFILE_BYTES)?;
                let profile = film_model::data::profile::Profile::load(&bytes)?;
                let primary = "profiles/profile.json".to_owned();
                (
                    profile.info.name,
                    Files::from([(primary.clone(), bytes)]),
                    primary,
                )
            }
            Some("npy") => {
                let bytes = read(path, limits::TABLE_BYTES)?;
                let metadata = read(&path.with_extension("toml"), limits::TOML_BYTES)?;
                let table = film_model::data::table::SpectralTable::load(&bytes, &metadata)?;
                let primary = "luts/spectral_upsampling/table.npy".to_owned();
                (
                    table.title,
                    Files::from([
                        (primary.clone(), bytes),
                        ("luts/spectral_upsampling/table.toml".to_owned(), metadata),
                    ]),
                    primary,
                )
            }
            _ => {
                return Err(
                    "Choose a film profile (.json) or a table (.npy with a matching .toml).".into(),
                );
            }
        };
        // The same data in another pack would only add a second copy.
        let hash = pack::hash(&contents[&primary]);
        if let Some(pack) = self
            .read()
            .values()
            .find(|pack| pack.entries.iter().any(|entry| entry.data.sha256 == hash))
        {
            return Err(format!("{name} is already installed (in {}).", pack.manifest.name).into());
        }
        let mut files = contents;
        let manifest = Manifest {
            format: 1,
            id: format!("local-{}", pack::hash(&files[&primary])),
            version: "1".to_owned(),
            name,
            model: format!(
                "spektrafilm-{}",
                develop_settings::film::FilmModel::CURRENT_SPEKTRAFILM
            ),
            credits: vec!["Added from a file. Licence not confirmed; for your own use.".to_owned()],
            tables: Default::default(),
            filters: Default::default(),
        };
        let sources = Sources {
            format: 1,
            files: files
                .iter()
                .map(|(path, bytes)| Source {
                    path: path.clone(),
                    sha256: pack::hash(bytes),
                    authors: Vec::new(),
                    licence: None,
                    licence_note: None,
                    copyright: None,
                    repository: None,
                    change: None,
                })
                .collect(),
        };
        files.insert(
            "pack.toml".to_owned(),
            toml::to_string(&manifest)?.into_bytes(),
        );
        files.insert(
            "SOURCES.toml".to_owned(),
            toml::to_string(&sources)?.into_bytes(),
        );
        self.install_files(&pack::key(&manifest), files)
    }

    pub(crate) fn remove(&self, id: &str) -> Result<()> {
        let root = self.root()?;
        let mut packs = self.write();
        if !packs.contains_key(id) {
            return Err(format!("Film data {id} is not installed.").into());
        }
        let staging = tempfile::Builder::new()
            .prefix(".remove-")
            .tempdir_in(root)?;
        fs::rename(root.join(id), staging.path().join("pack"))?;
        packs.remove(id);
        staging.close()?;
        Ok(())
    }

    /// Resolves a profile or table to its installed file; for a table the
    /// `.toml` descriptor is beside it. A preset pin resolves to the
    /// installed pack directory, preserving the layout of its data files.
    pub fn resolve(&self, sha256: &str) -> Option<PathBuf> {
        let root = self.root.as_ref()?;
        let packs = self.read();
        packs.iter().find_map(|(key, pack)| {
            let dir = root.join(key);
            if pack.presets.as_ref().is_some_and(|p| p.sha256 == sha256) {
                return dir.is_dir().then_some(dir);
            }
            let entry = pack
                .entries
                .iter()
                .find(|entry| entry.data.sha256 == sha256)?;
            let file = dir.join(&entry.path);
            (file.is_file()
                && (!matches!(entry.kind, Kind::Table { .. })
                    || file.with_extension("toml").is_file()))
            .then_some(file)
        })
    }

    /// Credits for Settings and About, including each file's own licence.
    pub fn film_credits(&self) -> Vec<FilmCredits> {
        self.read()
            .iter()
            .map(|(id, pack)| FilmCredits {
                id: id.clone(),
                name: pack.manifest.name.clone(),
                credits: pack.manifest.credits.clone(),
                files: pack.sources.files.iter().map(Source::credit).collect(),
            })
            .collect()
    }

    pub fn acknowledgements(&self) -> Vec<FilmAcknowledgements> {
        self.read()
            .iter()
            .map(|(id, pack)| FilmAcknowledgements {
                id: id.clone(),
                name: pack.manifest.name.clone(),
                credits: pack.manifest.credits.clone(),
                files: pack
                    .sources
                    .files
                    .iter()
                    .map(|source| {
                        let name = pack
                            .entries
                            .iter()
                            .find(|entry| entry.path == source.path)
                            .map_or_else(|| source.path.clone(), |entry| entry.data.name.clone());
                        let attribution = if source.authors.is_empty() {
                            source.licence_label().to_owned()
                        } else {
                            format!("{}. {}", source.authors.join(", "), source.licence_label())
                        };
                        let details = (name != source.path)
                            .then_some(source.path.as_str())
                            .into_iter()
                            .chain(source.details())
                            .collect::<Vec<_>>()
                            .join("\n");
                        FilmFileCredit {
                            name,
                            attribution,
                            details,
                        }
                    })
                    .collect(),
            })
            .collect()
    }

    pub fn choices(&self, choice: Choice) -> Vec<FilmData> {
        let packs = self.read();
        let mut entries = packs
            .values()
            .flat_map(|pack| &pack.entries)
            .filter(|entry| choice.matches(&entry.kind))
            .map(|entry| entry.data.clone())
            .collect::<Vec<_>>();
        sort_choices(&mut entries);
        entries
    }

    pub(super) fn browser_groups(&self) -> Vec<super::browser::PackGroup> {
        let packs = self.read();
        packs
            .iter()
            .map(|(id, pack)| {
                let entries: BTreeMap<_, _> = pack
                    .entries
                    .iter()
                    .map(|entry| (entry.path.as_str(), entry))
                    .collect();
                let stocks = pack
                    .sources
                    .files
                    .iter()
                    .filter_map(|source| {
                        let entry = entries.get(source.path.as_str())?;
                        let Kind::Profile { info, .. } = &entry.kind else {
                            return None;
                        };
                        pack::is_stock(info).then(|| BrowserStock {
                            id: format!("{}/{}", pack.manifest.id, info.stock),
                            data: entry.data.clone(),
                            note: usual_paper(&packs, pack, info).map_or_else(
                                || "Scanned".to_owned(),
                                |paper| paper.data.name.clone(),
                            ),
                            kind: super::browser::FilmType::of(info),
                        })
                    })
                    .collect();
                super::browser::PackGroup {
                    id: format!("pack:{id}"),
                    name: pack.manifest.name.clone(),
                    stocks,
                }
            })
            .collect()
    }

    pub(super) fn missing<'a>(&'a self, look: &'a FilmLook) -> impl Iterator<Item = &'a FilmData> {
        look.data()
            .filter(move |data| self.resolve(&data.sha256).is_none())
    }

    pub(super) fn status(&self, look: &FilmLook) -> FilmStatus {
        if !look.enabled {
            return FilmStatus::Off;
        }
        let missing = self.missing(look).cloned().collect::<Vec<_>>();
        if missing.is_empty() {
            look.status()
        } else {
            FilmStatus::Missing(missing)
        }
    }

    pub(super) fn look_credits(&self, look: &FilmLook) -> Vec<String> {
        let packs = self.read();
        [&look.stock, &look.table]
            .into_iter()
            .chain(&look.paper)
            .filter_map(|data| {
                let entry = packs
                    .values()
                    .flat_map(|pack| &pack.entries)
                    .find(|entry| entry.data.sha256 == data.sha256)?;
                Some(format!("{}: {}", data.name, entry.credit))
            })
            .collect()
    }

    fn find(&self, choice: Choice, hash: &str) -> Result<Entry> {
        let packs = self.read();
        packs
            .values()
            .flat_map(|pack| &pack.entries)
            .find(|entry| choice.matches(&entry.kind) && entry.data.sha256 == hash)
            .cloned()
            .ok_or_else(|| format!("Film {choice:?} {hash} is not installed.").into())
    }

    pub(crate) fn new_look(&self, hash: &str) -> Result<FilmLook> {
        let packs = self.read();
        let (pack, stock) = packs
            .values()
            .filter_map(|pack| {
                let stock = pack.entries.iter().find(|entry| {
                    Choice::Stock.matches(&entry.kind) && entry.data.sha256 == hash
                })?;
                Some((pack, stock))
            })
            .max_by_key(|(pack, _)| {
                (
                    pack.presets.is_some(),
                    pack.manifest.tables.default.is_some(),
                )
            })
            .ok_or("That film stock is not installed.")?;
        let Kind::Profile { info, .. } = &stock.kind else {
            return Err("Not a film stock.".into());
        };
        let table = pack.entries.iter().find(|entry| {
            matches!(&entry.kind, Kind::Table { identifier, .. } if Some(identifier) == pack.manifest.tables.default.as_ref())
        }).or_else(|| pack.entries.iter().find(|entry| Choice::Table.matches(&entry.kind)))
            .or_else(|| packs.values().flat_map(|pack| &pack.entries).find(|entry| Choice::Table.matches(&entry.kind)))
            .ok_or("Install a spectral table before choosing a film stock.")?;
        let paper = usual_paper(&packs, pack, info);
        let mut look = FilmLook::new(stock.data.clone(), None, table.data.clone());
        look.presets = pack.presets.clone();
        let paper = paper.map(|entry| entry.data.sha256.clone());
        drop(packs);
        if let Some(paper) = paper {
            self.set_paper(&mut look, Some(&paper))?;
        }
        Ok(look)
    }

    /// Whether `look` is a slide scanned, where the slide view gain applies.
    pub(crate) fn scans_slide(&self, look: &FilmLook) -> bool {
        look.paper.is_none()
            && self.find(Choice::Stock, &look.stock.sha256).is_ok_and(
                |entry| matches!(&entry.kind, Kind::Profile { info, .. } if info.polarity == Polarity::Positive),
            )
    }

    pub(super) fn papers(&self, stock: &FilmData) -> Vec<FilmData> {
        let Ok(stock) = self.find(Choice::Stock, &stock.sha256) else {
            return Vec::new();
        };
        let Kind::Profile { info, .. } = stock.kind else {
            return Vec::new();
        };
        let mut papers = self
            .read()
            .values()
            .flat_map(|pack| &pack.entries)
            .filter(|entry| paper_for(&info, entry).is_some())
            .map(|entry| entry.data.clone())
            .collect::<Vec<_>>();
        papers.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.sha256.cmp(&b.sha256)));
        papers.dedup_by(|a, b| a.sha256 == b.sha256);
        papers
    }

    pub(super) fn paper_label(&self, paper: &FilmData) -> String {
        let medium = match self
            .find(Choice::Paper, &paper.sha256)
            .map(|entry| entry.kind)
        {
            Ok(Kind::Profile {
                monochrome: true, ..
            }) => "B&W",
            Ok(Kind::Profile { .. }) => "Colour",
            _ => return paper.name.clone(),
        };
        format!("{} ({medium})", paper.name)
    }

    pub(crate) fn has_print_grades(&self, look: &FilmLook) -> bool {
        look.paper.as_ref().is_some_and(|paper| {
            self.find(Choice::Paper, &paper.sha256)
                .is_ok_and(|entry| matches!(entry.kind, Kind::Profile { graded: true, .. }))
        })
    }

    pub(crate) fn development_times(&self, stock: &FilmData) -> Option<DevelopmentTimes> {
        let Kind::Profile { development, .. } = self.find(Choice::Stock, &stock.sha256).ok()?.kind
        else {
            return None;
        };
        development
    }

    pub(crate) fn set_paper(&self, look: &mut FilmLook, hash: Option<&str>) -> Result<()> {
        let Some(hash) = hash else {
            look.paper = None;
            look.neutral_filters = None;
            look.print_grade = None;
            return Ok(());
        };
        let stock = self.find(Choice::Stock, &look.stock.sha256)?;
        let paper = self.find(Choice::Paper, hash)?;
        let table = self.find(Choice::Table, &look.table.sha256)?;
        let Kind::Profile { info, .. } = &stock.kind else {
            return Err("Not a film stock.".into());
        };
        let print = paper_for(info, &paper).ok_or("That paper cannot print the selected stock.")?;
        let Kind::Profile {
            monochrome, graded, ..
        } = &paper.kind
        else {
            return Err("Not a print profile.".into());
        };
        let Kind::Table { identifier, .. } = &table.kind else {
            return Err("Not a spectral table.".into());
        };
        let filters = if *monochrome {
            self.monochrome_filters(look, &paper.data, info, print)?
        } else {
            self.neutral_filters(look, &paper.data, info, print, identifier)?
        };
        if look
            .paper
            .as_ref()
            .is_none_or(|current| current.sha256 != hash)
        {
            look.print_grade = graded.then_some(PrintGrade::Two);
            if *graded {
                look.filtration_m = 0.0;
                look.filtration_y = 0.0;
            }
        }
        look.neutral_filters = Some(filters);
        look.paper = Some(paper.data);
        Ok(())
    }

    fn monochrome_filters(
        &self,
        look: &FilmLook,
        paper: &FilmData,
        stock: &ProfileInfo,
        print: &ProfileInfo,
    ) -> Result<[f32; 3]> {
        let packs = self.read();
        let stock_pack = look
            .presets
            .as_ref()
            .map(|preset| {
                packs
                    .values()
                    .find(|pack| pack.presets.as_ref() == Some(preset))
                    .ok_or("The film presets are not installed.")
            })
            .transpose()?;
        let illuminant = stock_pack
            .and_then(|pack| pack.manifest.filters.illuminant.as_deref())
            .unwrap_or("TH-KG3");
        let lookup = |pack: &Pack| {
            pack.neutral
                .as_ref()?
                .get(&print.stock, illuminant, &stock.stock)
        };
        let base = stock_pack.and_then(lookup).or_else(|| {
            packs
                .values()
                .filter(|pack| {
                    pack.entries
                        .iter()
                        .any(|entry| entry.data.sha256 == paper.sha256)
                })
                .find_map(lookup)
        });
        Ok(base
            .unwrap_or(film_model::data::presets::NeutralFilters::FALLBACK)
            .map(|value| value as f32))
    }

    pub(crate) fn set_table(&self, look: &mut FilmLook, hash: &str) -> Result<()> {
        look.table = self.find(Choice::Table, hash)?.data;
        if let Some(paper) = look.paper.clone() {
            self.set_paper(look, Some(&paper.sha256))?;
        }
        Ok(())
    }

    fn neutral_filters(
        &self,
        look: &FilmLook,
        paper: &FilmData,
        stock: &ProfileInfo,
        print: &ProfileInfo,
        table: &str,
    ) -> Result<[f32; 3]> {
        use film_model::data::presets::NeutralFilters;
        let fallback = NeutralFilters::FALLBACK;
        let Some(preset) = &look.presets else {
            return Ok(fallback.map(|value| value as f32));
        };
        let (matched, illuminant, base) = {
            let packs = self.read();
            let pack = packs
                .values()
                .find(|pack| pack.presets.as_ref() == Some(preset))
                .ok_or("The film presets are not installed.")?;
            let filters = &pack.manifest.filters;
            let illuminant = filters.illuminant.as_deref().unwrap_or("TH-KG3");
            let base = pack
                .neutral
                .as_ref()
                .and_then(|n| n.get(&print.stock, illuminant, &stock.stock));
            (
                filters.neutral_solved_for.as_deref() == Some(table),
                illuminant.to_owned(),
                base,
            )
        };
        let base = base.unwrap_or(fallback);
        if matched || stock.channel_model == ChannelModel::Bw {
            return Ok(base.map(|value| value as f32));
        }
        super::solve::neutral(self, look, paper, preset, illuminant, base)
    }
}

fn usual_paper<'a>(
    packs: &'a BTreeMap<String, Pack>,
    pack: &'a Pack,
    info: &ProfileInfo,
) -> Option<&'a Entry> {
    if !pack::can_print(info) {
        return None;
    }
    let target = info
        .target_print
        .as_deref()
        .or((info.stock == "kodak_doublex").then_some("kodak_2302"));
    pack.entries
        .iter()
        .chain(packs.values().flat_map(|pack| &pack.entries))
        .find(|entry| {
            paper_for(info, entry).is_some_and(|paper| Some(paper.stock.as_str()) == target)
        })
}

fn paper_for<'a>(stock: &ProfileInfo, entry: &'a Entry) -> Option<&'a ProfileInfo> {
    if let Kind::Profile { info: paper, .. } = &entry.kind
        && pack::can_print(stock)
        && !pack::is_stock(paper)
    {
        Some(paper)
    } else {
        None
    }
}

fn check_table_conflicts(packs: &BTreeMap<String, Pack>, new_pack: &Pack) -> Result<()> {
    let mut tables = BTreeMap::new();
    for entry in packs
        .values()
        .chain(std::iter::once(new_pack))
        .flat_map(|pack| &pack.entries)
    {
        if let Kind::Table {
            normalized_descriptor,
            ..
        } = &entry.kind
            && tables
                .insert(&entry.data.sha256, normalized_descriptor)
                .is_some_and(|descriptor| descriptor != normalized_descriptor)
        {
            return Err(format!(
                "Spectral table {} has conflicting descriptors for the same SHA-256.",
                entry.data.name
            )
            .into());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::pack::tests::{files, folder, profile_json, table_toml};
    use super::*;
    use develop_settings::film::PrintGrade;

    fn store() -> (tempfile::TempDir, FilmStore) {
        let temp = tempfile::tempdir().unwrap();
        let store = FilmStore::in_dir(&temp.path().join("data"));
        (temp, store)
    }

    fn film_dir(temp: &tempfile::TempDir) -> PathBuf {
        temp.path().join("data/Film")
    }

    fn listing(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .map(|dirs| {
                dirs.map(|dir| dir.unwrap().file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        names
    }

    #[test]
    fn mixed_output_choices_keep_silver_filters_without_solving() {
        let (_temp, store) = store();
        let mut fixture = files("mixed", "Flat");
        let add = |files: &mut Files, path: &str, bytes: Vec<u8>| {
            let source = format!(
                "\n[[file]]\npath = \"{path}\"\nsha256 = \"{}\"\n",
                pack::hash(&bytes)
            );
            files
                .get_mut("SOURCES.toml")
                .unwrap()
                .extend(source.bytes());
            files.insert(path.to_owned(), bytes);
        };
        for (id, stage, bw, silver) in [
            ("bw_film", "filming", true, false),
            ("colour_paper", "printing", false, false),
            ("bw_paper", "printing", true, false),
            ("ilford_multigrade_fb_classic", "printing", false, true),
        ] {
            let mut profile: serde_json::Value = serde_json::from_slice(&profile_json(id)).unwrap();
            profile["info"]["stock"] = id.into();
            profile["info"]["stage"] = stage.into();
            if bw {
                profile["info"]["channel_model"] = "bw".into();
                for key in ["log_sensitivity", "channel_density", "density_curves"] {
                    for row in profile["data"][key].as_array_mut().unwrap() {
                        *row = serde_json::json!([row[0]]);
                    }
                }
                for key in ["centers", "amplitudes", "sigmas"] {
                    profile["data"]["density_curves_model"][key]
                        .as_array_mut()
                        .unwrap()
                        .truncate(1);
                }
            } else if silver {
                for row in profile["data"]["channel_density"].as_array_mut().unwrap() {
                    *row = serde_json::json!([row[0], row[0], row[0]]);
                }
            }
            add(
                &mut fixture,
                &format!("profiles/{id}.json"),
                serde_json::to_vec(&profile).unwrap(),
            );
        }
        add(
            &mut fixture,
            "filters/neutral_print_filters.json",
            br#"{
            "bw_paper":{"TH-KG3":{"synthetic":[0,40,60]}},
            "colour_paper":{"TH-KG3":{"bw_film":[0,55,65]}}
        }"#
            .to_vec(),
        );
        add(
            &mut fixture,
            "luts/spectral_upsampling/other.npy",
            film_model::data::npy::write_f32(&[4, 4, 81], &[0.4; 4 * 4 * 81]),
        );
        add(
            &mut fixture,
            "luts/spectral_upsampling/other.toml",
            String::from_utf8(table_toml("Other"))
                .unwrap()
                .replace("flat", "other")
                .into_bytes(),
        );
        fixture
            .get_mut("pack.toml")
            .unwrap()
            .extend(b"\n[filters]\nneutral_solved_for = \"flat\"\n");
        store.install_files("mixed-1.0.0", fixture).unwrap();
        let find = |choice, name: &str| {
            store
                .choices(choice)
                .into_iter()
                .find(|item| item.name == name)
                .unwrap()
        };
        let bw = find(Choice::Stock, "bw_film");
        let colour = find(Choice::Stock, "Synthetic 100");
        let colour_paper = find(Choice::Paper, "colour_paper");
        let bw_paper = find(Choice::Paper, "bw_paper");
        let ilford = find(Choice::Paper, "ilford_multigrade_fb_classic");

        assert!(store.papers(&bw).contains(&colour_paper));
        assert!(store.papers(&colour).contains(&bw_paper));
        let mut look = store.new_look(&bw.sha256).unwrap();
        store
            .set_paper(&mut look, Some(&colour_paper.sha256))
            .unwrap();
        assert_eq!(look.neutral_filters, Some([0.0, 55.0, 65.0]));

        let mut look = store.new_look(&colour.sha256).unwrap();
        store.set_paper(&mut look, Some(&bw_paper.sha256)).unwrap();
        assert_eq!(look.neutral_filters, Some([0.0, 40.0, 60.0]));
        assert!(!store.has_print_grades(&look));
        look.filtration_m = 12.0;
        store.set_paper(&mut look, Some(&ilford.sha256)).unwrap();
        assert_eq!(look.neutral_filters, Some([0.0, 50.0, 50.0]));
        assert_eq!(look.print_grade, Some(PrintGrade::Two));
        assert_eq!(look.filtration_m, 0.0);
        assert!(store.has_print_grades(&look));
        look.print_grade = Some(PrintGrade::Five);
        let other = find(Choice::Table, "Other");
        store.set_table(&mut look, &other.sha256).unwrap();
        assert_eq!(look.table, other);
        assert_eq!(look.neutral_filters, Some([0.0, 50.0, 50.0]));
        assert_eq!(look.print_grade, Some(PrintGrade::Five));
        store.set_paper(&mut look, None).unwrap();
        assert_eq!(look.print_grade, None);
    }

    #[test]
    fn acknowledgements_sort_packs_and_name_files_without_entries() {
        let (temp, store) = store();
        assert!(store.acknowledgements().is_empty());
        for id in ["zebra", "alpha"] {
            let pack = folder(temp.path(), &format!("{id}-1.0.0"), &files(id, "Flat"));
            store.install(&pack).unwrap();
        }
        let packs = store.acknowledgements();
        assert_eq!(
            packs
                .iter()
                .map(|pack| pack.id.as_str())
                .collect::<Vec<_>>(),
            ["alpha-1.0.0", "zebra-1.0.0"]
        );
        let files = &packs[0].files;
        assert!(files.iter().any(|file| file.name == "Synthetic 100"));
        assert!(
            files
                .iter()
                .any(|file| file.name == "luts/spectral_upsampling/flat.toml")
        );
    }

    #[test]
    fn install_resolve_and_remove() {
        let (temp, store) = store();
        let pack = folder(temp.path(), "synthetic-1.0.0", &files("synthetic", "Flat"));
        store.install(&pack).unwrap();
        let stock = store.choices(Choice::Stock).pop().expect("a stock");
        let table = store.choices(Choice::Table).pop().expect("a table");
        let file = store.resolve(&stock.sha256).expect("installed stock");
        assert!(file.starts_with(film_dir(&temp)));
        let table_file = store.resolve(&table.sha256).expect("installed table");
        assert!(table_file.with_extension("toml").is_file());
        assert!(store.install(&pack).is_err(), "installing twice");

        store.remove("synthetic-1.0.0").unwrap();
        assert!(store.resolve(&stock.sha256).is_none());
        assert!(store.resolve(&table.sha256).is_none());
        assert!(store.choices(Choice::Stock).is_empty());
        assert!(listing(&film_dir(&temp)).is_empty());
        assert!(pack.join("pack.toml").is_file(), "the source is kept");
    }

    #[test]
    fn a_failed_install_leaves_nothing() {
        let (temp, store) = store();
        let mut bad = files("synthetic", "Flat");
        bad.insert(
            "profiles/synthetic.json".to_owned(),
            b"{\"not\": \"a profile\"}".to_vec(),
        );
        let pack = folder(temp.path(), "synthetic-1.0.0", &bad);
        assert!(store.install(&pack).is_err());
        assert!(listing(&film_dir(&temp)).is_empty());
        assert!(store.film_credits().is_empty());

        // A pack whose folder name does not match its id and version.
        let pack = folder(temp.path(), "renamed", &files("synthetic", "Flat"));
        assert!(store.install(&pack).is_err());
        assert!(listing(&film_dir(&temp)).is_empty());
    }

    #[test]
    fn remove_stays_inside_the_store() {
        let (temp, store) = store();
        let pack = folder(temp.path(), "synthetic-1.0.0", &files("synthetic", "Flat"));
        store.install(&pack).unwrap();
        let outside = temp.path().join("data/Keep");
        fs::create_dir_all(&outside).unwrap();
        for id in [
            "../Keep",
            "..",
            ".",
            "",
            "/",
            "synthetic-1.0.0/../../Keep",
            "Keep",
        ] {
            assert!(store.remove(id).is_err(), "{id:?}");
        }
        assert!(outside.is_dir());
        assert!(film_dir(&temp).join("synthetic-1.0.0/pack.toml").is_file());
    }

    #[test]
    fn duplicate_table_descriptors_must_agree() {
        let (temp, store) = store();
        store
            .install(&folder(temp.path(), "one-1.0.0", &files("one", "Flat")))
            .unwrap();
        let table = store.choices(Choice::Table).pop().unwrap();
        let err = store
            .install(&folder(temp.path(), "two-1.0.0", &files("two", "Other")))
            .unwrap_err()
            .to_string();
        assert!(err.contains("conflicting descriptors"), "{err}");
        assert_eq!(store.choices(Choice::Table), [table]);
        assert_eq!(listing(&film_dir(&temp)), ["one-1.0.0"]);
    }

    #[test]
    fn duplicate_table_descriptors_can_add_comments() {
        let (temp, store) = store();
        let mut copy = files("two", "Flat");
        let descriptor = copy.get_mut("luts/spectral_upsampling/flat.toml").unwrap();
        let original_hash = pack::hash(descriptor);
        descriptor.extend(b"\n# The same table from another pack.\n");
        let updated_hash = pack::hash(descriptor);
        let sources = copy.get_mut("SOURCES.toml").unwrap();
        *sources = std::str::from_utf8(sources)
            .unwrap()
            .replace(&original_hash, &updated_hash)
            .into_bytes();

        store.install_files("two-1.0.0", copy).unwrap();
        let table = store.choices(Choice::Table).pop().unwrap();
        store
            .install_files("one-1.0.0", files("one", "Flat"))
            .unwrap();
        assert_eq!(store.choices(Choice::Table), std::slice::from_ref(&table));
        let original_path = store.resolve(&table.sha256).unwrap();
        assert!(original_path.starts_with(film_dir(&temp).join("one-1.0.0")));

        let reloaded = FilmStore::in_dir(&temp.path().join("data"));
        assert_eq!(reloaded.resolve(&table.sha256), Some(original_path));
        reloaded.remove("one-1.0.0").unwrap();
        assert!(
            reloaded
                .resolve(&table.sha256)
                .unwrap()
                .starts_with(film_dir(&temp).join("two-1.0.0"))
        );
    }

    #[test]
    fn a_single_file_already_in_a_pack_is_not_added_again() {
        let (temp, store) = store();
        let pack = files("synthetic", "Flat");
        store
            .install(&folder(temp.path(), "synthetic-1.0.0", &pack))
            .unwrap();
        let profile = temp.path().join("synthetic.json");
        fs::write(&profile, &pack["profiles/synthetic.json"]).unwrap();
        let err = store.add_file(&profile).unwrap_err().to_string();
        assert!(
            err.starts_with("Synthetic 100 is already installed (in "),
            "{err}"
        );
        assert_eq!(listing(&film_dir(&temp)), ["synthetic-1.0.0"]);
    }

    #[test]
    fn finder_files_do_not_drop_installed_packs_at_startup() {
        let (temp, store) = store();
        store
            .install(&folder(
                temp.path(),
                "synthetic-1.0.0",
                &files("synthetic", "Flat"),
            ))
            .unwrap();
        let stock = store.choices(Choice::Stock).pop().unwrap();
        let film = film_dir(&temp);
        for junk in [
            ".DS_Store",
            "Thumbs.db",
            "._synthetic-1.0.0",
            "synthetic-1.0.0/.DS_Store",
            "synthetic-1.0.0/profiles/._synthetic.json",
        ] {
            fs::write(film.join(junk), b"junk").unwrap();
        }
        let reloaded = FilmStore::in_dir(&temp.path().join("data"));
        assert!(reloaded.resolve(&stock.sha256).is_some());
        assert_eq!(reloaded.film_credits().len(), 1);
    }
}
