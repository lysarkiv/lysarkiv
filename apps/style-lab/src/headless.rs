//! A headless window for the export and the feel measurements: Slint's
//! software renderer on a mock clock, as the desktop app's UI checks run.

use std::cell::{Cell, RefCell};
use std::fs::File;
use std::io::BufWriter;
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use slint::platform::software_renderer::{
    MinimalSoftwareWindow, PremultipliedRgbaColor, RepaintBufferType,
};
use slint::platform::{Platform, PointerEventButton, WindowAdapter, WindowEvent};
use slint::{LogicalPosition, PhysicalSize};

struct HeadlessPlatform {
    /// The window the next component is shown in.
    next: Rc<RefCell<Option<Rc<MinimalSoftwareWindow>>>>,
    repaint: Rc<Cell<RepaintBufferType>>,
    clock: Rc<Cell<Duration>>,
}

impl Platform for HeadlessPlatform {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        let window = MinimalSoftwareWindow::new(self.repaint.get());
        *self.next.borrow_mut() = Some(window.clone());
        Ok(window)
    }

    fn duration_since_start(&self) -> Duration {
        self.clock.get()
    }
}

thread_local! {
    static PLATFORM: RefCell<Option<Shared>> = const { RefCell::new(None) };
}

#[derive(Clone)]
struct Shared {
    next: Rc<RefCell<Option<Rc<MinimalSoftwareWindow>>>>,
    repaint: Rc<Cell<RepaintBufferType>>,
    clock: Rc<Cell<Duration>>,
}

fn shared() -> Shared {
    PLATFORM.with(|platform| {
        platform
            .borrow_mut()
            .get_or_insert_with(|| {
                let shared = Shared {
                    next: Rc::default(),
                    repaint: Rc::new(Cell::new(RepaintBufferType::NewBuffer)),
                    clock: Rc::new(Cell::new(Duration::from_secs(1))),
                };
                slint::platform::set_platform(Box::new(HeadlessPlatform {
                    next: shared.next.clone(),
                    repaint: shared.repaint.clone(),
                    clock: shared.clock.clone(),
                }))
                .expect("the headless platform is installed once");
                shared
            })
            .clone()
    })
}

/// A component shown in its own headless window.
pub struct Headless<C: slint::ComponentHandle> {
    pub component: C,
    window: Rc<MinimalSoftwareWindow>,
    clock: Rc<Cell<Duration>>,
    pixels: Vec<PremultipliedRgbaColor>,
    size: (u32, u32),
}

impl<C: slint::ComponentHandle> Drop for Headless<C> {
    fn drop(&mut self) {
        let _ = self.component.hide();
    }
}

impl<C: slint::ComponentHandle> Headless<C> {
    /// Creates the component with `create`, at `width` by `height` logical
    /// pixels and `scale` physical pixels per logical one. `reused` keeps
    /// the frame between draws, so only what changed is repainted, as a
    /// live window does.
    pub fn new(
        create: impl FnOnce() -> Result<C, slint::PlatformError>,
        (width, height): (u32, u32),
        scale: f32,
        reused: bool,
    ) -> Self {
        let shared = shared();
        shared.repaint.set(if reused {
            RepaintBufferType::ReusedBuffer
        } else {
            RepaintBufferType::NewBuffer
        });
        let component = create().expect("the lab's component");
        let window = shared
            .next
            .borrow_mut()
            .take()
            .expect("the component's window");
        let mut headless = Self {
            component,
            window,
            clock: shared.clock,
            pixels: Vec::new(),
            size: (0, 0),
        };
        headless.dispatch(WindowEvent::ScaleFactorChanged {
            scale_factor: scale,
        });
        headless.size = (
            (width as f32 * scale).round() as u32,
            (height as f32 * scale).round() as u32,
        );
        headless
            .window
            .set_size(PhysicalSize::new(headless.size.0, headless.size.1));
        headless.pixels =
            vec![PremultipliedRgbaColor::default(); (headless.size.0 * headless.size.1) as usize];
        headless.component.show().expect("show");
        headless.render();
        headless
    }

    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    /// Advances the mock clock.
    pub fn advance(&self, by: Duration) {
        self.clock.set(self.clock.get() + by);
    }

    /// Runs timers and animations and draws what changed; false when
    /// nothing needed drawing (the window is idle).
    pub fn render(&mut self) -> bool {
        slint::platform::update_timers_and_animations();
        let pixels = &mut self.pixels;
        let stride = self.size.0 as usize;
        self.window.draw_if_needed(|renderer| {
            renderer.render(pixels, stride);
        })
    }

    /// Draws the whole window, whether or not anything changed.
    pub fn render_all(&mut self) {
        self.window.request_redraw();
        self.render();
    }

    /// Lets every animation finish.
    pub fn settle(&mut self) {
        for _ in 0..240 {
            self.advance(Duration::from_millis(16));
            if !self.render() {
                break;
            }
        }
        self.render_all();
    }

    pub fn dispatch(&self, event: WindowEvent) {
        self.window.dispatch_event(event);
    }

    pub fn pointer_move(&self, x: f32, y: f32) {
        self.dispatch(WindowEvent::PointerMoved {
            position: LogicalPosition::new(x, y),
        });
    }

    pub fn pointer_down(&self, x: f32, y: f32) {
        self.dispatch(WindowEvent::PointerPressed {
            position: LogicalPosition::new(x, y),
            button: PointerEventButton::Left,
        });
    }

    pub fn pointer_up(&self, x: f32, y: f32) {
        self.dispatch(WindowEvent::PointerReleased {
            position: LogicalPosition::new(x, y),
            button: PointerEventButton::Left,
        });
    }

    pub fn click(&self, x: f32, y: f32) {
        self.pointer_move(x, y);
        self.pointer_down(x, y);
        self.pointer_up(x, y);
    }

    pub fn wheel(&self, x: f32, y: f32, delta_y: f32) {
        self.dispatch(WindowEvent::PointerScrolled {
            position: LogicalPosition::new(x, y),
            delta_x: 0.0,
            delta_y,
        });
    }

    pub fn key(&self, text: impl Into<slint::SharedString>, pressed: bool) {
        let text = text.into();
        self.dispatch(if pressed {
            WindowEvent::KeyPressed { text }
        } else {
            WindowEvent::KeyReleased { text }
        });
    }

    /// The frame as straight (not premultiplied) RGBA bytes.
    pub fn rgba(&self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(self.pixels.len() * 4);
        for pixel in &self.pixels {
            let unpremultiply = |channel: u8| -> u8 {
                if pixel.alpha == 0 {
                    0
                } else {
                    ((u16::from(channel) * 255 + u16::from(pixel.alpha) / 2)
                        / u16::from(pixel.alpha))
                    .min(255) as u8
                }
            };
            bytes.extend_from_slice(&[
                unpremultiply(pixel.red),
                unpremultiply(pixel.green),
                unpremultiply(pixel.blue),
                pixel.alpha,
            ]);
        }
        bytes
    }
}

/// Writes straight RGBA bytes as a PNG.
pub fn write_png(path: &Path, (width, height): (u32, u32), rgba: &[u8]) -> std::io::Result<()> {
    let file = BufWriter::new(File::create(path)?);
    let mut encoder = png::Encoder::new(file, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::High);
    let mut writer = encoder.write_header().map_err(std::io::Error::other)?;
    writer
        .write_image_data(rgba)
        .map_err(std::io::Error::other)?;
    writer.finish().map_err(std::io::Error::other)
}
