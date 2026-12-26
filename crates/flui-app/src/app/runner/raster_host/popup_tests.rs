//! The surfaces of a window's popups (ADR-0536 §5): what the frames of the window, a surface that
//! comes or goes and a frame that is not shown ask of the slot that draws a popup's page.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use flui_engine::RasterPlacement;
use flui_engine::executor::{PresentOutcome, SlotId};
use flui_engine::testing::{FakeWindow, ScriptedAnswer, ScriptedSlots, SlotCall};
use flui_foundation::geometry::{DevicePixelRatio, DeviceSize, Rect};
use flui_foundation::panic::discard_payload;
use flui_foundation::{FrameEpoch, IdMint, PopupId, RenderId, SurfaceGeneration};
use flui_layer::{
    BoundaryContent, Chunk, ContentBuilder, PopupLayer, SceneOp, SceneOwner, SurfaceKey,
};
use flui_platform::popup::{PopupSurface, PopupSurfaceChange};
use flui_runtime::sink::SubmitVerdict;
use web_time::Instant;

use super::tests::{SIZE, THREAD_WAIT, address, attach_window, threaded_host};
use super::{RasterFactory, SharedRasterHost};

/// A window that shows a menu, over an executor whose calls a test reads.
struct Menu {
    shared: SharedRasterHost,
    slots: ScriptedSlots,
    window: SlotId,
    owner: SceneOwner,
    popup: PopupId,
    epoch: FrameEpoch,
    /// What the window and the page record: their widths.
    widths: [f64; 2],
    now: Instant,
}

impl Menu {
    /// Over an inline executor, before the window's first frame.
    fn open() -> Self {
        let slots = ScriptedSlots::new();
        let shared = SharedRasterHost::new(
            RasterFactory::Scripted(slots.clone()),
            RasterPlacement::Inline,
        );
        attach_window(&shared, address());
        Self::over(shared, slots)
    }

    fn over(shared: SharedRasterHost, slots: ScriptedSlots) -> Self {
        let window = slots.attach_configs()[0].0;
        Self {
            shared,
            slots,
            window,
            owner: SceneOwner::new(),
            popup: IdMint::new().next().expect("a fresh mint issues"),
            epoch: FrameEpoch::ZERO,
            widths: [40.0, 20.0],
            now: Instant::now(),
        }
    }

    /// The window's frame, drawn as its slot does, and what it settled.
    fn frame(&mut self) -> SubmitVerdict {
        {
            let mut writer = self.owner.writer();
            let mut content = BoundaryContent::builder();
            let mut record = |content: &mut ContentBuilder, of: usize, width: f64| {
                let mut canvas = flui_painting::Canvas::new();
                let paint = flui_painting::paint::Paint::fill(flui_painting::styling::Color::RED);
                canvas.draw_rect(Rect::from_xywh(0.0, 0.0, width, 10.0), &paint);
                let version = writer.next_content_version().expect("a version");
                let owner = RenderId::new(of);
                content.chunk(Arc::new(Chunk::new(owner, 0, version, canvas.finish())));
            };
            record(&mut content, 1, self.widths[0]);
            let page = Rect::from_xywh(0.0, 0.0, 60.0, 30.0);
            content.push_effect(PopupLayer::new(self.popup, page), RenderId::new(2), 0);
            record(&mut content, 3, self.widths[1]);
            content.pop_effect();
            let root = writer.current().root();
            writer.push(SceneOp::Publish {
                node: root,
                content: Arc::new(content.finish()),
            });
        }
        let surface = SurfaceKey {
            size: SIZE,
            generation: SurfaceGeneration::ZERO,
        };
        self.owner.apply(surface).expect("the scene applies");
        self.epoch = self.epoch.next();
        let (epoch, publication, now) = (self.epoch, self.owner.publication(), self.now);
        let shared = self.shared.clone();
        let submit = |host: &mut super::RasterHost| {
            let verdict = host.submit(address(), SIZE, epoch, publication);
            host.draw_popups(address(), now);
            verdict
        };
        shared.try_with(submit).expect("the host is idle")
    }

    /// A frame the window has nothing new for, `after` the last.
    fn wake(&mut self, after: Duration) {
        self.now += after;
        let now = self.now;
        let draw = |host: &mut super::RasterHost| host.draw_popups(address(), now);
        self.shared.try_with(draw).expect("the host is idle");
    }

    fn surface(width: i32) -> PopupSurfaceChange {
        let size = DeviceSize::new(width, 30);
        let target = Arc::new(FakeWindow::new(1));
        PopupSurfaceChange::Shown(PopupSurface::new(target, size, DevicePixelRatio::ONE))
    }

