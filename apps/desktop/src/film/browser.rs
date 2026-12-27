use std::collections::BTreeSet;
use std::rc::Rc;

use serde_json::{Value, json};
use slint::{ComponentHandle, Model};

use develop_settings::film::FilmLook;

use super::AtOnce;
use super::store::BrowserStock;
use crate::{AppWindow, Editor, FilmBrowserRow, FilmBrowserState};

const FAVOURITES: &str = "favourites";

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
    collapsed: BTreeSet<String>,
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
    let sorted = state.get_sort_by_name();
    let mut rows = Vec::new();
    let mut add = |id: &str, name: &str, mut stocks: Vec<&BrowserStock>| {
        stocks.retain(|stock| stock.data.name.to_lowercase().contains(&query));
        if stocks.is_empty() {
            return;
        }
        if sorted {
            stocks.sort_by_cached_key(|stock| stock.data.name.to_lowercase());
        }
        let expanded = !query.is_empty() || !browser.collapsed.contains(id);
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
    let mut seen = BTreeSet::new();
    let starred = browser
        .packs
        .iter()
        .flat_map(|pack| &pack.stocks)
        .filter(|stock| favourites.contains(stock.id.as_str()) && seen.insert(stock.id.as_str()))
        .collect();
    add(FAVOURITES, "Favourites", starred);
    for pack in &browser.packs {
        add(&pack.id, &pack.name, pack.stocks.iter().collect());
    }
    let index = old
        .and_then(|old| {
            rows.iter()
                .position(|row| row.group == old.group && row.id == old.id)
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
    let mut browser = editor.film_browser.borrow_mut();
    if expanded {
        browser.collapsed.remove(row.group.as_str());
    } else {
        browser.collapsed.insert(row.group.to_string());
    }
    drop(browser);
    refresh(app, editor);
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
        "sort": if state.get_sort_by_name() { "name" } else { "pack" },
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
