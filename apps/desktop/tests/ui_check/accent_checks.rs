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
