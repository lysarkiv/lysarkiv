//! Framing camera previews like the developed photo (#87): the Library's
//! thumbnails and Develop's stand-ins are drawn from the RAW's embedded
//! preview, so they apply the photo's geometry themselves.
//!
//! The embedded preview covers the developed frame at a smaller size (a GFX
//! 1:1 shot still embeds the whole 4:3 frame), so the normalised crop maps
//! onto it directly. Mapping is exact for the crop and turns; content can
//! differ by the few pixels the camera's own framing differs by.

use image_domain::Geometry;

use crate::framing::Framing;
use crate::orientation::Orientation;
use crate::rect::LevelRect;

/// A display-oriented RGBA8 image.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreviewImage {
    pub width: u32,
    pub height: u32,
    /// Tightly packed RGBA8, row-major.
    pub rgba8: Vec<u8>,
}

/// Frames `preview` (already shown with the photo's EXIF orientation
/// `exif`) with `geometry`: quarter turns, flip, perspective, distortion,
/// crop and straighten, as
/// [`Framing`] does for the developed frame. `in_camera_aspect` is the
/// RAW's recorded aspect ratio (`width:height` of the stored frame); a
/// centred crop to it is the default crop when `geometry` has none.
///
/// Returns `None` when the framing changes nothing, so the caller keeps
/// the preview as it is. Sampling is bilinear.
pub fn frame_preview(
    preview: &PreviewImage,
    exif: Orientation,
    geometry: Geometry,
    in_camera_aspect: Option<(u32, u32)>,
) -> Option<PreviewImage> {
    let size = (preview.width.max(1), preview.height.max(1));
    assert_eq!(
        preview.rgba8.len(),
        preview.width as usize * preview.height as usize * 4
    );
    let aspect = in_camera_aspect.map(|(w, h)| if exif.swaps_axes() { (h, w) } else { (w, h) });
    let default_crop = aspect.and_then(|aspect| centred_crop(size, aspect));
    let framing = Framing::new(size, Orientation::NORMAL, geometry, default_crop);
    if framing.is_identity() {
        return None;
    }
    let (width, height) = framing.output_size();
    let map = framing.output_to_stored();
    let mut rgba8 = vec![255_u8; width as usize * height as usize * 4];
    for y in 0..height {
        for x in 0..width {
            let (sx, sy) = map.apply_or_outside((f64::from(x) + 0.5, f64::from(y) + 0.5));
            let at = (y as usize * width as usize + x as usize) * 4;
            sample(preview, sx - 0.5, sy - 0.5, &mut rgba8[at..at + 4]);
        }
    }
    Some(PreviewImage {
        width,
        height,
        rgba8,
    })
}

/// The largest centred `aspect` rectangle in a `size` frame; `None` for a
/// degenerate aspect.
fn centred_crop((width, height): (u32, u32), (aw, ah): (u32, u32)) -> Option<LevelRect> {
    if aw == 0 || ah == 0 {
        return None;
    }
    let (fw, fh) = (u64::from(width), u64::from(height));
    let (aw, ah) = (u64::from(aw), u64::from(ah));
    let (w, h) = if fw * ah >= fh * aw {
        ((fh * aw / ah).max(1), fh)
    } else {
        (fw, (fw * ah / aw).max(1))
    };
    let (w, h) = (w as u32, h as u32);
    let (x0, y0) = ((width - w) / 2, (height - h) / 2);
    Some(LevelRect::new(x0, y0, x0 + w, y0 + h))
}

/// Bilinear sample at continuous pixel-centre coordinates, clamped to the
/// edges.
fn sample(image: &PreviewImage, x: f64, y: f64, out: &mut [u8]) {
    let (w, h) = (image.width as usize, image.height as usize);
    let clamp = |v: f64, max: usize| v.clamp(0.0, (max - 1) as f64);
    let (x, y) = (clamp(x, w), clamp(y, h));
    let (x0, y0) = (x.floor() as usize, y.floor() as usize);
    let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
    let (fx, fy) = (x - x0 as f64, y - y0 as f64);
    let at = |px: usize, py: usize| (py * w + px) * 4;
    for (channel, value) in out.iter_mut().enumerate() {
        let p = |px, py| f64::from(image.rgba8[at(px, py) + channel]);
        let top = p(x0, y0) * (1.0 - fx) + p(x1, y0) * fx;
        let bottom = p(x0, y1) * (1.0 - fx) + p(x1, y1) * fx;
        *value = (top * (1.0 - fy) + bottom * fy).round() as u8;
    }
}

