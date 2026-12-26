use std::fmt;

use slint::wgpu_30::{WGPUConfiguration, WGPUSettings};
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
    settings.device_required_limits = buffer_limits(settings.backends);
    slint::BackendSelector::new()
        .require_wgpu_30(WGPUConfiguration::Automatic(settings))
        .with_winit_window_attributes_hook(move |attributes| {
            customise(opaque_window_attributes(attributes))
        })
        .select()
        .map_err(|error| BridgeError::Backend(error.to_string()))
}

/// The default limits with the biggest buffers every adapter of
/// `backends` allows, so the film stage (#479) renders a big export in
/// fewer tiles. Slint chooses the adapter itself, so the smallest over all
/// of them is one it can always grant; the defaults when there is none.
fn buffer_limits(backends: wgpu::Backends) -> wgpu::Limits {
    let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
    descriptor.backends = backends;
    let adapters = pollster::block_on(wgpu::Instance::new(descriptor).enumerate_adapters(backends));
    let defaults = wgpu::Limits::default();
    let smallest = adapters
        .iter()
        .map(wgpu::Adapter::limits)
        .reduce(|a, b| wgpu::Limits {
            max_buffer_size: a.max_buffer_size.min(b.max_buffer_size),
            max_storage_buffer_binding_size: a
                .max_storage_buffer_binding_size
                .min(b.max_storage_buffer_binding_size),
            ..a
        });
    match smallest {
        Some(adapter) => wgpu::Limits {
            max_buffer_size: adapter.max_buffer_size.max(defaults.max_buffer_size),
            max_storage_buffer_binding_size: adapter
                .max_storage_buffer_binding_size
                .max(defaults.max_storage_buffer_binding_size),
            ..defaults
        },
        None => defaults,
    }
}

/// Clears the transparency Slint requests for its windows. None of our
/// windows draw translucent content.
pub fn opaque_window_attributes(attributes: WindowAttributes) -> WindowAttributes {
    attributes.with_transparent(false)
}

pub fn shared_wgpu_context(
    graphics_api: &slint::GraphicsAPI<'_>,
) -> Result<SharedWgpuContext, BridgeError> {
    let slint::GraphicsAPI::WGPU30 { device, queue, .. } = graphics_api else {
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
                    "Slint did not provide the required WGPU30 graphics API"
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

    #[test]
    fn buffer_limits_are_never_below_the_defaults() {
        let started = std::time::Instant::now();
        let limits = buffer_limits(wgpu::Backends::PRIMARY);
        let defaults = wgpu::Limits::default();
        assert!(limits.max_buffer_size >= defaults.max_buffer_size);
        assert!(limits.max_storage_buffer_binding_size >= defaults.max_storage_buffer_binding_size);
        assert_eq!(
            limits.max_texture_dimension_2d,
            defaults.max_texture_dimension_2d
        );
        println!(
            "buffer limits: {} MB per buffer, {} MB per binding, in {:.1?}",
            limits.max_buffer_size >> 20,
            limits.max_storage_buffer_binding_size >> 20,
            started.elapsed()
        );
    }
}
