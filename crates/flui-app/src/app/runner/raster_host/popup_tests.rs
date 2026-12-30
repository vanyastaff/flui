//! The surfaces of a window's popups (ADR-0536 §5): what the frames of the window, a surface that
//! comes or goes and a frame that is not shown ask of the slot that draws a popup's page.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use flui_engine::RasterPlacement;
use flui_engine::executor::{PresentOutcome, SlotId, SlotVisibility};
use flui_engine::testing::{FakeWindow, ScriptedAnswer, ScriptedSlots, SlotCall};
use flui_foundation::geometry::{DevicePixelRatio, DeviceSize, Matrix4, Rect};
use flui_foundation::panic::{FirstPanic, discard_payload};
use flui_foundation::{
    FrameEpoch, IdMint, MonotonicClock as _, PopupId, RenderId, SurfaceGeneration,
};
use flui_layer::{
    BoundaryContent, Chunk, CubicBezier, CubicBezierTrack, DamageRegion, MotionTrack, PopupLayer,
    SceneOp, SceneOwner, SurfaceKey, TextureRegistry, TrackCadence, TrackTime, TransformLayer,
    TransformTrack,
};
use flui_painting::paint::{FilterQuality, Image, TextureId};
use flui_platform::DisplayColor;
use flui_platform::popup::{PopupSurface, PopupSurfaceChange};
use flui_runtime::sink::SubmitVerdict;
use web_time::Instant;

use super::slot_surface::SurfaceWants;
use super::tests::{SIZE, THREAD_WAIT, address, attach_window, threaded_host};
use super::{RasterFactory, SharedRasterHost};

/// One refresh of a 60 Hz display.
const REFRESH: Duration = Duration::from_millis(16);

