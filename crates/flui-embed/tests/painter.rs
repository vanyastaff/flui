//! What a painter makes of an interface's frames, on a device the test lends it.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

use flui_embed::{
    DeviceWatch, DrawOutcome, EmbeddedFrame, EmbeddedPainter, EngineError, HostDevice, NextTurn,
    PaintError, testing, wgpu,
};
use flui_foundation::geometry::Size;
use flui_foundation::testing::capability::Capability;
use flui_foundation::{GpuFault, ManualClock, MonotonicClock as _};
use flui_layer::TextureRegistration;
use flui_painting::paint::{Image, TextureId};
use flui_painting::styling::Color;
use flui_view::LifecycleContext;
use flui_view::prelude::*;
use flui_widgets::{Center, ColoredBox, SizedBox, Texture};

use crate::support::{Application, FRAME, Panel, SCALE};

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

/// A device of the application's, and its watch.
#[derive(Clone)]
struct Gpu {
    instance: wgpu::Instance,
    adapter: wgpu::Adapter,
    device: wgpu::Device,
    queue: wgpu::Queue,
    watch: DeviceWatch,
}

impl Gpu {
    /// On no hardware: wgpu checks, refuses and loses calls on it as on any other.
    fn checked() -> Self {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::NOOP,
            backend_options: wgpu::BackendOptions {
                noop: wgpu::NoopBackendOptions::enabled(),
                ..Default::default()
            },
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        Self::on(instance).expect("the no-op adapter")
    }

    /// On what draws here, or `None` where the test may end without it.
    fn that_draws() -> Option<Self> {
        Capability::Gpu.offered(Self::on(wgpu::Instance::new(
            wgpu::InstanceDescriptor::new_without_display_handle().with_env(),
        )))
    }

