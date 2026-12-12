//! Measures how close imported develop settings come to Lightroom's look
//! (#319) on a real catalog: for each master image whose original is on
//! this disk and whose develop settings Lightroom records as adjusted, the
//! mean ΔE of this app's render against Lightroom's preview, unedited and
//! with the imported settings, at the reference size. Read-only towards the
//! catalog, its previews and the originals.
//!
//! `cargo run --release -p lightroom-import --example develop_delta_e --
//! <catalog.lrcat> [path prefix] [limit]`

use std::path::{Path, PathBuf};

use develop_settings::{Adjustments, DevelopSettings};
use lightroom_import::delta_e::delta_e;
use lightroom_import::previews::{Previews, extract, previews_beside};
use lightroom_import::{Catalog, DevelopReader, DevelopSummary, REFERENCE_LONG_EDGE, sentence};
use render_core::RenderControl;

fn main() {
    let mut args = std::env::args().skip(1);
    let catalog_path = PathBuf::from(
        args.next()
            .expect("usage: <catalog.lrcat> [prefix] [limit]"),
    );
    let prefix = args.next().unwrap_or_default();
    let limit: usize = args
        .next()
        .and_then(|n| n.parse().ok())
        .unwrap_or(usize::MAX);
    let catalog = Catalog::read(&catalog_path).expect("catalog");
    let reader = DevelopReader::open(&catalog_path).expect("develop settings");
    let previews = Previews::open(&previews_beside(&catalog_path)).expect("previews");
    let control = RenderControl::default();
    let (mut before_sum, mut after_sum, mut measured) = (0.0, 0.0, 0usize);
    println!("photo\tunedited ΔE\timported ΔE\tcarried\tnot carried");
    for image in &catalog.images {
        if measured >= limit || image.is_virtual_copy() {
            continue;
        }
        let root = &catalog.roots[image.root];
        let path = format!("{}{}", root.absolute_path, image.path_from_root);
        if !path.starts_with(&prefix) || !Path::new(&path).is_file() {
            continue;
        }
        if raw_loader::formats::raw_format(&image.extension.to_lowercase()).is_none() {
            continue;
        }
        let Ok(Some(develop)) = reader.get(image.id) else {
            continue;
        };
        if develop.adjusted != Some(true) {
            continue;
        }
        let exif = raw_loader::RawDecoder
            .inspect(
                &path,
                raw_loader::InspectOptions {
                    embedded_preview: false,
                },
            )
            .ok()
            .and_then(|inspection| u8::try_from(inspection.capture.orientation.exif_value()).ok());
        let Ok(conversion) = develop.convert(exif) else {
            continue;
        };
        let adjustments = conversion.preset.apply_to(&Adjustments::default());
        let summary = DevelopSummary::of(&conversion, &adjustments, develop.adjusted);
        let Ok(Some(entry)) = previews.entry(image.id) else {
            continue;
        };
        let Some(source) = previews.locate(&entry) else {
            continue;
        };
        let Ok(reference) = extract(
            &source,
            entry.exif_orientation(),
            entry.color_profile.as_deref(),
            REFERENCE_LONG_EDGE,
        ) else {
            continue;
        };
        let render = |adjustments: Adjustments| {
            let settings = DevelopSettings {
                adjustments,
                ..DevelopSettings::default()
            };
            delta_e(Path::new(&path), &settings, &reference.image, &control)
        };
        let (Ok(before), Ok(after)) = (render(Adjustments::default()), render(adjustments)) else {
            continue;
        };
        measured += 1;
        before_sum += before.mean;
        after_sum += after.mean;
        println!(
            "{}\t{:.2}{}\t{:.2}{}\t{}\t{}",
            image.path_from_root,
            before.mean,
            if before.aspect_differs { "*" } else { "" },
            after.mean,
            if after.aspect_differs { "*" } else { "" },
            sentence(&summary.carried()).unwrap_or_default(),
            summary.not_carried.join("; "),
        );
    }
    if measured > 0 {
        println!(
            "{measured} photos at {} px: mean ΔE unedited {:.2}, imported {:.2} (* aspect differs)",
            REFERENCE_LONG_EDGE,
            before_sum / measured as f64,
            after_sum / measured as f64
        );
    }
}
