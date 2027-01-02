//! Frames presented to a real surface and read back from what shows them.
//!
//! Each case opens a window on an X server of its own (Xvfb), over which the graphics driver
//! presents from a swap chain of its own, and compares what the server shows with the headless
//! capture of the same scene. The slot tests on wgpu's no-op backend hold what a frame asks of its
//! surface; these hold that the surface shows it.
//!
//! Without Xvfb or an adapter each ends as `flui_foundation::testing::capability` says.

mod x11;

use std::{rc::Rc, sync::Arc, time::Instant};

use flui_engine::{
    Error, GpuContext, HeadlessRenderer, RasterExecutor, RasterSender,
    executor::{
        FrameStatus, RasterCommand, RasterOutcome, SendOutcome, SlotChange, SlotConfig,
        SlotFailure, SlotId, SlotTarget,
    },
};
use flui_foundation::testing::capability::Capability;
use flui_foundation::{
    FrameEpoch, FrameStamp, PresentationAddress, PresentationId, SurfaceGeneration, SystemClock,
    UiRuntimeId,
    geometry::{DeviceSize, Point, Rect},
};
use flui_layer::{
    DamageRect, DamageRegion, FullReason, Region, Scene, SceneBuilder, SceneSnapshot,
};
use flui_painting::{Canvas, paint::Paint, styling::Color};
use flui_platform::{DisplayConnection, SurfaceTarget};

use x11::{BLANK, Picture, UNWOUND, Window};

/// A window the engine presents to, and the headless renderer its frames are compared with.
struct PresentedWindow {
    executor: RasterExecutor<GpuContext>,
    sender: RasterSender,
    slot: SlotId,
    generation: SurfaceGeneration,
    epoch: FrameEpoch,
    size: (u16, u16),
    headless: HeadlessRenderer,
    window: Arc<Window>,
}

impl PresentedWindow {
    /// A window of `size` with a slot of the same size. `None` where the test may end without Xvfb
    /// or an adapter.
    fn open(size: (u16, u16)) -> Option<Self> {
        let (window, display) = Window::open(size)?;
        let made = pollster::block_on(GpuContext::bootstrap(
            display as Arc<dyn DisplayConnection>,
            Some(Arc::clone(&window) as Arc<dyn SurfaceTarget>),
        ));
        let made = match made {
            Ok(made) => made,
            Err(error @ Error::NoSupportedGpu { .. }) => return Capability::Gpu.tried(Err(error)),
            Err(error) => panic!("the GPU context over the window: {error}"),
        };
        let headless = pollster::block_on(HeadlessRenderer::try_new())
            .expect("the adapter that presents also draws offscreen");
        let surface = made.first_surface.expect("the window's surface was made");
        let (executor, sender) =
            RasterExecutor::new(made.context, Rc::new(SystemClock), || {}, || {});
        let slot = sender.mint_slot().expect("a slot id is left");
        let attach = RasterCommand::Attach {
            slot,
            address: address(),
            target: SlotTarget::Window(surface),
            config: SlotConfig::new(),
        };
        let attached = sender.send(attach).expect("the attach is accepted");
        assert_eq!(attached, SendOutcome::Unconfigured);
        let mut presented_window = Self {
            executor,
            sender,
            slot,
            generation: SurfaceGeneration::ZERO,
            epoch: FrameEpoch::ZERO,
            size,
            headless,
            window,
        };
        presented_window.size_slot(size);
        Some(presented_window)
    }

    /// Tell the slot that its window is `size` now.
    fn size_slot(&mut self, size: (u16, u16)) {
        let change = SlotChange::Size(DeviceSize::new(size.0.into(), size.1.into()));
        let told = (self.sender)
            .send(RasterCommand::Configure {
                slot: self.slot,
                change,
            })
            .expect("the size is accepted");
        let SendOutcome::Configured(generation) = told else {
            panic!("a size configures a window's slot, not {told:?}");
        };
        self.generation = generation;
        self.size = size;
    }

    /// Hand `scene` to the slot and run the executor's turn: what became of the frame.
    fn frame(&mut self, scene: Scene, damage: DamageRegion) -> RasterOutcome {
        self.epoch = self.epoch.next();
        let stamp = FrameStamp::new(address(), self.epoch, self.generation);
        let snapshot = SceneSnapshot::new(stamp, damage, scene);
        let sent = (self.sender).send(RasterCommand::Frame {
            slot: self.slot,
            snapshot,
        });
        assert_eq!(sent.expect("the frame is accepted"), SendOutcome::Accepted);
        let _ = self.executor.step();
        let mut settled = Vec::new();
        self.sender.drain_outcomes(self.slot, &mut settled);
        assert_eq!(settled.len(), 1, "one frame, one settlement: {settled:?}");
        settled.remove(0)
    }