    fn on(instance: wgpu::Instance) -> Option<Self> {
        let adapter =
            pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
                .ok()?;
        let (device, queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
                .expect("the application's device");
        let watch = DeviceWatch::install(
            &device,
            |error| panic!("an error of the application's: {error}"),
            |_, _| {},
        );
        Some(Self {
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
        // Nothing here is timed, and each test has a device of its own.
        .warm_pipelines(false)
    }

    /// Has wgpu raise an error each time it runs the callbacks of finished work, until the answer
    /// drops: one of those times is the frame's own submission.
    fn faults(&self) -> Faults {
        let faults = Faults(Arc::new(AtomicBool::new(true)));
        self.raise_while(Arc::clone(&faults.0));
        faults
    }

    fn raise_while(&self, on: Arc<AtomicBool>) {
        let _submitted = self.queue.submit(std::iter::empty());
        let (device, queue) = (self.device.clone(), self.queue.clone());
        self.queue
            .on_submitted_work_done(move || raise(device, queue, on));
    }

    fn lose(&self) {
        self.device.destroy();
        let _polled = self.device.poll(wgpu::PollType::Poll);
    }
}

/// While it lives, wgpu raises errors on the device ([`Gpu::faults`]).
struct Faults(Arc<AtomicBool>);

impl Drop for Faults {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

fn raise(device: wgpu::Device, queue: wgpu::Queue, on: Arc<AtomicBool>) {
    if on.load(Ordering::SeqCst) {
        let _refused = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("refused"),
            size: 4,
            usage: wgpu::BufferUsages::empty(),
            mapped_at_creation: false,
        });
        queue
            .clone()
            .on_submitted_work_done(move || raise(device, queue, on));
    }
}

/// An application that draws the panel with a painter.
struct Drawing {
    app: Application,
    panel: Panel,
    device: Gpu,
    painter: EmbeddedPainter,
}

impl Drawing {
    fn on(device: Gpu) -> Self {
        let panel = Panel::default();
        let app = Application::new(panel.clone());
        let painter = EmbeddedPainter::try_new(app.ui.link(), device.lent(), FORMAT)
            .expect("a device the engine draws on");
        Self {
            app,
            panel,
            device,
            painter,
        }
    }

    /// Draws every frame until nothing is due, with no time passed, and gives what each did.
    fn settle(&mut self) -> Vec<DrawOutcome> {
        let mut draw_outcomes = Vec::new();
        for _ in 0..10 {
            let turn = self.app.turn();
            let Some(frame) = turn.frame else {
                assert_ne!(turn.next, NextTurn::Now);
                return draw_outcomes;
            };
            draw_outcomes.push(self.painter.draw(frame).expect("the frame is drawn"));
        }
        panic!("the interface did not come to rest in ten turns");
    }

    /// Widens the panel, or brings it back, and gives the first frame that shows a new width.
    fn widens(&mut self) -> EmbeddedFrame {
        self.panel.toggle();
        self.next_frame()
    }

    /// The next frame, with the time of a frame passed before each turn.
    fn next_frame(&mut self) -> EmbeddedFrame {
        (0..4)
            .find_map(|_| self.app.turn_after(FRAME).frame)
            .expect("the panel moves within four frames")
    }

    /// Lets the panel come to its width, drawing every frame.
    fn comes_to_rest(&mut self) {
        for _ in 0..20 {
            if let Some(frame) = self.app.turn_after(FRAME).frame {
                self.painter.draw(frame).expect("the frame is drawn");
            }
        }
        assert_eq!(self.app.turn().next, NextTurn::WhenWoken);
    }

    /// Whether the frame drawn last was drawn whole.
    fn was_whole(&self) -> bool {
        testing::counters(&self.painter)
            .expect("a frame was drawn")
            .region_passes
            == 0
    }

    fn texture(&self) -> Option<wgpu::TextureView> {
        self.painter.texture().cloned()
    }
}

/// The first frame makes the texture, of the interface's size; one that moves a part of the
/// interface draws that part alone, into the same texture.
#[test]
fn a_change_draws_its_damage_alone() {
    let mut it = Drawing::on(Gpu::checked());
    assert!(it.texture().is_none(), "nothing is drawn yet");
    assert_eq!(it.settle(), [DrawOutcome::New]);
    assert!(it.was_whole());
    let first = it.texture().expect("a texture");
    assert_eq!(
        (first.texture().width(), first.texture().height()),
        (400, 300)
    );

    let frame = it.widens();
    let mut draw_outcomes = vec![(
        it.painter.draw(frame).expect("the frame is drawn"),
        it.was_whole(),
    )];
    for _ in 0..3 {
        let frame = it.next_frame();
        draw_outcomes.push((
            it.painter.draw(frame).expect("the frame is drawn"),
            it.was_whole(),
        ));
    }
    assert_eq!(
        draw_outcomes,
        [(DrawOutcome::New, false); 4],
        "the panel alone is drawn again"
    );
    assert_eq!(it.texture(), Some(first));
}

/// A frame the device refused leaves the texture lent, and the interface offers the picture again
/// at once, which is drawn whole.
#[test]
fn a_fault_is_drawn_over_whole_and_the_texture_stays_lent() {
    let mut it = Drawing::on(Gpu::checked());
    it.settle();
    let first = it.texture();
    let frame = it.widens();
    let faults = it.device.faults();
    let answer = it.painter.draw(frame);
    drop(faults);
    assert!(
        matches!(answer, Err(PaintError::Fault(GpuFault::Validation))),
        "{answer:?}"
    );
    assert_eq!(it.texture(), first);

    let frame = it.app.turn().frame.expect("the picture is offered again");
    assert_eq!(
        it.painter.draw(frame).expect("it is drawn"),
        DrawOutcome::New
    );
    assert!(it.was_whole());
    assert_eq!(it.texture(), first);
}

/// The texture of the size before stands until a frame of the new one is drawn without a fault.
#[test]
fn a_resize_that_faults_keeps_the_old_texture() {
    let mut it = Drawing::on(Gpu::checked());
    it.settle();
    let first = it.texture();
    it.app
        .ui
        .resize(Size::new(500, 200), SCALE)
        .expect("the size has an area");
    let frame = it.app.turn().frame.expect("a frame of the new size");
    assert_eq!(it.texture(), first);
    let faults = it.device.faults();
    assert!(matches!(it.painter.draw(frame), Err(PaintError::Fault(_))));
    drop(faults);
    assert_eq!(it.texture(), first);

    it.settle();
    let second = it.texture().expect("a texture");
    assert_eq!(
        (second.texture().width(), second.texture().height()),
        (500, 200)
    );
}

/// The painter keeps the binding of the texture it laid over a target for the next pass, and lets it
/// go with the frame that replaces the texture, whether a pass comes or not.
#[test]
fn a_replaced_texture_is_not_kept_for_a_pass() {
    let mut it = Drawing::on(Gpu::checked());
    it.settle();
    let _ = laid_over(&it.device, &mut it.painter, FORMAT, wgpu::Color::BLACK);
    let first = it.texture();
    assert_eq!(testing::bound_texture(&it.painter), first.as_ref());
    it.app
        .ui
        .resize(Size::new(500, 200), SCALE)
        .expect("the size has an area");
    it.settle();
    assert_ne!(it.texture(), first);
    assert_eq!(testing::bound_texture(&it.painter), None);
}

/// A size past the device's limit is refused by name and asked for no more; the next size is drawn.
#[test]
fn a_size_the_device_refuses_waits_for_another() {
    let mut it = Drawing::on(Gpu::checked());
    it.settle();
    let first = it.texture();
    let past =
        i32::try_from(it.device.device.limits().max_texture_dimension_2d).expect("a side") + 1;
    it.app
        .ui
        .resize(Size::new(past, 10), SCALE)
        .expect("the size has an area");
    let frame = it.app.turn().frame.expect("a frame of the new size");
    let answer = it.painter.draw(frame);
    assert!(
        matches!(
            answer,
            Err(PaintError::Engine(EngineError::InvalidTargetSize { .. }))
        ),
        "{answer:?}"
    );
    let turn = it.app.turn_after(Duration::from_secs(5));
    assert!(turn.frame.is_none(), "it would be refused again");
    assert_eq!(turn.next, NextTurn::WhenWoken);
    assert_eq!(it.texture(), first);

    // What changes at that size is refused by name too, and leaves the loop its sleep.
    let frame = it.widens();
    let answer = it.painter.draw(frame);
    assert!(
        matches!(
            answer,
            Err(PaintError::Engine(EngineError::InvalidTargetSize { .. }))
        ),
        "{answer:?}"
    );
    for _ in 0..20 {
        it.app
            .turn_after(FRAME)
            .frame
            .map(|frame| it.painter.draw(frame).expect_err("refused"));
    }
    assert_eq!(it.app.turn().next, NextTurn::WhenWoken);

    it.app
        .ui
        .resize(Size::new(200, 100), SCALE)
        .expect("the size has an area");
    assert_eq!(it.settle(), [DrawOutcome::New]);
    assert_eq!(it.texture().expect("a texture").texture().width(), 200);
}

/// What a frame left out is drawn by an interface at rest, whole, with no time passed.
#[test]
fn what_a_frame_left_out_is_drawn_at_rest() {
    let mut it = Drawing::on(Gpu::checked());
    it.settle();
    let frame = it.widens();
    testing::leave_something_out(&mut it.painter);
    it.painter.draw(frame).expect("the frame is drawn");
    let frame = it.app.turn().frame.expect("the picture is asked for again");
    it.painter.draw(frame).expect("it is drawn");
    assert!(it.was_whole());
    it.comes_to_rest();
}

/// A new image of a texture redraws its box alone, over a scene that did not change, and a painter
/// made again has the image too.
#[test]
fn a_texture_is_drawn_alone_and_again_by_the_next_painter() {
    let film = Film::default();
    let mut app = Application::new(film.clone());
    let device = Gpu::checked();
    let mut painter = EmbeddedPainter::try_new(app.ui.link(), device.lent(), FORMAT)
        .expect("a device the engine draws on");
    let draws = |app: &mut Application, painter: &mut EmbeddedPainter| {
        let mut passes = Vec::new();
        while let Some(frame) = app.turn().frame {
            if painter.draw(frame).expect("the frame is drawn") == DrawOutcome::New {
                passes.push(testing::counters(painter).expect("counted").region_passes);
            }
        }
        passes
    };
    assert_eq!(draws(&mut app, &mut painter), [0], "whole at first");
    for side in [2, 4] {
        film.shows(side);
        assert_eq!(draws(&mut app, &mut painter), [1], "the box alone");
        assert_eq!(draws(&mut app, &mut painter), Vec::<u64>::new());
    }

    let mut again = EmbeddedPainter::try_new(app.ui.link(), device.lent(), FORMAT)
        .expect("a device the engine draws on");
    assert_eq!(draws(&mut app, &mut again), [0]);
}

/// A view of a texture the test gives images to.
#[derive(Clone, Default, StatefulView)]
struct Film {
    shown: Rc<RefCell<Option<TextureRegistration>>>,
}

impl Film {
    fn shows(&self, side: u32) {
        let shown = self.shown.borrow();
        let shown = shown.as_ref().expect("the view is built");
        shown.submit_frame(Image::solid_color(side, side, Color::RED));
    }
}

struct FilmState(TextureId);

impl StatefulView for Film {
    type State = FilmState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> FilmState {
        let registry = ctx.texture_registry().expect("an interface has textures");
        let shown = registry.register().expect("an id");
        let id = shown.id();
        self.shown.replace(Some(shown));
        FilmState(id)
    }
}

impl ViewState<Film> for FilmState {
    fn build(&self, _: &Film, _: &dyn BuildContext) -> impl IntoView {
        Center::new().child(SizedBox::new(40.0, 40.0).child(Texture::new(self.0)))
    }
}

/// The engine gives back what it keeps between frames once the interface was at rest for a while,
/// as the application composites on.
#[test]
fn an_interface_at_rest_gives_back_what_the_engine_kept() {
    let device = Gpu::checked();
    let mut app = Application::new(Panel::default());
    let clock = ManualClock::new();
    let mut painter = testing::painter_on_clock(app.ui.link(), device.lent(), FORMAT, &clock)
        .expect("a device the engine draws on");
    let frame = app.turn().frame.expect("the first frame");
    painter.draw(frame).expect("it is drawn");
    let due = testing::idle_release_at(&painter).expect("the engine drew");
    painter.release_idle();
    assert!(testing::idle_release_at(&painter).is_some(), "not yet");
    clock.advance(due.duration_since(clock.now()));
    painter.release_idle();
    assert_eq!(testing::idle_release_at(&painter), None);
}

/// A painter made again holds nothing, so an interface at rest answers it with the whole picture.
#[test]
fn a_painter_made_again_draws_the_whole_interface() {
    let mut it = Drawing::on(Gpu::checked());
    it.settle();
    it.app.take_wakes();
    let link = it.app.ui.link();
    assert_eq!(it.app.take_wakes(), 1);
    it.painter = EmbeddedPainter::try_new(link, it.device.lent(), FORMAT).expect("the same device");
    assert!(it.texture().is_none());
    assert_eq!(it.settle(), [DrawOutcome::New]);
    assert!(it.was_whole());
    assert!(it.texture().is_some());
}

/// A painter whose link is not the newest draws nothing, and the frame it was given goes to the
/// one whose link is; nor does a painter draw another interface's frame.
#[test]
fn a_painter_with_an_older_link_draws_nothing() {
    let mut it = Drawing::on(Gpu::checked());
    it.settle();
    let stood = it.texture();
    let (older, newer) = (it.app.ui.link(), it.app.ui.link());
    let refused = EmbeddedPainter::try_new(older, it.device.lent(), FORMAT);
    assert!(matches!(refused, Err(PaintError::Unlinked)));

    let mut painter = EmbeddedPainter::try_new(newer, it.device.lent(), FORMAT)
        .expect("two painters on one device");
    let frame = it.app.turn().frame.expect("the whole interface");
    assert!(matches!(it.painter.draw(frame), Err(PaintError::Unlinked)));
    assert_eq!(it.texture(), stood);
    let refused = it.painter.replace_device(it.device.lent());
    assert!(matches!(refused, Err(PaintError::Unlinked)));

    let mut other = Application::new(Panel::default());
    let foreign = other.turn().frame.expect("another interface");
    assert!(matches!(painter.draw(foreign), Err(PaintError::Unlinked)));

    it.painter = painter;
    assert_eq!(it.settle(), [DrawOutcome::New]);
}

/// Of two frames alive the older, drawn last, does not take the picture back.
#[test]
fn a_frame_older_than_the_picture_is_let_go() {
    let mut it = Drawing::on(Gpu::checked());
    it.settle();
    let older = it.widens();
    let newer = it.next_frame();
    assert_eq!(it.painter.draw(newer).expect("the newer"), DrawOutcome::New);
    assert_eq!(
        it.painter.draw(older).expect("the older"),
        DrawOutcome::Same
    );
    // The panel comes to rest all the same.
    it.comes_to_rest();
}

/// The interface is drawn whole on the device that follows a lost one, at rest, and where the loss
/// failed a frame whose retry waits for a time that stands still.
#[test]
fn a_replaced_device_redraws_an_interface_at_rest_with_its_time_stopped() {
    let mut it = Drawing::on(Gpu::checked());
    it.settle();
    for failed_a_frame in [false, true] {
        it.device.lose();
        if failed_a_frame {
            let frame = it.widens();
            assert!(matches!(
                it.painter.draw(frame),
                Err(PaintError::DeviceLost)
            ));
            let turn = it.app.turn();
            assert!(turn.frame.is_none(), "the retry waits");
            assert!(matches!(turn.next, NextTurn::At(_)), "{:?}", turn.next);
        }
        let refused = it.painter.replace_device(it.device.lent());
        assert!(matches!(refused, Err(PaintError::DeviceLost)));

        it.device = Gpu::checked();
        it.painter
            .replace_device(it.device.lent())
            .expect("a device the engine draws on");
        assert!(it.texture().is_none(), "nothing is drawn on it yet");
        let frame = it.app.turn().frame.expect("the picture is owed whole");
        assert_eq!(
            it.painter.draw(frame).expect("it is drawn"),
            DrawOutcome::New
        );
        assert!(it.was_whole());
        assert!(it.texture().is_some());
        it.comes_to_rest();
    }
}

/// A device whose error handler was replaced draws nothing, and says so.
#[test]
fn a_displaced_watch_is_named() {
    let mut it = Drawing::on(Gpu::checked());
    let frame = it.app.turn().frame.expect("the whole interface");
    it.device.device.on_uncaptured_error(Arc::new(|_| {}));
    let answer = it.painter.draw(frame);
    assert!(
        matches!(
            answer,
            Err(PaintError::Engine(EngineError::GpuErrorHandlerReplaced))
        ),
        "{answer:?}"
    );
}

/// A format the engine does not draw in is refused when the painter is made.
#[test]
fn a_format_the_engine_does_not_draw_in_is_refused() {
    // An sRGB format would encode the engine's colours a second time.
    for format in [
        wgpu::TextureFormat::R8Unorm,
        wgpu::TextureFormat::Rgba8UnormSrgb,
    ] {
        let app = Application::new(Panel::default());
        let refused = EmbeddedPainter::try_new(app.ui.link(), Gpu::checked().lent(), format);
        assert!(
            matches!(
                refused,
                Err(PaintError::Engine(EngineError::InvalidRenderTarget { .. }))
            ),
            "{format:?}"
        );
    }
}

/// What `painter` lays over a target of `format` cleared to `ground`, by the place of a pixel.
#[expect(
    clippy::disallowed_methods,
    reason = "the pass is the application's, which has no engine to ask"
)]
fn laid_over(
    gpu: &Gpu,
    painter: &mut EmbeddedPainter,
    format: wgpu::TextureFormat,
    ground: wgpu::Color,
) -> impl Fn(usize, usize) -> [u8; 4] {
    let target = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("the application's"),
        size: wgpu::Extent3d {
            width: 400,
            height: 300,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let view = target.create_view(&wgpu::TextureViewDescriptor::default());
    let mut encoder =
        (gpu.device).create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    drop(encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: &view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(ground),
                store: wgpu::StoreOp::Store,
            },
        })],
        ..wgpu::RenderPassDescriptor::default()
    }));
    painter.composite(&mut encoder, &view, format);

    // 400 pixels take 1600 bytes, and a row of the copy a multiple of 256.
    const ROW: u32 = 1792;
    let copied = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("the pixels"),
        size: u64::from(ROW) * 300,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    encoder.copy_texture_to_buffer(
        target.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &copied,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(ROW),
                rows_per_image: None,
            },
        },
        target.size(),
    );
    gpu.queue.submit([encoder.finish()]);
    copied.slice(..).map_async(wgpu::MapMode::Read, |mapped| {
        mapped.expect("the pixels are mapped");
    });
    (gpu.device)
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("the copy ends");
    let pixels = (copied.slice(..).get_mapped_range())
        .expect("the pixels")
        .to_vec();
    move |x, y| {
        let at = y * ROW as usize + x * 4;
        std::array::from_fn(|channel| pixels[at + channel])
    }
}

