//! Prints a RAW file's embedded lens profiles and writes its embedded
//! preview as a binary PPM (stored orientation), for checking the
//! distortion model against the camera's own corrected JPEG (#92, #274).
//!
//! `cargo run --release -p raw-loader --example lens_probe -- FILE [OUT.ppm]`

use std::io::Write;

use raw_loader::{DistortionCorrection, InspectOptions, MosaicSource, RawDecoder};

fn main() {
    let mut args = std::env::args().skip(1);
    let path = args.next().expect("usage: lens_probe FILE [OUT.ppm]");
    let decoder = RawDecoder;
    let camera = decoder.decode(&path).expect("decode");
    let source = MosaicSource::new(camera).expect("mosaic");
    let frame = source.developed_dimensions();
    let metadata = source.metadata();
    println!(
        "{} {} mosaic {}x{} developed {}x{} orientation {:?} aspect {:?}",
        metadata.make,
        metadata.model,
        metadata.dimensions.width(),
        metadata.dimensions.height(),
        frame.width(),
        frame.height(),
        metadata.orientation,
        metadata.in_camera_aspect
    );
    for (name, profile) in [
        ("vignetting", &metadata.embedded_lens.vignetting),
        ("distortion", &metadata.embedded_lens.distortion),
    ] {
        match profile {
            Some(profile) => {
                println!("{name}: reference {:.3}", profile.reference_radius());
                for (r, v) in profile.radii().iter().zip(profile.values()) {
                    println!("  {r:.6} {v:.6}");
                }
            }
            None => println!("{name}: none"),
        }
    }
    match &metadata.embedded_lens.distortion_polynomial {
        Some(polynomial) => println!(
            "distortion polynomial: reference {:.3}, terms {:?}, scale {:.6}",
            polynomial.reference_radius(),
            polynomial.terms(),
            polynomial.scale()
        ),
        None => println!("distortion polynomial: none"),
    }
    match DistortionCorrection::Embedded.model(&metadata.embedded_lens, frame) {
        Some(lens) => println!(
            "process 7 model: k {:?}, scale {:.6}, corner {:+.3} %",
            lens.radial(),
            lens.scale(),
            lens.displacement(1.0) * 100.0
        ),
        None => println!("process 7 model: none"),
    }
    if let Some(out) = args.next() {
        let inspection = decoder
            .inspect(
                &path,
                InspectOptions {
                    embedded_preview: true,
                },
            )
            .expect("inspect");
        let preview = inspection.preview.expect("preview");
        let size = preview.dimensions();
        let mut file = std::fs::File::create(&out).expect("create");
        write!(file, "P6\n{} {}\n255\n", size.width(), size.height()).expect("write");
        file.write_all(preview.rgb8()).expect("write");
        println!("preview {}x{} -> {out}", size.width(), size.height());
    }
}
