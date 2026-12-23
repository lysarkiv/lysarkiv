//! Facets over the source's catalog rows. Originals are never opened here.
//! The grid and the count worker share the same bucket IDs and predicates.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::TryRecvError;

use catalog_sqlite::{LibraryPhoto, PhotoId};
use serde::{Deserialize, Serialize};
use slint::{ComponentHandle, Model, VecModel};

use super::{LibraryController, thumbnails::Notify};
use crate::{AppWindow, MetadataBrowserState, MetadataChoice, MetadataColumn, MetadataRow, worker};

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Field {
    Camera,
    Lens,
    FocalLength,
    Aperture,
    ShutterSpeed,
    Iso,
    DateTaken,
    FileType,
    Size,
}

impl Field {
    const ALL: [Self; 9] = [
        Self::Camera,
        Self::Lens,
        Self::FocalLength,
        Self::Aperture,
        Self::ShutterSpeed,
        Self::Iso,
        Self::DateTaken,
        Self::FileType,
        Self::Size,
    ];

    fn id(self) -> &'static str {
        [
            "camera",
            "lens",
            "focal_length",
            "aperture",
            "shutter_speed",
            "iso",
            "date_taken",
            "file_type",
            "size",
        ][self as usize]
    }

    fn label(self) -> &'static str {
        [
            "Camera",
            "Lens",
            "Focal length",
            "Aperture",
            "Shutter speed",
            "ISO",
            "Date taken",
            "File type",
            "Size",
        ][self as usize]
    }

    fn parse(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|field| field.id() == id)
    }
}

pub(crate) const DEFAULT_HEIGHT: u16 = 176;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default)]
pub(crate) struct Options {
    shown: bool,
    height: u16,
    columns: Vec<Field>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            shown: false,
            height: DEFAULT_HEIGHT,
            columns: vec![Field::Camera, Field::Lens, Field::FocalLength],
        }
    }
}

impl Options {
    pub(crate) fn parse(text: &str) -> Result<Self, serde_json::Error> {
        let mut options: Self = serde_json::from_str(text)?;
        options.columns.sort_unstable();
        options.columns.dedup();
        if options.columns.is_empty() {
            options.columns = Self::default().columns;
        }
        options.resize(f32::from(options.height));
        Ok(options)
    }

    pub(crate) fn encode(&self) -> String {
        serde_json::to_string(self).expect("metadata browser options are serializable")
    }

    pub(crate) fn toggle(&mut self) {
        self.shown = !self.shown;
    }

    pub(crate) fn toggle_field(&mut self, id: &str) {
        let Some(field) = Field::parse(id) else {
            eprintln!("library: unknown metadata column {id}");
            return;
        };
        match self.columns.binary_search(&field) {
            Ok(index) if self.columns.len() > 1 => {
                self.columns.remove(index);
            }
            Ok(_) => {}
            Err(index) => self.columns.insert(index, field),
        }
    }

    pub(crate) fn resize(&mut self, height: f32) {
        self.height = (height.round() as u16).clamp(72, 420);
    }

    pub(crate) fn publish(&self, app: &AppWindow) {
        let state = app.global::<MetadataBrowserState>();
        state.set_shown(self.shown);
        state.set_height(f32::from(self.height));
        state.set_choices(model(Field::ALL.into_iter().map(|field| {
            let checked = self.columns.contains(&field);
            MetadataChoice {
                id: field.id().into(),
                label: field.label().into(),
                checked,
                enabled: !checked || self.columns.len() > 1,
            }
        })));
        state.invoke_layout_changed();
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(transparent)]
pub(super) struct Selection(BTreeMap<Field, BTreeSet<String>>);

impl Selection {
    pub(super) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(super) fn retain_columns(&mut self, fields: &[Field]) {
        self.0
            .retain(|field, keys| !keys.is_empty() && fields.contains(field));
    }

    fn pick(&mut self, field: Field, id: &str, all: bool, toggle: bool) {
        if all {
            self.0.remove(&field);
            return;
        }
        let keys = self.0.entry(field).or_default();
        if toggle {
            if !keys.remove(id) {
                keys.insert(id.to_owned());
            }
        } else {
            keys.clear();
            keys.insert(id.to_owned());
        }
        if keys.is_empty() {
            self.0.remove(&field);
        }
    }

    fn keys(&self, field: Field) -> Option<&BTreeSet<String>> {
        self.0.get(&field)
    }
}

const UNKNOWN: &str = "";
const BANDS: [&str; 5] = ["0", "1", "2", "3", "4"];
const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

fn band(value: Option<f64>, upper_limits: &[f64]) -> &'static str {
    value
        .filter(|value| value.is_finite() && *value > 0.0)
        .map_or(UNKNOWN, |value| {
            BANDS[upper_limits.partition_point(|limit| *limit < value)]
        })
}