/// The panel lies over what the application drew, which shows wherever the interface draws nothing.
#[test]
fn an_interface_lies_over_what_the_application_drew() {
    let Some(gpu) = Gpu::that_draws() else {
        return;
    };
    let mut it = Drawing::on(gpu.clone());
    it.settle();
    let pixel = laid_over(&gpu, &mut it.painter, FORMAT, wgpu::Color::BLUE);
    assert_eq!(pixel(50, 50), [255, 0, 0, 255], "the panel");
    assert_eq!(pixel(99, 99), [255, 0, 0, 255], "its last pixel");
    assert_eq!(pixel(100, 50), [0, 0, 255, 255], "beside it");
    assert_eq!(pixel(300, 200), [0, 0, 255, 255], "far from it");
}

/// A target that encodes what it stores shows the colours the widgets name, as one that does not;
/// what is translucent blends there as light does.
#[test]
fn a_colour_is_the_one_a_widget_names_on_every_target() {
    let Some(gpu) = Gpu::that_draws() else {
        return;
    };
    let near = |got: [u8; 4], wanted: [u8; 4]| {
        assert!(
            (got.iter().zip(wanted)).all(|(got, wanted)| got.abs_diff(wanted) <= 1),
            "{got:?} is not {wanted:?}"
        );
    };
    let half_a_light = |channel: u8| {
        let light = (f32::from(channel) / 255.0 + 0.055) / 1.055;
        let half = light.powf(2.4) * (128.0 / 255.0);
        ((1.055 * half.powf(1.0 / 2.4) - 0.055) * 255.0).round() as u8
    };
    let colour = [46, 92, 184];
    let [r, g, b] = colour;
    for (alpha, encoded, light) in [
        (255, [r, g, b, 255], [r, g, b, 255]),
        (
            128,
            [r / 2, g / 2, b / 2, 255],
            [half_a_light(r), half_a_light(g), half_a_light(b), 255],
        ),
    ] {
        let mut app = Application::new(
            ColoredBox::new(Color::rgba(r, g, b, alpha)).child(SizedBox::expand()),
        );
        let mut painter =
            EmbeddedPainter::try_new(app.ui.link(), gpu.lent(), FORMAT).expect("a painter");
        let frame = app.turn().frame.expect("the first frame");
        painter.draw(frame).expect("it is drawn");
        for (format, wanted) in [
            (wgpu::TextureFormat::Rgba8Unorm, encoded),
            (wgpu::TextureFormat::Rgba8UnormSrgb, light),
        ] {
            let pixel = laid_over(&gpu, &mut painter, format, wgpu::Color::BLACK);
            near(pixel(200, 150), wanted);
        }
    }
}
