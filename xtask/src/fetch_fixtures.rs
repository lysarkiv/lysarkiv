use crate::raw_corpus::{download_to, encode, sha256};
use serde_json::Value;
use std::collections::BTreeMap;
use std::error::Error;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

const SUMS: &str = include_str!("../../fixtures/raw/SHA256SUMS");
const MIRROR: &str = "https://raw.githubusercontent.com/lysarkiv/sample-raws/main/rawdb";
const RAWDB_SETS: &[&str] = &[
    include_str!("../../fixtures/raw/apple-iphone-16-pro-max-rawdb-set.json"),
    include_str!("../../fixtures/raw/canon-eos-10d-rawdb-set.json"),
    include_str!("../../fixtures/raw/canon-eos-5d-rawdb-set.json"),
    include_str!("../../fixtures/raw/canon-eos-5d-mark-ii-rawdb-set.json"),
    include_str!("../../fixtures/raw/fujifilm-gfx-50r-rawdb-set.json"),
    include_str!("../../fixtures/raw/fujifilm-x-pro2-rawdb-set.json"),
    include_str!("../../fixtures/raw/nikon-z-50-rawdb-set.json"),
    include_str!("../../fixtures/raw/rawdb-set.json"),
];

struct Fixture<'a> {
    name: &'a str,
    hash: &'a str,
    size: u64,
    rawdb_url: String,
}

pub(crate) fn hashes() -> Result<BTreeMap<&'static str, &'static str>, Box<dyn Error>> {
    let mut hashes = BTreeMap::new();
    for line in SUMS.lines() {
        let (hash, name) = line.split_once("  ").ok_or("invalid SHA256SUMS entry")?;
        if hash.len() != 64
            || !hash.bytes().all(|byte| byte.is_ascii_hexdigit())
            || name.is_empty()
            || matches!(name, "." | "..")
            || !name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_'))
        {
            return Err(format!("invalid SHA256SUMS entry: {line}").into());
        }
        if hashes.insert(name, hash).is_some() {
            return Err(format!("duplicate SHA256SUMS entry: {name}").into());
        }
    }
    if hashes.is_empty() {
        return Err("SHA256SUMS is empty".into());
    }
    Ok(hashes)
}

fn fixtures() -> Result<Vec<Fixture<'static>>, Box<dyn Error>> {
    let sets = RAWDB_SETS
        .iter()
        .map(|record| serde_json::from_str::<Value>(record))
        .collect::<Result<Vec<_>, _>>()?;
    hashes()?
        .into_iter()
        .map(|(name, hash)| {
            let mut matched = None;
            for set in &sets {
                let categories = set["categories"]
                    .as_object()
                    .ok_or("missing categories in RawDB set")?;
                for category in categories.values() {
                    let files = category.as_array().ok_or("invalid RawDB category")?;
                    for file in files {
                        if file["sha256"].as_str() != Some(hash) {
                            continue;
                        }
                        if matched.is_some() {
                            return Err(format!("{name}: duplicate RawDB match for {hash}").into());
                        }
                        if file["license"].as_str() != Some("CC0 1.0") {
                            return Err(format!("{name}: RawDB record is not CC0 1.0").into());
                        }
                        let maker = set["maker"].as_str().ok_or("missing RawDB maker")?;
                        let model = set["model"].as_str().ok_or("missing RawDB model")?;
                        let path = file["path"].as_str().ok_or("missing RawDB file path")?;
                        let size = file["size"].as_u64().ok_or("missing RawDB file size")?;
                        matched = Some(Fixture {
                            name,
                            hash,
                            size,
                            rawdb_url: format!(
                                "https://rawdb.dnglab.org/api/download/{}/{}/{}",
                                encode(maker, false),
                                encode(model, false),
                                encode(path, true)
                            ),
                        });
                    }
                }
            }
            matched.ok_or_else(|| format!("{name}: no RawDB match for {hash}").into())
        })
        .collect()
}

fn verify(fixture: &Fixture<'_>, file: &Path) -> Result<(), Box<dyn Error>> {
    let size = fs::metadata(file)?.len();
    if size != fixture.size {
        return Err(format!("size {size} bytes, expected {}", fixture.size).into());
    }
    let hash = sha256(file)?;
    if hash != fixture.hash {
        return Err(format!("SHA-256 {hash}, expected {}", fixture.hash).into());
    }
    Ok(())
}

