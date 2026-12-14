//! A paired DNG reads the shared sidecar until its own becomes available.
//! Rescanning an older catalog must not drop the metadata it already shows.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use catalog_sqlite::{IndexState, Library, LibraryPhoto, PhotoId};
use library_index::{IndexConfig, IndexEvent, IndexService};
use photo_metadata::Descriptive;
use raw_loader::{
    SidecarBackup, SidecarExisting, SidecarExpectation, SidecarField, SidecarUpdate, SidecarWrite,
    write_xmp_sidecar,
};

const RAF: &str = "fujifilm-x-pro2-iso500-compressed.raf";
const DNG: &str = "apple-iphone-16-pro-max-proraw.dng";

const PACKET: &str = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description xmlns:dc="http://purl.org/dc/elements/1.1/">
   <dc:title><rdf:Alt><rdf:li xml:lang="x-default">Shared sidecar</rdf:li></rdf:Alt></dc:title>
   <dc:subject><rdf:Bag><rdf:li>harbour</rdf:li></rdf:Bag></dc:subject>
  </rdf:Description>
 </rdf:RDF>
</x:xmpmeta>
"#;

struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Runs one scan to its end and returns the photos it reported.
fn scan(service: &mut IndexService, root: &Path) -> Vec<LibraryPhoto> {
    let generation = service.scan(root);
    let mut photos = Vec::new();
    loop {
        let event = service
            .next_event(Duration::from_secs(120))
            .expect("scan event before timeout");
        if event.generation() != Some(generation) {
            continue;
        }
        match event {
            IndexEvent::Snapshot { photos: rows, .. }
            | IndexEvent::Updated { photos: rows, .. } => photos.extend(rows),
            IndexEvent::Finished { .. } => return photos,
            _ => {}
        }
    }
}

fn named<'a>(photos: &'a [LibraryPhoto], name: &str) -> &'a LibraryPhoto {
    photos
        .iter()
        .rev()
        .find(|photo| photo.file_name == name)
        .unwrap_or_else(|| panic!("{name} not reported"))
}

fn title(photo: &LibraryPhoto) -> Option<String> {
    photo
        .effective_descriptive()
        .and_then(|descriptive| descriptive.title.clone())
}

/// The stamped file names, folded: on a case-insensitive volume `NAME.xmp`
/// and `NAME.XMP` are the same file and both are stamped.
fn stamped(library: &Library, id: &PhotoId) -> Vec<String> {
    let mut names: Vec<String> = library
        .sidecar_stamps(id)
        .unwrap()
        .into_iter()
        .map(|stamp| stamp.file_name.to_lowercase())
        .collect();
    names.sort();
    names.dedup();
    names
}

fn write<'a>(descriptive: &'a Descriptive, expected: SidecarExpectation) -> SidecarWrite<'a> {
    SidecarWrite {
        update: SidecarUpdate {
            descriptive,
            fields: &[SidecarField::Title],
            metadata_date: None,
        },
        expected,
        backup: SidecarBackup::Skip,
        existing: SidecarExisting::Merge,
    }
}

