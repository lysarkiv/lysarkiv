//! Small previews of the open photo on each installed stock, in the Film
//! panel (#481).
//!
//! They are cheap on purpose:
//!
//! - they render from Develop's decoded mosaic at its binned level, never
//!   from the RAW file, [`SIZE`] pixels on the long edge, through the same
//!   render as exports (so through the film stage);
//! - they start only when stock previews are shown, after the main preview
//!   has settled and the edits have stayed the same for [`QUIET`], so they
//!   never compete with the main preview or a slider drag;
//! - one thread renders them one at a time with one strip worker at a low
//!   priority, and stops before its next stock once the photo or the edits
//!   change;
//! - each is cached by the photo, its settings' render key, the installed
//!   film data and the stock.
//!
//! Each stock's preview shows the photo with the current film settings on
//! that stock (the current look itself for the current stock), at its usual
//! paper and the current table when that table is installed.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::num::NonZeroUsize;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

use develop_settings::film::{FilmData, FilmLook, FilmStatus};
use develop_settings::{DevelopSettings, RenderKey};
use raw_loader::MosaicSource;
use render_core::{RenderControl, RenderRequest, SourceScale, render_source};
use serde_json::{Value, json};
use slint::{ComponentHandle, Image, Rgb8Pixel, SharedPixelBuffer, VecModel};

use super::store::{Choice, FilmStore};
use crate::{AppWindow, Editor, FilmPreview, FilmState};

/// The previews' long edge, in pixels: sharp at the panel's half width on
/// a 2× display.
pub const SIZE: u32 = 192;
/// How long the edits must stay the same before previews start.
const QUIET: Duration = Duration::from_millis(250);
/// How often the panel checks on its previews while it has work.
const TICK: Duration = Duration::from_millis(50);
/// Previews kept; past this, those of other photos and edits go.
const CACHE: usize = 48;

/// What every preview of one state depends on, besides its stock.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Subject {
    photo: String,
    settings: RenderKey,
    /// Counts film store changes: papers, tables and what renders at all
    /// depend on what is installed.
    store: u64,
}

/// A stock's rendered preview, or `None` when it could not render.
type Pixels = Option<(u32, u32, Vec<u8>)>;

struct Job {
    subject: Subject,
    cancel: Arc<AtomicBool>,
    results: Receiver<(String, Pixels)>,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shown {
    Pending,
    Ready,
    Failed,
}

/// The Film panel's stock previews; see the module.
#[derive(Default)]
pub struct Previews {
    timer: slint::Timer,
    visible: Cell<bool>,
    /// The newest subject and when it became the newest.
    subject: RefCell<Option<(Subject, Instant)>>,
    cache: RefCell<HashMap<(Subject, String), Option<Image>>>,
    job: RefCell<Option<Job>>,
    /// What the panel shows now, to set its model only on a change.
    shown: RefCell<Vec<(String, Shown, bool)>>,
    /// Previews are missing and can be made: work the app is waiting on.
    pending: Cell<bool>,
    /// Renders finished, and jobs stopped early, since the app started.
    rendered: Cell<usize>,
    cancelled: Cell<usize>,
    store: Cell<u64>,
}

impl Previews {
    /// Starts checking on the previews, if it is not already.
    pub fn kick(&self) {
        if self.visible.get() && !self.timer.running() {
            self.pending.set(true);
            self.timer.restart();
        }
    }

    fn update_visibility(&self, app: &AppWindow) {
        let visible = app.global::<FilmState>().get_previews_visible();
        if self.visible.replace(visible) != visible {
            if visible {
                self.kick();
            } else {
                self.stop();
                publish(app, self, &[], None, None);
            }
        }
    }

    /// Whether previews are rendering or about to.
    pub(crate) fn busy(&self) -> bool {
        self.job.borrow().is_some() || self.pending.get()
    }

    /// Forgets every preview after packs or files were added or removed;
    /// a job still rendering for the old data stops on the next check.
    pub(crate) fn store_changed(&self) {
        self.store.set(self.store.get() + 1);
        self.cache.borrow_mut().clear();
        self.kick();
    }

