//! Read current configuration names, with fallbacks for older setups.

use std::ffi::OsString;

fn legacy_name(name: &str) -> Option<&'static str> {
    Some(match name {
        "LYSARKIV_BENCH_INPUTS" => "PWL_BENCH_INPUTS",
        "LYSARKIV_BENCH_OUT" => "PWL_BENCH_OUT",
        "LYSARKIV_BENCH_REPEATS" => "PWL_BENCH_REPEATS",
        "LYSARKIV_CAMERA_PROFILE_DIRS" => "PWL_CAMERA_PROFILE_DIRS",
        "LYSARKIV_CATALOG_LOCK" => "PHOTO_WORKFLOW_CATALOG_LOCK",
        "LYSARKIV_CATALOG_NATIVE_SHOTS" => "PHOTO_WORKFLOW_CATALOG_NATIVE_SHOTS",
        "LYSARKIV_CONTROL" => "PHOTO_WORKFLOW_CONTROL",
        "LYSARKIV_DEVELOP_SNAPSHOT" => "PHOTO_WORKFLOW_DEVELOP_SNAPSHOT",
        "LYSARKIV_DEVELOP_TRACE" => "PHOTO_WORKFLOW_DEVELOP_TRACE",
        "LYSARKIV_FFMPEG" => "PWL_FFMPEG",
        "LYSARKIV_FILM_PACK" => "PHOTO_WORKFLOW_FILM_PACK",
        "LYSARKIV_JPEG_XL_DNG" => "PWL_JPEG_XL_DNG",
        "LYSARKIV_KEEP_CATALOG" => "PWL_KEEP_CATALOG",
        "LYSARKIV_LARGE_OFFLINE" => "PWL_LARGE_OFFLINE",
        "LYSARKIV_LIBRARY_BENCH" => "PHOTO_WORKFLOW_LIBRARY_BENCH",
        "LYSARKIV_NO_OPEN" => "PHOTO_WORKFLOW_NO_OPEN",
        "LYSARKIV_PREFERENCES" => "PHOTO_WORKFLOW_PREFERENCES",
        "LYSARKIV_PRIVATE_PHOTOS" => "PWL_PRIVATE_PHOTOS",
        "LYSARKIV_RAW_CORPUS_CACHE" => "PWL_RAW_CORPUS_CACHE",
        "LYSARKIV_RAW_CORPUS_RELEASE" => "PWL_RAW_CORPUS_RELEASE",
        "LYSARKIV_RAW_CORPUS_SOURCE" => "PWL_RAW_CORPUS_SOURCE",
        "LYSARKIV_SAMPLE" => "PWL_SAMPLE",
        "LYSARKIV_SMART_BENCH_KEEP" => "PWL_SMART_BENCH_KEEP",
        "LYSARKIV_TRASH_DIR" => "PHOTO_WORKFLOW_TRASH_DIR",
        "LYSARKIV_UI_SNAPSHOT" => "PHOTO_WORKFLOW_UI_SNAPSHOT",
        "LYSARKIV_XMP_FUZZ_SECONDS" => "PWL_XMP_FUZZ_SECONDS",
        "LYSARKIV_XMP_FUZZ_SEED" => "PWL_XMP_FUZZ_SEED",
        _ => return None,
    })
}

fn read(name: &str, mut lookup: impl FnMut(&str) -> Option<OsString>) -> Option<OsString> {
    lookup(name).or_else(|| lookup(legacy_name(name)?))
}

pub fn var_os(name: &str) -> Option<OsString> {
    read(name, |key| std::env::var_os(key))
}

pub fn var(name: &str) -> Option<String> {
    var_os(name)?.into_string().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn current_names_take_priority_and_each_old_name_still_works() {
        for (prefix, suffixes) in [
            (
                "PWL",
                [
                    "BENCH_INPUTS",
                    "BENCH_OUT",
                    "BENCH_REPEATS",
                    "CAMERA_PROFILE_DIRS",
                    "FFMPEG",
                    "JPEG_XL_DNG",
                    "KEEP_CATALOG",
                    "LARGE_OFFLINE",
                    "PRIVATE_PHOTOS",
                    "RAW_CORPUS_CACHE",
                    "RAW_CORPUS_RELEASE",
                    "RAW_CORPUS_SOURCE",
                    "SAMPLE",
                    "SMART_BENCH_KEEP",
                    "XMP_FUZZ_SECONDS",
                    "XMP_FUZZ_SEED",
                ]
                .as_slice(),
            ),
            (
                "PHOTO_WORKFLOW",
                [
                    "CATALOG_LOCK",
                    "CATALOG_NATIVE_SHOTS",
                    "CONTROL",
                    "DEVELOP_SNAPSHOT",
                    "DEVELOP_TRACE",
                    "FILM_PACK",
                    "LIBRARY_BENCH",
                    "NO_OPEN",
                    "PREFERENCES",
                    "TRASH_DIR",
                    "UI_SNAPSHOT",
                ]
                .as_slice(),
            ),
        ] {
            for suffix in suffixes {
                let current = format!("LYSARKIV_{suffix}");
                let old = format!("{prefix}_{suffix}");
                assert_eq!(
                    read(&current, |key| (key == old).then(|| "old".into())),
                    Some("old".into()),
                    "{current} should read {old}",
                );
                assert_eq!(
                    read(&current, |key| {
                        if key == current {
                            Some("new".into())
                        } else if key == old {
                            Some("old".into())
                        } else {
                            None
                        }
                    }),
                    Some("new".into()),
                    "{current} should override {old}",
                );
            }
        }
    }
}