#[cfg(test)]
mod tests {
    use image_domain::CropRect;

    use super::*;

    /// A `w × h` image whose pixel (x, y) is (x, y, 7, 255).
    fn ramp(width: u32, height: u32) -> PreviewImage {
        let mut rgba8 = Vec::new();
        for y in 0..height {
            for x in 0..width {
                rgba8.extend_from_slice(&[x as u8, y as u8, 7, 255]);
            }
        }
        PreviewImage {
            width,
            height,
            rgba8,
        }
    }

    fn pixel(image: &PreviewImage, x: u32, y: u32) -> [u8; 4] {
        let at = ((y * image.width + x) * 4) as usize;
        image.rgba8[at..at + 4].try_into().expect("pixel")
    }

    #[test]
    fn an_unedited_photo_without_an_aspect_is_left_alone() {
        for exif in 1..=8 {
            let exif = Orientation::from_exif(exif);
            // A 4:3 stored frame, shown with `exif`.
            let (width, height) = exif.displayed_size((40, 30));
            let image = ramp(width, height);
            assert!(frame_preview(&image, exif, Geometry::default(), None).is_none());
            assert!(
                frame_preview(&image, exif, Geometry::default(), Some((4, 3))).is_none(),
                "an aspect matching the frame crops nothing ({exif:?})"
            );
        }
    }

    #[test]
    fn the_in_camera_aspect_is_the_default_crop_and_a_user_crop_replaces_it() {
        // A GFX shot at 1:1 embeds the whole 4:3 frame.
        let image = ramp(40, 30);
        let square = frame_preview(
            &image,
            Orientation::NORMAL,
            Geometry::default(),
            Some((1, 1)),
        )
        .expect("framed");
        assert_eq!((square.width, square.height), (30, 30));
        assert_eq!(pixel(&square, 0, 0), [5, 0, 7, 255]);
        assert_eq!(pixel(&square, 29, 29), [34, 29, 7, 255]);
        // Reset to the full frame: an explicit full crop.
        let full = Geometry {
            crop: Some(CropRect::FULL),
            ..Geometry::default()
        };
        assert_eq!(
            frame_preview(&image, Orientation::NORMAL, full, Some((1, 1))),
            None
        );
        let user = Geometry {
            crop: Some(CropRect::new(0.5, 0.0, 0.5, 0.5)),
            ..Geometry::default()
        };
        let quarter =
            frame_preview(&image, Orientation::NORMAL, user, Some((1, 1))).expect("framed");
        assert_eq!((quarter.width, quarter.height), (20, 15));
        assert_eq!(pixel(&quarter, 0, 0), [20, 0, 7, 255]);
    }

