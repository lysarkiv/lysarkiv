//! Reading a file or folder of presets (Lysarkiv's own, Lightroom's and Camera
//! Raw's), planning their import into a [`PresetStore`] (the dry run) and
//! writing them.
//!
//! A file's format is read from its content, not its name (#255): a
//! Lightroom template saved as `.json` is still a template.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use develop_settings::ProfileAdjustments;
use develop_settings::presets::{
    DEFAULT_GROUP, MAX_NAME_CHARS, Preset, PresetError, PresetStore, file_stem_for, fold,
};

use crate::fields::{LightroomSettings, ReadError, read_lrtemplate, read_xmp_preset};
use crate::mapping::{Conversion, Tool, convert};
use crate::profiles::{Choice, Problem, ProfileReview};

/// The most preset files read from one folder.
pub const MAX_FILES: usize = 20_000;
/// The largest preset file read.
pub const MAX_FILE_BYTES: u64 = 4 << 20;
/// Folder nesting walked below the chosen folder.
pub const MAX_FOLDER_DEPTH: usize = 8;
/// The group of presets whose folder has no usable name.
pub const FALLBACK_GROUP: &str = "Lightroom Presets";
/// The extensions a folder is searched for (any case); each file found is
/// then read by its content.
pub const EXTENSIONS: [&str; 3] = ["json", "lrtemplate", "xmp"];
/// How far into a file an XMP packet's start is looked for.
const XMP_SNIFF_BYTES: usize = 4096;

/// A preset file's format, as its content shows.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Format {
    /// Lysarkiv's own preset (JSON).
    Lysarkiv,
    /// Lightroom Classic's template (Lua: `s = { … }`), whatever its
    /// extension.
    Lrtemplate,
    /// Camera Raw's and Lightroom's preset (an XMP packet).
    Xmp,
}

impl Format {
    /// The format `bytes` (a file's start, or all of it) are in: after an
    /// optional byte order mark and white space, a JSON object is Lysarkiv's,
    /// an XMP packet Camera Raw's preset, and `name = {` or `return {`
    /// (after any Lua comments) Lightroom's template.
    pub fn sniff(bytes: &[u8]) -> Option<Self> {
        let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
        let text = bytes.trim_ascii_start();
        if text.starts_with(b"{") {
            Some(Self::Lysarkiv)
        } else if xmp_start(text) {
            Some(Self::Xmp)
        } else if lua_table_start(skip_lua_comments(text)) {
            Some(Self::Lrtemplate)
        } else {
            None
        }
    }

    /// The format of the file at `path`, read from its start.
    pub fn of(path: &Path) -> Option<Self> {
        use std::io::Read;
        let mut head = Vec::with_capacity(XMP_SNIFF_BYTES);
        fs::File::open(path)
            .ok()?
            .take(XMP_SNIFF_BYTES as u64)
            .read_to_end(&mut head)
            .ok()?;
        Self::sniff(&head)
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Lysarkiv => "Lysarkiv",
            Self::Lrtemplate => "lrtemplate",
            Self::Xmp => "XMP",
        }
    }
}

/// Whether `text` starts a Lua assignment of a table (`s = {`, `local s =
/// {`) or returns one (`return {`).
fn lua_table_start(text: &[u8]) -> bool {
    fn name(text: &[u8]) -> Option<(&[u8], &[u8])> {
        let end = text
            .iter()
            .position(|byte| !(byte.is_ascii_alphanumeric() || *byte == b'_'))
            .unwrap_or(text.len());
        (end > 0 && !text[0].is_ascii_digit()).then(|| text.split_at(end))
    }
    let Some((word, rest)) = name(text) else {
        return false;
    };
    if word == b"return" {
        return rest.trim_ascii_start().starts_with(b"{");
    }
    let rest = if word == b"local" {
        match name(rest.trim_ascii_start()) {
            Some((_, rest)) => rest,
            None => return false,
        }
    } else {
        rest
    };
    rest.trim_ascii_start()
        .strip_prefix(b"=")
        .is_some_and(|rest| rest.trim_ascii_start().starts_with(b"{"))
}

/// `text` after its leading Lua comments (`-- …` and `--[[ … ]]`) and
/// white space.
fn skip_lua_comments(mut text: &[u8]) -> &[u8] {
    loop {
        text = text.trim_ascii_start();
        let Some(comment) = text.strip_prefix(b"--") else {
            return text;
        };
        text = if let Some(block) = comment.strip_prefix(b"[[") {
            match block.windows(2).position(|window| window == b"]]") {
                Some(end) => &block[end + 2..],
                None => return &[],
            }
        } else {
            match comment.iter().position(|byte| *byte == b'\n') {
                Some(end) => &comment[end + 1..],
                None => return &[],
            }
        };
    }
}

