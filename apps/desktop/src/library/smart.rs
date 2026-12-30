//! Smart collections in the grid (#228 step 5): their counts, kept
//! current off the UI thread, and the rules editor.
//!
//! A smart collection's photos are whatever its rules match now
//! (`catalog_sqlite::CollectionRules`), so its count changes as photos are
//! rated, flagged, keyworded or catalogued. A [`Counter`] thread at the
//! utility QoS class, with its own catalog connection, counts every smart
//! collection (and every set with one below it), at most twice a second,
//! whenever what rules read changes: the UI's own writes say so at once,
//! others' show in the catalog's `rule_inputs` counter, polled. Writes
//! rules never read, such as the thumbnails made from Lightroom's previews
//! or a scan marking unchanged files seen, leave it (#518). It also lists
//! the photos of the smart source the grid shows, so the grid follows its
//! rules, and counts the editor's rules as they change (debounced), so
//! typing never waits for a query.
//!
//! The editor (`ui/smart.slint`) shows one row per rule, with groups one
//! level deep. What is typed stays text here ([`DraftRule`]) until it is
//! counted or saved, when it becomes a rule: keyword paths and
//! collection names are looked up then. Folder choices keep their volume
//! and relative path even while that volume is offline.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use catalog_sqlite::{
    AVAILABILITY_VALUES, CollectionId, CollectionKind, CollectionRule, CollectionRules, DateUnit,
    FLAG_VALUES, LABEL_VALUES, Library, PhotoId, RuleEntry, RuleField, RuleMatch, RuleOp, VolumeId,
};
use serde_json::{Value, json};
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};

use super::collections::{CollectionOp, Source};
use super::{LibraryController, group_digits, thumbnails};
use crate::{DropdownItem, SmartRuleRow, SmartState};

/// How long the editor waits after a change before counting.
const PREVIEW_DELAY: Duration = Duration::from_millis(150);
/// Recounts are at least this far apart.
const RECOUNT_GAP: Duration = Duration::from_millis(500);
/// How often the counter looks for others' commits.
const POLL: Duration = Duration::from_millis(250);

enum Request {
    /// The catalog changed: count again (within the gap).
    Recount { seq: u64 },
    /// List the photos of this collection now and after each recount.
    Watch {
        seq: u64,
        collection: Option<CollectionId>,
    },
    /// Count the editor's rules after `delay`; a later one replaces it.
    Preview {
        seq: u64,
        serial: u64,
        rules: CollectionRules,
        editing: Option<CollectionId>,
        delay: Duration,
    },
}

/// What the counter found.
#[derive(Default)]
struct Answer {
    /// Every request up to this one is done.
    seq: u64,
    counts: Option<HashMap<CollectionId, u64>>,
    members: Option<(CollectionId, HashSet<PhotoId>)>,
    preview: Option<Preview>,
}

struct Preview {
    serial: u64,
    count: Result<u64, String>,
    took: Duration,
}

/// The counting thread, and the requests it has not answered yet.
pub(super) struct Counter {
    requests: Option<Sender<Request>>,
    answers: Receiver<Answer>,
    sent: u64,
    answered: u64,
    thread: Option<JoinHandle<()>>,
}

impl Counter {
    fn start(catalog: PathBuf, notify: thumbnails::Notify) -> Self {
        let (requests, inbox) = mpsc::channel();
        let (outbox, answers) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("smart-counts".into())
            .spawn(move || {
                // Below the photo on screen and Develop: a count of a large
                // catalog reads much of it.
                crate::export::lower_priority();
                count_loop(&catalog, &inbox, &outbox, &notify);
            })
            .map_err(|error| eprintln!("library: could not start the smart counter: {error}"))
            .ok();
        Self {
            requests: Some(requests),
            answers,
            sent: 0,
            answered: 0,
            thread,
        }
    }

    fn send(&mut self, request: impl FnOnce(u64) -> Request) {
        let Some(requests) = &self.requests else {
            return;
        };
        self.sent += 1;
        if requests.send(request(self.sent)).is_err() {
            // The thread is gone: nothing will answer.
            self.answered = self.sent;
        }
    }

    fn is_idle(&self) -> bool {
        self.answered >= self.sent || self.thread.is_none()
    }
}

