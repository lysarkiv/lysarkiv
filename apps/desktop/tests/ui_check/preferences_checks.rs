use super::*;
use crate::control::widgets;
use crate::preferences;
use i_slint_core::window::WindowInner;
use serde_json::json;

pub(super) fn click_setting(id: &str) {
    preferences::with_window(|window| {
        window.window().take_snapshot().expect("render Settings");
        let at = widgets::find(window, id).expect("setting").point(0.5, 0.5);
        for (_, event) in widgets::click(at, PointerEventButton::Left) {
            window.window().dispatch_event(event);
        }
    })
    .expect("Settings");
}

fn snapshot_settings(theme: &str) {
    if let Some(prefix) = std::env::var_os("PHOTO_WORKFLOW_UI_SNAPSHOT") {
        preferences::with_window(|window| {
            let frame = window.window().take_snapshot().expect("snapshot Settings");
            let path = format!("{}-settings-{theme}.png", PathBuf::from(prefix).display());
            crate::control::write_png(Path::new(&path), &frame).unwrap();
        });
    }
}

#[test]
fn histogram_type_uses_the_header_selector_and_is_remembered_across_catalogs() {
    let dir = std::env::temp_dir().join(format!("pwl-histogram-type-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let catalog = dir.join("one.sqlite3");
    let source = dir.join("photo.pef");
    std::fs::write(&source, b"raw").unwrap();
    let mut ui = Harness::new(&catalog, &source);
    layout::install(&ui.app, &ui.editor.commands, Some(&catalog), || {});
    ui.render();

    let selector = "develop.histogram.mode";
    let shown = |app: &AppWindow| widgets::find(app, selector).unwrap().to_json()["value"].clone();
    assert_eq!(shown(&ui.app), "Colour");
    for (old, mode, label) in [
        ("colour", "luminance", "Luminance"),
        ("luminance", "parade", "RGB Parade"),
    ] {
        click_widget(&mut ui, selector);
        assert!(widget_checked(&ui, &format!("{selector}.{old}")));
        click_widget(&mut ui, &format!("{selector}.{mode}"));
        assert_eq!(shown(&ui.app), label);
    }
    assert!(
        std::fs::read_to_string(catalog.with_extension("preferences"))
            .unwrap()
            .contains("develop.histogram_type=parade\n")
    );

    let reopened = AppWindow::new().unwrap();
    let registry = commands::registry();
    layout::install(&reopened, &registry, Some(&dir.join("two.sqlite3")), || {});
    assert_eq!(
        reopened.global::<HistogramState>().get_mode().as_str(),
        "parade"
    );
    drop(ui);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn settings_window_controls_apply_live_and_menus_separate_photo_and_view() {
    let dir = std::env::temp_dir().join(format!("pwl-settings-window-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let catalog = dir.join("catalog.sqlite3");
    let _ = std::fs::remove_file(catalog.with_extension("preferences"));
    let mut ui = Harness::start(&catalog);
    layout::install(&ui.app, &ui.editor.commands, Some(&catalog), || {});
    ui.render();
    let titles: Vec<_> = widgets::list(&ui.app)
        .into_iter()
        .filter_map(|widget| widget.label)
        .collect();
    assert_eq!(
        titles
            .iter()
            .filter(|title| title.as_str() == "Photo")
            .count(),
        1
    );
    assert!(!titles.iter().any(|title| title == "Settings"));
    menu_item(&mut ui, "Photo", "Copy Settings…");
    ui.snapshot("photo-menu");
    assert!(popup_item(&ui, "Before / After  (Y)").is_none());
    assert!(popup_item(&ui, "Appearance").is_none());
    assert!(popup_item(&ui, "At Launch").is_none());
    WindowInner::from_pub(ui.app.window()).close_all_popups();
    menu_item(&mut ui, "View", "Before / After  (Y)");
    ui.snapshot("view-menu");
    WindowInner::from_pub(ui.app.window()).close_all_popups();
    let (at, _) = menu_item(&mut ui, "Photo Workflow Lab", "Settings…");
    ui.click(at.x, at.y);
    assert_eq!(preferences::inspect()["visible"], true);
    size_settings();
    snapshot_settings("graphite");
    let first = preferences::with_window(|window| window.as_weak()).unwrap();
    ui.editor
        .commands
        .execute("app.settings", &json!({}))
        .unwrap();
    size_settings();
    assert!(
        preferences::with_window(|window| std::ptr::eq(
            window.window(),
            first.upgrade().unwrap().window()
        ))
        .unwrap()
    );

    click_setting("settings.warm");
    assert_eq!(appearance::Theme::of(&ui.app), appearance::Theme::Warm);
    assert_eq!(preferences::inspect()["theme"], "warm");
    snapshot_settings("warm");
    click_setting("settings.larger-text");
    assert!(ui.app.global::<Appearance>().get_larger_text());
    assert_eq!(preferences::inspect()["larger_text"], true);
    click_setting("settings.import");
    assert!(ui.app.global::<PreferencesState>().get_launch_import());
    assert_eq!(preferences::inspect()["launch_import"], true);
    // Stable commands update the open window too.
    ui.editor
        .commands
        .execute("appearance.theme", &json!({"name":"graphite"}))
        .unwrap();
    assert_eq!(preferences::inspect()["theme"], "graphite");
    click_setting("settings.reopen");
    assert!(!ui.app.global::<PreferencesState>().get_launch_import());
    preferences::with_window(|window| window.invoke_dismiss()).unwrap();
    assert_eq!(preferences::inspect()["visible"], false);
    ui.editor
        .commands
        .execute("app.settings", &json!({}))
        .unwrap();
    size_settings();
    assert_eq!(preferences::inspect()["larger_text"], true);
    ui.editor
        .commands
        .execute("app.settings", &json!({"shown":false}))
        .unwrap();
    drop(ui);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn corrupt_app_preferences_fall_back_to_defaults_with_a_visible_warning() {
    let dir = std::env::temp_dir().join(format!("pwl-settings-corrupt-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let catalog = dir.join("catalog.sqlite3");
    std::fs::write(catalog.with_extension("preferences"), "broken").unwrap();
    std::fs::write(
        layout::Layout::path_for(&catalog),
        "appearance=warm\nlaunch=import\n",
    )
    .unwrap();
    let ui = Harness::start(&catalog);
    layout::install(&ui.app, &ui.editor.commands, Some(&catalog), || {});
    assert_eq!(appearance::Theme::of(&ui.app), appearance::Theme::Graphite);
    assert!(!ui.app.global::<PreferencesState>().get_launch_import());
    assert!(!ui.app.global::<Appearance>().get_larger_text());
    assert!(
        ui.app
            .global::<ProblemState>()
            .get_message()
            .contains("using defaults")
    );
    assert_eq!(
        std::fs::read_to_string(catalog.with_extension("preferences")).unwrap(),
        "broken"
    );
    drop(ui);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn failed_migration_keeps_the_legacy_layout_and_failed_edits_do_not_apply() {
    let dir = std::env::temp_dir().join(format!("pwl-settings-write-error-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let catalog = dir.join("catalog.sqlite3");
    let legacy = "appearance=warm\nlaunch=import\n";
    std::fs::write(layout::Layout::path_for(&catalog), legacy).unwrap();
    let blocked = dir.join("not-a-directory");
    std::fs::write(&blocked, "leave alone").unwrap();
    let ui = Harness::start(&catalog);
    preferences::set_test_path(blocked.join("preferences"));
    layout::install(&ui.app, &ui.editor.commands, Some(&catalog), || {});
    ui.editor
        .commands
        .execute("view.toggle_panels", &json!({}))
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(layout::Layout::path_for(&catalog)).unwrap(),
        legacy
    );
    assert!(
        ui.editor
            .commands
            .execute("appearance.theme", &json!({"name":"warm"}))
            .is_err()
    );
    assert_eq!(appearance::Theme::of(&ui.app), appearance::Theme::Graphite);
    assert!(
        ui.app
            .global::<ProblemState>()
            .get_message()
            .contains("Could not save preferences")
    );
    assert_eq!(std::fs::read_to_string(blocked).unwrap(), "leave alone");
    drop(ui);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn preference_edits_preserve_unknown_keys_and_values() {
    let dir = std::env::temp_dir().join(format!("pwl-settings-future-keys-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let catalog = dir.join("catalog.sqlite3");
    let path = catalog.with_extension("preferences");
    let unknown = [
        "accent = custom-green ",
        "loupe.fields=camera,lens",
        "appearance=sepia",
        "launch=collection",
    ];
    std::fs::write(&path, format!("preferences=1\n{}\n", unknown.join("\n"))).unwrap();
    let ui = Harness::start(&catalog);
    layout::install(&ui.app, &ui.editor.commands, Some(&catalog), || {});
    assert_eq!(appearance::Theme::of(&ui.app), appearance::Theme::Graphite);
    assert!(!ui.app.global::<PreferencesState>().get_launch_import());
    ui.editor
        .commands
        .execute("appearance.larger_text", &json!({"enabled":true}))
        .unwrap();
    let saved = std::fs::read_to_string(&path).unwrap();
    for line in unknown {
        assert!(saved.lines().any(|saved| saved == line), "{saved}");
    }
    assert!(saved.contains("appearance.text=larger\n"));
    assert!(!saved.contains("appearance=graphite\n"));
    // An explicit choice replaces only that field's unrecognised value.
    ui.editor
        .commands
        .execute("appearance.theme", &json!({"name":"warm"}))
        .unwrap();
    let saved = std::fs::read_to_string(&path).unwrap();
    assert!(saved.contains("appearance=warm\n"));
    assert!(!saved.contains("appearance=sepia\n"));
    assert!(saved.contains("launch=collection\n"));
    drop(ui);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn newer_preferences_are_read_but_controller_changes_cannot_overwrite_them() {
    let dir = std::env::temp_dir().join(format!(
        "pwl-settings-future-version-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let catalog = dir.join("catalog.sqlite3");
    let path = catalog.with_extension("preferences");
    let original = "preferences=2\nappearance=warm\nappearance.text=larger\nlaunch=import\nnew-field=keep\nfuture syntax\n";
    std::fs::write(&path, original).unwrap();
    let ui = Harness::start(&catalog);
    layout::install(&ui.app, &ui.editor.commands, Some(&catalog), || {});
    assert_eq!(appearance::Theme::of(&ui.app), appearance::Theme::Warm);
    assert!(ui.app.global::<Appearance>().get_larger_text());
    assert!(ui.app.global::<PreferencesState>().get_launch_import());
    for (id, params) in [
        ("appearance.theme", json!({"name":"graphite"})),
        ("appearance.larger_text", json!({"enabled":false})),
        ("appearance.accent", json!({"name":"lime"})),
        ("app.at_launch", json!({"open":"reopen"})),
    ] {
        assert!(ui.editor.commands.execute(id, &params).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
    }
    assert_eq!(appearance::Theme::of(&ui.app), appearance::Theme::Warm);
    assert!(ui.app.global::<Appearance>().get_larger_text());
    assert!(ui.app.global::<PreferencesState>().get_launch_import());
    assert!(
        ui.app
            .global::<ProblemState>()
            .get_message()
            .contains("newer app")
    );
    drop(ui);
    std::fs::remove_dir_all(dir).unwrap();
}
