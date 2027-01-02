use super::*;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::io::Read;

fn extra_pack(root: &Path, starter: &Path, version: &str) -> PathBuf {
    let path = root.join(format!("extra-{version}"));
    std::fs::create_dir_all(path.join("profiles")).unwrap();
    let mut zip = zip::ZipArchive::new(std::fs::File::open(starter).unwrap()).unwrap();
    let mut read = |suffix: &str| {
        let name = zip
            .file_names()
            .map(|name| name.unwrap().into_owned())
            .find(|name| name.ends_with(suffix))
            .unwrap();
        let mut bytes = Vec::new();
        zip.by_name(&name).unwrap().read_to_end(&mut bytes).unwrap();
        bytes
    };
    let manifest: toml::Value =
        toml::from_str(&String::from_utf8(read("/pack.toml")).unwrap()).unwrap();
    let mut sources = String::from("format = 1\n");
    let mut add = |file: &str, bytes: &[u8]| {
        std::fs::write(path.join(file), bytes).unwrap();
        sources.push_str(&format!(
            "\n[[file]]\npath = \"{file}\"\nsha256 = \"{:x}\"\n",
            Sha256::digest(bytes)
        ));
    };
    add("pack.toml", format!(
        "format = 1\nid = \"extra\"\nversion = \"{version}\"\nname = \"Extra films\"\nmodel = {}\n",
        manifest["model"],
    ).as_bytes());
    // Deliberately not name order. The second pack shares the starter's table.
    for name in ["kodak_gold_200", "kodak_ektar_100"] {
        let file = format!("profiles/{name}.json");
        add(&file, &read(&format!("/{file}")));
    }
    std::fs::write(path.join("SOURCES.toml"), sources).unwrap();
    path
}