fn year_month(key: &str) -> Option<(&str, usize)> {
    let (year, month) = key.split_once('-')?;
    let year_ok = year.len() == 4 && year.parse::<u16>().is_ok_and(|n| n > 0);
    if month.len() != 2 {
        return None;
    }
    let month = month.parse::<usize>().ok()?;
    (year_ok && (1..=12).contains(&month)).then_some((year, month))
}

fn label(field: Field, key: &str) -> String {
    if key == UNKNOWN {
        return "Unknown".into();
    }
    let labels: &[&str] = match field {
        Field::FocalLength => &[
            "Under 14 mm",
            "14–24 mm",
            "25–50 mm",
            "51–105 mm",
            "106 mm+",
        ],
        Field::Aperture => &[
            "Up to f/2.8",
            "Above f/2.8 to f/5.6",
            "Above f/5.6 to f/11",
            "Above f/11",
        ],
        Field::ShutterSpeed => &[
            "1/1000 s or faster",
            "Slower than 1/1000 to 1/250 s",
            "Slower than 1/250 to 1/60 s",
            "Slower than 1/60 to 1 s",
            "Longer than 1 s",
        ],
        Field::Iso => &["Up to 400", "401–1600", "Above 1600"],
        Field::DateTaken => {
            return year_month(key).map_or_else(
                || key.to_owned(),
                |(year, month)| format!("{} {year}", MONTHS[month - 1]),
            );
        }
        Field::FileType => return key.to_ascii_uppercase(),
        Field::Size => return key.replace('x', " × "),
        Field::Camera | Field::Lens => return key.to_owned(),
    };
    key.parse::<usize>()
        .ok()
        .and_then(|i| labels.get(i))
        .copied()
        .unwrap_or("Unknown")
        .into()
}

const FIELD_COUNT: usize = Field::ALL.len();
type BucketIds = [u32; FIELD_COUNT];

#[derive(Clone, Default)]
struct Buckets {
    by_key: HashMap<Arc<str>, u32>,
    keys: Vec<Arc<str>>,
}

#[derive(Default)]
pub(super) struct Index {
    pub(super) rows: HashMap<PhotoId, BucketIds>,
    buckets: Arc<[Buckets; FIELD_COUNT]>,
}

impl Index {
    pub(super) fn insert(&mut self, photo: &LibraryPhoto) {
        let mut keys = [UNKNOWN; FIELD_COUNT];
        let mut size = String::new();
        keys[Field::FileType as usize] = match photo.format.as_str() {
            "jpg" => "jpeg",
            extension => extension,
        };
        if let Some(meta) = &photo.metadata {
            keys[Field::Camera as usize] = meta.model.as_deref().unwrap_or(UNKNOWN).trim();
            keys[Field::Lens as usize] = meta.lens.as_deref().unwrap_or(UNKNOWN).trim();
            keys[Field::FocalLength as usize] = band(
                meta.focal_length_mm
                    .filter(|mm| mm.is_finite() && *mm > 0.0)
                    .map(|mm| f64::from(mm.round().max(1.0))),
                &[13.0, 24.0, 50.0, 105.0],
            );
            keys[Field::Aperture as usize] = band(
                meta.f_number.map(f64::from),
                &[f64::from(2.8_f32), f64::from(5.6_f32), 11.0],
            );
            keys[Field::ShutterSpeed as usize] = band(
                meta.exposure_time
                    .map(|time| f64::from(time.numerator) / f64::from(time.denominator)),
                &[1.0 / 1000.0, 1.0 / 250.0, 1.0 / 60.0, 1.0],
            );
            keys[Field::Iso as usize] = band(meta.iso.map(f64::from), &[400.0, 1600.0]);
            if let Some(date) = meta.capture_time.as_ref().and_then(|time| time.get(..7))
                && year_month(date).is_some()
            {
                keys[Field::DateTaken as usize] = date;
            }
            if let (Some(w), Some(h)) = (meta.width, meta.height)
                && w > 0
                && h > 0
            {
                use std::fmt::Write as _;
                write!(size, "{}x{}", w.max(h), w.min(h)).expect("write to string");
                keys[Field::Size as usize] = &size;
            }
        }
        let ids = std::array::from_fn(|i| {
            if let Some(id) = self.buckets[i].by_key.get(keys[i]) {
                return *id;
            }
            let buckets = &mut Arc::make_mut(&mut self.buckets)[i];
            let key: Arc<str> = keys[i].into();
            let id = buckets
                .keys
                .len()
                .try_into()
                .expect("too many metadata values");
            buckets.keys.push(Arc::clone(&key));
            buckets.by_key.insert(key, id);
            id
        });
        self.rows.insert(photo.id.clone(), ids);
    }

