//! The mount table the window checks run against (#309): the startup disk
//! from the real table (read without touching any disk), plus the volumes
//! a check sets up. No check asks the drives plugged into the machine
//! running it; `real_desktop_mounts_describe_the_startup_disk_only` in
//! `library::volumes` is the one test of the real source.

use std::cell::RefCell;
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use library_index::{Mount, MountSource, identity_from_mount};
use serde_json::json;

use super::Harness;
use crate::install_library;
use crate::library::{self, LibraryController};

/// A fake mount table: the startup disk and what a check adds.
#[derive(Default)]
pub struct FakeMounts {
    added: Mutex<Vec<Mount>>,
    /// Mount points that say they are removable media (a card).
    removable: Mutex<Vec<PathBuf>>,
}

impl FakeMounts {
    /// Mounts `path` as a local disk; `card` makes it removable media, as
    /// a memory card in a reader.
    pub fn add_disk(&self, path: &Path, card: bool) {
        static NEXT_FSID: AtomicU64 = AtomicU64::new(0x5eed_0000_0000);
        let mut added = self.added.lock().unwrap();
        let disk = added.len();
        added.push(Mount {
            path: path.to_path_buf(),
            source: format!("/dev/fake-disk{disk}"),
            fs_type: if card { "msdos" } else { "apfs" }.to_owned(),
            read_only: false,
            local: true,
            hidden: false,
            fsid: NEXT_FSID.fetch_add(1, Ordering::Relaxed),
        });
        if card {
            self.removable.lock().unwrap().push(path.to_path_buf());
        }
    }
}

impl MountSource for FakeMounts {
    fn mounts(&self) -> io::Result<Vec<Mount>> {
        let mut table: Vec<Mount> = library_index::mount_table()?
            .into_iter()
            .filter(|mount| !mount.is_user_volume())
            .collect();
        table.extend(self.added.lock().unwrap().iter().cloned());
        Ok(table)
    }

    fn describe(&self, mount: &Mount) -> catalog_sqlite::VolumeIdentity {
        identity_from_mount(mount)
    }

    fn removable_media(&self, mount: &Mount) -> bool {
        self.removable.lock().unwrap().contains(&mount.path)
    }
}

/// A fresh fake mount table, for `LibraryController::new`.
pub fn fake_mounts() -> Arc<FakeMounts> {
    Arc::new(FakeMounts::default())
}

#[test]
fn the_library_reads_the_mount_table_it_was_given() {
    let workspace = std::fs::canonicalize(std::env::temp_dir())
        .expect("temp")
        .join(format!("pwl309-fake-mounts-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    // Removable media with no DCIM folder: only the fake can call it a card.
    let card = workspace.join("FAKECARD");
    std::fs::create_dir_all(&card).expect("card");
    let catalog_path = workspace.join("catalog.sqlite3");
    let paths = library::LibraryPaths {
        catalog: catalog_path.clone(),
        cache_dir: workspace.join("cache"),
    };
    let mounts = fake_mounts();
    mounts.add_disk(&card, true);
    let source: Arc<dyn MountSource> = mounts;

    let mut ui = Harness::start(&catalog_path);
    let library = Rc::new(RefCell::new(LibraryController::new(
        &ui.app,
        Some(paths),
        Arc::clone(&source),
    )));
    assert!(
        Arc::ptr_eq(library.borrow().mount_source(), &source),
        "the controller keeps the source it was given"
    );
    let _installed = install_library(&ui.app, &library, &ui.editor);
    let commands = Rc::clone(&ui.editor.commands);
    commands
        .execute("library.import.open", &json!({}))
        .expect("open the sheet");

    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        library.borrow_mut().drain();
        ui.render();
        let report = library.borrow().inspect_import();
        let listed = report["sheet"]["sources"]
            .as_array()
            .is_some_and(|sources| {
                sources.iter().any(|source| {
                    source["kind"] == "card" && source["path"] == card.display().to_string()
                })
            });
        if listed {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "FROM never listed the fake card: {report:#}"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    commands
        .execute("library.import.cancel", &json!({}))
        .expect("close the sheet");
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}