    fn stop(&self) {
        if self.job.borrow_mut().take().is_some() {
            self.cancelled.set(self.cancelled.get() + 1);
        }
        self.pending.set(false);
        self.timer.stop();
    }
}

/// Sets up the previews' checks: on a timer while they have work, and
/// whenever the preview disclosure becomes visible or hidden.
pub(crate) fn install(app: &AppWindow, editor: &Rc<Editor>) {
    let weak = Rc::downgrade(editor);
    editor
        .film_previews
        .timer
        .start(slint::TimerMode::Repeated, TICK, move || {
            if let Some(editor) = weak.upgrade() {
                tick(&editor);
            }
        });
    editor.film_previews.timer.stop();
    let weak = Rc::downgrade(editor);
    app.global::<FilmState>()
        .on_previews_visibility_changed(move || {
            if let Some(editor) = weak.upgrade()
                && let Some(app) = editor.app.upgrade()
            {
                editor.film_previews.update_visibility(&app);
            }
        });
    editor.film_previews.update_visibility(app);
}

/// The open photo's identity, its live settings and its decoded mosaic.
fn open_photo(editor: &Editor) -> Option<(String, DevelopSettings)> {
    let path = editor.develop.path()?;
    let edits = editor.edits.borrow();
    let version = edits.version().map(|version| format!("{:?}", version.id));
    Some((
        format!("{}|{}", path.display(), version.unwrap_or_default()),
        edits.document().live().clone(),
    ))
}

/// Whether this build renders film looks at all (else the panel says so
/// and shows no previews).
fn stage_renders(stock: &FilmData, table: &FilmData) -> bool {
    !matches!(
        FilmLook::new(stock.clone(), None, table.clone()).status(),
        FilmStatus::NotAvailable | FilmStatus::OtherModel(_)
    )
}

fn tick(editor: &Editor) {
    let previews = &editor.film_previews;
    let Some(app) = editor.app.upgrade() else {
        return previews.stop();
    };
    if !previews.visible.get() {
        return previews.stop();
    }
    let store = editor.films.borrow().clone();
    let stocks = store.choices(Choice::Stock);
    let tables = store.choices(Choice::Table);
    let wanted = !tables.is_empty()
        && stocks
            .first()
            .is_some_and(|stock| stage_renders(stock, &tables[0]));
    let photo = wanted.then(|| open_photo(editor)).flatten();
    let Some((photo, settings)) = photo else {
        publish(&app, previews, &[], None, None);
        return previews.stop();
    };
    let subject = Subject {
        photo,
        settings: settings.render_key(),
        store: previews.store.get(),
    };
    let since = {
        let mut newest = previews.subject.borrow_mut();
        if newest.as_ref().is_none_or(|(newest, _)| *newest != subject) {
            *newest = Some((subject.clone(), Instant::now()));
        }
        newest
            .as_ref()
            .map_or_else(Instant::now, |(_, since)| *since)
    };
    let stale = previews
        .job
        .borrow()
        .as_ref()
        .is_some_and(|job| job.subject != subject);
    if stale {
        previews.job.borrow_mut().take();
        previews.cancelled.set(previews.cancelled.get() + 1);
    }
    take_results(previews);
    let current = settings.adjustments.film.clone();
    publish(&app, previews, &stocks, Some(&subject), current.as_ref());

    let missing: Vec<FilmData> = {
        let cache = previews.cache.borrow();
        stocks
            .iter()
            .filter(|stock| !cache.contains_key(&(subject.clone(), stock.sha256.clone())))
            .cloned()
            .collect()
    };
    if missing.is_empty() {
        if previews.job.borrow().is_none() {
            previews.stop();
        }
        return;
    }
    let report = editor.develop.render_report();
    let mosaic = editor.develop.mosaic();
    if mosaic.is_none() && report.opened && report.settled {
        // Open but with no mosaic to render from (or a stand-in for
        // tests): nothing to wait for.
        publish(&app, previews, &[], None, None);
        return previews.stop();
    }
    previews.pending.set(mosaic.is_some());
    let Some(mosaic) = mosaic else { return };
    if previews.job.borrow().is_some() || !report.settled || since.elapsed() < QUIET {
        return;
    }
    let cancel = Arc::new(AtomicBool::new(false));
    let (sender, results) = mpsc::channel();
    let worker_cancel = Arc::clone(&cancel);
    let started = std::thread::Builder::new()
        .name("film-previews".into())
        .spawn(move || {
            crate::export::lower_priority();
            for stock in missing {
                if worker_cancel.load(Ordering::Acquire) {
                    break;
                }
                let pixels = render(
                    &store,
                    &mosaic,
                    &settings,
                    current.as_ref(),
                    &stock,
                    &worker_cancel,
                );
                if worker_cancel.load(Ordering::Acquire)
                    || sender.send((stock.sha256, pixels)).is_err()
                {
                    break;
                }
            }
        });
    match started {
        Ok(_) => {
            *previews.job.borrow_mut() = Some(Job {
                subject,
                cancel,
                results,
            });
        }
        Err(error) => {
            eprintln!("photo-workflow warning: film previews: {error}");
            previews.stop();
        }
    }
}

/// Moves finished previews into the cache, and ends a job with no more to
/// send.
fn take_results(previews: &Previews) {
    let mut job = previews.job.borrow_mut();
    let Some(running) = job.as_ref() else { return };
    loop {
        match running.results.try_recv() {
            Ok((stock, pixels)) => {
                let image = pixels.map(|(width, height, rgb)| {
                    Image::from_rgb8(SharedPixelBuffer::<Rgb8Pixel>::clone_from_slice(
                        &rgb, width, height,
                    ))
                });
                let mut cache = previews.cache.borrow_mut();
                if cache.len() >= CACHE {
                    cache.retain(|(subject, _), _| *subject == running.subject);
                }
                cache.insert((running.subject.clone(), stock), image);
                previews.rendered.set(previews.rendered.get() + 1);
            }
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                job.take();
                return;
            }
        }
    }
}