/// Puts a verified download at `target` without ever replacing a file.
/// A hard link is instant; across volumes the bytes are copied through a
/// `.tmp*` file beside `target` (ignored by Git) and moved into place.
fn place(part: &Path, target: &Path) -> Result<(), Box<dyn Error>> {
    if fs::hard_link(part, target).is_ok() {
        return Ok(());
    }
    let dir = target.parent().ok_or("target has no folder")?;
    let mut copy = tempfile::Builder::new().prefix(".tmp").tempfile_in(dir)?;
    std::io::copy(&mut fs::File::open(part)?, copy.as_file_mut())?;
    copy.as_file().sync_all()?;
    copy.persist_noclobber(target)
        .map_err(|error| error.error)?;
    Ok(())
}

fn install(
    fixture: &Fixture<'_>,
    dest: &Path,
    scratch: &Path,
    mut download: impl FnMut(&str, &Path) -> Result<(), Box<dyn Error>>,
) -> Result<(), Box<dyn Error>> {
    let target = dest.join(fixture.name);
    match fs::symlink_metadata(&target) {
        Ok(metadata) => {
            if !metadata.is_file() {
                return Err(format!("{} is not a regular file", target.display()).into());
            }
            verify(fixture, &target)
                .map_err(|error| format!("{}: {error}; left unchanged", target.display()))?;
            println!("Already verified: {}", target.display());
            return Ok(());
        }
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => return Err(format!("{}: {error}", target.display()).into()),
    }

    // Downloads stay outside `dest`, so an interrupted fetch leaves nothing
    // in fixtures/raw that `git add` could pick up.
    fs::create_dir_all(scratch)
        .map_err(|error| format!("could not create {}: {error}", scratch.display()))?;
    let temp = tempfile::tempdir_in(scratch)?;
    let mut fetch = |source: &str, url: &str| -> Result<PathBuf, Box<dyn Error>> {
        let part = temp.path().join(source);
        println!("Downloading {} from {source}", fixture.name);
        download(url, &part)?;
        verify(fixture, &part)
            .map_err(|error| format!("{source} download did not match: {error}"))?;
        Ok(part)
    };
    let part =
        fetch("sample-raws", &format!("{MIRROR}/{}", fixture.name)).or_else(|mirror_error| {
            eprintln!(
                "{}: sample-raws failed ({mirror_error}); trying RawDB",
                fixture.name
            );
            fetch("RawDB", &fixture.rawdb_url).map_err(|rawdb_error| {
                format!(
                    "{}: both sources failed: sample-raws: {mirror_error}; RawDB: {rawdb_error}",
                    fixture.name
                )
            })
        })?;
    place(&part, &target)
        .map_err(|error| format!("could not install {}: {error}", target.display()))?;
    println!("Installed: {}", target.display());
    Ok(())
}

