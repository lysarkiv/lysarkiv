use super::*;
use crate::control::widgets;
use crate::preferences;
use i_slint_core::window::WindowInner;
use serde_json::json;

pub(super) fn click_setting(id: &str) {
    preferences::with_settings(|window| {
        let at = settings_widget(id).point(0.5, 0.5);
        for (_, event) in widgets::click(at, PointerEventButton::Left) {
            window.window().dispatch_event(event);
        }
    })
    .expect("Settings");
}

fn snapshot_settings(theme: &str) {
    if let Some(prefix) = lysarkiv_env::var_os("LYSARKIV_UI_SNAPSHOT") {
        preferences::with_settings(|window| {
            let frame = window.window().take_snapshot().expect("snapshot Settings");
            let path = format!("{}-settings-{theme}.png", PathBuf::from(prefix).display());
            crate::control::write_png(Path::new(&path), &frame).unwrap();
        });
    }
}

#[test]
fn histogram_type_uses_the_header_selector_and_is_remembered_across_catalogs() {
    let dir = std::env::temp_dir().join(format!("lysarkiv-histogram-type-{}", std::process::id()));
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

/// The view switcher's modes: Settings is never one of them (#423).
fn modes(ui: &Harness) -> Vec<String> {
    widgets::list(&ui.app)
        .into_iter()
        .map(|widget| widget.id)
        .filter(|id| id.starts_with("mode."))
        .collect()
}

/// What Settings must leave as it was (#423).
fn where_you_are(ui: &Harness) -> (String, bool, bool, bool, String) {
    (
        ui.app.global::<LayoutState>().get_view().to_string(),
        ui.app.global::<LayoutState>().get_side_panel(),
        ui.app.global::<LibraryState>().get_active(),
        ui.app.global::<crate::FilmstripState>().get_shown(),
        ui.app.get_file_label().to_string(),
    )
}

#[test]
fn settings_is_a_view_in_the_main_window_and_goes_back_to_where_you_were() {
    let dir = std::env::temp_dir().join(format!("lysarkiv-settings-view-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let catalog = dir.join("catalog.sqlite3");
    let _ = std::fs::remove_file(catalog.with_extension("preferences"));
    let mut ui = Harness::start(&catalog);
    layout::install(&ui.app, &ui.editor.commands, Some(&catalog), || {});
    ui.editor
        .commands
        .execute("view.side_panel", &json!({"shown": false}))
        .unwrap();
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
    assert!(!titles.iter().any(|title| title == "Library"));
    assert_eq!(
        titles
            .iter()
            .filter(|title| title.as_str() == "Archive")
            .count(),
        1
    );
    let switcher = modes(&ui);
    assert_eq!(switcher, ["mode.library", "mode.loupe", "mode.develop"]);
    for (id, label) in switcher.iter().zip(["Grid", "Loupe", "Develop"]) {
        assert_eq!(
            widgets::find(&ui.app, id).unwrap().label.as_deref(),
            Some(label)
        );
    }
    menu_item(&mut ui, "Photo", "Copy Settings…");
    ui.snapshot("photo-menu");
    assert!(popup_item(&ui, "Before / After  (Y)").is_none());
    assert!(popup_item(&ui, "Appearance").is_none());
    assert!(popup_item(&ui, "At Launch").is_none());
    WindowInner::from_pub(ui.app.window()).close_all_popups();
    menu_item(&mut ui, "View", "Before / After  (Y)");
    ui.snapshot("view-menu");
    WindowInner::from_pub(ui.app.window()).close_all_popups();
    let before = where_you_are(&ui);

    // Settings… opens it in the main window, over the view; it isn't a
    // view of its own in the switcher.
    let (at, _) = menu_item(&mut ui, "Lysarkiv", "Settings…");
    ui.click(at.x, at.y);
    ui.render();
    assert_eq!(preferences::inspect()["visible"], true);
    assert!(widgets::find(&ui.app, "settings").is_ok());
    for section in [
        "appearance",
        "launch",
        "info-overlay",
        "catalog",
        "folders",
        "profiles",
    ] {
        assert!(widgets::find(&ui.app, &format!("settings.nav.{section}")).is_ok());
    }
    assert_eq!(modes(&ui), switcher);
    snapshot_settings("graphite");

    // Escape goes back, as it was.
    ui.press_key(Key::Escape);
    ui.render();
    assert_eq!(preferences::inspect()["visible"], false);
    assert_eq!(where_you_are(&ui), before);
    assert!(widgets::find(&ui.app, "settings").is_err());

    // Cmd-, (the menu item, which runs `app.settings` without `shown`)
    // opens it, and again goes back.
    let toggle = |ui: &Harness| {
        ui.editor
            .commands
            .execute("app.settings", &json!({}))
            .unwrap()
    };
    toggle(&ui);
    assert_eq!(preferences::inspect()["visible"], true);
    toggle(&ui);
    assert_eq!(preferences::inspect()["visible"], false);
    assert_eq!(where_you_are(&ui), before);

    // Done goes back too.
    toggle(&ui);
    click_setting("settings.done");
    ui.render();
    assert_eq!(preferences::inspect()["visible"], false);
    assert_eq!(where_you_are(&ui), before);

    // A segmented choice, a checkbox and a radio choice apply at once.
    toggle(&ui);
    let checked = |id: &str| widgets::find(&ui.app, id).unwrap().to_json()["checked"] == true;
    assert!(checked("settings.graphite") && !checked("settings.warm"));
    click_setting("settings.warm");
    assert_eq!(appearance::Theme::of(&ui.app), appearance::Theme::Warm);
    assert_eq!(preferences::inspect()["theme"], "warm");
    assert!(checked("settings.warm") && !checked("settings.graphite"));
    snapshot_settings("warm");
    assert!(!checked("settings.larger-text"));
    click_setting("settings.larger-text");
    assert!(ui.app.global::<Appearance>().get_larger_text());
    assert_eq!(preferences::inspect()["larger_text"], true);
    assert!(checked("settings.larger-text"));
    snapshot_settings("warm-larger-text");
    assert!(checked("settings.reopen") && !checked("settings.import"));
    click_setting("settings.import");
    assert!(ui.app.global::<PreferencesState>().get_launch_import());
    assert_eq!(preferences::inspect()["launch_import"], true);
    assert!(checked("settings.import") && !checked("settings.reopen"));
    // Commands change what Settings shows.
    ui.editor
        .commands
        .execute("appearance.theme", &json!({"name":"graphite"}))
        .unwrap();
    assert_eq!(preferences::inspect()["theme"], "graphite");
    assert!(checked("settings.graphite"));
    snapshot_settings("graphite-larger-text");
    click_setting("settings.reopen");
    assert!(!ui.app.global::<PreferencesState>().get_launch_import());
    // Profiles' on/off option is a checkbox too.
    let adobe = || {
        ui.app
            .global::<crate::ProfileSettingsState>()
            .get_adobe_folders()
    };
    let was = adobe();
    assert_eq!(
        settings_widget("settings.profiles.adobe_folders").to_json()["role"],
        "checkbox"
    );
    click_setting("settings.profiles.adobe_folders");
    assert_eq!(adobe(), !was);
    assert!(checked("settings.profiles.adobe_folders") == !was);
    click_setting("settings.profiles.adobe_folders");
    assert_eq!(adobe(), was);

    // The list down the side scrolls to a section.
    let folders = || {
        preferences::with_settings(|app| {
            app.window().take_snapshot().unwrap();
            // Clipped out of view once Settings scrolls back up.
            widgets::find(app, "settings.folders.auto-add")
                .map_or(f32::MAX, |widget| widget.rect().1)
        })
        .unwrap()
    };
    let height = ui
        .app
        .window()
        .size()
        .to_logical(ui.app.window().scale_factor())
        .height;
    click_setting("settings.nav.folders");
    let shown = folders();
    assert!(shown > 0.0 && shown < height, "{shown} in {height}");
    assert!(checked("settings.nav.folders"));
    click_setting("settings.nav.appearance");
    assert!(folders() > shown);

    ui.editor
        .commands
        .execute("app.settings", &json!({"shown": true}))
        .unwrap();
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
    let dir =
        std::env::temp_dir().join(format!("lysarkiv-settings-corrupt-{}", std::process::id()));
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
    let dir = std::env::temp_dir().join(format!(
        "lysarkiv-settings-write-error-{}",
        std::process::id()
    ));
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
    let dir = std::env::temp_dir().join(format!(
        "lysarkiv-settings-future-keys-{}",
        std::process::id()
    ));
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
        "lysarkiv-settings-future-version-{}",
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
