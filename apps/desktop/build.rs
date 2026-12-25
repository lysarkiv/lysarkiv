use std::collections::BTreeSet;
use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    let root = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("desktop manifest dir"))
        .join("../..");
    for file in ["Cargo.toml", "Cargo.lock"] {
        println!("cargo:rerun-if-changed={}", root.join(file).display());
    }
    for group in ["apps", "crates"] {
        for member in fs::read_dir(root.join(group)).expect("workspace members") {
            let manifest = member.expect("workspace member").path().join("Cargo.toml");
            if manifest.is_file() {
                println!("cargo:rerun-if-changed={}", manifest.display());
            }
        }
    }

    // Cargo resolves the target's runtime edges and reads the license fields
    // from the locked crate manifests. No build/dev dependencies or proc macros.
    // This query doesn't use the build's target directory or compile anything.
    let features: Vec<_> = env::vars_os()
        .filter_map(|(key, _)| {
            key.to_str()?
                .strip_prefix("CARGO_FEATURE_")
                .map(|name| name.to_ascii_lowercase().replace('_', "-"))
        })
        .collect();
    let output = Command::new(env::var_os("CARGO").expect("Cargo path"))
        .current_dir(&root)
        .args([
            "tree",
            "--locked",
            "--offline",
            "--color",
            "never",
            "--package",
            "photo-workflow-desktop",
            "--edges",
            "normal,no-proc-macro",
            "--prefix",
            "none",
            "--format",
            "{p}\t{l}",
            "--no-default-features",
            "--features",
            &features.join(","),
            "--target",
            &env::var("TARGET").expect("Cargo target"),
        ])
        .output()
        .expect("run cargo tree for About notices");
    assert!(
        output.status.success(),
        "cargo tree for About notices failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let tree = String::from_utf8(output.stdout).expect("cargo tree UTF-8 output");
    let notices: BTreeSet<_> = tree
        .lines()
        .map(|line| line.strip_suffix(" (*)").unwrap_or(line))
        .map(|line| line.split_once('\t').expect("package and license"))
        // Cargo prints the local path after the version for workspace crates.
        .filter(|(package, _)| !package.contains(" ("))
        .map(|(package, license)| {
            let license = if license.contains("LicenseRef-Slint-Royalty-free-") {
                "GPL-3.0-only"
            } else {
                assert!(!license.is_empty(), "no license declared for {package}");
                license
            };
            format!("{package}  |  {license}")
        })
        .collect();
    assert!(!notices.is_empty(), "no desktop dependency notices");
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo output directory"));
    fs::write(
        out.join("desktop-notices.txt"),
        notices.into_iter().collect::<Vec<_>>().join("\n"),
    )
    .expect("write desktop dependency notices");
}
