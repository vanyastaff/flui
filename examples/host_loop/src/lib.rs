//! An application that has a loop and a `wgpu` device of its own, a viewer of a turning cube, and a
//! FLUI interface in it: laid over the picture, and once more on a face of the cube.
//!
//! What an application of its own kind takes from here is [`Viewer::step`], one iteration of the
//! loop, and [`Viewer::replace_device`].

mod cube;
mod panel;

use std::num::NonZeroU64;
use std::time::Duration;

use flui_embed::{
    DeviceWatch, DrawOutcome, EmbedError, EmbedOptions, EmbeddedPainter, EmbeddedUi, HostDevice,
    NextTurn, PaintError, wgpu,
};
use flui_foundation::geometry::{DevicePixelRatio, Offset, Point, Size};
use flui_platform::PlatformInput;
use flui_platform::input::pointer::{
    PointerButton, PointerButtons, PointerEvent, PointerId, PointerKind, PointerPosition,
    PointerPress, PointerRelease, PointerRole, PointerSample, PointerSource,
};
use web_time::Instant;

use cube::Cube;
use panel::{Controls, Panel};

/// The format the viewer draws in.
pub const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

/// The one pointer this viewer has.
const MOUSE: PointerId = PointerId::new(NonZeroU64::MIN);

/// How far the cube turns in a second, in radians.
const TURNS_BY: f32 = 0.8;

/// Why the viewer stopped.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ViewerError {
    /// Nothing here draws.
    #[error("there is no GPU to draw on")]
    NoGpu,
    /// The GPU gave no device.
    #[error(transparent)]
    Device(#[from] wgpu::RequestDeviceError),
    /// The interface could not be made.
    #[error(transparent)]
    Interface(#[from] EmbedError),
    /// The interface could not be drawn.
    #[error(transparent)]
    Paint(#[from] PaintError),
}

/// The viewer's device, and the watch its two handlers were installed through.
#[derive(Clone, Debug)]
pub struct Gpu {
    instance: wgpu::Instance,
    adapter: wgpu::Adapter,
    /// Makes and draws everything the viewer shows.
    pub device: wgpu::Device,
    /// Where the viewer and the interface submit their work.
    pub queue: wgpu::Queue,
    watch: DeviceWatch,
}

impl Gpu {
    /// A device of the first GPU found.
    ///
    /// # Errors
    ///
    /// [`ViewerError::NoGpu`] and [`ViewerError::Device`].
    pub fn try_new() -> Result<Self, ViewerError> {
        let instance =
            wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle().with_env());
        let adapter =
            pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
                .map_err(|_| ViewerError::NoGpu)?;
        let (device, queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))?;
        // The handlers stay the viewer's. Through the watch the interface hears of its own errors,
        // which these are not told, and of a loss.
        let watch = DeviceWatch::install(
            &device,
            |error| panic!("the viewer made a mistake: {error}"),
            |reason, message| eprintln!("the device is lost ({reason:?}): {message}"),
        );
        Ok(Self {
            instance,
            adapter,
            device,
            queue,
            watch,
        })
    }

    fn lent(&self) -> HostDevice {
        HostDevice::new(
            self.instance.clone(),
            self.adapter.clone(),
            self.device.clone(),
            self.queue.clone(),
            self.watch.clone(),
        )
    }
}

/// What one iteration of the loop did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Step {
    /// Whether the target has another picture.
    pub drew: bool,
    /// When the loop has something to do again; an input and a wake come sooner.
    pub next: NextTurn,
}

/// The application: its scene, and the interface it shows.
#[derive(Debug)]
pub struct Viewer {
    gpu: Gpu,
    ui: EmbeddedUi,
    painter: EmbeddedPainter,
    cube: Cube,
    /// What the interface's buttons set, and the viewer reads.
    controls: Controls,
    angle: f32,
    stepped: Instant,
    covered: bool,
    /// Whether the picture shows something that changed besides the interface.
    stale: bool,
}

