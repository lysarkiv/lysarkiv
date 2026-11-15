//! The click-versus-drag decision for the image.
//!
//! A press that is released before the pointer has moved more than the
//! threshold is a click (which toggles the zoom). Once the pointer moves past
//! the threshold the press becomes a drag: it pans, starting with the whole
//! movement since the press so nothing is lost, and its release never zooms.

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum GestureAction {
    None,
    Pan { dx: f64, dy: f64 },
    Click { x: f64, y: f64 },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PointerGesture {
    threshold: f64,
    press: Option<(f64, f64)>,
    last: (f64, f64),
    dragging: bool,
}

impl PointerGesture {
    /// `threshold` is the largest movement, in the same units as the
    /// positions, that still counts as a click.
    pub const fn new(threshold: f64) -> Self {
        Self {
            threshold,
            press: None,
            last: (0.0, 0.0),
            dragging: false,
        }
    }

    pub fn set_threshold(&mut self, threshold: f64) {
        self.threshold = threshold;
    }

    pub const fn is_pressed(&self) -> bool {
        self.press.is_some()
    }

    pub const fn is_dragging(&self) -> bool {
        self.dragging
    }

    pub fn press(&mut self, x: f64, y: f64) {
        self.press = Some((x, y));
        self.last = (x, y);
        self.dragging = false;
    }

    pub fn moved(&mut self, x: f64, y: f64) -> GestureAction {
        let Some(start) = self.press else {
            return GestureAction::None;
        };
        if !self.dragging {
            if (x - start.0).hypot(y - start.1) <= self.threshold {
                return GestureAction::None;
            }
            self.dragging = true;
        }
        let (dx, dy) = (x - self.last.0, y - self.last.1);
        self.last = (x, y);
        if dx == 0.0 && dy == 0.0 {
            GestureAction::None
        } else {
            GestureAction::Pan { dx, dy }
        }
    }

    pub fn release(&mut self, x: f64, y: f64) -> GestureAction {
        let action = match self.moved(x, y) {
            GestureAction::None if self.press.is_some() && !self.dragging => {
                let start = self.press.unwrap_or((x, y));
                GestureAction::Click {
                    x: start.0,
                    y: start.1,
                }
            }
            other => other,
        };
        self.press = None;
        self.dragging = false;
        action
    }

    /// Abandons the press (for example when the pointer leaves the window).
    pub fn cancel(&mut self) {
        self.press = None;
        self.dragging = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_press_and_release_without_movement_is_a_click_at_the_press() {
        let mut gesture = PointerGesture::new(4.0);
        gesture.press(10.0, 20.0);
        assert_eq!(gesture.moved(12.0, 21.0), GestureAction::None);
        assert_eq!(
            gesture.release(13.0, 22.0),
            GestureAction::Click { x: 10.0, y: 20.0 }
        );
        assert!(!gesture.is_pressed());
    }

    #[test]
    fn a_drag_pans_the_whole_movement_and_never_clicks() {
        let mut gesture = PointerGesture::new(4.0);
        gesture.press(10.0, 10.0);
        assert_eq!(gesture.moved(12.0, 10.0), GestureAction::None);
        assert_eq!(
            gesture.moved(20.0, 10.0),
            GestureAction::Pan { dx: 10.0, dy: 0.0 }
        );
        assert_eq!(
            gesture.moved(25.0, 13.0),
            GestureAction::Pan { dx: 5.0, dy: 3.0 }
        );
        // Returning to the press point still pans; the release does not zoom.
        assert_eq!(
            gesture.moved(10.0, 10.0),
            GestureAction::Pan {
                dx: -15.0,
                dy: -3.0
            }
        );
        assert_eq!(gesture.release(10.0, 10.0), GestureAction::None);
    }

    #[test]
    fn moves_and_releases_without_a_press_do_nothing() {
        let mut gesture = PointerGesture::new(4.0);
        assert_eq!(gesture.moved(50.0, 50.0), GestureAction::None);
        assert_eq!(gesture.release(50.0, 50.0), GestureAction::None);
        gesture.press(0.0, 0.0);
        gesture.cancel();
        assert_eq!(gesture.release(0.0, 0.0), GestureAction::None);
    }
}
