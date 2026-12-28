//! The dry-run relink plan (#227, step 4) on temporary folders.

include!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/raw_test_guard.rs"
));

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Instant;

use catalog_sqlite::{DestinationRow, PhotoId, RelinkSubject};
use library_index::{Found, Mismatch, PlanProgress, file_identity, fingerprint, plan_relink};

struct Temp(PathBuf);

impl Temp {
    fn new(name: &str) -> Self {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "lysarkiv227s4-plan-{name}-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("temp");
        Self(fs::canonicalize(&path).expect("canonical"))
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn write(path: &Path, content: &[u8]) {
    fs::create_dir_all(path.parent().expect("parent")).expect("folder");
    fs::write(path, content).expect("write");
}

/// The subject a catalogued file at `path` (under `folder`) would give.
fn subject(id: &str, folder: &Path, path: &Path) -> RelinkSubject {
    let relative = path.strip_prefix(folder).expect("inside");
    RelinkSubject {
        id: PhotoId::from_catalog(id),
        file_name: relative
            .file_name()
            .expect("name")
            .to_string_lossy()
            .into_owned(),
        subfolder: relative
            .parent()
            .map(|parent| parent.to_string_lossy().into_owned())
            .unwrap_or_default(),
        byte_size: Some(fs::metadata(path).expect("metadata").len()),
        fingerprint: Some(fingerprint(path).expect("fingerprint")),
        capture_time: None,
    }
}

fn content(seed: u32, len: usize) -> Vec<u8> {
    (0..len)
        .map(|index| (index as u32).wrapping_mul(31).wrapping_add(seed) as u8)
        .collect()
}

#[test]
fn a_plan_finds_files_in_place_and_by_name_and_lists_the_rest() {
    let temp = Temp::new("kinds");
    let local = temp.0.join("local/Rome");
    let nas = temp.0.join("nas/Rome");
    let names = [
        "a.raf",
        "Day 2/b.raf",
        "c.raf",
        "d.raf",
        "e.raf",
        "twin.raf",
        "Other/twin.raf",
    ];
    for (seed, name) in names.iter().enumerate() {
        write(&local.join(name), &content(seed as u32, 4096));
    }
    let subjects: Vec<RelinkSubject> = names
        .iter()
        .enumerate()
        .map(|(index, name)| subject(&format!("p{index}"), &local, &local.join(name)))
        .collect();
    // a: in place. b: reorganised into another subfolder. c: missing.
    // d: another size. e: same size, other content. twin: ambiguous.
    write(&nas.join("a.raf"), &content(0, 4096));
    write(&nas.join("Moved/b.raf"), &content(1, 4096));
    write(&nas.join("d.raf"), &content(3, 4000));
    write(&nas.join("e.raf"), &content(99, 4096));
    write(&nas.join("x/twin.raf"), &content(5, 4096));
    write(&nas.join("y/twin.raf"), &content(5, 4096));
    write(&nas.join(".hidden/c.raf"), &content(2, 4096));
    write(&nas.join("notes.txt"), b"not a photo");
    fs::remove_dir_all(&local).expect("trash");

    let progress = PlanProgress::default();
    let plan = plan_relink(&subjects, &nas, &HashMap::new(), &progress).expect("plan");
    assert_eq!(plan.listed, 6);
    assert_eq!(progress.checked.load(Ordering::Relaxed), subjects.len());
    let found: Vec<(&str, Found, PathBuf)> = plan
        .items
        .iter()
        .map(|item| (item.photo.as_str(), item.found, item.path.clone()))
        .collect();
    assert_eq!(
        found,
        [
            ("p0", Found::InPlace, nas.join("a.raf")),
            ("p1", Found::ByName, nas.join("Moved/b.raf")),
        ]
    );
    assert_eq!(plan.in_place(), 1);
    assert_eq!(plan.by_name(), 1);
    assert_eq!(plan.not_found, ["c.raf"]);
    assert_eq!(
        plan.differs,
        [
            ("d.raf".to_owned(), Mismatch::Size),
            ("e.raf".to_owned(), Mismatch::Content),
            ("twin.raf".to_owned(), Mismatch::Several),
            ("twin.raf".to_owned(), Mismatch::Several),
        ]
    );
    let item = &plan.items[0];
    assert_eq!(
        item.fingerprint.as_deref(),
        subjects[0].fingerprint.as_deref()
    );
    assert_eq!(item.identity.byte_size, 4096);
    assert_eq!(plan.catalogue_folder(), nas);
    let targets = plan.targets(false);
    assert_eq!(targets.len(), 2);
    assert_eq!(targets[1].path, nas.join("Moved/b.raf"));
}

#[test]
fn catalogued_rows_are_duplicates_and_rows_with_work_are_conflicts() {
    let temp = Temp::new("rows");
    let local = temp.0.join("local");
    let nas = temp.0.join("nas");
    for (seed, name) in ["a.raf", "b.raf", "c.raf"].iter().enumerate() {
        write(&local.join(name), &content(seed as u32, 2048));
        write(&nas.join(name), &content(seed as u32, 2048));
    }
    let subjects: Vec<RelinkSubject> = ["a.raf", "b.raf", "c.raf"]
        .iter()
        .enumerate()
        .map(|(index, name)| {
            let mut subject = subject(&format!("old{index}"), &local, &local.join(name));
            subject.capture_time = Some("2024-05-01T10:00:00".to_owned());
            subject
        })
        .collect();
    let row = |name: &str, has_work: bool, capture: &str| {
        let path = nas.join(name);
        (
            path.clone(),
            DestinationRow {
                id: PhotoId::from_catalog(format!("new-{name}")),
                identity: Some(file_identity(&fs::metadata(&path).expect("metadata"))),
                fingerprint: Some("reused".to_owned()),
                capture_time: Some(capture.to_owned()),
                has_work,
            },
        )
    };
    let rows: HashMap<PathBuf, DestinationRow> = [
        row("a.raf", false, "2024-05-01T10:00:00"),
        row("b.raf", true, "2024-05-01T10:00:00"),
        row("c.raf", false, "2024-06-01T10:00:00"),
    ]
    .into_iter()
    .collect();
    // The rows' recorded fingerprint is reused, not reread: make it the
    // subjects' so content matches.
    let rows: HashMap<PathBuf, DestinationRow> = rows
        .into_iter()
        .map(|(path, mut row)| {
            let name = path.file_name().expect("name").to_string_lossy();
            row.fingerprint = subjects
                .iter()
                .find(|subject| subject.file_name == name)
                .and_then(|subject| subject.fingerprint.clone());
            (path, row)
        })
        .collect();
    let plan = plan_relink(&subjects, &nas, &rows, &PlanProgress::default()).expect("plan");
    assert_eq!(plan.differs, [("c.raf".to_owned(), Mismatch::CaptureTime)]);
    assert_eq!(plan.items.len(), 2);
    assert_eq!(plan.conflicts(), 1);
    assert_eq!(plan.in_place(), 1);
    assert_eq!(plan.merges(false), 1);
    assert_eq!(plan.merges(true), 2);
    let leave_both = plan.targets(false);
    assert_eq!(leave_both.len(), 1);
    assert_eq!(
        leave_both[0].merge.as_ref().map(PhotoId::as_str),
        Some("new-a.raf")
    );
    assert_eq!(plan.targets(true).len(), 2);
}

#[test]
fn a_capture_time_read_from_the_file_must_match() {
    require_raw_fixtures!(["pentax-k10d-iso100.pef"]);
    let temp = Temp::new("capture");
    let local = temp.0.join("local");
    let nas = temp.0.join("nas");
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/raw/pentax-k10d-iso100.pef");
    fs::create_dir_all(&local).expect("local");
    fs::create_dir_all(&nas).expect("nas");
    fs::copy(&fixture, local.join("a.pef")).expect("copy");
    fs::copy(&fixture, local.join("b.pef")).expect("copy");
    fs::copy(&fixture, nas.join("a.pef")).expect("copy");
    fs::copy(&fixture, nas.join("b.pef")).expect("copy");
    let capture = raw_capture_time(&fixture);
    let mut right = subject("right", &local, &local.join("a.pef"));
    right.capture_time = Some(capture);
    let mut wrong = subject("wrong", &local, &local.join("b.pef"));
    wrong.capture_time = Some("1999-01-01T00:00:00".to_owned());
    let plan = plan_relink(
        &[right, wrong],
        &nas,
        &HashMap::new(),
        &PlanProgress::default(),
    )
    .expect("plan");
    assert_eq!(plan.items.len(), 1);
    assert_eq!(plan.items[0].photo.as_str(), "right");
    assert_eq!(plan.differs, [("b.pef".to_owned(), Mismatch::CaptureTime)]);
}

fn raw_capture_time(path: &Path) -> String {
    let inspection = raw_loader::RawDecoder
        .inspect(
            path,
            raw_loader::InspectOptions {
                embedded_preview: false,
            },
        )
        .expect("inspect");
    library_index::photo_metadata(inspection.capture)
        .capture_time
        .expect("capture time")
}

#[test]
fn an_unreadable_destination_fails_and_a_cancelled_plan_stops() {
    let temp = Temp::new("errors");
    assert!(
        plan_relink(
            &[],
            &temp.0.join("absent"),
            &HashMap::new(),
            &PlanProgress::default()
        )
        .is_err()
    );
    let progress = PlanProgress::default();
    progress.cancel.store(true, Ordering::Relaxed);
    let error = plan_relink(&[], &temp.0, &HashMap::new(), &progress).expect_err("cancelled");
    assert_eq!(error.kind(), std::io::ErrorKind::Interrupted);
}

/// The plan for 10,000 missing photos in 100 folders, with every
/// fingerprint read from disk (nothing catalogued at the destination).
/// `cargo test --release -p library-index --test relink_plan -- --ignored
/// --nocapture` prints the time.
#[test]
#[ignore = "measurement: writes 10,000 files"]
fn plan_time_for_ten_thousand_missing_photos() {
    let temp = Temp::new("10k");
    let nas = temp.0.join("nas");
    let mut subjects = Vec::with_capacity(10_000);
    for index in 0..10_000u32 {
        let relative = format!("{:03}/DSCF{index:05}.RAF", index / 100);
        let bytes = content(index, 160 * 1024);
        write(&nas.join(&relative), &bytes);
        let size = bytes.len() as u64;
        // Subjects come from the catalog; their fingerprint is the NAS
        // copy's, as rsync made it.
        let path = nas.join(&relative);
        subjects.push(RelinkSubject {
            id: PhotoId::from_catalog(format!("p{index}")),
            file_name: format!("DSCF{index:05}.RAF"),
            subfolder: format!("{:03}", index / 100),
            byte_size: Some(size),
            fingerprint: Some(fingerprint(&path).expect("fingerprint")),
            capture_time: None,
        });
    }
    let started = Instant::now();
    let plan =
        plan_relink(&subjects, &nas, &HashMap::new(), &PlanProgress::default()).expect("plan");
    let elapsed = started.elapsed();
    assert_eq!(plan.items.len(), 10_000);
    eprintln!(
        "relink plan: 10,000 missing photos, fingerprints read: {:.0} ms",
        elapsed.as_secs_f64() * 1000.0
    );
    let rows: HashMap<PathBuf, DestinationRow> = plan
        .items
        .iter()
        .map(|item| {
            (
                item.path.clone(),
                DestinationRow {
                    id: PhotoId::from_catalog(format!("new-{}", item.photo.as_str())),
                    identity: Some(item.identity.clone()),
                    fingerprint: item.fingerprint.clone(),
                    capture_time: None,
                    has_work: false,
                },
            )
        })
        .collect();
    let started = Instant::now();
    let plan = plan_relink(&subjects, &nas, &rows, &PlanProgress::default()).expect("plan");
    let elapsed = started.elapsed();
    assert_eq!(plan.merges(false), 10_000);
    eprintln!(
        "relink plan: 10,000 missing photos, destination catalogued: {:.0} ms",
        elapsed.as_secs_f64() * 1000.0
    );
}
