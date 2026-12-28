use super::*;

/// #106: Tab shows or hides Develop's side panel and Shift+Tab every panel
/// of the view; each view remembers its own panels, across launches too
/// (in `<catalog>.layout`), with the Develop panel's collapsed headings.
/// Every Develop control fits at 1440x891. A focused slider keeps Tab for
/// moving focus.
pub(super) fn tab_and_shift_tab_hide_panels_per_view_and_are_remembered() {
    require_raw_fixtures!(@three);
    use crate::control::widgets;

    let fixtures = three_fixtures();
    let workspace =
        std::env::temp_dir().join(format!("desktop-panels-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let catalog = workspace.join("catalog.sqlite3");
    let launch = || {
        let paths = library::LibraryPaths {
            catalog: catalog.clone(),
            cache_dir: workspace.join("cache"),
        };
        let mut ui = Harness::start(&catalog);
        let library = super::test_library(&ui, paths);
        library.borrow_mut().set_caps_lock_probe(|| false);
        browse::install_callbacks(&ui.app, &library, &ui.editor);
        library.borrow_mut().open_folder(&fixtures).expect("open");
        browse::show_grid(&ui.app, &library);
        wait_for_grid(&mut ui, &library, 3);
        (ui, library)
    };
    let shift_tab = |ui: &mut Harness| {
        ui.shortcut(&[Key::Shift], Key::Tab.into());
        ui.render();
    };
    let tab = |ui: &mut Harness| {
        ui.press_key(Key::Tab);
        ui.render();
    };
    let shown = |ui: &Harness, id: &str| widgets::find(&ui.app, id).is_ok();
    let panels = |ui: &Harness| {
        let layout = ui.app.global::<LayoutState>();
        (
            layout.get_header(),
            layout.get_side_panel(),
            ui.app.global::<FilmstripState>().get_shown(),
        )
    };

    let (mut ui, library) = launch();
    let commands = Rc::clone(&ui.editor.commands);
    assert_eq!(layout::View::of(&ui.app), layout::View::Library);
    assert!(
        commands.is_enabled("view.side_panel"),
        "the Archive sidebar (#228)"
    );
    assert!(!commands.is_enabled("view.filmstrip"), "no filmstrip");
    assert!(commands.is_enabled("view.toggle_panels"));
    ui.render();
    assert!(shown(&ui, "mode.library"));

    // The grid: Shift+Tab hides the header, with the filter bar.
    ui.press_key(Key::Home);
    shift_tab(&mut ui);
    assert!(!ui.app.global::<LayoutState>().get_header());
    assert!(!shown(&ui, "mode.library"));
    shift_tab(&mut ui);
    assert!(ui.app.global::<LayoutState>().get_header());
    assert!(shown(&ui, "mode.library"));

    // Develop shows all three; Tab hides the side panel and shows it again.
    ui.key('d');
    ui.render();
    assert_eq!(layout::View::of(&ui.app), layout::View::Develop);
    assert_eq!(panels(&ui), (true, true, true));
    assert!(shown(&ui, "slider.light.exposure"));
    tab(&mut ui);
    assert_eq!(panels(&ui), (true, false, true));
    assert!(!shown(&ui, "slider.light.exposure"));
    assert!(shown(&ui, "filmstrip"));
    tab(&mut ui);
    assert_eq!(panels(&ui), (true, true, true));
    assert!(shown(&ui, "slider.light.exposure"));

    // On a 13" MacBook (1440x900 less the title bar) the histogram (#144),
    // the Presets section (#188; open, here with no presets) and the
    // first sections show above the filmstrip, and the rest scroll beneath
    // it: sections B (#264) are roomy, and (from the review) "we don't
    // need to squeeze everything in on 13"". With every section open, each heading
    // scrolls into view and opens, nothing in the panel spills past its
    // sides or runs into the next part of its row, and the panel scrolls
    // down to its last control. All of it holds with Larger Text (#264).
    ui.resize(1440, 891);
    for larger in [false, true] {
        appearance::apply_text_size(&ui.app, larger);
        ui.render();
        let rect = |ui: &Harness, id: &str| widgets::find(&ui.app, id).expect(id).rect();
        let bottom = |ui: &Harness, id: &str| {
            let (_, top, _, height) = rect(ui, id);
            top + height
        };
        let (_, filmstrip_top, ..) = rect(&ui, "filmstrip");
        for id in [
            "develop.section.presets",
            "preset.empty",
            "develop.histogram.mode",
            "develop.histogram.highlights",
            "develop.histogram.shadows",
            "slider.light.contrast",
        ] {
            assert!(bottom(&ui, id) <= filmstrip_top, "{id} shows");
        }
        // The scrolling content's sides, beneath the panel's title bar.
        let (panel_left, content_top, heading_width, _) = rect(&ui, "develop.section.histogram");
        let (selector_left, _, selector_width, _) = rect(&ui, "develop.histogram.mode");
        assert!(panel_left + heading_width <= selector_left + 0.5);
        let panel_right = selector_left + selector_width;
        // What the panel shows now stays between its sides, a label
        // before its slider.
        let fits = |ui: &Harness, at: &str| {
            let list = widgets::list(&ui.app);
            for widget in &list {
                let (left, top, width, _) = widget.rect();
                let panel_part = ["slider.", "reset.", "develop."]
                    .iter()
                    .any(|prefix| widget.id.starts_with(prefix));
                if !panel_part
                    || left + width <= panel_left
                    || top < content_top - 0.5
                    || top >= filmstrip_top
                {
                    continue;
                }
                assert!(
                    left >= panel_left - 0.5 && left + width <= panel_right + 0.5,
                    "{} at {left}..{} leaves the panel's {panel_left}..{panel_right} \
                     ({at}; larger text: {larger})",
                    widget.id,
                    left + width
                );
                if let Some(control) = widget.id.strip_prefix("slider.")
                    && let Some(label) = list
                        .iter()
                        .find(|other| other.id == format!("reset.{control}"))
                {
                    let (label_left, _, label_width, _) = label.rect();
                    assert!(
                        label_left + label_width <= left + 0.5,
                        "{}'s label runs into its slider ({at}; larger text: {larger})",
                        widget.id
                    );
                }
            }
        };
        commands
            .execute(
                "develop.section",
                &serde_json::json!({ "section": "all", "expanded": true }),
            )
            .expect("open every section");
        let headings: Vec<String> = edits::panel_headings()
            .into_iter()
            .take(crate::develop::panel_layout::sections().len() + 1)
            .map(|heading| heading.id)
            .collect();
        for id in &headings {
            scroll_panel_home(&mut ui);
            let heading = format!("develop.section.{id}");
            let at = scroll_panel_to(&mut ui, &heading);
            assert!(
                bottom(&ui, &heading) <= filmstrip_top,
                "{heading} scrolls into view (larger text: {larger})"
            );
            fits(&ui, &heading);
            let expanded = |ui: &Harness| {
                widgets::find(&ui.app, &heading).expect("heading").to_json()["expanded"].clone()
            };
            assert_eq!(expanded(&ui), true, "{heading}: open");
            let point = at.point(0.5, 0.5);
            ui.click(point.x, point.y);
            ui.render();
            assert_eq!(expanded(&ui), false, "{heading}: a click closes it");
            // Near the end the shorter panel scrolls back, moving it.
            let point = rect(&ui, &heading);
            let point = (point.0 + point.2 / 2.0, point.1 + point.3 / 2.0);
            ui.click(point.0, point.1);
            ui.render();
            assert_eq!(expanded(&ui), true, "{heading}: and opens it");
        }
        // The controls in Film, the last section, scroll above the filmstrip.
        let last_heading = "develop.section.film";
        let last = scroll_panel_to(&mut ui, last_heading);
        let mut end = last.rect().1;
        for _ in 0..40 {
            for (delay, event) in widgets::scroll(last.point(0.5, 0.5), 0.0, -600.0) {
                ui.wait(delay.as_millis() as u64);
                ui.dispatch(event);
            }
            ui.wait(1_000);
            ui.render();
            let now = rect(&ui, last_heading).1;
            if now == end {
                break;
            }
            end = now;
        }
        let (_, top, _, height) = widgets::list(&ui.app)
            .into_iter()
            .filter(|widget| widget.id.starts_with("develop.film."))
            .map(|widget| widget.rect())
            .max_by(|a, b| (a.1 + a.3).total_cmp(&(b.1 + b.3)))
            .unwrap_or_else(|| rect(&ui, last_heading));
        assert!(
            top + height <= filmstrip_top,
            "the panel's last control ends at {} above the filmstrip at {filmstrip_top} \
             (larger text: {larger})",
            top + height
        );
        fits(&ui, "the panel's end");

        scroll_panel_home(&mut ui);
        commands
            .execute(
                "develop.section",
                &serde_json::json!({ "section": "all", "expanded": true }),
            )
            .expect("open every section");
        for id in layout::COLLAPSED_BY_DEFAULT {
            commands
                .execute(
                    "develop.section",
                    &serde_json::json!({ "section": id, "expanded": false }),
                )
                .expect(id);
        }
    }
    appearance::apply_text_size(&ui.app, false);
    ui.resize(WIDTH, HEIGHT);

    // A click on a heading collapses its controls; `develop.section`
    // collapses or expands one or all of them.
    let heading = |ui: &Harness, id: &str| {
        widgets::find(&ui.app, &format!("develop.section.{id}"))
            .expect(id)
            .to_json()
    };
    let at = scroll_panel_to(&mut ui, "develop.section.sharpening").point(0.5, 0.5);
    assert_eq!(heading(&ui, "sharpening")["expanded"], true);
    assert_eq!(heading(&ui, "sharpening")["role"], "button");
    ui.click(at.x, at.y);
    ui.render();
    assert_eq!(heading(&ui, "sharpening")["expanded"], false);
    assert!(!shown(&ui, "slider.detail.sharpen_amount"));
    scroll_panel_home(&mut ui);
    assert!(shown(&ui, "slider.light.exposure"), "only its own");
    let at = scroll_panel_to(&mut ui, "develop.section.sharpening").point(0.5, 0.5);
    ui.click(at.x, at.y);
    ui.render();
    assert_eq!(heading(&ui, "sharpening")["expanded"], true);
    // Its rows are back and can be reached by scrolling.
    scroll_panel_to(&mut ui, "slider.detail.sharpen_amount");
    scroll_panel_home(&mut ui);
    let section = |ui: &mut Harness, params: serde_json::Value| {
        commands
            .execute("develop.section", &params)
            .expect("section");
        ui.render();
    };
    section(
        &mut ui,
        serde_json::json!({ "section": "all", "expanded": false }),
    );
    assert!(!shown(&ui, "slider.light.exposure"));
    assert!(!shown(&ui, "develop.white_balance.mode"));
    assert!(shown(&ui, "develop.section.lens"), "the headings stay");
    section(&mut ui, serde_json::json!({ "section": "all" }));
    assert!(
        shown(&ui, "slider.light.exposure"),
        "all collapsed: expands"
    );
    section(&mut ui, serde_json::json!({ "section": "sharpening" }));
    assert!(!shown(&ui, "slider.detail.sharpen_amount"));
    assert!(
        commands
            .execute("develop.section", &serde_json::json!({ "section": "nope" }))
            .is_err()
    );

    // A focused slider keeps Tab for focus. (Without the develop pool no
    // photo decodes; enable the controls as a decode would.)
    ui.app.set_controls_enabled(true);
    ui.render();
    let slider = widgets::find(&ui.app, "slider.light.exposure").expect("slider");
    let at = slider.point(0.5, 0.5);
    ui.click(at.x, at.y);
    let value = |ui: &Harness| {
        widgets::find(&ui.app, "slider.light.exposure")
            .expect("slider")
            .to_json()["value"]
            .clone()
    };
    let before = value(&ui);
    ui.press_key(Key::RightArrow);
    ui.render();
    assert_ne!(value(&ui), before, "the slider has focus");
    tab(&mut ui);
    assert_eq!(panels(&ui), (true, true, true), "Tab moved focus instead");

    // Shift+Tab hides every panel and shows them again; the menu's
    // command does the same.
    commands
        .execute("view.toggle_panels", &serde_json::Value::Null)
        .expect("toggle");
    ui.render();
    assert_eq!(panels(&ui), (false, false, false));
    assert!(ui.app.global::<LayoutState>().get_all_hidden());
    assert!(!shown(&ui, "mode.develop"));
    assert!(!shown(&ui, "filmstrip"));
    ui.app.invoke_focus_current();
    shift_tab(&mut ui);
    assert_eq!(panels(&ui), (true, true, true));
    assert!(!ui.app.global::<LayoutState>().get_all_hidden());

    // Each view keeps its own: no side panel in Develop, no filmstrip in
    // Compare.
    tab(&mut ui);
    ui.key('c');
    ui.render();
    assert_eq!(layout::View::of(&ui.app), layout::View::Compare);
    assert!(panels(&ui).2, "Compare has its own filmstrip");
    commands
        .execute("view.filmstrip", &serde_json::json!({ "shown": false }))
        .expect("filmstrip");
    ui.render();
    assert!(!panels(&ui).2);
    assert!(!shown(&ui, "filmstrip"));
    ui.key('d');
    ui.render();
    assert_eq!(panels(&ui), (true, false, true));
    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);

    let remembered = std::fs::read_to_string(layout::Layout::path_for(&catalog))
        .expect("the layout is saved beside the catalog");
    assert!(
        remembered.contains("develop=header,filmstrip"),
        "{remembered}"
    );
    assert!(
        remembered.contains("develop.collapsed=sharpening"),
        "{remembered}"
    );

    // The next launch remembers them (on a thread of its own: Slint's
    // platform is set once per thread).
    std::thread::scope(|scope| {
        scope
            .spawn(|| {
                let (mut ui, library) = launch();
                ui.key('d');
                ui.render();
                assert_eq!(panels(&ui), (true, false, true));
                tab(&mut ui);
                assert!(
                    !shown(&ui, "slider.detail.sharpen_amount"),
                    "Sharpening stays collapsed"
                );
                assert!(shown(&ui, "slider.light.exposure"));
                ui.key('c');
                ui.render();
                assert!(!panels(&ui).2, "Compare remembers its hidden filmstrip");
                library.borrow_mut().shutdown();
            })
            .join()
            .expect("second launch");
    });
    let _ = std::fs::remove_dir_all(&workspace);
}

/// The Develop panel's scroll bar sits in a gutter of its own at the
/// panel's right (#204): the controls end before it, as wide as before, so
/// the bar never covers a value; a drag in the gutter scrolls the panel,
/// and the wheel still scrolls it over the controls.
pub(super) fn the_develop_scroll_bar_sits_in_a_gutter_beside_the_controls() {
    use crate::control::widgets;
    let workspace =
        std::env::temp_dir().join(format!("desktop-gutter-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let source = workspace.join("photo.pef");
    std::fs::write(&source, b"raw").expect("source");
    let catalog = workspace.join("catalog.sqlite3");
    let mut ui = Harness::new(&catalog, &source);
    layout::install(&ui.app, &ui.editor.commands, Some(&catalog), || {});
    ui.render();
    let rect = |ui: &Harness, id: &str| widgets::find(&ui.app, id).expect(id).rect();
    // The panel's rows end space-xs before the gutter: where space-md
    // padding put them before, under Slint's overlaid bar.
    let (x, _, width, _) = rect(&ui, "develop.white_balance.pick");
    let gutter = WIDTH as f32 - 8.0;
    assert!(
        (gutter - 4.0 - (x + width)).abs() < 0.5,
        "the rows end at {} with the gutter at {gutter}",
        x + width
    );
    let (x, _, width, _) = rect(&ui, "slider.light.exposure");
    assert!(x + width < gutter - 4.0, "{} {gutter}", x + width);

    // A press low in the gutter brings the end of the controls into view,
    // and a drag back up returns to the top.
    let shown = |ui: &Harness, id: &str| widgets::find(&ui.app, id).is_ok();
    let (_, before, ..) = rect(&ui, "slider.light.exposure");
    assert!(!shown(&ui, "develop.section.effects"), "below the fold");
    let at = gutter + 4.0;
    ui.press(at, HEIGHT as f32 - 20.0);
    ui.wait(100);
    ui.release(at, HEIGHT as f32 - 20.0);
    ui.render();
    assert!(shown(&ui, "develop.section.effects"), "scrolled to the end");
    assert!(!shown(&ui, "slider.light.exposure"), "scrolled past");
    let (_, top, ..) = rect(&ui, "develop.section.histogram");
    ui.press(at, HEIGHT as f32 - 20.0);
    for step in 1..=10 {
        ui.wait(16);
        ui.dispatch(WindowEvent::PointerMoved {
            position: LogicalPosition::new(at, HEIGHT as f32 - 20.0 - 70.0 * step as f32),
        });
    }
    ui.release(at, top);
    ui.render();
    let (_, back, ..) = rect(&ui, "slider.light.exposure");
    assert!((back - before).abs() < 0.5, "{back} back to {before}");

    // The wheel over the controls scrolls, as before.
    scroll_panel_to(&mut ui, "develop.section.effects");
    assert!(
        !shown(&ui, "slider.light.exposure"),
        "scrolled by the wheel"
    );
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Double-clicks the middle of widget `id`, without drawing.
fn double_click_widget(ui: &mut Harness, id: &str) {
    let at = crate::control::widgets::find(&ui.app, id)
        .expect(id)
        .point(0.5, 0.5);
    ui.press(at.x, at.y);
    ui.wait(40);
    ui.release(at.x, at.y);
    ui.wait(80);
    ui.press(at.x, at.y);
    ui.wait(40);
    ui.release(at.x, at.y);
    ui.wait(1_000);
    slint::platform::update_timers_and_animations();
}

/// A pane's entry in `ui.inspect`'s `layout.panes` (#160), or null when the
/// view has none.
pub(super) fn pane_json(ui: &Harness, pane: &str) -> serde_json::Value {
    layout::inspect(&ui.app)["panes"][pane].clone()
}

/// #160: the splitters between the photo and the side panel and above the
/// filmstrip resize them live, with the arrow keys when focused and from a
/// screen reader; a double-click resets one. The window bounds them and
/// a larger one brings back what a smaller one clamped. Each view keeps its
/// own sizes, across a hidden pane and across launches (in
/// `<catalog>.layout`), and the filmstrip's thumbnails grow with it.
pub(super) fn splitters_resize_the_side_panel_and_filmstrip_per_view_and_are_remembered() {
    require_raw_fixtures!(@three);
    use crate::control::widgets;
    use i_slint_core::accessibility::AccessibilityAction;
    use i_slint_core::input::FocusReason;
    use i_slint_core::window::WindowInner;

    let fixtures = three_fixtures();
    let workspace =
        std::env::temp_dir().join(format!("desktop-splitters-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let catalog = workspace.join("catalog.sqlite3");
    let layout_file = layout::Layout::path_for(&catalog);
    let launch = || {
        let paths = library::LibraryPaths {
            catalog: catalog.clone(),
            cache_dir: workspace.join("cache"),
        };
        let mut ui = Harness::start(&catalog);
        let library = super::test_library(&ui, paths);
        library.borrow_mut().set_caps_lock_probe(|| false);
        browse::install_callbacks(&ui.app, &library, &ui.editor);
        library.borrow_mut().open_folder(&fixtures).expect("open");
        browse::show_grid(&ui.app, &library);
        wait_for_grid(&mut ui, &library, 3);
        (ui, library)
    };
    let shown = |ui: &Harness, id: &str| widgets::find(&ui.app, id).is_ok();
    let saved = || std::fs::read_to_string(&layout_file).unwrap_or_default();
    let rect = |ui: &Harness, id: &str| widgets::find(&ui.app, id).expect(id).rect();
    let pane_size_command = |ui: &mut Harness, params: serde_json::Value| {
        let result = ui.editor.commands.execute("view.pane_size", &params);
        ui.render();
        result
    };

    let (mut ui, library) = launch();
    // The grid's one pane is the Archive sidebar (#228).
    assert!(shown(&ui, "splitter.sidebar"));
    assert!(!shown(&ui, "splitter.side"));
    assert!(!shown(&ui, "splitter.filmstrip"));
    assert!(ui.editor.commands.is_enabled("view.pane_size"));
    let panes = layout::inspect(&ui.app)["panes"].clone();
    assert_eq!(
        panes
            .as_object()
            .map(|panes| panes.keys().map(String::as_str).collect::<Vec<_>>()),
        Some(vec!["side"]),
        "{panes}"
    );
    assert_eq!(panes["side"]["size"], 280.0);

    ui.press_key(Key::Home);
    ui.key('d');
    ui.render();
    assert_eq!(layout::View::of(&ui.app), layout::View::Develop);
    for (id, label, size) in [
        ("splitter.side", "Develop Panel Width", 280.0),
        ("splitter.filmstrip", "Filmstrip Height", 80.0),
    ] {
        let widget = widgets::find(&ui.app, id).expect(id).to_json();
        assert_eq!(widget["role"], "slider", "{widget}");
        assert_eq!(widget["label"], label, "{widget}");
        assert_eq!(widget["value"], size, "{widget}");
        assert_eq!(widget["minimum"], size, "{widget}");
    }
    assert_eq!(
        pane_json(&ui, "side"),
        serde_json::json!({ "size": 280.0, "default": 280.0, "max": 448.0 }),
        "the side panel grows to 40 % of 1120 px"
    );
    assert_eq!(
        pane_json(&ui, "filmstrip"),
        serde_json::json!({ "size": 80.0, "default": 80.0, "max": 252.0, "thumbnail": 56.0 }),
        "the filmstrip grows to 35 % of the 720 px below the window's menu bar"
    );
    let (_, splitter_top, splitter_width, _) = rect(&ui, "splitter.filmstrip");
    let (_, filmstrip_top, ..) = rect(&ui, "filmstrip");
    assert!(
        splitter_top < filmstrip_top && splitter_width > 700.0,
        "across the top of the filmstrip"
    );
    let slider = rect(&ui, "slider.light.exposure");
    let texture = (
        ui.app.get_requested_texture_width(),
        ui.app.get_requested_texture_height(),
    );

    // Dragging the side panel's splitter left widens it live, and keeps
    // the width on release; only the sliders' tracks grow.
    drag_widget(&mut ui, "splitter.side", (-120.0, 0.0), |ui| {
        assert_eq!(pane_size(ui, "side"), 400.0, "live");
        assert!(!saved().contains("side_width"), "kept on release");
    });
    assert_eq!(pane_size(&ui, "side"), 400.0);
    assert!(saved().contains("develop.side_width=400"), "{}", saved());
    let wide = rect(&ui, "slider.light.exposure");
    assert_eq!(wide.0, slider.0 - 120.0, "the label keeps its width");
    assert_eq!(wide.2, slider.2 + 120.0, "the value keeps its width");
    assert_eq!(
        ui.app.get_requested_texture_width(),
        texture.0 - 120,
        "the photo refits"
    );

    // The filmstrip's splitter heightens it, and its thumbnails with it.
    drag_widget(&mut ui, "splitter.filmstrip", (0.0, -100.0), |_| {});
    assert_eq!(pane_size(&ui, "filmstrip"), 180.0);
    assert_eq!(pane_json(&ui, "filmstrip")["thumbnail"], 156.0);
    assert_eq!(ui.app.get_requested_texture_height(), texture.1 - 100);
    let tiles: Vec<f32> = strip_tiles(&ui.app).iter().map(|tile| tile.x).collect();
    assert!(tiles.len() >= 2, "{tiles:?}");
    assert_eq!(tiles[1] - tiles[0], 162.0, "thumbnails 156 px apart by 6");
    assert!(
        saved().contains("develop.filmstrip_height=180"),
        "{}",
        saved()
    );

    // Neither grows past its bound, nor shrinks below today's size.
    drag_widget(&mut ui, "splitter.side", (-1_000.0, 0.0), |_| {});
    assert_eq!(pane_size(&ui, "side"), 448.0);
    drag_widget(&mut ui, "splitter.filmstrip", (0.0, -1_000.0), |_| {});
    assert_eq!(pane_size(&ui, "filmstrip"), 252.0);
    drag_widget(&mut ui, "splitter.filmstrip", (0.0, 1_000.0), |_| {});
    assert_eq!(pane_size(&ui, "filmstrip"), 80.0);
    assert!(
        !saved().contains("filmstrip_height"),
        "the default is not kept"
    );

    // Focused, its arrow keys move it; a screen reader steps it too.
    let side = widgets::find(&ui.app, "splitter.side").expect("splitter");
    let scope = side.item().first_child().expect("its focus scope");
    WindowInner::from_pub(ui.app.window()).set_focus_item(&scope, true, FocusReason::Programmatic);
    ui.press_key(Key::RightArrow);
    ui.render();
    assert_eq!(pane_size(&ui, "side"), 438.0, "right narrows it");
    ui.press_key(Key::LeftArrow);
    ui.press_key(Key::LeftArrow);
    ui.render();
    assert_eq!(
        pane_size(&ui, "side"),
        448.0,
        "left widens it, up to its bound"
    );
    ui.press_key(Key::UpArrow);
    ui.render();
    assert_eq!(pane_size(&ui, "side"), 448.0, "not across");
    side.item()
        .accessible_action(&AccessibilityAction::Decrement);
    ui.render();
    assert_eq!(pane_size(&ui, "side"), 438.0);
    side.item()
        .accessible_action(&AccessibilityAction::Increment);
    ui.render();
    assert_eq!(pane_size(&ui, "side"), 448.0);
    ui.app.invoke_focus_current();

    // A double-click resets it.
    double_click_widget(&mut ui, "splitter.side");
    assert_eq!(pane_size(&ui, "side"), 280.0);
    assert!(!saved().contains("side_width"), "{}", saved());
    assert_eq!(rect(&ui, "slider.light.exposure"), slider);

    // `view.pane_size` sets and resets it, within the same bounds.
    pane_size_command(
        &mut ui,
        serde_json::json!({ "pane": "side", "size": 9_000 }),
    )
    .expect("pane size");
    assert_eq!(pane_size(&ui, "side"), 448.0);
    pane_size_command(&mut ui, serde_json::json!({ "pane": "side", "size": 1 }))
        .expect("pane size");
    assert_eq!(pane_size(&ui, "side"), 280.0);
    assert!(pane_size_command(&mut ui, serde_json::json!({ "pane": "photo" })).is_err());
    pane_size_command(&mut ui, serde_json::json!({ "pane": "side", "size": 420 }))
        .expect("pane size");
    pane_size_command(
        &mut ui,
        serde_json::json!({ "pane": "filmstrip", "size": 200 }),
    )
    .expect("pane size");

    // A smaller window clamps them; a larger one brings them back.
    ui.app
        .window()
        .set_size(slint::LogicalSize::new(800.0, 500.0));
    ui.render();
    assert_eq!(pane_size(&ui, "side"), 320.0, "40 % of 800 px");
    assert_eq!(pane_size(&ui, "filmstrip"), 161.0, "35 % of 460 px");
    let (photo_width, photo_height) = (
        ui.app.get_requested_texture_width(),
        ui.app.get_requested_texture_height(),
    );
    assert!(
        photo_width >= 400 && photo_height >= 200,
        "{photo_width}x{photo_height}"
    );
    ui.app
        .window()
        .set_size(slint::LogicalSize::new(WIDTH as f32, HEIGHT as f32));
    ui.render();
    assert_eq!(pane_size(&ui, "side"), 420.0);
    assert_eq!(pane_size(&ui, "filmstrip"), 200.0);

    // Tab hides the side panel and its splitter; showing it brings back
    // its width. Shift+Tab hides both splitters.
    ui.press_key(Key::Tab);
    ui.render();
    assert!(!shown(&ui, "splitter.side"));
    assert!(shown(&ui, "splitter.filmstrip"));
    assert_eq!(pane_size(&ui, "side"), 420.0, "kept while hidden");
    ui.press_key(Key::Tab);
    ui.render();
    assert!(shown(&ui, "splitter.side"));
    assert_eq!(rect(&ui, "slider.light.exposure").2, slider.2 + 140.0);
    ui.shortcut(&[Key::Shift], Key::Tab.into());
    ui.render();
    assert!(!shown(&ui, "splitter.side"));
    assert!(!shown(&ui, "splitter.filmstrip"));
    ui.shortcut(&[Key::Shift], Key::Tab.into());
    ui.render();
    assert_eq!(pane_size(&ui, "filmstrip"), 200.0);

    // Compare has its own filmstrip height, and no side panel.
    ui.key('c');
    ui.render();
    assert_eq!(layout::View::of(&ui.app), layout::View::Compare);
    assert!(!shown(&ui, "splitter.side"));
    assert_eq!(pane_json(&ui, "side"), serde_json::Value::Null);
    assert_eq!(pane_size(&ui, "filmstrip"), 80.0);
    drag_widget(&mut ui, "splitter.filmstrip", (0.0, -60.0), |_| {});
    assert_eq!(pane_size(&ui, "filmstrip"), 140.0);
    assert!(
        pane_size_command(&mut ui, serde_json::json!({ "pane": "side", "size": 300 })).is_err()
    );
    ui.key('d');
    ui.render();
    assert_eq!(pane_size(&ui, "filmstrip"), 200.0);
    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let remembered = saved();
    for line in [
        "develop.side_width=420",
        "develop.filmstrip_height=200",
        "compare.filmstrip_height=140",
    ] {
        assert!(remembered.contains(line), "{line} in {remembered}");
    }

    // The next launch remembers them (on a thread of its own: Slint's
    // platform is set once per thread).
    std::thread::scope(|scope| {
        scope
            .spawn(|| {
                let (mut ui, library) = launch();
                ui.press_key(Key::Home);
                ui.key('d');
                ui.render();
                assert_eq!(pane_size(&ui, "side"), 420.0);
                assert_eq!(pane_size(&ui, "filmstrip"), 200.0);
                assert_eq!(pane_json(&ui, "filmstrip")["thumbnail"], 176.0);
                ui.key('c');
                ui.render();
                assert_eq!(pane_size(&ui, "filmstrip"), 140.0);
                library.borrow_mut().shutdown();
            })
            .join()
            .expect("second launch");
    });
    let _ = std::fs::remove_dir_all(&workspace);
}

/// #160: a wider Develop panel gives the sliders, not their labels or
/// values, the room, so a pixel of drag moves a slider less; an
/// Alt/Option-drag still previews the sharpening mask (#127).
pub(super) fn a_wider_develop_panel_gives_finer_sliders_and_keeps_the_alt_drag_preview() {
    use crate::control::widgets;
    use crate::develop::detail_preview_name;

    let workspace =
        std::env::temp_dir().join(format!("desktop-wide-panel-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let source = workspace.join("photo.pef");
    std::fs::write(&source, b"raw").expect("source");
    let catalog = workspace.join("catalog.sqlite3");
    let mut ui = Harness::new(&catalog, &source);
    layout::install(&ui.app, &ui.editor.commands, Some(&catalog), || {});
    ui.render();

    // How far exposure moves for a 20 px drag on its track.
    let per_drag = |ui: &mut Harness| {
        let slider = widgets::find(&ui.app, "slider.light.exposure").expect("slider");
        let from = slider.point(0.5, 0.5);
        ui.press(from.x, from.y);
        let start = ui.live_exposure();
        ui.wait(16);
        ui.dispatch(WindowEvent::PointerMoved {
            position: LogicalPosition::new(from.x + 20.0, from.y),
        });
        let moved = ui.live_exposure() - start;
        ui.release(from.x + 20.0, from.y);
        ui.wait(1_000);
        ui.render();
        (moved, slider.rect().2)
    };
    let (narrow, narrow_width) = per_drag(&mut ui);
    ui.editor
        .commands
        .execute(
            "view.pane_size",
            &serde_json::json!({ "pane": "side", "size": 448 }),
        )
        .expect("widen");
    ui.render();
    let (fine, wide_width) = per_drag(&mut ui);
    assert_eq!(wide_width, narrow_width + 168.0);
    assert!(narrow > 0.0 && fine > 0.0, "{narrow} {fine}");
    assert!(
        fine < narrow * 0.8,
        "finer: {fine} EV per 20 px, from {narrow}"
    );

    // Alt-drag on Masking previews the mask until release.
    let slider = scroll_panel_to(&mut ui, "slider.detail.sharpen_masking");
    let from = slider.point(0.5, 0.5);
    ui.dispatch(WindowEvent::KeyPressed {
        text: Key::Alt.into(),
    });
    ui.press(from.x, from.y);
    ui.wait(16);
    ui.dispatch(WindowEvent::PointerMoved {
        position: LogicalPosition::new(from.x + 20.0, from.y),
    });
    assert_eq!(
        detail_preview_name(ui.editor.develop.detail_preview()),
        "mask"
    );
    ui.release(from.x + 20.0, from.y);
    ui.dispatch(WindowEvent::KeyReleased {
        text: Key::Alt.into(),
    });
    assert_eq!(
        detail_preview_name(ui.editor.develop.detail_preview()),
        "off"
    );
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// #160: dragging a splitter refits the photo live, through the same path
/// as a window resize, without developing it again: no source, linear or
/// spatial stage runs, only the final pass. Needs a GPU adapter; passes
/// without one.
pub(super) fn dragging_a_splitter_refits_the_photo_without_developing_it_again() {
    require_raw_fixtures!(@three);
    let Some(compositor) = headless_compositor() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    let fixtures = three_fixtures();
    let workspace =
        std::env::temp_dir().join(format!("desktop-splitter-refit-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let catalog = workspace.join("catalog.sqlite3");
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };
    let mut ui = Harness::start(&catalog);
    ui.editor.develop.start_on(compositor);
    let library = super::test_library(&ui, paths);
    library.borrow_mut().set_caps_lock_probe(|| false);
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    library.borrow_mut().open_folder(&fixtures).expect("open");
    browse::show_grid(&ui.app, &library);
    wait_for_grid(&mut ui, &library, 3);
    ui.press_key(Key::Home);
    ui.key('d');
    ui.render();
    pump_develop(&ui, "open");
    let settle = |ui: &Harness, stage: &str| {
        let deadline = Instant::now() + Duration::from_secs(300);
        loop {
            ui.editor.develop.pump();
            slint::platform::update_timers_and_animations();
            assert_eq!(*ui.editor.fatal_error.borrow(), None, "{stage}");
            if ui.editor.develop.render_report().settled {
                break;
            }
            assert!(Instant::now() < deadline, "{stage}: timed out");
            std::thread::sleep(Duration::from_millis(2));
        }
    };
    let runs = |ui: &Harness| ui.editor.develop.render_report().stats.expect("stats").runs;
    settle(&ui, "opened");
    let before = runs(&ui);
    let texture = ui.app.get_requested_texture_width();

    let presented = |ui: &Harness| runs(ui).final_pass;
    drag_widget(&mut ui, "splitter.side", (-160.0, 0.0), |ui| {
        // Mid-drag the photo already refits to the narrower viewport.
        let composed = presented(ui);
        assert_eq!(ui.app.get_requested_texture_width(), texture - 160);
        settle(ui, "mid-drag");
        assert!(presented(ui) > composed, "a refit frame mid-drag");
    });
    settle(&ui, "side panel");
    drag_widget(&mut ui, "splitter.filmstrip", (0.0, -120.0), |ui| {
        ui.editor.develop.pump();
    });
    settle(&ui, "filmstrip");
    double_click_widget(&mut ui, "splitter.side");
    settle(&ui, "reset");
    let after = runs(&ui);
    assert_eq!(ui.app.get_requested_texture_width(), texture);
    assert_eq!(
        (after.source, after.linear, after.spatial),
        (before.source, before.linear, before.spatial),
        "refitting develops nothing again"
    );
    assert!(after.final_pass > before.final_pass, "it refits: {after:?}");
    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

legacy_checks!(layout_checks;
    tab_and_shift_tab_hide_panels_per_view_and_are_remembered,
    the_develop_scroll_bar_sits_in_a_gutter_beside_the_controls,
    splitters_resize_the_side_panel_and_filmstrip_per_view_and_are_remembered,
    a_wider_develop_panel_gives_finer_sliders_and_keeps_the_alt_drag_preview,
    dragging_a_splitter_refits_the_photo_without_developing_it_again,
);
