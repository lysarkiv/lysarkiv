use super::*;

/// A long dropdown list (#264 review): at most `Metrics.dropdown-max-rows`
/// rows show and the rest scroll, so the last of 50 LUTs can be reached and
/// chosen with the wheel and with the keys, which keep the highlighted row
/// in view.
pub(super) fn long_dropdown_lists_scroll_by_wheel_and_keys() {
    use crate::control::widgets;
    use image_domain::Lut3d;
    const COUNT: usize = 50;
    let workspace =
        std::env::temp_dir().join(format!("desktop-long-dropdown-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let source = workspace.join("photo.pef");
    std::fs::write(&source, b"raw").expect("source");
    let catalog = workspace.join("catalog.sqlite3");
    let mut ui = Harness::new(&catalog, &source);
    layout::install(&ui.app, &ui.editor.commands, Some(&catalog), || {});
    let app = ui.app.clone_strong();
    let state = app.global::<LutState>();
    let commands = Rc::clone(&ui.editor.commands);
    let run = |command: &str, params: serde_json::Value| {
        commands.execute(command, &params).expect(command);
    };
    for index in 0..COUNT {
        let gain = 0.3 + index as f32 / 100.0;
        let lut = Lut3d::from_fn(2, |[r, g, b]| [r * gain, g, b]).expect("lut");
        let path = workspace.join(format!("Look {index:02}.cube"));
        std::fs::write(&path, lut.to_cube()).expect("cube");
        run(
            "develop.lut.import",
            serde_json::json!({ "path": path.to_str().expect("utf-8") }),
        );
    }
    run("develop.lut.set", serde_json::json!({ "id": null }));
    run("develop.section", serde_json::json!({ "section": "lut" }));
    ui.render();
    let names = state.get_names();
    assert_eq!(names.row_count(), COUNT + 1, "None and every LUT");
    let last = COUNT;
    let last_name = names.row_data(last).expect("last").to_string();
    let lut_name = |ui: &Harness| ui.editor.edits.borrow().lut().name.clone();
    let row = |index: usize| format!("develop.lut.choice.{index}");
    let shown = |ui: &mut Harness, id: &str| {
        ui.render();
        widgets::find(&ui.app, id).is_ok()
    };
    let max_rows = app.global::<Metrics>().get_dropdown_max_rows() as usize;
    assert!(max_rows < COUNT);

    // The list opens on None with as many rows as fit the cap.
    scroll_panel_to(&mut ui, "develop.lut.import");
    click_widget(&mut ui, "develop.lut.choice");
    assert!(shown(&mut ui, &row(0)), "the list is open");
    assert!(shown(&mut ui, &row(max_rows - 1)));
    assert!(!shown(&mut ui, &row(max_rows + 1)), "the rest scroll");
    assert!(!shown(&mut ui, &row(last)));

    // The wheel over the list brings the last row in; a click chooses it.
    let over = widgets::find(&ui.app, &row(2))
        .expect("row")
        .point(0.5, 0.5);
    for _ in 0..40 {
        if shown(&mut ui, &row(last)) {
            break;
        }
        for (delay, event) in widgets::scroll(over, 0.0, -60.0) {
            ui.wait(delay.as_millis() as u64);
            ui.dispatch(event);
        }
    }
    assert!(shown(&mut ui, &row(last)), "the wheel reaches the last row");
    assert!(!shown(&mut ui, &row(0)));
    click_widget(&mut ui, &row(last));
    assert!(!shown(&mut ui, &row(last)), "the list closed");
    assert_eq!(state.get_index(), last as i32);
    assert_eq!(lut_name(&ui), last_name);

    // Back to None; the keys walk down to the last row, keeping the
    // highlighted one in view, and Return chooses it.
    run("develop.lut.set", serde_json::json!({ "id": null }));
    ui.render();
    assert_eq!(state.get_index(), 0);
    click_widget(&mut ui, "develop.lut.choice");
    assert!(shown(&mut ui, &row(0)));
    for _ in 0..last {
        ui.press_key(Key::DownArrow);
    }
    assert!(shown(&mut ui, &row(last)), "Down follows the highlight");
    assert!(!shown(&mut ui, &row(0)));
    for _ in 0..max_rows + 2 {
        ui.press_key(Key::UpArrow);
    }
    let up = last - max_rows - 2;
    assert!(shown(&mut ui, &row(up)), "Up follows the highlight");
    assert!(!shown(&mut ui, &row(last)));
    ui.press_key(Key::Home);
    assert!(shown(&mut ui, &row(0)), "Home");
    ui.press_key(Key::End);
    assert!(shown(&mut ui, &row(last)), "End");
    ui.press_key(Key::Return);
    assert!(!shown(&mut ui, &row(last)), "the list closed");
    assert_eq!(state.get_index(), last as i32);
    assert_eq!(lut_name(&ui), last_name);

    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// A long list of items (#264 review), here the crop aspects with every
/// saved ratio: it opens scrolled to the current choice, which is highlighted,
/// so Down goes on from there, as in a list of labels.
pub(super) fn long_item_dropdowns_open_on_the_current_choice() {
    use crate::control::widgets;
    let (mut ui, workspace, _library) = lens_crop_harness("long-item-dropdown");
    layout::install(&ui.app, &ui.editor.commands, None, || {});
    let app = ui.app.clone_strong();
    let crop = app.global::<CropState>();
    let shown = |ui: &mut Harness, id: &str| {
        ui.render();
        widgets::find(&ui.app, id).is_ok()
    };
    ui.render();
    ui.key('r');
    ui.render();
    assert!(crop.get_active());
    for index in 0..crate::crop::CropPresets::MAX_SAVED {
        let ratio = format!("{}:100", 101 + index);
        assert!(crop.invoke_save_custom(ratio.as_str().into()), "{ratio}");
    }
    let items: Vec<_> = crop.get_aspect_items().iter().collect();
    let max_rows = app.global::<Metrics>().get_dropdown_max_rows() as usize;
    // The last saved ratio but one, past the rows that show.
    let current = items.len() - 3;
    assert!(current >= max_rows, "{} items", items.len());
    assert!(items[current].removable && items[current + 1].removable);
    let row = |index: usize| format!("crop.aspect.{}", items[index].id);
    let preset = |index: usize| crop.get_preset() == items[index].label;
    crop.invoke_apply_custom(items[current].label.clone());
    ui.render();
    assert!(preset(current));

    let at = widgets::find(&ui.app, "crop.aspect")
        .expect("crop.aspect")
        .point(0.5, 0.5);
    ui.click(at.x, at.y);
    assert!(
        shown(&mut ui, &row(current)),
        "the current choice is in view"
    );
    assert!(!shown(&mut ui, &row(0)), "scrolled to it");
    ui.press_key(Key::DownArrow);
    ui.press_key(Key::Return);
    assert!(!shown(&mut ui, &row(current + 1)), "the list closed");
    assert!(preset(current + 1), "Down went on from the current choice");
    // Every opening finds the current row again.
    ui.click(at.x, at.y);
    assert!(
        shown(&mut ui, &row(current + 1)),
        "reopened on the new choice"
    );
    ui.press_key(Key::Escape);
    assert!(!shown(&mut ui, &row(current + 1)), "Esc closes");

    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Whether the keyboard focus ring (B, #264) shows round widget `id`: its
/// colour in the band just above the widget's top edge.
fn ringed(ui: &Harness, id: &str) -> bool {
    let Ok(widget) = crate::control::widgets::find(&ui.app, id) else {
        return false;
    };
    let (left, top, width, _) = widget.rect();
    let ring = ui.app.global::<Palette>().get_focus_ring();
    let ring = (ring.red(), ring.green(), ring.blue());
    let y = (top - 2.0).floor() as u32;
    ((left + width * 0.3) as u32..(left + width * 0.7) as u32).any(|x| ui.pixel(x, y) == ring)
}

/// Tab and Shift+Tab in the Export, Lightroom and Preset Import dialogs
/// (#264 review): they go round the dialog's own controls, showing the
/// focus ring, with the dialog itself as the one stop between the last and
/// the first; they never reach the window under it, and Esc still closes.
pub(super) fn dialogs_take_tab_and_shift_tab_round_their_own_controls() {
    let workspace = std::env::temp_dir().join(format!("desktop-dialog-tab-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let source = workspace.join("photo.pef");
    std::fs::write(&source, b"raw").expect("source");
    let catalog = workspace.join("catalog.sqlite3");
    let mut ui = Harness::new(&catalog, &source);
    layout::install(&ui.app, &ui.editor.commands, Some(&catalog), || {});
    let app = ui.app.clone_strong();
    let side = |ui: &mut Harness| {
        ui.render();
        crate::control::widgets::find(&ui.app, "splitter.side").is_ok()
    };
    assert!(side(&mut ui));
    let closed = Rc::new(Cell::new(0));

    let export = app.global::<ExportState>();
    let lightroom = app.global::<LightroomState>();
    let presets = app.global::<PresetImportState>();
    for close in 0..3 {
        let count = Rc::clone(&closed);
        let weak = app.as_weak();
        let closed = move || {
            count.set(count.get() + 1);
            let app = weak.upgrade().expect("app");
            app.global::<ExportState>().set_dialog_open(false);
            app.global::<LightroomState>().set_dialog_open(false);
            app.global::<PresetImportState>().set_open(false);
        };
        match close {
            0 => export.on_close_dialog(closed),
            1 => lightroom.on_close_dialog(closed),
            _ => presets.on_cancel(closed),
        }
    }

    // The dialog's name, how to open it, and its first, second and last
    // controls in Tab order.
    type Dialog<'a> = (&'a str, &'a dyn Fn(bool), [&'a str; 3]);
    let dialogs: [Dialog; 3] = [
        (
            "Export",
            &|open| export.set_dialog_open(open),
            ["export.choose_folder", "export.size", "export.start"],
        ),
        (
            "Lightroom",
            &|open| lightroom.set_dialog_open(open),
            ["lightroom.close", "lightroom.import", "lightroom.import"],
        ),
        (
            "Preset Import",
            &|open| presets.set_open(open),
            [
                "preset_import.group",
                "preset_import.close",
                "preset_import.import",
            ],
        ),
    ];
    for (name, open, [first, second, last]) in dialogs {
        open(true);
        ui.render();
        let ring = |ui: &mut Harness| {
            ui.render();
            [first, second, last]
                .into_iter()
                .filter(|id| ringed(ui, id))
                .collect::<Vec<_>>()
        };
        assert_eq!(ring(&mut ui), Vec::<&str>::new(), "{name}: opened");
        ui.press_key(Key::Tab);
        assert_eq!(ring(&mut ui), [first], "{name}: Tab");
        ui.press_key(Key::Tab);
        assert!(ring(&mut ui).contains(&second), "{name}: Tab again");
        ui.shortcut(&[Key::Shift], Key::Tab.into());
        assert_eq!(ring(&mut ui), [first], "{name}: Shift+Tab");
        // Before the first control: the dialog, then round to its last.
        ui.shortcut(&[Key::Shift], Key::Tab.into());
        assert_eq!(ring(&mut ui), Vec::<&str>::new(), "{name}: the dialog");
        ui.shortcut(&[Key::Shift], Key::Tab.into());
        assert!(ring(&mut ui).contains(&last), "{name}: round to the last");
        // After the last: the dialog, then the first again.
        ui.press_key(Key::Tab);
        assert_eq!(ring(&mut ui), Vec::<&str>::new(), "{name}: the dialog");
        ui.press_key(Key::Tab);
        assert_eq!(ring(&mut ui), [first], "{name}: round to the first");
        assert!(side(&mut ui), "{name}: Tab never reached the window");
        let before = closed.get();
        ui.press_key(Key::Escape);
        assert_eq!(closed.get(), before + 1, "{name}: Esc closes");
        open(false);
        ui.render();
    }

    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

legacy_checks!(dropdown_checks;
    long_dropdown_lists_scroll_by_wheel_and_keys,
    long_item_dropdowns_open_on_the_current_choice,
    dialogs_take_tab_and_shift_tab_round_their_own_controls,
);
