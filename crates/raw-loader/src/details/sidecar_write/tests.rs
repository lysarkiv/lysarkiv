use std::cell::Cell;

use photo_metadata::Descriptive;

use super::*;
use crate::details::{SidecarField, read_xmp_packet, read_xmp_sidecar};

const LIGHTROOM_SIDECAR: &str = include_str!("../../../fixtures/xmp/lightroom-classic.xmp");
const DARKTABLE_SIDECAR: &str = include_str!("../../../fixtures/xmp/darktable.RAF.xmp");

fn scratch(test: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("lysarkiv-sidecar-{test}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn photo(dir: &Path, name: &str) -> PathBuf {
    let path = dir.join(name);
    fs::write(&path, b"not really a photo").unwrap();
    path
}

fn descriptive() -> Descriptive {
    Descriptive {
        title: Some("Written by Lysarkiv".into()),
        keywords: vec!["one".into(), "two".into()],
        rating: Some(4),
        ..Descriptive::default()
    }
}

fn write<'a>(
    descriptive: &'a Descriptive,
    expected: SidecarExpectation,
    backup: SidecarBackup,
) -> SidecarWrite<'a> {
    SidecarWrite {
        update: SidecarUpdate {
            descriptive,
            fields: &SidecarField::ALL,
            metadata_date: None,
        },
        expected,
        backup,
        existing: SidecarExisting::Merge,
    }
}

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[test]
fn a_new_sidecar_round_trips_through_the_reader() {
    let dir = scratch("new");
    let raw = photo(&dir, "DSCF0001.RAF");
    let values = descriptive();
    let written = write_xmp_sidecar(
        &raw,
        &write(
            &values,
            SidecarExpectation::Unchanged(Vec::new()),
            SidecarBackup::Once,
        ),
    )
    .unwrap();
    assert_eq!(written.file_name, "DSCF0001.xmp");
    assert!(written.written && written.created);
    assert_eq!(written.backup, None);
    assert_eq!(written.stamps, xmp_sidecar_stamps(&raw));
    let sidecar = read_xmp_sidecar(&raw).unwrap();
    assert_eq!(sidecar.file_name, "DSCF0001.xmp");
    assert_eq!(sidecar.descriptive, values);
    assert_eq!(names(&dir), ["DSCF0001.RAF", "DSCF0001.xmp"]);

    // The same values again: nothing is written.
    let modified = fs::metadata(dir.join("DSCF0001.xmp"))
        .unwrap()
        .modified()
        .unwrap();
    let again = write_xmp_sidecar(
        &raw,
        &write(
            &values,
            SidecarExpectation::Unchanged(written.stamps.clone()),
            SidecarBackup::Once,
        ),
    )
    .unwrap();
    assert!(!again.written);
    assert_eq!(again.stamps, written.stamps);
    assert_eq!(
        fs::metadata(dir.join("DSCF0001.xmp"))
            .unwrap()
            .modified()
            .unwrap(),
        modified
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn which_file_is_written() {
    let dir = scratch("which");
    // A JPEG or DNG on its own gets `NAME.xmp`.
    let jpeg = photo(&dir, "solo.jpg");
    assert_eq!(sidecar_path_for_writing(&jpeg), Some(dir.join("solo.xmp")));
    let dng = photo(&dir, "alone.DNG");
    assert_eq!(sidecar_path_for_writing(&dng), Some(dir.join("alone.xmp")));
    // In a RAW+JPEG pair the RAW owns `NAME.xmp`; the JPEG writes its own.
    let raw = photo(&dir, "pair.NEF");
    let paired = photo(&dir, "pair.JPG");
    fs::write(dir.join("pair.xmp"), LIGHTROOM_SIDECAR).unwrap();
    assert_eq!(sidecar_path_for_writing(&raw), Some(dir.join("pair.xmp")));
    assert_eq!(
        sidecar_path_for_writing(&paired),
        Some(dir.join("pair.JPG.xmp"))
    );
    let values = descriptive();
    write_xmp_sidecar(
        &paired,
        &write(&values, SidecarExpectation::Any, SidecarBackup::Skip),
    )
    .unwrap();
    assert_eq!(
        fs::read_to_string(dir.join("pair.xmp")).unwrap(),
        LIGHTROOM_SIDECAR
    );
    assert!(
        fs::read_to_string(dir.join("pair.JPG.xmp"))
            .unwrap()
            .contains("Written by Lysarkiv")
    );
    // darktable's `NAME.EXT.xmp` is used when it is the only one.
    let dark = photo(&dir, "DSCF0002.RAF");
    fs::write(dir.join("DSCF0002.RAF.xmp"), DARKTABLE_SIDECAR).unwrap();
    assert_eq!(
        sidecar_path_for_writing(&dark),
        Some(dir.join("DSCF0002.RAF.xmp"))
    );
    // Other files get none.
    for other in ["scan.tif", "phone.HEIC", "notes.txt", "noextension"] {
        let path = photo(&dir, other);
        assert_eq!(sidecar_path_for_writing(&path), None, "{other}");
        assert!(matches!(
            write_xmp_sidecar(
                &path,
                &write(&values, SidecarExpectation::Any, SidecarBackup::Skip)
            ),
            Err(SidecarWriteError::Unsupported)
        ));
    }
    assert!(
        !names(&dir)
            .iter()
            .any(|name| name.starts_with("scan") && name.ends_with("xmp"))
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_paired_dng_prefers_its_own_sidecar_when_available() {
    let dir = scratch("pair");
    // Adobe DNG Converter output beside its RAF; both are in the catalog.
    let raf = photo(&dir, "DSCF0001.RAF");
    let dng = photo(&dir, "DSCF0001.dng");
    fs::write(dir.join("DSCF0001.xmp"), LIGHTROOM_SIDECAR).unwrap();
    // Case-folded: where names ignore case, `NAME.XMP` is there too.
    let file_names = |stamps: &[SidecarStamp]| -> Vec<String> {
        let mut names: Vec<String> = stamps
            .iter()
            .map(|stamp| stamp.file_name.to_ascii_lowercase())
            .collect();
        names.dedup();
        names
    };
    let title = |photo: &Path| read_xmp_sidecar(photo).map(|s| (s.file_name, s.descriptive.title));
    let lightroom_title = read_xmp_packet(LIGHTROOM_SIDECAR.as_bytes()).unwrap().title;

    // A rescan of a DNG the catalog stored with `[NAME.xmp]` stamps (#351):
    // the stamps and the sidecar read are as they were, so nothing reads
    // as changed and the metadata the user sees stays.
    let stored = xmp_sidecar_stamps(&dng);
    assert_eq!(file_names(&stored), ["dscf0001.xmp"]);
    assert_eq!(xmp_sidecar_stamps(&dng), stored);
    assert_eq!(
        title(&dng),
        Some(("DSCF0001.xmp".into(), lightroom_title.clone()))
    );
    assert_eq!(
        sidecar_path_for_writing(&dng).unwrap(),
        dir.join("DSCF0001.dng.xmp")
    );

    let values = descriptive();
    let raf_written = write_xmp_sidecar(
        &raf,
        &write(
            &values,
            SidecarExpectation::Unchanged(xmp_sidecar_stamps(&raf)),
            SidecarBackup::Skip,
        ),
    )
    .unwrap();
    // The RAF's write changed `NAME.xmp`, which the DNG's stored stamps
    // include: no conflict, as the DNG doesn't write that file.
    let dng_values = Descriptive {
        title: Some("The DNG".into()),
        ..values.clone()
    };
    let dng_written = write_xmp_sidecar(
        &dng,
        &write(
            &dng_values,
            SidecarExpectation::Unchanged(stored),
            SidecarBackup::Skip,
        ),
    )
    .unwrap();
    assert_eq!(dng_written.file_name, "DSCF0001.dng.xmp");
    assert!(dng_written.created);
    assert_eq!(dng_written.stamps, xmp_sidecar_stamps(&dng));
    assert_eq!(
        file_names(&dng_written.stamps),
        ["dscf0001.xmp", "dscf0001.dng.xmp"]
    );
    assert_eq!(file_names(&raf_written.stamps), ["dscf0001.xmp"]);

    // And back: each write leaves the other's expectation intact.
    let raf_values = Descriptive {
        title: Some("The RAF".into()),
        ..values.clone()
    };
    assert!(
        write_xmp_sidecar(
            &raf,
            &write(
                &raf_values,
                SidecarExpectation::Unchanged(raf_written.stamps),
                SidecarBackup::Skip,
            ),
        )
        .unwrap()
        .written
    );
    let dng_values = Descriptive {
        title: Some("The DNG, again".into()),
        ..values.clone()
    };
    let dng_written = write_xmp_sidecar(
        &dng,
        &write(
            &dng_values,
            SidecarExpectation::Unchanged(dng_written.stamps),
            SidecarBackup::Skip,
        ),
    )
    .unwrap();
    assert!(dng_written.written);
    let own = |name: &str| read_xmp_packet(&fs::read(dir.join(name)).unwrap()).unwrap();
    assert_eq!(own("DSCF0001.xmp").title.as_deref(), Some("The RAF"));
    assert_eq!(
        own("DSCF0001.dng.xmp").title.as_deref(),
        Some("The DNG, again")
    );
    assert_eq!(
        title(&dng),
        Some(("DSCF0001.dng.xmp".into(), Some("The DNG, again".into())))
    );

    // A change to the DNG's own sidecar is still a conflict.
    let stale = dng_written.stamps;
    fs::write(dir.join("DSCF0001.dng.xmp"), DARKTABLE_SIDECAR).unwrap();
    let result = write_xmp_sidecar(
        &dng,
        &write(
            &values,
            SidecarExpectation::Unchanged(stale),
            SidecarBackup::Skip,
        ),
    );
    assert!(
        matches!(result, Err(SidecarWriteError::Conflict { .. })),
        "{result:?}"
    );
    assert_eq!(
        fs::read_to_string(dir.join("DSCF0001.dng.xmp")).unwrap(),
        DARKTABLE_SIDECAR
    );

    // A DNG on its own writes `NAME.xmp`, the first sidecar it reads.
    fs::remove_file(&raf).unwrap();
    assert_eq!(
        sidecar_path_for_writing(&dng).unwrap(),
        dir.join("DSCF0001.xmp")
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn an_upper_case_sidecar_keeps_its_name() {
    let dir = scratch("case");
    let raw = photo(&dir, "IMG_0001.CR2");
    fs::write(dir.join("IMG_0001.XMP"), LIGHTROOM_SIDECAR).unwrap();
    let values = descriptive();
    let written = write_xmp_sidecar(
        &raw,
        &write(&values, SidecarExpectation::Any, SidecarBackup::Skip),
    )
    .unwrap();
    assert_eq!(written.file_name, "IMG_0001.XMP");
    assert_eq!(names(&dir), ["IMG_0001.CR2", "IMG_0001.XMP"]);
    assert_eq!(
        read_xmp_sidecar(&raw).unwrap().descriptive.title,
        values.title
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn app_created_policy_allows_only_the_exact_version_it_created() {
    let dir = scratch("app-created");
    let raw = photo(&dir, "photo.pef");
    let first = descriptive();
    let changed = Descriptive {
        title: Some("Catalog changed its title".into()),
        ..first.clone()
    };
    let mut request = write(&first, SidecarExpectation::Any, SidecarBackup::Skip);
    request.existing = SidecarExisting::AppCreated(None);
    let created = write_xmp_sidecar(&raw, &request).unwrap();
    assert!(created.created);
    let mut request = write(&changed, SidecarExpectation::Any, SidecarBackup::Skip);
    request.existing = SidecarExisting::AppCreated(created.installed.as_ref());
    let updated = write_xmp_sidecar(&raw, &request).unwrap();
    assert!(updated.written);
    assert_eq!(updated.previous, created.installed);

    let sidecar = dir.join("photo.xmp");
    fs::write(&sidecar, LIGHTROOM_SIDECAR).unwrap();
    request.existing = SidecarExisting::AppCreated(updated.installed.as_ref());
    assert!(matches!(
        write_xmp_sidecar(&raw, &request),
        Err(SidecarWriteError::External(_))
    ));
    assert_eq!(fs::read_to_string(sidecar).unwrap(), LIGHTROOM_SIDECAR);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn another_apps_sidecar_is_merged_with_a_one_time_backup() {
    let dir = scratch("backup");
    let raw = photo(&dir, "DSCF0003.RAF");
    let sidecar = dir.join("DSCF0003.xmp");
    fs::write(&sidecar, LIGHTROOM_SIDECAR).unwrap();
    let values = descriptive();
    let first = write_xmp_sidecar(
        &raw,
        &write(
            &values,
            SidecarExpectation::Unchanged(xmp_sidecar_stamps(&raw)),
            SidecarBackup::Once,
        ),
    )
    .unwrap();
    assert!(first.written && !first.created);
    assert_eq!(
        first.backup.as_deref(),
        Some("DSCF0003.xmp.lysarkiv-backup")
    );
    assert_eq!(
        fs::read_to_string(dir.join("DSCF0003.xmp.lysarkiv-backup")).unwrap(),
        LIGHTROOM_SIDECAR
    );
    let merged = fs::read_to_string(&sidecar).unwrap();
    assert!(merged.contains("crs:Exposure2012=\"+0.35\""));
    assert_eq!(
        read_xmp_sidecar(&raw).unwrap().descriptive.title,
        values.title
    );

    // A later change keeps the first backup.
    let changed = Descriptive {
        title: Some("Second".into()),
        ..values.clone()
    };
    let second = write_xmp_sidecar(
        &raw,
        &write(
            &changed,
            SidecarExpectation::Unchanged(first.stamps),
            SidecarBackup::Once,
        ),
    )
    .unwrap();
    assert!(second.written);
    assert_eq!(second.backup, None);
    assert_eq!(
        fs::read_to_string(dir.join("DSCF0003.xmp.lysarkiv-backup")).unwrap(),
        LIGHTROOM_SIDECAR
    );
    assert_eq!(
        names(&dir),
        [
            "DSCF0003.RAF",
            "DSCF0003.xmp",
            "DSCF0003.xmp.lysarkiv-backup"
        ]
    );
    // Backup files are not sidecars to the reader.
    assert_eq!(xmp_sidecar_stamps(&raw).len(), second.stamps.len());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_legacy_backup_is_kept_without_making_a_second_one() {
    let dir = scratch("legacy-backup");
    let raw = photo(&dir, "DSCF0003.RAF");
    fs::write(dir.join("DSCF0003.xmp"), LIGHTROOM_SIDECAR).unwrap();
    let legacy = dir.join("DSCF0003.xmp.pwl-backup");
    fs::write(&legacy, b"original sidecar").unwrap();
    let result = write_xmp_sidecar(
        &raw,
        &write(
            &descriptive(),
            SidecarExpectation::Unchanged(xmp_sidecar_stamps(&raw)),
            SidecarBackup::Once,
        ),
    )
    .unwrap();
    assert!(result.written);
    assert_eq!(result.backup, None);
    assert_eq!(fs::read(legacy).unwrap(), b"original sidecar");
    assert!(!dir.join("DSCF0003.xmp.lysarkiv-backup").exists());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_sidecar_changed_since_it_was_read_is_a_conflict() {
    let dir = scratch("conflict");
    let raw = photo(&dir, "DSCF0004.RAF");
    let sidecar = dir.join("DSCF0004.xmp");
    fs::write(&sidecar, LIGHTROOM_SIDECAR).unwrap();
    let seen = xmp_sidecar_stamps(&raw);
    // Another app rewrites it (a different size, so the stamp differs even
    // on a coarse clock).
    let theirs = LIGHTROOM_SIDECAR.replace("Harbour morning", "Harbour morning, edited");
    fs::write(&sidecar, &theirs).unwrap();
    let values = descriptive();
    let conflict = write_xmp_sidecar(
        &raw,
        &write(
            &values,
            SidecarExpectation::Unchanged(seen),
            SidecarBackup::Once,
        ),
    );
    match conflict {
        Err(SidecarWriteError::Conflict { current }) => {
            assert_eq!(current, xmp_sidecar_stamps(&raw));
        }
        other => panic!("{other:?}"),
    }
    // A sidecar that appeared where none was expected is one too.
    assert!(matches!(
        write_xmp_sidecar(
            &raw,
            &write(
                &values,
                SidecarExpectation::Unchanged(Vec::new()),
                SidecarBackup::Once
            ),
        ),
        Err(SidecarWriteError::Conflict { .. })
    ));
    assert_eq!(fs::read_to_string(&sidecar).unwrap(), theirs);
    assert_eq!(names(&dir), ["DSCF0004.RAF", "DSCF0004.xmp"]);
    // With what is there now, or `Any`, it merges.
    let now = SidecarExpectation::Unchanged(xmp_sidecar_stamps(&raw));
    assert!(
        write_xmp_sidecar(&raw, &write(&values, now, SidecarBackup::Skip))
            .unwrap()
            .written
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_change_just_before_the_rename_leaves_both_files_whole() {
    let dir = scratch("race");
    let path = dir.join("DSCF0005.xmp");
    fs::write(&path, LIGHTROOM_SIDECAR).unwrap();
    let checked = Cell::new(false);
    let result = replace(
        &path,
        b"<new/>",
        None,
        &mut |_| {
            checked.set(true);
            Err(SidecarWriteError::Conflict {
                current: Vec::new(),
            })
        },
        true,
    );
    assert!(checked.get());
    assert!(matches!(result, Err(SidecarWriteError::Conflict { .. })));
    assert_eq!(fs::read_to_string(&path).unwrap(), LIGHTROOM_SIDECAR);
    assert_eq!(names(&dir), ["DSCF0005.xmp"]);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn the_install_hook_runs_with_the_final_stamp_before_the_rename() {
    let dir = scratch("hook");
    let raw = photo(&dir, "DSCF0006.RAF");
    let sidecar = dir.join("DSCF0006.xmp");
    let values = descriptive();
    let mut seen = None;
    let written = write_xmp_sidecar_with(
        &raw,
        &write(&values, SidecarExpectation::Any, SidecarBackup::Skip),
        &mut |install| {
            assert!(!sidecar.exists(), "the hook runs before the rename");
            assert!(install.created && install.previous.is_none());
            seen = Some(install.installed.clone());
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(seen, written.installed);
    assert!(written.stamps.contains(seen.as_ref().unwrap()));

    let before = fs::read(&sidecar).unwrap();
    let previous = written.installed.clone();
    let other = Descriptive {
        title: Some("Refused".into()),
        ..Descriptive::default()
    };
    let refused = write_xmp_sidecar_with(
        &raw,
        &write(&other, SidecarExpectation::Any, SidecarBackup::Skip),
        &mut |install| {
            assert!(!install.created);
            assert_eq!(install.previous, previous.as_ref());
            Err("catalog is busy".into())
        },
    );
    assert!(
        matches!(refused, Err(SidecarWriteError::Hook(message)) if message == "catalog is busy")
    );
    assert_eq!(fs::read(&sidecar).unwrap(), before);
    assert_eq!(names(&dir), ["DSCF0006.RAF", "DSCF0006.xmp"]);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_save_by_another_app_while_the_hook_waits_is_not_overwritten() {
    let dir = scratch("hook-wait");
    let raw = photo(&dir, "DSCF0007.RAF");
    let sidecar = dir.join("DSCF0007.xmp");
    fs::write(&sidecar, LIGHTROOM_SIDECAR).unwrap();
    let expected = SidecarExpectation::Unchanged(xmp_sidecar_stamps(&raw));
    let theirs = LIGHTROOM_SIDECAR.replace("</x:xmpmeta>", "<!-- saved meanwhile --></x:xmpmeta>");
    let values = descriptive();
    let mut hooked = false;
    // The hook stands in for waiting on a busy catalog; another app saves
    // the sidecar during that wait.
    let result = write_xmp_sidecar_with(
        &raw,
        &write(&values, expected, SidecarBackup::Skip),
        &mut |_| {
            hooked = true;
            fs::write(&sidecar, &theirs).map_err(|error| error.to_string())
        },
    );
    assert!(hooked);
    assert!(matches!(result, Err(SidecarWriteError::Conflict { .. })));
    assert_eq!(fs::read_to_string(&sidecar).unwrap(), theirs);
    assert_eq!(names(&dir), ["DSCF0007.RAF", "DSCF0007.xmp"]);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn unreadable_or_odd_sidecars_are_left_alone() {
    let dir = scratch("odd");
    let values = descriptive();
    let any = || write(&values, SidecarExpectation::Any, SidecarBackup::Once);
    // Malformed, then too large.
    let raw = photo(&dir, "a.RAF");
    fs::write(dir.join("a.xmp"), "<x:xmpmeta><broken").unwrap();
    assert!(matches!(
        write_xmp_sidecar(&raw, &any()),
        Err(SidecarWriteError::Merge(MergeError::Unreadable))
    ));
    assert_eq!(
        fs::read_to_string(dir.join("a.xmp")).unwrap(),
        "<x:xmpmeta><broken"
    );
    fs::write(dir.join("a.xmp"), vec![b' '; MAX_XMP + 1]).unwrap();
    assert!(matches!(
        write_xmp_sidecar(&raw, &any()),
        Err(SidecarWriteError::Merge(MergeError::Unreadable))
    ));
    // A folder with the sidecar's name.
    let folder = photo(&dir, "b.RAF");
    fs::create_dir(dir.join("b.xmp")).unwrap();
    assert!(matches!(
        write_xmp_sidecar(&folder, &any()),
        Err(SidecarWriteError::NotAFile(name)) if name == "b.xmp"
    ));
    // A link is not followed or replaced.
    #[cfg(unix)]
    {
        let linked = photo(&dir, "c.RAF");
        fs::write(dir.join("elsewhere.xmp"), LIGHTROOM_SIDECAR).unwrap();
        std::os::unix::fs::symlink(dir.join("elsewhere.xmp"), dir.join("c.xmp")).unwrap();
        assert!(matches!(
            write_xmp_sidecar(&linked, &any()),
            Err(SidecarWriteError::NotAFile(name)) if name == "c.xmp"
        ));
        assert_eq!(
            fs::read_to_string(dir.join("elsewhere.xmp")).unwrap(),
            LIGHTROOM_SIDECAR
        );
    }
    assert!(
        !names(&dir)
            .iter()
            .any(|name| name.ends_with(".tmp") || name.ends_with(".lysarkiv-backup"))
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn nothing_to_write_makes_no_sidecar() {
    let dir = scratch("nothing");
    let raw = photo(&dir, "DSCF0006.RAF");
    let empty = Descriptive::default();
    let written = write_xmp_sidecar(
        &raw,
        &write(&empty, SidecarExpectation::Any, SidecarBackup::Once),
    )
    .unwrap();
    assert!(!written.written);
    assert!(written.stamps.is_empty());
    assert_eq!(names(&dir), ["DSCF0006.RAF"]);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn the_metadata_date_alone_does_not_cause_a_write() {
    let dir = scratch("date");
    let raw = photo(&dir, "DSCF0007.RAF");
    let values = descriptive();
    let mut dated = write(&values, SidecarExpectation::Any, SidecarBackup::Skip);
    dated.update.metadata_date = Some("2026-12-13T15:46:51-08:00");
    assert!(write_xmp_sidecar(&raw, &dated).unwrap().written);
    let first = fs::read_to_string(dir.join("DSCF0007.xmp")).unwrap();
    assert!(first.contains("<xmp:MetadataDate>2026-12-13T15:46:51-08:00</xmp:MetadataDate>"));
    dated.update.metadata_date = Some("2026-12-14T08:00:00-08:00");
    assert!(!write_xmp_sidecar(&raw, &dated).unwrap().written);
    assert_eq!(fs::read_to_string(dir.join("DSCF0007.xmp")).unwrap(), first);
    fs::remove_dir_all(dir).unwrap();
}

#[cfg(unix)]
#[test]
fn permissions_are_kept_and_a_read_only_folder_fails_cleanly() {
    use std::os::unix::fs::PermissionsExt;
    let dir = scratch("permissions");
    let raw = photo(&dir, "DSCF0008.RAF");
    let sidecar = dir.join("DSCF0008.xmp");
    fs::write(&sidecar, LIGHTROOM_SIDECAR).unwrap();
    fs::set_permissions(&sidecar, fs::Permissions::from_mode(0o640)).unwrap();
    let values = descriptive();
    write_xmp_sidecar(
        &raw,
        &write(&values, SidecarExpectation::Any, SidecarBackup::Skip),
    )
    .unwrap();
    assert_eq!(
        fs::metadata(&sidecar).unwrap().permissions().mode() & 0o777,
        0o640
    );

    let before = fs::read(&sidecar).unwrap();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o555)).unwrap();
    let changed = Descriptive {
        title: Some("Cannot be written".into()),
        ..values.clone()
    };
    let result = write_xmp_sidecar(
        &raw,
        &write(&changed, SidecarExpectation::Any, SidecarBackup::Once),
    );
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
    // Root can write anyway; everyone else gets an error and no change.
    if let Err(error) = result {
        assert!(matches!(error, SidecarWriteError::Io(_)), "{error:?}");
        assert_eq!(fs::read(&sidecar).unwrap(), before);
        assert_eq!(names(&dir), ["DSCF0008.RAF", "DSCF0008.xmp"]);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[cfg(unix)]
#[test]
fn a_read_only_sidecar_is_not_replaced() {
    use std::os::unix::fs::PermissionsExt;
    let dir = scratch("read-only");
    let raw = photo(&dir, "DSCF0009.RAF");
    let sidecar = dir.join("DSCF0009.xmp");
    fs::write(&sidecar, LIGHTROOM_SIDECAR).unwrap();
    fs::set_permissions(&sidecar, fs::Permissions::from_mode(0o444)).unwrap();
    let values = descriptive();
    let result = write_xmp_sidecar(
        &raw,
        &write(&values, SidecarExpectation::Any, SidecarBackup::Once),
    );
    assert!(
        matches!(&result, Err(SidecarWriteError::NotWritable(name)) if name == "DSCF0009.xmp"),
        "{result:?}"
    );
    assert_eq!(fs::read_to_string(&sidecar).unwrap(), LIGHTROOM_SIDECAR);
    assert_eq!(names(&dir), ["DSCF0009.RAF", "DSCF0009.xmp"]);
    fs::set_permissions(&sidecar, fs::Permissions::from_mode(0o644)).unwrap();
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn concurrent_writers_never_leave_a_half_sidecar() {
    let dir = scratch("concurrent");
    let raw = photo(&dir, "DSCF0009.RAF");
    fs::write(dir.join("DSCF0009.xmp"), LIGHTROOM_SIDECAR).unwrap();
    std::thread::scope(|scope| {
        for writer in 0..4 {
            let raw = &raw;
            scope.spawn(move || {
                for round in 0..25 {
                    let values = Descriptive {
                        title: Some(format!("writer {writer} round {round}")),
                        caption: Some("x".repeat(writer * 500 + round)),
                        ..Descriptive::default()
                    };
                    let _ = write_xmp_sidecar(
                        raw,
                        &write(&values, SidecarExpectation::Any, SidecarBackup::Skip),
                    );
                }
            });
        }
        scope.spawn(|| {
            for _ in 0..200 {
                let sidecar = read_xmp_sidecar(&raw).expect("always a whole sidecar");
                assert!(sidecar.descriptive.title.is_some());
            }
        });
    });
    let text = fs::read_to_string(dir.join("DSCF0009.xmp")).unwrap();
    assert!(text.contains("crs:Exposure2012=\"+0.35\""));
    assert_eq!(names(&dir), ["DSCF0009.RAF", "DSCF0009.xmp"]);
    fs::remove_dir_all(dir).unwrap();
}
