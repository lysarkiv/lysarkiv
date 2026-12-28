macro_rules! require_raw_fixtures {
    (@available_three) => {
        require_raw_fixtures!(@available [
            "fujifilm-gfx-50r-iso100-compressed.raf",
            "fujifilm-x-pro2-iso500-compressed.raf",
            "pentax-k10d-iso100.pef",
        ])
    };
    (@three) => {
        if !require_raw_fixtures!(@available_three) {
            return;
        }
    };
    (@all) => {
        require_raw_fixtures!(
            include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/raw/SHA256SUMS"))
                .lines()
                .map(|line| line.split_once("  ").expect("SHA256SUMS entry").1)
        )
    };
    ($names:expr) => {
        if !require_raw_fixtures!(@available $names) {
            return;
        }
    };
    (@in_dir $root:expr, $names:expr) => {
        if !require_raw_fixtures!(@available_in_dir $root, $names) {
            return;
        }
    };
    (@available $names:expr) => {{
        require_raw_fixtures!(@available_in_dir
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/raw"),
            $names
        )
    }};
    (@available_in_dir $root:expr, $names:expr) => {{
        let root = $root;
        let mut present = true;
        for name in $names {
            let path = root.join(name);
            match std::fs::metadata(&path) {
                Ok(metadata) if metadata.is_file() => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    eprintln!("Skipping missing RAW fixture {}: run `cargo xtask fetch-fixtures`.", path.display());
                    present = false;
                    break;
                }
                Ok(_) => panic!("RAW fixture is not a file: {}", path.display()),
                Err(error) => panic!("Could not check RAW fixture {}: {error}", path.display()),
            }
        }
        present
    }};
}
