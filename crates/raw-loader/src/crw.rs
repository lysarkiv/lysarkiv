//! Canon CRW (CIFF) reads `rawler` 0.7.2 lacks (#275): the embedded JPEG
//! the camera wrote beside the raw data (`JpgFromRaw`, tag `0x2007` in the
//! root heap), for the Library's thumbnail, and the capture time,
//! orientation and exposure the camera recorded. `rawler`'s CRW decoder exposes no
//! preview and no EXIF, so without this a CRW shows an empty tile, has no
//! capture date, and a portrait frame shows on its side.
//!
//! A CIFF file is a byte-order mark (`II` or `MM`), the header length
//! (`u32`), the signature `HEAPCCDR`, then the root heap up to the end of
//! the file. A heap's last four bytes are the offset of its table: a `u16`
//! entry count, then ten-byte entries of tag (`u16`), size and offset
//! (`u32`s, relative to the heap's start). A tag whose top two bits are
//! clear keeps its data in the heap, and one whose top bits are `01` keeps
//! up to eight bytes in place of the size and offset; bits 11 to 13 are its
//! type, and types `0x2800` and `0x3000` are heaps themselves. The
//! `ImageProps` heap (`0x300a`) holds `ImageInfo` (`0x1810`: `i32`s, the
//! fourth the rotation in degrees) and `TimeStamp` (`0x180e`: `u32`s, the
//! first the capture time in seconds since 1970, the camera's clock read as
//! UTC). The `ExifInformation` heap (`0x300b`) holds `ShotInfo` (`0x102a`:
//! `i16`s in Canon's APEX units: ISO, aperture and shutter speed),
//! `FocalLength` (`0x5029`, kept in its entry: `u16`s, the second in focal
//! units) and `CameraSettings` (`0x102d`: `i16`s, the 26th the focal units
//! per mm), as in a CR2's maker note.

use crate::metadata::ExifOrientation;

const SIGNATURE: &[u8] = b"HEAPCCDR";
const JPG_FROM_RAW: u16 = 0x2007;
pub(crate) const IMAGE_INFO: u16 = 0x1810;
const TIME_STAMP: u16 = 0x180e;
const SHOT_INFO: u16 = 0x102a;
const FOCAL_LENGTH: u16 = 0x1029;
const CAMERA_SETTINGS: u16 = 0x102d;
pub(crate) const LOCATION_BITS: u16 = 0xc000;
/// Location bits saying the data is the entry's own eight bytes.
pub(crate) const IN_RECORD: u16 = 0x4000;
pub(crate) const TYPE_BITS: u16 = 0x3800;
pub(crate) const HEAP_TYPES: [u16; 2] = [0x2800, 0x3000];
/// How deep heaps are followed; Canon's files nest three levels.
pub(crate) const MAX_DEPTH: usize = 4;
const JPEG_START: &[u8] = &[0xff, 0xd8];

/// Whether `file` starts like a CIFF file.
pub(crate) fn is_ciff(file: &[u8]) -> bool {
    matches!(file.get(..2), Some(b"II" | b"MM")) && file.get(6..14) == Some(SIGNATURE)
}

/// The embedded JPEG's bytes, if the root heap has one.
pub(crate) fn embedded_jpeg(file: &[u8]) -> Option<&[u8]> {
    let root = Heap::root(file)?;
    root.entries()
        .find(|(tag, _)| *tag == JPG_FROM_RAW)
        .and_then(|(_, data)| data)
        .filter(|jpeg| jpeg.starts_with(JPEG_START))
}

/// The capture time the camera recorded, as EXIF writes it
/// (`YYYY:MM:DD HH:MM:SS`, the camera's local time).
pub(crate) fn capture_time(file: &[u8]) -> Option<String> {
    let root = Heap::root(file)?;
    let seconds = root.u32_at(root.find(TIME_STAMP, 0)?, 0)?;
    (seconds > 0).then(|| exif_date_time(i64::from(seconds)))
}

