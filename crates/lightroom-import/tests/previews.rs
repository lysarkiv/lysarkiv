//! Lightroom's previews as references (#185, phase 2).

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::SystemTime;

use catalog_sqlite::{Library, PhotoId, PreviewKind, PreviewOrigin};
use image::Rgb;
use library_index::ThumbnailStore;
use lightroom_import::{
    Catalog, NoReference, Plan, Policy, PreviewSource, PreviewState, Previews, REFERENCE_LONG_EDGE,
    Source, ensure_reference, preview_status, previews::PreviewFile, previews_beside, synthetic,
};
use raw_loader::ExifOrientation;

struct Workspace(PathBuf);

impl Workspace {
    fn new(name: &str) -> Self {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "lightroom previews Ø #{name}-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("workspace");
        Self(fs::canonicalize(&path).expect("canonical"))
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Every file under `directory` (recursively) with its bytes and
/// modification time.
fn snapshot(directory: &Path) -> BTreeMap<PathBuf, (Vec<u8>, SystemTime)> {
    let mut files = BTreeMap::new();
    let mut pending = vec![directory.to_path_buf()];
    while let Some(directory) = pending.pop() {
        for entry in fs::read_dir(&directory).expect("list") {
            let path = entry.expect("entry").path();
            if path.is_dir() {
                pending.push(path);
            } else {
                let modified = fs::metadata(&path)
                    .and_then(|metadata| metadata.modified())
                    .expect("mtime");
                files.insert(path.clone(), (fs::read(&path).expect("read"), modified));
            }
        }
    }
    files
}

#[test]
fn the_previews_index_lists_the_fixture() {
    let workspace = Workspace::new("index");
    let fixture = synthetic::create(&workspace.0).expect("fixture");
    let folder = previews_beside(&fixture.catalog);
    assert!(folder.ends_with("Synthetic Previews.lrdata"));
    let previews = Previews::open(&folder).expect("open");
    assert_eq!(previews.version.as_deref(), Some("13"));
    let harbour = previews.entry(1).expect("query").expect("harbour");
    assert_eq!(harbour.color_profile.as_deref(), Some("AdobeRGB"));
    assert_eq!(harbour.long_edge, Some(640));
    assert_eq!(
        previews
            .entry(2)
            .expect("query")
            .expect("beach")
            .orientation
            .as_deref(),
        Some("BC")
    );
    assert_eq!(previews.entry(3).expect("query"), None);
    assert_eq!(previews.entries().expect("all").len(), 4);

    let beach = previews.entry(2).expect("query").expect("beach");
    let Some(PreviewSource::Levels(levels)) = previews.locate(&beach) else {
        panic!("beach's preview is one file per level");
    };
    assert_eq!(
        levels.iter().map(|(edge, _)| *edge).collect::<Vec<_>>(),
        vec![160, 320, 640]
    );
    let Some(PreviewSource::Pyramid(path)) = previews.locate(&harbour) else {
        panic!("harbour's preview is an .lrprev");
    };
    let mut file = fs::File::open(&path).expect("file");
    let preview = PreviewFile::read(&mut file).expect("sections");
    assert_eq!(preview.header.color_profile.as_deref(), Some("AdobeRGB"));
    assert_eq!(
        preview.header.levels,
        vec![(160, 106), (320, 213), (640, 427)]
    );
    let names: Vec<&str> = preview
        .sections
        .iter()
        .map(|section| section.name.as_str())
        .collect();
    assert_eq!(names, ["header", "level_1", "level_2", "level_3"]);
    assert_eq!(preview.choose_level(300).map(|(level, _)| level), Some(2));
    assert_eq!(preview.choose_level(5000).map(|(level, _)| level), Some(3));
}

#[test]
fn the_dry_run_counts_photos_with_and_without_a_preview() {
    let workspace = Workspace::new("plan");
    let fixture = synthetic::create(&workspace.0).expect("fixture");
    let library = Library::open(&workspace.0.join("archive.sqlite3")).expect("library");
    let catalog = Catalog::read(&fixture.catalog).expect("read");
    assert!(catalog.previews.found);
    let mut plan = Plan::new(catalog, &library).expect("plan");
    let report = plan.report(Policy::FillEmpty, false);
    // harbour and beach have one; forest was never rendered.
    assert_eq!(
        (
            report.previews.available,
            report.previews.not_rendered,
            report.previews.file_missing
        ),
        (2, 1, 0)
    );
    assert_eq!(report.previews.without.len(), 1);
    assert!(report.previews.without[0].ends_with("2024/forest.PEF"));
    let moved = plan
        .reported_roots()
        .into_iter()
        .find(|&root| !plan.roots[root].folder_found)
        .expect("moved root");
    plan.remap(moved, Some(fixture.moved.clone()), &library)
        .expect("remap");
    let report = plan.report(Policy::FillEmpty, false);
    assert_eq!(report.previews.file_missing, 1, "old.raf's file is gone");
    assert_eq!(report.previews.missing(), 2);
    let summary: serde_json::Value = serde_json::from_str(&report.summary_json(&[])).expect("json");
    assert_eq!(summary["previews"]["available"], 2);
    assert_eq!(summary["previews"]["file_missing"], 1);
    let old = plan
        .matches()
        .find(|found| found.path.ends_with("2023/old.raf"))
        .expect("old");
    assert_eq!(old.preview, PreviewState::FileMissing);

    // Without the previews folder every photo is without one.
    fs::rename(
        previews_beside(&fixture.catalog),
        workspace.0.join("elsewhere"),
    )
    .expect("move previews");
    let catalog = Catalog::read(&fixture.catalog).expect("read");
    assert!(!catalog.previews.found);
    let report = Plan::new(catalog, &library)
        .expect("plan")
        .report(Policy::FillEmpty, false);
    assert_eq!(
        (report.previews.available, report.previews.not_rendered),
        (0, 3)
    );
}

fn photo(library: &Library, path: &Path) -> PhotoId {
    library
        .photo_states(&[path.to_path_buf()])
        .expect("states")
        .remove(0)
        .expect("known")
        .0
}

#[test]
fn a_reference_is_extracted_once_oriented_in_srgb_and_cached() {
    let workspace = Workspace::new("reference");
    let fixture = synthetic::create(&workspace.0).expect("fixture");
    let lightroom = previews_beside(&fixture.catalog);
    let before = (
        snapshot(&lightroom),
        fs::read(&fixture.catalog).expect("lrcat"),
    );
    let mut library = Library::open(&workspace.0.join("archive.sqlite3")).expect("library");
    let store = ThumbnailStore::new(&workspace.0.join("cache"));
    let mut plan =
        Plan::new(Catalog::read(&fixture.catalog).expect("read"), &library).expect("plan");
    let moved = plan
        .reported_roots()
        .into_iter()
        .find(|&root| !plan.roots[root].folder_found)
        .expect("moved root");
    plan.remap(moved, Some(fixture.moved.clone()), &library)
        .expect("remap");
    plan.apply(Policy::FillEmpty, false, &mut library)
        .expect("import");

    // beach: a BC (rotate 90° clockwise) sRGB preview, 640 x 480 stored.
    let beach = photo(&library, &fixture.root.join("2024/beach.raf"));
    let reference = ensure_reference(&mut library, &store, &beach)
        .expect("catalog")
        .expect("reference");
    assert_eq!(reference.source, Source::Extracted);
    assert!(reference.extract_time.is_some());
    assert_eq!(
        (reference.entry.width, reference.entry.height),
        (480, 640),
        "shown upright"
    );
    assert_eq!(reference.entry.kind, PreviewKind::Reference);
    assert_eq!(reference.entry.origin, PreviewOrigin::Lightroom);
    assert_eq!(reference.provenance.level, 3);
    assert_eq!(reference.provenance.orientation, "BC");
    assert_eq!(reference.provenance.quality.as_deref(), Some("standard"));
    assert!(reference.path.starts_with(workspace.0.join("cache")));
    let image = image::open(&reference.path)
        .expect("cached jpeg")
        .into_rgb8();
    // The stored top-left red block is now top-right.
    let red = |pixel: &Rgb<u8>| pixel[0] > 160 && pixel[1] < 90 && pixel[2] < 90;
    assert!(
        red(image.get_pixel(470, 10)),
        "{:?}",
        image.get_pixel(470, 10)
    );
    assert!(!red(image.get_pixel(10, 10)));
    assert_eq!(
        library.reference(&beach).expect("row"),
        Some(reference.entry.clone())
    );

    // Again: from the cache, without reading Lightroom's files.
    fs::rename(&lightroom, workspace.0.join("hidden")).expect("hide previews");
    let again = ensure_reference(&mut library, &store, &beach)
        .expect("catalog")
        .expect("cached");
    assert_eq!(again.source, Source::Cache);
    assert_eq!(again.entry, reference.entry);
    assert_eq!(again.provenance.level, 3);
    assert_eq!(again.provenance.orientation, "BC");
    fs::rename(workspace.0.join("hidden"), &lightroom).expect("restore previews");

    // harbour: AdobeRGB, converted to sRGB.
    let harbour = photo(&library, &fixture.root.join("2024/harbour.raf"));
    let reference = ensure_reference(&mut library, &store, &harbour)
        .expect("catalog")
        .expect("reference");
    assert_eq!((reference.entry.width, reference.entry.height), (640, 427));
    assert_eq!(reference.provenance.color_profile, "AdobeRGB");

    // The reasons there is none.
    let forest = photo(&library, &fixture.root.join("2024/forest.pef"));
    assert_eq!(
        ensure_reference(&mut library, &store, &forest)
            .expect("catalog")
            .err(),
        Some(NoReference::NotRendered)
    );
    let old = photo(&library, &fixture.moved.join("2023/old.raf"));
    assert_eq!(
        ensure_reference(&mut library, &store, &old)
            .expect("catalog")
            .err(),
        Some(NoReference::FileMissing)
    );
    assert_eq!(
        preview_status(&fixture.catalog, 7).err(),
        Some(NoReference::FileMissing)
    );
    assert_eq!(preview_status(&fixture.catalog, 1), Ok(()));
    fs::rename(&lightroom, workspace.0.join("hidden")).expect("hide previews");
    assert_eq!(
        ensure_reference(&mut library, &store, &forest)
            .expect("catalog")
            .err()
            .map(|reason| reason.id()),
        Some("no_previews_folder")
    );
    fs::rename(workspace.0.join("hidden"), &lightroom).expect("restore previews");
    let unlinked = workspace.0.join("Photos/elsewhere.raf");
    fs::write(&unlinked, b"x").expect("file");
    let root = library
        .open_root(&workspace.0.join("Photos"))
        .expect("root");
    let scan = library.begin_scan(root.id).expect("scan");
    let id = library
        .register(
            scan,
            &[catalog_sqlite::SourceFile {
                path: fs::canonicalize(&unlinked).expect("canonical"),
                identity: catalog_sqlite::FileIdentity {
                    byte_size: 1,
                    modified_ns: 1,
                    change_token: "u".to_owned(),
                },
            }],
        )
        .expect("register")[0]
        .photo
        .id
        .clone();
    assert_eq!(
        ensure_reference(&mut library, &store, &id)
            .expect("catalog")
            .err(),
        Some(NoReference::NotLinked)
    );

    // Lightroom's files were only read.
    assert_eq!(
        (
            snapshot(&lightroom),
            fs::read(&fixture.catalog).expect("lrcat")
        ),
        before
    );
    let names: Vec<String> = fs::read_dir(&lightroom)
        .expect("list")
        .map(|entry| {
            entry
                .expect("entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    assert!(
        names
            .iter()
            .all(|name| !name.contains("-wal") && !name.contains("-journal")),
        "{names:?}"
    );
}

#[test]
fn a_large_preview_is_scaled_to_the_reference_size() {
    for layout in [
        synthetic::PreviewLayout::Lrprev,
        synthetic::PreviewLayout::LevelFiles,
    ] {
        let workspace = Workspace::new("large");
        let catalog = workspace.0.join("Big.lrcat");
        let mut preview = synthetic::SyntheticPreview::new(
            1,
            ExifOrientation::Rotate270Cw,
            "AdobeRGB",
            5200,
            2600,
        );
        preview.quality = "full".to_owned();
        preview.layout = layout;
        synthetic::write_previews(&catalog, &[preview]).expect("previews");
        let previews = Previews::open(&previews_beside(&catalog)).expect("open");
        let entry = previews.entry(1).expect("query").expect("entry");
        let extracted = lightroom_import::previews::extract(
            &previews.locate(&entry).expect("files"),
            entry.exif_orientation(),
            entry.color_profile.as_deref(),
            REFERENCE_LONG_EDGE,
        )
        .expect("extract");
        // Levels halve from 5200 down to 81: 2600 is the smallest >= 2560.
        assert_eq!(extracted.level, 6, "{layout:?}");
        assert_eq!(extracted.level_size, (2600, 1300), "{layout:?}");
        assert_eq!(extracted.image.dimensions(), (1280, 2560), "{layout:?}");
        assert_eq!(extracted.orientation, ExifOrientation::Rotate270Cw);
        assert_eq!(extracted.color_profile, "AdobeRGB", "{layout:?}");
    }
}
