use std::collections::BTreeSet;
use std::rc::Rc;

use serde_json::{Value, json};
use slint::{ComponentHandle, Model};

use develop_settings::film::FilmLook;
use film_model::data::profile::{ChannelModel, Polarity, ProfileInfo, StockUse};

use super::AtOnce;
use super::store::BrowserStock;
use crate::{AppWindow, Editor, FilmBrowserRow, FilmBrowserState};

const FAVOURITES: &str = "favourites";

thread_local! {
    /// With Show each film once on, the ids of every copy of each shown
    /// film, by the shown row's id, so a star acts on the film as a whole.
    static COPIES: std::cell::RefCell<std::collections::HashMap<String, Vec<String>>> =
        Default::default();
}

/// The ids a star on the row `id` stands for: `id` and, with Show each
/// film once on, the hidden copies of the same film in other packs.
pub(crate) fn copies(id: &str) -> Vec<String> {
    COPIES
        .with(|copies| copies.borrow().get(id).cloned())
        .unwrap_or_else(|| vec![id.to_owned()])
}

/// How the film list is ordered (Settings, Develop, Sort films).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum FilmSort {
    /// Grouped by pack, in the pack's own order.
    #[default]
    Pack,
    /// Grouped by pack, by name.
    Name,
    /// Grouped by film type, by name (#527).
    Type,
}

impl FilmSort {
    pub(crate) const NAMES: &[&str] = &["pack", "name", "type"];

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Pack => "pack",
            Self::Name => "name",
            Self::Type => "type",
        }
    }

    pub(crate) fn parse(name: &str) -> Option<Self> {
        match name {
            "pack" => Some(Self::Pack),
            "name" => Some(Self::Name),
            "type" => Some(Self::Type),
            _ => None,
        }
    }
}

/// How choosing a film, changing its output or turning Film on sets the
/// film's exposure (Settings > Develop > Film exposure).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum FilmExposure {
    /// A slide's Camera exposure as a light meter set to the film's rated
    /// speed gives it (render-core's `MatchFrame::metered`); negatives,
    /// black and white films and prints are matched.
    #[default]
    Meter,
    /// The film about as bright as the photo (`MatchFrame::matched`).
    Match,
    /// The exposure stays as it is.
    Off,
}

impl FilmExposure {
    pub(crate) const NAMES: &[&str] = &["meter", "match", "off"];

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Meter => "meter",
            Self::Match => "match",
            Self::Off => "off",
        }
    }

    pub(crate) fn parse(name: &str) -> Option<Self> {
        match name {
            "meter" => Some(Self::Meter),
            "match" => Some(Self::Match),
            "off" => Some(Self::Off),
            _ => None,
        }
    }
}

/// The group a film goes in when the list is sorted by type (#527). It
/// follows the film alone, not the output (scanned or printed). Cine
/// stocks have their own group, whatever their colour or polarity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FilmType {
    ColourNegative,
    ColourSlide,
    BwNegative,
    BwSlide,
    Cine,
}

impl FilmType {
    /// In the order the groups show.
    const ALL: [Self; 5] = [
        Self::ColourNegative,
        Self::ColourSlide,
        Self::BwNegative,
        Self::BwSlide,
        Self::Cine,
    ];

    pub(super) fn of(info: &ProfileInfo) -> Self {
        match (info.stock_use, info.channel_model, info.polarity) {
            (StockUse::Cine, _, _) => Self::Cine,
            (StockUse::Still, ChannelModel::Colour, Polarity::Negative) => Self::ColourNegative,
            (StockUse::Still, ChannelModel::Colour, Polarity::Positive) => Self::ColourSlide,
            (StockUse::Still, ChannelModel::Bw, Polarity::Negative) => Self::BwNegative,
            (StockUse::Still, ChannelModel::Bw, Polarity::Positive) => Self::BwSlide,
        }
    }

    fn id(self) -> &'static str {
        match self {
            Self::ColourNegative => "type:colour-negative",
            Self::ColourSlide => "type:colour-slide",
            Self::BwNegative => "type:bw-negative",
            Self::BwSlide => "type:bw-slide",
            Self::Cine => "type:cine",
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::ColourNegative => "Colour negative",
            Self::ColourSlide => "Colour slide",
            Self::BwNegative => "Black and white negative",
            Self::BwSlide => "Black and white slide",
            Self::Cine => "Cine",
        }
    }
}

pub(super) struct PackGroup {
    pub id: String,
    pub name: String,
    pub stocks: Vec<BrowserStock>,
}

/// How long a row must stay highlighted before a film not yet matched on
/// the photo is matched and previewed: holding an arrow key or sweeping the
/// pointer down the list matches only the row it stops on. Until then the
/// row shows at the exposure last matched on the photo for its route, or,
/// before any match there, the photo stays as it is.
pub(crate) const MATCH_DELAY: std::time::Duration = std::time::Duration::from_millis(150);