/// Whether `text` starts an XMP packet: `<?xpacket` or `<x:xmpmeta`, or
/// markup (an XML declaration, a comment) with one of them or `<rdf:RDF`
/// soon after.
fn xmp_start(text: &[u8]) -> bool {
    if !text.starts_with(b"<") {
        return false;
    }
    let head = &text[..text.len().min(XMP_SNIFF_BYTES)];
    [&b"<x:xmpmeta"[..], b"<?xpacket", b"<rdf:RDF"]
        .iter()
        .any(|marker| head.windows(marker.len()).any(|window| window == *marker))
}

/// A file's bytes, unless it is too large or cannot be read.
fn read_bytes(path: &Path) -> Result<Vec<u8>, String> {
    let size = fs::metadata(path).map_err(|error| error.to_string())?.len();
    if size > MAX_FILE_BYTES {
        return Err(format!("larger than {} MiB", MAX_FILE_BYTES >> 20));
    }
    fs::read(path).map_err(|error| error.to_string())
}

/// Reads a Lightroom template's text: `s = { … }`, or `return { … }`
/// read as if assigned.
fn read_template(bytes: Vec<u8>) -> Result<LightroomSettings, ReadError> {
    let text =
        String::from_utf8(bytes).map_err(|_| ReadError::Malformed("not UTF-8 text".to_owned()))?;
    let body = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let start = body.len() - skip_lua_comments(body.as_bytes()).len();
    let (skipped, trimmed) = body.split_at(start);
    let returned = trimmed
        .strip_prefix("return")
        .filter(|table| table.starts_with(|next: char| next == '{' || next.is_whitespace()));
    match returned {
        // The leading comments are kept, so errors keep their line.
        Some(table) => read_lrtemplate(&format!("{skipped}s ={table}")),
        None => read_lrtemplate(body),
    }
}

/// Reads one Lightroom or Camera Raw preset file, whatever its extension.
pub fn read_file(path: &Path) -> Result<LightroomSettings, String> {
    let bytes = read_bytes(path)?;
    match Format::sniff(&bytes) {
        Some(Format::Lrtemplate) => read_template(bytes),
        Some(Format::Xmp) => read_xmp_preset(&bytes),
        Some(Format::Lysarkiv) => return Err("a Lysarkiv preset, not a Lightroom one".to_owned()),
        None => return Err(UNKNOWN.to_owned()),
    }
    .map_err(|error: ReadError| error.to_string())
}

/// Why a file of no known format is not read.
const UNKNOWN: &str = "not a Lysarkiv, Lightroom or Camera Raw preset";

/// Reads one preset file of any format, by its content: a Lysarkiv preset as
/// it is, a Lightroom or Camera Raw one converted (named `fallback` when
/// it has no title). A Lysarkiv preset's conversion lists no fields.
pub fn read_preset(path: &Path, fallback: &str) -> Result<(Format, Conversion), String> {
    read_any(path, fallback)
        .map(|read| (read.format, read.conversion))
        .map_err(|(_, why)| why)
}

/// A preset file read.
struct Read {
    format: Format,
    conversion: Conversion,
    /// A Camera Raw preset's own group.
    group: Option<String>,
}

/// [`read_preset`], with a Camera Raw preset's group, or the format (when
/// known) and why the file cannot be read.
fn read_any(path: &Path, fallback: &str) -> Result<Read, (Option<Format>, String)> {
    let bytes = read_bytes(path).map_err(|why| (None, why))?;
    let format = Format::sniff(&bytes).ok_or((None, UNKNOWN.to_owned()))?;
    let failed = |why: String| (Some(format), why);
    let lightroom = |settings: Result<LightroomSettings, ReadError>| {
        let settings = settings.map_err(|error| failed(error.to_string()))?;
        Ok(Read {
            format,
            conversion: convert(fallback, &settings),
            group: settings.group,
        })
    };
    match format {
        Format::Lysarkiv => {
            let text = String::from_utf8(bytes).map_err(|_| failed("not UTF-8 text".to_owned()))?;
            let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
            match Preset::decode(text) {
                Ok((preset, _)) => Ok(Read {
                    format,
                    conversion: Conversion {
                        preset,
                        fields: Vec::new(),
                        disabled_sections: Vec::new(),
                    },
                    group: None,
                }),
                Err(PresetError::NotAPreset) => Err((None, "JSON, but not a preset".to_owned())),
                Err(error) => Err(failed(error.to_string())),
            }
        }
        Format::Lrtemplate => lightroom(read_template(bytes)),
        Format::Xmp => lightroom(read_xmp_preset(&bytes)),
    }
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
    /// Not imported: it carries nothing Lysarkiv has.
    Empty,
    /// Not imported: the profile choice in the review excludes it.
    ProfileSkipped,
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
            Self::ProfileSkipped => "skipped by profile choice".to_owned(),
            Self::Unreadable(why) => format!("cannot read: {why}"),
        }
    }
}

