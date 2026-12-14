//! The dry run and the import: which Lightroom images match photos on disk
//! (or in this catalog), what each field would change under a conflict
//! policy, and the import itself.

mod copies;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use catalog_sqlite::{
    AssignedKeyword, CatalogError, CollectionRules, ColorLabel, Culling, DevelopImport, Flag,
    ImportDecision, ImportOutcome, ImportState, KeywordFlags, KeywordRef, Library, LightroomImage,
    LightroomImport, LightroomPhoto, LightroomTree, LinkedPath, PhotoId, PhotoState,
    TreeCollection, TreeCounts, TreeKeyword, VersionId, VolumeId, name_key,
};
use photo_metadata::{Descriptive, DescriptiveEdits, EditField};
use serde_json::json;

use crate::catalog::{Catalog, CollectionCounts, CollectionKind, Image, ReadError};
use crate::develop::{
    DevelopPolicy, DevelopReader, DevelopScan, DevelopSection, DevelopSummary, PhotoReport,
};
use crate::labels::{color_label, color_name};
use crate::previews::PreviewState;
use crate::progress::read_cancelled;
use crate::roots::{self, RootVolume};
use crate::smart::{Unmapped, map_smart};

pub use copies::CopyReport;

/// What Lightroom's Quick Collection is called here, so it does not mix
/// with this app's own.
pub const QUICK_COLLECTION: &str = "Quick Collection (Lightroom)";

/// What to do when a photo already has a value that differs from
/// Lightroom's.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Policy {
    /// Each field takes Lightroom's value only where ours is empty.
    #[default]
    FillEmpty,
    /// Lightroom's value replaces ours wherever Lightroom has one; an empty
    /// Lightroom field never clears ours.
    TakeLightroom,
    /// A photo with any field that disagrees with Lightroom is left as it
    /// is; the others are filled.
    KeepOurs,
}

impl Policy {
    pub const ALL: [Self; 3] = [Self::FillEmpty, Self::TakeLightroom, Self::KeepOurs];

    pub const fn id(self) -> &'static str {
        match self {
            Self::FillEmpty => "fill-empty",
            Self::TakeLightroom => "take-lightroom",
            Self::KeepOurs => "keep-ours",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::FillEmpty => "Fill only empty fields",
            Self::TakeLightroom => "Take Lightroom's values",
            Self::KeepOurs => "Keep ours",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|policy| policy.id() == id)
    }
}

/// The imported fields.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Field {
    Flag,
    Rating,
    Label,
    Title,
    Caption,
    Keywords,
    Creator,
    Copyright,
}

impl Field {
    pub const ALL: [Self; 8] = [
        Self::Flag,
        Self::Rating,
        Self::Label,
        Self::Title,
        Self::Caption,
        Self::Keywords,
        Self::Creator,
        Self::Copyright,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Flag => "Pick / reject",
            Self::Rating => "Rating",
            Self::Label => "Colour label",
            Self::Title => "Title",
            Self::Caption => "Caption",
            Self::Keywords => "Keywords",
            Self::Creator => "Creator",
            Self::Copyright => "Copyright",
        }
    }

    const fn edit_field(self) -> Option<EditField> {
        match self {
            Self::Title => Some(EditField::Title),
            Self::Caption => Some(EditField::Caption),
            Self::Keywords => Some(EditField::Keywords),
            Self::Creator => Some(EditField::Creator),
            Self::Copyright => Some(EditField::Copyright),
            _ => None,
        }
    }
}

/// One Lightroom image's importable values, in this app's terms.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Values {
    pub flag: Flag,
    pub rating: u8,
    pub label: ColorLabel,
    pub title: Option<String>,
    pub caption: Option<String>,
    /// The applied keywords: each an index into [`Catalog::keywords`] with
    /// its path as named here (see [`keyword_name`]), without duplicates.
    pub keywords: Vec<(usize, Vec<String>)>,
    pub creator: Option<String>,
    pub copyright: Option<String>,
}

impl Values {
    /// `keyword_paths` holds each of the catalog's keywords' paths as named
    /// here (see [`Plan::keyword_paths`]).
    pub fn of(image: &Image, keyword_paths: &[Vec<String>]) -> Self {
        let mut keywords: Vec<(usize, Vec<String>)> = Vec::with_capacity(image.keywords.len());
        for &index in &image.keywords {
            let Some(path) = keyword_paths.get(index) else {
                continue;
            };
            if !keywords
                .iter()
                .any(|(_, known)| path_key(known) == path_key(path))
            {
                keywords.push((index, path.clone()));
            }
        }
        Self {
            flag: match image.pick {
                1 => Flag::Picked,
                -1 => Flag::Rejected,
                _ => Flag::Unflagged,
            },
            rating: image.rating.min(5),
            label: color_label(&image.label).unwrap_or_default(),
            title: image.title.clone(),
            caption: image.caption.clone(),
            keywords,
            creator: image.creator.clone(),
            copyright: image.copyright.clone(),
        }
    }

    fn text(&self, field: Field) -> String {
        match field {
            Field::Flag => flag_text(self.flag),
            Field::Rating => rating_text(self.rating),
            Field::Label => label_text(self.label),
            Field::Title => text_of(&self.title),
            Field::Caption => text_of(&self.caption),
            Field::Keywords => keywords_text(self.keywords.iter().map(|(_, path)| path.as_slice())),
            Field::Creator => text_of(&self.creator),
            Field::Copyright => text_of(&self.copyright),
        }
    }
}

/// A keyword name as this app can store it: `,`, `;`, `>`, `›`, `|` and
/// line breaks (which separate keywords and path levels here) replaced by
/// `-`, trimmed; "Untitled" when nothing is left.
pub fn keyword_name(name: &str) -> String {
    let replaced: String = name
        .chars()
        .map(|character| match character {
            ',' | ';' | '>' | '\u{203a}' | '|' | '\n' | '\r' => '-',
            other => other,
        })
        .collect();
    match replaced.trim() {
        "" => "Untitled".to_owned(),
        trimmed => trimmed.to_owned(),
    }
}

/// A path compared as this catalog compares names: each level's
/// [`name_key`].
fn path_key<S: AsRef<str>>(path: &[S]) -> Vec<String> {
    path.iter().map(|level| name_key(level.as_ref())).collect()
}

/// A field's comparable value: empty when unset, keywords as sorted,
/// lower-cased paths.
fn current_text(
    field: Field,
    culling: &Culling,
    effective: &Descriptive,
    keywords: &[AssignedKeyword],
) -> String {
    match field {
        Field::Flag => flag_text(culling.flag),
        Field::Rating => rating_text(culling.rating),
        Field::Label => label_text(culling.color_label),
        Field::Title => text_of(&effective.title),
        Field::Caption => text_of(&effective.caption),
        Field::Keywords => keywords_text(keywords.iter().map(|keyword| keyword.path.as_slice())),
        Field::Creator => effective.creators.join("; ").trim().to_owned(),
        Field::Copyright => text_of(&effective.copyright),
    }
}

fn flag_text(flag: Flag) -> String {
    match flag {
        Flag::Unflagged => String::new(),
        Flag::Picked => "picked".to_owned(),
        Flag::Rejected => "rejected".to_owned(),
    }
}

fn rating_text(rating: u8) -> String {
    if rating == 0 {
        String::new()
    } else {
        rating.to_string()
    }
}

fn label_text(label: ColorLabel) -> String {
    if label == ColorLabel::None {
        String::new()
    } else {
        color_name(label).to_owned()
    }
}

