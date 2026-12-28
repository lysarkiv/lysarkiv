use crate::raw_corpus::{download_to, encode, sha256};
use serde_json::Value;
use std::collections::BTreeMap;
use std::error::Error;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

const SUMS: &str = include_str!("../../fixtures/raw/SHA256SUMS");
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

fn install(
    fixture: &Fixture<'_>,
    dest: &Path,
    download: impl FnOnce(&Path) -> Result<(), Box<dyn Error>>,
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

    let temp = tempfile::tempdir_in(dest)?;
    let part = temp.path().join("download");
    download(&part)?;
    verify(fixture, &part)
        .map_err(|error| format!("{}: download did not match: {error}", target.display()))?;
    fs::hard_link(&part, &target)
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
    for fixture in fixtures {
        install(&fixture, &dest, |part| {
            println!("Downloading {}", fixture.name);
            download_to("fetch-fixtures", &fixture.rawdb_url, part)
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

    #[test]
    fn install_rejects_bad_downloads_and_does_not_replace_existing_files() {
        let dest = tempfile::tempdir().unwrap();
        let fixture = Fixture {
            name: "fixture",
            hash: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
            size: 3,
            rawdb_url: String::new(),
        };
        for (bytes, message) in [(&b"ab"[..], "size"), (&b"xyz"[..], "SHA-256")] {
            let error =
                install(&fixture, dest.path(), |part| Ok(fs::write(part, bytes)?)).unwrap_err();
            assert!(error.to_string().contains(message), "{error}");
            assert_eq!(fs::read_dir(dest.path()).unwrap().count(), 0);
        }
        install(&fixture, dest.path(), |part| Ok(fs::write(part, b"abc")?)).unwrap();
        install(&fixture, dest.path(), |_| panic!("must not download again")).unwrap();
        let target = dest.path().join(fixture.name);
        fs::write(&target, b"xyz").unwrap();
        let error = install(&fixture, dest.path(), |_| panic!("must not replace")).unwrap_err();
        assert!(error.to_string().contains("left unchanged"), "{error}");
        assert_eq!(fs::read(target).unwrap(), b"xyz");
    }
}
