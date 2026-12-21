//! The accent colour (#94): every swatch reads on both themes, choosing one
//! restyles the main and Settings windows live and is remembered, and the
//! neutral and semantic roles never follow it.

use super::*;
use crate::appearance::{Accent, MIN_CUSTOM_LUMINANCE, Theme, contrast, luminance};
use crate::control::widgets;
use crate::preferences;
use serde_json::json;

fn rgb(colour: slint::Color) -> [u8; 3] {
    [colour.red(), colour.green(), colour.blue()]
}

fn show(app: &AppWindow, theme: Theme, accent: Accent) {
    appearance::apply(app, theme);
    accent.show(&app.global::<Appearance>());
}

/// The roles that must not move with the accent: surfaces, text, the
/// photo's surround, culling and label colours, the histogram and the
/// clipping colours.
fn neutral_roles(app: &AppWindow) -> Vec<(&'static str, slint::Color)> {
    let palette = app.global::<Palette>();
    vec![
        ("background", palette.get_background()),
        ("panel", palette.get_panel()),
        ("raised", palette.get_raised()),
        ("hover", palette.get_hover()),
        ("border", palette.get_border()),
        ("text", palette.get_text()),
        ("muted", palette.get_muted()),
        ("surround", palette.get_surround()),
        ("viewport-chip", palette.get_viewport_chip()),
        ("pick", palette.get_pick()),
        ("reject", palette.get_reject()),
        ("star", palette.get_star()),
        ("label-red", palette.get_label_red()),
        ("label-yellow", palette.get_label_yellow()),
        ("label-green", palette.get_label_green()),
        ("label-blue", palette.get_label_blue()),
        ("label-purple", palette.get_label_purple()),
        ("histogram-background", palette.get_histogram_background()),
        ("histogram-red", palette.get_histogram_red()),
        ("histogram-luminance", palette.get_histogram_luminance()),
        ("clipping-red", palette.get_clipping_red()),
        ("crop-dim", palette.get_crop_dim()),
        ("mask-overlay", palette.get_mask_overlay()),
    ]
}

