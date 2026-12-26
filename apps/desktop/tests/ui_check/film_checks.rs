use super::*;
use serde_json::json;

#[test]
fn film_pack_selection_edits_and_missing_data() {
    let Some(starter) = std::env::var_os("PHOTO_WORKFLOW_FILM_PACK") else {
        assert_ne!(
            std::env::var("FILM_MODEL_REQUIRE_DATA").as_deref(),
            Ok("1"),
            "set PHOTO_WORKFLOW_FILM_PACK to the starter pack ZIP"
        );
        eprintln!("Skipping Film UI check: set PHOTO_WORKFLOW_FILM_PACK to the starter pack ZIP.");
        return;
    };
    let workspace = tempfile::tempdir().expect("Film UI workspace");
    let root = workspace.path();
    let zip = root.join("starter-1.0.0.zip");
    std::fs::copy(starter, &zip).expect("copy starter pack");
    let source = root.join("photo.pef");
    std::fs::write(&source, b"raw").expect("photo");
    let catalog = root.join("catalog.sqlite3");
    let mut ui = Harness::new(&catalog, &source);
    layout::install(&ui.app, &ui.editor.commands, Some(&catalog), || {});
    ui.editor.set_data_root(Some(root));
    let commands = Rc::clone(&ui.editor.commands);
    let run = |id, params| commands.execute(id, &params).expect(id);
    run("film.pack.install", json!({"path": zip}));

    let app = ui.app.clone_strong();
    let film = app.global::<FilmState>();
    assert_eq!(film.get_packs().row_count(), 1);
    assert_eq!(film.get_stocks().row_count(), 6);
    let stock_index = |name: &str| {
        film.get_stocks()
            .iter()
            .position(|item| item == name)
            .expect(name)
    };
    let stock_id = |name: &str| {
        film.get_stock_ids()
            .row_data(stock_index(name))
            .expect(name)
            .to_string()
    };
    scroll_panel_to(&mut ui, "develop.film.panel");
    click_widget(&mut ui, "develop.film.panel");
    scroll_panel_to(&mut ui, "develop.film.stock");
    click_widget(&mut ui, "develop.film.stock");
    click_widget(
        &mut ui,
        &format!("develop.film.stock.{}", stock_index("Fujifilm Provia 100F")),
    );
    let editor = Rc::clone(&ui.editor);
    let committed = || editor.edits.borrow().document().committed().clone();
    assert!(committed().adjustments.film.unwrap().paper.is_none());
    run(
        "develop.film.stock",
        json!({"sha256": stock_id("Kodak Double-X Negative Film 5222")}),
    );
    assert_eq!(
        committed().adjustments.film.unwrap().paper.unwrap().name,
        "Kodak Print Film 2302"
    );
    let portra = stock_id("Kodak Portra 400");
    run("develop.film.stock", json!({"sha256": portra}));
    run(
        "develop.film.set",
        json!({"exposure_ev": 0.75, "diffusion": 30}),
    );
    let settings = committed();
    let look = settings.adjustments.film.as_ref().expect("Film recipe");
    assert_eq!(look.stock.sha256, portra);
    assert!(
        look.paper
            .as_ref()
            .expect("usual paper")
            .name
            .contains("Endura")
    );
    assert_ne!(look.neutral_filters, Some([0.0, 50.0, 50.0]));
    assert_eq!(look.exposure_ev, 0.75);
    assert_eq!(look.diffusion, 30.0);
    assert!(
        film.get_controls()
            .iter()
            .any(|row| row.id == "diffusion" && row.adjustable && row.value == 30.0)
    );
    assert!(film.get_status().contains("not available"));
    assert!(film.get_look_credit().contains("Licence not confirmed"));

    run("develop.film.enable", json!({"enabled": false}));
    let off = committed();
    assert!(!off.adjustments.film.unwrap().enabled);
    assert!(!film.get_enabled());
    run("edit.undo", json!({}));
    assert_eq!(committed(), settings);

    let resolver = ui.editor.films.borrow().clone();
    let profile = resolver.resolve(&portra).expect("installed profile");
    let standalone = root.join("portra.json");
    let standalone_table = root.join("table.npy");
    let table = resolver
        .resolve(&look.table.sha256)
        .expect("installed table");
    std::fs::copy(&table, &standalone_table).expect("copy table");
    std::fs::copy(
        table.with_extension("toml"),
        standalone_table.with_extension("toml"),
    )
    .expect("copy table descriptor");
    std::fs::copy(profile, &standalone).expect("copy profile");
    run("film.pack.remove", json!({"id": "starter-1.0.0"}));
    assert!(resolver.resolve(&portra).is_none());
    assert!(film.get_status().contains("not installed"));
    assert_eq!(committed(), settings, "removal doesn't erase a recipe");

    run("film.file.add", json!({"path": standalone}));
    assert!(resolver.resolve(&portra).is_some());
    assert!(resolver.film_credits()[0].files[0].contains("Licence not confirmed"));
    run("film.file.add", json!({"path": standalone_table}));
    assert!(resolver.resolve(&look.table.sha256).is_some());
    let folder_root = root.join("extract");
    let mut archive = zip::ZipArchive::new(std::fs::File::open(&zip).unwrap()).unwrap();
    archive.extract(&folder_root).unwrap();
    let folder = folder_root.join("starter-1.0.0");
    let profile = folder.join("profiles/kodak_portra_400.json");
    let original = std::fs::read(&profile).unwrap();
    std::fs::write(&profile, b"tampered").unwrap();
    let error = commands
        .execute("film.pack.install", &json!({"path": folder}))
        .unwrap_err();
    assert!(error.to_string().contains("wrong SHA-256"));
    assert!(!root.join("Film/starter-1.0.0").exists());
    std::fs::write(profile, original).unwrap();
    run("film.pack.install", json!({"path": folder}));
    assert!(film.get_status().contains("not available"));
    assert_eq!(committed(), settings);
    let reopened = film::store::FilmStore::in_dir(root);
    assert_eq!(
        reopened.resolve(&portra),
        resolver.resolve(&portra),
        "the installed store can be opened again without the source files"
    );
}