fn text_of(value: &Option<String>) -> String {
    value.as_deref().unwrap_or_default().trim().to_owned()
}

fn keywords_text<'a>(paths: impl Iterator<Item = &'a [String]>) -> String {
    let mut keys: Vec<String> = paths.map(|path| path_key(path).join("|")).collect();
    keys.sort();
    keys.dedup();
    keys.join("\n")
}

/// Whether ours and Lightroom's values for `field` both exist and differ.
fn conflicts(ours: &str, theirs: &str) -> bool {
    !ours.is_empty() && !theirs.is_empty() && ours != theirs
}

/// Whether the photo's keywords say what Lightroom's paths say, only
/// placed differently: every Lightroom path is assigned, or its last name
/// is at the top level; and every keyword it has is one of the paths, an
/// ancestor of one, or a top-level keyword named like a level of one. Such
/// keywords are tidied into Lightroom's paths under every policy (the
/// flat `Places`, `USA`, `New York` become `Places › USA › New York`).
pub fn same_keywords(ours: &[AssignedKeyword], theirs: &[(usize, Vec<String>)]) -> bool {
    if ours.is_empty() || theirs.is_empty() {
        return false;
    }
    let ours: Vec<Vec<String>> = ours.iter().map(|keyword| path_key(&keyword.path)).collect();
    let theirs: Vec<Vec<String>> = theirs.iter().map(|(_, path)| path_key(path)).collect();
    let levels: HashSet<&String> = theirs.iter().flatten().collect();
    let covered = theirs.iter().all(|path| {
        ours.iter()
            .any(|mine| mine == path || (mine.len() == 1 && path.last() == mine.first()))
    });
    let allowed = ours.iter().all(|mine| {
        theirs.iter().any(|path| path.starts_with(mine))
            || (mine.len() == 1 && levels.contains(&mine[0]))
    });
    covered && allowed
}

/// The photo's new culling, edits and keywords under `policy`. Pure: the
/// dry run and the import share it. The keywords' [`KeywordRef::Tree`]
/// indices are into [`Catalog::keywords`]; `None` leaves them as they are.
pub fn decide(policy: Policy, current: &PhotoState, lightroom: &Values) -> ImportDecision {
    decide_with_keywords(
        policy,
        current,
        lightroom,
        same_keywords(&current.keywords, &lightroom.keywords),
    )
}

fn decide_with_keywords(
    policy: Policy,
    current: &PhotoState,
    lightroom: &Values,
    same: bool,
) -> ImportDecision {
    let effective = current.edits.apply(&current.file);
    let pairs: Vec<(Field, String, String)> = Field::ALL
        .into_iter()
        .filter(|field| *field != Field::Keywords)
        .map(|field| {
            (
                field,
                current_text(field, &current.culling, &effective, &current.keywords),
                lightroom.text(field),
            )
        })
        .collect();
    let ours_empty = current.keywords.is_empty();
    let theirs_empty = lightroom.keywords.is_empty();
    let keyword_conflict = !ours_empty && !theirs_empty && !same;
    let any_conflict = keyword_conflict
        || pairs
            .iter()
            .any(|(_, ours, theirs)| conflicts(ours, theirs));
    let take = |ours: &str, theirs: &str| match policy {
        Policy::FillEmpty => ours.is_empty() && !theirs.is_empty(),
        Policy::TakeLightroom => !theirs.is_empty() && ours != theirs,
        Policy::KeepOurs => !any_conflict && ours.is_empty() && !theirs.is_empty(),
    };
    let mut culling = current.culling;
    let mut edits: DescriptiveEdits = current.edits.clone();
    for (field, ours, theirs) in &pairs {
        if !take(ours, theirs) {
            continue;
        }
        match field {
            Field::Flag => culling.flag = lightroom.flag,
            Field::Rating => culling.rating = lightroom.rating,
            Field::Label => culling.color_label = lightroom.label,
            _ => {
                if let Some(edit) = field.edit_field() {
                    edits.set_text(edit, theirs);
                }
            }
        }
    }
    let culled = culling.flag != current.culling.flag
        || culling.rating != current.culling.rating
        || culling.color_label != current.culling.color_label;
    culling.reviewed = current.culling.reviewed || culled;
    let unchanged = current_text(Field::Keywords, &culling, &effective, &current.keywords)
        == lightroom.text(Field::Keywords);
    let take_keywords = !theirs_empty
        && !unchanged
        && match policy {
            Policy::FillEmpty => ours_empty || same,
            Policy::TakeLightroom => true,
            Policy::KeepOurs => !any_conflict,
        };
    ImportDecision {
        state: ImportState { culling, edits },
        keywords: take_keywords.then(|| {
            lightroom
                .keywords
                .iter()
                .map(|(index, _)| KeywordRef::Tree(*index))
                .collect()
        }),
        develop: None,
    }
}

/// Where a matched Lightroom image was found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Found {
    /// The original is on disk at the (possibly remapped) path.
    Disk,
    /// Not on disk, but this catalog already has a photo at that path (an
    /// offline volume, say).
    Catalog,
    /// Under a root on a volume that is not connected, and new to this
    /// catalog: imported as an offline photo (#227 step 5).
    Offline,
}

/// A Lightroom image matched with a photo path.
#[derive(Clone, Debug)]
pub struct Match {
    /// Index into [`Catalog::images`].
    pub image: usize,
    pub path: PathBuf,
    pub found: Found,
    /// The photo's id and state when this catalog already has it.
    pub current: Option<(PhotoId, PhotoState)>,
    master_version: Option<VersionId>,
    copies: Vec<MatchedCopy>,
    /// Lightroom's preview of the image (#185, phase 2).
    pub preview: PreviewState,
}

#[derive(Clone, Debug)]
struct MatchedCopy {
    image: usize,
    version: Option<VersionId>,
    name: Option<String>,
    developed: bool,
}

/// One Lightroom root folder's matching.
#[derive(Clone, Debug, Default)]
pub struct RootPlan {
    /// Index into [`Catalog::roots`].
    pub root: usize,
    /// The folder chosen to stand in for the root, when it moved.
    pub replacement: Option<PathBuf>,
    /// The volume the root was pointed at, when it is one that is not
    /// connected; [`Self::replacement`] is then the folder on it.
    pub pinned: Option<VolumeId>,
    /// Whether the (replacement) root folder exists.
    pub folder_found: bool,
    /// The volume of a root folder not found on disk (`None` on the
    /// system volume).
    pub volume: Option<RootVolume>,
    /// Importable images (supported formats, no virtual copies) under it.
    pub images: Vec<usize>,
    pub matched: Vec<Match>,
    pub missing: u64,
}

impl RootPlan {
    /// The volume the root is on when it is not connected: its new photos
    /// are imported as offline.
    pub fn offline_volume(&self) -> Option<&RootVolume> {
        self.volume.as_ref().filter(|volume| !volume.connected)
    }
}