    fn change(&self, change: PopupSurfaceChange) {
        self.shared.change_popup(address(), self.popup, change);
    }

    /// The renders so far: `true` for one of the page.
    fn drawn(&self) -> Vec<bool> {
        let renders = self.slots.renders().into_iter();
        renders.map(|(slot, _)| slot != self.window).collect()
    }

    fn detached(&self) -> Vec<SlotId> {
        let calls = self.slots.calls().into_iter();
        let detached = calls.filter_map(|call| {
            if let SlotCall::Detach(slot) = call {
                Some(slot)
            } else {
                None
            }
        });
        detached.collect()
    }

    /// When the page is drawn again, from now on.
    fn retry(&self) -> Option<Duration> {
        let read = |host: &super::RasterHost| host.window_deadline(address());
        let due = self.shared.try_read(read).expect("the host is idle")?;
        Some(due.saturating_duration_since(self.now))
    }
}

/// The page is drawn once for each change of it, after the window whose frame brought it, and not
/// for a change of the window alone. A surface that comes after that frame shows the page with no
/// frame of the window's, and so does one of another size.
///
/// Red-check: leave `draw_popups_held` out of `change_popup_held`, and a surface that comes late
/// stays blank; compare no page in `PopupSlot::owed`, and every frame draws it.
#[test]
fn a_page_is_drawn_for_its_own_changes_and_for_its_surface() {
    let mut menu = Menu::open();
    assert_eq!(menu.frame(), SubmitVerdict::Presented);
    assert_eq!(menu.drawn(), [false], "the popup has no surface yet");
    menu.change(Menu::surface(60));
    assert_eq!(menu.drawn(), [false, true], "its surface came");
    menu.change(Menu::surface(60));
    menu.wake(Duration::ZERO);
    assert_eq!(menu.drawn().len(), 2, "it shows the page");

    menu.change(Menu::surface(90));
    let popup = menu.slots.attach_configs()[1].0;
    let resizes = menu.slots.calls().into_iter().filter_map(|call| {
        if let SlotCall::Resize(slot, size) = call {
            (slot == popup).then_some(size.width)
        } else {
            None
        }
    });
    assert_eq!(resizes.collect::<Vec<_>>(), [60, 90]);
    let drawn = menu.drawn().len();

    menu.widths[1] = 30.0;
    menu.frame();
    assert_eq!(menu.drawn()[drawn..], [false, true], "the page changed");
}

/// A page of a surface of another scale is drawn again though the scene did not change.
///
/// Red-check: leave the view out of what `PopupSlot::sent` holds.
#[test]
fn a_page_is_drawn_again_at_another_scale() {
    let mut menu = Menu::open();
    menu.frame();
    let shown = |scale: f64| {
        let ratio = DevicePixelRatio::try_new(scale).expect("a scale");
        let target = Arc::new(FakeWindow::new(1));
        PopupSurfaceChange::Shown(PopupSurface::new(target, DeviceSize::new(60, 30), ratio))
    };
    menu.change(shown(1.0));
    menu.change(shown(2.0));
    assert_eq!(menu.drawn(), [false, true, true]);
}

/// A page that was not shown says nothing of the window's frame and is drawn again on a pace of
/// its own, which the window's deadline holds; one that shows owes none.
///
/// Red-check: leave `popup_retry_at` out of `RasterHost::window_deadline`, or `not_shown` out of
/// the settlement.
#[test]
fn a_page_that_was_not_shown_is_drawn_again_at_its_deadline() {
    let mut menu = Menu::open();
    menu.frame();
    menu.slots
        .script_render(ScriptedAnswer::Answer(PresentOutcome::NotShown));
    menu.change(Menu::surface(60));
    assert_eq!(menu.drawn(), [false, true]);
    // The surface came on the run's clock, a little past the test's.
    menu.now = Instant::now();
    let due = menu.retry().expect("the page is owed");
    menu.wake(Duration::ZERO);
    assert_eq!(menu.drawn().len(), 2, "not before its pace");
    menu.slots
        .script_render(ScriptedAnswer::Fail(flui_engine::Error::GpuBackpressure));
    menu.wake(due);
    assert_eq!(menu.drawn().len(), 3, "refused again");
    let later = menu.retry().expect("still owed");
    assert!(later > due, "the pace slows: {later:?} after {due:?}");
    menu.wake(later);
    assert_eq!(menu.drawn(), [false, true, true, true]);
    assert_eq!(menu.retry(), None);
}

