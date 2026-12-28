//! The review's installed profiles come from the folders Develop searches
//! (#436), not only the app's profile store. A test binary of its own,
//! because it sets the process-wide profile folders.

use std::fs;

use develop_settings::presets::PresetStore;
use preset_import::plan;
use preset_import::profiles::{Inventory, Problem, ProfileReview};

#[test]
fn a_profile_only_in_an_extra_folder_counts_as_installed() {
    let root =
        std::env::temp_dir().join(format!("lysarkiv436-profile-dirs-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let extra = root.join("extra-profiles");
    let pack = root.join("pack");
    fs::create_dir_all(&extra).expect("extra folder");
    fs::create_dir_all(&pack).expect("pack");
    let parts = camera_profiles::synthetic_parts("Extra Folder Film", "Test Camera X1", 1.0);
    fs::write(extra.join("extra.dcp"), camera_profiles::write(&parts)).expect("profile");
    fs::write(
        pack.join("Film.lrtemplate"),
        br#"s = { title = "Film", type = "Develop", value = { settings = { Contrast2012 = 7, CameraProfile = "Extra Folder Film" } } }"#,
    )
    .expect("preset");
    camera_profiles::set_dirs(vec![extra]);
    let plan = plan(&pack, &PresetStore::in_dir(&root), None).expect("plan");

    let camera = || vec![("Test Camera".to_owned(), "X1".to_owned())];
    let covered = Inventory::read(camera(), camera_profiles::indexed_profiles(), []);
    let review = ProfileReview::new(&plan, &covered, true);
    assert!(review.rows.is_empty(), "{:?}", review.rows);

    let other = vec![("Test Camera".to_owned(), "X2".to_owned())];
    let uncovered = Inventory::read(other, camera_profiles::indexed_profiles(), []);
    let review = ProfileReview::new(&plan, &uncovered, true);
    assert_eq!(
        review.rows.keys().collect::<Vec<_>>(),
        [&Problem::Uncovered]
    );
    assert_eq!(review.rows[&Problem::Uncovered].files, 1);

    let _ = fs::remove_dir_all(&root);
}
