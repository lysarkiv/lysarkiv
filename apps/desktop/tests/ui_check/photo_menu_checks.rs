//! The menu a right-click on a photo opens (#385).

use super::*;
use crate::control::widgets;

/// Right-presses the middle of widget `id` and lets go at once, which
/// opens the photo's menu there without choosing an item.
fn right_click(ui: &mut Harness, id: &str) {
    let at = widgets::find(&ui.app, id)
        .unwrap_or_else(|error| panic!("{error}"))
        .point(0.5, 0.5);
    ui.dispatch(WindowEvent::PointerMoved { position: at });
    ui.dispatch(WindowEvent::PointerPressed {
        position: at,
        button: PointerEventButton::Right,
    });
    ui.wait(40);
    ui.dispatch(WindowEvent::PointerReleased {
        position: at,
        button: PointerEventButton::Right,
    });
    ui.wait(1_000);
    ui.render();
}

/// Chooses `title` in the open photo menu.
fn choose(ui: &mut Harness, title: &str) {
    let (at, _) = popup_item(ui, title).unwrap_or_else(|| panic!("no {title} in the photo menu"));
    ui.click(at.x, at.y);
    ui.render();
}

fn menu_open(ui: &Harness) -> bool {
    use i_slint_core::window::WindowInner;
    !WindowInner::from_pub(ui.app.window())
        .active_popups()
        .is_empty()
}