/// A dry run: a catalog matched with disk and with this catalog. Changing a
/// root's replacement re-matches only that root.
#[derive(Clone, Debug)]
pub struct Plan {
    pub catalog: Catalog,
    pub roots: Vec<RootPlan>,
    pub virtual_copies: u64,
    copies: HashMap<i64, Vec<usize>>,
    /// File extension (lower-case) → images skipped as unsupported.
    pub unsupported: BTreeMap<String, u64>,
    /// Each of [`Catalog::keywords`]' paths as named here (see
    /// [`keyword_name`]).
    pub keyword_paths: Vec<Vec<String>>,
    /// Per keyword of [`Catalog::keywords`]: whether it is applied to an
    /// image in Lightroom, or is the parent of one that is. The others are
    /// imported only when asked ("Also import unused keywords").
    pub keyword_used: Vec<bool>,
    /// What placing the keywords and collections would do: without and
    /// with the unused keywords.
    pub placement: [TreeCounts; 2],
    /// The importable images' develop settings, once scanned
    /// ([`Self::scan_develop`]) for "Import develop settings" (#319).
    pub develop: Option<DevelopScan>,
}

/// One field's line in the report.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FieldReport {
    pub field: Field,
    /// Matched photos with a Lightroom value.
    pub in_lightroom: u64,
    /// ...that already have a different value of ours.
    pub conflicts: u64,
    /// ...that the import would change under the chosen policy.
    pub will_change: u64,
}

/// One root's line in the report.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RootReport {
    pub name: String,
    pub lightroom_path: String,
    pub replacement: Option<PathBuf>,
    pub folder_found: bool,
    pub images: u64,
    pub matched: u64,
    pub missing: u64,
    /// The volume, when the root is on one that is not connected.
    pub offline_volume: Option<String>,
    /// Whether the root was pointed at that volume in the dry run.
    pub pinned: bool,
    /// Matched photos new to this catalog, imported as offline.
    pub offline: u64,
}

/// A Lightroom label name, its colour here (`None` when unmapped) and the
/// matched photos carrying it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LabelReport {
    pub name: String,
    pub color: Option<ColorLabel>,
    pub photos: u64,
}

/// How many matched photos have a Lightroom preview to show as their
/// reference.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PreviewReport {
    /// The `… Previews.lrdata` folder looked for.
    pub folder: PathBuf,
    pub found: bool,
    /// Why it could not be read, when it exists.
    pub problem: Option<String>,
    pub available: u64,
    pub not_rendered: u64,
    pub file_missing: u64,
    /// The first photos without one (Lightroom path), in import order.
    pub without: Vec<String>,
}

impl PreviewReport {
    /// How many of the photos without a preview [`Self::without`] lists.
    pub const LISTED: usize = 20;

    pub fn missing(&self) -> u64 {
        self.not_rendered + self.file_missing
    }
}

/// The dry-run report.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report {
    pub policy: Policy,
    pub catalog_path: PathBuf,
    pub catalog_version: Option<String>,
    pub warnings: Vec<String>,
    pub lightroom_images: u64,
    pub virtual_copies: u64,
    pub copies: Vec<CopyReport>,
    /// `(extension, images)`, most first.
    pub unsupported: Vec<(String, u64)>,
    pub importable: u64,
    pub matched_on_disk: u64,
    /// Matched only by this catalog's offline photos.
    pub matched_in_catalog: u64,
    /// New photos under roots on volumes that are not connected, imported
    /// as offline (#227 step 5).
    pub matched_offline: u64,
    pub missing: u64,
    /// Matched photos this catalog does not know yet (added as new photos).
    pub new_photos: u64,
    pub roots: Vec<RootReport>,
    pub fields: Vec<FieldReport>,
    pub photos_changing: u64,
    pub photos_with_conflicts: u64,
    pub labels: Vec<LabelReport>,
    /// Matched photos whose keywords sit under a parent keyword.
    pub hierarchical_keywords: u64,
    /// Matched photos in at least one collection.
    pub photos_in_collections: u64,
    pub collections: CollectionCounts,
    pub previews: PreviewReport,
    pub tree: TreeReport,
    /// When develop settings are imported (#319).
    pub develop: Option<DevelopSection>,
}

/// The dry run's section on keywords and collections (#228 step 4).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TreeReport {
    /// Whether the unused keywords are imported too.
    pub unused_included: bool,
    /// Lightroom keywords applied to at least one image.
    pub keywords_applied: u64,
    /// Lightroom keywords applied to none and parent of none that is: what
    /// "Also import unused keywords" adds.
    pub keywords_unused: u64,
    /// The imported keywords that have synonyms.
    pub keywords_with_synonyms: u64,
    /// Levels of the deepest imported keyword path.
    pub depth: u64,
    /// Keyword paths whose names had characters replaced: `(Lightroom's
    /// path, the path here)`, joined with ` › `.
    pub renamed_keywords: Vec<(String, String)>,
    pub sets: u64,
    /// Ordinary collections, the Quick Collection included.
    pub collections: u64,
    pub empty_collections: u64,
    /// Matched photos in Lightroom's Quick Collection.
    pub quick_photos: u64,
    /// Memberships of Lightroom images not imported (other formats and
    /// missing originals, including their copies).
    pub memberships_not_imported: u64,
    /// Smart collections imported with their rules: their paths.
    pub smart_imported: Vec<String>,
    /// Smart collections skipped: path, and the first rule without an
    /// equivalent here, with why.
    pub smart_skipped: Vec<(String, Unmapped)>,
    /// What placing them here does.
    pub placement: TreeCounts,
}

impl TreeReport {
    /// How many renamed keywords and smart collections the report lists by
    /// name.
    pub const LISTED: usize = 20;
}

impl Report {
    pub fn matched(&self) -> u64 {
        self.matched_on_disk + self.matched_in_catalog + self.matched_offline
    }

    pub fn unsupported_total(&self) -> u64 {
        self.unsupported.iter().map(|(_, count)| count).sum()
    }

    /// The summary stored with the import in the catalog's log.
    pub fn summary_json(&self, remaps: &[(String, String)]) -> String {
        let tree = &self.tree;
        json!({
            "schema": 3,
            "lightroom_version": self.catalog_version,
            "lightroom_images": self.lightroom_images,
            "virtual_copies_imported": self.copies.len(),
            "virtual_copies_skipped": self.virtual_copies.saturating_sub(self.copies.len() as u64),
            "virtual_copy_details": self.copies.iter().map(CopyReport::summary_json).collect::<Vec<_>>(),
            "unsupported_skipped": self.unsupported.iter().map(|(extension, count)| json!({"extension": extension, "images": count})).collect::<Vec<_>>(),
            "matched_on_disk": self.matched_on_disk,
            "matched_in_catalog": self.matched_in_catalog,
            "matched_offline": self.matched_offline,
            "offline_roots": self.roots.iter().filter_map(|root| root.offline_volume.as_ref().map(|volume| json!({
                "lightroom": root.lightroom_path,
                "volume": volume,
                "photos": root.offline,
            }))).collect::<Vec<_>>(),
            "missing": self.missing,
            "new_photos": self.new_photos,
            "remapped_roots": remaps.iter().map(|(from, to)| json!({"lightroom": from, "folder": to})).collect::<Vec<_>>(),
            "fields": self.fields.iter().map(|field| json!({
                "field": field.field.label(),
                "in_lightroom": field.in_lightroom,
                "conflicts": field.conflicts,
                "changed": field.will_change,
            })).collect::<Vec<_>>(),
            "label_mapping": self.labels.iter().map(|label| json!({
                "lightroom": label.name,
                "color": label.color.map(color_name),
                "photos": label.photos,
            })).collect::<Vec<_>>(),
            "keywords": {
                "applied": tree.keywords_applied,
                "unused": tree.keywords_unused,
                "unused_imported": tree.unused_included,
                "created": tree.placement.keywords_created,
                "reused": tree.placement.keywords_reused,
                "renamed": tree.renamed_keywords.iter().map(|(from, to)| json!({"lightroom": from, "here": to})).collect::<Vec<_>>(),
            },
            "collections": {
                "photos": self.photos_in_collections,
                "collections": self.collections.collections,
                "sets": self.collections.sets,
                "empty": tree.empty_collections,
                "sets_created": tree.placement.sets_created,
                "collections_created": tree.placement.collections_created,
                "merged": tree.placement.collections_reused,
                "renamed": tree.placement.collections_renamed,
                "memberships_added": tree.placement.memberships_added,
                "memberships_not_imported": tree.memberships_not_imported,
                "quick_collection_photos": tree.quick_photos,
                "smart_created": tree.placement.smart_created,
                "smart_imported": tree.smart_imported,
                "smart_skipped": tree.smart_skipped.iter().map(|(path, unmapped)| json!({"path": path, "first_rule": unmapped.rule, "reason": unmapped.reason})).collect::<Vec<_>>(),
                "other_skipped": self.collections.other,
            },
            "previews": {
                "folder": self.previews.folder.display().to_string(),
                "found": self.previews.found,
                "problem": self.previews.problem,
                "available": self.previews.available,
                "not_rendered": self.previews.not_rendered,
                "file_missing": self.previews.file_missing,
            },
            "develop": self.develop.as_ref().map(DevelopSection::summary_json),
        })
        .to_string()
    }
}

