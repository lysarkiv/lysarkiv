//! Icons B (#264): Phosphor icons on the real window. Every Develop heading
//! has one, an icon takes its button's ink in Graphite and Warm and through
//! Button C's states, and the build embeds only the icons the UI names.

use std::collections::BTreeSet;
use std::path::Path;

use slint::platform::WindowEvent;
use slint::{ComponentHandle, LogicalPosition, Model};

use super::Harness;
use crate::appearance::Theme;
use crate::control::widgets;
use crate::{HeadingIcons, Palette};

#[path = "../../build/icons.rs"]
mod build_icons;

fn workspace(name: &str) -> (std::path::PathBuf, Harness) {
    let workspace = std::env::temp_dir().join(format!("pwl264-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let source = workspace.join("photo.pef");
    std::fs::write(&source, b"raw").expect("source");
    let ui = Harness::new(&workspace.join("catalog.sqlite3"), &source);
    (workspace, ui)
}

fn distance(a: (u8, u8, u8), b: slint::Color) -> u32 {
    a.0.abs_diff(b.red()) as u32 + a.1.abs_diff(b.green()) as u32 + a.2.abs_diff(b.blue()) as u32
}

/// The pixel nearest to `ink` in the logical box `(x, y, width, height)`,
/// and how far it is from it (summed over the channels).
fn nearest(ui: &Harness, (x, y, width, height): (f32, f32, f32, f32), ink: slint::Color) -> u32 {
    let scale = ui.app.window().scale_factor();
    let (left, top) = ((x * scale) as u32, (y * scale) as u32);
    let (right, bottom) = (((x + width) * scale) as u32, ((y + height) * scale) as u32);
    (top..bottom)
        .flat_map(|y| (left..right).map(move |x| (x, y)))
        .map(|(x, y)| distance(ui.pixel(x, y), ink))
        .min()
        .expect("an empty box")
}

#[test]
fn every_develop_heading_has_an_icon() {
    let (workspace, ui) = workspace("heading-icons");
    let icons = ui.app.global::<HeadingIcons>();
    let spans = ui.app.get_sections();
    assert!(spans.row_count() > 10, "the panel has its sections");
    let mut ids: Vec<String> = spans
        .iter()
        .map(|span| span.heading_id.to_string())
        .collect();
    ids.extend(["histogram", "profile", "presets"].map(str::to_owned));
    let missing: Vec<&String> = ids
        .iter()
        .filter(|id| icons.invoke_of(id.as_str().into()).is_empty())
        .collect();
    assert!(missing.is_empty(), "no icon for {missing:?} (of {ids:?})");
    assert!(icons.invoke_of("no_such_section".into()).is_empty());
    let _ = std::fs::remove_dir_all(workspace);
}

#[test]
fn icons_take_their_buttons_ink_in_both_themes() {
    let (workspace, mut ui) = workspace("icon-ink");
    // At 2× each 1 pt stroke of a 16 pt icon covers whole pixels.
    ui.set_scale(2.0);
    let icon_box = |ui: &Harness, id: &str, size: f32| {
        let (x, y, width, height) = widgets::find(&ui.app, id)
            .unwrap_or_else(|error| panic!("no {id}: {error}"))
            .rect();
        (
            x + (width - size) / 2.0,
            y + (height - size) / 2.0,
            size,
            size,
        )
    };
    let leading_box = |ui: &Harness, id: &str| {
        let (x, y, _, height) = widgets::find(&ui.app, id)
            .unwrap_or_else(|error| panic!("no {id}: {error}"))
            .rect();
        (x, y, 2.0 * height, height)
    };
    let mut texts = Vec::new();
    for theme in [Theme::Graphite, Theme::Warm] {
        crate::appearance::apply(&ui.app, theme);
        ui.render();
        let text = ui.app.global::<Palette>().get_text();
        texts.push(text);
        // A mode button's leading icon, beside its label, in the text ink.
        let library = leading_box(&ui, "mode.library");
        assert!(
            nearest(&ui, library, text) <= 12,
            "{theme:?}: Library's icon"
        );
        // Undo with nothing to undo is disabled: faint.
        let undo = icon_box(&ui, "develop.undo", 16.0);
        let faint = ui.app.global::<Palette>().get_faint();
        assert!(nearest(&ui, undo, faint) <= 12, "{theme:?}: Undo is faint");
        assert!(
            nearest(&ui, undo, text) > 24,
            "{theme:?}: and not in the text ink"
        );
        // An icon button rests muted and takes the text ink under the
        // pointer (Button C's ghost states).
        let masks = icon_box(&ui, "develop.masks", 16.0);
        let muted = ui.app.global::<Palette>().get_muted();
        assert!(
            nearest(&ui, masks, muted) <= 12,
            "{theme:?}: Masks rests muted"
        );
        assert!(
            nearest(&ui, masks, text) > 24,
            "{theme:?}: not yet in the text ink"
        );
        let centre = (masks.0 + masks.2 / 2.0, masks.1 + masks.3 / 2.0);
        ui.dispatch(WindowEvent::PointerMoved {
            position: LogicalPosition::new(centre.0, centre.1),
        });
        ui.wait(500);
        ui.render();
        assert!(
            nearest(&ui, masks, text) <= 12,
            "{theme:?}: Masks under the pointer"
        );
        ui.dispatch(WindowEvent::PointerExited);
        ui.wait(500);
        ui.render();
    }
    assert_ne!(texts[0], texts[1], "the themes ink differently");
    let _ = std::fs::remove_dir_all(workspace);
}

#[test]
fn the_build_embeds_only_the_icons_the_ui_names() {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let phosphor = manifest.join("../../assets/icons/phosphor");
    let used = build_icons::names_used(&manifest.join("ui"));
    let generated = std::fs::read_to_string(Path::new(env!("OUT_DIR")).join("icons/icons.slint"))
        .expect("icons");
    let embedded: BTreeSet<String> = generated
        .lines()
        .filter_map(|line| line.trim().strip_prefix("out property <string> "))
        .map(|line| line.split(':').next().unwrap().to_owned())
        .collect();
    assert_eq!(embedded, used, "the generated Icons global");
    for name in ["caret-down", "check", "star-fill", "rectangle-turned"] {
        assert!(used.contains(name), "{name} is in use");
    }

    // Every asset is either the app's or a style-lab candidate (its light
    // weight), so the folder does not collect unused icons.
    let base = |name: &String| name.strip_suffix("-turned").unwrap_or(name).to_owned();
    let used_files: BTreeSet<String> = used.iter().map(base).collect();
    let candidates = build_icons::names_in(&phosphor.join("light"));
    for name in build_icons::names_in(&phosphor.join("regular")) {
        assert!(
            used_files.contains(&name) || candidates.contains(&name),
            "regular/{name}.svg is unused"
        );
    }
    for name in build_icons::names_in(&phosphor.join("fill")) {
        assert!(used_files.contains(&name), "fill/{name}.svg is unused");
    }
}