/// Right-clicking a photo in the grid, Survey, the Loupe, Develop, the
/// filmstrip and Compare opens the photo's menu for it (selecting it first
/// when the commands do not already apply to it), and Copy File Path and
/// Copy File Name put the right text on the (test) clipboard.
#[test]
fn right_click_opens_the_photo_menu_in_every_view() {
    crate::assert_test_mode();
    let fixtures = three_fixtures();
    let workspace = std::env::temp_dir().join(format!("desktop-photo-menu-{}", std::process::id()));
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
    library.borrow_mut().open_folder(&fixtures).expect("open");
    browse::show_grid(&ui.app, &library);
    wait_for_grid(&mut ui, &library, 3);
    let app = ui.app.clone_strong();
    let commands = Rc::clone(&ui.editor.commands);
    let ids = grid_ids(&library);
    let path = |index: usize| {
        library
            .borrow()
            .photo(&ids[index])
            .expect("photo")
            .path
            .clone()
    };
    let name = |index: usize| {
        path(index)
            .file_name()
            .expect("name")
            .to_string_lossy()
            .into_owned()
    };
    let clipboard = |app: &AppWindow| crate::clipboard::text(app).unwrap_or_default();
    let open = |ui: &Harness| ui.editor.edits.borrow().photo_id().cloned();
    assert!(clipboard(&app).is_empty(), "the check's own clipboard");

    // The grid: a photo outside the selection is selected alone first.
    ui.press_key(Key::Home);
    assert_eq!(library.borrow().selection_ids(), vec![ids[0].clone()]);
    right_click(&mut ui, "grid.2");
    assert!(menu_open(&ui), "the photo menu");
    assert_eq!(library.borrow().selection_ids(), vec![ids[2].clone()]);
    ui.snapshot("photo-menu-grid");
    choose(&mut ui, "Copy File Path");
    assert!(!menu_open(&ui));
    assert_eq!(clipboard(&app), path(2).display().to_string());

    // One inside a multiple selection keeps it, and the commands apply to
    // all of it: a path or name per line, in grid order.
    ui.shortcut(&[Key::Control], 'a');
    assert_eq!(library.borrow().selection_ids().len(), 3);
    right_click(&mut ui, "grid.1");
    assert_eq!(library.borrow().selection_ids().len(), 3, "kept");
    choose(&mut ui, "Copy File Path");
    let all: Vec<String> = (0..3).map(|i| path(i).display().to_string()).collect();
    assert_eq!(clipboard(&app), all.join("\n"));
    right_click(&mut ui, "grid.0");
    choose(&mut ui, "Copy File Name");
    let names: Vec<String> = (0..3).map(name).collect();
    assert_eq!(clipboard(&app), names.join("\n"));
    // Culling from the menu is the culling command: all three are picked.
    right_click(&mut ui, "grid.0");
    choose(&mut ui, "Pick  (P)");
    for id in &ids {
        let culling = library.borrow().culling_of(id).expect("culling");
        assert_eq!(culling.flag, Flag::Picked);
    }

    // The Photo menu's own items, with their shortcuts.
    ui.press_key(Key::Home);
    ui.shortcut(&[Key::Control, Key::Alt], 'c');
    assert_eq!(clipboard(&app), path(0).display().to_string());
    ui.shortcut(&[Key::Control, Key::Alt, Key::Shift], 'c');
    assert_eq!(clipboard(&app), name(0));
    let (at, _) = menu_item(&mut ui, "Photo", "Copy File Path");
    ui.click(at.x, at.y);
    assert_eq!(clipboard(&app), path(0).display().to_string());

    // Survey: another photo becomes active first.
    ui.shortcut(&[Key::Control], 'a');
    ui.key('n');
    ui.render();
    assert!(crate::survey::active(&app));
    let active = library.borrow().survey_active().expect("active");
    let other = (0..3).find(|i| ids[*i] != active).expect("another");
    right_click(&mut ui, &format!("survey.{other}"));
    assert!(menu_open(&ui));
    assert_eq!(library.borrow().survey_active(), Some(ids[other].clone()));
    ui.snapshot("photo-menu-survey");
    choose(&mut ui, "Copy File Name");
    assert_eq!(clipboard(&app), name(other));
    ui.key('g');
    ui.render();

    // The Loupe: its photo.
    ui.press_key(Key::Home);
    ui.press_key(Key::RightArrow);
    ui.key('e');
    ui.render();
    assert!(crate::loupe::active(&app));
    right_click(&mut ui, "develop.viewport");
    assert!(menu_open(&ui));
    choose(&mut ui, "Copy File Name");
    assert_eq!(clipboard(&app), name(1));

    // Develop: its photo. Remove Photo… is greyed out there, as in the
    // Photo menu: choosing it does nothing.
    ui.key('d');
    ui.render();
    assert_eq!(layout::View::of(&app), layout::View::Develop);
    assert_eq!(open(&ui), Some(ids[1].clone()));
    right_click(&mut ui, "develop.viewport");
    assert!(menu_open(&ui));
    ui.snapshot("photo-menu-develop");
    assert!(!commands.is_enabled("library.photos.remove"));
    choose(&mut ui, "Remove Photo…");
    assert!(!app.global::<RemovePhotosState>().get_open());
    if menu_open(&ui) {
        ui.press_key(Key::Escape);
        ui.render();
    }
    right_click(&mut ui, "develop.viewport");
    choose(&mut ui, "Copy File Path");
    assert_eq!(clipboard(&app), path(1).display().to_string());

    // The filmstrip: another photo opens first.
    right_click(&mut ui, "filmstrip.2");
    assert!(menu_open(&ui));
    assert_eq!(open(&ui), Some(ids[2].clone()));
    choose(&mut ui, "Copy File Name");
    assert_eq!(clipboard(&app), name(2));

    // Compare: the side pressed becomes active, and the menu is its.
    ui.key('g');
    ui.render();
    install_input(&ui.app, Rc::clone(&ui.editor.develop) as Rc<dyn InputHost>);
    ui.press_key(Key::Home);
    ui.shortcut(&[Key::Shift], Key::RightArrow.into());
    ui.key('c');
    ui.render();
    assert!(app.global::<CompareState>().get_active());
    right_click(&mut ui, "compare.candidate");
    assert!(menu_open(&ui));
    assert_eq!(app.global::<CompareState>().get_active_pane(), 1);
    ui.snapshot("photo-menu-compare");
    choose(&mut ui, "Copy File Name");
    assert_eq!(clipboard(&app), name(1));
    right_click(&mut ui, "compare.select");
    assert_eq!(app.global::<CompareState>().get_active_pane(), 0);
    choose(&mut ui, "Copy File Name");
    assert_eq!(clipboard(&app), name(0));

    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}
