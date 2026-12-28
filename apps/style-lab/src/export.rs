//! The gallery export: every page in both themes at the 13" and 27"
//! window sizes, at 2× as on a Retina screen, plus a contact sheet per
//! theme and size.

use std::path::{Path, PathBuf};

use slint::ComponentHandle;

use crate::headless::{Headless, write_png};
use crate::{Appearance, LabData, LabState, StyleLab, Theme, data};

pub const PAGES: [&str; 8] = [
    "font", "sliders", "buttons", "focus", "icons", "sections", "std", "motion",
];

/// The window sizes the lab is checked at, in logical pixels.
pub const SIZES: [(&str, (u32, u32), &str); 2] = [
    ("13in", (1440, 891), "13\" · 1440×891 @2x"),
    ("27in", (2560, 1440), "27\" · 2560×1440 @2x"),
];

const SCALE: f32 = 2.0;

/// The contact sheets' columns, and how much each page is shrunk.
const SHEET_COLUMNS: u32 = 4;
const SHEET_SHRINK: u32 = 4;

pub fn export(out: &Path, feel: &[String], sizes: &[&str]) -> std::io::Result<Vec<PathBuf>> {
    std::fs::create_dir_all(out)?;
    let mut written = Vec::new();
    for (theme_name, theme) in [("graphite", Theme::Graphite), ("warm", Theme::Warm)] {
        for (size_name, size, size_label) in SIZES {
            if !sizes.contains(&size_name) {
                continue;
            }
            let mut lab = Headless::new(StyleLab::new, size, SCALE, false);
            data::install(&lab.component.global::<LabData>());
            data::set_feel(&lab.component.global::<LabData>(), feel);
            lab.component.global::<Appearance>().set_theme(theme);
            lab.component
                .global::<LabState>()
                .set_size_label(size_label.into());
            let mut frames = Vec::new();
            for (index, page) in PAGES.iter().enumerate() {
                lab.component
                    .global::<LabState>()
                    .set_page(i32::try_from(index).unwrap_or_default());
                lab.settle();
                let path = out.join(format!(
                    "{:02}-{page}-{theme_name}-{size_name}.png",
                    index + 1
                ));
                let rgba = lab.rgba();
                write_png(&path, lab.size(), &rgba)?;
                written.push(path);
                frames.push(rgba);
            }
            let sheet = out.join(format!("00-contact-{theme_name}-{size_name}.png"));
            let (width, height, pixels) = contact_sheet(lab.size(), &frames);
            write_png(&sheet, (width, height), &pixels)?;
            written.push(sheet);
        }
    }
    Ok(written)
}

/// The pages shrunk `SHEET_SHRINK` times (box filtered) in a grid with a
/// gutter of the pages' own background.
fn contact_sheet((width, height): (u32, u32), frames: &[Vec<u8>]) -> (u32, u32, Vec<u8>) {
    let cell_w = width / SHEET_SHRINK;
    let cell_h = height / SHEET_SHRINK;
    let gutter = 16;
    let count = u32::try_from(frames.len()).unwrap_or_default();
    let rows = count.div_ceil(SHEET_COLUMNS);
    let sheet_w = SHEET_COLUMNS * cell_w + (SHEET_COLUMNS + 1) * gutter;
    let sheet_h = rows * cell_h + (rows + 1) * gutter;
    // The gutter takes the first page's corner colour, the window's
    // background, so the sheet carries no colour of its own.
    let background = frames
        .first()
        .map_or([0, 0, 0, 255], |frame| [frame[0], frame[1], frame[2], 255]);
    let mut sheet = background.repeat((sheet_w * sheet_h) as usize);
    for (index, frame) in frames.iter().enumerate() {
        let index = u32::try_from(index).unwrap_or_default();
        let left = gutter + (index % SHEET_COLUMNS) * (cell_w + gutter);
        let top = gutter + (index / SHEET_COLUMNS) * (cell_h + gutter);
        for y in 0..cell_h {
            for x in 0..cell_w {
                let mut sum = [0u32; 4];
                for dy in 0..SHEET_SHRINK {
                    for dx in 0..SHEET_SHRINK {
                        let source = (((y * SHEET_SHRINK + dy) * width + x * SHEET_SHRINK + dx) * 4)
                            as usize;
                        for (channel, total) in sum.iter_mut().enumerate() {
                            *total += u32::from(frame[source + channel]);
                        }
                    }
                }
                let target = (((top + y) * sheet_w + left + x) * 4) as usize;
                for (channel, total) in sum.iter().enumerate() {
                    sheet[target + channel] =
                        u8::try_from(total / (SHEET_SHRINK * SHEET_SHRINK)).unwrap_or(u8::MAX);
                }
            }
        }
    }
    (sheet_w, sheet_h, sheet)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_contact_sheet_shrinks_and_places_every_page() {
        let (w, h) = (8, 8);
        let frames: Vec<Vec<u8>> = (0..5u8).map(|n| [n * 40, 0, 0, 255].repeat(64)).collect();
        let (sheet_w, sheet_h, pixels) = contact_sheet((w, h), &frames);
        assert_eq!((sheet_w, sheet_h), (4 * 2 + 5 * 16, 2 * 2 + 3 * 16));
        let at = |x: u32, y: u32| pixels[((y * sheet_w + x) * 4) as usize];
        assert_eq!(at(16, 16), 0);
        assert_eq!(at(16 + 18, 16), 40);
        assert_eq!(at(16, 16 + 18), 160);
    }
}