    pub(super) fn predicate(&self, selection: &Selection) -> Predicate {
        Predicate(
            selection
                .0
                .iter()
                .map(|(&field, keys)| {
                    let buckets = &self.buckets[field as usize];
                    let ids = if field == Field::DateTaken {
                        buckets
                            .keys
                            .iter()
                            .enumerate()
                            .filter(|(_, key)| {
                                keys.contains(key.as_ref())
                                    || year_month(key).is_some_and(|(year, _)| keys.contains(year))
                            })
                            .map(|(i, _)| i as u32)
                            .collect()
                    } else {
                        keys.iter()
                            .filter_map(|key| buckets.by_key.get(key.as_str()).copied())
                            .collect()
                    };
                    (field as usize, ids)
                })
                .collect(),
        )
    }
}

pub(super) struct Predicate(Vec<(usize, HashSet<u32>)>);

impl Predicate {
    // One bit per failed column. A count ignores just its own column's bit.
    pub(super) fn misses(&self, row: BucketIds) -> u16 {
        self.0.iter().fold(0, |mask, (i, ids)| {
            mask | (u16::from(!ids.contains(&row[*i])) << i)
        })
    }
}

// None means an existing filter or Search excluded the row. It still
// contributes to the number of distinct values in the *source*.
pub(super) type CountRows = Vec<(BucketIds, Option<u16>)>;

struct Request {
    rows: CountRows,
    fields: Vec<Field>,
    buckets: Arc<[Buckets; FIELD_COUNT]>,
}

#[derive(Default)]
struct Counts {
    rows: BTreeMap<Arc<str>, usize>,
    years: BTreeMap<String, usize>,
    total: usize,
    single: Option<Arc<str>>,
}

type Columns = BTreeMap<Field, Counts>;

impl Request {
    fn count(self, progress: &mut dyn FnMut(usize, usize) -> bool) -> Columns {
        let mut counts: [Vec<(bool, usize)>; FIELD_COUNT] = std::array::from_fn(|_| Vec::new());
        for &field in &self.fields {
            let i = field as usize;
            counts[i].resize(self.buckets[i].keys.len(), (false, 0));
        }
        let len = self.rows.len();
        for (row_num, (row, misses)) in self.rows.into_iter().enumerate() {
            if row_num.is_multiple_of(2048) && !progress(row_num, len) {
                return Columns::new();
            }
            for &field in &self.fields {
                let i = field as usize;
                let (seen, count) = &mut counts[i][row[i] as usize];
                *seen = true;
                if misses.is_some_and(|mask| mask & !(1 << i) == 0) {
                    *count += 1;
                }
            }
        }
        self.fields
            .into_iter()
            .map(|field| {
                let i = field as usize;
                let mut keys = self.buckets[i]
                    .keys
                    .iter()
                    .zip(&counts[i])
                    .filter(|(_, (seen, _))| *seen);
                let single = keys
                    .next()
                    .and_then(|(key, _)| keys.next().is_none().then(|| Arc::clone(key)));
                let rows: BTreeMap<_, _> = self.buckets[i]
                    .keys
                    .iter()
                    .zip(&counts[i])
                    .filter(|(_, (_, count))| *count > 0)
                    .map(|(key, (_, count))| (Arc::clone(key), *count))
                    .collect();
                let total = rows.values().sum();
                let mut years = BTreeMap::new();
                if field == Field::DateTaken {
                    for (key, &count) in &rows {
                        if let Some((year, _)) = year_month(key) {
                            *years.entry(year.to_owned()).or_default() += count;
                        }
                    }
                }
                (
                    field,
                    Counts {
                        rows,
                        years,
                        total,
                        single,
                    },
                )
            })
            .collect()
    }
}

#[derive(Default)]
pub(super) struct Browser {
    pub(super) index: Index,
    pub(super) selection: Selection,
    options: Options,
    columns: Columns,
    model: Rc<VecModel<MetadataColumn>>,
    expanded: HashSet<String>,
    pending: Option<Request>,
    job: Option<worker::Job<Columns>>,
    problem: bool,
}

impl Browser {
    pub(super) fn is_shown(&self) -> bool {
        self.options.shown
    }

    pub(super) fn is_busy(&self) -> bool {
        self.job.is_some()
    }

