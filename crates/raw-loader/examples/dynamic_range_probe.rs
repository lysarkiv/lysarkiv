//! Prints the dynamic range setting RAW files record and the baseline
//! exposure process 8 applies for it (#174), without decoding the sensor
//! data.
//!
//! `cargo run --release -p raw-loader --example dynamic_range_probe -- FILE...`

use raw_loader::{DynamicRangeCompensation, InspectOptions, RawDecoder};

fn main() {
    for path in std::env::args().skip(1) {
        let inspection = match RawDecoder.inspect(&path, InspectOptions::default()) {
            Ok(inspection) => inspection,
            Err(error) => {
                println!("{path}\terror: {error}");
                continue;
            }
        };
        let capture = inspection.capture;
        let dynamic_range = capture.dynamic_range;
        let baseline = DynamicRangeCompensation::AsShot.baseline(dynamic_range.as_ref());
        println!(
            "{path}\t{}\t{:?}\t{}\t{}",
            capture.model,
            dynamic_range.map(|dr| dr.mode),
            dynamic_range
                .and_then(|dr| dr.percent())
                .map_or_else(|| "-".to_owned(), |percent| format!("{percent} %")),
            baseline.map_or(0.0, |baseline| baseline.ev()),
        );
    }
}
