use super::*;

#[test]
fn info_panel_refreshes_sidecar_state() {
    require_raw_fixtures!(["pentax-k10d-iso100.pef"]);
    crate::assert_test_mode();
    let workspace =
        std::env::temp_dir().join(format!("desktop-sidecar-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    let folder = workspace.join("photos");
    std::fs::create_dir_all(&folder).unwrap();
    let name = "pentax-k10d-iso100.pef";
    let source = folder.join(name);
    place_fixture(
        &Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/raw")
            .join(name),
        &source,
    )
    .unwrap();
    let catalog = workspace.join("catalog.sqlite3");
    let mut ui = Harness::start(&catalog);
    let library = super::test_library(
        &ui,
        library::LibraryPaths {
            catalog: catalog.clone(),
            cache_dir: workspace.join("cache"),
        },
    );
    browse::install_callbacks(&ui.app, &library, &ui.editor);
    library.borrow_mut().open_folder(&folder).unwrap();
    browse::show_grid(&ui.app, &library);
    wait_for_grid(&mut ui, &library, 1);
    let state = |report: &serde_json::Value| -> Option<String> {
        report["sections"]
            .as_array()?
            .iter()
            .flat_map(|section| section["rows"].as_array().into_iter().flatten())
            .find(|row| row["label"] == "Sidecar state")?["value"]
            .as_str()
            .map(str::to_owned)
    };
    assert_eq!(
        state(&library.borrow().info_report().unwrap()).as_deref(),
        Some("Absent")
    );
    let sidecar = source.with_extension("xmp");
    std::fs::write(
        &sidecar,
        r#"<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
        <rdf:Description xmlns:dc="http://purl.org/dc/elements/1.1/" dc:title="Outside edit"/>
        </rdf:RDF>"#,
    )
    .unwrap();
    library.borrow_mut().open_folder(&folder).unwrap();
    wait_for_grid(&mut ui, &library, 1);
    let report = library.borrow().info_report().unwrap();
    assert_eq!(
        state(&report).as_deref(),
        Some("Read (archive edits take priority)")
    );
    assert_eq!(
        report["details"]["sidecar"]["descriptive"]["title"],
        "Outside edit"
    );
    std::fs::write(&sidecar, b"broken XML").unwrap();
    library.borrow_mut().open_folder(&folder).unwrap();
    wait_for_grid(&mut ui, &library, 1);
    assert_eq!(
        state(&library.borrow().info_report().unwrap()).as_deref(),
        Some("Unreadable, malformed or oversized (ignored)")
    );
    drop(library);
    drop(ui);
    std::fs::remove_dir_all(workspace).unwrap();
}