    /// [`PresentedWindow::frame`] of `scene`, whose host panics once it is drawn and before it is
    /// presented.
    fn frame_its_host_unwinds(&mut self, scene: Scene) -> RasterOutcome {
        self.window.unwind_next_present();
        let settled = self.frame(scene, FIRST);
        let failure = self.sender.take_failure(self.slot);
        let Some(SlotFailure::Panicked(payload)) = failure else {
            panic!("a frame that unwinds is {settled:?} with the panic, not {failure:?}");
        };
        assert_eq!(payload.text(), Some(UNWOUND));
        settled
    }

    /// The headless capture of `scene` at the window's size.
    fn capture(&self, scene: &Scene) -> Picture {
        let size = (self.size.0.into(), self.size.1.into());
        let rgba = (self.headless.render_scene(scene, size)).expect("the capture is drawn");
        Picture::from_rgba(size, &rgba)
    }
}

fn address() -> PresentationAddress {
    PresentationAddress {
        ui_runtime_id: UiRuntimeId::new(1),
        presentation_id: PresentationId::new(1),
    }
}

const FIRST: DamageRegion = DamageRegion::Full(FullReason::FirstFrame);

/// Where the picture of [`scene`] differs from step to step.
const MOVING: Rect<f64> = Rect::from_ltrb(8.0, 40.0, 24.0, 56.0);

fn moving(size: (u16, u16)) -> DamageRegion {
    let rect = DamageRect::try_covering(MOVING, (size.0.into(), size.1.into()))
        .expect("a finite rect")
        .expect("a rect on the surface");
    DamageRegion::Region(Region::new(rect))
}

/// A picture no turn, mirror or exchange of channels leaves alone: a dark ground, a red box at the
/// top left, a blue one at the top right, a half transparent white circle over an edge, and in
/// [`MOVING`] a box whose colour is `step`'s.
fn scene(size: (u16, u16), step: u8) -> Scene {
    let (width, height) = (f64::from(size.0), f64::from(size.1));
    let mut canvas = Canvas::new();
    let mut fill = |rect, color| canvas.draw_rect(rect, &Paint::fill(color));
    fill(
        Rect::from_xywh(0.0, 0.0, width, height),
        Color::rgb(16, 48, 32),
    );
    fill(
        Rect::from_ltrb(4.0, 4.0, 28.0, 12.0),
        Color::rgb(200, 40, 24),
    );
    fill(
        Rect::from_ltrb(width - 20.0, 4.0, width - 4.0, 28.0),
        Color::rgb(24, 64, 220),
    );
    fill(MOVING, Color::rgb(60 + 40 * step, 220, 90));
    canvas.draw_circle(
        Point::new(width - 20.0, 28.0),
        9.5,
        &Paint::fill(Color::rgba(255, 255, 255, 128)),
    );
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    builder.build()
}

/// What a window shows after each frame is the headless capture of its scene, through more frames
/// than a swap chain has images. The first is drawn whole, the last three redraw their one changed
/// part in the retained image (ADR-0464), and the second has that image where the surface cannot be
/// read, as on GL, or draws it whole. The window hears of a present, with the frame's stamp, while
/// it still shows the frame before.
#[test]
fn a_window_shows_each_frame_it_presents_after_it_is_told_of_it() {
    let size = (96, 64);
    let Some(mut presented_window) = PresentedWindow::open(size) else {
        return;
    };
    presented_window.window.listen();
    let mut before = Picture::all((96, 64), BLANK);
    for step in 0..5 {
        let scene = scene(size, step);
        let picture = presented_window.capture(&scene);
        let damage = if step == 0 { FIRST } else { moving(size) };
        let settled = presented_window.frame(scene, damage);
        assert_eq!(settled.status, FrameStatus::Presented, "{settled:?}");
        let counters = settled.counters.expect("a presented frame has counters");
        if step != 1 {
            assert_eq!(counters.region_passes, u64::from(step > 1), "frame {step}");
        }
        presented_window.window.shows(&picture);
        let announced = presented_window.window.take_announced();
        let [present] = &announced[..] else {
            panic!("frame {step} is announced once: {announced:?}");
        };
        let stamp = FrameStamp::new(
            address(),
            presented_window.epoch,
            presented_window.generation,
        );
        assert_eq!(present.frame, Some(stamp));
        assert_eq!(
            present.shown.first_difference(&before),
            None,
            "frame {step} is announced before it is presented"
        );
        before = picture;
    }
}

