//! The largest uncompressed 8-bit RGB image of a TIFF-based file (#282),
//! for files whose only picture is one, such as a Nikon Scan `.nef` film
//! scan (IFD0 a thumbnail, its `SubIFDs` the scan), so the Library can show
//! them although they are not developed.

use crate::details::tiff::{Ifd, Tiff};
use crate::inspect::EmbeddedPreview;
use image_domain::Dimensions;

const SUB_IFDS: u16 = 0x014a;
const WIDTH: u16 = 0x0100;
const HEIGHT: u16 = 0x0101;
const BITS_PER_SAMPLE: u16 = 0x0102;
const COMPRESSION: u16 = 0x0103;
const PHOTOMETRIC: u16 = 0x0106;
const STRIP_OFFSETS: u16 = 0x0111;
const SAMPLES_PER_PIXEL: u16 = 0x0115;
const STRIP_BYTE_COUNTS: u16 = 0x0117;
const PLANAR_CONFIGURATION: u16 = 0x011c;
const RGB: i64 = 2;
/// Larger images are not read: a preview does not need them.
const MAX_SAMPLES: u64 = 200_000_000;

/// The largest such image in IFD0 or its `SubIFDs`, `None` if there is
/// none or it does not fit the file.
pub(crate) fn largest(file: &[u8]) -> Option<EmbeddedPreview> {
    let tiff = Tiff::parse(file)?;
    let first = tiff.first_ifd()?;
    std::iter::once(first)
        .chain(first.sub_ifds(SUB_IFDS))
        .filter_map(|ifd| layout(&ifd))
        .max_by_key(|layout| u64::from(layout.0.width()) * u64::from(layout.0.height()))
        .and_then(|(dimensions, strips)| read(file, dimensions, &strips))
}

/// An 8-bit chunky RGB uncompressed image's size and strips.
fn layout(ifd: &Ifd) -> Option<(Dimensions, Vec<(usize, usize)>)> {
    let int = |tag: u16| ifd.entry(tag)?.int(0);
    if int(COMPRESSION)? != 1
        || int(PHOTOMETRIC)? != RGB
        || int(SAMPLES_PER_PIXEL)? != 3
        || int(PLANAR_CONFIGURATION).unwrap_or(1) != 1
    {
        return None;
    }
    let bits = ifd.entry(BITS_PER_SAMPLE)?;
    if (0..3).any(|channel| bits.int(channel).or(bits.int(0)) != Some(8)) {
        return None;
    }
    let dimensions = Dimensions::new(
        u32::try_from(int(WIDTH)?).ok()?,
        u32::try_from(int(HEIGHT)?).ok()?,
    )
    .ok()?;
    if u64::from(dimensions.width()) * u64::from(dimensions.height()) * 3 > MAX_SAMPLES {
        return None;
    }
    let (offsets, counts) = (ifd.entry(STRIP_OFFSETS)?, ifd.entry(STRIP_BYTE_COUNTS)?);
    let strips = (0..offsets.count)
        .map(|index| {
            Some((
                usize::try_from(offsets.int(index)?).ok()?,
                usize::try_from(counts.int(index)?).ok()?,
            ))
        })
        .collect::<Option<Vec<_>>>()?;
    Some((dimensions, strips))
}

fn read(file: &[u8], dimensions: Dimensions, strips: &[(usize, usize)]) -> Option<EmbeddedPreview> {
    let size =
        usize::try_from(dimensions.width()).ok()? * usize::try_from(dimensions.height()).ok()? * 3;
    let mut rgb = Vec::with_capacity(size);
    for &(offset, count) in strips {
        let wanted = count.min(size - rgb.len());
        rgb.extend_from_slice(file.get(offset..offset.checked_add(wanted)?)?);
        if rgb.len() == size {
            break;
        }
    }
    (rgb.len() == size).then(|| EmbeddedPreview::new(dimensions, rgb))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::details::tiff::build::Writer;

    /// A little-endian TIFF whose IFD0 is a `width`×`height` RGB image
    /// stored in two strips after the IFD.
    fn rgb_tiff(width: u32, height: u32, bits: u16, compression: u16) -> (Vec<u8>, Vec<u8>) {
        let writer = Writer {
            little_endian: true,
        };
        let pixels: Vec<u8> = (0..width * height * 3).map(|value| value as u8).collect();
        let half = pixels.len() / 2;
        let start = 2048_u32;
        let fields = vec![
            writer.field_u32(WIDTH, width),
            writer.field_u32(HEIGHT, height),
            writer.field_u16(BITS_PER_SAMPLE, &[bits, bits, bits]),
            writer.field_u16(COMPRESSION, &[compression]),
            writer.field_u16(PHOTOMETRIC, &[2]),
            writer.field_u16(
                STRIP_OFFSETS,
                &[start as u16, (start as usize + half) as u16],
            ),
            writer.field_u16(SAMPLES_PER_PIXEL, &[3]),
            writer.field_u16(
                STRIP_BYTE_COUNTS,
                &[half as u16, (pixels.len() - half) as u16],
            ),
        ];
        let mut file = writer.tiff(fields);
        file.resize(start as usize, 0);
        file.extend_from_slice(&pixels);
        (file, pixels)
    }

    #[test]
    fn an_rgb_strip_image_is_read() {
        let (file, pixels) = rgb_tiff(6, 4, 8, 1);
        let preview = largest(&file).expect("a preview");
        assert_eq!(preview.dimensions(), Dimensions::new(6, 4).unwrap());
        assert_eq!(preview.rgb8(), &pixels[..]);
    }

    #[test]
    fn other_images_and_short_files_read_as_nothing() {
        assert!(largest(&rgb_tiff(6, 4, 16, 1).0).is_none());
        assert!(largest(&rgb_tiff(6, 4, 8, 7).0).is_none());
        let (file, _) = rgb_tiff(6, 4, 8, 1);
        assert!(largest(&file[..file.len() - 1]).is_none());
        assert!(largest(b"FOVb not a TIFF").is_none());
    }
}
