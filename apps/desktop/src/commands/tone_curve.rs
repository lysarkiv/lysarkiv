//! The Tone Curve's commands (#248): the shown channel, a channel's
//! points, the parametric splits, resets and the target adjustment tool.
//! The parametric amounts are registry controls (`develop.set`).

use std::rc::Rc;

use develop_settings::{CurveChannel, parse_curve_points};
use image_domain::MAX_CURVE_POINTS;
use slint::ComponentHandle;

use super::develop::{editing, on_editor, when};
use super::{CommandSpec, ParamKind, ParamSpec, Registry};
use crate::{AppWindow, Editor, ToneCurveState};

fn channels(point_only: bool) -> ParamKind {
    ParamKind::Choice(
        CurveChannel::ALL
            .into_iter()
            .filter(|channel| !point_only || *channel != CurveChannel::Parametric)
            .map(|channel| channel.id().to_owned())
            .collect(),
    )
}

fn channel(id: Option<&str>) -> Result<CurveChannel, String> {
    let id = id.ok_or("channel is required")?;
    CurveChannel::from_id(id).ok_or_else(|| format!("unknown channel {id}"))
}

pub(super) fn register(registry: &Registry, app: &AppWindow, editor: &Rc<Editor>) {
    registry.register(
        CommandSpec::new(
            "develop.tone_curve.channel",
            "Show Tone Curve Channel",
            "Shows the parametric curve or a point curve (rgb, red, green or blue) in the \
             Tone Curve editor.",
        )
        .param(ParamSpec::required(
            "channel",
            channels(false),
            "The curve to show.",
        )),
        when(app, editing),
        on_editor(editor, |editor, params| {
            editor.select_curve_channel(channel(params.text("channel"))?);
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "develop.tone_curve.points",
            "Set Tone Curve Points",
            "Sets a point curve's points as one step: \"X:Y,X:Y,…\" in 0–255, at least \
             two and at most 16, or \"off\" for the straight line.",
        )
        .param(ParamSpec::required(
            "channel",
            channels(true),
            "The point curve: rgb (all three channels), red, green or blue.",
        ))
        .param(ParamSpec::required(
            "points",
            ParamKind::Text,
            "\"0:0,64:56,192:200,255:255\", or \"off\".",
        )),
        when(app, editing),
        on_editor(editor, |editor, params| {
            let channel = channel(params.text("channel"))?;
            if channel == CurveChannel::Parametric {
                return Err("the parametric curve has no points".into());
            }
            let text = params.text("points").unwrap_or_default();
            let points = parse_curve_points(text).ok_or_else(|| {
                format!("points must be 2–{MAX_CURVE_POINTS} X:Y pairs in 0–255, or off: {text}")
            })?;
            let mut curve = editor.edits.borrow().tone_curve().clone();
            curve
                .set_points(channel, &points)
                .map_err(|error| error.to_string())?;
            editor.set_tone_curve(curve, &format!("Tone Curve {}", channel.label()));
            Ok(())
        }),
    );
    let percent = || ParamKind::Number {
        min: image_domain::ParametricCurve::SPLIT_MIN.into(),
        max: image_domain::ParametricCurve::SPLIT_MAX.into(),
    };
    registry.register(
        CommandSpec::new(
            "develop.tone_curve.splits",
            "Set Tone Curve Splits",
            "Moves the parametric curve's splits (percent of the input), as one step; \
             they are kept in order and at least 5 apart.",
        )
        .param(ParamSpec::optional(
            "shadows",
            percent(),
            "Shadows | Darks (default 25).",
        ))
        .param(ParamSpec::optional(
            "midtones",
            percent(),
            "Darks | Lights (default 50).",
        ))
        .param(ParamSpec::optional(
            "highlights",
            percent(),
            "Lights | Highlights (default 75).",
        )),
        when(app, editing),
        on_editor(editor, |editor, params| {
            let mut curve = editor.edits.borrow().tone_curve().clone();
            let mut splits = curve.splits();
            for (split, name) in splits.iter_mut().zip(["shadows", "midtones", "highlights"]) {
                if let Some(value) = params.number(name) {
                    *split = value as f32;
                }
            }
            curve.set_splits(splits);
            editor.set_tone_curve(curve, "Tone Curve Splits");
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "develop.tone_curve.reset",
            "Reset Tone Curve",
            "Resets one curve (the parametric curve's amounts and splits, or a point \
             curve to the straight line), or without `channel` the whole Tone Curve, as \
             one step.",
        )
        .param(ParamSpec::optional(
            "channel",
            channels(false),
            "The curve to reset; all of them without it.",
        )),
        when(app, editing),
        on_editor(editor, |editor, params| {
            let mut curve = editor.edits.borrow().tone_curve().clone();
            let label = match params.text("channel") {
                None => {
                    curve = develop_settings::ToneCurveAdjustments::default();
                    "Reset Tone Curve".to_owned()
                }
                id => {
                    let channel = channel(id)?;
                    crate::tone_curve::reset_channel(&mut curve, channel);
                    format!("Reset Tone Curve {}", channel.label())
                }
            };
            editor.set_tone_curve(curve, &label);
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "develop.tone_curve.target",
            "Tone Curve Target Adjustment",
            "Arms (or disarms) the target adjustment tool: a vertical drag on the photo \
             moves the shown curve where the tone under the pointer falls. Without \
             `armed` it toggles.",
        )
        .param(ParamSpec::optional(
            "armed",
            ParamKind::Bool,
            "Whether the tool is armed.",
        )),
        when(app, editing),
        on_editor(editor, |editor, params| {
            let armed = params.bool("armed").unwrap_or_else(|| {
                !editor
                    .app
                    .upgrade()
                    .is_some_and(|app| app.global::<ToneCurveState>().get_targeting())
            });
            editor.set_curve_targeting(armed);
            Ok(())
        }),
    );
    registry.register(
        CommandSpec::new(
            "develop.tone_curve.target_cancel",
            "End Tone Curve Target Adjustment",
            "Disarms the target adjustment tool.",
        ),
        when(app, |app| app.global::<ToneCurveState>().get_targeting()),
        on_editor(editor, |editor, _| {
            editor.set_curve_targeting(false);
            Ok(())
        }),
    );
}