/// One preset of a plan.
#[derive(Clone, Debug, PartialEq)]
pub struct Planned {
    pub source: PathBuf,
    /// As its content shows; `None` when it is none of them.
    pub format: Option<Format>,
    /// The group of its own: a Camera Raw preset's, else its folder's name.
    pub pack: String,
    /// The Lysarkiv group it goes into: the one asked for, else its pack.
    pub group: String,
    /// The preset's own name: its title, else its file's.
    pub title: String,
    /// The Lysarkiv preset's name as stored: its title, or "Title 2" when that
    /// is taken in the group.
    pub name: String,
    pub action: Action,
    /// The conversion, when readable.
    pub conversion: Option<Conversion>,
    /// The source reference, kept so the review can undo a choice without rereading the file.
    pub(crate) original_profile: Option<ProfileAdjustments>,
}

impl Planned {
    /// Its format's label, or "unknown".
    pub fn format_label(&self) -> &'static str {
        self.format.map_or("unknown", Format::label)
    }

    pub fn profile_name(&self) -> Option<&str> {
        self.original_profile
            .as_ref()
            .filter(|profile| !profile.name.is_empty())
            .map(|profile| profile.name.as_str())
    }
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

    /// The tools Lysarkiv lacks that the readable presets use, most used first.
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

/// The preset files at `path`: the file itself (whatever its name; its
/// content says what it is), or a folder's files with a preset's
/// extension ([`EXTENSIONS`]), walked recursively (hidden entries and
/// links skipped), sorted.
pub fn find_files(path: &Path) -> Result<(Vec<PathBuf>, bool), String> {
    let (files, _, truncated) = find_pack_inner(path, false)?;
    Ok((files, truncated))
}

/// Finds preset files and DCPs in one walk for the desktop review.
pub fn find_pack(path: &Path) -> Result<(Vec<PathBuf>, Vec<PathBuf>, bool), String> {
    find_pack_inner(path, true)
}

fn find_pack_inner(
    path: &Path,
    include_profiles: bool,
) -> Result<(Vec<PathBuf>, Vec<PathBuf>, bool), String> {
    let metadata = fs::metadata(path).map_err(|error| format!("{}: {error}", path.display()))?;
    if metadata.is_file() {
        return Ok((vec![path.to_path_buf()], Vec::new(), false));
    }
    let mut files = Vec::new();
    let mut profiles = Vec::new();
    let mut truncated = false;
    walk(
        path,
        0,
        &mut files,
        include_profiles.then_some(&mut profiles),
        &mut truncated,
    );
    files.sort();
    profiles.sort();
    Ok((files, profiles, truncated))
}

/// Whether a folder's file is read: its extension is a preset's.
fn candidate(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            EXTENSIONS
                .iter()
                .any(|known| extension.eq_ignore_ascii_case(known))
        })
}

fn walk(
    dir: &Path,
    depth: usize,
    files: &mut Vec<PathBuf>,
    mut profiles: Option<&mut Vec<PathBuf>>,
    truncated: &mut bool,
) {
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
                walk(&path, depth + 1, files, profiles.as_deref_mut(), truncated);
            } else {
                *truncated = true;
            }
        } else if kind.is_file() && candidate(&path) {
            if files.len() >= MAX_FILES {
                *truncated = true;
                return;
            }
            files.push(path);
        } else if kind.is_file()
            && camera_profiles::store::is_dcp_path(&path)
            && let Some(profiles) = profiles.as_deref_mut()
        {
            if profiles.len() >= MAX_FILES {
                *truncated = true;
            } else {
                profiles.push(path);
            }
        }
    }
}