#[test]
fn film_browser_filters_sorts_and_remembers_favourites_and_list_height() {
    let Some(starter) = lysarkiv_env::var_os("LYSARKIV_FILM_PACK") else {
        assert_ne!(std::env::var("FILM_MODEL_REQUIRE_DATA").as_deref(), Ok("1"));
        return;
    };
    let workspace = tempfile::tempdir().unwrap();
    let root = workspace.path();
    let catalog = root.join("archive.sqlite3");
    let source = root.join("photo.pef");
    std::fs::write(&source, b"raw").unwrap();
    let starter = Path::new(&starter);
    let extra = extra_pack(root, starter, "1.0.0");
    let mut ui = Harness::new(&catalog, &source);
    layout::install(&ui.app, &ui.editor.commands, Some(&catalog), || {});
    ui.editor.set_data_root(Some(root));
    let commands = Rc::clone(&ui.editor.commands);
    let run = |id, params| commands.execute(id, &params).expect(id);
    run("film.pack.install", json!({"path": starter}));
    run("film.pack.install", json!({"path": extra}));
    run("develop.panel.move", json!({"section": "film", "to": 0}));
    run(
        "develop.section",
        json!({"section": "film", "expanded": true}),
    );
    ui.render();
    let app = ui.app.clone_strong();
    let film = app.global::<FilmBrowserState>();
    let names = |group| {
        film.get_rows()
            .iter()
            .filter(|row| row.group == group && !row.hash.is_empty())
            .map(|row| row.name.to_string())
            .collect::<Vec<_>>()
    };
    // Show each film once is on: the films both packs have show from
    // the first pack only.
    assert!(film.get_distinct());
    assert_eq!(
        names("pack:extra-1.0.0"),
        ["Kodak Gold 200", "Kodak Ektar 100"]
    );
    let starter_names = names("pack:starter-1.0.0");
    assert_eq!(starter_names.len(), 3, "{starter_names:?}");
    assert!(!starter_names.iter().any(|name| name == "Kodak Gold 200"));

    run("app.settings", json!({"shown": true}));
    click_widget(&mut ui, "settings.nav.develop");
    click_widget(&mut ui, "settings.develop.film-distinct");
    assert!(!film.get_distinct());
    click_widget(&mut ui, "settings.develop.film-sort.name");
    run("app.settings", json!({"shown": false}));
    ui.render();
    assert_eq!(
        names("pack:extra-1.0.0"),
        ["Kodak Ektar 100", "Kodak Gold 200"]
    );
    assert_eq!(names("pack:starter-1.0.0").len(), 5);
    click_widget(&mut ui, "develop.film.filter");
    type_text(&ui, "gold");
    ui.render();
    for pack in ["pack:starter-1.0.0", "pack:extra-1.0.0"] {
        assert_eq!(names(pack), ["Kodak Gold 200"]);
    }
    let extra_gold = film
        .get_rows()
        .iter()
        .position(|row| row.id == "extra/kodak_gold_200")
        .unwrap();
    click_widget(&mut ui, &format!("develop.film.menu.{extra_gold}"));
    let (pick, _) = popup_item(&ui, "Add to Favourites").expect("favourite action");
    ui.click(pick.x, pick.y);
    ui.render();
    assert_eq!(names("favourites"), ["Kodak Gold 200"]);
    assert_eq!(names("pack:extra-1.0.0"), ["Kodak Gold 200"]);

    click_widget(&mut ui, "develop.film.filter");
    for _ in "gold".chars() {
        ui.press_key(Key::Backspace);
    }
    assert_eq!(film.get_filter(), "");
    app.global::<PanelLayoutState>()
        .invoke_save_presets_height(176.0);
    scroll_panel_to(&mut ui, "develop.film.resize");
    drag_widget(&mut ui, "develop.film.resize", (0.0, -88.0), |_| {});
    let height = film.get_list_height();
    assert!(height > 0.0 && height < 264.0 && height != 176.0);

    // Sort by type (#527): one group per film type, by name. With Show
    // each film once off, a film both packs have shows twice.
    run("app.settings", json!({"shown": true}));
    click_widget(&mut ui, "settings.nav.develop");
    click_widget(&mut ui, "settings.develop.film-sort.type");
    run("app.settings", json!({"shown": false}));
    ui.render();
    assert_eq!(
        names("type:colour-negative"),
        [
            "Kodak Ektar 100",
            "Kodak Ektar 100",
            "Kodak Gold 200",
            "Kodak Gold 200",
            "Kodak Portra 400"
        ]
    );
    // On again: each film once, as the starred copy.
    run("app.settings", json!({"shown": true}));
    click_widget(&mut ui, "settings.nav.develop");
    click_widget(&mut ui, "settings.develop.film-distinct");
    assert!(film.get_distinct());
    ui.snapshot("film-sort-settings");
    run("app.settings", json!({"shown": false}));
    ui.render();
    let headers = || {
        film.get_rows()
            .iter()
            .filter(|row| row.hash.is_empty())
            .map(|row| (row.group.to_string(), row.expanded))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        headers(),
        [
            ("favourites".to_owned(), true),
            ("type:colour-negative".to_owned(), true),
            ("type:colour-slide".to_owned(), true),
            ("type:cine".to_owned(), true),
        ]
    );
    assert_eq!(
        names("type:colour-negative"),
        ["Kodak Ektar 100", "Kodak Gold 200", "Kodak Portra 400"]
    );
    let gold = film
        .get_rows()
        .iter()
        .find(|row| row.group == "type:colour-negative" && row.name == "Kodak Gold 200")
        .unwrap();
    assert_eq!(gold.id, "extra/kodak_gold_200");
    assert!(gold.favourite);

    // A star stands for every copy of the film. Starred in both packs,
    // one click on the shown row clears both.
    let gold_row = |group: &str| {
        film.get_rows()
            .iter()
            .position(|row| row.group == group && row.name == "Kodak Gold 200")
    };
    let mut star = |id: &str| {
        film.invoke_favourite(id.into());
        ui.render();
    };
    run("develop.film.distinct", json!({"enabled": false}));
    star("starter/kodak_gold_200");
    run("develop.film.distinct", json!({"enabled": true}));
    assert_eq!(names("favourites"), ["Kodak Gold 200"]);
    star("extra/kodak_gold_200");
    assert!(names("favourites").is_empty());
    assert!(!film.get_rows().iter().any(|row| row.favourite));
    // Starred in the second pack only, the row shows that copy. After
    // unstarring, it shows the first pack's copy and stays highlighted.
    star("starter/kodak_gold_200");
    let index = gold_row("type:colour-negative").unwrap();
    assert_eq!(
        film.get_rows().row_data(index).unwrap().id,
        "starter/kodak_gold_200"
    );
    film.set_highlighted(index as i32);
    star("starter/kodak_gold_200");
    let highlighted = film
        .get_rows()
        .row_data(film.get_highlighted() as usize)
        .unwrap();
    assert_eq!(highlighted.id, "extra/kodak_gold_200");
    assert!(!highlighted.favourite);
    // In Pack order the shown copy moves to the other pack's group, and
    // the highlight follows it there.
    run("develop.film.sort", json!({"order": "pack"}));
    star("starter/kodak_gold_200");
    let index = gold_row("pack:starter-1.0.0").unwrap();
    assert!(gold_row("pack:extra-1.0.0").is_none());
    film.set_highlighted(index as i32);
    star("starter/kodak_gold_200");
    let highlighted = film
        .get_rows()
        .row_data(film.get_highlighted() as usize)
        .unwrap();
    assert_eq!(highlighted.group, "pack:extra-1.0.0");
    assert_eq!(highlighted.id, "extra/kodak_gold_200");
    film.set_highlighted(-1);
    star("extra/kodak_gold_200");
    // Each pack showing its own copy, Left collapses the highlighted
    // film's group and the highlight stays on its header.
    run("develop.film.distinct", json!({"enabled": false}));
    ui.render();
    click_widget(&mut ui, "develop.film.filter");
    film.set_highlighted(gold_row("pack:extra-1.0.0").unwrap() as i32);
    ui.press_key(Key::LeftArrow);
    ui.render();
    let highlighted = film
        .get_rows()
        .row_data(film.get_highlighted() as usize)
        .unwrap();
    assert_eq!(highlighted.group, "pack:extra-1.0.0");
    assert!(highlighted.hash.is_empty() && !highlighted.expanded);
    assert!(gold_row("pack:starter-1.0.0").is_some());
    film.set_highlighted(-1);
    run(
        "develop.film.group",
        json!({"group": "pack:extra-1.0.0", "expanded": true}),
    );
    run("develop.film.distinct", json!({"enabled": true}));
    run("develop.film.sort", json!({"order": "type"}));
    ui.render();
    assert_eq!(names("favourites"), ["Kodak Gold 200"]);
    assert_eq!(names("type:colour-slide"), ["Fujifilm Provia 100F"]);
    assert_eq!(names("type:cine"), ["Kodak Double-X Negative Film 5222"]);
    film.set_list_height(0.0);
    ui.render();
    scroll_panel_to(&mut ui, "develop.film.list");
    ui.snapshot("film-sort-type");
    let slide = film
        .get_rows()
        .iter()
        .position(|row| row.group == "type:colour-slide" && row.hash.is_empty())
        .unwrap();
    scroll_panel_to(&mut ui, &format!("develop.film.group.{slide}"));
    click_widget(&mut ui, &format!("develop.film.group.{slide}"));
    ui.render();
    assert!(names("type:colour-slide").is_empty());
    assert!(!headers()[2].1);
    film.set_list_height(height);
    run("develop.film.distinct", json!({"enabled": false}));

    std::thread::scope(|scope| {
        scope
            .spawn(|| {
                let reopened = Harness::new(&catalog, &source);
                layout::install(
                    &reopened.app,
                    &reopened.editor.commands,
                    Some(&catalog),
                    || {},
                );
                reopened.editor.set_data_root(Some(root));
                let film = reopened.app.global::<FilmBrowserState>();
                let favourites = || {
                    film.get_rows()
                        .iter()
                        .filter(|row| row.group == "favourites" && !row.hash.is_empty())
                        .collect::<Vec<_>>()
                };
                assert_eq!(film.get_list_height(), height);
                assert_eq!(
                    reopened
                        .app
                        .global::<PanelLayoutState>()
                        .get_presets_height(),
                    176.0
                );
                assert_eq!(film.get_sort(), "type");
                assert!(!film.get_distinct());
                assert!(
                    film.get_rows()
                        .iter()
                        .any(|row| row.group == "type:colour-slide" && !row.expanded)
                );
                assert_eq!(favourites()[0].name, "Kodak Gold 200");
                let run = |id, params| reopened.editor.commands.execute(id, &params).expect(id);
                run("film.pack.remove", json!({"id": "extra-1.0.0"}));
                assert!(favourites().is_empty());
                let update = extra_pack(root, starter, "1.1.0");
                run("film.pack.install", json!({"path": update}));
                let added = favourites();
                assert_eq!(added[0].name, "Kodak Gold 200");
                film.invoke_favourite(added[0].id.clone());
                assert!(favourites().is_empty());
            })
            .join()
            .unwrap();
    });
}

