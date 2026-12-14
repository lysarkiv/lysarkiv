//! Read-only RAF survey and camera-JPEG/render brightness measurement (#342).
//! Prints numbers only; no images are written.
//! `cargo run --release -p render-core --example exposure_bias_probe -- FILE...`

use develop_settings::{DevelopSettings, ProcessVersion};
use raw_loader::{InspectOptions, MosaicSource, RawDecoder};
use render_core::{RenderControl, RenderRequest, SourceScale, render_source};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!(
        "file\tbody\tISO\tDR\tbias EV\tV18 gain EV\tJPEG median Y\tV17 median Y\tV18 median Y\tV17/JPEG EV\tV18/JPEG EV"
    );
    for path in std::env::args().skip(1) {
        let inspection = RawDecoder.inspect(
            &path,
            InspectOptions {
                embedded_preview: true,
            },
        )?;
        let preview = inspection.preview.as_ref().ok_or("no camera JPEG")?;
        let jpeg = median_luma(
            preview.rgb8(),
            preview.dimensions().width() as usize,
            preview.dimensions().height() as usize,
        );
        let camera = RawDecoder.decode(&path)?;
        let metadata = camera.metadata().clone();
        let mut medians = Vec::new();
        let mut baseline = 0.0;
        for process in [ProcessVersion::V17, ProcessVersion::V18] {
            let source = MosaicSource::for_process(camera.clone(), process)?;
            baseline = source.baseline_exposure().map_or(0.0, |b| b.ev());
            let settings = DevelopSettings {
                process_version: process,
                ..DevelopSettings::default()
            };
            let request = RenderRequest {
                long_edge: Some(1536),
                ..RenderRequest::for_settings(&settings)?
            };
            let control = RenderControl {
                workers: std::num::NonZeroUsize::new(6),
                ..RenderControl::default()
            };
            let rendered = render_source(&source, &request, SourceScale::Binned, &control)?;
            medians.push(median_luma(
                &rendered.rgb,
                rendered.dimensions.width() as usize,
                rendered.dimensions.height() as usize,
            ));
        }
        println!(
            "{}\t{}\t{}\t{}\t{:.2}\t{baseline:+.2}\t{jpeg:.4}\t{:.4}\t{:.4}\t{:+.3}\t{:+.3}",
            std::path::Path::new(&path)
                .file_name()
                .ok_or("file name")?
                .to_string_lossy(),
            metadata.model,
            metadata.iso.unwrap_or(0),
            metadata
                .dynamic_range
                .and_then(|dr| dr.percent())
                .unwrap_or(0),
            metadata.raw_exposure_bias.unwrap_or(f32::NAN),
            medians[0],
            medians[1],
            (medians[0] / jpeg).log2(),
            (medians[1] / jpeg).log2()
        );
    }
    Ok(())
}

/// Central half in both axes of the framed output: avoids edges and crops.
fn median_luma(rgb: &[u8], width: usize, height: usize) -> f32 {
    let mut values: Vec<f32> = rgb
        .chunks_exact(3)
        .enumerate()
        .filter(|(i, _)| {
            let (x, y) = (i % width, i / width);
            x >= width / 4 && x < width * 3 / 4 && y >= height / 4 && y < height * 3 / 4
        })
        .map(|(_, p)| {
            (0.2126 * f32::from(p[0]) + 0.7152 * f32::from(p[1]) + 0.0722 * f32::from(p[2])) / 255.0
        })
        .collect();
    values.sort_unstable_by(f32::total_cmp);
    values[values.len() / 2]
}
