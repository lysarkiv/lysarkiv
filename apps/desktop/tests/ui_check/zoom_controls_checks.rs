use super::*;
use crate::control::widgets;
use serde_json::json;

fn shown(ui: &mut Harness, id: &str) -> bool {
    ui.render();
    widgets::find(&ui.app, id).is_ok()
}

#[test]
fn zoom_controls_are_shared_by_develop_and_compare_and_remembered() {
    let (mut ui, workspace, _) = crop_view_harness("zoom-controls");
    let catalog = workspace.join("catalog.sqlite3");
    let install_layout = |ui: &Harness| {
        layout::install(&ui.app, &ui.editor.commands, Some(&catalog), || {});
    };
    install_layout(&ui);
    let host = Rc::new(ViewHost {
        app: ui.app.as_weak(),
        input: RefCell::new(ViewInput::new(1.0)),
        view: RefCell::new(Recorder {
            state: ViewState::new(
                IMAGE,
                (
                    ui.app.get_requested_texture_width() as u32,
                    ui.app.get_requested_texture_height() as u32,
                ),
            ),
            anchor: None,
            motion: None,
        }),
    });
    install_input(&ui.app, Rc::clone(&host) as Rc<dyn InputHost>);
    publish_view(&ui.app, &host.state(), true);
    assert!(shown(&mut ui, "develop.zoom_bar"), "shown by default");
    let fit = widgets::find(&ui.app, "button:Fit")
        .expect("Fit button")
        .point(0.5, 0.5);
    ui.dispatch(WindowEvent::PointerMoved { position: fit });
    assert!(shown(&mut ui, "develop.zoom_keys"), "hover shows the hints");

    let commands = Rc::clone(&ui.editor.commands);
    let controls = |params| {
        commands
            .execute("view.zoom_controls", &params)
            .expect("Zoom Controls menu command");
    };
    controls(json!({}));
    assert!(!shown(&mut ui, "develop.zoom_bar"));
    assert!(!shown(&mut ui, "develop.zoom_keys"));

    ui.key('z');
    assert_eq!(host.state().zoom(), 1.0, "Z still zooms while hidden");
    ui.key('f');
    assert!(host.state().is_fit(), "F still fits while hidden");
    ui.click(220.0, 300.0);
    assert_eq!(host.state().zoom(), 1.0, "click zoom still works");

    let app = ui.app.clone_strong();
    let compare = app.global::<CompareState>();
    compare.set_candidate_ready(true);
    compare.set_active(true);
    layout::sync(&app);
    assert!(shown(&mut ui, "compare.select"));
    assert!(shown(&mut ui, "compare.candidate"));
    for id in ["develop.zoom_bar", "compare.zoom_bar"] {
        assert!(!shown(&mut ui, id), "{id} stays hidden in Compare");
    }
    controls(json!({"shown": true}));
    for id in ["develop.zoom_bar", "compare.zoom_bar"] {
        assert!(shown(&mut ui, id), "{id} is restored from Compare");
    }
    let candidate_fit = widgets::find(&ui.app, "button:Fit#2")
        .expect("candidate Fit button")
        .point(0.5, 0.5);
    ui.dispatch(WindowEvent::PointerMoved {
        position: candidate_fit,
    });
    assert!(shown(&mut ui, "compare.zoom_keys"));
    controls(json!({"shown": false}));
    assert!(!shown(&mut ui, "compare.zoom_keys"));

    compare.set_active(false);
    layout::sync(&app);
    assert!(!shown(&mut ui, "develop.zoom_bar"));
    controls(json!({"shown": true}));
    assert!(shown(&mut ui, "develop.zoom_bar"));
    ui.key('r');
    assert!(app.global::<CropState>().get_active());
    assert!(!shown(&mut ui, "develop.zoom_bar"), "hidden while cropping");
    ui.press_key(Key::Escape);
    assert!(!app.global::<CropState>().get_active());
    // The headless crop controller has no rendered frame to publish.
    publish_view(&ui.app, &host.state(), true);
    assert!(shown(&mut ui, "develop.zoom_bar"));
    controls(json!({"shown": false}));

    drop(app);
    drop(commands);
    drop(ui);
    std::thread::scope(|scope| {
        scope
            .spawn(|| {
                let mut ui = Harness::new(&catalog, &workspace.join("photo.raf"));
                install_layout(&ui);
                ui.app.global::<DevelopInput>().set_ready(true);
                assert!(!shown(&mut ui, "develop.zoom_bar"), "hidden after restart");
                ui.editor
                    .commands
                    .execute("view.zoom_controls", &json!({}))
                    .expect("show after restart");
                assert!(shown(&mut ui, "develop.zoom_bar"));
            })
            .join()
            .expect("second launch");
    });
    std::fs::remove_dir_all(&workspace).expect("clean up zoom controls check");
}
