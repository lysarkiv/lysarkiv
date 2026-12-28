use super::grid_return_checks::{assert_current_visible, close, open_grid, settle_layout};
use super::*;

#[test]
fn survey_return_keeps_grid_position_and_reveals_changed_current() {
    require_raw_fixtures!(["pentax-k10d-iso100.pef"]);
    let (workspace, mut ui, library) = open_grid("survey-return");
    let app = ui.app.clone_strong();
    let state = app.global::<LibraryState>();
    for (info, header) in [(false, true), (true, true), (true, false)] {
        ui.editor
            .commands
            .execute("view.info", &serde_json::json!({ "shown": info }))
            .expect("Info");
        ui.editor
            .commands
            .execute("view.header", &serde_json::json!({ "shown": header }))
            .expect("header");
        for (indices, target) in [([90, 91], None), ([15, 90], Some(0)), ([90, 119], Some(1))] {
            let photos: Vec<PhotoId> = indices
                .iter()
                .map(|&index| library.borrow().photos()[index].id.clone())
                .collect();
            library
                .borrow_mut()
                .select_ids(&photos, &photos[usize::from(target == Some(0))]);
            settle_layout(&mut ui);
            let scroll = state.get_viewport_y();
            assert!(scroll < -500.0, "starts beyond the first rows");
            let current = library.borrow().selected_id().cloned();
            ui.key('n');
            settle_layout(&mut ui);
            assert!(app.global::<SurveyState>().get_active());
            assert_eq!(crate::control::widgets::find(&ui.app, "info").is_ok(), info);
            if info {
                let (survey_x, _, survey_width, _) =
                    crate::control::widgets::find(&ui.app, "survey")
                        .expect("Survey")
                        .rect();
                let (info_x, _, info_width, _) = crate::control::widgets::find(&ui.app, "info")
                    .expect("Info")
                    .rect();
                assert!(
                    survey_x + survey_width <= info_x,
                    "Survey {survey_x}..{} and Info {info_x}..{} must not overlap",
                    survey_x + survey_width,
                    info_x + info_width
                );
                assert_eq!(survey_x + survey_width, info_x, "Info follows Survey");
                assert_eq!(
                    info_x + info_width,
                    ui.app.window().size().width as f32,
                    "Info fills the reserved right strip"
                );
            }
            if let Some(target) = target {
                library
                    .borrow_mut()
                    .survey_activate(target)
                    .expect("activate");
            }
            ui.key('g');
            settle_layout(&mut ui);
            assert!(!app.global::<SurveyState>().get_active());
            assert_eq!(library.borrow().selection_ids(), photos);
            if let Some(target) = target {
                assert_eq!(library.borrow().selected_id(), Some(&photos[target]));
            } else {
                assert_eq!(library.borrow().selected_id().cloned(), current);
                assert_eq!(
                    state.get_viewport_y(),
                    scroll,
                    "Info={info}, header={header}"
                );
            }
            assert_current_visible(&ui, library.borrow().selected_index().expect("current"));
        }
    }
    close(workspace, ui, library);
}

#[test]
fn survey_return_does_not_scroll_to_an_unchanged_offscreen_current() {
    require_raw_fixtures!(["pentax-k10d-iso100.pef"]);
    let (workspace, mut ui, library) = open_grid("survey-return-offscreen");
    let app = ui.app.clone_strong();
    let state = app.global::<LibraryState>();
    let photos: Vec<PhotoId> = library.borrow().photos()[90..92]
        .iter()
        .map(|photo| photo.id.clone())
        .collect();
    library.borrow_mut().select_ids(&photos, &photos[0]);
    settle_layout(&mut ui);
    state.set_viewport_y(-2000.0);
    settle_layout(&mut ui);
    assert!(crate::control::widgets::find(&ui.app, "grid.90").is_err());
    let scroll = state.get_viewport_y();
    ui.key('n');
    settle_layout(&mut ui);
    assert!(app.global::<SurveyState>().get_active());
    ui.press_key(Key::Escape);
    settle_layout(&mut ui);
    assert!(!app.global::<SurveyState>().get_active());
    assert_eq!(library.borrow().selected_id(), Some(&photos[0]));
    assert_eq!(library.borrow().selection_ids(), photos);
    assert_eq!(state.get_viewport_y(), scroll);
    close(workspace, ui, library);
}