/// The look a stock's preview shows, and so the look choosing that stock
/// applies: the current look on its own stock; otherwise the stock at its
/// usual paper, with the current look's table (when it is installed) and
/// settings.
pub fn preview_look(
    store: &FilmStore,
    current: Option<&FilmLook>,
    stock: &FilmData,
) -> Result<FilmLook, String> {
    if let Some(current) = current.filter(|look| look.stock.sha256 == stock.sha256) {
        return Ok(FilmLook {
            enabled: true,
            ..current.clone()
        });
    }
    let mut look = store
        .new_look(&stock.sha256)
        .map_err(|error| error.to_string())?;
    if let Some(current) = current {
        let mut source = current.clone();
        for control in super::CONTROLS {
            *(control.value)(&mut look) = *(control.value)(&mut source);
        }
        if current.table.sha256 != look.table.sha256 {
            let mut with_table = look.clone();
            if store
                .set_table(&mut with_table, &current.table.sha256)
                .is_ok()
            {
                look = with_table;
            }
        }
    }
    Ok(look)
}

fn render(
    store: &FilmStore,
    mosaic: &MosaicSource,
    settings: &DevelopSettings,
    current: Option<&FilmLook>,
    stock: &FilmData,
    cancel: &AtomicBool,
) -> Pixels {
    let rendered = (|| -> Result<_, String> {
        let look = preview_look(store, current, stock)?;
        if store.status(&look) != FilmStatus::Ready {
            return Err(format!("{} cannot render here", stock.name));
        }
        let mut settings = settings.clone();
        settings.adjustments.film = Some(look);
        let request = RenderRequest {
            long_edge: Some(SIZE),
            ..RenderRequest::for_settings(&settings).map_err(|error| error.to_string())?
        };
        let control = RenderControl {
            workers: NonZeroUsize::new(1),
            cancel: Some(cancel),
            worker_start: Some(crate::export::lower_priority),
        };
        render_source(mosaic, &request, SourceScale::Binned, &control)
            .map_err(|error| error.to_string())
    })();
    match rendered {
        Ok(rendered) => Some((
            rendered.dimensions.width(),
            rendered.dimensions.height(),
            rendered.rgb,
        )),
        Err(error) => {
            if !cancel.load(Ordering::Acquire) {
                eprintln!("photo-workflow warning: film preview: {error}");
            }
            None
        }
    }
}

/// Sets the panel's previews when what they show changed.
fn publish(
    app: &AppWindow,
    previews: &Previews,
    stocks: &[FilmData],
    subject: Option<&Subject>,
    current: Option<&FilmLook>,
) {
    let cache = previews.cache.borrow();
    let cells: Vec<(FilmData, Option<&Option<Image>>, bool)> = subject
        .map(|subject| {
            stocks
                .iter()
                .map(|stock| {
                    let cached = cache.get(&(subject.clone(), stock.sha256.clone()));
                    let selected = current.is_some_and(|look| look.stock.sha256 == stock.sha256);
                    (stock.clone(), cached, selected)
                })
                .collect()
        })
        .unwrap_or_default();
    let shown: Vec<(String, Shown, bool)> = cells
        .iter()
        .map(|(stock, cached, selected)| {
            let state = match cached {
                None => Shown::Pending,
                Some(Some(_)) => Shown::Ready,
                Some(None) => Shown::Failed,
            };
            (stock.sha256.clone(), state, *selected)
        })
        .collect();
    if *previews.shown.borrow() == shown {
        return;
    }
    let cell = |(stock, cached, selected): &(FilmData, Option<&Option<Image>>, bool)| FilmPreview {
        id: stock.sha256.clone().into(),
        name: stock.name.clone().into(),
        image: cached.cloned().flatten().unwrap_or_default(),
        ready: cached.is_some(),
        selected: *selected,
    };
    let rows: Vec<FilmPreview> = cells.iter().map(cell).collect();
    app.global::<FilmState>()
        .set_previews(Rc::new(VecModel::from(rows)).into());
    *previews.shown.borrow_mut() = shown;
}

/// The previews for `ui.inspect`: each stock's state, whether the panel is
/// still making them (`busy`: rendering or about to; `running`: a job is
/// rendering), and how many were rendered and jobs stopped early.
pub fn inspect(previews: &Previews) -> Value {
    let stocks: Vec<Value> = previews
        .shown
        .borrow()
        .iter()
        .map(|(sha256, state, selected)| {
            json!({
                "sha256": sha256,
                "state": match state {
                    Shown::Pending => "pending",
                    Shown::Ready => "ready",
                    Shown::Failed => "failed",
                },
                "selected": selected,
            })
        })
        .collect();
    json!({
        "shown": previews.visible.get(),
        "stocks": stocks,
        "busy": previews.busy(),
        "running": previews.job.borrow().is_some(),
        "rendered": previews.rendered.get(),
        "cancelled": previews.cancelled.get(),
    })
}
