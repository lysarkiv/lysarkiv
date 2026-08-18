use std::fmt;

use slint::wgpu_29::{WGPUConfiguration, WGPUSettings};

#[derive(Clone)]
pub struct SharedWgpuContext {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
}

pub fn select_wgpu_backend() -> Result<(), BridgeError> {
    let mut settings = WGPUSettings::default();
    #[cfg(target_os = "macos")]
    {
        settings.backends = wgpu::Backends::METAL;
    }
    settings.device_required_limits = wgpu::Limits::default();
    slint::BackendSelector::new()
        .require_wgpu_29(WGPUConfiguration::Automatic(settings))
        .select()
        .map_err(|error| BridgeError::Backend(error.to_string()))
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
