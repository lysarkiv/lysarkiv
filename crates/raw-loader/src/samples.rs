//! Synthetic files for tests and the control demo, built here so they need
//! no licence or provenance: a film scan as Nikon Scan saves it, which the
//! decoder refuses but whose picture the Library still shows (#282), and
//! LinearRaw DNGs of integer or floating-point samples (#285).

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

/// A LinearRaw DNG's stored samples, chunky (each pixel's channels
/// together), row by row.
#[derive(Clone, Debug, PartialEq)]
pub enum LinearSamples {
    /// 16-bit integers, white at `u16::MAX` unless a white level is given.
    U16(Vec<u16>),
    /// 32-bit floats, white at 1.0 (an HDR merge).
    F32(Vec<f32>),
}

impl LinearSamples {
    fn len(&self) -> usize {
        match self {
            Self::U16(samples) => samples.len(),
            Self::F32(samples) => samples.len(),
        }
    }
}

/// A synthetic LinearRaw DNG, as a film scanner or an HDR merge writes
/// one: IFD0 is the raw IFD, its samples uncompressed in strips of
/// `rows_per_strip` rows, with a colour matrix for linear sRGB primaries
/// and a neutral As Shot white.
#[derive(Clone, Debug)]
pub struct LinearRawDng {
    pub make: String,
    pub model: String,
    pub width: u32,
    pub height: u32,
    /// One (monochrome) or three samples a pixel.
    pub channels: u32,
    pub samples: LinearSamples,
    pub rows_per_strip: u32,
    /// `ActiveArea`: top, left, bottom, right.
    pub active_area: Option<[u32; 4]>,
    /// `DefaultCropOrigin` and `DefaultCropSize`, relative to the active
    /// area: x, y, width, height.
    pub default_crop: Option<[u32; 4]>,
    /// `WhiteLevel`, one for every channel.
    pub white_level: Option<u32>,
}

impl LinearRawDng {
    /// A `width`×`height` frame of `channels` samples a pixel: smooth
    /// gradients, each sample distinct from its neighbours, from near black
    /// to near white (integers), or to 4.0 (floats, past white).
    pub fn gradient(width: u32, height: u32, channels: u32, float: bool) -> Self {
        let (w, h) = (f64::from(width.max(2) - 1), f64::from(height.max(2) - 1));
        let value = |x: u32, y: u32, channel: u32| {
            let (fx, fy) = (f64::from(x) / w, f64::from(y) / h);
            let base = match channel {
                0 => fx,
                1 => (fx + fy) / 2.0,
                _ => fy,
            };
            0.02 + 0.96 * base
        };
        let points = (0..height).flat_map(|y| {
            (0..width).flat_map(move |x| (0..channels).map(move |channel| (x, y, channel)))
        });
        let samples = if float {
            LinearSamples::F32(
                points
                    .map(|(x, y, channel)| (value(x, y, channel) * 4.0) as f32)
                    .collect(),
            )
        } else {
            LinearSamples::U16(
                points
                    .map(|(x, y, channel)| {
                        (value(x, y, channel) * 65535.0 + f64::from((x * 7 + y * 13) % 5)) as u16
                    })
                    .collect(),
            )
        };
        Self {
            make: "Synthetic".to_owned(),
            model: if float { "HDR Merge" } else { "Film Scanner" }.to_owned(),
            width,
            height,
            channels,
            samples,
            rows_per_strip: 1,
            active_area: None,
            default_crop: None,
            white_level: None,
        }
    }