    pub(super) fn reset_view(&mut self) {
        self.columns.clear();
        self.expanded.clear();
        self.problem = false;
        self.show_selected_months();
    }

    fn show_selected_months(&mut self) {
        if let Some(keys) = self.selection.keys(Field::DateTaken) {
            self.expanded.extend(
                keys.iter()
                    .filter_map(|key| year_month(key).map(|(year, _)| year.to_owned())),
            );
        }
    }

    pub(super) fn set_selection(&mut self, mut selection: Selection) {
        selection.retain_columns(&self.options.columns);
        self.selection = selection;
        self.show_selected_months();
    }

    pub(super) fn prune(&self, selection: &mut Selection) {
        selection.retain_columns(&self.options.columns);
    }

    pub(super) fn recount(&mut self, rows: CountRows, notify: &Notify) {
        self.problem = false;
        self.pending = Some(Request {
            rows,
            fields: self.options.columns.clone(),
            buckets: Arc::clone(&self.index.buckets),
        });
        if let Some(job) = &self.job {
            job.stop();
        }
        self.start(notify);
    }

    fn start(&mut self, notify: &Notify) {
        if self.job.is_some() {
            return;
        }
        if let Some(request) = self.pending.take() {
            let notify = Arc::clone(notify);
            match worker::start(
                "metadata-counts",
                false,
                "Counting metadata",
                move || notify(),
                move |progress| request.count(progress),
            ) {
                Ok(job) => self.job = Some(job),
                Err(error) => {
                    eprintln!("library: {error}");
                    self.problem = true;
                }
            }
        }
    }

    pub(super) fn drain(&mut self, app: Option<&AppWindow>, notify: &Notify) {
        let Some(job) = &self.job else { return };
        loop {
            match job.take(false) {
                Ok(worker::Message::Progress(_)) => {}
                Err(TryRecvError::Empty) => return,
                result => {
                    if self.pending.is_none() && self.options.shown {
                        match result {
                            Ok(worker::Message::Done(columns)) => self.columns = columns,
                            Err(_) => {
                                eprintln!(
                                    "library: the metadata count worker stopped before returning counts"
                                );
                                self.problem = true;
                            }
                            Ok(worker::Message::Progress(_)) => unreachable!(),
                        }
                    }
                    break;
                }
            }
        }
        self.job = None;
        self.start(notify);
        self.publish(app);
    }

    pub(super) fn stop(&mut self) {
        self.pending = None;
        self.job = None;
    }

    pub(super) fn publish(&self, app: Option<&AppWindow>) {
        let Some(app) = app else { return };
        let state = app.global::<MetadataBrowserState>();
        state.set_filtering(!self.selection.is_empty());
        state.set_notice(
            if self.problem {
                "Could not count metadata"
            } else if self.columns.is_empty() && self.job.is_some() {
                "Counting metadata…"
            } else {
                ""
            }
            .into(),
        );
        if !self.options.shown {
            self.model.set_vec(Vec::new());
            return;
        }
        state.set_compact(
            !self.columns.is_empty()
                && self.options.columns.iter().all(|field| {
                    self.selection.keys(*field).is_none()
                        && self
                            .columns
                            .get(field)
                            .is_some_and(|counts| counts.single.is_some())
                }),
        );
        let columns: Vec<_> = self
            .options
            .columns
            .iter()
            .map(|&field| {
                let counts = self.columns.get(&field);
                let selected = self.selection.keys(field);
                let single = counts
                    .and_then(|counts| counts.single.as_deref())
                    .filter(|_| selected.is_none());
                let header = single.map_or_else(
                    || field.label().to_owned(),
                    |key| {
                        let count = counts.map_or(0, |counts| counts.total);
                        format!(
                            "{} · All: {} ({})",
                            field.label(),
                            label(field, key),
                            worker::thousands(count)
                        )
                    },
                );
                MetadataColumn {
                    id: field.id().into(),
                    header: header.into(),
                    collapsed: single.is_some(),
                    rows: if single.is_some() {
                        Default::default()
                    } else {
                        model(
                            counts
                                .into_iter()
                                .flat_map(|counts| self.display_rows(field, counts, selected)),
                        )
                    },
                }
            })
            .collect();
        super::publish_slots(&self.model, columns);
        state.set_columns(Rc::clone(&self.model).into());
    }