/// A window that shows a menu, over an executor whose calls a test reads.
struct Menu {
    shared: SharedRasterHost,
    slots: ScriptedSlots,
    window: SlotId,
    owner: SceneOwner,
    popup: PopupId,
    epoch: FrameEpoch,
    /// What the page records.
    page: Option<Arc<Chunk>>,
    /// The texture the page draws, of those of the window.
    texture: Option<TextureId>,
    /// Whether a track slides the page.
    slides: bool,
    wants: SurfaceWants,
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
            page: None,
            texture: None,
            slides: false,
            wants: SurfaceWants::default(),
            now: Instant::now(),
        }
    }

    /// A recording `width` wide.
    fn recorded(&mut self, of: usize, width: f64) -> Arc<Chunk> {
        let mut canvas = flui_painting::Canvas::new();
        let paint = flui_painting::paint::Paint::fill(flui_painting::styling::Color::RED);
        let area = Rect::from_xywh(0.0, 0.0, width, 10.0);
        if let Some(texture) = self.texture.filter(|_| of == 3) {
            canvas.draw_texture(texture, area, None, FilterQuality::None, 1.0);
        } else {
            canvas.draw_rect(area, &paint);
        }
        let version = self.owner.writer().next_content_version();
        let version = version.expect("a version");
        Arc::new(Chunk::new(RenderId::new(of), 0, version, canvas.finish()))
    }

    /// Over an inline executor, with a page that draws a texture of the window's.
    fn with_texture() -> (Self, flui_layer::TextureRegistration) {
        let slots = ScriptedSlots::new();
        let factory = RasterFactory::Scripted(slots.clone());
        let shared = SharedRasterHost::new(factory, RasterPlacement::Inline);
        let registry = TextureRegistry::new(Arc::new(|| {}));
        let texture = registry.register().expect("a texture id");
        let attach = |host: &mut super::RasterHost| {
            let config = crate::app::AppConfig::default();
            let target = Arc::new(FakeWindow::new(1));
            host.attach_target(target, None, address(), &config, Some(registry), None)
        };
        let attached = shared.try_with(attach).expect("the host is idle");
        attached.expect("the scripted backend attaches any window");
        let mut menu = Self::over(shared, slots);
        menu.texture = Some(texture.id());
        (menu, texture)
    }

    /// Record the page anew, for the window's next frame.
    fn change_page(&mut self) {
        self.page = Some(self.recorded(3, 30.0));
    }

    /// The window's frame, its own content recorded anew, drawn as its slot does, and what it
    /// settled.
    fn frame(&mut self) -> SubmitVerdict {
        let window = self.recorded(1, 40.0);
        if self.page.is_none() {
            self.change_page();
        }
        let page = self.page.clone().expect("recorded");
        let start = TrackTime::since_epoch(self.now - flui_foundation::SystemClock.epoch());
        {
            let mut writer = self.owner.writer();
            let mut content = BoundaryContent::builder();
            content.chunk(window);
            let area = Rect::from_xywh(0.0, 0.0, 60.0, 30.0);
            content.push_effect(PopupLayer::new(self.popup, area), RenderId::new(2), 0);
            if self.slides {
                let slide = || -> MotionTrack {
                    let whole = Duration::from_secs(60);
                    CubicBezierTrack::try_new(CubicBezier::EASE_IN_OUT, start, whole, 0.0, 9.0)
                        .expect("a curve track")
                        .into()
                };
                let moved = TransformTrack::translation(slide(), slide());
                let moved = TransformLayer::tracked(Matrix4::IDENTITY, moved);
                content.push_effect(moved, RenderId::new(4), 0);
                content.chunk(page);
                content.pop_effect();
            } else {
                content.chunk(page);
            }
            content.pop_effect();
            let root = writer.current().root();
            writer.push(SceneOp::Publish {
                node: root,
                content: Arc::new(content.finish()),
            });
        }
        let surface = SurfaceKey::new(SIZE, SurfaceGeneration::ZERO);
        self.owner.apply(surface).expect("the scene applies");
        self.epoch = self.epoch.next();
        let (epoch, mut publication, now) = (self.epoch, self.owner.publication(), self.now);
        if self.slides {
            publication.cadence = TrackCadence::try_new(start, REFRESH);
        }
        let wants = self.wants;
        let shared = self.shared.clone();
        let submit = |host: &mut super::RasterHost| {
            let _ = host.before_frame(address(), now, wants, false);
            let verdict = host.submit(address(), SIZE, epoch, publication);
            host.draw_popups(address(), now);
            verdict
        };
        shared.try_with(submit).expect("the host is idle")
    }

    /// A frame the window has nothing new for, `after` the last, its tracks drawn.
    fn wake(&mut self, after: Duration) {
        self.now += after;
        let (now, wants) = (self.now, self.wants);
        let at = TrackTime::since_epoch(now - flui_foundation::SystemClock.epoch());
        let draw = |host: &mut super::RasterHost| {
            let _ = host.before_frame(address(), now, wants, false);
            let _ = host.draw_tracks(address(), at);
            host.draw_popups(address(), now);
        };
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

    /// Take the panic of a page, which the window reports.
    fn take_panic(&self) {
        let held = self.shared.try_with(|host| {
            let placed = host.placed.as_mut().expect("placed");
            let window = placed.slots.get_mut(&address()).expect("attached");
            std::mem::take(&mut window.panic).into_payload()
        });
        discard_payload(held.flatten().expect("the window reports it"));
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
/// ```diff
/// src/app/runner/raster_host/popup_slots.rs
/// -                self.draw_popups_held(address, crate::app::runner::run_now(), caught);
/// ```
/// ```diff
/// src/app/runner/raster_host/popup_slots.rs
/// -        (lost || self.sent != Some(page)).then_some((page, lost))
/// +        Some((page, lost))
/// ```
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

    menu.change_page();
    menu.frame();
    assert_eq!(menu.drawn()[drawn..], [false, true], "the page changed");
    menu.frame();
    assert_eq!(
        menu.drawn()[drawn..],
        [false, true, false],
        "the window alone"
    );
}

/// A page of a surface of another scale is drawn again though the scene did not change.
///
/// Red-check: leave the view out of what `PopupSlot::sent` is compared by.
/// ```diff
/// src/app/runner/raster_host/popup_slots.rs
/// -        (lost || self.sent != Some(page)).then_some((page, lost))
/// +        (lost || self.sent.map(|sent| sent.0) != Some(page.0)).then_some((page, lost))
/// ```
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
/// ```diff
/// src/app/runner/raster_host/slot_surface.rs
/// -                self.popup_retry_at(address),
/// +                None,
/// ```
/// ```diff
/// src/app/runner/raster_host/popup_slots.rs
/// -                popup.not_shown(now);
/// ```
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
/// Red-check: keep no record of the page that panicked, and the window wakes for it for good.
/// ```diff
/// src/app/runner/raster_host/popup_slots.rs
/// -                popup.panicked = drawn;
/// +                let _ = drawn;
/// ```
#[test]
fn a_page_that_panics_waits_for_its_next_change() {
    let mut menu = Menu::open();
    menu.frame();
    menu.slots.script_render(ScriptedAnswer::Panic);
    menu.change(Menu::surface(60));
    assert_eq!(menu.retry(), None);
    menu.wake(Duration::from_secs(5));
    assert_eq!(menu.drawn(), [false, true]);
    menu.take_panic();

    menu.change_page();
    menu.frame();
    assert_eq!(menu.drawn(), [false, true, false, true]);
}

/// A new image of a texture on a page draws the page again, whole, after the window's frame that
/// brings it, though the scene changed nothing of the page, and so does the end of the texture. The
/// slot of the popup draws the textures of its window's.
///
/// Red-check: leave `renew_popups` out of `submit`, or `new_image` out of the damage a page is sent
/// with.
/// ```diff
/// src/app/runner/raster_host/frame_submit.rs
/// -            Self::renew_popups(&mut placed.popups, address, &publication.scene, &updates);
/// ```
/// ```diff
/// src/app/runner/raster_host/popup_slots.rs
/// -        let damage = if popup.new_image {
/// +        let damage = if popup.new_image && false {
/// ```
#[test]
fn a_new_image_on_a_page_draws_it_again() {
    let (mut menu, texture) = Menu::with_texture();
    let image = || Image::from_rgba8(1, 1, vec![255, 0, 0, 255]);
    texture.submit_frame(image());
    menu.frame();
    menu.change(Menu::surface(60));
    let (popup, config) = menu.slots.attach_configs()[1];
    assert_eq!(config.textures_of, Some(menu.window));
    menu.frame();
    assert_eq!(
        menu.drawn(),
        [false, true, false],
        "nothing new on the page"
    );

    texture.submit_frame(image());
    menu.frame();
    assert_eq!(menu.drawn()[3..], [false, true]);
    let last = menu.slots.renders().pop();
    let whole = matches!(last, Some((slot, DamageRegion::Full(_))) if slot == popup);
    assert!(whole, "{last:?}");
    menu.frame();
    assert_eq!(menu.drawn()[5..], [false], "drawn once");

    drop(texture);
    menu.frame();
    assert_eq!(menu.drawn()[6..], [false, true]);
}

/// A page that panicked waits for its next change, and another image on it is one.
///
/// Red-check: leave `panicked` as it is in `PopupSlot::take_new_image`.
/// ```diff
/// src/app/runner/raster_host/popup_slots.rs
/// -        self.panicked = None;
/// ```
#[test]
fn a_page_that_panicked_is_drawn_with_its_next_image() {
    let (mut menu, texture) = Menu::with_texture();
    let image = || Image::from_rgba8(1, 1, vec![255, 0, 0, 255]);
    texture.submit_frame(image());
    menu.frame();
    menu.slots.script_render(ScriptedAnswer::Panic);
    menu.change(Menu::surface(60));
    menu.take_panic();
    menu.frame();
    assert_eq!(menu.drawn()[2..], [false], "the page waits");
    texture.submit_frame(image());
    menu.frame();
    assert_eq!(menu.drawn()[3..], [false, true]);
}

/// A popup lets go of its surface when it is released, and with its window, before it: a frame
/// after that draws the window alone.
///
/// Red-check: leave `detach_popups_of` out of the window's detach.
/// ```diff
/// src/app/runner/raster_host/slot_lifecycle.rs
/// -        self.detach_popups_of(address, caught);
/// ```
#[test]
fn a_released_surface_is_let_go_of_before_the_windows() {
    let mut menu = Menu::open();
    menu.frame();
    menu.change(Menu::surface(60));
    let first = menu.slots.attach_configs()[1].0;
    menu.change(PopupSurfaceChange::Release);
    assert_eq!(menu.detached(), [first]);
    menu.change_page();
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
/// ```diff
/// src/app/runner/raster_host/shared_host.rs
/// -                deferred.retain(|(of, id, _)| (*of, *id) != (address, popup));
/// ```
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
/// ```diff
/// src/app/runner/raster_host/popup_slots.rs
/// -        let at = popups.position(|(of, id, ..)| (*of, *id) == (address, popup))?;
/// +        let at = popups.position(|(of, id, ..)| (*of, *id) == (address, popup)).filter(|_| false)?;
/// ```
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

/// A device that was lost took the picture of the page with it: the page is drawn again once
/// another is there, though it did not change.
///
/// Red-check: leave the pages sent as they are in `redraw_popups`.
/// ```diff
/// src/app/runner/raster_host/popup_slots.rs
/// -            .for_each(PopupSlot::redraw);
/// +            .for_each(|_| {});
/// ```
#[test]
fn a_page_is_drawn_again_on_a_new_device() {
    let mut menu = Menu::open();
    menu.frame();
    menu.change(Menu::surface(60));
    menu.slots.lose_device();
    let drawn = menu.drawn().len();
    assert_eq!(menu.frame(), SubmitVerdict::Presented, "it rebuilds first");
    assert_eq!(menu.drawn()[drawn..], [false, true]);
    assert_eq!(menu.retry(), None);
}

/// A page shown short of glyphs the next draw has is drawn once more, by a deadline of its own.
///
/// Red-check: give the owed redraw no time to draw at.
/// ```diff
/// src/app/runner/raster_host/popup_slots.rs
/// -                popup.pace = RestorePace::at_once(now);
/// +                popup.pace = RestorePace::default();
/// ```
#[test]
fn a_page_shown_without_its_glyphs_is_drawn_once_more() {
    let mut menu = Menu::open();
    menu.frame();
    menu.slots.leave_glyphs_out([true]);
    menu.change(Menu::surface(60));
    assert_eq!(menu.drawn(), [false, true]);
    menu.now = Instant::now();
    assert_eq!(menu.retry(), Some(Duration::ZERO));
    menu.wake(Duration::ZERO);
    assert_eq!(menu.drawn(), [false, true, true]);
    assert_eq!(menu.retry(), None);
}

/// A panic a page was shown without a display list for is reported with its window's frames.
///
/// It names where it was raised.
///
/// Red-check: leave `take_popups_left_out` out of `RasterHost::take_frame_panics`.
/// ```diff
/// src/app/runner/raster_host/executor_turn.rs
/// -        let popups = self.take_popups_left_out(address);
/// +        let popups = None;
/// ```
#[test]
fn a_panic_a_page_was_shown_without_reaches_the_windows_report() {
    flui_foundation::panic::location::install_hook();
    let mut menu = Menu::open();
    menu.frame();
    menu.slots.leave_an_entry_out("a painter");
    menu.change(Menu::surface(60));
    let taken = || {
        let taken = menu
            .shared
            .try_with(|host| host.take_frame_panics(address()));
        let [failed, left_out] = taken.expect("the host is idle");
        assert!(failed.is_none());
        left_out
    };
    let left_out = taken().expect("the page left it out");
    assert_eq!(left_out.payload().downcast_ref(), Some(&"a painter"));
    // Raised in the scripted backend, whose line a debug build alone keeps (ADR-0537).
    assert_eq!(left_out.location().is_some(), cfg!(debug_assertions));
    assert!(taken().is_none(), "once");
}

/// A tick of a sliding page that is not shown stops its tracks: the page is drawn again, and
/// slides on from there.
///
/// Red-check: take no `tracks_cut` of a popup's slot.
/// ```diff
/// src/app/runner/raster_host/popup_slots.rs
/// -            if sender.take_tracks_cut(slot) || missed {
/// +            if missed {
/// ```
#[test]
fn a_page_whose_tick_was_cut_slides_on() {
    let mut menu = Menu::open();
    menu.slides = true;
    menu.frame();
    menu.change(Menu::surface(60));
    menu.now = Instant::now();
    let drawn = menu.drawn().len();
    menu.wake(REFRESH);
    assert_eq!(menu.drawn()[drawn..], [false, true], "both slide");
    let shown = ScriptedAnswer::Answer(PresentOutcome::Presented);
    menu.slots.script_render(shown);
    menu.slots
        .script_render(ScriptedAnswer::Answer(PresentOutcome::NotShown));
    menu.wake(REFRESH);
    let due = menu.retry().expect("the page is owed");
    menu.wake(due);
    assert_eq!(menu.retry(), None);
    let drawn = menu.drawn().len();
    menu.wake(REFRESH);
    assert_eq!(menu.drawn()[drawn..], [false, true], "it slides on");
}

/// A popup of a window nobody sees is not drawn and wakes nobody, and is drawn as the window is
/// seen again; its slot follows the colour of the window's display, on which it is drawn anew.
///
/// Red-check: leave `follow_window` out of the frames, or the visibility out of `PopupSlot::owed`.
/// ```diff
/// src/app/runner/raster_host/popup_slots.rs
/// -        Self::follow_window(placed, address, caught);
/// ```
/// ```diff
/// src/app/runner/raster_host/popup_slots.rs
/// -        if self.refused || !window.visibility.is_shown() {
/// +        if self.refused {
/// ```
#[test]
fn a_popup_follows_its_window() {
    let mut menu = Menu::open();
    menu.frame();
    menu.change(Menu::surface(60));
    let popup = menu.slots.attach_configs()[1].0;
    let see = |menu: &Menu, visibility: SlotVisibility| {
        menu.shared.set_visibility(address(), visibility);
    };
    see(&menu, SlotVisibility::Hidden);
    menu.change_page();
    menu.frame();
    let drawn = menu.drawn().len();
    menu.wake(Duration::from_secs(1));
    assert_eq!((menu.drawn().len(), menu.retry()), (drawn, None));
    see(&menu, SlotVisibility::Shown);
    menu.wake(Duration::ZERO);
    assert_eq!(menu.drawn()[drawn..], [true]);

    let color = DisplayColor::Standard(flui_platform::ColorGamut::DisplayP3);
    menu.wants.display = Some(color);
    menu.wake(Duration::ZERO);
    let calls = menu.slots.calls();
    let told = calls.contains(&SlotCall::DisplayColor(popup, color));
    assert!(told, "{calls:?}");
    assert_eq!(menu.drawn()[drawn..], [true, true]);
}

/// The tracks of a page rest while nobody sees its window, as those of the window do, and move on
/// once it is seen.
///
/// Red-check: leave `follow_window` out of `set_visibility_held`.
/// ```diff
/// src/app/runner/raster_host/slot_surface.rs
/// -        Self::follow_window(placed, address, caught);
/// ```
#[test]
fn a_sliding_page_of_a_hidden_window_rests() {
    let mut menu = Menu::open();
    menu.slides = true;
    menu.frame();
    menu.change(Menu::surface(60));
    let moves = |menu: &Menu| {
        let read = |host: &super::RasterHost| host.popup_tracks_move(address());
        menu.shared.try_read(read).expect("the host is idle")
    };
    assert!(moves(&menu));
    menu.shared
        .set_visibility(address(), SlotVisibility::Hidden);
    assert!(!moves(&menu));
    menu.shared.set_visibility(address(), SlotVisibility::Shown);
    menu.now = Instant::now();
    menu.wake(REFRESH);
    menu.wake(REFRESH);
    assert!(moves(&menu));
}

/// A surface no slot can be made over is given up, with no wake for it, until its host has word of
/// it again.
///
/// Red-check: read no phase of a popup's slot, and each change of the page is refused in turn.
/// ```diff
/// src/app/runner/raster_host/popup_slots.rs
/// -            if phase == Some(SlotPhase::Refused) {
/// +            if phase == Some(SlotPhase::Refused) && false {
/// ```
#[test]
fn a_refused_surface_waits_for_its_host() {
    let mut menu = Menu::open();
    menu.frame();
    menu.slots.script_attach(ScriptedAnswer::Fail(
        flui_engine::Error::IncompatibleSurface,
    ));
    menu.change(Menu::surface(60));
    menu.change_page();
    menu.frame();
    assert_eq!(menu.slots.attach_configs().len(), 2, "one attempt");
    assert_eq!((menu.drawn(), menu.retry()), (vec![false, false], None));
    menu.change(Menu::surface(60));
    assert_eq!(menu.drawn(), [false, false, true]);
}

/// A size the device refuses is refused again, so nothing is drawn or woken for until the surface
/// has another.
///
/// Red-check: leave `SlotSize::Refused` out of `PopupSlot::owed`.
/// ```diff
/// src/app/runner/raster_host/popup_slots.rs
/// -        if surface.size == SlotSize::Refused(self.size()) {
/// +        if surface.size == SlotSize::Refused(self.size()) && false {
/// ```
#[test]
fn a_page_at_a_refused_size_waits_for_another() {
    let mut menu = Menu::open();
    menu.frame();
    let limit = flui_engine::Error::InvalidTargetSize {
        width: 60,
        height: 30,
    };
    menu.slots.script_resize(ScriptedAnswer::Fail(limit));
    menu.change(Menu::surface(60));
    assert_eq!(menu.retry(), None);
    let calls = menu.slots.calls().len();
    menu.wake(Duration::from_secs(5));
    assert_eq!(menu.slots.calls().len(), calls);
    menu.change(Menu::surface(50));
    assert_eq!(menu.drawn().last(), Some(&true));
    assert_eq!(menu.retry(), None);
}

/// What a host made a surface over, whose last reference panics as it goes.
struct PanicsAsItGoes(FakeWindow);

impl Drop for PanicsAsItGoes {
    fn drop(&mut self) {
        std::panic::panic_any("a target");
    }
}

impl raw_window_handle::HasWindowHandle for PanicsAsItGoes {
    fn window_handle(
        &self,
    ) -> Result<raw_window_handle::WindowHandle<'_>, raw_window_handle::HandleError> {
        self.0.window_handle()
    }
}

impl raw_window_handle::HasDisplayHandle for PanicsAsItGoes {
    fn display_handle(
        &self,
    ) -> Result<raw_window_handle::DisplayHandle<'_>, raw_window_handle::HandleError> {
        self.0.display_handle()
    }
}