/// The Films list scrolls on its own until it reaches its top or bottom. A
/// deliberate push past that end moves the Develop panel instead, but a
/// scroll that runs into the end, or a run of short scrolls, stops there
/// rather than carrying on into the panel.
#[test]
fn film_list_passes_scrolling_on_to_the_panel_at_its_ends() {
    use crate::control::widgets;
    use i_slint_core::input::{BackendMouseEvent, TouchPhase};
    use i_slint_core::lengths::LogicalPoint;

    let Some(starter) = lysarkiv_env::var_os("LYSARKIV_FILM_PACK") else {
        assert_ne!(std::env::var("FILM_MODEL_REQUIRE_DATA").as_deref(), Ok("1"));
        return;
    };
    let workspace = tempfile::tempdir().unwrap();
    let root = workspace.path();
    let catalog = root.join("archive.sqlite3");
    let source = root.join("photo.pef");
    std::fs::write(&source, b"raw").unwrap();
    let mut ui = Harness::new(&catalog, &source);
    ui.resize(1440, 900);
    layout::install(&ui.app, &ui.editor.commands, Some(&catalog), || {});
    ui.editor.set_data_root(Some(root));
    let commands = Rc::clone(&ui.editor.commands);
    let run = |id, params| commands.execute(id, &params).expect(id);
    run("film.pack.install", json!({"path": Path::new(&starter)}));
    run("develop.panel.move", json!({"section": "film", "to": 0}));
    run(
        "develop.section",
        json!({"section": "all", "expanded": true}),
    );
    let app = ui.app.clone_strong();
    let film = app.global::<FilmBrowserState>();
    let row = 22.0;
    film.set_list_height(3.0 * row);
    ui.render();
    let bottom = 3.0 * row - film.get_rows().row_count() as f32 * row;
    assert!(bottom < 0.0, "the list must overflow");
    // Where the panel is scrolled to, from the filter above the list.
    let panel = |ui: &Harness| {
        widgets::find(&ui.app, "develop.film.filter")
            .unwrap()
            .rect()
            .1
    };
    let settle = |ui: &mut Harness| {
        for _ in 0..40 {
            ui.wait(32);
            ui.render();
        }
    };
    // A trackpad gesture at a point across the list (its gutter is at the
    // right edge).
    let flick = |ui: &mut Harness, across: f32, moves: &[f32]| {
        let at = widgets::find(&ui.app, "develop.film.list")
            .unwrap()
            .point(across, 0.5);
        let phases = std::iter::once((TouchPhase::Started, 0.0))
            .chain(moves.iter().map(|&delta_y| (TouchPhase::Moved, delta_y)))
            .chain(std::iter::once((TouchPhase::Ended, 0.0)));
        for (phase, delta_y) in phases {
            ui.dispatch(WindowEvent::internal(BackendMouseEvent::Wheel {
                position: LogicalPoint::new(at.x, at.y),
                delta_x: 0.0,
                delta_y,
                phase,
            }));
            ui.wait(16);
            ui.render();
        }
    };
    // A gesture over the rows, then a pause that ends it.
    let gesture = |ui: &mut Harness, moves: &[f32]| {
        flick(ui, 0.5, moves);
        settle(ui);
        ui.wait(1_000);
    };
    let wheel = |ui: &mut Harness, delta_y| {
        let position = widgets::find(&ui.app, "develop.film.list")
            .unwrap()
            .point(0.5, 0.5);
        ui.dispatch(WindowEvent::PointerScrolled {
            position,
            delta_x: 0.0,
            delta_y,
        });
        ui.render();
    };

    let top = panel(&ui);
    gesture(&mut ui, &[-10.0, -10.0]);
    assert!(film.get_scroll_position() < 0.0);
    assert_eq!(panel(&ui), top);
    // Running into the bottom stops there: the panel keeps still.
    gesture(&mut ui, &[-100.0, -100.0, -100.0]);
    assert_eq!(film.get_scroll_position(), bottom);
    assert_eq!(panel(&ui), top);
    // Short scrolls in a row stop at the bottom too, over the rows and
    // over the gutter, with short pauses between them.
    for across in [0.5, 0.99, 0.5, 0.99, 0.5] {
        flick(&mut ui, across, &[-4.0, -4.0]);
        ui.wait(450);
        ui.render();
    }
    settle(&mut ui);
    assert_eq!(film.get_scroll_position(), bottom);
    assert_eq!(panel(&ui), top);
    // Pushing on past the bottom adds up, and once it is a deliberate
    // push, the panel scrolls.
    gesture(&mut ui, &[-30.0, -30.0]);
    assert_eq!(panel(&ui), top);
    gesture(&mut ui, &[-30.0, -8.0]);
    assert_eq!(film.get_scroll_position(), bottom);
    let moved = panel(&ui);
    assert!(moved < top, "{moved} < {top}");
    // The list still takes a gesture it can follow.
    gesture(&mut ui, &[8.0, 8.0]);
    assert!(film.get_scroll_position() > bottom);
    assert_eq!(panel(&ui), moved);

    // The same for the mouse wheel: up to the top, a turn that follows
    // at once stops there, a small turn later still does, and turning on
    // past the top scrolls the panel.
    wheel(&mut ui, 200.0);
    assert_eq!(film.get_scroll_position(), 0.0);
    ui.wait(100);
    wheel(&mut ui, 10.0);
    settle(&mut ui);
    assert_eq!(panel(&ui), moved);
    ui.wait(1_000);
    wheel(&mut ui, 60.0);
    settle(&mut ui);
    assert_eq!(panel(&ui), moved);
    ui.wait(1_000);
    wheel(&mut ui, 60.0);
    settle(&mut ui);
    assert_eq!(film.get_scroll_position(), 0.0);
    assert!(panel(&ui) > moved);
}