/// The result of [`Plan::apply`].
#[derive(Clone, Debug)]
pub struct Applied {
    pub report: Report,
    pub outcome: ImportOutcome,
}

impl Plan {
    /// Matches every importable image of `catalog` by its recorded path.
    /// Reads `library`, never writes it; never writes the disk.
    pub fn new(catalog: Catalog, library: &Library) -> Result<Self, CatalogError> {
        Self::new_observed(
            catalog,
            library,
            &crate::ReadObserver::new(&std::sync::atomic::AtomicBool::new(false), &|_| {}),
        )
    }

    pub fn new_observed(
        catalog: Catalog,
        library: &Library,
        progress: &crate::ReadObserver<'_>,
    ) -> Result<Self, CatalogError> {
        progress
            .start("Preparing photos for matching", None)
            .map_err(read_cancelled)?;
        let mut roots: Vec<RootPlan> = (0..catalog.roots.len())
            .map(|root| RootPlan {
                root,
                ..RootPlan::default()
            })
            .collect();
        let mut copies: HashMap<i64, Vec<usize>> = HashMap::new();
        let mut unsupported = BTreeMap::new();
        for (index, image) in catalog.images.iter().enumerate() {
            progress.check_catalog()?;
            if let Some(master) = image.master {
                copies.entry(master).or_default().push(index);
                continue;
            }
            let extension = image.extension.to_lowercase();
            if raw_loader::formats::raw_format(&extension).is_none() {
                *unsupported.entry(extension).or_insert(0) += 1;
                continue;
            }
            roots[image.root].images.push(index);
        }
        let keyword_paths = (0..catalog.keywords.len())
            .map(|index| {
                catalog
                    .keyword_path(index)
                    .iter()
                    .map(|name| keyword_name(name))
                    .collect()
            })
            .collect();
        let mut keyword_used = vec![false; catalog.keywords.len()];
        for index in (0..catalog.keywords.len()).rev() {
            if catalog.keywords[index].images > 0 {
                keyword_used[index] = true;
            }
            if keyword_used[index]
                && let Some(parent) = catalog.keywords[index].parent
                && let Some(used) = keyword_used.get_mut(parent)
            {
                *used = true;
            }
        }
        let mut plan = Self {
            catalog,
            roots,
            virtual_copies: copies.values().map(|copies| copies.len() as u64).sum(),
            copies,
            unsupported,
            keyword_paths,
            keyword_used,
            placement: [TreeCounts::default(); 2],
            develop: None,
        };
        let total = plan.roots.iter().map(|root| root.images.len() as u64).sum();
        progress
            .start("Matching photos to files on disk", Some(total))
            .map_err(read_cancelled)?;
        let mut candidates = Vec::with_capacity(plan.roots.len());
        for root in 0..plan.roots.len() {
            candidates.push(plan.find_root(root, library, progress)?);
        }
        progress
            .start("Checking for photos already in this Library", Some(total))
            .map_err(read_cancelled)?;
        for (root, candidates) in candidates.into_iter().enumerate() {
            plan.resolve_root(root, candidates, library, progress)?;
        }
        progress
            .start("Preparing the summary", None)
            .map_err(read_cancelled)?;
        plan.preview_placement_observed(library, progress)?;
        progress.check_catalog()?;
        Ok(plan)
    }

    /// The keywords and collections to place, without or with the unused
    /// keywords; and per keyword and per set or collection of the catalog,
    /// its index in the tree (`None` when left out).
    pub fn lightroom_tree(
        &self,
        unused: bool,
    ) -> (LightroomTree, Vec<Option<usize>>, Vec<Option<usize>>) {
        let mut tree = LightroomTree::default();
        let mut keywords = vec![None; self.catalog.keywords.len()];
        // Parents come before children, so a parent's index is known.
        for (index, keyword) in self.catalog.keywords.iter().enumerate() {
            if !unused && !self.keyword_used[index] {
                continue;
            }
            let parent = match keyword.parent {
                Some(parent) => match keywords.get(parent).copied().flatten() {
                    Some(parent) => Some(parent),
                    None => continue,
                },
                None => None,
            };
            keywords[index] = Some(tree.keywords.len());
            tree.keywords.push(TreeKeyword {
                parent,
                name: keyword_name(&keyword.name),
                item: keyword.id.to_string(),
                synonyms: keyword.synonyms.clone(),
                flags: keyword.flags.map(|flags| KeywordFlags {
                    export: flags.export,
                    export_parents: flags.parents,
                    export_synonyms: flags.synonyms,
                }),
            });
        }
        let mut collections = vec![None; self.catalog.sets_and_collections.len()];
        for (index, collection) in self.catalog.sets_and_collections.iter().enumerate() {
            let parent = collection
                .parent
                .and_then(|parent| collections.get(parent).copied().flatten());
            let (name, parent, rules) = match collection.kind {
                CollectionKind::Smart => match smart_mapping(collection) {
                    Ok(rules) => (collection.name.clone(), parent, Some(rules.encode())),
                    Err(_) => continue,
                },
                CollectionKind::Quick => (QUICK_COLLECTION.to_owned(), None, None),
                CollectionKind::Set | CollectionKind::Collection => {
                    (collection.name.clone(), parent, None)
                }
            };
            collections[index] = Some(tree.collections.len());
            tree.collections.push(TreeCollection {
                parent,
                name,
                item: collection.id.to_string(),
                set: collection.kind == CollectionKind::Set,
                rules,
            });
        }
        (tree, keywords, collections)
    }

    /// The tree indices of the collections (not sets) `image` is in.
    fn image_collections(&self, image: &Image, collections: &[Option<usize>]) -> Vec<usize> {
        image
            .collections
            .iter()
            .filter(|index| {
                self.catalog
                    .sets_and_collections
                    .get(**index)
                    .is_some_and(|collection| collection.kind.holds_photos())
            })
            .filter_map(|index| collections.get(*index).copied().flatten())
            .collect()
    }

