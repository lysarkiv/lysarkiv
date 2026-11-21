//! Prints the metadata `raw-loader` reads (#191) as one JSON line per file,
//! for cross-checking against other readers. Files are only read.
//!
//! `cargo run --release -p raw-loader --example metadata_dump -- FILE...`

use std::path::Path;

use raw_loader::{InspectOptions, RawDecoder, read_jpeg_metadata, read_xmp_sidecar};

fn main() {
    for argument in std::env::args().skip(1) {
        let path = Path::new(&argument);
        let is_jpeg = path.extension().is_some_and(|extension| {
            extension.eq_ignore_ascii_case("jpg") || extension.eq_ignore_ascii_case("jpeg")
        });
        let details = if is_jpeg {
            std::fs::read(path)
                .map(|bytes| read_jpeg_metadata(&bytes))
                .map_err(|e| e.to_string())
        } else {
            RawDecoder
                .inspect(path, InspectOptions::default())
                .map(|inspection| *inspection.capture.details)
                .map_err(|e| e.to_string())
        };
        let line = match details {
            Ok(mut details) => {
                details.sidecar = read_xmp_sidecar(path);
                serde_json::json!({ "file": argument, "details": details })
            }
            Err(error) => serde_json::json!({ "file": argument, "error": error }),
        };
        println!("{line}");
    }
}
