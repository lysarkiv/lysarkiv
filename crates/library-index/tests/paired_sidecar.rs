//! A DNG paired with a RAW of the same name (`NAME.raf` + `NAME.dng`) shares
//! `NAME.xmp` with it when reading (#351), but writes only `NAME.dng.xmp`
//! (#191 A1). Rescanning a catalog made before the writer must not see a
//! change or drop the sidecar metadata the user already sees.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use catalog_sqlite::{IndexState, Library, LibraryPhoto, PhotoId};
use library_index::{IndexConfig, IndexEvent, IndexService};
use photo_metadata::Descriptive;
use raw_loader::{
    SidecarBackup, SidecarExpectation, SidecarField, SidecarUpdate, SidecarWrite, write_xmp_sidecar,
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
    let mut service = IndexService::new(config);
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

    // The next rescan sees the change and keeps a sidecar title. Until A2
    // decides the read rule, a paired DNG still reads NAME.xmp first.
    let third = scan(&mut service, &root);
    assert_eq!(
        title(named(&third, "pair.dng")).as_deref(),
        Some("RAF title")
    );
    assert_eq!(stamped(&library, &dng_id), ["pair.dng.xmp", "pair.xmp"]);
}
