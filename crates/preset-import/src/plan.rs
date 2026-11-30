//! Reading a file or folder of Lightroom presets, planning their import
//! into a [`PresetStore`] (the dry run) and writing them.

use std::fs;
use std::path::{Path, PathBuf};

use develop_settings::presets::{
    MAX_NAME_CHARS, Preset, PresetError, PresetStore, file_stem_for, same_name,
};

use crate::fields::{LightroomSettings, ReadError, read_lrtemplate, read_xmp_preset};
use crate::mapping::{Conversion, Tool, convert};

/// The most preset files read from one folder.
pub const MAX_FILES: usize = 20_000;
/// The largest preset file read.
pub const MAX_FILE_BYTES: u64 = 4 << 20;
/// Folder nesting walked below the chosen folder.
pub const MAX_FOLDER_DEPTH: usize = 8;
/// The group of presets whose folder has no usable name.
pub const FALLBACK_GROUP: &str = "Lightroom Presets";

/// A Lightroom preset file's format.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Format {
    /// Lightroom Classic's `.lrtemplate` (Lua).
    Lrtemplate,
    /// Camera Raw's and Lightroom's `.xmp` preset.
    Xmp,
}

impl Format {
    pub fn of(path: &Path) -> Option<Self> {
        let extension = path.extension()?.to_str()?.to_ascii_lowercase();
        match extension.as_str() {
            "lrtemplate" => Some(Self::Lrtemplate),
            "xmp" => Some(Self::Xmp),
            _ => None,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Lrtemplate => "lrtemplate",
            Self::Xmp => "xmp",
        }
    }
}

/// Reads one Lightroom preset file.
pub fn read_file(path: &Path) -> Result<LightroomSettings, String> {
    let format = Format::of(path).ok_or("not a .lrtemplate or .xmp file")?;
    let size = fs::metadata(path).map_err(|error| error.to_string())?.len();
    if size > MAX_FILE_BYTES {
        return Err(format!("larger than {} MiB", MAX_FILE_BYTES >> 20));
    }
    let bytes = fs::read(path).map_err(|error| error.to_string())?;
    match format {
        Format::Lrtemplate => {
            let text = String::from_utf8(bytes).map_err(|_| "not UTF-8 text".to_owned())?;
            read_lrtemplate(&text)
        }
        Format::Xmp => read_xmp_preset(&bytes),
    }
    .map_err(|error: ReadError| error.to_string())
}

/// What the import does with one preset.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// Imported under its own name.
    Import,
    /// Imported as `name`, its own name being taken in the group by a
    /// different preset.
    Rename { from: String },
    /// Not imported: the group already has the same preset by that name.
    AlreadyImported,
    /// Not imported: it carries nothing PWL has.
    Empty,
    /// Not imported: it cannot be read, and why.
    Unreadable(String),
}

impl Action {
    pub const fn imports(&self) -> bool {
        matches!(self, Self::Import | Self::Rename { .. })
    }

    pub fn label(&self) -> String {
        match self {
            Self::Import => "import".to_owned(),
            Self::Rename { from } => format!("import, renamed from “{from}”"),
            Self::AlreadyImported => "already imported".to_owned(),
            Self::Empty => "nothing to import".to_owned(),
            Self::Unreadable(why) => format!("cannot read: {why}"),
        }
    }
}

/// One preset of a plan.
#[derive(Clone, Debug, PartialEq)]
pub struct Planned {
    pub source: PathBuf,
    pub format: Format,
    /// The group of its own: a Camera Raw preset's, else its folder's name.
    pub pack: String,
    /// The PWL group it goes into: the one asked for, else its pack.
    pub group: String,
    /// The preset's own name: its title, else its file's.
    pub title: String,
    /// The PWL preset's name as stored: its title, or "Title 2" when that
    /// is taken in the group.
    pub name: String,
    pub action: Action,
    /// The conversion, when readable.
    pub conversion: Option<Conversion>,
}

/// The dry run: every preset found and what importing does with it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Plan {
    pub items: Vec<Planned>,
    /// Files not read because a limit was reached.
    pub truncated: bool,
}

/// A missing tool and how many presets of a plan need it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ToolUse {
    pub tool: Tool,
    pub presets: usize,
}

impl Plan {
    /// The presets it imports.
    pub fn to_import(&self) -> usize {
        self.items
            .iter()
            .filter(|item| item.action.imports())
            .count()
    }

