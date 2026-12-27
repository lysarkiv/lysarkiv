use super::*;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::io::Read;

fn extra_pack(root: &Path, starter: &Path, version: &str) -> PathBuf {
    let path = root.join(format!("extra-{version}"));
    std::fs::create_dir_all(path.join("profiles")).unwrap();
    let mut zip = zip::ZipArchive::new(std::fs::File::open(starter).unwrap()).unwrap();
    let mut read = |suffix: &str| {
        let name = zip
            .file_names()
            .find(|name| name.ends_with(suffix))
            .unwrap()
            .to_owned();
        let mut bytes = Vec::new();
        zip.by_name(&name).unwrap().read_to_end(&mut bytes).unwrap();
        bytes
    };
    let manifest: toml::Value =
        toml::from_str(&String::from_utf8(read("/pack.toml")).unwrap()).unwrap();
    let mut sources = String::from("format = 1\n");
    let mut add = |file: &str, bytes: &[u8]| {
        std::fs::write(path.join(file), bytes).unwrap();
        sources.push_str(&format!(
            "\n[[file]]\npath = \"{file}\"\nsha256 = \"{:x}\"\n",
            Sha256::digest(bytes)
        ));
    };
    add("pack.toml", format!(
        "format = 1\nid = \"extra\"\nversion = \"{version}\"\nname = \"Extra films\"\nmodel = {}\n",
        manifest["model"],
    ).as_bytes());
    // Deliberately not name order. The second pack shares the starter's table.
    for name in ["kodak_gold_200", "kodak_ektar_100"] {
        let file = format!("profiles/{name}.json");
        add(&file, &read(&format!("/{file}")));
    }
    std::fs::write(path.join("SOURCES.toml"), sources).unwrap();
    path
}

#[test]
fn film_browser_filters_sorts_and_remembers_favourites_and_list_height() {
    let Some(starter) = std::env::var_os("LYSARKIV_FILM_PACK")
        .or_else(|| std::env::var_os("PHOTO_WORKFLOW_FILM_PACK"))
    else {
        assert_ne!(std::env::var("FILM_MODEL_REQUIRE_DATA").as_deref(), Ok("1"));
        return;
    };
    let workspace = tempfile::tempdir().unwrap();
    let root = workspace.path();
    let catalog = root.join("archive.sqlite3");
    let source = root.join("photo.pef");
    std::fs::write(&source, b"raw").unwrap();
    let starter = Path::new(&starter);
    let extra = extra_pack(root, starter, "1.0.0");
    let mut ui = Harness::new(&catalog, &source);
    layout::install(&ui.app, &ui.editor.commands, Some(&catalog), || {});
    ui.editor.set_data_root(Some(root));
    let commands = Rc::clone(&ui.editor.commands);
    let run = |id, params| commands.execute(id, &params).expect(id);
    run("film.pack.install", json!({"path": starter}));
    run("film.pack.install", json!({"path": extra}));
    run("develop.panel.move", json!({"section": "film", "to": 0}));
    run(
        "develop.section",
        json!({"section": "film", "expanded": true}),
    );
    ui.render();
    let app = ui.app.clone_strong();
    let film = app.global::<FilmBrowserState>();
    let names = |group| {
        film.get_rows()
            .iter()
            .filter(|row| row.group == group && !row.hash.is_empty())
            .map(|row| row.name.to_string())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        names("pack:extra-1.0.0"),
        ["Kodak Gold 200", "Kodak Ektar 100"]
    );
    assert_eq!(names("pack:starter-1.0.0").len(), 5);

    run("app.settings", json!({"shown": true}));
    click_widget(&mut ui, "settings.nav.develop");
    click_widget(&mut ui, "settings.develop.film-sort.name");
    run("app.settings", json!({"shown": false}));
    ui.render();
    assert_eq!(
        names("pack:extra-1.0.0"),
        ["Kodak Ektar 100", "Kodak Gold 200"]
    );
    click_widget(&mut ui, "develop.film.filter");
    type_text(&ui, "gold");
    ui.render();
    for pack in ["pack:starter-1.0.0", "pack:extra-1.0.0"] {
        assert_eq!(names(pack), ["Kodak Gold 200"]);
    }
    let extra_gold = film
        .get_rows()
        .iter()
        .position(|row| row.id == "extra/kodak_gold_200")
        .unwrap();
    click_widget(&mut ui, &format!("develop.film.menu.{extra_gold}"));
    let (pick, _) = popup_item(&ui, "Add to Favourites").expect("favourite action");
    ui.click(pick.x, pick.y);
    ui.render();
    assert_eq!(names("favourites"), ["Kodak Gold 200"]);
    assert_eq!(names("pack:extra-1.0.0"), ["Kodak Gold 200"]);

    film.invoke_filter_edited("".into());
    app.global::<PanelLayoutState>()
        .invoke_save_presets_height(176.0);
    scroll_panel_to(&mut ui, "develop.film.resize");
    drag_widget(&mut ui, "develop.film.resize", (0.0, -88.0), |_| {});
    let height = film.get_list_height();
    assert!(height > 0.0 && height < 264.0 && height != 176.0);

    std::thread::scope(|scope| {
        scope
            .spawn(|| {
                let reopened = Harness::new(&catalog, &source);
                layout::install(
                    &reopened.app,
                    &reopened.editor.commands,
                    Some(&catalog),
                    || {},
                );
                reopened.editor.set_data_root(Some(root));
                let film = reopened.app.global::<FilmBrowserState>();
                let favourites = || {
                    film.get_rows()
                        .iter()
                        .filter(|row| row.group == "favourites" && !row.hash.is_empty())
                        .collect::<Vec<_>>()
                };
                assert_eq!(film.get_list_height(), height);
                assert_eq!(
                    reopened
                        .app
                        .global::<PanelLayoutState>()
                        .get_presets_height(),
                    176.0
                );
                assert!(film.get_sort_by_name());
                assert_eq!(favourites()[0].name, "Kodak Gold 200");
                let run = |id, params| reopened.editor.commands.execute(id, &params).expect(id);
                run("film.pack.remove", json!({"id": "extra-1.0.0"}));
                assert!(favourites().is_empty());
                let update = extra_pack(root, starter, "1.1.0");
                run("film.pack.install", json!({"path": update}));
                let added = favourites();
                assert_eq!(added[0].name, "Kodak Gold 200");
                film.invoke_favourite(added[0].id.clone());
                assert!(favourites().is_empty());
            })
            .join()
            .unwrap();
    });
}
