//! The film stage (#479): a film look rendered by film-model or film-gpu
//! after the tone and colour controls, on scene-linear Rec. 709, in place
//! of the base curve and the camera profile's look table and tone curve.
//! Its data and models live outside this crate; here the look is only a
//! key (`develop_settings::film_key`) the installed film renderer resolves.

/// The film look the photo's settings choose, by its key: equal keys are
/// the same look with the same data.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FilmEdit {
    pub key: u64,
}

/// The longest side of the film frame, in millimetres: the developed frame
/// is a 35 mm frame, so a smaller sensor shows the same grain per picture
/// height as a larger one.
pub const FILM_LONG_EDGE_MM: f64 = 35.0;

/// The film stage over one view: the look, the photo's grain seed and the
/// film frame (the cropped photo) in the coordinates of the pixels drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FilmField {
    pub key: u64,
    /// The photo's grain seed (`raw_loader::CameraMetadata::grain_seed`).
    pub seed: u32,
    /// The cropped frame `[x0, y0, x1, y1]` in drawn pixels; the film
    /// sees only this frame, so the screen and an export agree.
    pub frame: [f64; 4],
    /// The developed frame's long side in stored pixels, which sets the
    /// film's scale.
    pub stored_long_edge: f64,
    /// A draft while something is being dragged: the film renders coarser
    /// (within a pixel budget) and is stretched to the screen; the settled
    /// frame renders it at full quality.
    pub draft: bool,
    /// What the pixels before the film show, as a generation the caller
    /// moves when it opens another photo or the edits change. A draft that
    /// shows the last full-quality film moved with the view (#336) needs
    /// the same content: the view alone does not show the photo or its
    /// edits.
    pub content: u64,
}

impl FilmField {
    /// The film's pixel pitch, in micrometres, for film pixels `footprint`
    /// stored pixels wide; at 1 that is the full-size render's.
    pub fn pitch_um(&self, footprint: f64) -> f64 {
        FILM_LONG_EDGE_MM * 1000.0 / self.stored_long_edge.max(1.0) * footprint.max(1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pitch_grows_with_the_footprint_but_not_below_full_size() {
        let field = FilmField {
            key: 1,
            seed: 2,
            frame: [0.0, 0.0, 100.0, 50.0],
            stored_long_edge: 7000.0,
            draft: false,
            content: 0,
        };
        assert_eq!(field.pitch_um(1.0), 5.0);
        assert_eq!(field.pitch_um(4.0), 20.0);
        assert_eq!(field.pitch_um(0.5), 5.0);
    }
}