/// A page whose drawing panics is drawn again when it changes and not before, and the panic
/// reaches the report of the window's frame.
///
/// Red-check: keep `sent` empty after a panic, and the window wakes for it for good.
#[test]
fn a_page_that_panics_waits_for_its_next_change() {
    let mut menu = Menu::open();
    menu.frame();
    menu.slots.script_render(ScriptedAnswer::Panic);
    menu.change(Menu::surface(60));
    assert_eq!(menu.retry(), None);
    menu.wake(Duration::from_secs(5));
    assert_eq!(menu.drawn(), [false, true]);
    let held = menu.shared.try_with(|host| {
        let placed = host.placed.as_mut().expect("placed");
        let window = placed.slots.get_mut(&address()).expect("attached");
        std::mem::take(&mut window.panic).into_payload()
    });
    discard_payload(held.flatten().expect("the window reports it"));

    menu.widths[1] = 30.0;
    menu.frame();
    assert_eq!(menu.drawn(), [false, true, false, true]);
}

/// A popup lets go of its surface when it is released, and with its window, before it: a frame
/// after that draws the window alone.
///
/// Red-check: leave `detach_popups_of` out of the window's detach.
#[test]
fn a_released_surface_is_let_go_of_before_the_windows() {
    let mut menu = Menu::open();
    menu.frame();
    menu.change(Menu::surface(60));
    let first = menu.slots.attach_configs()[1].0;
    menu.change(PopupSurfaceChange::Release);
    assert_eq!(menu.detached(), [first]);
    menu.widths[1] = 30.0;
    menu.frame();
    assert_eq!(menu.drawn(), [false, true, false]);

    menu.change(Menu::surface(60));
    let second = menu.slots.attach_configs()[2].0;
    menu.shared.detach(address());
    assert_eq!(menu.detached(), [first, second, menu.window]);
}

/// A surface that comes and goes while the host turns is never drawn on, and one released then is
/// let go of when the turn ends, before the surface that follows it is drawn on.
///
/// Red-check: leave the deferred change of the popup in place at a release.
#[test]
fn a_surface_changed_in_a_turn_of_the_host_is_followed_when_it_ends() {
    let mut menu = Menu::open();
    menu.frame();
    menu.shared
        .try_with(|_| {
            menu.change(Menu::surface(60));
            menu.change(PopupSurfaceChange::Release);
        })
        .expect("the host is idle");
    assert_eq!(menu.drawn(), [false]);
    assert_eq!(menu.slots.attach_configs().len(), 1, "no slot over it");

    menu.change(Menu::surface(60));
    let first = menu.slots.attach_configs()[1].0;
    menu.shared
        .try_with(|_| {
            menu.change(PopupSurfaceChange::Release);
            menu.change(Menu::surface(70));
        })
        .expect("the host is idle");
    assert_eq!(menu.detached(), [first]);
    assert_eq!(menu.drawn(), [false, true, true]);
}

/// The host destroys the surface as the release returns, so a raster thread that draws on it is
/// waited for, whether or not the host is turning.
///
/// Red-check: answer no wait from `ThreadLink::leave_popup`.
#[test]
fn a_release_waits_for_the_raster_thread() {
    for busy in [false, true] {
        let (shared, slots, _wakes) = threaded_host();
        let mut menu = Menu::over(shared, slots);
        assert_eq!(menu.frame(), SubmitVerdict::Queued);
        let since = std::time::Instant::now();
        while menu.drawn().is_empty() && since.elapsed() < THREAD_WAIT {
            std::thread::sleep(Duration::from_millis(1));
        }
        let held = menu.slots.hold_next_render();
        menu.change(Menu::surface(60));
        assert!(held.has_begun_within(THREAD_WAIT), "the page is drawn");
        let released = Arc::new(AtomicBool::new(false));
        let releaser = std::thread::spawn({
            let released = Arc::clone(&released);
            move || {
                std::thread::sleep(Duration::from_millis(50));
                released.store(true, Ordering::SeqCst);
                held.release();
            }
        });
        let let_go = || {
            menu.change(PopupSurfaceChange::Release);
            assert!(released.load(Ordering::SeqCst), "busy {busy}: it waited");
        };
        if busy {
            menu.shared
                .try_with(|_| let_go())
                .expect("the host is idle");
        } else {
            let_go();
        }
        assert_eq!(menu.detached().len(), 1, "busy {busy}");
        releaser.join().expect("the releaser ends");
        menu.shared.detach(address());
    }
}