    /// The file's bytes (little-endian).
    ///
    /// # Panics
    /// If the samples do not number `width`×`height`×`channels`, or
    /// `channels` is not 1 or 3.
    pub fn to_bytes(&self) -> Vec<u8> {
        let (width, height, channels) = (self.width, self.height, self.channels);
        assert!(matches!(channels, 1 | 3), "one or three channels");
        assert_eq!(
            self.samples.len(),
            (width * height * channels) as usize,
            "sample count"
        );
        let (bits, format, sample_bytes) = match self.samples {
            LinearSamples::U16(_) => (16, 1, 2),
            LinearSamples::F32(_) => (32, 3, 4),
        };
        let mut pixels = Vec::with_capacity(self.samples.len() * sample_bytes);
        match &self.samples {
            LinearSamples::U16(samples) => {
                for sample in samples {
                    pixels.extend_from_slice(&sample.to_le_bytes());
                }
            }
            LinearSamples::F32(samples) => {
                for sample in samples {
                    pixels.extend_from_slice(&sample.to_le_bytes());
                }
            }
        }
        let rows_per_strip = self.rows_per_strip.clamp(1, height.max(1));
        let row_bytes = (width * channels) as usize * sample_bytes;
        let strips = height.div_ceil(rows_per_strip);
        let counts: Vec<u32> = (0..strips)
            .map(|strip| {
                (rows_per_strip.min(height - strip * rows_per_strip) as usize * row_bytes) as u32
            })
            .collect();

        const BYTE: u16 = 1;
        const ASCII: u16 = 2;
        const SHORT: u16 = 3;
        const LONG: u16 = 4;
        const RATIONAL: u16 = 5;
        const SRATIONAL: u16 = 10;
        let shorts = |values: &[u16]| values.iter().flat_map(|v| v.to_le_bytes()).collect();
        let longs = |values: &[u32]| values.iter().flat_map(|v| v.to_le_bytes()).collect();
        let ascii = |text: &str| {
            let mut bytes = text.as_bytes().to_vec();
            bytes.push(0);
            bytes
        };
        let rationals = |values: &[(i32, i32)]| {
            values
                .iter()
                .flat_map(|(n, d)| [n.to_le_bytes(), d.to_le_bytes()].concat())
                .collect()
        };
        // XYZ (D65) to linear sRGB, so the samples are linear sRGB.
        let matrix: Vec<(i32, i32)> = if channels == 3 {
            [32406, -15372, -4986, -9689, 18758, 415, 557, -2040, 10570]
                .iter()
                .map(|&value| (value, 10000))
                .collect()
        } else {
            vec![(2126, 10000), (7152, 10000), (722, 10000)]
        };
        let neutral: Vec<(i32, i32)> = vec![(1, 1); channels as usize];
        let camera = format!("{} {}", self.make, self.model);
        // (tag, type, count, value); the strip offsets are filled in below.
        let mut fields: Vec<(u16, u16, u32, Vec<u8>)> = vec![
            (0x00fe, LONG, 1, longs(&[0])),
            (0x0100, LONG, 1, longs(&[width])),
            (0x0101, LONG, 1, longs(&[height])),
            (
                0x0102,
                SHORT,
                channels,
                shorts(&vec![bits; channels as usize]),
            ),
            (0x0103, SHORT, 1, shorts(&[1])),
            (0x0106, SHORT, 1, shorts(&[34892])),
            (0x010f, ASCII, 0, ascii(&self.make)),
            (0x0110, ASCII, 0, ascii(&self.model)),
            (0x0111, LONG, strips, longs(&vec![0; strips as usize])),
            (0x0115, SHORT, 1, shorts(&[channels as u16])),
            (0x0116, LONG, 1, longs(&[rows_per_strip])),
            (0x0117, LONG, strips, longs(&counts)),
            (0x011c, SHORT, 1, shorts(&[1])),
            (
                0x0153,
                SHORT,
                channels,
                shorts(&vec![format; channels as usize]),
            ),
            (0xc612, BYTE, 4, vec![1, 4, 0, 0]),
            (0xc614, ASCII, 0, ascii(&camera)),
            (0xc621, SRATIONAL, matrix.len() as u32, rationals(&matrix)),
            (0xc628, RATIONAL, channels, rationals(&neutral)),
            (0xc65a, SHORT, 1, shorts(&[21])),
        ];
        if let Some(white) = self.white_level {
            fields.push((
                0xc61d,
                LONG,
                channels,
                longs(&vec![white; channels as usize]),
            ));
        }
        if let Some([x, y, w, h]) = self.default_crop {
            fields.push((0xc61f, LONG, 2, longs(&[x, y])));
            fields.push((0xc620, LONG, 2, longs(&[w, h])));
        }
        if let Some(area) = self.active_area {
            fields.push((0xc68d, LONG, 4, longs(&area)));
        }
        fields.sort_by_key(|field| field.0);
        for field in &mut fields {
            if field.1 == ASCII {
                field.2 = field.3.len() as u32;
            }
        }

        let ifd_bytes = 2 + 12 * fields.len() + 4;
        let out_of_line: usize = fields
            .iter()
            .filter(|field| field.3.len() > 4)
            .map(|field| field.3.len().next_multiple_of(2))
            .sum();
        let pixels_at = (8 + ifd_bytes + out_of_line).next_multiple_of(4);
        let mut offset = pixels_at as u32;
        let offsets: Vec<u32> = counts
            .iter()
            .map(|&count| {
                let at = offset;
                offset += count;
                at
            })
            .collect();
        for field in &mut fields {
            if field.0 == 0x0111 {
                field.3 = longs(&offsets);
            }
        }

        let mut out = b"II*\0".to_vec();
        out.extend_from_slice(&8_u32.to_le_bytes());
        out.extend_from_slice(&(fields.len() as u16).to_le_bytes());
        let mut data = Vec::new();
        let data_at = 8 + ifd_bytes;
        for (tag, kind, count, value) in &fields {
            out.extend_from_slice(&tag.to_le_bytes());
            out.extend_from_slice(&kind.to_le_bytes());
            out.extend_from_slice(&count.to_le_bytes());
            if value.len() <= 4 {
                let mut inline = value.clone();
                inline.resize(4, 0);
                out.extend_from_slice(&inline);
            } else {
                out.extend_from_slice(&((data_at + data.len()) as u32).to_le_bytes());
                data.extend_from_slice(value);
                if data.len() % 2 == 1 {
                    data.push(0);
                }
            }
        }
        out.extend_from_slice(&0_u32.to_le_bytes());
        out.extend_from_slice(&data);
        out.resize(pixels_at, 0);
        out.extend_from_slice(&pixels);
        out
    }
}
