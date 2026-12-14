use super::*;
use crate::control::widgets;

#[test]
fn export_metadata_privacy_choices_in_the_dialog() {
    crate::assert_test_mode();
    let temp = std::env::temp_dir().join(format!("desktop-export-metadata-{}", std::process::id()));
    std::fs::create_dir_all(&temp).unwrap();
    let catalog = temp.join("catalog.sqlite3");
    let mut ui = Harness::start(&catalog);
    ui.app.global::<ExportState>().set_dialog_open(true);
    ui.render();
    assert_eq!(ui.app.global::<ExportState>().get_metadata_index(), 0);
    for (index, label) in [
        (1, "All except location"),
        (2, "Copyright and contact only"),
        (3, "None"),
        (0, "All"),
    ] {
        click_id(&mut ui, "export.metadata");
        let id = format!("export.metadata.{index}");
        let option = widgets::find(&ui.app, &id).expect("privacy choice is visible");
        assert_eq!(option.label.as_deref(), Some(label));
        click_id(&mut ui, &id);
        assert_eq!(ui.app.global::<ExportState>().get_metadata_index(), index);
        let keywords = widgets::find(&ui.app, "export.keywords").expect("keyword choice");
        assert_eq!(keywords.to_json()["enabled"], index <= 1, "{label}");
    }
    drop(ui);
    std::fs::remove_dir_all(&temp).expect("cleanup");
}
