//! Guided perspective's guides, kept with the edit (#136).
//!
//! The crop tool's guided mode (#129) solves Vertical, Horizontal and the
//! straighten angle from up to two vertical and two horizontal guides drawn
//! on the photo. The solved values are adjustments. The guides are not:
//! they describe what one photo shows, so they never render, are not part
//! of the render key, and never travel by copy, paste, sync or presets
//! ([`crate::SettingsTransfer`]). They are kept with the photo's edit (and
//! its undo history) so guided mode shows them again in a later session,
//! where they can be moved, deleted or added to.
//!
//! # Frame
//!
//! Guides are kept in the *as-shot* frame: the developed frame shown with
//! the photo's EXIF orientation only, before the user's quarter turns and
//! flip, any perspective or distortion correction, and the crop, normalised
//! to `0..=1` on both axes (origin top left). Turning or flipping the photo
//! therefore leaves them as they are, and `develop_pyramid::Framing` maps
//! them into the oriented frame the solver and the crop tool work in. A
//! guide's [`GuideAxis`] is its axis in the as-shot frame too: a vertical
//! guide on a photo turned a quarter is level on screen.
//!
//! [`GuideBase`] keeps the values the guides were first solved from (what
//! a set of guides does not solve, and what deleting every guide returns
//! to), in the same frame.
//!
//! # Edited or not
//!
//! Guides are part of the committed settings, so adding, moving or deleting
//! one is (with the crop tool's other changes) one "Crop" undo step, and
//! Reset All or the Crop & Rotate reset drops them. They do not make a photo
//! *look* edited: thumbnails, previews and exports depend only on the
//! adjustments, and guides that solve nothing leave the photo rendering
//! exactly as a never-edited one.

use image_domain::{Geometry, GuideAxis, MAX_GUIDES_PER_AXIS};
use serde::{Deserialize, Serialize};

/// One guide: a segment of the as-shot frame, in fractions of its width
/// and height, that should lie along `axis` (also as shot).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct PerspectiveGuide {
    pub axis: GuideAxis,
    pub start: (f64, f64),
    pub end: (f64, f64),
}

impl PerspectiveGuide {
    /// Finite ends clamped into the frame; `None` for a guide that is not
    /// finite or has no length.
    fn sanitized(self) -> Option<Self> {
        let point = |(x, y): (f64, f64)| {
            (x.is_finite() && y.is_finite()).then(|| (x.clamp(0.0, 1.0), y.clamp(0.0, 1.0)))
        };
        let (start, end) = (point(self.start)?, point(self.end)?);
        (start != end).then_some(Self {
            axis: self.axis,
            start,
            end,
        })
    }
}

/// Vertical, Horizontal and the straighten angle before the first guide,
/// as they are with no quarter turns or flip.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GuideBase {
    #[serde(skip_serializing_if = "is_zero")]
    pub vertical: f32,
    #[serde(skip_serializing_if = "is_zero")]
    pub horizontal: f32,
    #[serde(skip_serializing_if = "is_zero")]
    pub straighten_degrees: f32,
}

fn is_zero(value: &f32) -> bool {
    *value == 0.0
}

impl GuideBase {
    pub fn is_zero(&self) -> bool {
        *self == Self::default()
    }

    /// `geometry`'s Vertical, Horizontal and straighten angle, taken back
    /// through its flip and quarter turns to the as-shot frame.
    pub fn of(geometry: Geometry) -> Self {
        let mut upright = Geometry {
            perspective_vertical: geometry.perspective_vertical,
            perspective_horizontal: geometry.perspective_horizontal,
            straighten_degrees: geometry.straighten_degrees,
            quarter_turns: geometry.quarter_turns % 4,
            flip_horizontal: geometry.flip_horizontal,
            ..Geometry::default()
        };
        if upright.flip_horizontal {
            upright.flip();
        }
        while upright.quarter_turns != 0 {
            upright.rotate_counter_clockwise();
        }
        // `+ 0.0` keeps a turned zero from reading as −0.
        Self {
            vertical: upright.perspective_vertical + 0.0,
            horizontal: upright.perspective_horizontal + 0.0,
            straighten_degrees: upright.straighten_degrees + 0.0,
        }
    }

    /// `geometry` with these values, turned and flipped as it is.
    pub fn applied_to(self, geometry: Geometry) -> Geometry {
        let mut turned = Geometry {
            perspective_vertical: self.vertical,
            perspective_horizontal: self.horizontal,
            straighten_degrees: self.straighten_degrees,
            ..Geometry::default()
        };
        for _ in 0..geometry.quarter_turns % 4 {
            turned.rotate_clockwise();
        }
        if geometry.flip_horizontal {
            turned.flip();
        }
        Geometry {
            perspective_vertical: turned.perspective_vertical + 0.0,
            perspective_horizontal: turned.perspective_horizontal + 0.0,
            straighten_degrees: turned.straighten_degrees + 0.0,
            ..geometry
        }
    }