/// How the stored frame is meant to be displayed, from `ImageInfo`'s
/// rotation: `None` when the file records none or an unknown one.
pub(crate) fn orientation(file: &[u8]) -> Option<ExifOrientation> {
    let root = Heap::root(file)?;
    let rotation = root.u32_at(root.find(IMAGE_INFO, 0)?, 12)? as i32;
    rotation_orientation(rotation)
}

pub(crate) fn rotation_orientation(rotation: i32) -> Option<ExifOrientation> {
    match rotation {
        0 => Some(ExifOrientation::Normal),
        90 => Some(ExifOrientation::Rotate90Cw),
        180 => Some(ExifOrientation::Rotate180),
        270 | -90 => Some(ExifOrientation::Rotate270Cw),
        _ => None,
    }
}

/// The exposure the camera recorded in a CRW's `ShotInfo`, as ExifTool
/// reads it. Each field is `None` when the file records none.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Exposure {
    pub(crate) iso: Option<u32>,
    pub(crate) f_number: Option<f32>,
    /// Seconds.
    pub(crate) exposure_time: Option<f64>,
    pub(crate) focal_length_mm: Option<f32>,
}

/// The exposure the camera recorded, `None` unless the file is a CRW with
/// a `ShotInfo`.
pub(crate) fn exposure(file: &[u8]) -> Option<Exposure> {
    let root = Heap::root(file)?;
    let shot = root.find(SHOT_INFO, 0)?;
    let stored = |index: usize| root.u16_at(shot, index * 2).map(|value| value as i16);
    let value = |index: usize| stored(index).filter(|value| *value != 0);
    // `BaseISO` times `AutoISO`, ExifTool's composite ISO.
    let iso = value(2).map(|base| {
        let auto = value(1).map_or(1.0, |auto| 2_f64.powf(f64::from(auto) / 32.0));
        (100.0 / 32.0 * 2_f64.powf(f64::from(base) / 32.0) * auto).round() as u32
    });
    // The actual aperture and time, else the ones the meter aimed for.
    let f_number = value(21)
        .or_else(|| value(4))
        .map(|aperture| 2_f64.powf(canon_ev(aperture) / 2.0) as f32);
    // A time of 0 is 1 s, as ExifTool reads it; older records end
    // before the actual time.
    let exposure_time = stored(22)
        .or_else(|| stored(5))
        .map(|time| 2_f64.powf(-canon_ev(time)));
    let focal_length_mm = root.find(FOCAL_LENGTH, 0).and_then(|focal| {
        let length = root.u16_at(focal, 2).filter(|length| *length > 0)?;
        let units = root
            .find(CAMERA_SETTINGS, 0)
            .and_then(|settings| root.u16_at(settings, 25 * 2))
            .filter(|units| *units > 0)
            .unwrap_or(1);
        Some(f32::from(length) / f32::from(units))
    });
    Some(Exposure {
        iso: iso.filter(|iso| *iso > 0),
        f_number: f_number.filter(|f| f.is_finite() && *f > 0.0),
        exposure_time: exposure_time.filter(|t| t.is_finite() && *t > 0.0),
        focal_length_mm,
    })
}

/// A Canon APEX value in stops: 32 a stop, with `0x0c` and `0x14` in the
/// low five bits meaning one and two thirds.
fn canon_ev(value: i16) -> f64 {
    let sign = if value < 0 { -1.0 } else { 1.0 };
    let value = i32::from(value).abs();
    let fraction = value & 0x1f;
    let whole = f64::from(value - fraction);
    let fraction = match fraction {
        0x0c => 32.0 / 3.0,
        0x14 => 64.0 / 3.0,
        other => f64::from(other),
    };
    sign * (whole + fraction) / 32.0
}

/// One CIFF heap and the file's byte order.
#[derive(Clone, Copy)]
struct Heap<'a> {
    bytes: &'a [u8],
    little: bool,
}

impl<'a> Heap<'a> {
    fn root(file: &'a [u8]) -> Option<Self> {
        if !is_ciff(file) {
            return None;
        }
        let little = file.starts_with(b"II");
        let header = Heap {
            bytes: file,
            little,
        };
        let start = header.u32_at(file, 2)? as usize;
        Some(Heap {
            bytes: file.get(start..)?,
            little,
        })
    }