impl Drop for Counter {
    fn drop(&mut self) {
        // Closing the channel ends the loop.
        self.requests = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn count_loop(
    path: &Path,
    inbox: &Receiver<Request>,
    outbox: &Sender<Answer>,
    notify: &thumbnails::Notify,
) {
    let library = Library::open(path)
        .map_err(|error| eprintln!("library: the smart counter cannot open the archive: {error}"))
        .ok();
    let version = |library: &Option<Library>| {
        library
            .as_ref()
            .and_then(|library| library.rule_input_changes().ok())
    };
    let mut seen_version = version(&library);
    let mut seen_seq = 0;
    let mut recount = true;
    let mut last_recount: Option<Instant> = None;
    let mut watch: Option<CollectionId> = None;
    let mut watch_fresh = false;
    let mut watched: Option<HashSet<PhotoId>> = None;
    let mut preview: Option<(u64, CollectionRules, Option<CollectionId>, Instant)> = None;
    loop {
        let now = Instant::now();
        let mut wait = POLL;
        if recount {
            let due = last_recount.map_or(now, |last| last + RECOUNT_GAP);
            wait = wait.min(due.saturating_duration_since(now));
        }
        if let Some((.., due)) = &preview {
            wait = wait.min(due.saturating_duration_since(now));
        }
        let mut take = |request: Request| match request {
            Request::Recount { seq } => {
                seen_seq = seq;
                recount = true;
            }
            Request::Watch { seq, collection } => {
                seen_seq = seq;
                if watch != collection {
                    watch = collection;
                    watched = None;
                }
                watch_fresh = watch.is_some();
            }
            Request::Preview {
                seq,
                serial,
                rules,
                editing,
                delay,
            } => {
                seen_seq = seq;
                preview = Some((serial, rules, editing, Instant::now() + delay));
            }
        };
        match inbox.recv_timeout(wait) {
            Ok(request) => take(request),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        while let Ok(request) = inbox.try_recv() {
            take(request);
        }
        let Some(library) = &library else {
            // Nothing can be counted: say so, and answer everything.
            let answer = Answer {
                seq: seen_seq,
                preview: preview.take().map(|(serial, ..)| Preview {
                    serial,
                    count: Err("the archive could not be opened".into()),
                    took: Duration::ZERO,
                }),
                ..Answer::default()
            };
            recount = false;
            if outbox.send(answer).is_err() {
                return;
            }
            notify();
            continue;
        };
        let current = library.rule_input_changes().ok();
        if current != seen_version {
            seen_version = current;
            recount = true;
        }
        let now = Instant::now();
        let mut answer = Answer::default();
        let mut said = false;
        if let Some((serial, rules, editing, due)) = &preview
            && *due <= now
        {
            let started = Instant::now();
            let count = library
                .check_rules(rules, *editing)
                .and_then(|rules| library.count_rules(&rules))
                .map_err(|error| error.to_string());
            answer.preview = Some(Preview {
                serial: *serial,
                count,
                took: started.elapsed(),
            });
            preview = None;
            said = true;
        }
        if recount && last_recount.is_none_or(|last| now >= last + RECOUNT_GAP) {
            recount = false;
            last_recount = Some(now);
            let started = Instant::now();
            match library.smart_counts() {
                Ok(counts) => answer.counts = Some(counts),
                Err(error) => eprintln!("library: could not count the smart collections: {error}"),
            }
            let took = started.elapsed();
            if took > Duration::from_millis(100) {
                eprintln!(
                    "library: counted the smart collections in {} ms",
                    took.as_millis()
                );
            }
            watch_fresh |= watch.is_some();
            said = true;
        }
        if watch_fresh && let Some(collection) = watch {
            watch_fresh = false;
            match library.collection_photo_ids(collection) {
                Ok(members) if watched.as_ref() != Some(&members) => {
                    watched = Some(members.clone());
                    answer.members = Some((collection, members));
                    said = true;
                }
                Ok(_) => {}
                Err(error) => eprintln!("library: could not list the smart source: {error}"),
            }
        }
        let idle = !recount && preview.is_none();
        if idle {
            answer.seq = seen_seq;
            said = true;
        }
        if said {
            if outbox.send(answer).is_err() {
                return;
            }
            notify();
        }
    }
}

/// One rule as the editor holds it: values as shown or typed.
#[derive(Clone, Debug, PartialEq)]
struct DraftRule {
    field: RuleField,
    op: RuleOp,
    value: String,
    value2: String,
    unit: DateUnit,
}

impl Default for DraftRule {
    fn default() -> Self {
        Self {
            field: RuleField::Rating,
            op: RuleOp::Gte,
            value: "1".into(),
            value2: String::new(),
            unit: DateUnit::Months,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
enum DraftEntry {
    Rule(DraftRule),
    Group {
        matching: RuleMatch,
        rules: Vec<DraftRule>,
    },
}

/// Where an editor row's rule lives: a top-level entry, and in a group
/// the rule's place in it (none for the group's own row).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct RowAt {
    entry: usize,
    inner: Option<usize>,
}

/// New Smart Collection… or Edit Rules….
struct Editor {
    /// The smart collection being edited; none for a new one.
    editing: Option<CollectionId>,
    parent: Option<CollectionId>,
    matching: RuleMatch,
    entries: Vec<DraftEntry>,
    /// Rows whose values could not be read, after a save was refused.
    invalid: HashSet<usize>,
    /// The latest count asked for: older answers are ignored.
    serial: u64,
    count: String,
    error: String,
    /// When the latest count was asked for, and how long counts take.
    asked: Option<Instant>,
    last_took: Option<Duration>,
}

impl Editor {
    fn rows(&self) -> Vec<RowAt> {
        let mut rows = Vec::new();
        for (entry, item) in self.entries.iter().enumerate() {
            match item {
                DraftEntry::Rule(_) => rows.push(RowAt { entry, inner: None }),
                DraftEntry::Group { rules, .. } => {
                    rows.push(RowAt { entry, inner: None });
                    rows.extend((0..rules.len()).map(|inner| RowAt {
                        entry,
                        inner: Some(inner),
                    }));
                }
            }
        }
        rows
    }

    fn rule_mut(&mut self, index: usize) -> Option<&mut DraftRule> {
        let at = *self.rows().get(index)?;
        match (&mut self.entries[at.entry], at.inner) {
            (DraftEntry::Rule(rule), None) => Some(rule),
            (DraftEntry::Group { rules, .. }, Some(inner)) => rules.get_mut(inner),
            _ => None,
        }
    }
}

/// The Library's smart collection state: the counter, what it watches,
/// and the editor.
#[derive(Default)]
pub(super) struct Smart {
    counter: Option<Counter>,
    /// The catalog's `rule_inputs` counter when the UI last asked to
    /// recount.
    seen_changes: Option<i64>,
    /// The recounts of every smart collection the counter answered.
    recounts: u64,
    watching: Option<CollectionId>,
    editor: Option<Editor>,
    serial: u64,
}

impl Smart {
    pub(super) fn is_idle(&self) -> bool {
        self.counter.as_ref().is_none_or(Counter::is_idle)
    }
}

/// A value's choices in the editor: (id, label).
fn choices(field: RuleField, op: RuleOp, controller: &LibraryController) -> Vec<(String, String)> {
    let fixed = |values: &[(&str, &str)]| {
        values
            .iter()
            .map(|(id, label)| ((*id).to_owned(), (*label).to_owned()))
            .collect()
    };
    match field {
        RuleField::Flag => fixed(&[
            (FLAG_VALUES[0], "Picked"),
            (FLAG_VALUES[1], "Unflagged"),
            (FLAG_VALUES[2], "Rejected"),
        ]),
        RuleField::Rating => (0..=5)
            .map(|stars| {
                let label = if stars == 0 {
                    "No stars".to_owned()
                } else {
                    "★".repeat(stars)
                };
                (stars.to_string(), label)
            })
            .collect(),
        RuleField::Label if op != RuleOp::AnyOf => LABEL_VALUES
            .iter()
            .map(|label| ((*label).to_owned(), label_name(label)))
            .collect(),
        RuleField::Availability => fixed(&[
            (AVAILABILITY_VALUES[0], "Online"),
            (AVAILABILITY_VALUES[1], "Offline"),
            (AVAILABILITY_VALUES[2], "Missing"),
        ]),
        RuleField::Reviewed => fixed(&[("true", "Yes"), ("false", "No")]),
        RuleField::Develop => fixed(&[("true", "Edited"), ("false", "Not edited")]),
        RuleField::HasVersions => fixed(&[("true", "Yes"), ("false", "No")]),
        RuleField::HasLocation => fixed(&[("true", "Yes"), ("false", "No")]),
        RuleField::Folder => controller.smart_folder_choices(),
        RuleField::Volume => controller
            .folders
            .tree
            .volumes
            .iter()
            .map(|node| {
                (
                    node.volume.id.value().to_string(),
                    node.volume.display_name(),
                )
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn label_name(label: &str) -> String {
    if label == "none" {
        return "No label".to_owned();
    }
    let mut chars = label.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

/// What the value field shows when empty.
fn placeholder(field: RuleField, op: RuleOp) -> &'static str {
    match (field, op) {
        (RuleField::CaptureDate, RuleOp::InLast | RuleOp::NotInLast) => "12",
        (RuleField::CaptureDate, _) => "YYYY-MM-DD",
        (RuleField::Keyword, RuleOp::Has | RuleOp::HasNot) => "Places > Rome",
        (RuleField::Keyword, _) => "a word",
        (RuleField::Label, _) => "red, blue",
        (RuleField::Collection, _) => "a collection's name",
        (RuleField::Format, _) => "raw, jpg, heic, tif…",
        (RuleField::Iso, _) => "800",
        (RuleField::FocalLength, _) => "35",
        (RuleField::Aperture, _) => "2.8",
        (RuleField::Shutter, _) => "1/250",
        (RuleField::Lightroom, _) => "a .lrcat path",
        (RuleField::VersionName, _) => "Black & White",
        (RuleField::Creator, _) => "a name",
        (RuleField::Copyright, _) => "a name or ©",
        (RuleField::City, _) => "Copenhagen",
        (RuleField::Country, _) => "Denmark",
        _ => "",
    }
}

/// A number typed: a decimal comma reads as a point, and a shutter speed
/// may be a fraction ("1/250").
fn parse_number(text: &str) -> Option<f64> {
    let text = text.trim().replace(',', ".");
    let text = text.trim_end_matches(['s', '"']).trim();
    let value = match text.split_once('/') {
        Some((top, bottom)) => {
            top.trim().parse::<f64>().ok()? / bottom.trim().parse::<f64>().ok()?
        }
        None => text.parse().ok()?,
    };
    (value.is_finite() && value >= 0.0).then_some(value)
}

/// A number as the editor shows it: a short shutter speed as a fraction.
fn number_text(field: RuleField, value: f64) -> String {
    if field == RuleField::Shutter && value > 0.0 && value < 1.0 {
        let denominator = (1.0 / value).round();
        if (1.0 / denominator - value).abs() < value * 0.01 {
            return format!("1/{denominator}");
        }
    }
    let text = format!("{value}");
    text.trim_end_matches(".0").to_owned()
}

impl LibraryController {
    /// After the collections were read: starts the counter once there is a
    /// smart collection, and has it count them again.
    pub(super) fn smart_collections_loaded(&mut self) {
        let any = self
            .sidebar_collections()
            .iter()
            .any(|collection| collection.kind == CollectionKind::Smart);
        if !any && self.smart.counter.is_none() {
            return;
        }
        self.smart_counter();
        self.request_recount();
    }

    /// The counter, started on first use.
    fn smart_counter(&mut self) -> Option<&mut Counter> {
        if self.smart.counter.is_none()
            && let (Ok(_), Some(path)) = (&self.catalog, &self.catalog_path)
        {
            self.smart.counter = Some(Counter::start(path.clone(), Arc::clone(&self.notify)));
            if let Ok(catalog) = &self.catalog {
                self.smart.seen_changes = catalog.rule_input_changes().ok();
            }
        }
        self.smart.counter.as_mut()
    }

    fn request_recount(&mut self) {
        if let Some(counter) = self.smart_counter() {
            counter.send(|seq| Request::Recount { seq });
        }
    }

    /// From `update_ui`: a write on the UI's connection may change what
    /// rules match, and the grid's smart source is watched.
    pub(super) fn smart_poll(&mut self) {
        if self.smart.counter.is_none() {
            return;
        }
        if let Ok(catalog) = &self.catalog {
            let changes = catalog.rule_input_changes().ok();
            if changes != self.smart.seen_changes {
                self.smart.seen_changes = changes;
                self.request_recount();
            }
        }
        let watch = match self.source {
            Some(Source::Collection(id)) if self.sidebar_smart(id) => Some(id),
            _ => None,
        };
        if watch != self.smart.watching {
            self.smart.watching = watch;
            if let Some(counter) = self.smart.counter.as_mut() {
                counter.send(|seq| Request::Watch {
                    seq,
                    collection: watch,
                });
            }
        }
    }

    /// From `drain`: the counter's answers. Returns whether the UI needs
    /// updating.
    pub(super) fn drain_smart(&mut self) -> bool {
        let Some(counter) = self.smart.counter.as_mut() else {
            return false;
        };
        let mut answers = Vec::new();
        while let Ok(answer) = counter.answers.try_recv() {
            counter.answered = counter.answered.max(answer.seq);
            answers.push(answer);
        }
        let mut changed = false;
        for answer in answers {
            if let Some(counts) = answer.counts {
                self.smart.recounts += 1;
                changed |= self.set_smart_counts(counts);
            }
            if let Some((collection, members)) = answer.members
                && self.source == Some(Source::Collection(collection))
            {
                let shown: HashSet<&PhotoId> = self.rows.iter().map(|photo| &photo.id).collect();
                if shown.len() != members.len() || !members.iter().all(|id| shown.contains(id)) {
                    self.reload_source();
                    changed = true;
                }
            }
            if let Some(preview) = answer.preview {
                changed |= self.preview_counted(preview);
            }
        }
        changed
    }

    fn preview_counted(&mut self, preview: Preview) -> bool {
        let Some(editor) = self.smart.editor.as_mut() else {
            return false;
        };
        if preview.serial != editor.serial {
            return false;
        }
        editor.last_took = Some(preview.took);
        if let Some(asked) = editor.asked.take() {
            eprintln!(
                "library: smart editor counted in {} ms ({} ms after the change)",
                preview.took.as_millis(),
                asked.elapsed().as_millis()
            );
        }
        match preview.count {
            Ok(count) => {
                editor.count = format!(
                    "{} {} match",
                    group_digits(usize::try_from(count).unwrap_or(usize::MAX)),
                    if count == 1 { "photo" } else { "photos" }
                );
                editor.error.clear();
            }
            Err(error) => {
                editor.count = String::new();
                editor.error = super::collections::capitalized(&error);
            }
        }
        self.publish_smart_status();
        true
    }

    /// How many times every smart collection was counted again.
    pub fn smart_recounts(&self) -> u64 {
        self.smart.recounts
    }

    /// Whether the counter has answered everything asked of it.
    pub fn smart_counts_settled(&self) -> bool {
        self.smart.is_idle()
    }

    /// Rules as the control channel gives them: as stored, except that a
    /// folder rule's value may also be the folder's absolute path.
    pub fn rules_from_value(&self, value: &Value) -> Result<CollectionRules, String> {
        fn resolve(controller: &LibraryController, value: &mut Value) -> Result<(), String> {
            let Some(rules) = value.get_mut("rules").and_then(Value::as_array_mut) else {
                return Ok(());
            };
            for rule in rules {
                if rule.get("rules").is_some() {
                    resolve(controller, rule)?;
                } else if rule.get("field").and_then(Value::as_str) == Some("folder")
                    && let Some(path) = rule.get("value").and_then(Value::as_str)
                {
                    let (volume, relative) = controller
                        .rule_folder(path)
                        .ok_or_else(|| format!("{path} is not a folder in the archive"))?;
                    rule["value"] = json!({ "volume": volume.value(), "path": relative });
                }
            }
            Ok(())
        }
        let mut value = value.clone();
        resolve(self, &mut value)?;
        CollectionRules::from_value(&value)
    }

    /// The volume and path of the folder a rule names by `path`: as typed
    /// when the catalog knows it so, else with `..` and links resolved.
    fn rule_folder(&self, path: &str) -> Option<(VolumeId, String)> {
        let path = Path::new(path);
        let known = self.folders.tree.node_at(path).is_some()
            || self
                .catalog
                .as_ref()
                .ok()
                .and_then(|catalog| catalog.folder_at(path).ok().flatten())
                .is_some();
        if !known
            && let Ok(canonical) = std::fs::canonicalize(path)
            && canonical != path
        {
            return self.place_of(&canonical);
        }
        self.place_of(path)
    }

    // The editor.

    fn smart_folder_choices(&self) -> Vec<(String, String)> {
        let tree = &self.folders.tree;
        let mut choices = Vec::new();
        for volume in &tree.volumes {
            let mut nodes: Vec<_> = tree
                .nodes
                .iter()
                .filter(|node| node.volume == volume.volume.id)
                .collect();
            nodes.sort_by(|a, b| catalog_sqlite::compare_names(&a.relative, &b.relative));
            for node in nodes {
                let value = json!({ "volume": node.volume.value(), "path": node.relative });
                choices.push((
                    value.to_string(),
                    format!(
                        "{} › {}",
                        volume.volume.display_name(),
                        if node.relative.is_empty() {
                            "/"
                        } else {
                            &node.relative
                        }
                    ),
                ));
            }
        }
        choices
    }

    /// New Smart Collection… inside `parent`, starting from `rules` (or one
    /// rule, rated at least ★).
    pub fn open_smart_editor(
        &mut self,
        parent: Option<CollectionId>,
        rules: Option<CollectionRules>,
    ) -> Result<(), String> {
        self.catalog_ready()?;
        let rules = rules.unwrap_or_else(|| CollectionRules {
            matching: RuleMatch::All,
            entries: Vec::new(),
        });
        let mut editor = self.editor_for(None, parent, &rules);
        if editor.entries.is_empty() {
            editor.entries.push(DraftEntry::Rule(DraftRule::default()));
        }
        self.show_smart_editor(editor, String::from("New Smart Collection"));
        Ok(())
    }

    /// Edit Rules… of smart collection `id`.
    pub fn open_rules_editor(&mut self, id: CollectionId) -> Result<(), String> {
        let rules = self.smart_rules_of(id)?;
        let parent = self.collection(id).and_then(|collection| collection.parent);
        let editor = self.editor_for(Some(id), parent, &rules);
        let name = self.name_of(id);
        self.show_smart_editor(editor, format!("Edit Rules of {name}"));
        Ok(())
    }

    fn catalog_ready(&self) -> Result<&Library, String> {
        self.catalog
            .as_ref()
            .map_err(|error| format!("collections are unavailable: {error}"))
    }

    fn smart_rules_of(&self, id: CollectionId) -> Result<CollectionRules, String> {
        match self.collection(id) {
            Some(collection) if collection.kind == CollectionKind::Smart => {}
            Some(collection) => {
                return Err(format!("\"{}\" is not a smart collection", collection.name));
            }
            None => return Err(format!("there is no collection {}", id.value())),
        }
        self.catalog_ready()?
            .smart_rules(id)
            .map_err(|error| error.to_string())
    }

    fn editor_for(
        &self,
        editing: Option<CollectionId>,
        parent: Option<CollectionId>,
        rules: &CollectionRules,
    ) -> Editor {
        let entries = rules
            .entries
            .iter()
            .map(|entry| match entry {
                RuleEntry::Rule(rule) => DraftEntry::Rule(self.draft_of(rule)),
                RuleEntry::Group { matching, rules } => DraftEntry::Group {
                    matching: *matching,
                    rules: rules.iter().map(|rule| self.draft_of(rule)).collect(),
                },
            })
            .collect();
        Editor {
            editing,
            parent,
            matching: rules.matching,
            entries,
            invalid: HashSet::new(),
            serial: 0,
            count: "Counting…".into(),
            error: String::new(),
            asked: None,
            last_took: None,
        }
    }

    fn show_smart_editor(&mut self, editor: Editor, title: String) {
        let naming = editor.editing.is_none();
        let parent = editor.parent;
        self.smart.editor = Some(editor);
        if let Some(app) = self.app.upgrade() {
            let state = app.global::<SmartState>();
            state.set_title(title.into());
            state.set_naming(naming);
            state.set_confirm_label(if naming { "Create" } else { "Save" }.into());
            state.set_name(SharedString::new());
            let items = self.parent_dropdown();
            let id = parent.map_or(0, CollectionId::value).to_string();
            let label = items
                .iter()
                .find(|item| item.id.as_str() == id)
                .map_or_else(|| "Top Level".into(), |item| item.label.clone());
            state.set_parent_label(label);
            state.set_parent_items(ModelRc::new(VecModel::from(items)));
            let fields: Vec<DropdownItem> = RuleField::ALL
                .iter()
                .map(|field| item(field.as_str(), field.label()))
                .collect();
            state.set_field_items(ModelRc::new(VecModel::from(fields)));
            state.set_match_items(ModelRc::new(VecModel::from(vec![
                item("all", "all"),
                item("any", "any"),
            ])));
            let units: Vec<DropdownItem> = DateUnit::ALL
                .iter()
                .map(|unit| item(unit.as_str(), unit.label()))
                .collect();
            state.set_unit_items(ModelRc::new(VecModel::from(units)));
            state.set_open(true);
        }
        self.publish_smart_rows();
        self.preview_smart(Duration::ZERO);
    }

    /// "Top Level" and every set, for Inside.
    fn parent_dropdown(&self) -> Vec<DropdownItem> {
        let mut items = vec![item("0", "Top Level")];
        items.extend(
            self.set_choices()
                .into_iter()
                .map(|(id, label)| item(&id.value().to_string(), &label)),
        );
        items
    }

    pub fn smart_editor_open(&self) -> bool {
        self.smart.editor.is_some()
    }

    pub fn close_smart_editor(&mut self) {
        self.smart.editor = None;
        if let Some(app) = self.app.upgrade() {
            let state = app.global::<SmartState>();
            state.set_open(false);
            state.set_rows(ModelRc::default());
            state.set_error(SharedString::new());
        }
    }

    /// The editor's rule rows, rebuilt (a structural change: typed text
    /// is kept in the drafts).
    fn publish_smart_rows(&mut self) {
        let Some(editor) = &self.smart.editor else {
            return;
        };
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let mut rows = Vec::new();
        for (index, at) in editor.rows().into_iter().enumerate() {
            let entry = &editor.entries[at.entry];
            let row = match (entry, at.inner) {
                (DraftEntry::Group { matching, .. }, None) => SmartRuleRow {
                    kind: "group".into(),
                    depth: 0,
                    match_label: matching.as_str().into(),
                    ..SmartRuleRow::default()
                },
                (DraftEntry::Rule(rule), None) => {
                    self.rule_row(rule, 0, editor.invalid.contains(&index))
                }
                (DraftEntry::Group { rules, .. }, Some(inner)) => {
                    self.rule_row(&rules[inner], 1, editor.invalid.contains(&index))
                }
                (DraftEntry::Rule(_), Some(_)) => continue,
            };
            rows.push(row);
        }
        let state = app.global::<SmartState>();
        state.set_match_label(editor.matching.as_str().into());
        state.set_rows(ModelRc::new(VecModel::from(rows)));
        self.publish_smart_status();
    }

    fn rule_row(&self, rule: &DraftRule, depth: i32, invalid: bool) -> SmartRuleRow {
        let ops: Vec<DropdownItem> = rule
            .field
            .ops()
            .iter()
            .map(|op| item(op.as_str(), op.label_for(rule.field)))
            .collect();
        let values = choices(rule.field, rule.op, self);
        let choice = rule.field == RuleField::Folder || !values.is_empty();
        let value_label = values
            .iter()
            .find(|(id, _)| *id == rule.value)
            .map(|(_, label)| label.clone())
            .unwrap_or_else(|| {
                if rule.field == RuleField::Folder {
                    if rule.value.is_empty() {
                        "No folders in the archive".to_owned()
                    } else {
                        let value = serde_json::from_str::<Value>(&rule.value).ok();
                        let path = value
                            .as_ref()
                            .and_then(|value| value.get("path"))
                            .and_then(Value::as_str)
                            .unwrap_or(&rule.value);
                        format!("Unavailable folder: {path}")
                    }
                } else {
                    String::new()
                }
            });
        let timed = matches!(rule.op, RuleOp::InLast | RuleOp::NotInLast);
        SmartRuleRow {
            kind: "rule".into(),
            depth,
            field: rule.field.as_str().into(),
            field_label: rule.field.label().into(),
            op: rule.op.as_str().into(),
            op_label: rule.op.label_for(rule.field).into(),
            op_items: ModelRc::new(VecModel::from(ops)),
            values: rule.op.values() as i32,
            choice,
            value: rule.value.as_str().into(),
            value_label: value_label.into(),
            value_items: ModelRc::new(VecModel::from(
                values
                    .iter()
                    .map(|(id, label)| item(id, label))
                    .collect::<Vec<_>>(),
            )),
            value2: rule.value2.as_str().into(),
            placeholder: placeholder(rule.field, rule.op).into(),
            unit: if timed { rule.unit.as_str() } else { "" }.into(),
            unit_label: if timed { rule.unit.label() } else { "" }.into(),
            match_label: SharedString::new(),
            invalid,
        }
    }

    fn publish_smart_status(&self) {
        let (Some(editor), Some(app)) = (&self.smart.editor, self.app.upgrade()) else {
            return;
        };
        let state = app.global::<SmartState>();
        state.set_count(editor.count.as_str().into());
        state.set_error(editor.error.as_str().into());
    }

    /// Asks for the editor's count after `delay`; rules not filled in yet
    /// are left out.
    fn preview_smart(&mut self, delay: Duration) {
        let Some(editor) = &self.smart.editor else {
            return;
        };
        let editing = editor.editing;
        let rules = match self.editor_rules(true) {
            Ok(rules) => rules,
            Err((_, error)) => {
                if let Some(editor) = self.smart.editor.as_mut() {
                    editor.serial += 1;
                    editor.count = String::new();
                    editor.error = error;
                }
                self.publish_smart_status();
                return;
            }
        };
        self.smart.serial += 1;
        let serial = self.smart.serial;
        if let Some(editor) = self.smart.editor.as_mut() {
            editor.serial = serial;
            editor.asked = Some(Instant::now());
        }
        if let Some(counter) = self.smart_counter() {
            counter.send(|seq| Request::Preview {
                seq,
                serial,
                rules,
                editing,
                delay,
            });
        }
    }

    /// The editor's rules; `lenient` leaves out rules with a value still
    /// to type. An error names its row.
    fn editor_rules(&self, lenient: bool) -> Result<CollectionRules, (usize, String)> {
        let Some(editor) = &self.smart.editor else {
            return Ok(CollectionRules::default());
        };
        let mut entries = Vec::new();
        let mut row = 0;
        let rule = |draft: &DraftRule, row: usize| -> Result<Option<CollectionRule>, _> {
            match self.rule_of(draft) {
                Ok(rule) => Ok(Some(rule)),
                Err(None) if lenient => Ok(None),
                Err(None) => Err((row, "type a value for each rule".to_owned())),
                Err(Some(error)) => Err((row, error)),
            }
        };
        for entry in &editor.entries {
            match entry {
                DraftEntry::Rule(draft) => {
                    if let Some(rule) = rule(draft, row)? {
                        entries.push(RuleEntry::Rule(rule));
                    }
                    row += 1;
                }
                DraftEntry::Group { matching, rules } => {
                    row += 1;
                    let mut kept = Vec::new();
                    for draft in rules {
                        if let Some(rule) = rule(draft, row)? {
                            kept.push(rule);
                        }
                        row += 1;
                    }
                    if !kept.is_empty() {
                        entries.push(RuleEntry::Group {
                            matching: *matching,
                            rules: kept,
                        });
                    }
                }
            }
        }
        Ok(CollectionRules {
            matching: editor.matching,
            entries,
        })
    }

    /// A draft as a rule; `Err(None)` when a value is still to type.
    fn rule_of(&self, draft: &DraftRule) -> Result<CollectionRule, Option<String>> {
        let field = draft.field;
        let op = draft.op;
        let text = draft.value.trim();
        if op.values() > 0 && text.is_empty() {
            return Err(None);
        }
        let mut rule = CollectionRule::new(field, op, Value::Null);
        if matches!(op, RuleOp::InLast | RuleOp::NotInLast) {
            rule.unit = Some(draft.unit);
        }
        let number = |text: &str| {
            parse_number(text)
                .map(Value::from)
                .ok_or_else(|| Some(format!("{text} is not a number")))
        };
        if op.values() > 0 {
            rule.value = match field {
                RuleField::Rating => text
                    .parse::<i64>()
                    .map(Value::from)
                    .map_err(|_| Some(format!("{text} is not a rating")))?,
                RuleField::Reviewed
                | RuleField::Develop
                | RuleField::HasVersions
                | RuleField::HasLocation => Value::Bool(text == "true"),
                RuleField::Volume => text
                    .parse::<i64>()
                    .map(Value::from)
                    .map_err(|_| Some(format!("{text} is not a volume")))?,
                RuleField::Label if op == RuleOp::AnyOf => {
                    let labels: Vec<Value> = text
                        .split(',')
                        .map(|label| label.trim().to_lowercase())
                        .filter(|label| !label.is_empty())
                        .map(|label| {
                            if label == "no label" {
                                "none".to_owned()
                            } else {
                                label
                            }
                        })
                        .map(Value::from)
                        .collect();
                    Value::Array(labels)
                }
                RuleField::Collection => {
                    Value::from(self.collection_named(text).map_err(Some)?.value())
                }
                RuleField::Folder => {
                    if let Ok(value @ Value::Object(_)) = serde_json::from_str::<Value>(text) {
                        value
                    } else {
                        let (volume, relative) = self.rule_folder(text).ok_or_else(|| {
                            Some(format!("{text} is not a folder in the archive"))
                        })?;
                        json!({ "volume": volume.value(), "path": relative })
                    }
                }
                RuleField::CaptureDate if matches!(op, RuleOp::InLast | RuleOp::NotInLast) => text
                    .parse::<i64>()
                    .map(Value::from)
                    .map_err(|_| Some(format!("{text} is not a whole number")))?,
                RuleField::Iso
                | RuleField::FocalLength
                | RuleField::Aperture
                | RuleField::Shutter => number(text)?,
                _ => Value::from(text),
            };
        }
        if op.values() > 1 {
            let text = draft.value2.trim();
            if text.is_empty() {
                return Err(None);
            }
            rule.value2 = match field {
                RuleField::CaptureDate => Value::from(text),
                _ => number(text)?,
            };
        }
        // The shapes, as the catalog checks them.
        CollectionRules::from_value(&CollectionRules::one(rule.clone()).to_value())
            .map_err(|error| Some(rule_error(&error)))?;
        Ok(rule)
    }

    /// A draft of a stored rule: ids shown as names and paths.
    fn draft_of(&self, rule: &CollectionRule) -> DraftRule {
        let text = |value: &Value| match value {
            Value::String(text) => text.clone(),
            Value::Null => String::new(),
            Value::Number(number) => match (rule.field, number.as_f64()) {
                (
                    RuleField::Iso
                    | RuleField::FocalLength
                    | RuleField::Aperture
                    | RuleField::Shutter,
                    Some(value),
                ) => number_text(rule.field, value),
                _ => number.to_string(),
            },
            other => other.to_string(),
        };
        let value = match rule.field {
            RuleField::Keyword if rule.value.is_i64() => {
                let id = catalog_sqlite::KeywordId::from_catalog(rule.value.as_i64().unwrap_or(0));
                if self.keywords.tree.contains(id) {
                    self.keywords.tree.typed_path(id)
                } else {
                    text(&rule.value)
                }
            }
            RuleField::Collection => {
                let id = CollectionId::from_catalog(rule.value.as_i64().unwrap_or(0));
                if self.collection(id).is_some() {
                    self.collection_path_name(id)
                } else {
                    String::new()
                }
            }
            RuleField::Folder => rule.value.to_string(),
            RuleField::Label if rule.op == RuleOp::AnyOf => match &rule.value {
                Value::Array(labels) => labels
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(", "),
                other => text(other),
            },
            _ => text(&rule.value),
        };
        DraftRule {
            field: rule.field,
            op: rule.op,
            value,
            value2: text(&rule.value2),
            unit: rule.unit.unwrap_or(DateUnit::Months),
        }
    }

    /// A collection or set by name, or by its sets and name
    /// ("Trips ▸ Rome", or with `>`).
    fn collection_named(&self, text: &str) -> Result<CollectionId, String> {
        let wanted = catalog_sqlite::name_key(&text.replace(" > ", " ▸ "));
        let mut found: Vec<CollectionId> = self
            .sidebar_collections()
            .iter()
            .filter(|collection| collection.kind != CollectionKind::Quick)
            .filter(|collection| {
                catalog_sqlite::name_key(&collection.name) == wanted
                    || catalog_sqlite::name_key(&self.collection_path_name(collection.id)) == wanted
            })
            .map(|collection| collection.id)
            .collect();
        if let Some(quick) = self.quick_collection()
            && catalog_sqlite::name_key("Quick Collection") == wanted
        {
            found.push(quick);
        }
        match found.as_slice() {
            [] => Err(format!("there is no collection named {text}")),
            [id] => Ok(*id),
            several => Err(format!(
                "{} collections are named {text}; type its sets too, for example {}",
                several.len(),
                self.collection_path_name(several[0])
            )),
        }
    }

    // The editor's callbacks.

    fn edit_smart(&mut self, change: impl FnOnce(&mut Editor), rebuild: bool) {
        let Some(editor) = self.smart.editor.as_mut() else {
            return;
        };
        change(editor);
        editor.invalid.clear();
        if rebuild {
            self.publish_smart_rows();
        }
        self.preview_smart(PREVIEW_DELAY);
    }

    pub fn smart_set_match(&mut self, matching: &str) {
        let Some(matching) = RuleMatch::parse(matching) else {
            return;
        };
        self.edit_smart(|editor| editor.matching = matching, true);
    }

    pub fn smart_set_parent(&mut self, id: &str) {
        let parent = id
            .parse::<i64>()
            .ok()
            .filter(|id| *id > 0)
            .map(CollectionId::from_catalog);
        if let Some(editor) = self.smart.editor.as_mut() {
            editor.parent = parent;
        }
        if let Some(app) = self.app.upgrade() {
            let state = app.global::<SmartState>();
            let label = state
                .get_parent_items()
                .iter()
                .find(|item| item.id.as_str() == id)
                .map_or_else(|| "Top Level".into(), |item| item.label);
            state.set_parent_label(label);
        }
    }

    pub fn smart_set_group_match(&mut self, index: usize, matching: &str) {
        let Some(matching) = RuleMatch::parse(matching) else {
            return;
        };
        self.edit_smart(
            |editor| {
                if let Some(at) = editor.rows().get(index).copied()
                    && let DraftEntry::Group { matching: own, .. } = &mut editor.entries[at.entry]
                {
                    *own = matching;
                }
            },
            true,
        );
    }

    pub fn smart_set_field(&mut self, index: usize, field: &str) {
        let Some(field) = RuleField::parse(field) else {
            return;
        };
        let value = default_value(field, field.ops()[0], self);
        self.edit_smart(
            |editor| {
                if let Some(rule) = editor.rule_mut(index)
                    && rule.field != field
                {
                    *rule = DraftRule {
                        field,
                        op: field.ops()[0],
                        value,
                        value2: String::new(),
                        unit: DateUnit::Months,
                    };
                }
            },
            true,
        );
    }

    pub fn smart_set_op(&mut self, index: usize, op: &str) {
        let Some(op) = RuleOp::parse(op) else {
            return;
        };
        let Some((field, old)) = self
            .smart
            .editor
            .as_mut()
            .and_then(|editor| editor.rule_mut(index))
            .map(|rule| (rule.field, rule.op))
        else {
            return;
        };
        if !field.ops().contains(&op) {
            return;
        }
        let fresh = default_value(field, op, self);
        let kind = |op: RuleOp| (choices(field, op, self).is_empty(), value_shape(field, op));
        let same_kind = kind(old) == kind(op);
        self.edit_smart(
            |editor| {
                if let Some(rule) = editor.rule_mut(index) {
                    rule.op = op;
                    if !same_kind {
                        rule.value = fresh;
                        rule.value2.clear();
                    }
                }
            },
            true,
        );
    }

    /// A value chosen or typed. Typing does not rebuild the rows, so the
    /// field keeps its cursor.
    pub fn smart_set_value(&mut self, index: usize, value: &str) {
        let choice = self
            .smart
            .editor
            .as_mut()
            .and_then(|editor| editor.rule_mut(index))
            .map(|rule| (rule.field, rule.op));
        let rebuild = choice.is_some_and(|(field, op)| {
            field == RuleField::Folder || !choices(field, op, self).is_empty()
        });
        let value = if choice.is_some_and(|(field, _)| field == RuleField::Folder)
            && Path::new(value).is_absolute()
            && let Some((volume, relative)) = self.rule_folder(value)
        {
            json!({ "volume": volume.value(), "path": relative }).to_string()
        } else {
            value.to_owned()
        };
        self.edit_smart(
            |editor| {
                if let Some(rule) = editor.rule_mut(index) {
                    rule.value = value;
                }
            },
            rebuild,
        );
    }

    pub fn smart_set_value2(&mut self, index: usize, value: &str) {
        self.edit_smart(
            |editor| {
                if let Some(rule) = editor.rule_mut(index) {
                    rule.value2 = value.to_owned();
                }
            },
            false,
        );
    }

    pub fn smart_set_unit(&mut self, index: usize, unit: &str) {
        let Some(unit) = DateUnit::parse(unit) else {
            return;
        };
        self.edit_smart(
            |editor| {
                if let Some(rule) = editor.rule_mut(index) {
                    rule.unit = unit;
                }
            },
            true,
        );
    }

    /// The + of row `index`: a new rule after it, in its group (on a
    /// group's row, at the group's end); with none (-1), at the end.
    pub fn smart_add_rule(&mut self, index: i32) {
        self.edit_smart(
            |editor| {
                let rule = DraftRule::default();
                let at = usize::try_from(index)
                    .ok()
                    .and_then(|index| editor.rows().get(index).copied());
                match at {
                    None => editor.entries.push(DraftEntry::Rule(rule)),
                    Some(RowAt { entry, inner }) => match (&mut editor.entries[entry], inner) {
                        (DraftEntry::Group { rules, .. }, None) => rules.push(rule),
                        (DraftEntry::Group { rules, .. }, Some(inner)) => {
                            rules.insert(inner + 1, rule);
                        }
                        (DraftEntry::Rule(_), _) => {
                            editor.entries.insert(entry + 1, DraftEntry::Rule(rule));
                        }
                    },
                }
            },
            true,
        );
    }

    /// − on row `index`: its rule, or a group with its rules. A group left
    /// empty goes too.
    pub fn smart_remove_row(&mut self, index: usize) {
        self.edit_smart(
            |editor| {
                let Some(RowAt { entry, inner }) = editor.rows().get(index).copied() else {
                    return;
                };
                match (&mut editor.entries[entry], inner) {
                    (DraftEntry::Group { rules, .. }, Some(inner)) => {
                        rules.remove(inner);
                        if rules.is_empty() {
                            editor.entries.remove(entry);
                        }
                    }
                    _ => {
                        editor.entries.remove(entry);
                    }
                }
            },
            true,
        );
    }

    /// Add Group: a group whose rules any may match, with one rule.
    pub fn smart_add_group(&mut self) {
        self.edit_smart(
            |editor| {
                editor.entries.push(DraftEntry::Group {
                    matching: RuleMatch::Any,
                    rules: vec![DraftRule::default()],
                });
            },
            true,
        );
    }

    /// Create or Save: what it did, or why not (shown in the editor, which
    /// stays open).
    pub fn confirm_smart_editor(&mut self) -> Result<String, String> {
        let Some(editor) = &self.smart.editor else {
            return Ok(String::new());
        };
        let (editing, parent) = (editor.editing, editor.parent);
        let refused = |controller: &mut Self, row: Option<usize>, error: String| {
            if let Some(editor) = controller.smart.editor.as_mut() {
                editor.invalid = row.into_iter().collect();
                editor.error = super::collections::capitalized(&error);
            }
            controller.publish_smart_rows();
            Err(error)
        };
        let rules = match self.editor_rules(false) {
            Ok(rules) => rules,
            Err((row, error)) => return refused(self, Some(row), error),
        };
        let done = match editing {
            Some(id) => self.set_collection_rules(id, &rules),
            None => {
                let name = self
                    .app
                    .upgrade()
                    .map(|app| app.global::<SmartState>().get_name().to_string())
                    .unwrap_or_default();
                self.create_smart_collection(&name, parent, &rules)
                    .map(|(_, message)| message)
            }
        };
        match done {
            Ok(message) => {
                self.close_smart_editor();
                self.update_ui();
                Ok(message)
            }
            Err(error) => refused(self, None, error),
        }
    }

    // Changes, each one undo step.

    /// Makes a smart collection named `name` in `parent` with `rules`.
    pub fn create_smart_collection(
        &mut self,
        name: &str,
        parent: Option<CollectionId>,
        rules: &CollectionRules,
    ) -> Result<(CollectionId, String), String> {
        if let Some(parent) = parent
            && self
                .collection(parent)
                .is_none_or(|set| set.kind != CollectionKind::Set)
        {
            return Err(format!("there is no set {}", parent.value()));
        }
        let catalog = self
            .catalog
            .as_mut()
            .map_err(|error| format!("collections are unavailable: {error}"))?;
        let made = catalog
            .create_smart_collection(name, parent, rules)
            .map_err(|error| error.to_string())?;
        let snapshot = catalog
            .collection_snapshot(made.id)
            .map_err(|error| error.to_string())?;
        self.record_collections(
            format!("New smart collection {}", made.name),
            vec![CollectionOp::Created { made: snapshot }],
        );
        self.set_smart_count(made.id, made.photos);
        self.collections_changed();
        Ok((
            made.id,
            format!(
                "Made the smart collection {} ({})",
                made.name,
                super::count_label(usize::try_from(made.photos).unwrap_or(usize::MAX), "photo")
            ),
        ))
    }

    /// Replaces smart collection `id`'s rules.
    pub fn set_collection_rules(
        &mut self,
        id: CollectionId,
        rules: &CollectionRules,
    ) -> Result<String, String> {
        let name = self.name_of(id);
        self.smart_rules_of(id)?;
        let catalog = self
            .catalog
            .as_mut()
            .map_err(|error| format!("collections are unavailable: {error}"))?;
        let before = catalog
            .set_smart_rules(id, rules)
            .map_err(|error| error.to_string())?;
        let after = catalog.smart_rules(id).map_err(|error| error.to_string())?;
        if before == after {
            return Ok(String::new());
        }
        if let Ok(count) = catalog.count_rules(&after) {
            self.set_smart_count(id, count);
        }
        self.record_collections(
            format!("Edit rules of {name}"),
            vec![CollectionOp::Rules {
                collection: id,
                before,
                after,
            }],
        );
        self.collections_changed();
        Ok(format!("Changed the rules of {name}"))
    }

    /// `ui.inspect`'s `smart_editor`: the editor's rows, count and error.
    pub(super) fn inspect_smart_editor(&self) -> Value {
        let Some(editor) = &self.smart.editor else {
            return Value::Null;
        };
        let rows: Vec<Value> = editor
            .rows()
            .into_iter()
            .map(|at| match (&editor.entries[at.entry], at.inner) {
                (DraftEntry::Group { matching, .. }, None) => {
                    json!({ "kind": "group", "match": matching.as_str() })
                }
                (DraftEntry::Rule(rule), _) => draft_json(rule, 0),
                (DraftEntry::Group { rules, .. }, Some(inner)) => draft_json(&rules[inner], 1),
            })
            .collect();
        let name = self
            .app
            .upgrade()
            .map(|app| app.global::<SmartState>().get_name().to_string())
            .unwrap_or_default();
        json!({
            "editing": editor.editing.map(CollectionId::value),
            "name": name,
            "parent": editor.parent.map(CollectionId::value),
            "match": editor.matching.as_str(),
            "rows": rows,
            "count": editor.count,
            "error": editor.error,
            "count_ms": editor.last_took.map(|took| took.as_secs_f64() * 1000.0),
        })
    }
}

fn draft_json(rule: &DraftRule, depth: usize) -> Value {
    json!({
        "kind": "rule",
        "depth": depth,
        "field": rule.field.as_str(),
        "op": rule.op.as_str(),
        "value": rule.value,
        "value2": rule.value2,
        "unit": matches!(rule.op, RuleOp::InLast | RuleOp::NotInLast).then(|| rule.unit.as_str()),
    })
}

/// The catalog's message for one rule, without its `field op:` prefix.
fn rule_error(error: &str) -> String {
    let text = error
        .split_once(": ")
        .map_or(error, |(_, reason)| reason)
        .replace('`', "");
    text.replace("value is ", "the value is ")
        .replace("values are ", "the values are ")
}

/// The value a rule starts with for `field` and `op`: the first choice,
/// or nothing to type yet.
fn default_value(field: RuleField, op: RuleOp, controller: &LibraryController) -> String {
    match (field, op) {
        (RuleField::Rating, _) => "1".into(),
        (RuleField::CaptureDate, RuleOp::InLast | RuleOp::NotInLast) => "12".into(),
        _ => choices(field, op, controller)
            .into_iter()
            .next()
            .map(|(id, _)| id)
            .unwrap_or_default(),
    }
}

/// What a value is, so an operator change keeps one that still fits.
fn value_shape(field: RuleField, op: RuleOp) -> u8 {
    match (field, op) {
        (_, op) if op.values() == 0 => 0,
        (RuleField::CaptureDate, RuleOp::InLast | RuleOp::NotInLast) => 1,
        (RuleField::Label, RuleOp::AnyOf) => 2,
        (RuleField::Keyword, RuleOp::Has | RuleOp::HasNot) => 3,
        _ => 4,
    }
}

fn item(id: &str, label: &str) -> DropdownItem {
    DropdownItem {
        label: label.into(),
        id: id.into(),
        removable: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_read_as_typed() {
        assert_eq!(parse_number("2,8"), Some(2.8));
        assert_eq!(parse_number("1/250"), Some(0.004));
        assert_eq!(parse_number(" 30 s"), Some(30.0));
        assert_eq!(parse_number("fast"), None);
        assert_eq!(parse_number("-1"), None);
        assert_eq!(number_text(RuleField::Shutter, 0.004), "1/250");
        assert_eq!(number_text(RuleField::Shutter, 2.0), "2");
        assert_eq!(number_text(RuleField::Aperture, 2.8), "2.8");
    }

    #[test]
    fn rule_errors_read_without_the_json_names() {
        assert_eq!(
            rule_error("capture_date before: dates are written YYYY-MM-DD"),
            "dates are written YYYY-MM-DD"
        );
        assert_eq!(
            rule_error("label any_of: `value` is one of none, red"),
            "the value is one of none, red"
        );
    }
}