#[test]
fn rescanning_a_paired_dng_keeps_its_shared_sidecar_and_writes_its_own() {
    let dir = std::env::temp_dir().join(format!("library-index-paired-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let _scratch = Scratch(dir.clone());
    let root = dir.join("photos");
    fs::create_dir_all(&root).unwrap();
    let root = fs::canonicalize(root).unwrap();
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/raw");
    let raf = root.join("pair.raf");
    let dng = root.join("pair.dng");
    fs::copy(fixtures.join(RAF), &raf).unwrap();
    fs::copy(fixtures.join(DNG), &dng).unwrap();
    fs::write(root.join("pair.xmp"), PACKET).unwrap();

    let mut config = IndexConfig::new(dir.join("catalog.sqlite3"), dir.join("cache"));
    config.workers = 2;
    let catalog = config.catalog_path.clone();
    let mut service = IndexService::new(config.clone());
    let first = scan(&mut service, &root);
    let library = Library::open(&catalog).unwrap();
    let raf_id = named(&first, "pair.raf").id.clone();
    let dng_id = named(&first, "pair.dng").id.clone();
    assert_eq!(
        stamped(&library, &dng_id),
        ["pair.xmp"],
        "stamps stored as #351 left them"
    );
    let stored = library.sidecar_stamps(&dng_id).unwrap();
    let before = library.photo(&dng_id).unwrap().unwrap();
    assert_eq!(before.index_state, IndexState::Indexed);
    assert_eq!(title(&before).as_deref(), Some("Shared sidecar"));
    assert_eq!(before.keywords.assigned.len(), 1);
    let details_before = library.photo_details(&dng_id).unwrap().unwrap();

    // Rescan with nothing changed on disk: no change seen, nothing dropped.
    let second = scan(&mut service, &root);
    let after = named(&second, "pair.dng");
    assert_eq!(title(after).as_deref(), Some("Shared sidecar"));
    assert_eq!(after.keywords.assigned, before.keywords.assigned);
    assert_eq!(library.sidecar_stamps(&dng_id).unwrap(), stored);
    let details_after = library.photo_details(&dng_id).unwrap().unwrap();
    assert_eq!(details_after.sidecar, details_before.sidecar);
    assert_eq!(details_after.descriptive(), details_before.descriptive());

    // Writing both photos with the stamps the catalog stored: the RAF's write
    // changes NAME.xmp, which is not the DNG's to write, so no false conflict.
    let raf_title = Descriptive {
        title: Some("RAF title".into()),
        ..Descriptive::default()
    };
    let raf_written = write_xmp_sidecar(
        &raf,
        &write(
            &raf_title,
            SidecarExpectation::Unchanged(library.sidecar_stamps(&raf_id).unwrap()),
        ),
    )
    .expect("RAF write");
    assert_eq!(raf_written.file_name, "pair.xmp");
    let dng_title = Descriptive {
        title: Some("DNG title".into()),
        ..Descriptive::default()
    };
    let dng_written = write_xmp_sidecar(
        &dng,
        &write(&dng_title, SidecarExpectation::Unchanged(stored)),
    )
    .expect("DNG write without a false conflict");
    assert_eq!(dng_written.file_name, "pair.dng.xmp");
    assert!(dng_written.created);

    // v17 stamped both names but retained the shared metadata. Opening that
    // catalog must recheck the DNG's private sidecar even if nothing moved.
    drop(service);
    drop(library);
    let old = rusqlite::Connection::open(&catalog).unwrap();
    old.execute(
        "DELETE FROM photo_sidecars WHERE photo_id = ?1",
        [dng_id.as_str()],
    )
    .unwrap();
    for stamp in &dng_written.stamps {
        old.execute(
            "INSERT INTO photo_sidecars(photo_id, file_name, byte_size, modified_ns)
             VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params![
                dng_id.as_str(),
                stamp.file_name,
                i64::try_from(stamp.byte_size).unwrap(),
                stamp.modified_ns
            ],
        )
        .unwrap();
    }
    old.execute_batch(
        "DROP TABLE photo_sidecar_writes;
         UPDATE catalog_components SET version = 17 WHERE component = 'library';",
    )
    .unwrap();
    drop(old);
    let mut library = Library::open(&catalog).unwrap();
    assert_eq!(stamped(&library, &dng_id), ["pair.xmp"]);
    let mut service = IndexService::new(config);

    let third = scan(&mut service, &root);
    assert_eq!(
        title(named(&third, "pair.dng")).as_deref(),
        Some("DNG title")
    );
    assert_eq!(
        title(named(&third, "pair.raf")).as_deref(),
        Some("RAF title")
    );
    assert_eq!(stamped(&library, &dng_id), ["pair.dng.xmp", "pair.xmp"]);

    let new_title = Descriptive {
        title: Some("Catalog edit".into()),
        ..Descriptive::default()
    };
    let saved = write_xmp_sidecar(
        &dng,
        &write(
            &new_title,
            SidecarExpectation::Unchanged(library.sidecar_stamps(&dng_id).unwrap()),
        ),
    )
    .unwrap();
    library
        .record_sidecar_write(
            &dng_id,
            &dng,
            saved.installed.as_ref().unwrap(),
            &saved.stamps,
            false,
        )
        .unwrap();
    // A changed shared sidecar must not make the DNG re-adopt our private
    // write as its file baseline, since catalog undo still needs that baseline.
    fs::write(root.join("pair.xmp"), PACKET).unwrap();
    let fourth = scan(&mut service, &root);
    assert_eq!(
        title(named(&fourth, "pair.dng")).as_deref(),
        Some("DNG title")
    );

    // An outdated extractor goes through full indexing rather than the
    // sidecar-only path. It still must not adopt the catalog's own title.
    let db = rusqlite::Connection::open(&catalog).unwrap();
    db.execute(
        "UPDATE photo_metadata SET extractor_version = 0 WHERE photo_id = ?1",
        [dng_id.as_str()],
    )
    .unwrap();
    let reindexed = scan(&mut service, &root);
    assert_eq!(
        title(named(&reindexed, "pair.dng")).as_deref(),
        Some("DNG title")
    );
    let version: u32 = db
        .query_row(
            "SELECT extractor_version FROM photo_metadata WHERE photo_id = ?1",
            [dng_id.as_str()],
            |row| row.get(0),
        )
        .unwrap();
    assert!(version > 0, "the DNG must have been reindexed");
    drop(db);

    fs::remove_file(root.join("pair.dng.xmp")).unwrap();
    let fifth = scan(&mut service, &root);
    assert_eq!(
        title(named(&fifth, "pair.dng")).as_deref(),
        Some("Shared sidecar")
    );
}
