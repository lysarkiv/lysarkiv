//! Camera profiles (#254): DNG camera profile (`.dcp`) files read where
//! they are, clean-room from Adobe's public DNG specification 1.7.1.0
//! (chapter 6, "Mapping Camera Color Space to CIE XYZ Space", and the
//! camera profile tags of chapter 4), and the library that finds them.
//!
//! Lysarkiv never copies, ships or embeds a third-party profile: its tests and
//! the control demo use [`synthetic_parts`], a profile whose every value
//! is written here.

pub mod dcp;
mod library;
pub mod store;

pub use dcp::{DcpError, DcpHeader, parse, parse_dng, read_header, write};
pub use library::{
    ENV_DIRS, LoadError, Lookup, MAX_INTERNED_BYTES, MISSING_RECHECK, ProfileEntry, Resolved,
    adobe_dirs, adobe_folders, camera_model, default_dirs, dirs, has_profile_named, hash_of,
    index_ready, indexed_files, indexed_profiles, intern_embedded, load, normalise_model,
    profiles_for, refresh, rescan, resolve, set_adobe_folders, set_dirs, set_store, settled,
    stage_for, try_resolve, try_stage_for, warm,
};
pub use store::{
    ImportedProfile, KnownFiles, PROFILES_DIR, ProfileStore, StoreError, StoredProfile,
    canonical_profile_name, is_adobe_own, is_adobe_profile_name,
};

use image_domain::{HsvTable, ProfileCalibration, ProfileParts};