#[derive(Default)]
pub(crate) struct Browser {
    packs: Vec<PackGroup>,
    /// Matches and previews a row once it has stayed put ([`MATCH_DELAY`]).
    settle: slint::Timer,
    /// What `settle` will preview, and the state it was asked in.
    pending: Option<Pending>,
    editor: std::rc::Weak<Editor>,
}

/// A preview waiting for its match.
struct Pending {
    stock: String,
    /// The photo and its settings (committed, and shown) when the row was
    /// previewed. An undo, another edit or another photo in the meantime
    /// leaves the match unwanted.
    state: State,
}

#[derive(PartialEq)]
struct State {
    photo: Option<std::path::PathBuf>,
    committed: develop_settings::DevelopSettings,
    live: develop_settings::DevelopSettings,
}

impl State {
    fn now(editor: &Editor) -> Self {
        let edits = editor.edits.borrow();
        let document = edits.document();
        Self {
            photo: editor.develop.path(),
            committed: document.committed().clone(),
            live: document.live().clone(),
        }
    }
}

fn row(app: &AppWindow, index: i32) -> Option<FilmBrowserRow> {
    app.global::<FilmBrowserState>()
        .get_rows()
        .row_data(usize::try_from(index).ok()?)
}

pub(crate) fn publish(app: &AppWindow, editor: &Editor) {
    editor.film_browser.borrow_mut().packs = editor.films.borrow().browser_groups();
    refresh(app, editor);
}

fn refresh(app: &AppWindow, editor: &Editor) {
    let browser = editor.film_browser.borrow();
    let state = app.global::<FilmBrowserState>();
    let old = row(app, state.get_highlighted());
    let query = state.get_filter().trim().to_lowercase();
    let favourites: BTreeSet<_> = state.get_favourites().iter().collect();
    let sort = FilmSort::parse(&state.get_sort()).unwrap_or_default();
    let sorted = sort != FilmSort::Pack;
    let collapsed: BTreeSet<_> = state.get_collapsed_groups().iter().collect();
    let mut rows = Vec::new();
    let mut add = |id: &str, name: &str, mut stocks: Vec<&BrowserStock>| {
        stocks.retain(|stock| stock.data.name.to_lowercase().contains(&query));
        if stocks.is_empty() {
            return;
        }
        if sorted {
            stocks.sort_by_cached_key(|stock| stock.data.name.to_lowercase());
        }
        let expanded = !query.is_empty() || !collapsed.contains(id);
        rows.push(FilmBrowserRow {
            group: id.into(),
            name: name.into(),
            expanded,
            count: stocks.len() as i32,
            ..Default::default()
        });
        if expanded {
            rows.extend(stocks.into_iter().map(|stock| FilmBrowserRow {
                group: id.into(),
                id: stock.id.as_str().into(),
                hash: stock.data.sha256.as_str().into(),
                name: stock.data.name.as_str().into(),
                note: stock.note.as_str().into(),
                favourite: favourites.contains(stock.id.as_str()),
                ..Default::default()
            }));
        }
    };
    // Settings, Develop, Show each film once: a film that more than one
    // pack has shows from one pack only.
    let kept: Option<BTreeSet<*const BrowserStock>> = state.get_distinct().then(|| {
        distinct(&browser.packs, &favourites)
            .into_iter()
            .map(std::ptr::from_ref)
            .collect()
    });
    COPIES.with(|copies| {
        let mut copies = copies.borrow_mut();
        copies.clear();
        let Some(kept) = &kept else { return };
        let mut by_hash = std::collections::HashMap::<&str, Vec<String>>::new();
        for stock in browser.packs.iter().flat_map(|pack| &pack.stocks) {
            by_hash
                .entry(stock.data.sha256.as_str())
                .or_default()
                .push(stock.id.clone());
        }
        for stock in browser.packs.iter().flat_map(|pack| &pack.stocks) {
            if kept.contains(&std::ptr::from_ref(stock)) {
                copies.insert(
                    stock.id.clone(),
                    by_hash[stock.data.sha256.as_str()].clone(),
                );
            }
        }
    });
    let shown = |stock: &&BrowserStock| {
        kept.as_ref()
            .is_none_or(|kept| kept.contains(&std::ptr::from_ref(*stock)))
    };
    let mut seen = BTreeSet::new();
    let starred = browser
        .packs
        .iter()
        .flat_map(|pack| &pack.stocks)
        .filter(shown)
        .filter(|stock| favourites.contains(stock.id.as_str()) && seen.insert(stock.id.as_str()))
        .collect();
    add(FAVOURITES, "Favourites", starred);
    if sort == FilmSort::Type {
        let stocks: Vec<_> = browser
            .packs
            .iter()
            .flat_map(|pack| &pack.stocks)
            .filter(shown)
            .collect();
        for kind in FilmType::ALL {
            let group = stocks.iter().copied().filter(|stock| stock.kind == kind);
            add(kind.id(), kind.name(), group.collect());
        }
    } else {
        for pack in &browser.packs {
            add(
                &pack.id,
                &pack.name,
                pack.stocks.iter().filter(shown).collect(),
            );
        }
    }
    let index = old
        .and_then(|old| {
            rows.iter()
                .position(|row| row.group == old.group && row.id == old.id)
                // The same film, now shown from another pack: in the same
                // group (by name or type), else in that pack's group. A
                // film unstarred in Favourites leaves it, so stays there.
                // A group just collapsed keeps the highlight on its header.
                .or_else(|| {
                    let collapsed = rows
                        .iter()
                        .any(|row| row.group == old.group && row.hash.is_empty() && !row.expanded);
                    if collapsed {
                        return None;
                    }
                    let same = |row: &FilmBrowserRow| !old.hash.is_empty() && row.hash == old.hash;
                    rows.iter()
                        .position(|row| row.group == old.group && same(row))
                        .or_else(|| {
                            (old.group != FAVOURITES).then(|| {
                                rows.iter()
                                    .position(|row| row.group != FAVOURITES && same(row))
                            })?
                        })
                })
                .or_else(|| {
                    rows.iter()
                        .position(|row| row.group == old.group && row.hash.is_empty())
                })
        })
        .map_or(-1, |index| index as i32);
    let current = state.get_rows();
    if current.row_count() == rows.len() {
        for (index, row) in rows.into_iter().enumerate() {
            if current.row_data(index).as_ref() != Some(&row) {
                current.set_row_data(index, row);
            }
        }
    } else {
        state.set_rows(super::model(rows));
    }
    state.set_highlighted(index);
}

