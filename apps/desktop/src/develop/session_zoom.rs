use develop_pyramid::{Framing, ViewState, ZoomMode};
use serde::{Deserialize, Serialize};

use super::DevelopController;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct SavedZoom {
    shape: Shape,
    scale: f64,
    center: (f64, f64),
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
struct Shape {
    size: (u32, u32),
    orientation: u16,
    crop: image_domain::CropRect,
    center: (u64, u64),
    angle: u64,
}

impl From<Framing> for Shape {
    fn from(framing: Framing) -> Self {
        Self {
            size: framing.output_size(),
            orientation: framing.orientation().exif_value(),
            crop: framing.crop(),
            center: (
                framing.crop_centre().0.to_bits(),
                framing.crop_centre().1.to_bits(),
            ),
            angle: framing.radians().to_bits(),
        }
    }
}

impl DevelopController {
    pub(crate) fn saved_zoom(&self) -> Option<SavedZoom> {
        if self.crop_mode.get() {
            return None;
        }
        if let Some(pending) = self.restore_zoom.get() {
            return Some(pending);
        }
        let view = if self.test_photo.get().is_some() {
            self.view_state()?
        } else {
            *self.pool.borrow().as_ref()?.current()?.view_target()?
        };
        (view.mode() == ZoomMode::Manual).then_some(())?;
        Some(SavedZoom {
            shape: self.framing()?.into(),
            scale: view.zoom(),
            center: view.center(),
        })
    }

    pub(crate) fn queue_session_zoom(&self, saved: SavedZoom) {
        self.restore_zoom.set(Some(saved));
        self.apply_test_session_zoom();
        self.schedule_compose();
    }

    pub(super) fn apply_test_session_zoom(&self) {
        if self.restore_zoom.get().is_none() || self.test_photo.get().is_none() {
            return;
        }
        if let (Some(mut view), Some(shape)) = (self.view_state(), self.framing())
            && let Some(saved) = self.take_session_zoom(&view, shape)
        {
            view.restore_zoom(saved.scale, saved.center);
            self.test_view.set(Some(view));
        }
    }

    fn take_session_zoom(&self, view: &ViewState, shape: Framing) -> Option<SavedZoom> {
        let viewport = view.viewport();
        if viewport.0 <= 1.0 || viewport.1 <= 1.0 {
            return None;
        }
        self.restore_zoom
            .take()
            .filter(|saved| saved.shape == shape.into())
    }

    pub(super) fn apply_session_zoom(&self) {
        if self.restore_zoom.get().is_none() {
            return;
        }
        let mut pool = self.pool.borrow_mut();
        let Some(view) = pool
            .as_mut()
            .and_then(preview_service::develop::DevelopPool::current_mut)
        else {
            return;
        };
        if let (Some(state), Some(shape)) = (view.view(), view.framing())
            && let Some(saved) = self.take_session_zoom(state, shape)
        {
            view.restore_zoom(saved.scale, saved.center);
        }
    }
}
