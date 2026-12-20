use std::{ops::ControlFlow, pin::Pin};

use catalog_sqlite::EditCatalog;
use develop_settings::{DevelopSettings, EditDocument, EditHistory, ProcessVersion};
use i_slint_core::item_tree::ItemRc;
use i_slint_core::items::{ComplexText, Item, SimpleText};
use i_slint_core::layout::Orientation;
use serde_json::json;
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use super::{Harness, scroll_panel_to};
use crate::control::widgets;
use crate::{Appearance, LutState, Theme, layout};

fn assert_text_fits(item: &ItemRc, expected: &str) {
    let check = |item: &ItemRc| {
        if !item.is_visible() {
            return None;
        }
        let complex = item.downcast::<ComplexText>();
        let simple = item.downcast::<SimpleText>();
        let text: Pin<&dyn Item> = if let Some(text) = complex.as_ref()
            && ComplexText::FIELD_OFFSETS
                .text()
                .apply_pin(text.as_pin_ref())
                .get()
                == expected
        {
            text.as_pin_ref()
        } else if let Some(text) = simple.as_ref()
            && SimpleText::FIELD_OFFSETS
                .text()
                .apply_pin(text.as_pin_ref())
                .get()
                == expected
        {
            text.as_pin_ref()
        } else {
            return None;
        };
        let adapter = item.window_adapter().expect("text window");
        let width = text
            .layout_info(Orientation::Horizontal, -1., &adapter, item)
            .preferred;
        let actual = item.geometry().size.width;
        assert!(
            actual >= width,
            "{expected}: allocated {actual}px, needs {width}px"
        );
        Some(())
    };
    assert!(
        check(item)
            .or_else(|| item.visit_descendants(
                |child| check(child).map_or(ControlFlow::Continue(()), ControlFlow::Break)
            ))
            .is_some(),
        "no displayed text {expected}"
    );
}

#[test]
fn develop_noise_title_and_slider_labels_fit_with_process_notice() {
    let dir = std::env::temp_dir().join(format!("pwl-develop-spacing-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("workspace");
    let source = dir.join("photo.pef");
    std::fs::write(&source, b"raw").expect("source");
    let catalog = dir.join("catalog.sqlite3");
    {
        let mut edits = EditCatalog::open(&catalog).expect("catalog");
        let photo = edits.photo_for_source(&source).expect("photo");
        let document = EditDocument::new(
            DevelopSettings {
                process_version: ProcessVersion::V16,
                ..DevelopSettings::default()
            },
            EditHistory::default(),
        );
        edits.save(&photo, &document).expect("save");
    }
    let mut ui = Harness::new(&catalog, &source);
    ui.resize(1120, 900);
    layout::install(&ui.app, &ui.editor.commands, Some(&catalog), || {});
    let run = |ui: &Harness, command, args| {
        ui.editor.commands.execute(command, &args).expect(command);
    };
    let heading_id = "develop.section.noise_reduction";
    let notice_id = "develop.noise_reduction.process_notice";
    let update_id = "develop.update_process";
    for (width, larger, theme) in [
        (1, false, Theme::Graphite),
        (1, true, Theme::Warm),
        (360, false, Theme::Warm),
        (360, true, Theme::Graphite),
    ] {
        let appearance = ui.app.global::<Appearance>();
        appearance.set_larger_text(larger);
        appearance.set_theme(theme);
        run(
            &ui,
            "view.pane_size",
            json!({ "pane": "side", "size": width }),
        );
        let pane = &layout::inspect(&ui.app)["panes"]["side"];
        assert_eq!(
            pane["size"].as_f64(),
            if width == 1 {
                pane["default"].as_f64()
            } else {
                Some(f64::from(width))
            }
        );

        run(
            &ui,
            "develop.section",
            json!({ "section": "noise_reduction", "expanded": false }),
        );
        let button = scroll_panel_to(&mut ui, update_id);
        let heading = widgets::find(&ui.app, heading_id).expect("heading");
        let notice = widgets::find(&ui.app, notice_id).expect("notice");
        assert_text_fits(heading.item(), "NOISE REDUCTION");
        assert_eq!(heading.to_json()["expanded"], false);
        assert_eq!(notice.label.as_deref(), Some("Needs process 17"));
        assert_text_fits(notice.item(), "Needs process 17");
        assert!(notice.rect().1 >= heading.rect().1 + heading.rect().3);
        assert!(button.rect().1 >= heading.rect().1 + heading.rect().3);
        assert_eq!(button.to_json()["enabled"], true);

        for (id, label) in [
            ("luminance", "Amount"),
            ("luminance_detail", "Detail"),
            ("luminance_contrast", "Contrast"),
            ("color", "Amount"),
            ("color_detail", "Detail"),
            ("color_smoothness", "Smoothness"),
        ] {
            let slider = scroll_panel_to(&mut ui, &format!("slider.detail.noise_{id}"));
            let label_id = format!("reset.detail.noise_{id}");
            let label_item = widgets::find(&ui.app, &label_id).expect(&label_id);
            assert_text_fits(label_item.item(), label);
            assert_eq!(slider.to_json()["enabled"], false, "{id}");
            assert!(slider.rect().2 > 0., "{id} still has a track");
        }
    }

    // On a folded LUT, its full name remains available without taking the header's space.
    let name = "FLog2_to_Velvia_33grid_V.1.00_really_long_V.2.00";
    let lut = ui.app.global::<LutState>();
    lut.set_names(ModelRc::new(VecModel::from(vec![SharedString::from(name)])));
    lut.set_index(0);
    lut.set_name_prefix("FLog2_to_Velvia_33grid_V.1.00_really_long_".into());
    lut.set_name_suffix("V.2.00".into());
    lut.set_has_lut(true);
    run(&ui, "view.pane_size", json!({ "pane": "side", "size": 1 }));
    run(
        &ui,
        "develop.section",
        json!({ "section": "lut", "expanded": false }),
    );
    let summary = scroll_panel_to(&mut ui, "develop.lut.summary");
    let heading = widgets::find(&ui.app, "develop.section.lut").expect("LUT heading");
    assert_text_fits(heading.item(), "LUT");
    assert_eq!(summary.label.as_deref(), Some(name));
    assert_text_fits(summary.item(), "V.2.00");
    let point = summary.point(0.5, 0.5);
    ui.dispatch(slint::platform::WindowEvent::PointerMoved { position: point });
    ui.render();
    ui.wait(450);
    ui.render();
    let hint = widgets::find(&ui.app, "develop.lut.summary_hint").expect("summary hint on hover");
    assert_eq!(hint.label.as_deref(), Some(name));

    drop(ui);
    std::fs::remove_dir_all(&dir).expect("clean up workspace");
}