/// While the Films list can still scroll, the Develop panel around it
/// takes none of the scroll: not the trackpad's momentum after a short
/// flick, and not short gestures in a row, up or down.
#[test]
fn film_list_keeps_every_scroll_while_it_can_move() {
    use crate::control::widgets;
    use i_slint_core::input::{BackendMouseEvent, TouchPhase};
    use i_slint_core::lengths::LogicalPoint;

    let Some(starter) = lysarkiv_env::var_os("LYSARKIV_FILM_PACK") else {
        assert_ne!(std::env::var("FILM_MODEL_REQUIRE_DATA").as_deref(), Ok("1"));
        return;
    };
    let workspace = tempfile::tempdir().unwrap();
    let root = workspace.path();
    let catalog = root.join("archive.sqlite3");
    let source = root.join("photo.pef");
    std::fs::write(&source, b"raw").unwrap();
    let mut ui = Harness::new(&catalog, &source);
    ui.resize(1440, 900);
    layout::install(&ui.app, &ui.editor.commands, Some(&catalog), || {});
    ui.editor.set_data_root(Some(root));
    let commands = Rc::clone(&ui.editor.commands);
    let run = |id, params| commands.execute(id, &params).expect(id);
    run("film.pack.install", json!({"path": Path::new(&starter)}));
    run("develop.panel.move", json!({"section": "film", "to": 0}));
    run(
        "develop.section",
        json!({"section": "all", "expanded": true}),
    );
    let app = ui.app.clone_strong();
    let film = app.global::<FilmBrowserState>();
    let row = 22.0;
    film.set_list_height(3.0 * row);
    ui.render();
    let bottom = 3.0 * row - film.get_rows().row_count() as f32 * row;
    assert!(bottom < -40.0, "the list must overflow");
    film.set_scroll_position((bottom / 2.0).round());
    ui.render();
    let panel = |ui: &Harness| {
        widgets::find(&ui.app, "develop.film.filter")
            .unwrap()
            .rect()
            .1
    };
    // Trackpad events over the list, each with its phase, as the
    // platform sends them: the fingers' gesture, then its momentum.
    let send_at = |ui: &mut Harness, at: slint::LogicalPosition, events: &[(TouchPhase, f32)]| {
        for &(phase, delta_y) in events {
            ui.dispatch(WindowEvent::internal(BackendMouseEvent::Wheel {
                position: LogicalPoint::new(at.x, at.y),
                delta_x: 0.0,
                delta_y,
                phase,
            }));
            ui.wait(16);
            ui.render();
        }
    };
    let send = |ui: &mut Harness, events: &[(TouchPhase, f32)]| {
        let at = widgets::find(&ui.app, "develop.film.list")
            .unwrap()
            .point(0.5, 0.5);
        send_at(ui, at, events);
    };
    use TouchPhase::{Ended, Moved, Started};
    let top = panel(&ui);

    // A short flick down, then its momentum.
    let before = film.get_scroll_position();
    send(
        &mut ui,
        &[
            (Started, 0.0),
            (Moved, -4.0),
            (Moved, -4.0),
            (Ended, 0.0),
            (Started, -3.0),
            (Moved, -2.0),
            (Moved, -2.0),
            (Moved, -1.0),
            (Ended, 0.0),
        ],
    );
    assert_eq!(film.get_scroll_position(), before - 16.0);
    assert_eq!(panel(&ui), top, "the momentum stays with the list");

    // Short gestures in a row, up and down, each starting with a move.
    for delta_y in [3.0, 3.0, -3.0, 3.0, -3.0, -3.0] {
        let before = film.get_scroll_position();
        send(
            &mut ui,
            &[(Started, delta_y), (Moved, delta_y), (Ended, 0.0)],
        );
        ui.wait(100);
        ui.render();
        assert_eq!(film.get_scroll_position(), before + 2.0 * delta_y);
        assert_eq!(panel(&ui), top, "a short gesture stays with the list");
    }

    // A gesture over the panel outside the list still scrolls the panel,
    // its momentum too.
    ui.wait(1_000);
    let list = film.get_scroll_position();
    let at = widgets::find(&ui.app, "develop.film.filter")
        .unwrap()
        .point(0.5, 0.5);
    send_at(
        &mut ui,
        at,
        &[(Started, 0.0), (Moved, -10.0), (Moved, -10.0), (Ended, 0.0)],
    );
    let flicked = panel(&ui);
    assert!(flicked < top - 10.0, "{flicked} < {top} - 10");
    send_at(
        &mut ui,
        at,
        &[(Started, -8.0), (Moved, -6.0), (Moved, -4.0), (Ended, 0.0)],
    );
    assert!(panel(&ui) < flicked, "the momentum scrolls the panel");
    assert_eq!(film.get_scroll_position(), list);
}