    fn preview_placement_observed(
        &mut self,
        library: &Library,
        progress: &crate::ReadObserver<'_>,
    ) -> Result<(), CatalogError> {
        let catalog_path = absolute(&self.catalog.path);
        for unused in [false, true] {
            let (tree, _, collections) = self.lightroom_tree(unused);
            let mut versions = Vec::new();
            for found in self.matches() {
                if found.current.is_none() || found.master_version.is_some() {
                    versions.push((
                        found.master_version.clone(),
                        self.image_collections(&self.catalog.images[found.image], &collections),
                    ));
                }
                versions.extend(found.copies.iter().map(|copy| {
                    (
                        copy.version.clone(),
                        self.image_collections(&self.catalog.images[copy.image], &collections),
                    )
                }));
            }
            self.placement[usize::from(unused)] =
                library.preview_lightroom_versions(&catalog_path, &tree, &versions, || {
                    progress.check_catalog()
                })?;
        }
        Ok(())
    }

    /// Uses `folder` in place of Lightroom root `root` (or its recorded path
    /// again for `None`) and re-matches that root.
    pub fn remap(
        &mut self,
        root: usize,
        folder: Option<PathBuf>,
        library: &Library,
    ) -> Result<(), CatalogError> {
        self.remap_observed(
            root,
            folder,
            library,
            &crate::ReadObserver::new(&std::sync::atomic::AtomicBool::new(false), &|_| {}),
        )
    }

    pub fn remap_observed(
        &mut self,
        root: usize,
        folder: Option<PathBuf>,
        library: &Library,
        progress: &crate::ReadObserver<'_>,
    ) -> Result<(), CatalogError> {
        if let Some(plan) = self.roots.get_mut(root) {
            plan.replacement = folder;
            plan.pinned = None;
            self.match_one(root, library, progress)?;
            self.preview_placement_observed(library, progress)?;
        }
        Ok(())
    }

    /// Points Lightroom root `root` at `volume`, one that is not connected
    /// (see [`roots::offline_volumes`]), so its photos are imported as
    /// offline under it (#227 step 5); see [`roots::path_on_volume`].
    pub fn remap_to_volume(
        &mut self,
        root: usize,
        volume: VolumeId,
        library: &Library,
    ) -> Result<(), CatalogError> {
        self.remap_to_volume_observed(
            root,
            volume,
            library,
            &crate::ReadObserver::new(&std::sync::atomic::AtomicBool::new(false), &|_| {}),
        )
    }

    pub fn remap_to_volume_observed(
        &mut self,
        root: usize,
        volume: VolumeId,
        library: &Library,
        progress: &crate::ReadObserver<'_>,
    ) -> Result<(), CatalogError> {
        let found = library
            .volume(volume)?
            .ok_or(CatalogError::UnknownVolume(volume))?;
        if let Some(plan) = self.roots.get_mut(root) {
            let recorded = Path::new(&self.catalog.roots[plan.root].absolute_path);
            plan.replacement = Some(roots::path_on_volume(recorded, &found));
            plan.pinned = Some(volume);
            self.match_one(root, library, progress)?;
            self.preview_placement_observed(library, progress)?;
        }
        Ok(())
    }

    /// The folder standing in for root `root`.
    pub fn root_folder(&self, root: usize) -> PathBuf {
        let plan = &self.roots[root];
        plan.replacement
            .clone()
            .unwrap_or_else(|| PathBuf::from(&self.catalog.roots[plan.root].absolute_path))
    }

    fn match_one(
        &mut self,
        root: usize,
        library: &Library,
        progress: &crate::ReadObserver<'_>,
    ) -> Result<(), CatalogError> {
        let total = self.roots[root].images.len() as u64;
        progress
            .start("Matching photos to files on disk", Some(total))
            .map_err(read_cancelled)?;
        let candidates = self.find_root(root, library, progress)?;
        progress
            .start("Checking for photos already in this Library", Some(total))
            .map_err(read_cancelled)?;
        self.resolve_root(root, candidates, library, progress)?;
        progress
            .start("Preparing the summary", None)
            .map_err(read_cancelled)?;
        Ok(())
    }

    fn find_root(
        &mut self,
        root: usize,
        library: &Library,
        progress: &crate::ReadObserver<'_>,
    ) -> Result<Vec<(usize, PathBuf, bool)>, CatalogError> {
        let folder = self.root_folder(root);
        let plan = &mut self.roots[root];
        // A root pointed at a volume that is not connected is not looked
        // for on disk: another volume may be mounted at its path.
        let pinned = match plan.pinned {
            Some(id) => roots::volume_of(&folder, library, Some(id))?,
            None => None,
        };
        plan.folder_found =
            pinned.as_ref().is_none_or(|volume| volume.connected) && folder.is_dir();
        plan.volume = match (plan.folder_found, pinned) {
            (true, _) => None,
            (false, Some(volume)) => Some(volume),
            (false, None) => roots::volume_of(&folder, library, None)?,
        };
        plan.matched.clear();
        plan.missing = 0;
        let mut directories: HashMap<PathBuf, Option<PathBuf>> = HashMap::new();
        let mut candidates = Vec::with_capacity(plan.images.len());
        let folder_label = folder.to_string_lossy();
        for &index in &plan.images {
            progress.check_catalog()?;
            let image = &self.catalog.images[index];
            let path = folder.join(image.path_from_root.trim_start_matches('/'));
            let on_disk = if plan.folder_found {
                on_disk(&path, &mut directories)
            } else {
                None
            };
            candidates.push((index, on_disk.clone().unwrap_or(path), on_disk.is_some()));
            progress
                .advance(Some(&folder_label))
                .map_err(read_cancelled)?;
        }
        Ok(candidates)
    }

    fn resolve_root(
        &mut self,
        root: usize,
        candidates: Vec<(usize, PathBuf, bool)>,
        library: &Library,
        progress: &crate::ReadObserver<'_>,
    ) -> Result<(), CatalogError> {
        let source = self.source();
        let plan = &mut self.roots[root];
        let offline = plan.offline_volume().is_some();
        // Bound each catalog lookup so cancellation does not wait for an
        // entire large root after the filesystem pass.
        let previews = &self.catalog.previews;
        for batch in candidates.chunks(256) {
            progress.check_catalog()?;
            let paths: Vec<PathBuf> = batch.iter().map(|(_, path, _)| path.clone()).collect();
            let states = library.photo_states(&paths)?;
            for ((image, path, disk), current) in batch.iter().zip(states) {
                progress.advance(None).map_err(read_cancelled)?;
                let found = match (*disk, &current) {
                    (true, _) => Found::Disk,
                    (false, Some(_)) => Found::Catalog,
                    (false, None) if offline => Found::Offline,
                    (false, None) => {
                        plan.missing += 1;
                        continue;
                    }
                };
                let photo = current.as_ref().map(|(id, _)| id);
                let master_version = match photo {
                    Some(photo) => library.lightroom_master_version(photo)?,
                    None => None,
                };
                let mut copies = Vec::new();
                if let Some(indices) = self.copies.get(&self.catalog.images[*image].id) {
                    for &index in indices {
                        progress.check_catalog()?;
                        let version = photo
                            .map(|photo| {
                                copies::source(&self.catalog.images[index])
                                    .version_id(photo, &source)
                            })
                            .transpose()?;
                        let developed = match &version {
                            Some(version) => library.lightroom_version_developed(version)?,
                            None => false,
                        };
                        let name = match &version {
                            Some(version) => library.version(version)?.map(|version| version.name),
                            None => None,
                        };
                        copies.push(MatchedCopy {
                            image: index,
                            version,
                            name,
                            developed,
                        });
                    }
                }
                plan.matched.push(Match {
                    image: *image,
                    path: path.clone(),
                    found,
                    current,
                    master_version,
                    copies,
                    preview: previews.state(self.catalog.images[*image].id),
                });
            }
        }
        Ok(())
    }