/// A preset file's own group: a Camera Raw preset's, else its folder's
/// name; a Lysarkiv preset chosen on its own goes into [`DEFAULT_GROUP`], as
/// it did before it was exported.
fn pack_of(path: &Path, format: Option<Format>, group: Option<&str>, alone: bool) -> String {
    if alone && format == Some(Format::Lysarkiv) {
        return DEFAULT_GROUP.to_owned();
    }
    group
        .or_else(|| {
            path.parent()
                .and_then(Path::file_name)
                .and_then(|name| name.to_str())
        })
        .map(usable_group)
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
/// Raw preset's own group, else its folder's name). Each file's format is
/// read from its content. Nothing is written.
pub fn plan(path: &Path, store: &PresetStore, group: Option<&str>) -> Result<Plan, String> {
    let (files, truncated) = find_files(path)?;
    Ok(plan_found(
        path,
        files,
        truncated,
        &Existing::read(store),
        group,
        &mut |_, _| true,
    ))
}

/// [`plan`] for the `files` [`find_files`] found at `path`, against
/// presets read before, calling `progress(done, total)` before each file;
/// it stops, planning only the files read so far, when that returns
/// false.
pub fn plan_found(
    path: &Path,
    files: Vec<PathBuf>,
    truncated: bool,
    existing: &Existing,
    group: Option<&str>,
    progress: &mut dyn FnMut(usize, usize) -> bool,
) -> Plan {
    let alone = path.is_file();
    let mut plan = Plan {
        items: Vec::new(),
        truncated,
    };
    let total = files.len();
    for (done, file) in files.into_iter().enumerate() {
        if !progress(done, total) {
            break;
        }
        let stem = file
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or_default()
            .trim_start_matches('~')
            .trim();
        let fallback = if stem.is_empty() { "Preset" } else { stem };
        let read = read_any(&file, fallback);
        let (format, group) = match &read {
            Ok(read) => (Some(read.format), read.group.as_deref()),
            Err((format, _)) => (*format, None),
        };
        let pack = pack_of(&file, format, group, alone);
        let (action, conversion) = match read {
            Err((_, why)) => (Action::Unreadable(why), None),
            Ok(read) => (Action::Import, Some(read.conversion)),
        };
        let title = conversion
            .as_ref()
            .map_or(fallback, |conversion| conversion.preset.name())
            .to_owned();
        let original_profile = conversion
            .as_ref()
            .and_then(|conversion| conversion.preset.profile().cloned());
        plan.items.push(Planned {
            source: file,
            format,
            group: pack.clone(),
            pack,
            name: title.clone(),
            title,
            action,
            conversion,
            original_profile,
        });
    }
    plan.regroup_with(existing, group);
    plan
}

/// Presets by group folder and name as the store compares them (see
/// [`develop_settings::presets::same_name`]), each with its own name and its encoding.
type Names = HashMap<(String, String), Vec<(String, String)>>;

fn name_key(group: &str, name: &str) -> (String, String) {
    (fold(&file_stem_for(group)), fold(name))
}

// Compare the alias without rewriting presets imported before it was corrected.
fn comparison_encoding(preset: &Preset) -> String {
    if let Some(profile) = preset.profile() {
        let name = camera_profiles::canonical_profile_name(&profile.name);
        if name != profile.name {
            let mut canonical = preset.clone();
            canonical.set_profile_name(name);
            return canonical.encode();
        }
    }
    preset.encode()
}

/// The presets already in a store, as [`Plan::regroup_with`] compares
/// against them. Reading them is most of a regroup's time with thousands
/// of presets, so a caller regrouping often (as the group is typed) can
/// read them once.
#[derive(Clone, Debug, Default)]
pub struct Existing(Names);

impl Existing {
    pub fn read(store: &PresetStore) -> Self {
        let mut names = Names::new();
        for folder in store.list() {
            for entry in folder.presets {
                let encoded = entry
                    .preset
                    .as_ref()
                    .map(comparison_encoding)
                    .unwrap_or_default();
                names
                    .entry(name_key(&folder.group, &entry.name))
                    .or_default()
                    .push((entry.name, encoded));
            }
        }
        Self(names)
    }
}

impl Plan {
    /// Puts every preset into `group` (its pack when `None`) and settles
    /// the names and actions again against `store`, without reading the
    /// files again.
    pub fn regroup(&mut self, store: &PresetStore, group: Option<&str>) {
        self.regroup_with(&Existing::read(store), group);
    }

    /// [`Self::regroup`] against presets read before.
    pub fn regroup_with(&mut self, existing: &Existing, group: Option<&str>) {
        self.regroup_reviewed(existing, group, &ProfileReview::default());
    }

    /// Settles names and duplicates after applying the profile choices.
    pub fn regroup_reviewed(
        &mut self,
        existing: &Existing,
        group: Option<&str>,
        profiles: &ProfileReview,
    ) {
        let group = group.map(usable_group);
        // The presets settled so far that import.
        let mut planned = Names::new();
        let mut settled: Vec<Planned> = Vec::with_capacity(self.items.len());
        for mut item in std::mem::take(&mut self.items) {
            item.group = group.clone().unwrap_or_else(|| item.pack.clone());
            item.name = item.title.clone();
            let decision = profiles.decision(&item);
            if let Some(conversion) = item.conversion.as_mut() {
                conversion.preset.set_name(&item.title);
                if let Some(original) = &item.original_profile {
                    let profile = match decision {
                        Some((Problem::Adobe, Choice::Without)) => Some(ProfileAdjustments::none()),
                        Some((_, Choice::Without)) => None,
                        _ => Some(original.clone()),
                    };
                    conversion.preset.set_profile(profile);
                }
                item.action = if matches!(decision, Some((_, Choice::Skip))) {
                    Action::ProfileSkipped
                } else if conversion.is_empty() {
                    Action::Empty
                } else {
                    Action::Import
                };
                if item.action.imports() {
                    settle_name(&mut item, &existing.0, &planned);
                }
            }
            if let Some(conversion) = item.conversion.as_ref().filter(|_| item.action.imports()) {
                planned
                    .entry(name_key(&item.group, &item.name))
                    .or_default()
                    .push((
                        conversion.preset.name().to_owned(),
                        comparison_encoding(&conversion.preset),
                    ));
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

/// Gives `item` a name free in its group, by the store's own rules (the
/// name as stored, compared like [`PresetStore::save`] does), or marks it
/// already imported when the group has the same preset by that name,
/// including a saved copy with the original profile reference.
fn settle_name(item: &mut Planned, existing: &Names, planned: &Names) {
    let Some(conversion) = item.conversion.as_mut() else {
        return;
    };
    let group = item.group.clone();
    let mut mine = conversion.preset.clone();
    mine.set_name(&item.title);
    let own = mine.name().to_owned();
    let original = item.original_profile.as_ref().and_then(|original| {
        (mine.profile() != Some(original)).then(|| {
            let mut preset = mine.clone();
            preset.set_profile(Some(original.clone()));
            preset
        })
    });
    let encoded_as = |preset: &Preset, name: &str| {
        let mut preset = preset.clone();
        preset.set_name(name);
        comparison_encoding(&preset)
    };
    // `Some(true)` when `name` is taken by the same preset, `Some(false)`
    // by another one, `None` when free.
    let taken = |name: &str| -> Option<bool> {
        let key = name_key(&group, name);
        existing
            .get(&key)
            .into_iter()
            .flatten()
            .map(|(known, encoded)| {
                *encoded == encoded_as(&mine, known)
                    || original
                        .as_ref()
                        .is_some_and(|preset| *encoded == encoded_as(preset, known))
            })
            .chain(
                planned
                    .get(&key)
                    .into_iter()
                    .flatten()
                    .map(|(known, encoded)| *encoded == encoded_as(&mine, known)),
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
    apply_with(plan, store, &mut || true)
}

/// How many presets [`apply`] would write.
pub fn to_write(plan: &Plan) -> usize {
    plan.items
        .iter()
        .filter(|item| item.action.imports() && item.conversion.is_some())
        .count()
}

/// [`apply`], asking `go_on` before each preset; it stops, writing
/// nothing more, when that returns false.
pub fn apply_with(
    plan: &Plan,
    store: &PresetStore,
    go_on: &mut dyn FnMut() -> bool,
) -> (Vec<Written>, Option<String>) {
    let mut written = Vec::new();
    let mut batch = store.batch();
    for item in plan.items.iter().filter(|item| item.action.imports()) {
        let Some(conversion) = &item.conversion else {
            continue;
        };
        if !go_on() {
            break;
        }
        let mut preset = conversion.preset.clone();
        let mut saved = batch.save(&item.group, &preset);
        for count in 2..MAX_RETRIES {
            if !matches!(saved, Err(PresetError::Exists { .. })) {
                break;
            }
            preset.set_name(&numbered(&item.name, count));
            saved = batch.save(&item.group, &preset);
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
            item.format_label(),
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
        text.push_str("not imported, Lysarkiv has no tool for them yet:\n");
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