/// A profile made up for tests and the control demo: an sRGB-like camera
/// (its colour matrices are XYZ to linear sRGB, a little apart at the two
/// illuminants), forward matrices, two HueSatMaps, a LookTable with
/// sRGB-encoded value divisions and a gentle S tone curve. `strength`
/// scales the tables' shifts (0 leaves them neutral; 1 is clearly
/// visible).
pub fn synthetic_parts(name: &str, camera_model: &str, strength: f32) -> ProfileParts {
    // XYZ (D65) to linear sRGB, and a slightly warmer variant for A.
    const XYZ_TO_SRGB: [[f32; 3]; 3] = [
        [3.240_454, -1.537_139, -0.498_531],
        [-0.969_266, 1.876_011, 0.041_556],
        [0.055_643, -0.204_026, 1.057_225],
    ];
    const XYZ_TO_CAMERA_A: [[f32; 3]; 3] =
        [[3.1, -1.45, -0.52], [-0.95, 1.9, 0.03], [0.07, -0.22, 1.12]];
    // Linear sRGB to XYZ D50 (a white-balanced camera's white maps to D50).
    const FORWARD: [[f32; 3]; 3] = [
        [0.436_075, 0.385_065, 0.143_080],
        [0.222_504, 0.716_879, 0.060_617],
        [0.013_932, 0.097_105, 0.714_173],
    ];
    let hue_sat = |phase: f32| {
        let (hues, saturations) = (12u32, 4u32);
        let entries = (0..hues)
            .flat_map(|hue| {
                (0..saturations).map(move |saturation| {
                    let angle = hue as f32 / hues as f32 * std::f32::consts::TAU + phase;
                    let s = saturation as f32 / (saturations - 1) as f32;
                    [
                        strength * 12.0 * angle.sin() * s,
                        1.0 + strength * 0.15 * angle.cos(),
                        1.0 + strength * 0.05 * (angle * 2.0).sin() * s,
                    ]
                })
            })
            .collect();
        HsvTable::new([hues, saturations, 1], false, entries, "a synthetic table")
            .expect("the synthetic HueSatMap is valid")
    };
    let look = {
        let (hues, saturations, values) = (6u32, 3u32, 3u32);
        let entries = (0..values)
            .flat_map(|value| {
                (0..hues).flat_map(move |hue| {
                    (0..saturations).map(move |saturation| {
                        let v = value as f32 / (values - 1) as f32;
                        let s = saturation as f32 / (saturations - 1) as f32;
                        let angle = hue as f32 / hues as f32 * std::f32::consts::TAU;
                        [
                            strength * -8.0 * angle.cos() * s,
                            1.0 + strength * 0.2 * (1.0 - v),
                            1.0 + strength * 0.04 * s,
                        ]
                    })
                })
            })
            .collect();
        HsvTable::new(
            [hues, saturations, values],
            true,
            entries,
            "a synthetic table",
        )
        .expect("the synthetic LookTable is valid")
    };
    ProfileParts {
        name: name.to_owned(),
        camera_model: camera_model.to_owned(),
        calibrations: vec![
            ProfileCalibration {
                illuminant: 17,
                color_matrix: XYZ_TO_CAMERA_A,
                forward_matrix: Some(FORWARD),
            },
            ProfileCalibration {
                illuminant: 21,
                color_matrix: XYZ_TO_SRGB,
                forward_matrix: Some(FORWARD),
            },
        ],
        hue_sat_maps: vec![hue_sat(0.0), hue_sat(0.4)],
        look_table: Some(look),
        tone_curve: Some(vec![
            [0.0, 0.0],
            [0.1, 0.07],
            [0.25, 0.22],
            [0.5, 0.55],
            [0.75, 0.82],
            [1.0, 1.0],
        ]),
        baseline_exposure_offset: 0.0,
        default_black_render: Some(0),
        embed_policy: Some(3),
        copyright: Some("Synthetic profile written by Lysarkiv".to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image_domain::CameraProfile;

    fn synthetic() -> ProfileParts {
        synthetic_parts("Lysarkiv Synthetic", "Lysarkiv Test Camera", 1.0)
    }

    #[test]
    fn a_written_profile_reads_back() {
        let parts = synthetic();
        let bytes = write(&parts);
        let profile = parse(&bytes).expect("parses");
        let read = profile.parts();
        assert_eq!(read.name, parts.name);
        assert_eq!(read.camera_model, parts.camera_model);
        assert_eq!(read.calibrations.len(), 2);
        for (read, written) in read.calibrations.iter().zip(&parts.calibrations) {
            assert_eq!(read.illuminant, written.illuminant);
            for row in 0..3 {
                for column in 0..3 {
                    assert!(
                        (read.color_matrix[row][column] - written.color_matrix[row][column]).abs()
                            < 1e-5
                    );
                }
            }
            assert!(read.forward_matrix.is_some());
        }
        assert_eq!(read.hue_sat_maps, parts.hue_sat_maps);
        assert_eq!(read.look_table, parts.look_table);
        assert_eq!(read.tone_curve, parts.tone_curve);
        assert_eq!(read.copyright, parts.copyright);
        assert_eq!(read.embed_policy, Some(3));
        assert_eq!(read.default_black_render, Some(0));
        assert!(profile.tone_samples().is_some());
    }

    #[test]
    fn broken_files_are_refused_without_panicking() {
        let bytes = write(&synthetic());
        for length in (0..bytes.len()).step_by(7) {
            let _ = parse(&bytes[..length]);
        }
        // Flipped bytes anywhere: refused or parsed, never a panic.
        let mut state = 0x2545_f491_u32;
        for _ in 0..2000 {
            let mut broken = bytes.clone();
            for _ in 0..4 {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                let at = state as usize % broken.len();
                broken[at] = (state >> 8) as u8;
            }
            let _ = parse(&broken);
        }
        assert!(matches!(
            parse(b"II*\0\x08\0\0\0"),
            Err(DcpError::NotAProfile)
        ));
        assert!(parse(&[]).is_err());
    }

    #[test]
    fn a_dng_embedded_profile_reads_and_interns_once() {
        let parts = synthetic();
        let dcp = write(&parts);
        // The same IFD behind a TIFF header: how a DNG's IFD0 carries it.
        let mut dng = dcp.clone();
        dng[2..4].copy_from_slice(&42_u16.to_le_bytes());
        assert_eq!(&dcp[..2], b"II");
        assert!(matches!(parse_dng(&dcp), Err(DcpError::NotAProfile)));
        assert!(matches!(parse(&dng), Err(DcpError::NotAProfile)));
        let read = parse_dng(&dng).expect("parses");
        assert_eq!(read.name, parts.name);
        assert_eq!(read.tone_curve, parts.tone_curve);
        assert_eq!(read.hue_sat_maps, parts.hue_sat_maps);
        assert_eq!(read.calibrations.len(), 2);

        let first = intern_embedded(read.clone()).expect("interns");
        let again = intern_embedded(parse_dng(&dng).expect("parses")).expect("interns");
        assert_eq!(first, again, "equal parts share one profile");
        assert_eq!(first.profile().parts().tone_curve, parts.tone_curve);
        let mut other = read;
        other.tone_curve = Some(vec![[0.0, 0.0], [0.5, 0.4], [1.0, 1.0]]);
        assert_ne!(intern_embedded(other).expect("interns"), first);
    }

    #[test]
    fn the_header_reads_only_the_name_and_camera() {
        let dir = std::env::temp_dir().join(format!("lysarkiv254-header-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join("synthetic.dcp");
        std::fs::write(&path, write(&synthetic())).expect("writes");
        let header = read_header(&path).expect("reads");
        assert_eq!(header.name, "Lysarkiv Synthetic");
        assert_eq!(header.camera_model, "Lysarkiv Test Camera");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_neutral_synthetic_profile_keeps_greys() {
        let profile = CameraProfile::new(synthetic_parts("Flat", "Lysarkiv Test Camera", 0.0))
            .expect("valid");
        let leaked: &'static CameraProfile = Box::leak(Box::new(profile));
        let identity = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        let stage = image_domain::ProfileStage::bind(
            image_domain::ProfileRef(leaked),
            identity,
            [2.0, 1.0, 1.5],
        )
        .expect("binds");
        for grey in [0.02_f32, 0.18, 0.5, 0.9] {
            let out = stage.scene([grey; 3]);
            assert!(
                (out[0] - out[1]).abs() < 1e-4 && (out[1] - out[2]).abs() < 1e-4,
                "{grey}: {out:?}"
            );
        }
    }

    #[test]
    fn the_library_finds_resolves_and_interns() {
        let dir = std::env::temp_dir().join(format!("lysarkiv254-library-{}", std::process::id()));
        let nested = dir.join("Camera A");
        std::fs::create_dir_all(&nested).expect("temp dir");
        let standard = write(&synthetic_parts(
            "Adobe Standard",
            "Lysarkiv Test Camera",
            0.5,
        ));
        std::fs::write(dir.join("standard.dcp"), &standard).expect("writes");
        std::fs::write(
            nested.join("look.dcp"),
            write(&synthetic_parts(
                "Lysarkiv Look",
                "Lysarkiv Test Camera",
                1.0,
            )),
        )
        .expect("writes");
        std::fs::write(
            nested.join("other.dcp"),
            write(&synthetic_parts("Lysarkiv Look", "Another Camera", 1.0)),
        )
        .expect("writes");
        std::fs::write(nested.join("garbage.dcp"), b"not a profile").expect("writes");
        set_dirs(vec![dir.clone()]);

        let names: Vec<String> = profiles_for("lysarkiv test-camera")
            .into_iter()
            .map(|entry| entry.name)
            .collect();
        assert_eq!(names, ["Adobe Standard", "Lysarkiv Look"]);
        assert_eq!(indexed_files(), 3);

        // By name: each camera finds its own file.
        let by_name = image_domain::ProfileChoice::new("Lysarkiv Look", "");
        let mine = resolve(by_name, "Lysarkiv Test Camera").expect("resolves");
        let theirs = resolve(by_name, "Another Camera").expect("resolves");
        assert_ne!(mine.hash, theirs.hash);
        assert_eq!(mine.profile.0.camera_model(), "Lysarkiv Test Camera");
        // By hash: the same interned profile.
        let by_hash = image_domain::ProfileChoice::new("Adobe Standard", &hash_of(&standard));
        let first = resolve(by_hash, "Lysarkiv Test Camera").expect("resolves");
        let (_, again) = load(&dir.join("standard.dcp")).expect("loads");
        assert_eq!(first.profile, again);
        // A camera without the profile renders without it.
        assert!(resolve(by_hash, "Unknown Camera").is_none());
        assert!(
            resolve(
                image_domain::ProfileChoice::new("Nope", ""),
                "Lysarkiv Test Camera"
            )
            .is_none()
        );

        // Without waiting: what is known now, the rest in the background.
        assert!(matches!(
            try_resolve(by_name, "Lysarkiv Test Camera"),
            Lookup::Resolved(found) if found.hash == mine.hash
        ));
        let fresh = image_domain::ProfileChoice::new("Lysarkiv Fresh", "");
        assert_eq!(try_resolve(fresh, "Lysarkiv Test Camera"), Lookup::Pending);
        let settles = |want: fn(&Lookup) -> bool| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
            loop {
                let lookup = try_resolve(fresh, "Lysarkiv Test Camera");
                if want(&lookup) {
                    return lookup;
                }
                assert!(std::time::Instant::now() < deadline, "{lookup:?}");
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        };
        settles(|lookup| *lookup == Lookup::Missing);
        // Installed since: a refresh reads the folders again and finds it,
        // while the index in use keeps answering.
        std::fs::write(
            nested.join("fresh.dcp"),
            write(&synthetic_parts(
                "Lysarkiv Fresh",
                "Lysarkiv Test Camera",
                1.0,
            )),
        )
        .expect("writes");
        let before = settled();
        refresh();
        assert!(index_ready());
        let found = settles(|lookup| matches!(lookup, Lookup::Resolved(_)));
        assert!(settled() > before);
        let Lookup::Resolved(found) = found else {
            unreachable!()
        };
        assert_eq!(found.profile.0.name(), "Lysarkiv Fresh");
        std::fs::remove_dir_all(&dir).ok();
    }
}