/// The Film options show greyed before a film is picked, so moving between
/// a photo without a film and one with a film, or between films, doesn't
/// move the controls or the sections below.
#[test]
fn film_section_keeps_its_height_with_and_without_a_film() {
    use crate::control::widgets;

    let Some(starter) = lysarkiv_env::var_os("LYSARKIV_FILM_PACK") else {
        assert_ne!(std::env::var("FILM_MODEL_REQUIRE_DATA").as_deref(), Ok("1"));
        return;
    };
    let workspace = tempfile::tempdir().unwrap();
    let root = workspace.path();
    let catalog = root.join("archive.sqlite3");
    let source = root.join("photo.pef");
    std::fs::write(&source, b"raw").unwrap();
    let mut ui = Harness::new(&catalog, &source);
    ui.resize(1440, 1600);
    layout::install(&ui.app, &ui.editor.commands, Some(&catalog), || {});
    ui.editor.set_data_root(Some(root));
    let commands = Rc::clone(&ui.editor.commands);
    let run = |id, params| commands.execute(id, &params).expect(id);
    run("film.pack.install", json!({"path": Path::new(&starter)}));
    run("develop.panel.move", json!({"section": "film", "to": 0}));
    run(
        "develop.section",
        json!({"section": "all", "expanded": false}),
    );
    run(
        "develop.section",
        json!({"section": "film", "expanded": true}),
    );
    let app = ui.app.clone_strong();
    let film = app.global::<FilmState>();
    // Where each Film control and the next section's heading are.
    let layout = |ui: &mut Harness| {
        ui.render();
        widgets::list(&ui.app)
            .into_iter()
            .filter(|widget| {
                widget.id.starts_with("develop.film.")
                    && !widget.id.starts_with("develop.film.row.")
                    && !widget.id.starts_with("develop.film.menu.")
                    || widget.id == "develop.section.presets"
            })
            .map(|widget| (widget.id.clone(), widget.rect().1))
            .collect::<std::collections::BTreeMap<_, _>>()
    };
    let without = layout(&mut ui);
    assert_eq!(film.get_route(), "No film chosen");
    for id in [
        "develop.film.paper",
        "develop.film.grade",
        "develop.film.exposure_ev",
        "develop.film.slide_view_gain",
    ] {
        assert!(without.contains_key(id), "{id} shows without a film");
    }
    let pick = |name: &str| {
        let hash = app
            .global::<FilmBrowserState>()
            .get_rows()
            .iter()
            .find(|row| row.name == name && !row.hash.is_empty())
            .expect(name)
            .hash;
        run("develop.film.stock", json!({"sha256": hash.as_str()}));
    };
    // A print film whose pack misses its paper, so it has a status and
    // several licence credits, then a scanned slide film.
    for name in ["Kodak Portra 400", "Fujifilm Provia 100F"] {
        pick(name);
        assert!(film.get_has_look());
        assert_eq!(layout(&mut ui), without, "{name} moves nothing");
    }
    // The notes keep their full text for screen readers.
    let notes = widgets::find(&app, "develop.film.notes").unwrap();
    assert!(
        notes
            .label
            .as_deref()
            .is_some_and(|label| label.contains(film.get_look_credit().as_str()))
    );
    run("edit.undo", json!({}));
    run("edit.undo", json!({}));
    assert!(!film.get_has_look());
    assert_eq!(layout(&mut ui), without);
}