    fn sanitized(self) -> Self {
        let clamp = |value: f32, limit: f32| {
            if value.is_finite() {
                value.clamp(-limit, limit) + 0.0
            } else {
                0.0
            }
        };
        Self {
            vertical: clamp(self.vertical, Geometry::MAX_WARP),
            horizontal: clamp(self.horizontal, Geometry::MAX_WARP),
            straighten_degrees: clamp(self.straighten_degrees, Geometry::MAX_STRAIGHTEN),
        }
    }
}

/// A photo's guided-perspective guides and the values they were first
/// solved from. Empty (the default) for a photo without guides; then the
/// document does not mention them.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PerspectiveGuides {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    guides: Vec<PerspectiveGuide>,
    #[serde(skip_serializing_if = "GuideBase::is_zero")]
    base: GuideBase,
}

impl PerspectiveGuides {
    /// `guides` over `base`: ends clamped into the frame, guides without
    /// length dropped, at most [`MAX_GUIDES_PER_AXIS`] of each axis (the
    /// first ones), and no base without a guide.
    pub fn new(guides: impl IntoIterator<Item = PerspectiveGuide>, base: GuideBase) -> Self {
        let mut kept: Vec<PerspectiveGuide> = Vec::new();
        for guide in guides.into_iter().filter_map(PerspectiveGuide::sanitized) {
            if kept.iter().filter(|other| other.axis == guide.axis).count() < MAX_GUIDES_PER_AXIS {
                kept.push(guide);
            }
        }
        let base = if kept.is_empty() {
            GuideBase::default()
        } else {
            base.sanitized()
        };
        Self { guides: kept, base }
    }

    pub fn guides(&self) -> &[PerspectiveGuide] {
        &self.guides
    }

    pub const fn base(&self) -> GuideBase {
        self.base
    }

    pub fn is_empty(&self) -> bool {
        self.guides.is_empty()
    }

    pub(crate) fn sanitized(self) -> Self {
        Self::new(self.guides, self.base)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn guide(axis: GuideAxis, start: (f64, f64), end: (f64, f64)) -> PerspectiveGuide {
        PerspectiveGuide { axis, start, end }
    }

    #[test]
    fn guides_are_clamped_capped_and_need_a_length() {
        let base = GuideBase {
            vertical: 250.0,
            horizontal: -3.0,
            straighten_degrees: f32::NAN,
        };
        let guides = PerspectiveGuides::new(
            [
                guide(GuideAxis::Vertical, (-0.5, 0.9), (0.3, 1.2)),
                guide(GuideAxis::Vertical, (0.5, 0.5), (0.5, 0.5)),
                guide(GuideAxis::Vertical, (f64::NAN, 0.5), (0.5, 0.1)),
                guide(GuideAxis::Horizontal, (0.1, 0.3), (0.9, 0.32)),
                guide(GuideAxis::Vertical, (0.7, 0.9), (0.68, 0.1)),
                guide(GuideAxis::Vertical, (0.8, 0.9), (0.78, 0.1)),
            ],
            base,
        );
        assert_eq!(
            guides.guides(),
            [
                guide(GuideAxis::Vertical, (0.0, 0.9), (0.3, 1.0)),
                guide(GuideAxis::Horizontal, (0.1, 0.3), (0.9, 0.32)),
                guide(GuideAxis::Vertical, (0.7, 0.9), (0.68, 0.1)),
            ]
        );
        assert_eq!(
            guides.base(),
            GuideBase {
                vertical: 100.0,
                horizontal: -3.0,
                straighten_degrees: 0.0
            }
        );
        // No guides, no base.
        let none = PerspectiveGuides::new([], base);
        assert!(none.is_empty());
        assert_eq!(none, PerspectiveGuides::default());
    }

    #[test]
    fn the_base_survives_every_turn_and_flip() {
        let base = GuideBase {
            vertical: -35.0,
            horizontal: 12.5,
            straighten_degrees: 2.0,
        };
        for turns in 0..4 {
            for flip in [false, true] {
                let geometry = Geometry {
                    quarter_turns: turns,
                    flip_horizontal: flip,
                    distortion: 7.0,
                    ..Geometry::default()
                };
                let applied = base.applied_to(geometry);
                assert_eq!(applied.quarter_turns, turns);
                assert_eq!(applied.flip_horizontal, flip);
                assert_eq!(applied.distortion, 7.0, "the rest is kept");
                assert_eq!(GuideBase::of(applied), base, "{turns} turns, flip {flip}");
            }
        }
        // Turning a geometry turns its values the way the base does.
        let mut geometry = base.applied_to(Geometry::default());
        geometry.rotate_clockwise();
        geometry.flip();
        assert_eq!(GuideBase::of(geometry), base);
        assert_eq!(base.applied_to(geometry), geometry);
    }
}