/// Every film once, in pack order: a film in more than one pack with the
/// same data shows once, as a favourite if any of its copies is one.
fn distinct<'a>(
    packs: &'a [PackGroup],
    favourites: &BTreeSet<slint::SharedString>,
) -> Vec<&'a BrowserStock> {
    let mut stocks: Vec<&BrowserStock> = Vec::new();
    let mut seen = std::collections::HashMap::new();
    for stock in packs.iter().flat_map(|pack| &pack.stocks) {
        match seen.entry(stock.data.sha256.as_str()) {
            std::collections::hash_map::Entry::Vacant(entry) => {
                entry.insert(stocks.len());
                stocks.push(stock);
            }
            std::collections::hash_map::Entry::Occupied(entry) => {
                let kept = &mut stocks[*entry.get()];
                if !favourites.contains(kept.id.as_str()) && favourites.contains(stock.id.as_str())
                {
                    *kept = stock;
                }
            }
        }
    }
    stocks
}

pub(crate) fn end_preview(editor: &Editor) {
    stop_pending(editor);
    let change = editor.edits.borrow_mut().end_film_stock_preview();
    if change.needs_render() {
        editor.apply(Ok(change));
    }
}

pub(crate) fn cancel(app: &AppWindow, editor: &Editor) {
    let state = app.global::<FilmBrowserState>();
    state.set_highlighted(-1);
    state.set_filter("".into());
    end_preview(editor);
    refresh(app, editor);
    app.invoke_focus_current();
}

fn preview(app: &AppWindow, editor: &Editor, index: i32) {
    let Some(row) = row(app, index).filter(|row| !row.hash.is_empty()) else {
        end_preview(editor);
        return;
    };
    let current = editor
        .edits
        .borrow()
        .document()
        .committed()
        .adjustments
        .film
        .clone();
    let look = super::stock_look(&editor.films.borrow(), current.as_ref(), &row.hash);
    match look {
        Ok(look) => match super::chosen_at_once(editor, current.as_ref(), &look) {
            AtOnce::Matched(shown) => {
                stop_pending(editor);
                let change = editor.edits.borrow_mut().preview_film_stock(shown);
                editor.apply(Ok(change));
            }
            shown => {
                if let AtOnce::Estimate(estimate) = shown {
                    let change = editor.edits.borrow_mut().preview_film_stock(estimate);
                    editor.apply(Ok(change));
                }
                let state = State::now(editor);
                let mut browser = editor.film_browser.borrow_mut();
                browser.pending = Some(Pending {
                    stock: row.hash.to_string(),
                    state,
                });
                let weak = browser.editor.clone();
                browser
                    .settle
                    .start(slint::TimerMode::SingleShot, MATCH_DELAY, move || {
                        if let Some(editor) = weak.upgrade() {
                            settle(&editor, current.as_ref(), look.clone());
                        }
                    });
            }
        },
        Err(error) => {
            end_preview(editor);
            crate::help::show_problem(app, &error);
        }
    }
}

