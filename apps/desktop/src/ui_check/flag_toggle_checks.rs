//! Flags toggle like colour labels (#314): P on photos that are all Picked
//! already unflags them, and X on all Rejected; U stays Unflag. Each press
//! is one undo step, named Unflag in the Undo menu, the status line and
//! Develop's toast, and auto-advance moves on as it did before.

use std::cell::RefCell;
use std::rc::Rc;

use catalog_sqlite::{Culling, Flag, PhotoId};
use slint::ComponentHandle;
use slint::platform::Key;

use super::{Harness, three_fixtures, tile_at, wait_for_grid};
use crate::library::{self, LibraryController};
use crate::{CullState, LibraryState, browse};

#[test]
fn flags_toggle_off_on_one_photo_and_a_batch_as_one_undo_step() {
    let fixtures = three_fixtures();
    let workspace =
        std::env::temp_dir().join(format!("desktop-flag-toggle-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    std::fs::create_dir_all(&workspace).expect("workspace");
    let catalog = workspace.join("catalog.sqlite3");
    let paths = library::LibraryPaths {
        catalog: catalog.clone(),
        cache_dir: workspace.join("cache"),
    };

    let mut ui = Harness::start(&catalog);
    let library = Rc::new(RefCell::new(LibraryController::new(
        &ui.app,
        Some(paths),
        crate::ui_check::fake_mounts::fake_mounts(),
    )));
    library.borrow_mut().set_caps_lock_probe(|| false);
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    library.borrow_mut().open_folder(&fixtures).expect("open");
    browse::show_grid(&ui.app, &library);
    wait_for_grid(&mut ui, &library, 3);
    let app = ui.app.clone_strong();
    let cull = app.global::<CullState>();
    let ids: Vec<PhotoId> = library
        .borrow()
        .photos()
        .iter()
        .map(|photo| photo.id.clone())
        .collect();
    let state_of = |index: usize| library.borrow().culling_of(&ids[index]).expect("culling");
    let flag = |index: usize| state_of(index).flag;
    let status = || app.global::<LibraryState>().get_status_label().to_string();
    let selected = || library.borrow().selected_id().cloned();

    // One photo: P picks, and P again unflags it, keeping its stars.
    ui.press_key(Key::Home);
    ui.key('3');
    ui.key('p');
    assert_eq!(flag(0), Flag::Picked);
    assert_eq!(cull.get_undo_label(), "Undo Pick");
    ui.key('p');
    assert_eq!(
        state_of(0),
        Culling {
            flag: Flag::Unflagged,
            rating: 3,
            reviewed: true,
            ..Culling::default()
        }
    );
    assert_eq!(cull.get_undo_label(), "Undo Unflag");
    ui.render();
    assert_eq!(tile_at(&app, 0).flag, 0, "the badge goes");
    // One step: undo brings the pick back, redo takes it away again.
    ui.shortcut(&[Key::Control], 'z');
    assert_eq!(flag(0), Flag::Picked);
    assert!(status().contains("Undid Unflag"), "{}", status());
    assert_eq!(cull.get_redo_label(), "Redo Unflag");
    ui.shortcut(&[Key::Control, Key::Shift], 'z');
    assert_eq!(flag(0), Flag::Unflagged);
    assert!(status().contains("Redid Unflag"), "{}", status());

    // X the same; U unflags whatever it finds, and is never a pick.
    ui.key('x');
    assert_eq!(flag(0), Flag::Rejected);
    assert_eq!(cull.get_undo_label(), "Undo Reject");
    ui.key('x');
    assert_eq!(flag(0), Flag::Unflagged);
    assert_eq!(cull.get_undo_label(), "Undo Unflag");
    ui.key('u');
    assert_eq!(flag(0), Flag::Unflagged);
    assert_eq!(cull.get_undo_label(), "Undo Unflag");
    // P on a rejected photo picks it: only its own flag toggles.
    ui.key('x');
    ui.key('p');
    assert_eq!(flag(0), Flag::Picked);
    assert_eq!(selected(), Some(ids[0].clone()), "no advance");

    // A batch where only the first is picked: P picks both, and P again
    // unflags both, each as one step.
    ui.shortcut(&[Key::Shift], Key::RightArrow.into());
    assert_eq!(library.borrow().selection_ids(), ids[..2].to_vec());
    ui.key('p');
    assert_eq!((flag(0), flag(1)), (Flag::Picked, Flag::Picked));
    assert_eq!(cull.get_undo_label(), "Undo Pick (2 Photos)");
    ui.key('p');
    assert_eq!((flag(0), flag(1)), (Flag::Unflagged, Flag::Unflagged));
    assert_eq!(state_of(0).rating, 3, "only the flag changes");
    assert_eq!(cull.get_undo_label(), "Undo Unflag (2 Photos)");
    ui.render();
    ui.snapshot("flag-toggle-1-batch-unflagged");
    ui.shortcut(&[Key::Control], 'z');
    assert_eq!((flag(0), flag(1)), (Flag::Picked, Flag::Picked));
    assert!(status().contains("Undid Unflag (2 Photos)"), "{}", status());
    // X on two picks rejects both; on two rejects, unflags both.
    ui.key('x');
    assert_eq!((flag(0), flag(1)), (Flag::Rejected, Flag::Rejected));
    assert_eq!(cull.get_undo_label(), "Undo Reject (2 Photos)");
    ui.key('x');
    assert_eq!((flag(0), flag(1)), (Flag::Unflagged, Flag::Unflagged));
    assert_eq!(cull.get_undo_label(), "Undo Unflag (2 Photos)");
    // A batch never advances.
    assert_eq!(library.borrow().selection_ids().len(), 2);

    // Auto-advance as before: a key that unflags moves on too, with Auto
    // Advance on or with Shift, and not otherwise.
    ui.press_key(Key::Escape);
    ui.press_key(Key::Home);
    ui.key('p');
    assert_eq!(selected(), Some(ids[0].clone()));
    cull.set_auto_advance(true);
    ui.press_key(Key::Home);
    ui.key('p');
    assert_eq!(flag(0), Flag::Unflagged);
    assert_eq!(selected(), Some(ids[1].clone()), "auto-advance");
    cull.set_auto_advance(false);
    ui.press_key(Key::Home);
    ui.key('x');
    ui.shortcut(&[Key::Shift], 'X');
    assert_eq!(flag(0), Flag::Unflagged);
    assert_eq!(selected(), Some(ids[1].clone()), "Shift advances");

    // In Develop the toast names it.
    ui.press_key(Key::Home);
    ui.key('x');
    ui.key('d');
    ui.render();
    assert!(!app.global::<LibraryState>().get_active());
    assert_eq!(ui.editor.edits.borrow().photo_id(), Some(&ids[0]));
    assert_eq!(cull.get_develop().flag, -1);
    ui.key('x');
    assert_eq!(flag(0), Flag::Unflagged);
    assert_eq!(cull.get_develop().flag, 0);
    assert!(cull.get_toast_visible());
    assert_eq!(cull.get_toast(), "Unflag");
    assert_eq!(ui.editor.edits.borrow().photo_id(), Some(&ids[0]), "stays");
    ui.key('x');
    assert_eq!(cull.get_toast(), "Reject");

    library.borrow_mut().shutdown();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}