    /// The groups it imports into, in order.
    pub fn groups(&self) -> Vec<String> {
        let mut groups: Vec<String> = Vec::new();
        for item in self.items.iter().filter(|item| item.action.imports()) {
            if !groups.contains(&item.group) {
                groups.push(item.group.clone());
            }
        }
        groups
    }

    /// The tools PWL lacks that the readable presets use, most used first.
    pub fn missing_tools(&self) -> Vec<ToolUse> {
        let mut uses: Vec<ToolUse> = Vec::new();
        for tool in self
            .items
            .iter()
            .filter_map(|item| item.conversion.as_ref())
            .flat_map(Conversion::missing_tools)
        {
            match uses.iter_mut().find(|known| known.tool == tool) {
                Some(known) => known.presets += 1,
                None => uses.push(ToolUse { tool, presets: 1 }),
            }
        }
        uses.sort_by(|a, b| b.presets.cmp(&a.presets).then(a.tool.cmp(&b.tool)));
        uses
    }
}

/// The preset files at `path`: the file itself, or a folder's, walked
/// recursively (hidden entries and links skipped), sorted.
pub fn find_files(path: &Path) -> Result<(Vec<PathBuf>, bool), String> {
    let metadata = fs::metadata(path).map_err(|error| format!("{}: {error}", path.display()))?;
    if metadata.is_file() {
        return Format::of(path)
            .map(|_| (vec![path.to_path_buf()], false))
            .ok_or_else(|| format!("{} is not a .lrtemplate or .xmp file", path.display()));
    }
    let mut files = Vec::new();
    let mut truncated = false;
    walk(path, 0, &mut files, &mut truncated);
    files.sort();
    Ok((files, truncated))
}

fn walk(dir: &Path, depth: usize, files: &mut Vec<PathBuf>, truncated: &mut bool) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = entries.flatten().collect();
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        if entry.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        if kind.is_dir() {
            if depth < MAX_FOLDER_DEPTH {
                walk(&path, depth + 1, files, truncated);
            } else {
                *truncated = true;
            }
        } else if kind.is_file() && Format::of(&path).is_some() {
            if files.len() >= MAX_FILES {
                *truncated = true;
                return;
            }
            files.push(path);
        }
    }
}

/// A preset file's own group: a Camera Raw preset's, else its folder's
/// name.
fn pack_of(path: &Path, settings: Option<&LightroomSettings>) -> String {
    settings
        .and_then(|settings| settings.group.clone())
        .or_else(|| {
            path.parent()
                .and_then(Path::file_name)
                .and_then(|name| name.to_str())
                .map(str::to_owned)
        })
        .map(|group| usable_group(&group))
        .unwrap_or_else(|| FALLBACK_GROUP.to_owned())
}

/// `group` trimmed, or [`FALLBACK_GROUP`] when that leaves no file name.
fn usable_group(group: &str) -> String {
    let group = group.trim();
    if group.is_empty() || file_stem_for(group).is_empty() {
        FALLBACK_GROUP.to_owned()
    } else {
        group.to_owned()
    }
}

/// The dry run of importing the presets at `path` (a file or a folder)
/// into `store`: each into `group` when given, else its pack (a Camera
/// Raw preset's own group, else its folder's name). Nothing is written.
pub fn plan(path: &Path, store: &PresetStore, group: Option<&str>) -> Result<Plan, String> {
    let (files, truncated) = find_files(path)?;
    let mut plan = Plan {
        items: Vec::new(),
        truncated,
    };
    for file in files {
        let format = Format::of(&file).unwrap_or(Format::Xmp);
        let read = read_file(&file);
        let pack = pack_of(&file, read.as_ref().ok());
        let stem = file
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or_default()
            .trim_start_matches('~')
            .trim();
        let fallback = if stem.is_empty() { "Preset" } else { stem };
        let (action, conversion) = match read {
            Err(why) => (Action::Unreadable(why), None),
            Ok(settings) => (Action::Import, Some(convert(fallback, &settings))),
        };
        let title = conversion
            .as_ref()
            .map_or(fallback, |conversion| conversion.preset.name())
            .to_owned();
        plan.items.push(Planned {
            source: file,
            format,
            group: pack.clone(),
            pack,
            name: title.clone(),
            title,
            action,
            conversion,
        });
    }
    plan.regroup(store, group);
    Ok(plan)
}

