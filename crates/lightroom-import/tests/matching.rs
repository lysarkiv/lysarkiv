//! Matching results written out by hand, so a change to how the reader
//! batches its Library lookups or orders its roots cannot hide behind a
//! comparison with itself. The roots hold more than one 256-path batch,
//! with every kind of match on each side of the batch edges.

use std::fs;

use catalog_sqlite::Library;
use lightroom_import::{Catalog, Found, Plan, Policy, synthetic};
use rusqlite::{Connection, params};

const BULK: usize = 600;

/// How bulk photo `i` ends up: on disk and in the Library, in the Library
/// only, nowhere, or on disk only.
fn kind(i: usize) -> usize {
    i % 4
}

fn name(i: usize) -> String {
    format!("bulk-{i:04}.raf")
}

#[test]
fn large_roots_match_the_same_photos_in_catalog_order() {
    let dir = std::env::temp_dir().join(format!("lysarkiv335-matching-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let fixture = synthetic::create(&dir).unwrap();
    {
        let mut connection = Connection::open(&fixture.catalog).unwrap();
        let transaction = connection.transaction().unwrap();
        for i in 0..BULK {
            let id = 1000 + i as i64;
            transaction
                .execute(
                    "INSERT INTO AgLibraryFile (id_local, id_global, baseName, extension, folder)
                     VALUES (?1, ?2, ?3, 'raf', 21)",
                    params![id, format!("L{id}"), format!("bulk-{i:04}")],
                )
                .unwrap();
            transaction
                .execute(
                    "INSERT INTO Adobe_images (id_local, id_global, pick, rootFile)
                     VALUES (?1, ?2, 0, ?1)",
                    params![id, format!("00000000-0000-4000-9000-{id:012}")],
                )
                .unwrap();
        }
        transaction.commit().unwrap();
    }
    let write = |i: usize| fs::write(fixture.root.join("2024").join(name(i)), name(i)).unwrap();
    for i in (0..BULK).filter(|&i| kind(i) <= 1) {
        write(i);
    }
    let mut library = Library::open(&dir.join("library.sqlite3")).unwrap();
    let first = Plan::new(Catalog::read(&fixture.catalog).unwrap(), &library).unwrap();
    first.apply(Policy::FillEmpty, false, &mut library).unwrap();
    for i in (0..BULK).filter(|&i| kind(i) == 1) {
        fs::remove_file(fixture.root.join("2024").join(name(i))).unwrap();
    }
    for i in (0..BULK).filter(|&i| kind(i) == 3) {
        write(i);
    }

    let plan = Plan::new(Catalog::read(&fixture.catalog).unwrap(), &library).unwrap();
    let roots: Vec<(String, usize, u64)> = plan
        .roots
        .iter()
        .map(|root| {
            (
                plan.catalog.roots[root.root].absolute_path.clone(),
                root.matched.len(),
                root.missing,
            )
        })
        .collect();
    // In the plan's order: the moved root, whose one photo is missing, then
    // the Photos root, where `gone.raf` and every kind 2 are missing.
    assert_eq!(
        roots,
        [
            (fixture.moved_root.clone(), 0, 1),
            (
                format!("{}/", fixture.root.display()),
                3 + BULK / 4 * 3,
                1 + BULK as u64 / 4
            ),
        ]
    );
    let matched: Vec<(i64, String, Found, bool)> = plan.roots[1]
        .matched
        .iter()
        .map(|found| {
            (
                plan.catalog.images[found.image].id,
                found
                    .path
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned(),
                found.found,
                found.current.is_some(),
            )
        })
        .collect();
    let mut expected: Vec<(i64, String, Found, bool)> =
        [(1, "harbour.raf"), (2, "beach.raf"), (3, "forest.pef")]
            .into_iter()
            .map(|(id, file)| (id, file.to_owned(), Found::Disk, true))
            .collect();
    for i in 0..BULK {
        let found = match kind(i) {
            0 => (Found::Disk, true),
            1 => (Found::Catalog, true),
            2 => continue,
            _ => (Found::Disk, false),
        };
        expected.push((1000 + i as i64, name(i), found.0, found.1));
    }
    assert_eq!(matched, expected);
    let report = plan.report(Policy::FillEmpty, false);
    assert_eq!(report.new_photos, BULK as u64 / 4);
    assert_eq!(report.missing, 2 + BULK as u64 / 4);
    drop(library);
    fs::remove_dir_all(dir).unwrap();
}
