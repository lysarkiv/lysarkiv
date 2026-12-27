//! Catalog-owned keys in the shared preferences file. Other settings are
//! read afresh on every write, rather than overwritten by a stale snapshot.

use std::io;
use std::path::{Path, PathBuf};

use develop_settings::files::{Flush, write_atomically};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Preferences {
    pub always_default: bool,
    pub recent: Vec<PathBuf>,
    pub last: Option<PathBuf>,
}

pub fn owns(key: &str) -> bool {
    matches!(
        key.trim(),
        "catalog.launch" | "catalog.recent" | "catalog.last"
    )
}

pub fn read_text(path: &Path) -> Result<String, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => {
            let version = text
                .lines()
                .filter_map(|line| {
                    let (key, value) = line.split_once('=')?;
                    (key.trim() == "preferences")
                        .then(|| value.trim().parse::<u32>().unwrap_or(u32::MAX))
                })
                .max();
            if version != Some(1) {
                return Err(
                    "Preferences were written by a newer app or have no version header".into(),
                );
            }
            Ok(text)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok("preferences=1\n".into()),
        Err(error) => Err(format!("Cannot read {}: {error}", path.display())),
    }
}

impl Preferences {
    pub fn load() -> Result<Self, String> {
        let path = crate::preferences::path().ok_or("No app preferences folder is available")?;
        Self::parse(&read_text(&path)?, crate::data_migration::archive_path)
    }

    pub(crate) fn parse(
        text: &str,
        archive_path: impl Fn(PathBuf) -> PathBuf,
    ) -> Result<Self, String> {
        let mut prefs = Self::default();
        for (key, value) in text.lines().filter_map(|line| line.split_once('=')) {
            match key.trim() {
                "catalog.launch" => match value.trim() {
                    "default" => prefs.always_default = true,
                    "last" => prefs.always_default = false,
                    _ => return Err("Unknown archive launch choice".into()),
                },
                "catalog.recent" => {
                    prefs.recent =
                        serde_json::from_str(value).map_err(|error| error.to_string())?;
                    prefs.recent.truncate(8);
                    prefs.recent = prefs.recent.into_iter().map(&archive_path).collect();
                }
                "catalog.last" => {
                    prefs.last = serde_json::from_str::<Option<PathBuf>>(value)
                        .map_err(|error| error.to_string())?
                        .map(&archive_path);
                }
                _ => {}
            }
        }
        Ok(prefs)
    }

    pub fn change(change: impl FnOnce(&mut Self)) -> Result<Self, String> {
        let path = crate::preferences::path().ok_or("No app preferences folder is available")?;
        let text = read_text(&path)?;
        let mut prefs = Self::parse(&text, crate::data_migration::archive_path)?;
        change(&mut prefs);
        let mut text = text
            .lines()
            .filter(|line| !line.split_once('=').is_some_and(|(key, _)| owns(key)))
            .collect::<Vec<_>>()
            .join("\n");
        text.push_str(&format!(
            "\ncatalog.launch={}\ncatalog.recent={}\ncatalog.last={}\n",
            if prefs.always_default {
                "default"
            } else {
                "last"
            },
            serde_json::to_string(&prefs.recent).map_err(|error| error.to_string())?,
            serde_json::to_string(&prefs.last).map_err(|error| error.to_string())?,
        ));
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
        write_atomically(&path, text.as_bytes(), Flush::Durable)
            .map_err(|error| error.to_string())?;
        Ok(prefs)
    }

    pub fn remember(path: &Path) -> Result<Self, String> {
        Self::change(|prefs| {
            prefs.last = Some(path.to_owned());
            prefs.recent.retain(|entry| entry != path);
            prefs.recent.insert(0, path.to_owned());
            prefs.recent.truncate(8);
        })
    }
}

/// The main preferences controller preserves our *current* keys when it
/// writes appearance/overlay settings from its in-memory snapshot.
pub fn current_lines(path: &Path) -> io::Result<Vec<String>> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(text
            .lines()
            .filter(|line| line.split_once('=').is_some_and(|(key, _)| owns(key)))
            .map(str::to_owned)
            .collect()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error),
    }
}
