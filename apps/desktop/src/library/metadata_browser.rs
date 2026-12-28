//! Facets over the source's catalog rows. Originals are never opened here.
//! The grid and the count worker share the same bucket IDs and predicates.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::TryRecvError;

use catalog_sqlite::{ExposureTime, LibraryPhoto};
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

    fn has_exact_values(self) -> bool {
        matches!(
            self,
            Self::FocalLength | Self::Aperture | Self::ShutterSpeed | Self::Iso
        )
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
        self.0.retain(|field, keys| {
            if field.has_exact_values() {
                // Old sessions saved range indexes; don't interpret them as exact picks.
                keys.retain(|key| key == UNKNOWN || key.starts_with(EXACT));
            }
            !keys.is_empty() && fields.contains(field)
        });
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
const EXACT: &str = "v:";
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

fn exact_decimal(value: Option<f32>, scale: f64) -> String {
    value
        .map(|value| (f64::from(value) * scale).round() / scale)
        .filter(|value| value.is_finite() && *value > 0.0)
        .map_or_else(String::new, |value| format!("{EXACT}{value}"))
}

fn exact_shutter(time: Option<ExposureTime>) -> String {
    let Some(ExposureTime {
        numerator,
        denominator,
    }) = time.filter(|time| time.numerator > 0 && time.denominator > 0)
    else {
        return String::new();
    };
    let (mut a, mut b) = (numerator, denominator);
    while b != 0 {
        (a, b) = (b, a % b);
    }
    format!("{EXACT}{}/{}", numerator / a, denominator / a)
}

fn shutter_parts(value: &str) -> Option<(u64, u64)> {
    let (numerator, denominator) = value.split_once('/')?;
    let numerator = numerator.parse::<u32>().ok()?;
    let denominator = denominator.parse::<u32>().ok()?;
    (numerator > 0 && denominator > 0).then_some((numerator.into(), denominator.into()))
}

fn compare_exact(field: Field, left: &str, right: &str) -> std::cmp::Ordering {
    if field == Field::ShutterSpeed {
        let a = left.strip_prefix(EXACT).and_then(shutter_parts);
        let b = right.strip_prefix(EXACT).and_then(shutter_parts);
        match (a, b) {
            (Some((an, ad)), Some((bn, bd))) => (an * bd).cmp(&(bn * ad)),
            _ => a.is_some().cmp(&b.is_some()),
        }
    } else {
        let order = |key: &str| {
            key.strip_prefix(EXACT)
                .and_then(|value| value.parse::<f64>().ok())
                .filter(|value| value.is_finite() && *value >= 0.0)
                .map(f64::to_bits)
        };
        order(left).cmp(&order(right))
    }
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
    let value = key.strip_prefix(EXACT).unwrap_or(key);
    match field {
        Field::FocalLength => format!("{value} mm"),
        Field::Aperture => format!("f/{value}"),
        Field::ShutterSpeed => match shutter_parts(value) {
            Some((n, 1)) => format!("{n} s"),
            Some((1, d)) => format!("1/{d} s"),
            Some((n, d)) if 1000_u64.is_multiple_of(d) => format!("{} s", n as f64 / d as f64),
            _ => format!("{value} s"),
        },
        Field::Iso => format!("ISO {value}"),
        Field::DateTaken => year_month(key).map_or_else(
            || key.to_owned(),
            |(year, month)| format!("{} {year}", MONTHS[month - 1]),
        ),
        Field::FileType => key.to_ascii_uppercase(),
        Field::Size => key.replace('x', " × "),
        Field::Camera | Field::Lens => key.to_owned(),
    }
}

const FIELD_COUNT: usize = Field::ALL.len();
/// A photo's value in each column, as numbers into its [`Index`]'s
/// buckets. Each [`super::Row`] keeps its own (#520).
pub(super) type BucketIds = [u32; FIELD_COUNT];

#[derive(Clone, Default)]
struct Buckets {
    by_key: HashMap<Arc<str>, u32>,
    keys: Vec<Arc<str>>,
}

/// The values of each column of the source's photos. The photos' rows
/// keep their numbers into it.
#[derive(Default)]
pub(super) struct Index {
    buckets: Arc<[Buckets; FIELD_COUNT]>,
}

impl Index {
    /// The numbers of `photo`'s values, adding the values this index does
    /// not have yet.
    pub(super) fn insert(&mut self, photo: &LibraryPhoto) -> BucketIds {
        let mut keys = [UNKNOWN; FIELD_COUNT];
        let mut size = String::new();
        let (focal, aperture, shutter, iso);
        keys[Field::FileType as usize] = match photo.format.as_str() {
            "jpg" => "jpeg",
            extension => extension,
        };
        if let Some(meta) = &photo.metadata {
            keys[Field::Camera as usize] = meta.model.as_deref().unwrap_or(UNKNOWN).trim();
            keys[Field::Lens as usize] = meta.lens.as_deref().unwrap_or(UNKNOWN).trim();
            focal = exact_decimal(meta.focal_length_mm, 1.0);
            aperture = exact_decimal(meta.f_number, 10.0);
            shutter = exact_shutter(meta.exposure_time);
            iso = meta
                .iso
                .filter(|iso| *iso > 0)
                .map_or_else(String::new, |iso| format!("{EXACT}{iso}"));
            keys[Field::FocalLength as usize] = &focal;
            keys[Field::Aperture as usize] = &aperture;
            keys[Field::ShutterSpeed as usize] = &shutter;
            keys[Field::Iso as usize] = &iso;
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
        std::array::from_fn(|i| self.bucket(i, keys[i]))
    }

    /// The numbers in this index of `ids`, numbers into `other`.
    pub(super) fn adopt(&mut self, other: &Self, ids: BucketIds) -> BucketIds {
        if Arc::ptr_eq(&self.buckets, &other.buckets) {
            return ids;
        }
        std::array::from_fn(|i| {
            let key = other.buckets[i]
                .keys
                .get(ids[i] as usize)
                .map_or(UNKNOWN, |key| &**key);
            self.bucket(i, key)
        })
    }

    fn bucket(&mut self, field: usize, key: &str) -> u32 {
        if let Some(id) = self.buckets[field].by_key.get(key) {
            return *id;
        }
        let buckets = &mut Arc::make_mut(&mut self.buckets)[field];
        let key: Arc<str> = key.into();
        let id = buckets
            .keys
            .len()
            .try_into()
            .expect("too many metadata values");
        buckets.keys.push(Arc::clone(&key));
        buckets.by_key.insert(key, id);
        id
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
                            "{} (All: {}; {} {})",
                            field.label(),
                            label(field, key),
                            worker::thousands(count),
                            if count == 1 { "photo" } else { "photos" }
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
            let mut values: Vec<_> = values.collect();
            if field.has_exact_values() {
                values.sort_unstable_by(|a, b| compare_exact(field, a.0, b.0));
            }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn focal_lengths_that_round_to_zero_are_unknown() {
        assert_eq!(exact_decimal(Some(0.49), 1.0), UNKNOWN);
    }

    #[test]
    fn exact_values_sort_numerically_even_when_a_selected_value_has_no_matches() {
        let browser = Browser::default();
        for (field, keys, selected, labels) in [
            (
                Field::Aperture,
                ["v:1.4", "v:11", "v:2.8"],
                "v:2",
                ["f/1.4", "f/2", "f/2.8", "f/11", "Unknown"],
            ),
            (
                Field::ShutterSpeed,
                ["v:30/1", "v:1/250", "v:1/60"],
                "v:1/4000",
                ["1/4000 s", "1/250 s", "1/60 s", "30 s", "Unknown"],
            ),
            (
                Field::Iso,
                ["v:80", "v:100", "v:3200"],
                "v:200",
                ["ISO 80", "ISO 100", "ISO 200", "ISO 3200", "Unknown"],
            ),
        ] {
            let counts = Counts {
                rows: keys
                    .into_iter()
                    .chain([UNKNOWN])
                    .map(|key| (Arc::from(key), 1))
                    .collect(),
                ..Default::default()
            };
            let rows = browser.display_rows(field, &counts, Some(&[selected.to_owned()].into()));
            assert_eq!(
                rows.iter()
                    .skip(1)
                    .map(|row| row.label.as_str())
                    .collect::<Vec<_>>(),
                labels
            );
            assert!(rows.iter().any(|row| row.selected && row.count == "0"));
        }
    }

    #[test]
    fn equivalent_shutter_fractions_share_a_key_and_keep_conventional_labels() {
        let shutter = |numerator, denominator| {
            exact_shutter(Some(ExposureTime {
                numerator,
                denominator,
            }))
        };
        assert_eq!(shutter(10, 2500), shutter(1, 250));
        assert_eq!(label(Field::ShutterSpeed, &shutter(5, 10)), "1/2 s");
        assert_eq!(label(Field::ShutterSpeed, &shutter(10, 10)), "1 s");
        assert_eq!(label(Field::ShutterSpeed, &shutter(13, 10)), "1.3 s");
        assert_eq!(shutter(1, 0), UNKNOWN);
    }

    #[test]
    fn restoring_a_session_drops_only_obsolete_range_picks() {
        let mut selection: Selection = serde_json::from_str(
            r#"{"focal_length":["1"],"aperture":["","2"],"iso":["v:100"],"camera":["X-T5"]}"#,
        )
        .unwrap();
        selection.retain_columns(&Field::ALL);
        assert_eq!(
            serde_json::to_value(selection).unwrap(),
            serde_json::json!({"aperture": [""], "iso": ["v:100"], "camera": ["X-T5"]})
        );
    }
}