#[test]
fn every_accent_reads_on_both_themes_and_neutral_roles_never_follow_it() {
    let dir = std::env::temp_dir().join(format!("pwl-accent-contrast-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let ui = Harness::start(&dir.join("catalog.sqlite3"));
    let palette = ui.app.global::<Palette>();
    for theme in Theme::ALL {
        let mut accents = std::collections::HashSet::new();
        show(&ui.app, theme, Accent::Theme);
        let neutral = neutral_roles(&ui.app);
        let theme_accent = rgb(palette.get_accent());
        let surfaces = [
            palette.get_background(),
            palette.get_panel(),
            palette.get_raised(),
            palette.get_hover(),
        ]
        .map(rgb);
        for accent in Accent::SWATCHES {
            show(&ui.app, theme, accent);
            let colour = rgb(palette.get_accent());
            for surface in surfaces {
                let ratio = contrast(colour, surface);
                assert!(
                    ratio >= 4.5,
                    "{accent:?} on {theme:?}'s {surface:?}: {ratio:.2}:1"
                );
            }
            let on = contrast(rgb(palette.get_on_accent()), colour);
            assert!(on >= 7.0, "text on {accent:?} in {theme:?}: {on:.2}:1");
            assert_eq!(
                neutral_roles(&ui.app),
                neutral,
                "{accent:?} leaves {theme:?}'s neutral and semantic roles alone"
            );
            assert_eq!(palette.get_accent_fill(), palette.get_accent());
            assert_eq!(palette.get_focus_ring(), palette.get_accent());
            if theme == Theme::Warm {
                assert_eq!(palette.get_selected(), palette.get_accent());
            }
            if accent != Accent::Theme {
                accents.insert(colour);
            }
        }
        // The theme's own is its swatch, blue or amber.
        let own = if theme == Theme::Warm {
            Accent::Amber
        } else {
            Accent::Blue
        };
        show(&ui.app, theme, own);
        assert_eq!(rgb(palette.get_accent()), theme_accent);
        assert_eq!(accents.len(), 6, "{theme:?}: six distinct swatches");
    }

    // The custom floor: the darkest grey it accepts reads on both themes'
    // lightest surface, with the custom dark text on it; one step darker
    // is refused.
    let floor = (0..=255u8)
        .find(|&grey| luminance([grey; 3]) >= MIN_CUSTOM_LUMINANCE)
        .unwrap();
    let accent = Accent::parse(&appearance::hex([floor; 3])).unwrap();
    assert!(Accent::parse(&appearance::hex([floor - 1; 3])).is_err());
    for theme in Theme::ALL {
        show(&ui.app, theme, accent);
        assert_eq!(rgb(palette.get_accent()), [floor; 3]);
        let on_hover = contrast([floor; 3], rgb(palette.get_hover()));
        assert!(on_hover >= 4.5, "{theme:?}: {on_hover:.2}:1");
        let on = contrast(rgb(palette.get_on_accent()), [floor; 3]);
        assert!(on >= 4.5, "{theme:?}: {on:.2}:1");
        // Its hover and press tints are lighter and darker.
        assert!(luminance(rgb(palette.get_accent_hover())) > luminance([floor; 3]));
        assert!(luminance(rgb(palette.get_accent_pressed())) < luminance([floor; 3]));
    }
    drop(ui);
    std::fs::remove_dir_all(dir).unwrap();
}

fn click_setting(id: &str) {
    preferences::with_window(|window| {
        window.window().take_snapshot().expect("render Settings");
        let at = widgets::find(window, id).expect("setting").point(0.5, 0.5);
        for (_, event) in widgets::click(at, PointerEventButton::Left) {
            window.window().dispatch_event(event);
        }
    })
    .expect("Settings");
}

fn snapshot_settings(name: &str) {
    if let Some(prefix) = std::env::var_os("PHOTO_WORKFLOW_UI_SNAPSHOT") {
        preferences::with_window(|window| {
            let frame = window.window().take_snapshot().expect("snapshot Settings");
            let path = format!("{}-settings-{name}.png", PathBuf::from(prefix).display());
            crate::control::write_png(Path::new(&path), &frame).unwrap();
        });
    }
}

#[test]
fn choosing_an_accent_restyles_live_and_is_remembered() {
    let dir = std::env::temp_dir().join(format!("pwl-accent-live-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let catalog = dir.join("catalog.sqlite3");
    let path = catalog.with_extension("preferences");
    let saved = || std::fs::read_to_string(&path).unwrap_or_default();
    let mut ui = Harness::start(&catalog);
    layout::install(&ui.app, &ui.editor.commands, Some(&catalog), || {});
    ui.render();
    let accent = |ui: &Harness| rgb(ui.app.global::<Palette>().get_accent());
    let blue = rgb(ui.app.global::<Palette>().get_accent_blue());
    let lime = rgb(ui.app.global::<Palette>().get_accent_lime());
    assert_eq!(accent(&ui), blue, "Graphite's own by default");
    let surround = ui.app.global::<Palette>().get_surround();

    ui.editor
        .commands
        .execute("app.settings", &json!({}))
        .unwrap();
    size_settings();
    assert_eq!(preferences::inspect()["accent"], "theme");
    let settings_accent =
        || preferences::with_window(|window| rgb(window.global::<Palette>().get_accent())).unwrap();
    assert_eq!(settings_accent(), blue);

    let checked = |id: &str| {
        preferences::with_window(|window| {
            window.window().take_snapshot().expect("render Settings");
            widgets::find(window, id).expect("a swatch").to_json()["checked"].clone()
        })
        .unwrap()
    };
    assert_eq!(checked("settings.accent.theme"), json!(true));
    assert_eq!(checked("settings.accent.lime"), json!(false));
    click_setting("settings.accent.lime");
    ui.render();
    assert_eq!(accent(&ui), lime, "the main window, live");
    assert_eq!(settings_accent(), lime, "and Settings");
    assert_eq!(preferences::inspect()["accent"], "lime");
    assert_eq!(checked("settings.accent.lime"), json!(true));
    assert_eq!(checked("settings.accent.theme"), json!(false));
    assert!(saved().contains("appearance.accent=lime\n"), "{}", saved());
    assert_eq!(ui.app.global::<Palette>().get_surround(), surround);
    snapshot_settings("accent");

    // Warm keeps the chosen accent; the swatch is not the theme's.
    ui.editor
        .commands
        .execute("appearance.theme", &json!({"name":"warm"}))
        .unwrap();
    assert_eq!(accent(&ui), lime);
    assert_eq!(
        ui.app.global::<Palette>().get_star(),
        ui.app.global::<Palette>().get_accent_amber(),
        "Warm's stars stay amber"
    );
    snapshot_settings("accent-warm");

    // A typed colour: too dark is refused with a note, and nothing changes.
    preferences::with_window(|window| window.invoke_accent_committed("#202020".into())).unwrap();
    let problem =
        preferences::with_window(|window| window.global::<PreferencesState>().get_accent_problem())
            .unwrap();
    assert!(problem.contains("too dark"), "{problem}");
    assert_eq!(accent(&ui), lime);
    assert!(saved().contains("appearance.accent=lime\n"));
    assert!(
        ui.editor
            .commands
            .execute("appearance.accent", &json!({"name":"#202020"}))
            .is_err()
    );
    preferences::with_window(|window| window.invoke_accent_committed(" #FFC0A0 ".into())).unwrap();
    assert_eq!(accent(&ui), [0xff, 0xc0, 0xa0]);
    assert_eq!(preferences::inspect()["accent"], "#ffc0a0");
    assert!(saved().contains("appearance.accent=#ffc0a0\n"));
    preferences::with_window(|window| {
        assert!(
            window
                .global::<PreferencesState>()
                .get_accent_problem()
                .is_empty()
        );
        assert_eq!(
            window.global::<PreferencesState>().get_custom_accent(),
            "#ffc0a0"
        );
        window.window().take_snapshot().expect("render Settings");
        assert!(widgets::find(window, "settings.accent.custom").is_ok());
        // `Field` has only a preferred height: without its minimum the
        // custom field collapsed to nothing when Settings ran out of room,
        // as it does below its minimum size.
        window.window().set_size(PhysicalSize::new(720, 640));
        window.window().take_snapshot().expect("render Settings");
        let (_, _, _, height) = widgets::find(window, "settings.accent.custom-field")
            .expect("the custom field")
            .rect();
        let minimum = window.global::<Metrics>().get_text_field_height();
        assert!(height >= minimum, "custom field {height} < {minimum}");
        window.window().set_size(PhysicalSize::new(720, 720));
    })
    .unwrap();
    snapshot_settings("accent-custom");

    // `ui.theme` checks both before running either: a bad accent leaves
    // the theme, the accent and the saved file as they were.
    let before = saved();
    for (name, bad) in [(Some("graphite"), "#202020"), (Some("nope"), "lime")] {
        assert!(appearance::set(&ui.editor.commands, name, Some(bad)).is_err());
        assert_eq!(appearance::Theme::of(&ui.app), Theme::Warm);
        assert_eq!(accent(&ui), [0xff, 0xc0, 0xa0]);
        assert_eq!(saved(), before);
    }

    ui.editor
        .commands
        .execute("app.settings", &json!({"shown":false}))
        .unwrap();

    // The next launch shows it: preferences read afresh (one headless
    // platform per thread, so the same window stands in).
    Accent::Theme.show(&ui.app.global::<Appearance>());
    appearance::apply(&ui.app, Theme::Graphite);
    assert_eq!(accent(&ui), blue);
    layout::install(&ui.app, &ui.editor.commands, Some(&catalog), || {});
    assert_eq!(accent(&ui), [0xff, 0xc0, 0xa0]);
    assert_eq!(appearance::Theme::of(&ui.app), Theme::Warm);
    ui.editor
        .commands
        .execute("appearance.accent", &json!({"name":"theme"}))
        .unwrap();
    assert_eq!(
        accent(&ui),
        rgb(ui.app.global::<Palette>().get_accent_amber())
    );
    assert!(saved().contains("appearance.accent=theme\n"));
    drop(ui);
    std::fs::remove_dir_all(dir).unwrap();
}

fn click_settings_at(id: &str, fx: f32, fy: f32) {
    preferences::with_window(|window| {
        window.window().take_snapshot().expect("render Settings");
        let at = widgets::find(window, id).expect("setting").point(fx, fy);
        for (_, event) in widgets::click(at, PointerEventButton::Left) {
            window.window().dispatch_event(event);
        }
    })
    .expect("Settings");
}

fn drag_settings(id: &str, from: (f32, f32), to: (f32, f32)) {
    preferences::with_window(|window| {
        window.window().take_snapshot().expect("render Settings");
        let widget = widgets::find(window, id).expect("setting");
        let (from, to) = (widget.point(from.0, from.1), widget.point(to.0, to.1));
        for (_, event) in widgets::drag(from, to, PointerEventButton::Left) {
            window.window().dispatch_event(event);
        }
    })
    .expect("Settings");
}

fn press_settings_key(key: slint::platform::Key) {
    settings_keystroke(key.into(), false);
}

fn settings_keystroke(text: slint::SharedString, control: bool) {
    preferences::with_window(|window| {
        let window = window.window();
        if control {
            window.dispatch_event(WindowEvent::KeyPressed {
                text: Key::Control.into(),
            });
        }
        window.dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        window.dispatch_event(WindowEvent::KeyReleased { text });
        if control {
            window.dispatch_event(WindowEvent::KeyReleased {
                text: Key::Control.into(),
            });
        }
    })
    .expect("Settings");
}

#[test]
fn accent_field_can_undo_after_committing_normalized_text() {
    check_accent_field_undo("theme", "", "#FFAA00 ", "#ffaa00");
}

#[test]
fn accent_field_can_undo_after_committing_a_swatch_name() {
    check_accent_field_undo("#ffaa00", "#ffaa00", "pink", "pink");
}

fn check_accent_field_undo(before: &str, original: &str, typed: &str, saved: &str) {
    let dir = std::env::temp_dir().join(format!("pwl-accent-undo-{saved}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let catalog = dir.join("catalog.sqlite3");
    let mut ui = Harness::start(&catalog);
    let commands = ui.editor.commands.clone();
    layout::install(&ui.app, &commands, Some(&catalog), || {});
    commands.execute("app.settings", &json!({})).unwrap();
    size_settings();
    let id = "settings.accent.custom-field";
    let value = || {
        preferences::with_window(|window| {
            window.window().take_snapshot().expect("render Settings");
            widgets::find(window, id).expect("accent field").to_json()["value"]
                .as_str()
                .unwrap_or_default()
                .to_owned()
        })
        .unwrap()
    };
    commands
        .execute("appearance.accent", &json!({"name": before}))
        .unwrap();
    ui.render();
    assert_eq!(value(), original);
    click_setting(id);
    settings_keystroke("a".into(), true);
    for ch in typed.chars() {
        settings_keystroke(ch.into(), false);
    }
    press_settings_key(Key::Return);
    ui.render();
    assert_eq!(preferences::inspect()["accent"], saved);
    settings_keystroke("z".into(), true);
    assert_eq!(value(), "");
    if !original.is_empty() {
        settings_keystroke("z".into(), true);
        assert_eq!(value(), original);
    }

    commands
        .execute("appearance.accent", &json!({"name": "#aaffee"}))
        .unwrap();
    ui.render();
    click_setting(id);
    settings_keystroke("z".into(), true);
    assert_eq!(value(), "#aaffee");
    drop(ui);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn picking_an_accent_previews_live_in_both_themes_and_cancel_goes_back() {
    use crate::preferences::accent_picker::{from_hsv, readable, to_hsv};
    let dir = std::env::temp_dir().join(format!("pwl-accent-pick-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let catalog = dir.join("catalog.sqlite3");
    let path = catalog.with_extension("preferences");
    let saved = || std::fs::read_to_string(&path).unwrap_or_default();
    let mut ui = Harness::start(&catalog);
    layout::install(&ui.app, &ui.editor.commands, Some(&catalog), || {});
    ui.render();
    let accent = |ui: &Harness| rgb(ui.app.global::<Palette>().get_accent());
    let settings_accent =
        || preferences::with_window(|window| rgb(window.global::<Palette>().get_accent())).unwrap();
    let picking = || preferences::inspect()["picking"] == json!(true);
    let state = || {
        preferences::with_window(|window| {
            let state = window.global::<PreferencesState>();
            (
                [
                    state.get_pick_hue(),
                    state.get_pick_saturation(),
                    state.get_pick_value(),
                ],
                state.get_pick_colour().to_string(),
                state.get_pick_note().to_string(),
            )
        })
        .unwrap()
    };
    let wanted = || {
        let ([hue, saturation, value], _, _) = state();
        from_hsv(hue, saturation, value)
    };
    let lime = rgb(ui.app.global::<Palette>().get_accent_lime());

    ui.editor
        .commands
        .execute("app.settings", &json!({}))
        .unwrap();
    size_settings();
    click_setting("settings.accent.lime");
    let before = saved();
    assert!(before.contains("appearance.accent=lime\n"), "{before}");

    // At Launch's buttons stay at the top of their card when the picker
    // makes Appearance taller.
    let launch_top = || {
        preferences::with_window(|window| {
            window.window().take_snapshot().expect("render Settings");
            widgets::find(window, "settings.catalog.last")
                .unwrap()
                .rect()
                .1
        })
        .unwrap()
    };
    let closed_top = launch_top();

    // It opens on the accent shown, with the square ready for arrow keys.
    click_setting("settings.accent.pick");
    assert_eq!(launch_top(), closed_top, "At Launch stays at the top");
    assert!(picking());
    assert_eq!(wanted(), lime);
    assert_eq!(accent(&ui), lime);
    press_settings_key(slint::platform::Key::DownArrow);
    let ([_, _, value], _, _) = state();
    assert!((value - (to_hsv(lime)[2] - 0.01)).abs() < 1e-4, "{value}");

    for theme in Theme::ALL {
        ui.editor
            .commands
            .execute("appearance.theme", &json!({ "name": theme.name() }))
            .unwrap();
        assert!(picking(), "a theme change keeps picking");
        // The hue strip's middle is cyan; then the square's upper right.
        click_settings_at("settings.accent.pick.hue", 0.5, 0.5);
        click_settings_at("settings.accent.pick.square", 0.6, 0.1);
        let ([hue, saturation, value], colour, note) = state();
        assert!((hue - 180.0).abs() < 2.0, "{hue}");
        assert!((saturation - 0.6).abs() < 0.02 && (value - 0.9).abs() < 0.02);
        let picked = wanted();
        assert_eq!(colour, appearance::hex(picked));
        assert!(note.is_empty(), "{note}");
        ui.render();
        assert_eq!(accent(&ui), picked, "{theme:?}: the main window, live");
        assert_eq!(settings_accent(), picked, "{theme:?}: and Settings");
        assert_eq!(
            preferences::with_window(|window| rgb(window.global::<Palette>().get_accent_fill()))
                .unwrap(),
            picked,
            "{theme:?}: buttons"
        );
        if theme == Theme::Warm {
            assert_eq!(rgb(ui.app.global::<Palette>().get_selected()), picked);
        }
        assert!(
            saved().contains("appearance.accent=lime\n"),
            "not saved while picking"
        );
        snapshot_settings(&format!("accent-pick-{}", theme.name()));
    }

    // Arrow keys: the square, then the hue strip.
    let ([hue, _, value], _, _) = state();
    press_settings_key(slint::platform::Key::UpArrow);
    assert!(state().0[2] > value);
    click_settings_at("settings.accent.pick.hue", 0.5, 0.5);
    press_settings_key(slint::platform::Key::RightArrow);
    assert!((state().0[0] - (hue + 1.0)).abs() < 0.5, "{:?}", state().0);
    assert_eq!(accent(&ui), wanted());

    // Too dark: lightened in its hue, with a note saying why. Dragging
    // below the square is brightness 0, black in any hue; the picker's
    // hue still holds.
    drag_settings("settings.accent.pick.square", (0.9, 0.5), (0.9, 1.4));
    let ([hue, saturation, value], _, _) = state();
    assert_eq!(value, 0.0);
    assert_eq!(wanted(), [0, 0, 0]);
    let shown = accent(&ui);
    assert_eq!(shown, readable(hue, saturation, value));
    assert!(luminance(shown) >= MIN_CUSTOM_LUMINANCE);
    assert!(
        (to_hsv(shown)[0] - hue).abs() < 3.0,
        "{shown:?} lost hue {hue}"
    );
    let (_, colour, note) = state();
    assert_eq!(colour, appearance::hex(shown));
    assert!(note.contains("too dark"), "{note}");
    preferences::with_window(|window| {
        window.window().take_snapshot().expect("render Settings");
        assert!(widgets::find(window, "settings.accent.pick.note").is_ok());
    });
    snapshot_settings("accent-pick-dark");

    // Cancel goes back to lime everywhere and saves nothing.
    click_setting("settings.accent.pick.cancel");
    assert!(!picking());
    assert_eq!(accent(&ui), lime);
    assert_eq!(settings_accent(), lime);
    assert_eq!(preferences::inspect()["accent"], "lime");
    assert!(saved().contains("appearance.accent=lime\n"));

    // So does Escape.
    click_setting("settings.accent.pick");
    click_settings_at("settings.accent.pick.square", 0.5, 0.2);
    assert_ne!(accent(&ui), lime);
    press_settings_key(slint::platform::Key::Escape);
    assert!(!picking());
    assert_eq!(accent(&ui), lime);
    assert_eq!(
        preferences::inspect()["visible"],
        json!(true),
        "Escape closes the picker, not Settings"
    );

    // Use saves it, app-wide.
    click_setting("settings.accent.pick");
    click_settings_at("settings.accent.pick.hue", 0.9, 0.5);
    click_settings_at("settings.accent.pick.square", 0.5, 0.1);
    let chosen = wanted();
    click_setting("settings.accent.pick.use");
    assert!(!picking());
    assert_eq!(accent(&ui), chosen);
    assert_eq!(settings_accent(), chosen);
    let name = appearance::hex(chosen);
    assert_eq!(preferences::inspect()["accent"], name.as_str());
    assert!(saved().contains(&format!("appearance.accent={name}\n")));

    // Closing Settings while picking goes back too.
    click_setting("settings.accent.pick");
    click_settings_at("settings.accent.pick.hue", 0.1, 0.5);
    assert_ne!(accent(&ui), chosen);
    ui.editor
        .commands
        .execute("app.settings", &json!({"shown":false}))
        .unwrap();
    assert_eq!(accent(&ui), chosen);
    assert!(!picking());

    // And a swatch chosen while picking ends it.
    ui.editor
        .commands
        .execute("app.settings", &json!({}))
        .unwrap();
    size_settings();
    click_setting("settings.accent.pick");
    click_settings_at("settings.accent.pick.hue", 0.1, 0.5);
    click_setting("settings.accent.lime");
    assert!(!picking());
    assert_eq!(accent(&ui), lime);
    assert!(saved().contains("appearance.accent=lime\n"));
    drop(ui);
    std::fs::remove_dir_all(dir).unwrap();
}
