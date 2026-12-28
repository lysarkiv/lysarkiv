//! Cmd no longer stays held after its release went missing (#397), for
//! example when Cmd was let go while the native photo menu was open, or
//! while another window had the keyboard. Each check presses Cmd in Slint
//! with no release, then feeds the window's winit event handler what winit
//! would report, without telling Slint the window went inactive.

use slint::winit_030::EventResult;
use slint::winit_030::winit::event::{Modifiers as WinitModifiers, WindowEvent as WinitEvent};
use slint::winit_030::winit::keyboard::ModifiersState;

use super::*;
use crate::control::widgets;
use crate::window_session;

/// A window on a disposable catalog of the three fixtures, in the grid,
/// with Cmd pressed after a plain click on the first photo.
fn cmd_down(name: &str) -> (Harness, Rc<RefCell<LibraryController>>, PathBuf) {
    let workspace =
        std::env::temp_dir().join(format!("desktop-modifier-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let catalog = workspace.join("catalog.sqlite3");
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };
    let mut ui = Harness::start(&catalog);
    let library = super::test_library(&ui, paths);
    library.borrow_mut().set_caps_lock_probe(|| false);
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    library
        .borrow_mut()
        .open_folder(&three_fixtures())
        .expect("open");
    browse::show_grid(&ui.app, &library);
    wait_for_grid(&mut ui, &library, 3);
    click_tile(&mut ui, 0);
    assert_eq!(selection(&library), (1, Some(0)));
    ui.dispatch(WindowEvent::KeyPressed {
        text: Key::Control.into(),
    });
    (ui, library, workspace)
}

fn click_tile(ui: &mut Harness, index: usize) {
    let at = widgets::find(&ui.app, &format!("grid.{index}"))
        .unwrap_or_else(|error| panic!("{error}"))
        .point(0.5, 0.5);
    ui.click(at.x, at.y);
    ui.render();
}

/// How many photos are selected, and the current one's grid index.
fn selection(library: &RefCell<LibraryController>) -> (usize, Option<usize>) {
    let library = library.borrow();
    (library.selected_photos().len(), library.selected_index())
}

fn handle(ui: &Harness, events: &[WinitEvent]) {
    let handle = window_session::event_handler(&ui.app, |_| {});
    for event in events {
        assert!(matches!(handle(event), EventResult::Propagate));
    }
}

/// A plain click selects only that photo, and the arrows move.
fn assert_cmd_released(ui: &mut Harness, library: &RefCell<LibraryController>) {
    click_tile(ui, 2);
    assert_eq!(
        selection(library),
        (1, Some(2)),
        "a plain click selects one photo"
    );
    ui.press_key(Key::LeftArrow);
    ui.render();
    assert_eq!(selection(library), (1, Some(1)), "Left moves");
}

/// winit reports no modifiers held, as it does at the next click or key
/// after Cmd was let go in the native menu.
#[test]
fn cmd_released_when_winit_reports_no_modifiers() {
    require_raw_fixtures!(@three);
    crate::assert_test_mode();
    let (mut ui, library, workspace) = cmd_down("reported");
    handle(
        &ui,
        &[WinitEvent::ModifiersChanged(WinitModifiers::default())],
    );
    assert_cmd_released(&mut ui, &library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// The window loses and regains the keyboard, but Slint never sees it go
/// inactive (its focus event came late): the keys held now, none in the
/// check, decide.
#[test]
fn cmd_released_after_focus_comes_back() {
    require_raw_fixtures!(@three);
    crate::assert_test_mode();
    let (mut ui, library, workspace) = cmd_down("focus");
    handle(
        &ui,
        &[WinitEvent::Focused(false), WinitEvent::Focused(true)],
    );
    assert_cmd_released(&mut ui, &library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}

/// Cmd still held per winit: a click still adds to the selection.
#[test]
fn cmd_held_still_adds_to_the_selection() {
    require_raw_fixtures!(@three);
    crate::assert_test_mode();
    let (mut ui, library, workspace) = cmd_down("held");
    let cmd = if cfg!(target_os = "macos") {
        ModifiersState::SUPER
    } else {
        ModifiersState::CONTROL
    };
    handle(&ui, &[WinitEvent::ModifiersChanged(cmd.into())]);
    click_tile(&mut ui, 2);
    assert_eq!(selection(&library).0, 2);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}