pub(crate) fn run(mut args: impl Iterator<Item = String>) -> Result<(), Box<dyn Error>> {
    let dest = match args.next().as_deref() {
        None => Path::new(env!("CARGO_MANIFEST_DIR")).join("../fixtures/raw"),
        Some("--dest") => PathBuf::from(args.next().ok_or("--dest needs a directory")?),
        Some(arg) => return Err(format!("unknown fetch-fixtures argument: {arg}").into()),
    };
    if let Some(arg) = args.next() {
        return Err(format!("unexpected fetch-fixtures argument: {arg}").into());
    }
    let fixtures = fixtures()?;
    fs::create_dir_all(&dest)
        .map_err(|error| format!("could not create {}: {error}", dest.display()))?;
    let scratch = Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/fetch-fixtures");
    for fixture in fixtures {
        install(&fixture, &dest, &scratch, |url, part| {
            download_to("fetch-fixtures", url, part)
        })?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_resolves_to_the_committed_rawdb_records() {
        let fixtures = fixtures().unwrap();
        for fixture in fixtures {
            assert!(fixture.size > 0);
            assert!(fixture.rawdb_url.starts_with("https://rawdb.dnglab.org/"));
            assert!(!fixture.rawdb_url.contains(' '));
        }
    }

    fn example_fixture() -> Fixture<'static> {
        Fixture {
            name: "fixture",
            hash: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
            size: 3,
            rawdb_url: "https://rawdb.example/fixture".into(),
        }
    }

    #[test]
    fn install_prefers_the_mirror_and_does_not_replace_existing_files() {
        let dest = tempfile::tempdir().unwrap();
        let scratch = tempfile::tempdir().unwrap();
        let fixture = example_fixture();
        install(&fixture, dest.path(), scratch.path(), |url, part| {
            assert_eq!(
                url,
                "https://raw.githubusercontent.com/lysarkiv/sample-raws/main/rawdb/fixture"
            );
            Ok(fs::write(part, b"abc")?)
        })
        .unwrap();
        install(&fixture, dest.path(), scratch.path(), |_, _| {
            panic!("must not download again")
        })
        .unwrap();
        let target = dest.path().join(fixture.name);
        fs::write(&target, b"xyz").unwrap();
        let error = install(&fixture, dest.path(), scratch.path(), |_, _| {
            panic!("must not replace")
        })
        .unwrap_err();
        assert!(error.to_string().contains("left unchanged"), "{error}");
        assert_eq!(fs::read(target).unwrap(), b"xyz");
    }

    #[test]
    fn install_falls_back_on_mirror_error_or_invalid_content() {
        let fixture = example_fixture();
        for (bytes, available) in [
            (&b"partial"[..], false),
            (&b"ab"[..], true),
            (&b"xyz"[..], true),
        ] {
            let dest = tempfile::tempdir().unwrap();
            let scratch = tempfile::tempdir().unwrap();
            let mut urls = Vec::new();
            install(&fixture, dest.path(), scratch.path(), |url, part| {
                urls.push(url.to_owned());
                assert!(!part.exists());
                assert!(part.starts_with(scratch.path()), "{}", part.display());
                assert_eq!(fs::read_dir(dest.path()).unwrap().count(), 0);
                if url == fixture.rawdb_url {
                    return Ok(fs::write(part, b"abc")?);
                }
                fs::write(part, bytes)?;
                if !available {
                    return Err("HTTP 404".into());
                }
                Ok(())
            })
            .unwrap();
            assert_eq!(
                urls,
                [format!("{MIRROR}/fixture"), fixture.rawdb_url.clone()]
            );
            assert_eq!(fs::read(dest.path().join(fixture.name)).unwrap(), b"abc");
            assert_eq!(fs::read_dir(dest.path()).unwrap().count(), 1);
        }
    }

    #[test]
    fn install_rejects_bad_fallback_downloads_without_leaving_files() {
        let dest = tempfile::tempdir().unwrap();
        let scratch = tempfile::tempdir().unwrap();
        let fixture = example_fixture();
        for (bytes, message) in [(&b"ab"[..], "size"), (&b"xyz"[..], "SHA-256")] {
            let error = install(&fixture, dest.path(), scratch.path(), |url, part| {
                if url == fixture.rawdb_url {
                    Ok(fs::write(part, bytes)?)
                } else {
                    Err("HTTP 404".into())
                }
            })
            .unwrap_err()
            .to_string();
            assert!(error.contains("HTTP 404"), "{error}");
            assert!(
                error.contains(&format!("RawDB download did not match: {message}")),
                "{error}"
            );
            assert_eq!(fs::read_dir(dest.path()).unwrap().count(), 0);
        }
    }

    #[test]
    fn place_copies_without_replacing_and_leftovers_are_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let part = dir.path().join("part");
        fs::write(&part, b"abc").unwrap();
        let dest = tempfile::tempdir().unwrap();
        let target = dest.path().join("fixture");
        // Exercise the cross-volume copy path directly.
        fs::write(&target, b"xyz").unwrap();
        assert!(place(&part, &target).is_err());
        assert_eq!(fs::read(&target).unwrap(), b"xyz");
        assert_eq!(fs::read_dir(dest.path()).unwrap().count(), 1);

        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        for path in ["fixtures/raw/.tmpAbC123", "fixtures/raw/.tmpAbC123/RawDB"] {
            let status = std::process::Command::new("git")
                .arg("-C")
                .arg(&root)
                .args(["check-ignore", "-q", "--no-index", path])
                .status()
                .unwrap();
            assert!(status.success(), "{path} is not ignored");
        }
    }
}