impl Plan {
    /// Puts every preset into `group` (its pack when `None`) and settles
    /// the names and actions again against `store`, without reading the
    /// files again.
    pub fn regroup(&mut self, store: &PresetStore, group: Option<&str>) {
        let group = group.map(usable_group);
        // Presets already in the store, by group folder, encoded for
        // comparison.
        let existing: Vec<(String, String, String)> = store
            .list()
            .into_iter()
            .flat_map(|folder| {
                let group = folder.group;
                folder.presets.into_iter().map(move |entry| {
                    let encoded = entry
                        .preset
                        .as_ref()
                        .map(Preset::encode)
                        .unwrap_or_default();
                    (group.clone(), entry.name, encoded)
                })
            })
            .collect();
        let mut settled: Vec<Planned> = Vec::with_capacity(self.items.len());
        for mut item in std::mem::take(&mut self.items) {
            item.group = group.clone().unwrap_or_else(|| item.pack.clone());
            item.name = item.title.clone();
            if let Some(conversion) = item.conversion.as_mut() {
                conversion.preset.set_name(&item.title);
                item.action = if conversion.is_empty() {
                    Action::Empty
                } else {
                    Action::Import
                };
                if item.action.imports() {
                    settle_name(&mut item, &existing, &settled);
                }
            }
            settled.push(item);
        }
        self.items = settled;
    }
}

/// The most numbered names ("Name 2", "Name 3", …) an import tries for a
/// preset whose planned name was taken since the dry run.
const MAX_RETRIES: usize = 1_000;

/// `base` numbered `count` as a preset stores it ("Name 2"): `base` is
/// shortened so the number survives [`MAX_NAME_CHARS`] and the store's
/// cleaning.
fn numbered(base: &str, count: usize) -> String {
    let suffix = format!(" {count}");
    let room = MAX_NAME_CHARS.saturating_sub(suffix.chars().count());
    let base: String = base.chars().take(room).collect();
    format!("{}{suffix}", base.trim_end())
}

/// Whether two group names are one group folder to the store.
fn same_group(a: &str, b: &str) -> bool {
    same_name(&file_stem_for(a), &file_stem_for(b))
}

/// Gives `item` a name free in its group, by the store's own rules (the
/// name as stored, compared like [`PresetStore::save`] does), or marks it
/// already imported when the group has the same preset by that name.
fn settle_name(item: &mut Planned, existing: &[(String, String, String)], planned: &[Planned]) {
    let Some(conversion) = item.conversion.as_mut() else {
        return;
    };
    let group = item.group.clone();
    let mut mine = conversion.preset.clone();
    mine.set_name(&item.title);
    let own = mine.name().to_owned();
    let encoded_as = |name: &str| {
        let mut preset = mine.clone();
        preset.set_name(name);
        preset.encode()
    };
    // `Some(true)` when `name` is taken by the same preset, `Some(false)`
    // by another one, `None` when free.
    let taken = |name: &str| -> Option<bool> {
        existing
            .iter()
            .filter(|(known_group, known, _)| {
                same_group(known_group, &group) && same_name(known, name)
            })
            .map(|(_, known, encoded)| *encoded == encoded_as(known))
            .chain(
                planned
                    .iter()
                    .filter(|other| {
                        other.action.imports()
                            && same_group(&other.group, &group)
                            && same_name(&other.name, name)
                    })
                    .map(|other| {
                        other.conversion.as_ref().is_some_and(|other| {
                            other.preset.encode() == encoded_as(other.preset.name())
                        })
                    }),
            )
            .reduce(|a, b| a || b)
    };
    item.name = own.clone();
    match taken(&own) {
        None => {}
        Some(true) => item.action = Action::AlreadyImported,
        Some(false) => {
            for count in 2.. {
                let mut renamed = mine.clone();
                renamed.set_name(&numbered(&own, count));
                let candidate = renamed.name().to_owned();
                match taken(&candidate) {
                    None => {
                        item.name = candidate;
                        item.action = Action::Rename { from: own };
                        break;
                    }
                    Some(true) => {
                        item.action = Action::AlreadyImported;
                        break;
                    }
                    Some(false) => {}
                }
            }
        }
    }
    conversion.preset.set_name(&item.name);
}

/// A preset file an import wrote.
#[derive(Clone, Debug, PartialEq)]
pub struct Written {
    pub group: String,
    pub name: String,
    pub path: PathBuf,
    /// The file's bytes as written (an undo removes the file only while
    /// it still holds them).
    pub text: String,
}

