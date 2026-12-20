//! Compiles the UI, with the Phosphor icons it names (`Icons.<name>`, Icons
//! B, #264) generated into the `@icons` library (build/icons.rs).

use std::path::PathBuf;
use std::{env, fs};

#[path = "build/icons.rs"]
mod icons;

fn main() {
    let manifest = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("manifest dir"));
    let ui = manifest.join("ui");
    let phosphor = manifest.join("../../assets/icons/phosphor");
    println!("cargo:rerun-if-changed={}", ui.display());
    println!("cargo:rerun-if-changed={}", phosphor.display());
    println!("cargo:rerun-if-changed=build/icons.rs");
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("out dir")).join("icons");
    fs::create_dir_all(&out).expect("icon dir");
    let generated = out.join("icons.slint");
    icons::write_if_changed(
        &generated,
        &icons::global(&phosphor, &icons::names_used(&ui)),
    );

    let config = slint_build::CompilerConfiguration::new()
        .with_library_paths([("icons".to_string(), generated)].into());
    slint_build::compile_with_config("ui/app-window.slint", config)
        .expect("Slint UI compilation failed");

    // The generated module's size and its number of `if`/`for` bodies, for
    // the generated-UI size check (#338): rustc's memory for this crate
    // grows with them.
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("out dir"));
    let generated = fs::read_to_string(out.join("app-window.rs")).expect("generated UI");
    fs::write(
        out.join("generated-ui.rs"),
        format!(
            "GeneratedUi {{ bytes: {}, bodies: {} }}",
            generated.len(),
            generated.matches("struct InnerComponent_").count()
        ),
    )
    .expect("generated UI size");
}
