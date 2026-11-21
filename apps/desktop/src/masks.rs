//! Masked local adjustments (#198) on the desktop: what `ui.inspect`
//! reports of the open photo's masks. The Masks tool follows in step 2.

use develop_settings::{MASK_EDITS, Mask, MaskShape};

/// Each mask, in application order: its name, shape in the as-shot frame
/// (fractions of its width and height, radii fractions of its long side),
/// amount, inversion, visibility and edits, and whether it renders.
pub(crate) fn inspect_masks(masks: &[Mask]) -> Vec<serde_json::Value> {
    masks
        .iter()
        .map(|mask| {
            let mut json = serde_json::json!({
                "name": mask.name,
                "kind": mask.shape.kind(),
                "visible": mask.visible,
                "amount": mask.amount,
                "invert": mask.invert,
                "renders": mask.renders(),
            });
            match mask.shape {
                MaskShape::Linear { start, end } => {
                    json["start"] = serde_json::json!({ "x": start.x, "y": start.y });
                    json["end"] = serde_json::json!({ "x": end.x, "y": end.y });
                }
                MaskShape::Radial {
                    centre,
                    radius,
                    angle,
                    feather,
                    roundness,
                } => {
                    json["centre"] = serde_json::json!({ "x": centre.x, "y": centre.y });
                    json["radius"] = serde_json::json!({ "x": radius.x, "y": radius.y });
                    json["angle"] = angle.into();
                    json["feather"] = feather.into();
                    json["roundness"] = roundness.into();
                }
            }
            json["edits"] = MASK_EDITS
                .iter()
                .map(|control| {
                    (
                        control.id.as_str().trim_start_matches("mask.").to_owned(),
                        serde_json::Value::from(control.get(mask)),
                    )
                })
                .collect::<serde_json::Map<_, _>>()
                .into();
            json
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use develop_settings::{MaskEdits, MaskPoint};

    use super::*;

    #[test]
    fn masks_are_inspected_with_every_value() {
        let masks = [
            Mask {
                edits: MaskEdits {
                    exposure: -0.5,
                    ..MaskEdits::default()
                },
                ..Mask::new(
                    "Sky",
                    MaskShape::Linear {
                        start: MaskPoint::new(0.5, 0.0),
                        end: MaskPoint::new(0.5, 0.5),
                    },
                )
            },
            Mask::new("Radial 1", MaskShape::RADIAL),
        ];
        let json = serde_json::Value::from(inspect_masks(&masks));
        assert_eq!(
            json,
            serde_json::json!([
                {
                    "name": "Sky", "kind": "linear", "visible": true, "amount": 100.0,
                    "invert": false, "renders": true,
                    "start": { "x": 0.5, "y": 0.0 }, "end": { "x": 0.5, "y": 0.5 },
                    "edits": { "exposure": -0.5, "contrast": 0.0, "highlights": 0.0,
                               "shadows": 0.0, "saturation": 0.0 },
                },
                {
                    "name": "Radial 1", "kind": "radial", "visible": true, "amount": 100.0,
                    "invert": false, "renders": false,
                    "centre": { "x": 0.5, "y": 0.5 }, "radius": { "x": 0.125, "y": 0.125 },
                    "angle": 0.0, "feather": 50.0, "roundness": 100.0,
                    "edits": { "exposure": 0.0, "contrast": 0.0, "highlights": 0.0,
                               "shadows": 0.0, "saturation": 0.0 },
                },
            ])
        );
    }
}
