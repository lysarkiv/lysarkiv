//! The mount table the window checks run against (#309): the startup disk
//! from the real table (read without touching any disk), plus the volumes
//! a check sets up. No check asks the drives plugged into the machine
//! running it; `real_desktop_mounts_describe_the_startup_disk_only` in
//! `library::volumes` is the one test of the real source.

use std::collections::HashMap;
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
use crate::library;

/// A fake mount table: the startup disk and what a check adds.
#[derive(Default)]
pub struct FakeMounts {
    added: Mutex<Vec<Mount>>,
    /// Mount points that say they are removable media (a card).
    removable: Mutex<Vec<PathBuf>>,
    /// Added disks stuck in the kernel: any call that would read them
    /// blocks until [`FakeMounts::release`].
    hung: Mutex<Vec<PathBuf>>,
    /// Calls that would read an added disk, by mount point.
    touched: Mutex<HashMap<PathBuf, usize>>,
}

impl FakeMounts {
    pub fn add_share(&self, path: &Path, read_only: bool) {
        let mut added = self.added.lock().unwrap();
        let share = added.len();
        added.push(Mount {
            path: path.to_path_buf(),
            source: format!("//fake-host/share-{share}"),
            fs_type: "smbfs".to_owned(),
            read_only,
            local: false,
            hidden: false,
            fsid: 0x5eed_1000_0000 + share as u64,
        });
    }

    pub fn remove_mount(&self, path: &Path) {
        self.added
            .lock()
            .unwrap()
            .retain(|mount| mount.path != path);
    }

    pub fn set_read_only(&self, path: &Path, read_only: bool) {
        self.added
            .lock()
            .unwrap()
            .iter_mut()
            .find(|mount| mount.path == path)
            .expect("fake mount")
            .read_only = read_only;
    }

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

impl FakeMounts {
    /// Makes the disk added at `mount` hang every read, as a drive stuck
    /// in the kernel (#308).
    pub fn hang(&self, mount: &Path) {
        self.hung.lock().unwrap().push(mount.to_path_buf());
    }

    /// Lets every hung read return.
    pub fn release(&self) {
        self.hung.lock().unwrap().clear();
    }

    /// How many reads of the disk added at `mount` were started.
    pub fn touched(&self, mount: &Path) -> usize {
        self.touched
            .lock()
            .unwrap()
            .get(mount)
            .copied()
            .unwrap_or(0)
    }

    /// Counts a read of `path` if it is on an added disk, and blocks while
    /// that disk hangs.
    fn read(&self, path: &Path) {
        let Some(mount) = self
            .added
            .lock()
            .unwrap()
            .iter()
            .filter(|mount| path.starts_with(&mount.path))
            .max_by_key(|mount| mount.path.as_os_str().len())
            .map(|mount| mount.path.clone())
        else {
            return;
        };
        *self
            .touched
            .lock()
            .unwrap()
            .entry(mount.clone())
            .or_default() += 1;
        while self.hung.lock().unwrap().contains(&mount) {
            std::thread::sleep(Duration::from_millis(10));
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

    fn identify(&self, mount: &Mount) -> catalog_sqlite::VolumeIdentity {
        self.read(&mount.path);
        self.describe(mount)
    }

    fn is_folder(&self, path: &Path) -> bool {
        self.read(path);
        path.is_dir()
    }

    fn probe(&self, path: &Path) -> library_index::Reach {
        self.read(path);
        library_index::probe_directory(path)
    }

    fn memory_card(&self, mount: &Mount) -> bool {
        self.removable.lock().unwrap().contains(&mount.path)
    }
}

/// A fresh fake mount table, for `LibraryController::new`.
pub fn fake_mounts() -> Arc<FakeMounts> {
    Arc::new(FakeMounts::default())
}

#[test]
fn the_library_reads_the_mount_table_it_was_given_and_import_reads_no_disk() {
    let workspace = std::fs::canonicalize(std::env::temp_dir())
        .expect("temp")
        .join(format!("lysarkiv309-fake-mounts-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&workspace);
    // Removable media with no DCIM folder: only the fake can call it a card.
    let card = workspace.join("FAKECARD");
    std::fs::create_dir_all(&card).expect("card");
    let catalog_path = workspace.join("catalog.sqlite3");
    let paths = library::LibraryPaths {
        catalog: catalog_path.clone(),
        cache_dir: workspace.join("cache"),
    };
    // A USB disk (not removable media) with a DCIM folder, stuck in the
    // kernel: opening Import must not read it, nor take it for a card.
    let stuck = workspace.join("WD");
    std::fs::create_dir_all(stuck.join("DCIM")).expect("disk");
    let mounts = fake_mounts();
    mounts.add_disk(&card, true);
    mounts.add_disk(&stuck, false);
    mounts.hang(&stuck);
    let source: Arc<dyn MountSource> = mounts.clone();

    let mut ui = Harness::start(&catalog_path);
    let library = super::test_library_with_mounts(&ui, Some(paths), Arc::clone(&source));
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
        let sources = report["sheet"]["sources"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let kind_of = |path: &Path| {
            sources
                .iter()
                .find(|source| source["path"] == path.display().to_string())
                .map(|source| source["kind"].clone())
        };
        if let (Some(card_kind), Some(disk_kind)) = (kind_of(&card), kind_of(&stuck)) {
            assert_eq!(card_kind, "card", "{report:#}");
            assert_eq!(disk_kind, "disk", "DCIM was not looked for: {report:#}");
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
    assert_eq!(mounts.touched(&stuck), 0, "the stuck disk was never read");
    mounts.release();
    drop(library);
    drop(ui);
    let _ = std::fs::remove_dir_all(&workspace);
}
