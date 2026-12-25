//! Per-user film data. A store clone shares the index with the render stage.

use std::collections::BTreeMap;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use develop_settings::film::{FilmData, FilmLook, FilmStatus};
use film_model::data::profile::{ChannelModel, ProfileInfo};
use serde::Serialize;

use super::pack::{self, Entry, Files, Kind, Manifest, Pack, Source, Sources};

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Choice {
    Stock,
    Paper,
    Table,
}

impl Choice {
    fn matches(self, kind: &Kind) -> bool {
        match kind {
            Kind::Profile(info) if pack::is_stock(info) => self == Self::Stock,
            Kind::Profile(_) => self == Self::Paper,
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
            eprintln!("photo-workflow warning: Film store: {error}");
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
            if dir.file_name().to_string_lossy().starts_with('.') {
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
                    "photo-workflow warning: Film pack {}: {error}",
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

    pub(super) fn choices(&self, choice: Choice) -> Vec<FilmData> {
        let packs = self.read();
        let mut entries = packs
            .values()
            .flat_map(|pack| &pack.entries)
            .filter(|entry| choice.matches(&entry.kind))
            .map(|entry| entry.data.clone())
            .collect::<Vec<_>>();
        entries.sort_by(|a, b| {
            a.name
                .to_lowercase()
                .cmp(&b.name.to_lowercase())
                .then_with(|| a.sha256.cmp(&b.sha256))
        });
        entries.dedup_by(|a, b| a.sha256 == b.sha256);
        entries
    }

    pub(super) fn status(&self, look: &FilmLook) -> FilmStatus {
        if !look.enabled {
            return FilmStatus::Off;
        }
        let missing = look
            .data()
            .filter(|data| self.resolve(&data.sha256).is_none())
            .cloned()
            .collect::<Vec<_>>();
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
        let Kind::Profile(info) = &stock.kind else {
            return Err("Not a film stock.".into());
        };
        let table = pack.entries.iter().find(|entry| {
            matches!(&entry.kind, Kind::Table { identifier, .. } if Some(identifier) == pack.manifest.tables.default.as_ref())
        }).or_else(|| pack.entries.iter().find(|entry| Choice::Table.matches(&entry.kind)))
            .or_else(|| packs.values().flat_map(|pack| &pack.entries).find(|entry| Choice::Table.matches(&entry.kind)))
            .ok_or("Install a spectral table before choosing a film stock.")?;
        let paper = if pack::can_print(info) {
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
        } else {
            None
        };
        let mut look = FilmLook::new(stock.data.clone(), None, table.data.clone());
        look.presets = pack.presets.clone();
        let paper = paper.map(|entry| entry.data.sha256.clone());
        drop(packs);
        if let Some(paper) = paper {
            self.set_paper(&mut look, Some(&paper))?;
        }
        Ok(look)
    }

    pub(super) fn papers(&self, stock: &FilmData) -> Vec<FilmData> {
        let Ok(stock) = self.find(Choice::Stock, &stock.sha256) else {
            return Vec::new();
        };
        let Kind::Profile(info) = stock.kind else {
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

    pub(crate) fn set_paper(&self, look: &mut FilmLook, hash: Option<&str>) -> Result<()> {
        let Some(hash) = hash else {
            look.paper = None;
            look.neutral_filters = None;
            return Ok(());
        };
        let stock = self.find(Choice::Stock, &look.stock.sha256)?;
        let paper = self.find(Choice::Paper, hash)?;
        let table = self.find(Choice::Table, &look.table.sha256)?;
        let Kind::Profile(info) = &stock.kind else {
            return Err("Not a film stock.".into());
        };
        let print = paper_for(info, &paper).ok_or("That paper cannot print the selected stock.")?;
        let Kind::Table { identifier, .. } = &table.kind else {
            return Err("Not a spectral table.".into());
        };
        look.neutral_filters =
            Some(self.neutral_filters(look, &paper.data, info, print, identifier)?);
        look.paper = Some(paper.data);
        Ok(())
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

fn paper_for<'a>(stock: &ProfileInfo, entry: &'a Entry) -> Option<&'a ProfileInfo> {
    if let Kind::Profile(paper) = &entry.kind
        && pack::can_print(stock)
        && !pack::is_stock(paper)
        && stock.channel_model == paper.channel_model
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
        if let Kind::Table { metadata_hash, .. } = &entry.kind
            && tables
                .insert(&entry.data.sha256, metadata_hash)
                .is_some_and(|hash| hash != metadata_hash)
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
