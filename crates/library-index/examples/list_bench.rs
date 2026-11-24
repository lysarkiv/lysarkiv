//! Measures listing a folder tree (#227): `getattrlistbulk` against
//! `read_dir` and a `metadata` per photo, as a scan lists it, without
//! reading any photo. For a network share, run it twice on the same tree
//! and take the second run's numbers (the first warms the share's caches);
//! `--order read-dir-first` swaps the order.
//!
//! ```text
//! cargo run --release -p library-index --example list_bench -- /Volumes/photo/2024
//! ```

use std::path::{Path, PathBuf};
use std::time::Instant;

use library_index::{Entry, EntryKind, list, list_with_read_dir};

type Lister = fn(&Path) -> std::io::Result<Vec<Entry>>;

fn bulk(directory: &Path) -> std::io::Result<Vec<Entry>> {
    list(directory).map(|(entries, _)| entries)
}

/// Walks `root`: directories listed, photos found, unreadable directories.
fn walk(root: &Path, lister: Lister) -> (u64, u64, u64) {
    let (mut directories, mut photos, mut unreadable) = (0, 0, 0);
    let mut stack: Vec<PathBuf> = vec![root.to_path_buf()];
    while let Some(directory) = stack.pop() {
        match lister(&directory) {
            Ok(entries) => {
                directories += 1;
                for entry in entries {
                    match entry.kind {
                        EntryKind::Directory => stack.push(directory.join(entry.name)),
                        EntryKind::Photo(_) => photos += 1,
                    }
                }
            }
            Err(_) => unreadable += 1,
        }
    }
    (directories, photos, unreadable)
}

fn measure(label: &str, root: &Path, lister: Lister) {
    let started = Instant::now();
    let (directories, photos, unreadable) = walk(root, lister);
    let elapsed = started.elapsed().as_secs_f64();
    println!(
        "{label:>9}: {elapsed:8.3} s  {directories} folders, {photos} photos, \
         {unreadable} unreadable  ({:.0} photos/s)",
        photos as f64 / elapsed.max(1e-9)
    );
}

fn main() {
    let mut arguments = std::env::args().skip(1);
    let Some(root) = arguments.next().map(PathBuf::from) else {
        eprintln!("usage: list_bench <folder> [--order read-dir-first]");
        std::process::exit(2);
    };
    let read_dir_first = arguments.any(|argument| argument == "read-dir-first");
    let method = list(&root).map(|(_, method)| method);
    println!("{}: listed with {method:?}", root.display());
    if read_dir_first {
        measure("read_dir", &root, list_with_read_dir);
        measure("bulk", &root, bulk);
    } else {
        measure("bulk", &root, bulk);
        measure("read_dir", &root, list_with_read_dir);
    }
}
