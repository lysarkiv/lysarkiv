use std::fmt;

use slint::wgpu_29::{WGPUConfiguration, WGPUSettings};
use slint::winit_030::winit::window::WindowAttributes;

#[derive(Clone)]
pub struct SharedWgpuContext {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
}

/// Selects Slint's winit backend with the femtovg wgpu renderer and opaque
/// windows.
///
/// Slint's winit backend asks for every window to be transparent. On macOS
/// winit then makes the `NSWindow` non-opaque with a clear background colour,
/// and the renderer configures the wgpu surface with a translucent alpha mode.
/// The system title bar draws over that clear window background, so the
/// desktop shows through it (#70). [`opaque_window_attributes`] turns the
/// request off, which keeps the standard opaque `NSWindow` and lets the
/// renderer keep the surface's default `Opaque` alpha mode.
pub fn select_wgpu_backend() -> Result<(), BridgeError> {
    select_wgpu_backend_with_attributes(|attributes| attributes)
}

pub fn select_wgpu_backend_with_attributes(
    customise: impl Fn(WindowAttributes) -> WindowAttributes + 'static,
) -> Result<(), BridgeError> {
    let mut settings = WGPUSettings::default();
    #[cfg(target_os = "macos")]
    {
        settings.backends = wgpu::Backends::METAL;
    }
    settings.device_required_limits = wgpu::Limits::default();
    slint::BackendSelector::new()
        .require_wgpu_29(WGPUConfiguration::Automatic(settings))
        .with_winit_window_attributes_hook(move |attributes| {
            customise(opaque_window_attributes(attributes))
        })
        .select()
        .map_err(|error| BridgeError::Backend(error.to_string()))
}

/// Clears the transparency Slint requests for its windows. None of our
/// windows draw translucent content.
pub fn opaque_window_attributes(attributes: WindowAttributes) -> WindowAttributes {
    attributes.with_transparent(false)
}

pub fn shared_wgpu_context(
    graphics_api: &slint::GraphicsAPI<'_>,
) -> Result<SharedWgpuContext, BridgeError> {
    let slint::GraphicsAPI::WGPU29 { device, queue, .. } = graphics_api else {
        return Err(BridgeError::WrongGraphicsApi);
    };
    Ok(SharedWgpuContext {
        device: device.clone(),
        queue: queue.clone(),
    })
}

pub fn import_texture(texture: wgpu::Texture) -> Result<slint::Image, BridgeError> {
    slint::Image::try_from(texture).map_err(|error| BridgeError::TextureImport(error.to_string()))
}

/// A CPU-composed frame (tightly packed RGBA8 rows) as a Slint image.
pub fn import_rgba8(width: u32, height: u32, rgba8: &[u8]) -> slint::Image {
    let buffer =
        slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(rgba8, width, height);
    slint::Image::from_rgba8(buffer)
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum BridgeError {
    Backend(String),
    WrongGraphicsApi,
    TextureImport(String),
}

impl fmt::Display for BridgeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Backend(error) => write!(formatter, "Slint wgpu backend setup failed: {error}"),
            Self::WrongGraphicsApi => {
                write!(
                    formatter,
                    "Slint did not provide the required WGPU29 graphics API"
                )
            }
            Self::TextureImport(error) => {
                write!(formatter, "Slint wgpu texture import failed: {error}")
            }
        }
    }
}

impl std::error::Error for BridgeError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_are_requested_opaque() {
        let requested = WindowAttributes::default().with_transparent(true);
        assert!(!opaque_window_attributes(requested).transparent);
        assert!(!opaque_window_attributes(WindowAttributes::default()).transparent);
    }
}