    /// The images to import, in order.
    pub fn matches(&self) -> impl Iterator<Item = &Match> {
        self.roots.iter().flat_map(|root| root.matched.iter())
    }

    fn source(&self) -> LightroomImport {
        LightroomImport {
            catalog_path: absolute(&self.catalog.path),
            catalog_id: self.catalog.id.clone(),
            ..LightroomImport::default()
        }
    }

    fn merged_values(
        &self,
        found: &Match,
        mut report: impl FnMut(&Image, &Values, &Values, Option<&str>),
    ) -> (Values, Values) {
        let master = Values::of(&self.catalog.images[found.image], &self.keyword_paths);
        let mut merged = master.clone();
        for copy in &found.copies {
            let image = &self.catalog.images[copy.image];
            let values = Values::of(image, &self.keyword_paths);
            report(image, &master, &values, copy.name.as_deref());
            copies::merge_keywords(&mut merged, values);
        }
        (master, merged)
    }

    /// The dry-run report under `policy`, without or with the unused
    /// keywords, without develop settings.
    pub fn report(&self, policy: Policy, unused_keywords: bool) -> Report {
        self.report_with(policy, unused_keywords, None)
    }

    /// Every importable image's develop settings, read and converted: what
    /// [`Self::report_with`] counts once [`Self::develop`] holds it. About
    /// 0.1 ms an image, so run it off the UI thread.
    pub fn scan_develop(&self) -> Result<DevelopScan, ReadError> {
        self.scan_develop_observed(&crate::ReadObserver::new(
            &std::sync::atomic::AtomicBool::new(false),
            &|_| {},
        ))
    }

    pub fn scan_develop_observed(
        &self,
        progress: &crate::ReadObserver<'_>,
    ) -> Result<DevelopScan, ReadError> {
        let images: Vec<usize> = self
            .roots
            .iter()
            .flat_map(|root| root.images.iter().copied())
            .flat_map(|index| {
                std::iter::once(index).chain(
                    self.copies
                        .get(&self.catalog.images[index].id)
                        .into_iter()
                        .flatten()
                        .copied(),
                )
            })
            .collect();
        DevelopScan::read_observed(&self.catalog, &images, progress)
    }

    /// [`Self::report`], and with `develop` the section on importing
    /// develop settings under that policy (#319).
    pub fn report_with(
        &self,
        policy: Policy,
        unused_keywords: bool,
        develop: Option<DevelopPolicy>,
    ) -> Report {
        let mut fields: Vec<FieldReport> = Field::ALL
            .into_iter()
            .map(|field| FieldReport {
                field,
                in_lightroom: 0,
                conflicts: 0,
                will_change: 0,
            })
            .collect();
        let mut labels: BTreeMap<String, (Option<ColorLabel>, u64)> = BTreeMap::new();
        let (mut on_disk, mut in_catalog, mut offline, mut new_photos) = (0, 0, 0, 0);
        let (mut changing, mut conflicted, mut hierarchical, mut in_collections) = (0, 0, 0, 0);
        let (mut quick_photos, mut matched_memberships) = (0, 0);
        let mut copy_reports = Vec::new();
        let empty = PhotoState::default();
        let mut previews = PreviewReport {
            folder: self.catalog.previews.folder.clone(),
            found: self.catalog.previews.found,
            problem: self.catalog.previews.problem.clone(),
            ..PreviewReport::default()
        };
        for found in self.matches() {
            let image = &self.catalog.images[found.image];
            match found.preview {
                PreviewState::Available => previews.available += 1,
                PreviewState::NotRendered => previews.not_rendered += 1,
                PreviewState::FileMissing => previews.file_missing += 1,
            }
            if found.preview != PreviewState::Available
                && previews.without.len() < PreviewReport::LISTED
            {
                let root = &self.catalog.roots[image.root];
                previews
                    .without
                    .push(format!("{}{}", root.absolute_path, image.path_from_root));
            }
            match found.found {
                Found::Disk => on_disk += 1,
                Found::Catalog => in_catalog += 1,
                Found::Offline => offline += 1,
            }
            if found.current.is_none() {
                new_photos += 1;
            }
            if !image.label.is_empty() {
                let entry = labels
                    .entry(image.label.clone())
                    .or_insert((color_label(&image.label), 0));
                entry.1 += 1;
            }
            let (master, values) = self.merged_values(found, |copy, master, values, name| {
                let root = &self.catalog.roots[image.root];
                copy_reports.push(CopyReport::new(
                    format!("{}{}", root.absolute_path, image.path_from_root),
                    image,
                    copy,
                    master,
                    values,
                    name,
                ));
            });
            hierarchical += u64::from(values.keywords.iter().any(|(_, path)| path.len() > 1));
            let collection_images = image.collections.as_slice();
            let memberships = collection_images
                .iter()
                .filter(|_| found.current.is_none() || found.master_version.is_some())
                .chain(
                    found
                        .copies
                        .iter()
                        .flat_map(|copy| &self.catalog.images[copy.image].collections),
                );
            let mut in_collection = false;
            let mut in_quick = false;
            for index in memberships {
                match self
                    .catalog
                    .sets_and_collections
                    .get(*index)
                    .map(|c| c.kind)
                {
                    Some(CollectionKind::Quick) => in_quick = true,
                    Some(CollectionKind::Collection) => {}
                    _ => continue,
                }
                in_collection = true;
                matched_memberships += 1;
            }
            in_collections += u64::from(in_collection);
            quick_photos += u64::from(in_quick);
            let current = found.current.as_ref().map_or(&empty, |(_, state)| state);
            let effective = current.edits.apply(&current.file);
            let same = matching_master_keywords(current, &master, &values);
            let decision = decide_with_keywords(policy, current, &values, same);
            let after = decision.state;
            let after_effective = after.edits.apply(&current.file);
            let mut any_change = false;
            let mut any_conflict = false;
            for line in &mut fields {
                let ours =
                    current_text(line.field, &current.culling, &effective, &current.keywords);
                let theirs = values.text(line.field);
                let next = match (line.field, &decision.keywords) {
                    (Field::Keywords, Some(_)) => theirs.clone(),
                    _ => current_text(
                        line.field,
                        &after.culling,
                        &after_effective,
                        &current.keywords,
                    ),
                };
                line.in_lightroom += u64::from(!theirs.is_empty());
                let conflict = if line.field == Field::Keywords {
                    !ours.is_empty() && !theirs.is_empty() && !same
                } else {
                    conflicts(&ours, &theirs)
                };
                line.conflicts += u64::from(conflict);
                any_conflict |= conflict;
                let changed = next != ours;
                line.will_change += u64::from(changed);
                any_change |= changed;
            }
            changing += u64::from(any_change);
            conflicted += u64::from(any_conflict);
        }
        let mut unsupported: Vec<(String, u64)> = self
            .unsupported
            .iter()
            .map(|(extension, count)| (extension.clone(), *count))
            .collect();
        unsupported.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        let roots = self
            .roots
            .iter()
            .filter(|root| !root.images.is_empty())
            .map(|plan| {
                let root = &self.catalog.roots[plan.root];
                RootReport {
                    name: root.name.clone(),
                    lightroom_path: root.absolute_path.clone(),
                    replacement: plan.replacement.clone(),
                    folder_found: plan.folder_found,
                    images: plan.images.len() as u64,
                    matched: plan.matched.len() as u64,
                    missing: plan.missing,
                    offline_volume: plan.offline_volume().map(|volume| volume.name.clone()),
                    pinned: plan.pinned.is_some(),
                    offline: plan
                        .matched
                        .iter()
                        .filter(|found| found.found == Found::Offline)
                        .count() as u64,
                }
            })
            .collect();
        let mut labels: Vec<LabelReport> = labels
            .into_iter()
            .map(|(name, (color, photos))| LabelReport {
                name,
                color,
                photos,
            })
            .collect();
        labels.sort_by(|a, b| b.photos.cmp(&a.photos).then_with(|| a.name.cmp(&b.name)));
        Report {
            policy,
            catalog_path: self.catalog.path.clone(),
            catalog_version: self.catalog.version.clone(),
            warnings: self.catalog.warnings.clone(),
            lightroom_images: self.catalog.images.len() as u64,
            virtual_copies: self.virtual_copies,
            copies: copy_reports,
            unsupported,
            importable: self.roots.iter().map(|root| root.images.len() as u64).sum(),
            matched_on_disk: on_disk,
            matched_in_catalog: in_catalog,
            matched_offline: offline,
            missing: self.roots.iter().map(|root| root.missing).sum(),
            new_photos,
            roots,
            fields,
            photos_changing: changing,
            photos_with_conflicts: conflicted,
            labels,
            hierarchical_keywords: hierarchical,
            photos_in_collections: in_collections,
            collections: self.catalog.collections.clone(),
            previews,
            tree: self.tree_report(unused_keywords, quick_photos, matched_memberships),
            develop: develop.map(|policy| {
                DevelopSection::of(
                    policy,
                    self.develop.as_ref(),
                    self.matches().flat_map(|found| {
                        (found.current.is_none() || found.master_version.is_some())
                            .then(|| {
                                (
                                    found.image,
                                    found
                                        .current
                                        .as_ref()
                                        .is_some_and(|(_, state)| state.developed),
                                )
                            })
                            .into_iter()
                            .chain(found.copies.iter().map(|copy| (copy.image, copy.developed)))
                    }),
                )
            }),
        }
    }

