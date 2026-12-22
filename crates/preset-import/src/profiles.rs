//! The profile choices shared by both desktop preset import reviews.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use camera_profiles::{
    ProfileStore, canonical_profile_name, is_adobe_own, is_adobe_profile_name, normalise_model,
};

use crate::{Plan, Planned};

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Problem {
    Adobe,
    Uncovered,
    Missing,
}

impl Problem {
    pub const fn id(self) -> &'static str {
        match self {
            Self::Adobe => "adobe",
            Self::Uncovered => "uncovered",
            Self::Missing => "missing",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Choice {
    Without,
    Keep,
    Skip,
}

impl Choice {
    pub const fn id(self) -> &'static str {
        match self {
            Self::Without => "without",
            Self::Keep => "keep",
            Self::Skip => "skip",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        [Self::Without, Self::Keep, Self::Skip]
            .into_iter()
            .find(|choice| choice.id() == id)
    }
}

#[derive(Clone, Debug)]
pub struct ProblemRow {
    pub problem: Problem,
    pub presets: usize,
    pub names: BTreeSet<String>,
    pub files: usize,
    pub choice: Choice,
}

impl ProblemRow {
    pub fn options(&self) -> &'static [Choice] {
        match self.problem {
            Problem::Adobe => &[Choice::Without, Choice::Keep],
            Problem::Uncovered => &[Choice::Skip, Choice::Keep],
            Problem::Missing => &[Choice::Without, Choice::Keep, Choice::Skip],
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct ProfileReview {
    pub cameras: Vec<String>,
    pub rows: BTreeMap<Problem, ProblemRow>,
    problems: HashMap<String, Problem>,
}

impl ProfileReview {
    pub fn new(plan: &Plan, inventory: &Inventory, include_source: bool) -> Self {
        let mut review = Self {
            cameras: inventory.cameras.clone(),
            ..Self::default()
        };
        let mut covered_names = BTreeSet::new();
        for name in plan.items.iter().filter_map(Planned::profile_name) {
            if covered_names.contains(name) {
                continue;
            }
            let (problem, files) = if let Some(&problem) = review.problems.get(name) {
                (problem, 0)
            } else if is_adobe_profile_name(name) {
                (Problem::Adobe, 0)
            } else {
                let mut files = 0;
                let mut covered = false;
                for file in inventory.available(name, include_source) {
                    files += 1;
                    covered |= inventory.models.contains(&file.model);
                }
                if covered {
                    covered_names.insert(name);
                    continue;
                }
                if files == 0 {
                    (Problem::Missing, 0)
                } else {
                    (Problem::Uncovered, files)
                }
            };
            review.problems.insert(name.to_owned(), problem);
            let row = review.rows.entry(problem).or_insert_with(|| ProblemRow {
                problem,
                presets: 0,
                names: BTreeSet::new(),
                files: 0,
                choice: match problem {
                    Problem::Uncovered if review.cameras.is_empty() => Choice::Keep,
                    Problem::Uncovered => Choice::Skip,
                    _ => Choice::Without,
                },
            });
            row.presets += 1;
            row.names.insert(canonical_profile_name(name).to_owned());
            row.files += files;
        }
        review
    }

    pub fn choose(&mut self, problem: &str, choice: &str) -> Result<(), String> {
        let row = self
            .rows
            .values_mut()
            .find(|row| row.problem.id() == problem)
            .ok_or_else(|| format!("no profile problem “{problem}” in this review"))?;
        let choice = Choice::from_id(choice)
            .filter(|choice| row.options().contains(choice))
            .ok_or_else(|| format!("“{choice}” is not a choice for {problem} profiles"))?;
        row.choice = choice;
        Ok(())
    }

    pub fn decision(&self, item: &Planned) -> Option<(Problem, Choice)> {
        let problem = *self.problems.get(item.profile_name()?)?;
        Some((problem, self.rows[&problem].choice))
    }
}

#[derive(Clone, Debug)]
struct ProfileFile {
    model: String,
    /// `None` for an installed file; otherwise the file to copy.
    source: Option<PathBuf>,
}

/// A snapshot of profile availability taken during the scan, so changing
/// a choice or unticking profiles never reads from disk.
#[derive(Clone, Debug, Default)]
pub struct Inventory {
    cameras: Vec<String>,
    models: BTreeSet<String>,
    files: HashMap<String, Vec<ProfileFile>>,
}

impl Inventory {
    pub fn read(
        cameras: Vec<(String, String)>,
        store: Option<&ProfileStore>,
        sources: impl IntoIterator<Item = PathBuf>,
    ) -> Self {
        let mut cameras: BTreeMap<_, _> = cameras
            .into_iter()
            .map(|(make, model)| {
                let camera = camera_profiles::camera_model(&make, &model);
                (normalise_model(&camera), camera)
            })
            .collect();
        cameras.remove("");
        let mut inventory = Self {
            models: cameras.keys().cloned().collect(),
            cameras: cameras.into_values().collect(),
            ..Self::default()
        };
        if let Some(store) = store {
            for profile in store.profiles() {
                inventory.add(profile.name, &profile.camera_model, None);
            }
        }
        for path in sources {
            if let Ok(header) = camera_profiles::read_header(&path)
                && !is_adobe_own(&path, &header)
            {
                let name = if header.name.is_empty() {
                    path.file_stem()
                        .map(|stem| stem.to_string_lossy().into_owned())
                        .unwrap_or_default()
                } else {
                    header.name
                };
                inventory.add(name, &header.camera_model, Some(path));
            }
        }
        inventory
    }

    fn add(&mut self, name: String, model: &str, source: Option<PathBuf>) {
        let model = normalise_model(model);
        if !name.is_empty() && !model.is_empty() {
            self.files
                .entry(name)
                .or_default()
                .push(ProfileFile { model, source });
        }
    }

    fn available(&self, name: &str, include_source: bool) -> impl Iterator<Item = &ProfileFile> {
        self.files
            .get(name)
            .into_iter()
            .flatten()
            .filter(move |file| include_source || file.source.is_none())
    }

    /// DCPs a preset-only import must copy so its kept references work.
    /// One file per name and model is enough; use an installed one first.
    pub fn needed_sources(&self, plan: &Plan) -> BTreeSet<&Path> {
        let names: BTreeSet<_> = plan
            .items
            .iter()
            .filter(|item| item.action.imports())
            .filter_map(|item| {
                item.profile_name()?;
                let profile = item.conversion.as_ref()?.preset.profile()?;
                (!is_adobe_profile_name(&profile.name)).then_some(profile.name.as_str())
            })
            .collect();
        names
            .into_iter()
            .flat_map(|name| {
                let mut models = BTreeSet::new();
                self.available(name, true).filter_map(move |file| {
                    // Installed entries were added before source entries.
                    models
                        .insert(&file.model)
                        .then_some(file.source.as_deref())
                        .flatten()
                })
            })
            .collect()
    }
}