    fn display_rows(
        &self,
        field: Field,
        counts: &Counts,
        selected: Option<&BTreeSet<String>>,
    ) -> Vec<MetadataRow> {
        let mut rows = vec![MetadataRow {
            label: "All".into(),
            all: true,
            selected: selected.is_none(),
            count: worker::thousands(counts.total).into(),
            ..Default::default()
        }];
        let row = |key: &str, label: String, count, group, expanded, child| MetadataRow {
            id: key.into(),
            label: label.into(),
            count: worker::thousands(count).into(),
            selected: selected.is_some_and(|keys| keys.contains(key)),
            all: false,
            group,
            expanded,
            child,
        };
        let missing = selected
            .into_iter()
            .flatten()
            .filter(|key| !counts.rows.contains_key(key.as_str()))
            .map(|key| (key.as_str(), 0));
        let values = counts
            .rows
            .iter()
            .map(|(key, count)| (key.as_ref(), *count))
            .chain(missing)
            .filter(|(key, _)| !key.is_empty());
        let unknown = counts
            .rows
            .get(UNKNOWN)
            .copied()
            .or_else(|| selected.filter(|keys| keys.contains(UNKNOWN)).map(|_| 0));
        if field == Field::DateTaken {
            let mut years: BTreeMap<&str, Vec<MetadataRow>> = BTreeMap::new();
            for (key, count) in values {
                if let Some((year, month)) = year_month(key) {
                    years.entry(year).or_default().push(row(
                        key,
                        MONTHS[month - 1].into(),
                        count,
                        false,
                        false,
                        true,
                    ));
                } else {
                    years.entry(key).or_default();
                }
            }
            for (year, mut months) in years.into_iter().rev() {
                let expanded = self.expanded.contains(year);
                let count = counts.years.get(year).copied().unwrap_or_default();
                rows.push(row(
                    year,
                    year.into(),
                    count,
                    !months.is_empty(),
                    expanded,
                    false,
                ));
                if expanded {
                    months.sort_unstable_by(|a, b| a.id.cmp(&b.id));
                    rows.extend(months);
                }
            }
        } else {
            rows.extend(
                values
                    .into_iter()
                    .map(|(key, count)| row(key, label(field, key), count, false, false, false)),
            );
        }
        if let Some(count) = unknown {
            rows.push(row(
                UNKNOWN,
                label(field, UNKNOWN),
                count,
                false,
                false,
                false,
            ));
        }
        rows
    }
}

fn model<T: Clone + 'static>(rows: impl IntoIterator<Item = T>) -> slint::ModelRc<T> {
    Rc::new(VecModel::from(rows.into_iter().collect::<Vec<_>>())).into()
}

impl LibraryController {
    pub(crate) fn install_metadata_browser(
        app: &AppWindow,
        library: &Rc<std::cell::RefCell<Self>>,
    ) {
        let state = app.global::<MetadataBrowserState>();
        let (weak, controller) = (app.as_weak(), Rc::downgrade(library));
        state.on_layout_changed(move || {
            let (Some(app), Some(library)) = (weak.upgrade(), controller.upgrade()) else {
                return;
            };
            let state = app.global::<MetadataBrowserState>();
            let mut library = library.borrow_mut();
            let browser = &mut library.metadata;
            let columns: Vec<_> = state
                .get_choices()
                .iter()
                .filter(|choice| choice.checked)
                .filter_map(|choice| Field::parse(&choice.id))
                .collect();
            let shown = state.get_shown();
            if browser.options.columns == columns && browser.options.shown == shown {
                return;
            }
            browser.options.shown = shown;
            browser.selection.retain_columns(&columns);
            for filter in library.filters.values_mut() {
                filter.metadata.retain_columns(&columns);
            }
            library.metadata.options.columns = columns;
            library.metadata.reset_view();
            if !shown {
                library.metadata.stop();
            }
            library.refilter();
            library.update_ui();
        });
        let controller = Rc::downgrade(library);
        state.on_pick(move |field, key, all, toggle| {
            let Some(library) = controller.upgrade() else {
                return;
            };
            let Some(field) = Field::parse(&field) else {
                eprintln!("library: unknown metadata column {field}");
                return;
            };
            let mut library = library.borrow_mut();
            if !library.metadata.options.columns.contains(&field) {
                return;
            }
            let mut selection = library.metadata.selection.clone();
            selection.pick(field, &key, all, toggle);
            let (filter, availability) = (library.filter.clone(), library.availability_filter());
            library.set_filters(filter, availability, selection);
        });
        let controller = Rc::downgrade(library);
        state.on_expand_year(move |year| {
            let Some(library) = controller.upgrade() else {
                return;
            };
            let mut library = library.borrow_mut();
            if !library.metadata.expanded.remove(year.as_str()) {
                library.metadata.expanded.insert(year.to_string());
            }
            library.metadata.publish(library.app.upgrade().as_ref());
        });
    }
}