    fn tree_report(&self, unused: bool, quick_photos: u64, matched_memberships: u64) -> TreeReport {
        let keywords = &self.catalog.keywords;
        let included = |index: usize| unused || self.keyword_used[index];
        let mut renamed = Vec::new();
        let (mut with_synonyms, mut depth) = (0, 0);
        for (index, keyword) in keywords.iter().enumerate() {
            if !included(index) {
                continue;
            }
            with_synonyms += u64::from(!keyword.synonyms.is_empty());
            depth = depth.max(self.keyword_paths[index].len() as u64);
            if keyword_name(&keyword.name) != keyword.name {
                renamed.push((
                    self.catalog.keyword_path(index).join(" \u{203a} "),
                    self.keyword_paths[index].join(" \u{203a} "),
                ));
            }
        }
        let mut report = TreeReport {
            unused_included: unused,
            keywords_applied: keywords.iter().filter(|keyword| keyword.images > 0).count() as u64,
            keywords_unused: self.keyword_used.iter().filter(|used| !**used).count() as u64,
            keywords_with_synonyms: with_synonyms,
            depth,
            renamed_keywords: renamed,
            quick_photos,
            placement: self.placement[usize::from(unused)],
            ..TreeReport::default()
        };
        let mut memberships = 0;
        for (index, collection) in self.catalog.sets_and_collections.iter().enumerate() {
            match collection.kind {
                CollectionKind::Set => report.sets += 1,
                CollectionKind::Collection | CollectionKind::Quick => {
                    report.collections += 1;
                    report.empty_collections += u64::from(collection.images == 0);
                    memberships += collection.images;
                }
                CollectionKind::Smart => {
                    let path = self.catalog.collection_path(index).join(" \u{203a} ");
                    match smart_mapping(collection) {
                        Ok(_) => report.smart_imported.push(path),
                        Err(unmapped) => report.smart_skipped.push((path, unmapped)),
                    }
                }
            }
        }
        report.memberships_not_imported = memberships.saturating_sub(matched_memberships);
        report
    }

    /// The roots the import records as catalogued folders: those with a
    /// matched photo (#227 step 5).
    pub fn import_roots(&self) -> Vec<catalog_sqlite::ImportRoot> {
        (0..self.roots.len())
            .filter(|&root| !self.roots[root].matched.is_empty())
            .map(|root| {
                let plan = &self.roots[root];
                roots::import_root(&self.root_folder(root), plan.folder_found, plan.pinned)
            })
            .collect()
    }

    /// Indices into [`Self::roots`] of the roots the report lists, in its
    /// order.
    pub fn reported_roots(&self) -> Vec<usize> {
        self.roots
            .iter()
            .enumerate()
            .filter(|(_, root)| !root.images.is_empty())
            .map(|(index, _)| index)
            .collect()
    }

    /// Imports every matched image under `policy` in one catalog
    /// transaction: culling and descriptive edits, a link to the Lightroom
    /// image, and a log entry with the report. Photos this catalog does not
    /// know yet are added (the next scan of their folder indexes them).
    pub fn apply(
        &self,
        policy: Policy,
        unused_keywords: bool,
        library: &mut Library,
    ) -> Result<Applied, CatalogError> {
        self.apply_with(policy, unused_keywords, None, library)
    }

    /// [`Self::apply`], and with `develop` each photo's Lightroom develop
    /// settings as its starting point under that policy, one develop
    /// history step each in the same transaction, with its report (#319).
    /// The settings are read again here, so [`Self::scan_develop`] is only
    /// needed for the dry run's counts.
    pub fn apply_with(
        &self,
        policy: Policy,
        unused_keywords: bool,
        develop: Option<DevelopPolicy>,
        library: &mut Library,
    ) -> Result<Applied, CatalogError> {
        self.apply_with_observed(
            policy,
            unused_keywords,
            develop,
            library,
            &crate::ReadObserver::new(&std::sync::atomic::AtomicBool::new(false), &|_| {}),
        )
    }

