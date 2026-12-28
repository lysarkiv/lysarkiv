//! The Archive sidebar's disclosure carets and section breaks (#314): a
//! caret in the current row's on-selected ink and the text's ink elsewhere,
//! clickable over the row's full height; a hairline and a gap above
//! FOLDERS, COLLECTIONS and KEYWORDS, in Graphite and Warm, with Larger
//! Text, on a 13" screen; section headings bright while open and darker
//! while collapsed, as Develop's (#378).

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use slint::ComponentHandle;

use super::{Harness, wait_for_grid};
use crate::control::widgets;
use crate::library::{self, LibraryController};
use crate::{LibraryMetrics, Metrics, Palette, install_library};

const SECTIONS: [&str; 4] = ["catalog", "folders", "collections", "keywords"];
/// The pixel checks draw at a Retina scale, as the screenshots.
const SCALE: f32 = 2.0;

fn link(from: &Path, to: &Path) {
    std::fs::create_dir_all(to.parent().expect("parent")).expect("folder");
    if std::fs::hard_link(from, to).is_err() {
        std::fs::copy(from, to).expect("copy fixture");
    }
}

fn rows(library: &LibraryController) -> Vec<Value> {
    library.inspect_collections()["sidebar"]["rows"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

fn row(library: &LibraryController, kind: &str, name: &str) -> Option<Value> {
    rows(library)
        .into_iter()
        .find(|row| row["kind"] == kind && row["name"] == name)
}

fn drain_until(
    ui: &mut Harness,
    library: &RefCell<LibraryController>,
    what: &str,
    done: impl Fn(&LibraryController) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        library.borrow_mut().drain();
        ui.render();
        if done(&library.borrow()) {
            return;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn rgb(color: slint::Color) -> (u8, u8, u8) {
    (color.red(), color.green(), color.blue())
}

fn distance(a: (u8, u8, u8), b: (u8, u8, u8)) -> u32 {
    let d = |x: u8, y: u8| u32::from(x.abs_diff(y));
    d(a.0, b.0) + d(a.1, b.1) + d(a.2, b.2)
}

/// The pixel in the caret's box (left of the row's name, at the row's
/// depth) closest to `ink`, and how far it is from it, at `SCALE`.
fn caret_ink(ui: &Harness, key: &str, depth: f32, ink: (u8, u8, u8)) -> u32 {
    let metrics = ui.app.global::<LibraryMetrics>();
    let row = widgets::find(&ui.app, &format!("sidebar.{key}")).expect("row");
    let (left, top, _, height) = row.rect();
    let size = metrics.get_sidebar_caret_size();
    let x0 =
        left + ui.app.global::<Metrics>().get_space_sm() + depth * metrics.get_sidebar_indent();
    let y0 = top + height - metrics.get_sidebar_row_height() / 2.0 - size / 2.0;
    let physical = |logical: f32| (logical * SCALE) as u32;
    let mut best = u32::MAX;
    for y in physical(y0)..physical(y0 + size) {
        for x in physical(x0)..physical(x0 + size) {
            best = best.min(distance(ui.pixel(x, y), ink));
        }
    }
    best
}

/// How close section heading `section`'s row (below its gap) comes to
/// `ink`, at `SCALE`.
fn heading_ink(ui: &Harness, section: &str, ink: (u8, u8, u8)) -> u32 {
    let heading = widgets::find(&ui.app, &format!("sidebar.section.{section}")).expect("heading");
    let (left, top, width, height) = heading.rect();
    let row_top = top + height - ui.app.global::<LibraryMetrics>().get_sidebar_row_height();
    let physical = |logical: f32| (logical * SCALE) as u32;
    let mut best = u32::MAX;
    for y in physical(row_top)..physical(top + height) {
        for x in physical(left)..physical(left + width) {
            best = best.min(distance(ui.pixel(x, y), ink));
        }
    }
    best
}

#[test]
fn sidebar_carets_read_and_sections_stand_apart_in_both_themes() {
    require_raw_fixtures!([
        "fujifilm-gfx-50r-iso100-compressed.raf",
        "fujifilm-x-pro2-iso500-compressed.raf"
    ]);
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/raw");
    let workspace =
        std::env::temp_dir().join(format!("desktop-sidebar-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    // photos/Rome/{gfx, Day 2/x-pro2}: Rome is current, and expandable.
    let rome = workspace.join("photos").join("Rome");
    link(
        &fixtures.join("fujifilm-gfx-50r-iso100-compressed.raf"),
        &rome.join("gfx.raf"),
    );
    link(
        &fixtures.join("fujifilm-x-pro2-iso500-compressed.raf"),
        &rome.join("Day 2").join("x-pro2.raf"),
    );
    let catalog = workspace.join("catalog.sqlite3");
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };

    let mut ui = Harness::start(&catalog);
    ui.resize(1440, 891);
    let library = super::test_library(&ui, paths);
    library.borrow_mut().set_caps_lock_probe(|| false);
    let _installed = install_library(&ui.app, &library, &ui.editor);
    let app = ui.app.clone_strong();
    let commands = Rc::clone(&ui.editor.commands);
    let run = |id: &str, params: Value| commands.execute(id, &params).expect(id);

    run("library.open_folder", json!({ "path": rome }));
    wait_for_grid(&mut ui, &library, 2);
    // A collection and a keyword, so all four sections have rows.
    run("library.select", json!({ "index": 0 }));
    run(
        "library.collection.new",
        json!({ "name": "Selects", "add": "selection" }),
    );
    run(
        "library.keyword.assign",
        json!({ "keywords": "Places > Rome" }),
    );
    drain_until(&mut ui, &library, "Rome current and open", |library| {
        row(library, "folder", "Rome")
            .is_some_and(|row| row["current"] == true && row["expanded"] == true)
            && row(library, "folder", "Day 2").is_some()
            && row(library, "collection", "Selects").is_some()
            && row(library, "keyword", "Places").is_some()
    });
    let rome_row = row(&library.borrow(), "folder", "Rome").expect("Rome");
    let rome_key = rome_row["key"].as_str().expect("key").to_owned();
    let rome_depth = rome_row["depth"].as_f64().expect("depth") as f32;
    let places_row = row(&library.borrow(), "keyword", "Places").expect("Places");
    let places_key = places_row["key"].as_str().expect("key").to_owned();
    let places_depth = places_row["depth"].as_f64().expect("depth") as f32;
    assert_eq!(places_row["expanded"], true, "{places_row}");
    assert_eq!(places_row["current"], false, "{places_row}");

    let modes = [
        ("graphite", false),
        ("warm", false),
        ("warm", true),
        ("graphite", true),
    ];
    let set_mode = |ui: &mut Harness, theme: &str, larger: bool| {
        run("appearance.theme", json!({ "name": theme }));
        run("appearance.larger_text", json!({ "enabled": larger }));
        ui.render();
        format!("{theme}{}", if larger { " larger" } else { "" })
    };

    // On a 13" MacBook (1440x891): CATALOG at the top as before, and each
    // heading after it taller by the gap; every heading fits.
    for (theme, larger) in modes {
        let stage = set_mode(&mut ui, theme, larger);
        let metrics = app.global::<LibraryMetrics>();
        let row_height = metrics.get_sidebar_row_height();
        let gap = metrics.get_sidebar_section_gap();
        assert!(gap >= 8.0, "{stage}: a clear gap, {gap}");
        let mut tops = Vec::new();
        for (index, section) in SECTIONS.iter().enumerate() {
            let heading = widgets::find(&app, &format!("sidebar.section.{section}"))
                .unwrap_or_else(|error| panic!("{stage}: {error}"));
            let (left, top, width, height) = heading.rect();
            let expected = if index == 0 {
                row_height
            } else {
                row_height + gap
            };
            assert_eq!(height, expected, "{stage}: {section}'s height");
            assert!(
                left >= 0.0 && top >= 0.0 && left + width <= 1440.0 && top + height <= 891.0,
                "{stage}: {section} at {left} {top} {width} {height} fits 1440x891"
            );
            tops.push(top);
        }
        assert!(tops.windows(2).all(|pair| pair[0] < pair[1]), "{tops:?}");
        let rows = widgets::list(&app)
            .into_iter()
            .filter(|widget| widget.id.starts_with("sidebar."))
            .count();
        assert!(rows >= 10, "{stage}: {rows} sidebar widgets");
    }

    // At Retina scale: a hairline in each gap, and the carets' ink. Rome
    // is current, Places is not.
    ui.set_scale(SCALE);
    for (theme, larger) in modes {
        let stage = set_mode(&mut ui, theme, larger);
        let metrics = app.global::<LibraryMetrics>();
        let divider_width = app.global::<Metrics>().get_divider_width();
        let palette = app.global::<Palette>();
        let gap = metrics.get_sidebar_section_gap();
        let border = rgb(palette.get_border());
        for section in &SECTIONS[1..] {
            let heading = widgets::find(&app, &format!("sidebar.section.{section}"))
                .unwrap_or_else(|error| panic!("{stage}: {error}"));
            let (left, top, width, _) = heading.rect();
            let rule_y = top + gap - metrics.get_sidebar_rule_inset() - divider_width;
            let x = ((left + width / 2.0) * SCALE) as u32;
            let rule = ui.pixel(x, (rule_y * SCALE) as u32);
            let above = ui.pixel(x, ((top + 1.0) * SCALE) as u32);
            assert!(
                distance(rule, border) < 8 && distance(above, border) > 8,
                "{stage}: {section}'s hairline {rule:?}, gap {above:?}, border {border:?}"
            );
        }
        let on_selected = rgb(palette.get_on_selected());
        let text = rgb(palette.get_text());
        let current = caret_ink(&ui, &rome_key, rome_depth, on_selected);
        assert!(
            current < 40,
            "{stage}: Rome's caret is on-selected, off by {current}"
        );
        let other = caret_ink(&ui, &places_key, places_depth, text);
        assert!(
            other < 40,
            "{stage}: Places's caret is the text's ink, off by {other}"
        );
        let open = heading_ink(&ui, "folders", rgb(palette.get_heading_open()));
        assert!(
            open < 40,
            "{stage}: open FOLDERS is heading-open, off by {open}"
        );
        ui.snapshot(&format!(
            "sidebar-{theme}{}",
            if larger { "-larger" } else { "" }
        ));
    }
    run("appearance.theme", json!({ "name": "graphite" }));
    run("appearance.larger_text", json!({ "enabled": false }));
    ui.render();

    // The caret's column takes a click over the row's full height: at its
    // top and bottom edges it folds Rome away and opens it again.
    let caret_point = |fy: f32| {
        let metrics = app.global::<LibraryMetrics>();
        let row = widgets::find(&app, &format!("sidebar.{rome_key}")).expect("Rome's row");
        let (left, top, _, height) = row.rect();
        let x = left
            + app.global::<Metrics>().get_space_sm()
            + rome_depth * metrics.get_sidebar_indent()
            + metrics.get_sidebar_caret_size() / 2.0;
        (x, top + 1.0 + fy * (height - 2.0))
    };
    let expanded = |library: &RefCell<LibraryController>| {
        row(&library.borrow(), "folder", "Rome").expect("Rome")["expanded"] == true
    };
    for fy in [0.0, 1.0] {
        let (x, y) = caret_point(fy);
        ui.click(x, y);
        ui.render();
        assert!(
            !expanded(&library),
            "a click at {fy} of the caret's height folds"
        );
        assert!(row(&library.borrow(), "folder", "Day 2").is_none());
        let (x, y) = caret_point(fy);
        ui.click(x, y);
        ui.render();
        assert!(expanded(&library), "and opens");
        assert_eq!(
            row(&library.borrow(), "folder", "Rome").expect("Rome")["current"],
            true,
            "the caret only folds; Rome stays the source"
        );
    }

    // A heading's gap is not part of its click target: a click on the
    // hairline leaves FOLDERS open, one on its row folds it.
    let sections_open = |library: &RefCell<LibraryController>| {
        library.borrow().inspect_collections()["sidebar"]["sections"]["folders"] == true
    };
    let heading = widgets::find(&app, "sidebar.section.folders").expect("FOLDERS");
    let (left, top, width, height) = heading.rect();
    let gap = app
        .global::<crate::LibraryMetrics>()
        .get_sidebar_section_gap();
    ui.click(left + width / 2.0, top + gap / 2.0);
    ui.render();
    assert!(sections_open(&library), "the gap is not the heading");
    ui.click(left + width / 2.0, top + height - 2.0);
    ui.render();
    assert!(!sections_open(&library), "its row folds it");
    // Folded, and the pointer away, its heading is the darker grey.
    ui.dispatch(slint::platform::WindowEvent::PointerMoved {
        position: slint::LogicalPosition::new(1000.0, 500.0),
    });
    ui.render();
    let palette = app.global::<Palette>();
    let closed = heading_ink(&ui, "folders", rgb(palette.get_heading_closed()));
    let open = heading_ink(&ui, "folders", rgb(palette.get_heading_open()));
    assert!(
        closed < 40 && open > 90,
        "folded FOLDERS is heading-closed (off by {closed}), nothing heading-open ({open})"
    );
    let heading = widgets::find(&app, "sidebar.section.folders").expect("FOLDERS");
    let (_, top, _, height) = heading.rect();
    ui.click(left + width / 2.0, top + height - 2.0);
    ui.render();
    assert!(sections_open(&library));

    let problems = widgets::unlabelled(&app);
    assert!(problems.is_empty(), "{problems:#?}");

    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}
