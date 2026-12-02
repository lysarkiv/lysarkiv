//! Synthetic files for tests and the control demo, built here so they need
//! no licence or provenance: a film scan as Nikon Scan saves it, which the
//! decoder refuses but whose picture the Library still shows (#282).

/// A little-endian TIFF shaped like a Nikon Scan `.nef` film scan: IFD0
/// carries `make` and `model` and a `width`×`height` uncompressed 8-bit RGB
/// image, a diagonal gradient, in one strip.
pub fn film_scan_nef(make: &str, model: &str, width: u32, height: u32) -> Vec<u8> {
    build(make, model, width, height, None)
}

/// [`film_scan_nef`] with an EXIF Orientation tag (1–8) in IFD0, as a scan
/// rotated in Nikon Scan is saved.
pub fn rotated_film_scan_nef(
    make: &str,
    model: &str,
    width: u32,
    height: u32,
    orientation: u16,
) -> Vec<u8> {
    build(make, model, width, height, Some(orientation))
}

fn build(make: &str, model: &str, width: u32, height: u32, orientation: Option<u16>) -> Vec<u8> {
    let ascii = |text: &str| {
        let mut bytes = text.as_bytes().to_vec();
        bytes.push(0);
        bytes
    };
    let (make, model) = (ascii(make), ascii(model));
    let entries: u16 = 10 + u16::from(orientation.is_some());
    let header = 8 + 2 + 12 * u32::from(entries) + 4;
    let make_at = header;
    let model_at = make_at + make.len() as u32;
    let pixels_at = model_at + model.len() as u32;
    let size = width * height * 3;
    let mut tiff = b"II*\0".to_vec();
    tiff.extend_from_slice(&8_u32.to_le_bytes());
    tiff.extend_from_slice(&entries.to_le_bytes());
    let mut entry = |tag: u16, kind: u16, count: u32, value: u32| {
        tiff.extend_from_slice(&tag.to_le_bytes());
        tiff.extend_from_slice(&kind.to_le_bytes());
        tiff.extend_from_slice(&count.to_le_bytes());
        tiff.extend_from_slice(&value.to_le_bytes());
    };
    const SHORT: u16 = 3;
    const LONG: u16 = 4;
    entry(0x0100, LONG, 1, width);
    entry(0x0101, LONG, 1, height);
    entry(0x0102, SHORT, 1, 8);
    entry(0x0103, SHORT, 1, 1);
    entry(0x0106, SHORT, 1, 2);
    entry(0x010F, 2, make.len() as u32, make_at);
    entry(0x0110, 2, model.len() as u32, model_at);
    entry(0x0111, LONG, 1, pixels_at);
    if let Some(orientation) = orientation {
        entry(0x0112, SHORT, 1, u32::from(orientation));
    }
    entry(0x0115, SHORT, 1, 3);
    entry(0x0117, LONG, 1, size);
    tiff.extend_from_slice(&0_u32.to_le_bytes());
    tiff.extend_from_slice(&make);
    tiff.extend_from_slice(&model);
    let (w, h) = (width.max(2) - 1, height.max(2) - 1);
    for y in 0..height {
        for x in 0..width {
            tiff.extend_from_slice(&[
                (x * 255 / w) as u8,
                ((x + y) * 255 / (w + h)) as u8,
                (y * 255 / h) as u8,
            ]);
        }
    }
    tiff
}