/// A window made larger, and then smaller, is presented a frame of its old size first, as one whose
/// user drags its edge is, and shows the frame after it whole at the new size.
#[test]
fn a_resized_window_shows_its_next_frame_at_the_new_size() {
    let mut size = (96, 64);
    let Some(mut presented_window) = PresentedWindow::open(size) else {
        return;
    };
    for next in [(150, 90), (64, 72)] {
        let settled = presented_window.frame(scene(size, 0), FIRST);
        assert_eq!(settled.status, FrameStatus::Presented, "{settled:?}");
        presented_window.window.resize(next);
        let settled = presented_window.frame(scene(size, 1), moving(size));
        assert_eq!(settled.status, FrameStatus::Presented, "{settled:?}");
        presented_window.size_slot(next);
        let scene = scene(next, 2);
        let picture = presented_window.capture(&scene);
        let settled = presented_window.frame(scene, FIRST);
        assert_eq!(settled.status, FrameStatus::Presented, "{settled:?}");
        presented_window.window.shows(&picture);
        size = next;
    }
}

/// The time the GPU took for a presented frame arrives while later frames are drawn, names the
/// frame, and is no longer than the frames took together (ADR-0388).
#[test]
fn a_presented_frame_is_timed_on_the_gpu() {
    let size = (96, 64);
    let Some(mut presented_window) = PresentedWindow::open(size) else {
        return;
    };
    let started = Instant::now();
    let mut times = Vec::new();
    let mut presented = Vec::new();
    while times.is_empty() && presented.len() < 32 {
        let settled = presented_window.frame(scene(size, 0), FIRST);
        assert_eq!(settled.status, FrameStatus::Presented, "{settled:?}");
        presented.push(settled.epoch);
        presented_window
            .sender
            .drain_gpu_times(presented_window.slot, &mut times);
    }
    let Some(first) = Capability::Gpu.tried(times.first().ok_or("the device times no frame"))
    else {
        return;
    };
    assert_eq!(
        first.epoch, presented[0],
        "the first frame is the first timed"
    );
    assert!(!first.gpu.is_zero(), "{first:?}");
    assert!(first.gpu <= started.elapsed(), "{first:?}");
}

/// Enough layers one inside another that the engine refuses the frame, once it has the image it
/// was to draw into.
fn too_deep(size: (u16, u16)) -> Scene {
    let mut builder = SceneBuilder::new();
    for _ in 0..70 {
        builder.push_opacity(0.5);
    }
    let mut canvas = Canvas::new();
    let all = Rect::from_xywh(0.0, 0.0, f64::from(size.0), f64::from(size.1));
    canvas.draw_rect(all, &Paint::fill(Color::rgb(200, 0, 0)));
    builder.add_picture(canvas.finish());
    for _ in 0..70 {
        builder.pop();
    }
    builder.build()
}

/// A frame that fails with the image it was to draw into in hand, refused or unwound by its host,
/// costs the window no image: more of them than a swap chain has images leave the window what it
/// showed and present the next frame, and a window resized after such a frame is presented at its
/// new size.
#[test]
fn a_window_is_presented_to_after_any_number_of_frames_that_failed() {
    let mut size = (96, 64);
    let Some(mut presented_window) = PresentedWindow::open(size) else {
        return;
    };
    for next in [size, (150, 90), (64, 72)] {
        if next != size {
            presented_window.window.resize(next);
            presented_window.size_slot(next);
            size = next;
        }
        let good = scene(size, 0);
        let picture = presented_window.capture(&good);
        let settled = presented_window.frame(good, FIRST);
        assert_eq!(settled.status, FrameStatus::Presented, "{settled:?}");
        presented_window.window.shows(&picture);
        for _ in 0..6 {
            let settled = presented_window.frame(too_deep(size), FIRST);
            assert_eq!(settled.status, FrameStatus::Failed, "{settled:?}");
            let settled = presented_window.frame_its_host_unwinds(scene(size, 1));
            assert_eq!(settled.status, FrameStatus::Retry, "{settled:?}");
        }
        presented_window.window.shows(&picture);
        let good = scene(size, 2);
        let picture = presented_window.capture(&good);
        let settled = presented_window.frame(good, FIRST);
        assert_eq!(settled.status, FrameStatus::Presented, "{settled:?}");
        presented_window.window.shows(&picture);
        let settled = presented_window.frame(too_deep(size), FIRST);
        assert_eq!(settled.status, FrameStatus::Failed, "{settled:?}");
    }
}