impl flui_platform::SurfaceTarget for PanicsAsItGoes {
    fn pre_present_notify(
        &self,
        _: Option<flui_foundation::FrameStamp>,
        _: flui_platform::SwapChainStatistics,
    ) {
    }

    fn keep_past_close(&self) {}
}

/// A surface whose host's own code panics as the last of it goes keeps neither the other popups
/// nor the window from being let go of, and the panic is raised after them.
///
/// Red-check: drop the popup outside the containment of `detach_popup`.
/// ```diff
/// src/app/runner/raster_host/popup_slots.rs
/// -        caught.contain(|| drop(popup));
/// +        drop(popup);
/// ```
#[test]
fn a_target_that_panics_as_it_goes_keeps_no_slot() {
    let mut menu = Menu::open();
    menu.frame();
    let other = IdMint::<PopupId>::new();
    let _first = other.next().expect("the menu's own number");
    menu.shared.change_popup(
        address(),
        other.next().expect("a second"),
        Menu::surface(50),
    );
    menu.change(PopupSurfaceChange::Shown(PopupSurface::new(
        Arc::new(PanicsAsItGoes(FakeWindow::new(1))),
        DeviceSize::new(60, 30),
        DevicePixelRatio::ONE,
    )));
    let slots = menu.slots.attach_configs();
    let mut caught = FirstPanic::new();
    let _raised = caught.contain(|| menu.shared.detach(address()));
    let raised = caught.into_payload().expect("it is raised");
    assert_eq!(raised.downcast_ref(), Some(&"a target"));
    assert!(menu.detached().contains(&menu.window), "{slots:?}");
    assert_eq!(menu.detached().len(), slots.len());
}