    fn u16_at(self, bytes: &[u8], at: usize) -> Option<u16> {
        let pair: [u8; 2] = bytes.get(at..at.checked_add(2)?)?.try_into().ok()?;
        Some(if self.little {
            u16::from_le_bytes(pair)
        } else {
            u16::from_be_bytes(pair)
        })
    }

    fn u32_at(self, bytes: &[u8], at: usize) -> Option<u32> {
        let quad: [u8; 4] = bytes.get(at..at.checked_add(4)?)?.try_into().ok()?;
        Some(if self.little {
            u32::from_le_bytes(quad)
        } else {
            u32::from_be_bytes(quad)
        })
    }

    /// Each entry's tag, without its location bits, and, when it is kept
    /// in this heap or in the entry itself and lies inside it, its data.
    fn entries(self) -> impl Iterator<Item = (u16, Option<&'a [u8]>)> {
        let bytes = self.bytes;
        let table = bytes
            .len()
            .checked_sub(4)
            .and_then(|at| self.u32_at(bytes, at))
            .map(|table| table as usize);
        let count = table
            .and_then(|table| self.u16_at(bytes, table))
            .map_or(0, usize::from);
        (0..count).map_while(move |index| {
            let entry = table?.checked_add(2)?.checked_add(index * 10)?;
            let tag = self.u16_at(bytes, entry)?;
            let data = match tag & LOCATION_BITS {
                0 => (|| {
                    let size = self.u32_at(bytes, entry + 2)? as usize;
                    let offset = self.u32_at(bytes, entry + 6)? as usize;
                    bytes.get(offset..offset.checked_add(size)?)
                })(),
                IN_RECORD => bytes.get(entry + 2..entry + 10),
                _ => None,
            };
            Some((tag & !LOCATION_BITS, data))
        })
    }

    /// The data of the first `tag` in this heap or the heaps it holds,
    /// depth first.
    fn find(self, tag: u16, depth: usize) -> Option<&'a [u8]> {
        if depth > MAX_DEPTH {
            return None;
        }
        self.entries().find_map(|(entry, data)| {
            let data = data?;
            if entry == tag {
                return Some(data);
            }
            HEAP_TYPES
                .contains(&(entry & TYPE_BITS))
                .then(|| {
                    Heap {
                        bytes: data,
                        little: self.little,
                    }
                    .find(tag, depth + 1)
                })
                .flatten()
        })
    }
}

