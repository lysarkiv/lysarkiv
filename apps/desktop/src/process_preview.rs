//! A read-only, fit-size A/B render of the same edits under two processes.

use std::{num::NonZeroUsize, path::Path, sync::atomic::AtomicBool};

use develop_settings::{DevelopSettings, ProcessVersion};
use image_domain::EditParameters;
use raw_loader::{CfaLayout, DynamicRangeCompensation, MosaicSource};
use render_core::{
    RenderControl, RenderError, RenderRequest, Rendered, SourceScale, develop_source,
    profile_stage, render_source,
};
use slint::{Image, SharedPixelBuffer};

pub(crate) struct Preview {
    before: Rendered,
    after: Rendered,
    pub note: String,
}

impl Preview {
    pub fn images(&self) -> (Image, Image) {
        fn image(render: &Rendered) -> Image {
            Image::from_rgb8(SharedPixelBuffer::clone_from_slice(
                &render.rgb,
                render.dimensions.width(),
                render.dimensions.height(),
            ))
        }
        (image(&self.before), image(&self.after))
    }
}

pub(crate) fn render(
    path: &Path,
    settings: &DevelopSettings,
    cancel: &AtomicBool,
) -> Result<Preview, RenderError> {
    let control = RenderControl {
        workers: NonZeroUsize::new(1),
        cancel: Some(cancel),
        worker_start: Some(crate::export::lower_priority),
        progress: None,
    };
    let mut request = RenderRequest {
        long_edge: Some(768),
        ..RenderRequest::for_settings(settings)?
    };
    let old = request.edits.process;
    let source = develop_source(path, request.edits, &control)?;
    let before = render_source(&source, &request, SourceScale::Binned, &control)?;
    let before_facts = Facts::new(&source, &request.edits);
    drop(source);

    request.edits.process = ProcessVersion::LATEST;
    let source = develop_source(path, request.edits, &control)?;
    let after = render_source(&source, &request, SourceScale::Binned, &control)?;
    let identical = before.dimensions == after.dimensions && before.rgb == after.rgb;
    let note = changes(old, &before_facts, &source, &request.edits, identical);
    Ok(Preview {
        before,
        after,
        note,
    })
}

struct Facts {
    baseline: Option<raw_loader::BaselineExposure>,
    distortion: bool,
    chromatic: bool,
    vignetting: bool,
    gain_map: bool,
    profile: Option<image_domain::ProfileStage>,
    iso: Option<u32>,
}

impl Facts {
    fn new(source: &MosaicSource, edits: &EditParameters) -> Self {
        Self {
            baseline: source.baseline_exposure(),
            distortion: edits.geometry.profile_corrections && source.lens_distortion().is_some(),
            chromatic: source.corrects_chromatic_aberration(),
            vignetting: source.corrects_vignetting(),
            gain_map: source.applies_gain_table_map(),
            profile: profile_stage(source, edits),
            iso: source.options().maker_note_iso.iso(source.metadata()),
        }
    }
}

fn changes(
    old: ProcessVersion,
    before: &Facts,
    source: &MosaicSource,
    edits: &EditParameters,
    identical: bool,
) -> String {
    let after = Facts::new(source, edits);
    let mut notes = Vec::new();
    if identical {
        notes.push("No visible change at preview size.".to_owned());
    } else {
        let ev = |baseline: Option<raw_loader::BaselineExposure>| baseline.map_or(0.0, |b| b.ev());
        let dr = DynamicRangeCompensation::AsShot.baseline_for(source.metadata());
        let bias = DynamicRangeCompensation::RawExposureBias.baseline_for(source.metadata());
        let bias_delta = ev(bias) - ev(dr);
        if bias != dr {
            notes.push(if bias_delta.abs() >= 0.005 {
                format!(
                    "Exposure bias correction (process 18): {bias_delta:+.2} EV for this photo."
                )
            } else {
                "Exposure bias correction (process 18) changes highlight roll-off.".into()
            });
        }
        if old < ProcessVersion::V8 && before.baseline != dr {
            notes.push(format!(
                "As-shot dynamic range: {:+.2} EV with highlight roll-off.",
                ev(dr) - ev(before.baseline)
            ));
        }

        let cfa = source.layout();
        let mut image = Vec::new();
        if old < ProcessVersion::V13 && matches!(cfa, CfaLayout::Bayer | CfaLayout::XTrans) {
            image.push("newer highlight reconstruction");
        }
        if old < ProcessVersion::V3 && cfa == CfaLayout::XTrans {
            image.push("finer X-Trans colour detail");
        }
        if old < ProcessVersion::V4 && !after.profile.is_some_and(|p| p.has_tone_curve()) {
            image.push("a base tone curve");
        }
        if old < ProcessVersion::V15 && source.camera().jpeg_xl_decoding_changes_samples() {
            image.push("scene-linear ProRAW decoding");
        }
        if before.gain_map != after.gain_map {
            image.push("the camera's local tone mapping");
        }
        if before.profile.is_none() && after.profile.is_some() && edits.profile.is_none() {
            image.push("the embedded camera profile");
        }
        if !image.is_empty() {
            notes.push(format!("Image rendering: {}.", image.join(", ")));
        }

        let mut lens = Vec::new();
        if before.vignetting != after.vignetting {
            lens.push("embedded corner shading correction");
        }
        if before.distortion != after.distortion {
            lens.push("embedded distortion correction");
        }
        if before.chromatic != after.chromatic {
            lens.push("embedded colour-fringe correction");
        }
        if old < ProcessVersion::V10 && edits.lens_vignetting.amount != 0.0 {
            lens.push("saved vignetting removal");
        }
        if !lens.is_empty() {
            notes.push(format!("Lens: {}.", lens.join(", ")));
        }

        let mut detail = Vec::new();
        if old < ProcessVersion::V6 {
            detail.push("spatial sharpening and colour noise reduction");
        }
        if old < ProcessVersion::V9
            && (edits.presence.texture != 0.0 || edits.presence.clarity != 0.0)
        {
            detail.push("updated Texture and Clarity rendering");
        }
        if old < ProcessVersion::V11
            && after.iso.is_some_and(|iso| iso > 100)
            && edits.sharpening.amount > 0.0
        {
            detail.push("noise-aware sharpening at this ISO");
        }
        if before.iso != after.iso && after.iso.is_some_and(|iso| iso > 100) {
            detail.push("noise reduction uses the camera's recorded ISO");
        }
        if old < ProcessVersion::V17 && edits.noise != image_domain::NoiseReductionControls::DEFAULT
        {
            detail.push("saved Noise Reduction settings apply");
        }
        if !detail.is_empty() {
            notes.push(format!("Detail: {}.", detail.join(", ")));
        }
        if notes.is_empty() {
            notes.push("The updated process changes the render shown above.".into());
        }
    }
    let mut controls = Vec::new();
    if old < ProcessVersion::V6 {
        controls.push("Sharpening, Presence and Defringe");
    }
    if old < ProcessVersion::V9 {
        controls.push("Texture and Clarity detail");
    }
    if old < ProcessVersion::V10 {
        controls.push("Vignetting Removal");
    }
    if old < ProcessVersion::V17 {
        controls.push("Noise Reduction");
    }
    if !controls.is_empty() {
        notes.push(format!("Controls now available: {}.", controls.join(", ")));
    }
    notes.join("\n")
}
