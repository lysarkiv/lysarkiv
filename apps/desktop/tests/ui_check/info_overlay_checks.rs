//! The Loupe's info overlay (#317): I cycles Off, Info 1 and Info 2 in
//! the Loupe and Develop, Shift-I toggles the Info panel there, and I in
//! the grid still toggles the grid's Info panel. The lines come from the
//! Info panel's values with missing ones collapsed, fade after a brief
//! showing unless Settings ▸ Info Overlay says always, and are chosen in
//! Settings with a live preview.

use super::*;
use crate::control::widgets;
use crate::{InfoOverlayState, info_overlay, preferences};
use i_slint_core::window::WindowInner;
use serde_json::{Value, json};

const RAF: &str = "fujifilm-x-pro2-iso500-compressed.raf";
const NEF: &str = "nikon-z-50-iso250-14bit-lossless.nef";
const DNG: &str = "apple-iphone-16-pro-max-proraw.dng";

/// A library of the RAF, NEF and DNG fixtures, in the grid.
pub(super) fn overlay_library(name: &str) -> (Harness, Rc<RefCell<LibraryController>>, PathBuf) {
    let workspace = std::env::temp_dir().join(format!(
        "desktop-info-overlay-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&workspace);
    let folder = workspace.join("Lisbon");
    std::fs::create_dir_all(&folder).expect("workspace");
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/raw");
    for name in [RAF, NEF, DNG] {
        place_fixture(&fixtures.join(name), &folder.join(name)).expect("fixture");
    }
    let catalog = workspace.join("catalog.sqlite3");
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };
    let mut ui = Harness::start(&catalog);
    let library = super::test_library(&ui, paths);
    library.borrow_mut().set_caps_lock_probe(|| false);
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    library
        .borrow_mut()
        .open_folder(&folder.canonicalize().expect("folder"))
        .expect("open");
    browse::show_grid(&ui.app, &library);
    wait_for_grid(&mut ui, &library, 3);
    (ui, library, workspace)
}

fn overlay(ui: &Harness) -> Value {
    info_overlay::inspect(&ui.app)
}

/// The overlay's lines on screen, top to bottom.
fn shown_lines(ui: &Harness) -> Vec<String> {
    (1..=3)
        .filter_map(|line| widgets::find(&ui.app, &format!("info_overlay.line.{line}")).ok())
        .map(|widget| widget.label.unwrap_or_default())
        .collect()
}

fn lines(value: &Value) -> Vec<String> {
    value
        .as_array()
        .expect("lines")
        .iter()
        .map(|line| line.as_str().expect("line").to_owned())
        .collect()
}

#[test]
fn i_cycles_the_info_overlay_and_shift_i_toggles_the_info_panel() {
    let (mut ui, library, workspace) = overlay_library("keys");
    let app = ui.app.clone_strong();
    let layout_state = app.global::<LayoutState>();
    let commands = Rc::clone(&ui.editor.commands);

    // In the grid I is still the Info panel's, and the overlay has no
    // photo to go on.
    ui.press_key(Key::Home);
    ui.render();
    assert!(!commands.is_enabled("view.info_overlay"));
    assert!(!layout_state.get_info());
    ui.key('i');
    ui.render();
    assert!(layout_state.get_info(), "I shows the grid's Info panel");
    assert_eq!(overlay(&ui)["mode"], "off");
    ui.key('i');
    ui.render();
    assert!(!layout_state.get_info());

    // The Loupe: off at first, with its Info panel beside it.
    ui.key('e');
    ui.render();
    assert_eq!(layout::View::of(&app), layout::View::Loupe);
    assert!(commands.is_enabled("view.info_overlay"));
    assert_eq!(overlay(&ui)["mode"], "off");
    assert!(shown_lines(&ui).is_empty());
    assert!(layout_state.get_side_panel());

    // I: Info 1, the defaults, under where the status chip goes.
    ui.key('i');
    ui.render();
    let report = overlay(&ui);
    assert_eq!(report["mode"], "info1");
    assert_eq!(report["visible"], true);
    let first = lines(&report["lines"]);
    let facts = &report["facts"];
    let name = facts["filename"].as_str().expect("filename").to_owned();
    assert_eq!(first[0], name);
    assert_eq!(
        first[1],
        format!(
            "{} {}",
            facts["date"].as_str().expect("date"),
            facts["time"].as_str().expect("time")
        )
    );
    assert_eq!(first[2], facts["dimensions"].as_str().expect("dimensions"));
    assert_eq!(shown_lines(&ui), first);
    let (x, y, _, _) = widgets::find(&app, "info_overlay.line.1")
        .expect("line")
        .rect();
    let (vx, vy, _, _) = widgets::find(&app, "develop.viewport")
        .expect("viewport")
        .rect();
    assert!(
        x > vx && x < vx + 40.0 && y > vy && y < vy + 80.0,
        "top left: {x} {y}"
    );
    ui.snapshot("info-overlay-1-info1");

    // I: Info 2.
    ui.key('i');
    ui.render();
    let report = overlay(&ui);
    assert_eq!(report["mode"], "info2");
    let second = lines(&report["lines"]);
    assert_eq!(shown_lines(&ui), second);
    assert_ne!(second, first);
    ui.snapshot("info-overlay-2-info2");

    // Shift-I toggles the Info panel and leaves the overlay alone.
    ui.shortcut(&[Key::Shift], 'I');
    ui.render();
    assert!(!layout_state.get_side_panel());
    assert!(widgets::find(&app, "info").is_err());
    assert_eq!(overlay(&ui)["mode"], "info2");
    ui.shortcut(&[Key::Shift], 'I');
    ui.render();
    assert!(layout_state.get_side_panel());
    assert!(widgets::find(&app, "info").is_ok());

    // I: off again.
    ui.key('i');
    ui.render();
    assert_eq!(overlay(&ui)["mode"], "off");
    assert!(shown_lines(&ui).is_empty());

    // Shown briefly by default: it fades, and stepping shows it again.
    ui.key('i');
    ui.render();
    assert_eq!(overlay(&ui)["show"], "briefly");
    let duration = app
        .global::<crate::LibraryMetrics>()
        .get_info_overlay_duration();
    ui.wait(u64::try_from(duration).expect("duration") - 100);
    ui.render();
    assert!(!shown_lines(&ui).is_empty(), "still up");
    ui.wait(200);
    ui.render();
    assert_eq!(overlay(&ui)["visible"], false);
    assert!(shown_lines(&ui).is_empty(), "faded");
    assert_eq!(overlay(&ui)["mode"], "info1", "faded, not off");
    ui.press_key(Key::RightArrow);
    ui.render();
    assert_ne!(overlay(&ui)["facts"]["filename"], name.as_str());
    assert_eq!(shown_lines(&ui)[0], overlay(&ui)["facts"]["filename"]);
    ui.wait(u64::try_from(duration).expect("duration") + 100);
    ui.render();
    assert!(shown_lines(&ui).is_empty());

    // Always show: it stays.
    commands
        .execute("info_overlay.briefly", &json!({ "enabled": false }))
        .expect("always");
    ui.render();
    assert!(!shown_lines(&ui).is_empty(), "shown at once");
    ui.wait(u64::try_from(duration).expect("duration") * 2);
    ui.render();
    assert!(!shown_lines(&ui).is_empty(), "still shown");
    assert_eq!(overlay(&ui)["show"], "always");

    // Develop: I cycles it too, and Compare has none.
    ui.key('d');
    ui.render();
    assert_eq!(layout::View::of(&app), layout::View::Develop);
    assert_eq!(overlay(&ui)["mode"], "info1");
    assert!(!shown_lines(&ui).is_empty());
    ui.key('i');
    ui.render();
    assert_eq!(overlay(&ui)["mode"], "info2");
    ui.snapshot("info-overlay-3-develop");
    ui.key('e');
    ui.render();

    // View ▸ Info Overlay picks a set and checks it; View ▸ Show Info
    // Panel says Shift+I.
    let (at, checked) = submenu_item(&mut ui, "View", "Info Overlay  (I)", "Info 2");
    assert!(checked, "Info 2 is checked");
    let (_, off) = popup_item(&ui, "Off").expect("Off");
    assert!(!off);
    let (info1, _) = popup_item(&ui, "Info 1").expect("Info 1");
    let _ = at;
    ui.click(info1.x, info1.y);
    ui.render();
    assert_eq!(overlay(&ui)["mode"], "info1");
    WindowInner::from_pub(app.window()).close_all_popups();
    let (_, checked) = submenu_item(&mut ui, "View", "Info Overlay  (I)", "Info 1");
    assert!(checked);
    WindowInner::from_pub(app.window()).close_all_popups();
    menu_item(&mut ui, "View", "Show Info Panel  (Shift+I)");
    WindowInner::from_pub(app.window()).close_all_popups();
    commands
        .execute("view.info_overlay", &json!({ "show": "off" }))
        .expect("off");
    assert_eq!(overlay(&ui)["mode"], "off");

    // Back in the grid the overlay's command is off.
    commands.execute("view.grid", &json!({})).expect("grid");
    ui.render();
    assert!(!commands.is_enabled("view.info_overlay"));
    assert!(shown_lines(&ui).is_empty());

    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

#[test]
fn templates_render_each_formats_values_and_missing_ones_collapse() {
    let (mut ui, library, workspace) = overlay_library("templates");
    let commands = Rc::clone(&ui.editor.commands);
    let set = |info: i64, line: i64, template: &str| {
        commands
            .execute(
                "info_overlay.template",
                &json!({ "info": info, "line": line, "template": template }),
            )
            .expect("template");
    };
    set(1, 1, "{filename} · {folder}");
    set(1, 2, "{film_sim} · {camera} — {lens}");
    set(1, 3, "Rated {rating} {flag} {label}");
    set(2, 1, "{exposure}");
    set(2, 2, "{title} / {caption} / {copyright}");
    set(2, 3, "{process}");
    commands
        .execute("info_overlay.briefly", &json!({ "enabled": false }))
        .expect("always");
    ui.press_key(Key::Home);
    ui.key('e');
    ui.render();
    commands
        .execute("view.info_overlay", &json!({ "show": "info1" }))
        .expect("info1");
    ui.render();

    let mut seen = Vec::new();
    for step in 0..3 {
        if step > 0 {
            ui.press_key(Key::RightArrow);
            ui.render();
        }
        let report = overlay(&ui);
        let facts = report["facts"].clone();
        let name = facts["filename"].as_str().expect("filename").to_owned();
        let name = name.as_str();
        let info1 = lines(&report["info1"]["lines"]);
        let info2 = lines(&report["info2"]["lines"]);
        assert_eq!(info1[0], format!("{name} · Lisbon"));
        let camera = facts["camera"].as_str().expect("camera");
        let line = match (facts["film_sim"].as_str(), facts["lens"].as_str()) {
            (Some(film), Some(lens)) => format!("{film} · {camera} — {lens}"),
            (None, Some(lens)) => format!("{camera} — {lens}"),
            (Some(film), None) => format!("{film} · {camera}"),
            (None, None) => camera.to_owned(),
        };
        assert_eq!(info1[1], line);
        if name == RAF {
            assert_eq!(
                info1[1],
                "Provia/Standard · Fujifilm X-Pro2 — XF50mmF2 R WR"
            );
            assert_eq!(info2[0], "1/58 s · f/2 · ISO 500 · 50 mm");
        } else {
            assert!(facts["film_sim"].is_null(), "{name}: only a RAF has one");
            assert!(!info1[1].starts_with(" ·"));
        }
        // Unrated, unflagged and unlabelled: the line drops out.
        assert_eq!(info1.len(), 2, "{info1:?}");
        for line in info1.iter().chain(&info2) {
            assert!(
                !line.starts_with([' ', '·', '/', '—'])
                    && !line.ends_with([' ', '·', '/', '—'])
                    && !line.contains("  ")
                    && !line.contains('{'),
                "{line:?}"
            );
        }
        // Of the title, caption and copyright only those the photo has,
        // without the separators of the others; the process the Loupe
        // develops it with.
        let descriptive: Vec<&str> = ["title", "caption", "copyright"]
            .into_iter()
            .filter_map(|token| facts[token].as_str())
            .collect();
        let mut expected = vec![facts["exposure"].as_str().expect("exposure").to_owned()];
        if !descriptive.is_empty() {
            expected.push(descriptive.join(" / "));
        }
        expected.push(facts["process"].as_str().expect("process").to_owned());
        assert_eq!(info2, expected);
        assert!(facts["exposure"].as_str().unwrap().contains("ISO"));
        assert_eq!(shown_lines(&ui), info1);
        seen.push(name.to_owned());
    }
    seen.sort();
    assert_eq!(seen, [DNG, RAF, NEF], "the grid's three formats");
    ui.snapshot("info-overlay-4-templates");

    // A rating, a flag and a label fill line 3 in, as they change.
    for (command, params) in [
        ("cull.rate", json!({ "stars": 3 })),
        ("cull.flag", json!({ "flag": "pick" })),
        ("cull.label", json!({ "label": "red" })),
    ] {
        commands.execute(command, &params).expect(command);
    }
    ui.render();
    let info1 = lines(&overlay(&ui)["info1"]["lines"]);
    assert_eq!(info1[2], "Rated ★★★ Pick Red", "{info1:?}");
    assert_eq!(shown_lines(&ui)[2], "Rated ★★★ Pick Red");

    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

#[test]
fn settings_edit_the_sets_with_a_live_preview_and_keep_them_app_wide() {
    let (mut ui, library, workspace) = overlay_library("settings");
    let commands = Rc::clone(&ui.editor.commands);
    let path = preferences::path().expect("preferences path");
    ui.press_key(Key::Home);
    ui.key('e');
    ui.render();
    commands
        .execute("app.settings", &json!({}))
        .expect("settings");
    size_settings();
    let preview = |info: u8| -> String {
        preferences::with_window(|window| {
            window.window().take_snapshot().expect("render Settings");
            widgets::find(window, &format!("settings.info{info}.preview"))
                .expect("preview")
                .to_json()["value"]
                .as_str()
                .unwrap_or_default()
                .to_owned()
        })
        .expect("Settings")
    };
    let report = overlay(&ui);
    assert_eq!(
        preview(1),
        lines(&report["info1"]["lines"]).join("\n"),
        "the current photo's lines"
    );
    assert_eq!(preview(2), lines(&report["info2"]["lines"]).join("\n"));
    let settings = preferences::inspect();
    assert_eq!(settings["info_overlay"]["show"], "briefly");
    assert_eq!(
        settings["info_overlay"]["info1"],
        json!(["{filename}", "{date} {time}", "{dimensions}"])
    );
    assert_eq!(
        settings["info_overlay"]["info2"],
        json!(["{camera} · {lens}", "{exposure}", "{rating} {flag}"])
    );

    // Typing in a field previews at once; Return saves it.
    preferences::with_window(|window| {
        window.window().take_snapshot().expect("render Settings");
        let at = widgets::find(window, "settings.info1.line2")
            .expect("field")
            .point(0.5, 0.5);
        for (_, event) in widgets::click(at, PointerEventButton::Left) {
            window.window().dispatch_event(event);
        }
        // Select all, then type over it.
        window.window().dispatch_event(WindowEvent::KeyPressed {
            text: Key::Control.into(),
        });
        for event in [
            WindowEvent::KeyPressed { text: "a".into() },
            WindowEvent::KeyReleased { text: "a".into() },
        ] {
            window.window().dispatch_event(event);
        }
        window.window().dispatch_event(WindowEvent::KeyReleased {
            text: Key::Control.into(),
        });
        for letter in "{camera} | {film_sim}".chars() {
            window.window().dispatch_event(WindowEvent::KeyPressed {
                text: letter.into(),
            });
            window.window().dispatch_event(WindowEvent::KeyReleased {
                text: letter.into(),
            });
        }
    });
    let camera = overlay(&ui)["facts"]["camera"]
        .as_str()
        .expect("camera")
        .to_owned();
    let live = preview(1);
    assert!(
        live.lines()
            .nth(1)
            .is_some_and(|line| line.starts_with(&camera)),
        "{live}"
    );
    // Not saved until Return.
    assert_eq!(
        preferences::inspect()["info_overlay"]["info1"][1],
        "{date} {time}"
    );
    preferences::with_window(|window| {
        window.window().dispatch_event(WindowEvent::KeyPressed {
            text: Key::Return.into(),
        });
        window.window().dispatch_event(WindowEvent::KeyReleased {
            text: Key::Return.into(),
        });
    });
    assert_eq!(
        preferences::inspect()["info_overlay"]["info1"][1],
        "{camera} | {film_sim}"
    );
    assert_eq!(
        lines(&overlay(&ui)["info1"]["lines"])[1],
        live.lines().nth(1).unwrap()
    );
    let saved = std::fs::read_to_string(&path).expect("saved");
    assert!(
        saved.contains("overlay.info1.line2={camera} | {film_sim}\n"),
        "{saved}"
    );
    assert!(!saved.contains("overlay.info1.line1="), "defaults unsaved");

    // The timing buttons.
    preferences::with_window(|window| {
        window.window().take_snapshot().expect("render Settings");
        let at = widgets::find(window, "settings.overlay.always")
            .expect("always")
            .point(0.5, 0.5);
        for (_, event) in widgets::click(at, PointerEventButton::Left) {
            window.window().dispatch_event(event);
        }
    });
    assert_eq!(overlay(&ui)["show"], "always");
    assert!(
        std::fs::read_to_string(&path)
            .unwrap()
            .contains("overlay.show=always\n")
    );
    snapshot_info_overlay_settings("settings-info-overlay");

    // An emptied line leaves no gap, and the file keeps it empty.
    commands
        .execute(
            "info_overlay.template",
            &json!({ "info": 1, "line": 1, "template": "  " }),
        )
        .expect("empty");
    commands
        .execute("view.info_overlay", &json!({ "show": "info1" }))
        .expect("info1");
    ui.render();
    let shown = shown_lines(&ui);
    assert_eq!(shown.len(), 2, "{shown:?}");
    assert!(shown[0].starts_with(&camera));
    assert!(
        std::fs::read_to_string(&path)
            .unwrap()
            .contains("overlay.info1.line1=\n")
    );
    assert_eq!(app_mode(&ui), 1);

    commands
        .execute("app.settings", &json!({ "shown": false }))
        .expect("close");
    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

fn app_mode(ui: &Harness) -> i32 {
    ui.app.global::<InfoOverlayState>().get_mode()
}

#[test]
fn info_overlay_settings_undo_after_committing_trimmed_text() {
    let (mut ui, library, workspace) = overlay_library("trimmed-undo");
    let commands = Rc::clone(&ui.editor.commands);
    commands
        .execute("app.settings", &json!({}))
        .expect("settings");
    size_settings();

    let field = "settings.info1.line1";
    let value = || {
        preferences::with_window(|window| {
            widgets::find(window, field).expect("field").to_json()["value"]
                .as_str()
                .unwrap_or_default()
                .to_owned()
        })
        .expect("Settings")
    };
    let rects = || {
        preferences::with_window(|window| {
            window.window().take_snapshot().expect("render Settings");
            [1, 2].map(|info| {
                [1, 2, 3].map(|line| {
                    widgets::find(window, &format!("settings.info{info}.line{line}"))
                        .expect("field")
                        .rect()
                })
            })
        })
        .expect("Settings")
    };
    let press = |key: char, control: bool| {
        preferences::with_window(|settings| {
            let window = settings.window();
            if control {
                window.dispatch_event(WindowEvent::KeyPressed {
                    text: Key::Control.into(),
                });
            }
            window.dispatch_event(WindowEvent::KeyPressed { text: key.into() });
            window.dispatch_event(WindowEvent::KeyReleased { text: key.into() });
            if control {
                window.dispatch_event(WindowEvent::KeyReleased {
                    text: Key::Control.into(),
                });
            }
        })
        .expect("Settings");
    };
    let initial = rects();
    super::preferences_checks::click_setting(field);
    press('a', true);
    press(Key::Backspace.into(), false);
    let empty = rects();
    snapshot_info_overlay_settings("empty-field");
    for letter in "× ·  ".chars() {
        press(letter, false);
    }
    press(Key::Return.into(), false);
    ui.render();
    assert_eq!(preferences::inspect()["info_overlay"]["info1"][0], "× ·");

    // Saving trims the persisted value, not the editor's undo buffer.
    press('z', true);
    assert_eq!(value(), "");
    press(Key::Tab.into(), false);
    ui.render();
    assert_eq!(preferences::inspect()["info_overlay"]["info1"][0], "");

    // A long literal expands the preview's natural width, not the fields.
    super::preferences_checks::click_setting(field);
    for letter in "A long template that would otherwise grow the first preview".chars() {
        press(letter, false);
    }
    assert_eq!(rects(), initial);
    assert_eq!(empty, initial);
    let (_, _, width, height) = initial[0][0];
    for (left, right) in initial[0].into_iter().zip(initial[1]) {
        assert_eq!((left.1, left.3), (right.1, right.3));
        assert_eq!((left.2, left.3), (width, height));
        assert_eq!((right.2, right.3), (width, height));
    }

    // A command replacing the text must discard the previous editor's undo history.
    commands
        .execute(
            "info_overlay.template",
            &json!({ "info": 1, "line": 1, "template": "{filename}" }),
        )
        .expect("replace template");
    ui.render();
    super::preferences_checks::click_setting(field);
    press('z', true);
    assert_eq!(value(), "{filename}");

    press('a', true);
    press('X', false);
    press(Key::Escape.into(), false);
    preferences::with_window(|window| {
        // The native window reports activation loss after being hidden.
        window
            .window()
            .dispatch_event(WindowEvent::WindowActiveChanged(false));
    })
    .expect("Settings");
    ui.render();
    let saved = preferences::inspect();
    assert_eq!(saved["visible"], false);
    assert_eq!(saved["info_overlay"]["info1"][0], "X");

    commands
        .execute("app.settings", &json!({}))
        .expect("reopen");
    size_settings();
    assert_eq!(value(), "X");

    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

fn snapshot_info_overlay_settings(suffix: &str) {
    if let Some(prefix) = std::env::var_os("PHOTO_WORKFLOW_UI_SNAPSHOT") {
        preferences::with_window(|window| {
            let frame = window.window().take_snapshot().expect("snapshot Settings");
            let path = format!("{}-{suffix}.png", PathBuf::from(prefix).display());
            crate::control::write_png(Path::new(&path), &frame).expect("write Settings snapshot");
        })
        .expect("Settings");
    }
}
