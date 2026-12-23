//! Rasterize the Lysarkiv artwork for the macOS app bundle.

use std::error::Error;

use resvg::{tiny_skia, usvg};

const SVG: &[u8] = include_bytes!("../../apps/desktop/assets/icon/lysarkiv.svg");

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
    let tree = usvg::Tree::from_data(SVG, &usvg::Options::default())?;
    let mut images = Vec::with_capacity(ICNS_ENTRIES.len());
    for (kind, size) in ICNS_ENTRIES {
        let mut pixels =
            tiny_skia::Pixmap::new(size, size).ok_or("could not allocate app icon pixels")?;
        let scale = size as f32 / tree.size().width();
        resvg::render(
            &tree,
            tiny_skia::Transform::from_scale(scale, scale),
            &mut pixels.as_mut(),
        );
        images.push((kind, pixels.encode_png()?));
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icns_contains_the_rendered_icon_at_each_size() {
        let icns = icns().expect("icns");
        assert_eq!(&icns[..4], b"icns");
        let total = u32::from_be_bytes(icns[4..8].try_into().unwrap()) as usize;
        assert_eq!(total, icns.len());
        let mut offset = 8;
        for (kind, size) in ICNS_ENTRIES {
            assert_eq!(&icns[offset..offset + 4], kind);
            let length =
                u32::from_be_bytes(icns[offset + 4..offset + 8].try_into().unwrap()) as usize;
            let pixels = tiny_skia::Pixmap::decode_png(&icns[offset + 8..offset + length]).unwrap();
            assert_eq!((pixels.width(), pixels.height()), (size, size));
            assert_eq!(pixels.pixel(0, 0).unwrap().alpha(), 0, "transparent margin");
            assert_eq!(
                pixels.pixel(size / 2, size / 2).unwrap().alpha(),
                255,
                "opaque tile"
            );
            offset += length;
        }
        assert_eq!(offset, icns.len());
    }
}