    /// [`Self::apply_with`], with progress and cancellation throughout
    /// preparation and writing. Cancellation rolls back the entire import.
    pub fn apply_with_observed(
        &self,
        policy: Policy,
        unused_keywords: bool,
        develop: Option<DevelopPolicy>,
        library: &mut Library,
        progress: &crate::ReadObserver<'_>,
    ) -> Result<Applied, CatalogError> {
        progress
            .start("Preparing the import", None)
            .map_err(read_cancelled)?;
        let report = self.report_with(policy, unused_keywords, develop);
        progress.check_catalog()?;
        // A catalog whose settings cannot be read brings none; the dry run
        // said so.
        let reader = develop.and_then(|_| DevelopReader::open(&self.catalog.path).ok());
        let (tree, keyword_index, collection_index) = self.lightroom_tree(unused_keywords);
        let remaps: Vec<(String, String)> = self
            .roots
            .iter()
            .filter_map(|plan| {
                plan.replacement.as_ref().map(|folder| {
                    (
                        self.catalog.roots[plan.root].absolute_path.clone(),
                        folder.display().to_string(),
                    )
                })
            })
            .collect();
        let matches: Vec<&Match> = self.matches().collect();
        // Each photo's develop settings are read, converted and (for a
        // photo not indexed yet) its file's orientation read here, before
        // the catalog's write transaction: on a large catalog or a slow
        // disk that takes far longer than other writers wait for the lock.
        // The photos the dry run saw edited here are skipped under the
        // default policy, and one edited since stays as it is.
        let total = matches
            .iter()
            .map(|found| 1 + found.copies.len() as u64)
            .sum();
        progress
            .start(
                if develop.is_some() {
                    "Reading orientation and develop settings"
                } else {
                    "Preparing photos"
                },
                Some(total),
            )
            .map_err(read_cancelled)?;
        let mut orientations = HashMap::new();
        let mut developed = Vec::with_capacity(matches.len());
        let mut values = Vec::with_capacity(matches.len());
        let mut photos = Vec::with_capacity(matches.len());
        for found in &matches {
            progress.check_catalog()?;
            let current = found.current.as_ref().map(|(_, state)| state);
            let mut orientation = || {
                current.and_then(|state| state.orientation).or_else(|| {
                    if found.found != Found::Disk {
                        return None;
                    }
                    *orientations
                        .entry(found.path.as_path())
                        .or_insert_with(|| raw_loader::read_file_orientation(&found.path))
                })
            };
            let master = match (develop, &reader) {
                (Some(policy), Some(reader))
                    if !(current.is_some() && found.master_version.is_none())
                        && policy.takes(current.is_some_and(|state| state.developed)) =>
                {
                    develop_import(
                        reader,
                        self.catalog.images[found.image].id,
                        &mut orientation,
                    )
                }
                _ => None,
            };
            developed.push(master);
            progress.advance(None).map_err(read_cancelled)?;
            values.push(self.merged_values(found, |_, _, _, _| {}));
            let image = &self.catalog.images[found.image];
            let root = &self.catalog.roots[image.root];
            photos.push(LightroomPhoto {
                path: found.path.clone(),
                image: LightroomImage {
                    image_id: image.id,
                    image_uuid: image.uuid.clone(),
                    lightroom_path: format!("{}{}", root.absolute_path, image.path_from_root),
                    keywords: image
                        .keywords
                        .iter()
                        .map(|index| {
                            LinkedPath::new(
                                self.catalog.keyword_path(*index),
                                self.catalog.keywords.get(*index).map(|keyword| keyword.id),
                            )
                        })
                        .collect(),
                    collections: image
                        .collections
                        .iter()
                        .map(|index| {
                            LinkedPath::new(
                                self.catalog.collection_path(*index),
                                self.catalog
                                    .sets_and_collections
                                    .get(*index)
                                    .map(|collection| collection.id),
                            )
                        })
                        .collect(),
                    legacy: false,
                },
                collections: self.image_collections(image, &collection_index),
                copies: found
                    .copies
                    .iter()
                    .map(|matched| -> Result<_, CatalogError> {
                        progress.check_catalog()?;
                        let image = &self.catalog.images[matched.image];
                        let mut copy = copies::source(image);
                        copy.collections = self.image_collections(image, &collection_index);
                        if let (Some(policy), Some(reader)) = (develop, &reader)
                            && policy.takes(matched.developed)
                        {
                            copy.overwrite_developed = policy == DevelopPolicy::Overwrite;
                            copy.develop = develop_import(reader, image.id, &mut orientation);
                        }
                        progress.advance(None).map_err(read_cancelled)?;
                        Ok(copy)
                    })
                    .collect::<Result<_, _>>()?,
            });
        }
        progress
            .start("Writing photos to the Library", Some(photos.len() as u64))
            .map_err(read_cancelled)?;
        let import = LightroomImport {
            policy: policy.id().to_owned(),
            summary_json: report.summary_json(&remaps),
            roots: self.import_roots(),
            ..self.source()
        };
        let mut written = 0;
        let outcome = library.import_lightroom_observed(
            &import,
            &tree,
            &photos,
            |index, current| {
                let (master, values) = &values[index];
                let mut decision = decide_with_keywords(
                    policy,
                    current,
                    values,
                    matching_master_keywords(current, master, values),
                );
                if let Some(keywords) = &mut decision.keywords {
                    keywords.retain_mut(|keyword| match keyword {
                        KeywordRef::Tree(index) => {
                            match keyword_index.get(*index).copied().flatten() {
                                Some(placed) => {
                                    *index = placed;
                                    true
                                }
                                None => false,
                            }
                        }
                        KeywordRef::Existing(_) => true,
                    });
                }
                if let Some(develop) = develop
                    && develop.takes(current.developed)
                {
                    decision.develop = developed.get_mut(index).and_then(Option::take);
                }
                decision
            },
            |done| {
                progress.check_catalog()?;
                while written < done {
                    progress.advance(None).map_err(read_cancelled)?;
                    written += 1;
                }
                Ok(())
            },
        )?;
        progress.finish();
        Ok(Applied { report, outcome })
    }
}

fn matching_master_keywords(current: &PhotoState, master: &Values, merged: &Values) -> bool {
    same_keywords(&current.keywords, &master.keywords)
        || (master.keywords.len() != merged.keywords.len()
            && same_keywords(&current.keywords, &merged.keywords))
}

/// A photo's Lightroom develop settings to import, with their report;
/// `None` when it has none to bring.
fn develop_import(
    reader: &DevelopReader,
    image_id: i64,
    orientation: impl FnOnce() -> Option<u8>,
) -> Option<DevelopImport> {
    let develop = reader.get(image_id).ok()??;
    // Even Lightroom orientation 1 can be a user turn back from a
    // sideways original. Only an indexed orientation avoids this read.
    let exif = orientation();
    let conversion = develop.convert(exif).ok()?;
    let adjustments = conversion
        .preset
        .apply_to(&develop_settings::Adjustments::default());
    let summary = DevelopSummary::of(&conversion, &adjustments, develop.adjusted);
    if !summary.edited {
        return None;
    }
    let report_json = PhotoReport::of(&develop, &conversion, &summary).to_json();
    Some(DevelopImport {
        adjustments,
        report_json,
    })
}

fn absolute(path: &Path) -> PathBuf {
    std::fs::canonicalize(path)
        .or_else(|_| std::path::absolute(path))
        .unwrap_or_else(|_| path.to_path_buf())
}

/// The original's path as scans record it (canonical, with the on-disk
/// spelling of each name, so a case or Unicode-normalization difference in
/// Lightroom's record does not make a second photo), or `None` when it is
/// not a file on disk. Directory lookups are cached.
fn on_disk(path: &Path, directories: &mut HashMap<PathBuf, Option<PathBuf>>) -> Option<PathBuf> {
    let parent = path.parent()?;
    let directory = directories
        .entry(parent.to_path_buf())
        .or_insert_with(|| {
            std::fs::canonicalize(parent)
                .ok()
                .filter(|dir| dir.is_dir())
        })
        .clone()?;
    let candidate = directory.join(path.file_name()?);
    let metadata = std::fs::metadata(&candidate).ok()?;
    if !metadata.is_file() {
        return None;
    }
    // A symlinked file stays at its own path; otherwise take the on-disk
    // spelling of its name.
    let canonical = std::fs::canonicalize(&candidate).ok()?;
    if canonical.parent() == Some(directory.as_path()) {
        Some(canonical)
    } else {
        Some(candidate)
    }
}

/// A smart collection's rules here, or why it is not imported.
fn smart_mapping(collection: &crate::catalog::Collection) -> Result<CollectionRules, Unmapped> {
    match &collection.smart {
        Some(smart) => map_smart(smart),
        None => Err(Unmapped {
            rule: String::new(),
            reason: "its rules could not be read",
        }),
    }
}