/// Matches `look` ([`super::chosen`]) and previews it, if its row is
/// still the one waiting and nothing else has changed since.
fn settle(editor: &Editor, current: Option<&FilmLook>, look: FilmLook) {
    let Some(waiting) = editor.film_browser.borrow_mut().pending.take() else {
        return;
    };
    if waiting.stock != look.stock.sha256 || waiting.state != State::now(editor) {
        return;
    }
    let matched = super::chosen(editor, current, look);
    let change = editor.edits.borrow_mut().preview_film_stock(matched);
    editor.apply(Ok(change));
}

fn stop_pending(editor: &Editor) {
    let mut browser = editor.film_browser.borrow_mut();
    browser.pending = None;
    browser.settle.stop();
}

fn expand(app: &AppWindow, editor: &Editor, row: &FilmBrowserRow, expanded: bool) {
    let state = app.global::<FilmBrowserState>();
    if !state.get_filter().trim().is_empty() {
        return;
    }
    end_preview(editor);
    // Kept with the panels (layout.rs), which refreshes the list.
    if let Err(error) = editor.commands.execute(
        "develop.film.group",
        &json!({"group": row.group.as_str(), "expanded": expanded}),
    ) {
        crate::help::show_problem(app, &error.to_string());
    }
}

fn activate(app: &AppWindow, editor: &Editor, index: i32) {
    let Some(row) = row(app, index) else {
        end_preview(editor);
        app.invoke_focus_current();
        return;
    };
    if row.hash.is_empty() {
        expand(app, editor, &row, !row.expanded);
    } else {
        stop_pending(editor);
        if let Err(error) = editor
            .commands
            .execute("develop.film.stock", &json!({"sha256": row.hash.as_str()}))
        {
            crate::help::show_problem(app, &error.to_string());
        }
        app.invoke_focus_current();
    }
}

fn callback<A>(
    editor: &Rc<Editor>,
    action: impl Fn(&AppWindow, &Editor, A) + 'static,
) -> impl Fn(A) + 'static {
    let weak = Rc::downgrade(editor);
    move |arg| {
        if let Some(editor) = weak.upgrade()
            && let Some(app) = editor.app.upgrade()
        {
            action(&app, &editor, arg);
        }
    }
}

pub(crate) fn install(app: &AppWindow, editor: &Rc<Editor>) {
    editor.film_browser.borrow_mut().editor = Rc::downgrade(editor);
    let state = app.global::<FilmBrowserState>();
    let refresh_rows = callback(editor, |app, editor, ()| refresh(app, editor));
    state.on_refresh(move || refresh_rows(()));
    let hide = callback(editor, |_, editor, ()| end_preview(editor));
    state.on_left(move || hide(()));
    let escape = callback(editor, |app, editor, ()| cancel(app, editor));
    state.on_escape(move || escape(()));
    state.on_hovered(callback(editor, preview));
    state.on_activate(callback(editor, activate));
    let accept = callback(editor, |app, editor, ()| {
        activate(
            app,
            editor,
            app.global::<FilmBrowserState>().get_highlighted(),
        );
    });
    state.on_accept(move || accept(()));
    state.on_step(callback(editor, |app, editor, delta: i32| {
        let state = app.global::<FilmBrowserState>();
        let count = state.get_rows().row_count() as i32;
        if count == 0 {
            return;
        }
        let current = state.get_highlighted();
        let next = if current < 0 && delta < 0 {
            count - 1
        } else {
            (current + delta).clamp(0, count - 1)
        };
        state.set_highlighted(next);
        preview(app, editor, next);
    }));
    state.on_expand(callback(editor, |app, editor, open: bool| {
        if let Some(row) = row(app, app.global::<FilmBrowserState>().get_highlighted())
            && (row.hash.is_empty() || !open)
        {
            expand(app, editor, &row, open);
        }
    }));
    state.on_filter_edited(callback(editor, |app, editor, filter| {
        let state = app.global::<FilmBrowserState>();
        state.set_filter(filter);
        state.set_highlighted(-1);
        state.set_scroll_position(0.0);
        end_preview(editor);
        refresh(app, editor);
    }));
}

pub(super) fn inspect(app: &AppWindow) -> Value {
    let state = app.global::<FilmBrowserState>();
    json!({
        "filter": state.get_filter().as_str(),
        "sort": state.get_sort().as_str(),
        "distinct": state.get_distinct(),
        "height": state.get_list_height(),
        "highlighted": state.get_highlighted(),
        "previewing": state.get_previewing(),
        "rows": state.get_rows().iter().map(|row| json!({
            "group": row.group.as_str(),
            "name": row.name.as_str(),
            "id": row.id.as_str(),
            "sha256": row.hash.as_str(),
            "note": row.note.as_str(),
            "expanded": row.expanded,
            "favourite": row.favourite,
        })).collect::<Vec<_>>(),
    })
}
