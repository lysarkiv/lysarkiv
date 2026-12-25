// SPDX-License-Identifier: GPL-3.0-only
// film-model: a Rust port of spektrafilm by Andrea Volpato.
//! film-model is GPL-3.0-only and stands alone: no other workspace crate
//! may be among its dependencies, direct or indirect.

use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::process::Command;

#[test]
fn depends_on_no_other_workspace_crate() {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let out = Command::new(cargo)
        .args([
            "metadata",
            "--format-version",
            "1",
            "--locked",
            "--manifest-path",
        ])
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml"))
        .output()
        .expect("cargo metadata runs");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let meta: Value = serde_json::from_slice(&out.stdout).expect("metadata JSON");
    let members: HashSet<&str> = meta["workspace_members"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    let nodes: HashMap<&str, Vec<&str>> = meta["resolve"]["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| {
            let deps = n["deps"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|d| {
                    d["dep_kinds"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|k| k["kind"] != "dev")
                })
                .map(|d| d["pkg"].as_str().unwrap())
                .collect();
            (n["id"].as_str().unwrap(), deps)
        })
        .collect();
    let me = *members
        .iter()
        .find(|id| {
            meta["packages"]
                .as_array()
                .unwrap()
                .iter()
                .any(|p| p["id"] == **id && p["name"] == "film-model")
        })
        .expect("film-model is a workspace member");
    let mut seen = HashSet::new();
    let mut stack = vec![me];
    while let Some(id) = stack.pop() {
        for &dep in &nodes[id] {
            assert!(
                !members.contains(dep),
                "film-model depends on workspace crate {dep}"
            );
            if seen.insert(dep) {
                stack.push(dep);
            }
        }
    }
    assert!(!seen.is_empty());
}