impl Viewer {
    /// A viewer of `size` pixels that draws on `gpu`. `wake` may be called from any thread, and has
    /// the loop [step](Self::step) again.
    ///
    /// # Errors
    ///
    /// [`ViewerError::Interface`] and [`ViewerError::Paint`].
    pub fn try_new(
        gpu: Gpu,
        size: Size<i32>,
        now: Instant,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Result<Self, ViewerError> {
        let controls = Controls::default();
        let options = EmbedOptions::new(size, DevicePixelRatio::ONE, now).on_wake(wake);
        let ui = EmbeddedUi::try_new(options, Panel::new(controls.clone()))?;
        let painter =
            EmbeddedPainter::try_new(ui.link(), gpu.lent(), wgpu::TextureFormat::Rgba8Unorm)?;
        let cube = Cube::new(&gpu.device, size);
        Ok(Self {
            gpu,
            ui,
            painter,
            cube,
            controls,
            angle: 0.6,
            stepped: now,
            covered: false,
            stale: true,
        })
    }

    /// One iteration of the loop, at `now`: turns the interface, draws its frame if it has one,
    /// and draws the scene with it into `target`, a view of the viewer's size in [`FORMAT`].
    ///
    /// # Errors
    ///
    /// [`PaintError::DeviceLost`], after which the viewer is given
    /// [another device](Self::replace_device). A frame that failed otherwise is offered again, and
    /// the scene is drawn with the interface's last picture.
    pub fn step(&mut self, now: Instant, target: &wgpu::TextureView) -> Result<Step, PaintError> {
        let passed = now.saturating_duration_since(self.stepped);
        self.stepped = now;
        let turn = self.ui.turn(now);
        let mut changed = self.stale;
        if let Some(frame) = turn.frame {
            match self.painter.draw(frame) {
                Ok(DrawOutcome::New) => changed = true,
                Ok(DrawOutcome::Same) => {}
                Err(PaintError::DeviceLost) => return Err(PaintError::DeviceLost),
                Err(error) => eprintln!("the interface was not drawn: {error}"),
            }
        }
        let turning = self.controls.is_turning() && !self.covered;
        if turning {
            self.angle += TURNS_BY * passed.as_secs_f32();
            changed = true;
        }
        let drew = changed && !self.covered;
        if drew {
            self.stale = false;
            let mut encoder = (self.gpu.device)
                .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
            let (device, queue) = (&self.gpu.device, &self.gpu.queue);
            // The interface on a face of the cube is its texture, sampled as any other.
            let picture = self.painter.texture();
            (self.cube).draw(device, queue, &mut encoder, target, self.angle, picture);
            // And over the scene, one pass more.
            self.painter.composite(&mut encoder, target, FORMAT);
            queue.submit([encoder.finish()]);
        } else {
            // `composite` does it in a loop that draws.
            self.painter.release_idle();
        }
        // The scene moves by itself: the loop goes on. At rest it sleeps as long as the interface.
        let next = if turning { NextTurn::Now } else { turn.next };
        Ok(Step { drew, next })
    }

    /// Says whether the viewer's window is covered or minimised. While it is, the interface makes
    /// no frames: one that dropped them instead would be woken for each.
    pub fn set_covered(&mut self, covered: bool) {
        self.stale |= self.covered && !covered;
        self.covered = covered;
        self.ui.set_visible(!covered);
    }

    /// A press of the primary button, or its end, at `at` in the viewer's pixels, which happened at
    /// `when`. The loop steps next without a wait.
    pub fn press(&mut self, down: bool, at: Offset<f64>, when: Instant) {
        // A place that is no number is no place of the interface's.
        let Ok(position) = PointerPosition::try_new(Point::new(at.dx, at.dy)) else {
            return;
        };
        let sample = PointerSample::new(self.ui.event_time(when), position);
        let mouse = PointerSource::new(MOUSE, PointerKind::Mouse).with_role(PointerRole::Primary);
        let (button, others) = (PointerButton::PRIMARY, PointerButtons::NONE);
        let event = if down {
            PointerEvent::Down(PointerPress::new(mouse, button, others, sample))
        } else {
            PointerEvent::Up(PointerRelease::new(mouse, button, others, sample))
        };
        let _ = self.ui.input(PlatformInput::Pointer(event));
    }

    /// Draws on `gpu` from now on: the scene and the interface are made there again.
    ///
    /// # Errors
    ///
    /// Those of [`EmbeddedPainter::replace_device`].
    pub fn replace_device(&mut self, gpu: Gpu) -> Result<(), PaintError> {
        self.painter.replace_device(gpu.lent())?;
        self.cube = Cube::new(&gpu.device, self.cube.size());
        self.gpu = gpu;
        self.stale = true;
        Ok(())
    }

    /// The device the viewer draws on.
    #[must_use]
    pub fn gpu(&self) -> &Gpu {
        &self.gpu
    }
}

/// The time between two pictures of the film the binary makes.
pub const PICTURE: Duration = Duration::from_micros(16_667);

/// A target of the viewer's own where another application has its window's surface, and what is on
/// it.
#[derive(Debug)]
pub struct Canvas {
    texture: wgpu::Texture,
    /// What [`Viewer::step`] draws into.
    pub view: wgpu::TextureView,
}

impl Canvas {
    /// One of `size` pixels.
    #[must_use]
    pub fn new(gpu: &Gpu, size: Size<i32>) -> Self {
        let texture = gpu.device.create_texture(&cube::attachment(
            "canvas",
            size,
            FORMAT,
            wgpu::TextureUsages::COPY_SRC,
        ));
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        Self { texture, view }
    }

    /// Its pixels, four bytes each, from the top left.
    ///
    /// # Panics
    ///
    /// When the device is lost.
    #[must_use]
    pub fn pixels(&self, gpu: &Gpu) -> Vec<u8> {
        let (width, height) = (self.texture.width(), self.texture.height());
        let row = (width * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("canvas"),
            size: u64::from(row) * u64::from(height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder =
            (gpu.device).create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        encoder.copy_texture_to_buffer(
            self.texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row),
                    rows_per_image: None,
                },
            },
            self.texture.size(),
        );
        gpu.queue.submit([encoder.finish()]);
        buffer.map_async(wgpu::MapMode::Read, .., |mapped| {
            mapped.expect("a buffer made to be read");
        });
        gpu.device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("the device answers");
        let read = buffer.get_mapped_range(..).expect("it is mapped");
        read.chunks(row as usize)
            .flat_map(|line| &line[..(width * 4) as usize])
            .copied()
            .collect()
    }
}