/// `seconds` since 1970-01-01 00:00:00 as `YYYY:MM:DD HH:MM:SS`, by the
/// proleptic Gregorian calendar.
fn exif_date_time(seconds: i64) -> String {
    let (days, time) = (seconds.div_euclid(86_400), seconds.rem_euclid(86_400));
    // Days to a civil date, counting 400-year eras from 0000-03-01.
    let days = days + 719_468;
    let era = days.div_euclid(146_097);
    let day_of_era = days.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}:{month:02}:{day:02} {:02}:{:02}:{:02}",
        time / 3600,
        time % 3600 / 60,
        time % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A little-endian CIFF file whose root heap holds `entries` (tag and
    /// data), each stored in the heap.
    fn ciff(entries: &[(u16, &[u8])]) -> Vec<u8> {
        let mut file = b"II".to_vec();
        file.extend_from_slice(&26_u32.to_le_bytes());
        file.extend_from_slice(SIGNATURE);
        file.resize(26, 0);
        file.extend_from_slice(&heap(entries));
        file
    }

    /// A little-endian heap holding `entries`.
    fn heap(entries: &[(u16, &[u8])]) -> Vec<u8> {
        let mut heap = Vec::new();
        let mut table = (entries.len() as u16).to_le_bytes().to_vec();
        for (tag, data) in entries {
            table.extend_from_slice(&tag.to_le_bytes());
            if tag & LOCATION_BITS == IN_RECORD {
                let mut record = [0; 8];
                record[..data.len()].copy_from_slice(data);
                table.extend_from_slice(&record);
                continue;
            }
            table.extend_from_slice(&(data.len() as u32).to_le_bytes());
            table.extend_from_slice(&(heap.len() as u32).to_le_bytes());
            heap.extend_from_slice(data);
        }
        let at = heap.len() as u32;
        heap.extend_from_slice(&table);
        heap.extend_from_slice(&at.to_le_bytes());
        heap
    }

    /// `ImageProps` holding `TimeStamp` and, one heap further down, an
    /// `ImageInfo` with `rotation`, as Canon's cameras nest them.
    fn image_props(seconds: u32, rotation: i32) -> Vec<u8> {
        let mut info = Vec::new();
        for value in [3072, 2048, 0x3fc0_0000, rotation, 0, 0, 0] {
            info.extend_from_slice(&i32::to_le_bytes(value));
        }
        let mut time = seconds.to_le_bytes().to_vec();
        time.extend_from_slice(&[0; 8]);
        let inner = heap(&[(IMAGE_INFO, &info)]);
        let props = heap(&[(TIME_STAMP, &time), (0x3003, &inner)]);
        ciff(&[(0x2005, b"raw data"), (0x300a, &props)])
    }

    #[test]
    fn capture_time_and_rotation_come_from_nested_heaps() {
        let file = image_props(1_228_574_022, 270);
        assert_eq!(capture_time(&file).as_deref(), Some("2008:12:06 14:33:42"));
        assert_eq!(orientation(&file), Some(ExifOrientation::Rotate270Cw));
        for (rotation, expected) in [
            (0, Some(ExifOrientation::Normal)),
            (90, Some(ExifOrientation::Rotate90Cw)),
            (180, Some(ExifOrientation::Rotate180)),
            (-90, Some(ExifOrientation::Rotate270Cw)),
            (45, None),
        ] {
            assert_eq!(orientation(&image_props(1, rotation)), expected);
            assert_eq!(
                crate::read_orientation(&mut std::io::Cursor::new(image_props(1, rotation))),
                // Inspection reads an unknown rotation as upright.
                Some(expected.map_or(1, |value| value.exif_value() as u8)),
                "the bounded reader keeps CIFF orientation"
            );
        }
        assert_eq!(capture_time(&image_props(0, 0)), None);
        let flat = ciff(&[(0x2005, b"raw data")]);
        assert_eq!((capture_time(&flat), orientation(&flat)), (None, None));
    }

    #[test]
    fn exposure_comes_from_shot_info_and_focal_length() {
        // The EOS 10D fixture's values: ISO 200, f/5.9 (aimed at f/5.6),
        // 1/91 s and 24 mm.
        let mut shot = [0_i16; 33];
        shot[..7].copy_from_slice(&[66, 0, 192, 212, 159, 208, 32]);
        shot[21] = 164;
        shot[22] = 208;
        let shot: Vec<u8> = shot.iter().flat_map(|v| v.to_le_bytes()).collect();
        let focal: Vec<u8> = [0_u16, 24, 914, 610]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        let information = heap(&[(SHOT_INFO, &shot), (IN_RECORD | FOCAL_LENGTH, &focal)]);
        let file = ciff(&[(0x2005, b"raw data"), (0x300b, &information)]);
        let read = exposure(&file).unwrap();
        assert_eq!(read.iso, Some(200));
        assert!((read.f_number.unwrap() - 5.9).abs() < 0.01);
        assert!((1.0 / read.exposure_time.unwrap() - 90.5).abs() < 0.1);
        assert_eq!(read.focal_length_mm, Some(24.0));

        // Auto ISO doubles the base; thirds of a stop; focal units.
        let mut shot = [0_i16; 23];
        shot[1] = 32;
        shot[2] = 160;
        shot[4] = 0x4c;
        shot[22] = 0x74;
        let shot: Vec<u8> = shot.iter().flat_map(|v| v.to_le_bytes()).collect();
        let focal: Vec<u8> = [0_u16, 2160, 0, 0]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        let mut settings = vec![0_u8; 52];
        settings[50..].copy_from_slice(&32_u16.to_le_bytes());
        let information = heap(&[
            (SHOT_INFO, &shot),
            (IN_RECORD | FOCAL_LENGTH, &focal),
            (CAMERA_SETTINGS, &settings),
        ]);
        let file = ciff(&[(0x300b, &information)]);
        let read = exposure(&file).unwrap();
        assert_eq!(read.iso, Some(200));
        assert!((read.f_number.unwrap() - 2_f32.powf(7.0 / 6.0)).abs() < 1e-4);
        assert!((read.exposure_time.unwrap() - 2_f64.powf(-11.0 / 3.0)).abs() < 1e-9);
        assert_eq!(read.focal_length_mm, Some(67.5));

        // A time of 0 is 1 s, not the target time; a record ending before
        // the actual time gives the target.
        let mut shot = [0_i16; 23];
        shot[5] = 64;
        let shot: Vec<u8> = shot.iter().flat_map(|v| v.to_le_bytes()).collect();
        let file = ciff(&[(0x300b, &heap(&[(SHOT_INFO, &shot)]))]);
        assert_eq!(exposure(&file).unwrap().exposure_time, Some(1.0));
        let file = ciff(&[(0x300b, &heap(&[(SHOT_INFO, &shot[..44])]))]);
        assert_eq!(exposure(&file).unwrap().exposure_time, Some(0.25));

        assert_eq!(exposure(&image_props(1, 0)), None);
        assert_eq!(exposure(b"II*\0 not a CRW"), None);
    }

    #[test]
    fn dates_follow_the_gregorian_calendar() {
        for (seconds, expected) in [
            (0, "1970:01:01 00:00:00"),
            (951_782_400, "2000:02:29 00:00:00"),
            (1_228_574_022, "2008:12:06 14:33:42"),
            (4_102_444_799, "2099:12:31 23:59:59"),
            (4_294_967_295, "2106:02:07 06:28:15"),
        ] {
            assert_eq!(exif_date_time(seconds), expected);
        }
    }

    #[test]
    fn deep_or_self_nesting_heaps_end() {
        // A heap whose only entry is a heap spanning itself.
        let mut file = b"II".to_vec();
        file.extend_from_slice(&26_u32.to_le_bytes());
        file.extend_from_slice(SIGNATURE);
        file.resize(26, 0);
        let mut heap = 1_u16.to_le_bytes().to_vec();
        heap.extend_from_slice(&0x300a_u16.to_le_bytes());
        heap.extend_from_slice(&16_u32.to_le_bytes());
        heap.extend_from_slice(&0_u32.to_le_bytes());
        heap.extend_from_slice(&0_u32.to_le_bytes());
        file.extend_from_slice(&heap);
        assert_eq!(capture_time(&file), None);
        assert_eq!(orientation(&file), None);
    }

    #[test]
    fn the_root_heap_s_jpeg_is_found() {
        let jpeg: &[u8] = &[0xff, 0xd8, 1, 2, 3, 0xff, 0xd9];
        let file = ciff(&[(0x2005, b"raw data"), (JPG_FROM_RAW, jpeg)]);
        assert!(is_ciff(&file));
        assert_eq!(embedded_jpeg(&file), Some(jpeg));
        assert_eq!(embedded_jpeg(&ciff(&[(0x2005, b"raw data")])), None);
        assert_eq!(embedded_jpeg(&ciff(&[(JPG_FROM_RAW, b"not a jpeg")])), None);
    }

    #[test]
    fn foreign_and_truncated_input_reads_as_nothing() {
        let file = ciff(&[(JPG_FROM_RAW, &[0xff, 0xd8, 0, 0xff, 0xd9])]);
        for cut in 0..file.len() {
            let _ = embedded_jpeg(&file[..cut]);
        }
        let nested = image_props(1_228_574_022, 90);
        for cut in 0..nested.len() {
            let _ = (capture_time(&nested[..cut]), orientation(&nested[..cut]));
        }
        let mut wild = file.clone();
        let table = wild.len() - 4;
        wild[table..].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(embedded_jpeg(&wild), None);
        assert!(!is_ciff(b"II*\0\x08\0\0\0"));
        assert_eq!(embedded_jpeg(b"FUJIFILMCCD-RAW "), None);
    }
}