/// Writes the presets `plan` imports into `store`. A preset whose planned
/// name was taken since the dry run is numbered on ("Name 2", …) rather
/// than stopping the batch. Returns the files written, and the first
/// error that stopped it (the files written before it stay, so the caller
/// can undo them).
pub fn apply(plan: &Plan, store: &PresetStore) -> (Vec<Written>, Option<String>) {
    let mut written = Vec::new();
    for item in plan.items.iter().filter(|item| item.action.imports()) {
        let Some(conversion) = &item.conversion else {
            continue;
        };
        let mut preset = conversion.preset.clone();
        let mut saved = store.save(&item.group, &preset, false);
        for count in 2..MAX_RETRIES {
            if !matches!(saved, Err(PresetError::Exists { .. })) {
                break;
            }
            preset.set_name(&numbered(&item.name, count));
            saved = store.save(&item.group, &preset, false);
        }
        match saved {
            Ok(path) => written.push(Written {
                group: item.group.clone(),
                name: preset.name().to_owned(),
                path,
                text: preset.encode(),
            }),
            Err(error) => {
                return (written, Some(format!("{}: {error}", item.source.display())));
            }
        }
    }
    (written, None)
}

/// Takes an import back (its undo): removes each file it wrote while the
/// file still holds what was written, then the group folders left empty.
/// A preset changed or replaced since stays. Returns how many stayed.
pub fn remove_written(written: &[Written]) -> usize {
    let mut kept = 0;
    for file in written {
        match fs::read_to_string(&file.path) {
            Ok(text) if text == file.text => {
                if fs::remove_file(&file.path).is_err() {
                    kept += 1;
                }
            }
            Ok(_) => kept += 1,
            Err(_) => {}
        }
    }
    for file in written {
        if let Some(folder) = file.path.parent() {
            // Fails, as it should, unless the folder is empty.
            let _ = fs::remove_dir(folder);
        }
    }
    kept
}

/// Puts an undone import back (its redo): writes each file again where
/// nothing has taken its place since. Returns how many were not written
/// because something had; the first error stops it.
pub fn restore_written(written: &[Written]) -> Result<usize, String> {
    let mut kept = 0;
    for file in written {
        if file.path.exists() {
            kept += 1;
            continue;
        }
        if let Some(folder) = file.path.parent() {
            fs::create_dir_all(folder).map_err(|error| format!("{}: {error}", folder.display()))?;
        }
        fs::write(&file.path, &file.text)
            .map_err(|error| format!("{}: {error}", file.path.display()))?;
    }
    Ok(kept)
}

/// The dry run or import as text, for the command line and the report
/// file: a line per preset, its non-mapped fields with `verbose`, and the
/// missing tools.
pub fn report(plan: &Plan, verbose: bool) -> String {
    let mut text = String::new();
    let mut group = None;
    for item in &plan.items {
        if group != Some(&item.group) {
            text.push_str(&format!("{}\n", item.group));
            group = Some(&item.group);
        }
        let counts = item
            .conversion
            .as_ref()
            .map(|conversion| {
                let counts = conversion.counts();
                format!(
                    ": {} mapped, {} approximated, {} skipped, {} neutral",
                    counts.mapped, counts.approximated, counts.skipped, counts.neutral
                )
            })
            .unwrap_or_default();
        text.push_str(&format!(
            "  {} [{}] {}{counts}\n",
            item.name,
            item.format.label(),
            item.action.label()
        ));
        if let Some(conversion) = item.conversion.as_ref().filter(|_| verbose) {
            for field in &conversion.fields {
                text.push_str(&format!(
                    "    {:<10} {} = {}: {}\n",
                    field.outcome.kind(),
                    field.field,
                    field.value,
                    field.outcome.detail()
                ));
            }
        }
    }
    let imports = plan.to_import();
    text.push_str(&format!(
        "{} preset{} found, {imports} to import into {} group{}\n",
        plan.items.len(),
        if plan.items.len() == 1 { "" } else { "s" },
        plan.groups().len(),
        if plan.groups().len() == 1 { "" } else { "s" },
    ));
    if plan.truncated {
        text.push_str(&format!(
            "stopped at {MAX_FILES} files or {MAX_FOLDER_DEPTH} folder levels\n"
        ));
    }
    let tools = plan.missing_tools();
    if !tools.is_empty() {
        text.push_str("not imported, PWL has no tool for them yet:\n");
        for usage in tools {
            text.push_str(&format!(
                "  {}: {} preset{}\n",
                usage.tool.label(),
                usage.presets,
                if usage.presets == 1 { "" } else { "s" }
            ));
        }
    }
    text
}
