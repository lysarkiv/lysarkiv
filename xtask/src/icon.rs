//! A generated placeholder app icon: a rounded tile with a lens ring and an
//! amber aperture, drawn here from simple shapes. It uses no external artwork.

use std::error::Error;

/// Apple icon types that hold PNG data, with their pixel sizes.
const ICNS_ENTRIES: [(&[u8; 4], u32); 10] = [
    (b"icp4", 16),
    (b"icp5", 32),
    (b"ic11", 32),
    (b"ic12", 64),
    (b"ic07", 128),
    (b"ic13", 256),
    (b"ic08", 256),
    (b"ic14", 512),
    (b"ic09", 512),
    (b"ic10", 1024),
];

/// The icon as an `.icns` container of PNG images.
pub fn icns() -> Result<Vec<u8>, Box<dyn Error>> {
    let mut images = Vec::with_capacity(ICNS_ENTRIES.len());
    for (kind, size) in ICNS_ENTRIES {
        images.push((kind, png(size)?));
    }
    let total = 8 + images.iter().map(|(_, data)| 8 + data.len()).sum::<usize>();
    let mut icns = Vec::with_capacity(total);
    icns.extend_from_slice(b"icns");
    icns.extend_from_slice(&u32::try_from(total)?.to_be_bytes());
    for (kind, data) in images {
        icns.extend_from_slice(kind);
        icns.extend_from_slice(&u32::try_from(8 + data.len())?.to_be_bytes());
        icns.extend_from_slice(&data);
    }
    Ok(icns)
}

fn png(size: u32) -> Result<Vec<u8>, png::EncodingError> {
    let mut encoded = Vec::new();
    let mut encoder = png::Encoder::new(&mut encoded, size, size);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(&render(size))?;
    writer.finish()?;
    Ok(encoded)
}

/// Straight-alpha RGBA8 pixels. Geometry is laid out on a 1024-unit canvas
/// with the conventional macOS margin around an 824-unit tile.
pub fn render(size: u32) -> Vec<u8> {
    let scale = size as f32 / 1024.0;
    let center = 512.0 * scale;
    let mut pixels = Vec::with_capacity(size as usize * size as usize * 4);
    for y in 0..size {
        for x in 0..size {
            let (px, py) = (x as f32 + 0.5 - center, y as f32 + 0.5 - center);
            let t = (y as f32 + 0.5) / size as f32;
            let radius = px.hypot(py);
            let mut color = [0.0_f32; 4];
            let tile = rounded_square(px, py, 412.0 * scale, 184.0 * scale);
            over(
                &mut color,
                mix([0.20, 0.33, 0.40], [0.07, 0.12, 0.16], t),
                tile,
            );
            let ring = (radius - 270.0 * scale).abs() - 24.0 * scale;
            over(&mut color, [0.90, 0.93, 0.95], ring);
            let aperture = radius - 196.0 * scale;
            over(
                &mut color,
                mix([0.97, 0.74, 0.32], [0.86, 0.45, 0.18], t),
                aperture,
            );
            let glint = (px + 70.0 * scale).hypot(py + 70.0 * scale) - 44.0 * scale;
            over_alpha(&mut color, [1.0, 0.97, 0.90], glint, 0.6);
            pixels.extend(straight_rgba8(color));
        }
    }
    pixels
}

/// Signed distance in pixels to a square of half-width `half` with corner
/// radius `corner`, negative inside.
fn rounded_square(x: f32, y: f32, half: f32, corner: f32) -> f32 {
    let qx = x.abs() - (half - corner);
    let qy = y.abs() - (half - corner);
    qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - corner
}

fn mix(from: [f32; 3], to: [f32; 3], t: f32) -> [f32; 3] {
    [0, 1, 2].map(|channel| from[channel] + (to[channel] - from[channel]) * t)
}

fn over(premultiplied: &mut [f32; 4], color: [f32; 3], distance: f32) {
    over_alpha(premultiplied, color, distance, 1.0);
}

/// Composites `color` over the premultiplied pixel with one-pixel
/// antialiasing from the shape's signed distance.
fn over_alpha(premultiplied: &mut [f32; 4], color: [f32; 3], distance: f32, opacity: f32) {
    let alpha = (0.5 - distance).clamp(0.0, 1.0) * opacity;
    for channel in 0..3 {
        premultiplied[channel] = color[channel] * alpha + premultiplied[channel] * (1.0 - alpha);
    }
    premultiplied[3] = alpha + premultiplied[3] * (1.0 - alpha);
}

fn straight_rgba8(premultiplied: [f32; 4]) -> [u8; 4] {
    let alpha = premultiplied[3];
    let byte = |value: f32| (value.clamp(0.0, 1.0) * 255.0).round() as u8;
    if alpha <= 0.0 {
        return [0; 4];
    }
    [
        byte(premultiplied[0] / alpha),
        byte(premultiplied[1] / alpha),
        byte(premultiplied[2] / alpha),
        byte(alpha),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icon_has_a_transparent_margin_and_an_opaque_centre() {
        let size = 64;
        let pixels = render(size);
        assert_eq!(pixels.len(), (size * size * 4) as usize);
        assert_eq!(pixels[3], 0, "corner is transparent");
        let centre = ((size / 2 * size + size / 2) * 4) as usize;
        assert_eq!(pixels[centre + 3], 255, "centre is opaque");
    }

    #[test]
    fn icns_lengths_describe_every_png_entry() {
        let icns = icns().expect("icns");
        assert_eq!(&icns[..4], b"icns");
        let total = u32::from_be_bytes(icns[4..8].try_into().unwrap()) as usize;
        assert_eq!(total, icns.len());
        let mut offset = 8;
        let mut kinds = Vec::new();
        while offset < icns.len() {
            let length =
                u32::from_be_bytes(icns[offset + 4..offset + 8].try_into().unwrap()) as usize;
            assert_eq!(&icns[offset + 8..offset + 16], b"\x89PNG\r\n\x1a\n");
            kinds.push(&icns[offset..offset + 4]);
            offset += length;
        }
        assert_eq!(offset, icns.len());
        assert_eq!(kinds.len(), ICNS_ENTRIES.len());
    }
}