    #[test]
    fn previews_frame_like_the_developed_photo_in_every_orientation() {
        // The developed frame is 400 × 300 stored pixels; the embedded
        // preview a tenth of it, shown with the EXIF orientation. A 5:4
        // in-camera aspect and a user crop must select the same normalised
        // region, of the same shape, as the developed view's framing.
        for exif in (1..=8).map(Orientation::from_exif) {
            for quarter_turns in 0..4 {
                for flip_horizontal in [false, true] {
                    for crop in [None, Some(CropRect::new(0.1, 0.2, 0.5, 0.6))] {
                        let geometry = Geometry {
                            crop,
                            quarter_turns,
                            flip_horizontal,
                            ..Geometry::default()
                        };
                        let developed = Framing::new(
                            (400, 300),
                            exif,
                            geometry,
                            Some(LevelRect::new(12, 0, 388, 300)),
                        );
                        let (width, height) = exif.displayed_size((40, 30));
                        let preview = ramp(width, height);
                        let framed =
                            frame_preview(&preview, exif, geometry, Some((5, 4))).expect("framed");
                        let (dw, dh) = developed.output_size();
                        let case = format!("{exif:?} {quarter_turns} {flip_horizontal} {crop:?}");
                        // A tenth of the developed size, give or take a
                        // pixel of rounding.
                        let near = |preview: u32, developed: u32| {
                            (f64::from(preview) - f64::from(developed) / 10.0).abs() <= 1.0
                        };
                        assert!(
                            near(framed.width, dw) && near(framed.height, dh),
                            "{case}: {}×{} vs developed {dw}×{dh}",
                            framed.width,
                            framed.height
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn warped_previews_frame_like_the_developed_photo() {
        // Perspective and distortion (#121) constrain the crop the same
        // way at any resolution: a preview a tenth of the developed frame
        // comes out a tenth of its size.
        for exif in [Orientation::NORMAL, Orientation::from_exif(6)] {
            for (crop, warp) in [
                (None, (-60.0, 20.0, 30.0)),
                (None, (0.0, 0.0, -100.0)),
                (
                    Some(CropRect::new(0.1, 0.2, 0.5, 0.6)),
                    (45.0, -30.0, -20.0),
                ),
            ] {
                let geometry = Geometry {
                    crop,
                    quarter_turns: 1,
                    perspective_vertical: warp.0,
                    perspective_horizontal: warp.1,
                    distortion: warp.2,
                    ..Geometry::default()
                };
                let developed = Framing::new((4000, 3000), exif, geometry, None);
                let (width, height) = exif.displayed_size((400, 300));
                let framed =
                    frame_preview(&ramp(width, height), exif, geometry, None).expect("framed");
                let (dw, dh) = developed.output_size();
                let near = |preview: u32, developed: u32| {
                    (f64::from(preview) - f64::from(developed) / 10.0).abs() <= 1.0
                };
                assert!(
                    near(framed.width, dw) && near(framed.height, dh),
                    "{exif:?} {crop:?} {warp:?}: {}×{} vs developed {dw}×{dh}",
                    framed.width,
                    framed.height
                );
                let level = Geometry {
                    perspective_vertical: 0.0,
                    perspective_horizontal: 0.0,
                    distortion: 0.0,
                    ..geometry
                };
                let (lw, lh) = Framing::new((4000, 3000), exif, level, None).output_size();
                // The whole frame narrows; a small central crop may fit.
                assert!(
                    crop.is_some() || (dw < lw && dh < lh),
                    "the warp narrows the frame"
                );
            }
        }
    }

    #[test]
    fn the_aspect_is_given_for_the_stored_frame() {
        // A 3:2 sensor shot in portrait: the preview is shown 20 × 30, the
        // stored frame's 3:2 is 2:3 on screen and crops nothing; 16:9 is
        // 9:16 on screen.
        let image = ramp(20, 30);
        let portrait = Orientation::from_exif(6);
        assert_eq!(
            frame_preview(&image, portrait, Geometry::default(), Some((3, 2))),
            None
        );
        let tall =
            frame_preview(&image, portrait, Geometry::default(), Some((16, 9))).expect("framed");
        assert_eq!((tall.width, tall.height), (16, 30));
    }

    #[test]
    fn quarter_turns_flip_and_straighten_follow_the_framing() {
        let image = ramp(40, 30);
        let turned = Geometry {
            quarter_turns: 1,
            ..Geometry::default()
        };
        let right = frame_preview(&image, Orientation::NORMAL, turned, None).expect("framed");
        assert_eq!((right.width, right.height), (30, 40));
        // Clockwise: the bottom-left corner comes to the top left.
        assert_eq!(pixel(&right, 0, 0), [0, 29, 7, 255]);
        let flipped = Geometry {
            flip_horizontal: true,
            ..Geometry::default()
        };
        let mirror = frame_preview(&image, Orientation::NORMAL, flipped, None).expect("framed");
        assert_eq!(pixel(&mirror, 0, 0), [39, 0, 7, 255]);
        let straightened = Geometry {
            straighten_degrees: 10.0,
            ..Geometry::default()
        };
        let level = frame_preview(&image, Orientation::NORMAL, straightened, None).expect("framed");
        assert!(level.width < 40 && level.height < 30, "auto-constrained");
        let developed = Framing::new((40, 30), Orientation::NORMAL, straightened, None);
        assert_eq!((level.width, level.height), developed.output_size());
    }
}
