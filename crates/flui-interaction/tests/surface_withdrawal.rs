//! `GestureBinding::withdraw_surface` ends what one embedded surface has open
//! (contacts, touchpad swipes, wheel latches, pan-zoom sessions, queued hover
//! moves, hover) and leaves the window's and other surfaces' untouched
//! (ADR-0207 §5).

use std::{
    cell::{Cell, RefCell},
    panic::{AssertUnwindSafe, catch_unwind},
    rc::Rc,
    sync::Arc,
    time::Duration,
};

use flui_foundation::{
    ManualClock,
    geometry::{Offset, Point},
};
use flui_interaction::{
    binding::GestureBinding,
    events::{
        PointerEvent, PointerKind, make_down_event_for_id, make_move_event_for_id,
        make_up_event_for_id,
    },
    ids::{EmbeddedSurfaceId, InputSurface, PointerId},
    pointer::{
        EventPropagation, HitTestEntry, HitTestResult, InteractionLane, MouseRegionCallbacks,
        MouseTrackerAnnotation, PointerTarget, RenderId,
    },
};
use flui_platform::{
    EventTime,
    input::pointer::{
        PanZoomEvent, PanZoomPhase, PointerPosition, PointerSource, ScrollDelta, ScrollEvent,
        ScrollPhase, ScrollPrecision, ScrollUnit,
    },
};

type Log = Rc<RefCell<Vec<String>>>;

fn pointer(id: u64) -> PointerId {
    PointerId::try_from(id).expect("nonzero pointer id")
}

/// A binding on a manual clock with its lane, and the log its targets write.
struct Rig {
    lane: InteractionLane,
    binding: Rc<GestureBinding>,
    clock: Arc<ManualClock>,
    log: Log,
}

impl Rig {
    fn new() -> Self {
        let clock = Arc::new(ManualClock::new());
        Self {
            lane: InteractionLane::try_new().expect("lane"),
            binding: Rc::new(GestureBinding::with_clock(clock.clone())),
            clock,
            log: Log::default(),
        }
    }

    /// A fresh embedded surface and its id.
    fn surface(&self) -> (InputSurface, EmbeddedSurfaceId) {
        let surface = self.binding.embed_surface().expect("surface");
        let InputSurface::Embedded(id) = surface else {
            panic!("embed_surface mints an embedded surface")
        };
        (surface, id)
    }

    fn withdraw(&self, id: EmbeddedSurfaceId) {
        self.lane.enter(|| self.binding.withdraw_surface(id));
    }

    /// A pointer target that logs `<label> down|up|cancel`, and runs
    /// `on_cancel` when it hears a `Cancel`.
    fn target(&self, label: &'static str, on_cancel: impl Fn() + 'static) -> PointerTarget {
        self.target_on(label, "cancel", on_cancel)
    }

    /// As [`Self::target`], running `hook` when it hears the event named
    /// `hooked` (`down`, `up` or `cancel`).
    fn target_on(
        &self,
        label: &'static str,
        hooked: &'static str,
        hook: impl Fn() + 'static,
    ) -> PointerTarget {
        let log = Rc::clone(&self.log);
        self.lane.enter(|| {
            self.lane
                .dispatch_handle()
                .register_pointer(move |dispatch| {
                    let kind = match dispatch.global {
                        PointerEvent::Down(_) => "down",
                        PointerEvent::Up(_) => "up",
                        PointerEvent::Cancel(_) => "cancel",
                        _ => return,
                    };
                    log.borrow_mut().push(format!("{label} {kind}"));
                    if kind == hooked {
                        hook();
                    }
                })
                .expect("pointer target")
        })
    }

    fn path(&self, label: &'static str) -> HitTestResult {
        path_of(self.target(label, || {}))
    }

    fn send(&self, surface: InputSurface, event: &PointerEvent, path: &HitTestResult) {
        self.lane.enter(|| {
            let _ = self
                .binding
                .dispatch_pointer_on(surface, event, |_| path.clone());
        });
    }

    fn lines(&self) -> Vec<String> {
        std::mem::take(&mut *self.log.borrow_mut())
    }
}

fn path_of(target: PointerTarget) -> HitTestResult {
    let mut path = HitTestResult::new();
    path.add(HitTestEntry::new(RenderId::new(1)).pointer_target(target));
    path
}

fn down(id: u64) -> PointerEvent {
    make_down_event_for_id(pointer(id), Offset::ZERO, PointerKind::Touch).expect("down")
}

fn up(id: u64) -> PointerEvent {
    make_up_event_for_id(pointer(id), Offset::ZERO, PointerKind::Touch).expect("up")
}

/// Every contact of the surface hears a `Cancel`, in pointer order; the
/// window's and another surface's contacts go on and end as usual, and the
/// surface's own tail is refused.
#[test]
fn a_withdrawal_cancels_the_surfaces_contacts_in_pointer_order_and_spares_the_rest() {
    let rig = Rig::new();
    let (surface, id) = rig.surface();
    let (other, _) = rig.surface();
    let window = rig.path("window");
    let first = rig.path("a");
    let second = rig.path("b");
    let third = rig.path("c");
    let elsewhere = rig.path("other");
    rig.send(InputSurface::Window, &down(1), &window);
    // Admitted out of pointer order: the cancels follow the pointer ids.
    rig.send(surface, &down(4), &third);
    rig.send(surface, &down(2), &first);
    rig.send(other, &down(5), &elsewhere);
    rig.send(surface, &down(3), &second);
    assert_eq!(
        rig.lines(),
        ["window down", "c down", "a down", "other down", "b down"]
    );

    rig.withdraw(id);
    assert_eq!(rig.lines(), ["a cancel", "b cancel", "c cancel"]);

    for (on, pointer, path) in [
        (surface, 2, &first),
        (surface, 3, &second),
        (surface, 4, &third),
        (InputSurface::Window, 1, &window),
        (other, 5, &elsewhere),
    ] {
        rig.send(on, &up(pointer), path);
    }
    assert_eq!(
        rig.lines(),
        ["window up", "other up"],
        "the withdrawn surface's tail is refused"
    );
    assert_eq!(rig.binding.active_pointer_count(), 0);
}

/// A handler that runs during the withdrawal may end or replace a later
/// contact: the withdrawal does not cancel the replacement, and goes on to the
/// contacts after it.
#[test]
fn a_contact_replaced_during_the_withdrawal_is_left_alone() {
    let rig = Rig::new();
    let (surface, id) = rig.surface();
    let replacement = rig.path("b2");
    let replaced = Rc::new(Cell::new(false));
    let first = {
        let binding = Rc::clone(&rig.binding);
        let replacement = replacement.clone();
        let replaced = Rc::clone(&replaced);
        rig.target("a", move || {
            if !replaced.replace(true) {
                let _ = binding.dispatch_pointer_on(surface, &down(2), |_| replacement.clone());
            }
        })
    };
    let (first, second, third) = (path_of(first), rig.path("b"), rig.path("c"));
    rig.send(surface, &down(1), &first);
    rig.send(surface, &down(2), &second);
    rig.send(surface, &down(3), &third);
    rig.lines();

    rig.withdraw(id);
    assert_eq!(
        rig.lines(),
        ["a cancel", "b cancel", "b2 down", "c cancel"],
        "the replaced contact ends once, its replacement is not cancelled, the next one is"
    );
    rig.send(surface, &up(2), &replacement);
    assert_eq!(
        rig.lines(),
        ["b2 up"],
        "the replacement still ends normally"
    );
}

/// The rest of a cancelled contact is refused until a fresh Down: its moves
/// are not taken for hover, and its Up reaches nobody.
#[test]
fn a_cancelled_contacts_moves_are_refused_until_a_fresh_down() {
    use flui_interaction::pointer::PointerRouteHandler;

    let rig = Rig::new();
    let (surface, id) = rig.surface();
    let moves = Rc::new(Cell::new(0_usize));
    let heard = Rc::clone(&moves);
    let handler: PointerRouteHandler = Rc::new(move |event| {
        if matches!(event, PointerEvent::Move(_)) {
            heard.set(heard.get() + 1);
        }
    });
    rig.binding.pointer_router().add_global_handler(handler);
    let contact = rig.path("a");
    let drag = || {
        make_move_event_for_id(pointer(2), Offset::new(3.0, 0.0), PointerKind::Touch).expect("move")
    };
    rig.send(surface, &down(2), &contact);
    rig.withdraw(id);
    rig.lines();

    rig.send(surface, &drag(), &HitTestResult::new());
    rig.lane.enter(|| rig.binding.flush_pending_moves());
    assert_eq!(moves.get(), 0, "the refused tail is not delivered as hover");
    rig.send(surface, &up(2), &contact);
    assert_eq!(rig.lines(), Vec::<String>::new());

    rig.send(surface, &down(2), &contact);
    rig.send(surface, &drag(), &HitTestResult::new());
    rig.lane.enter(|| rig.binding.flush_pending_moves());
    rig.send(surface, &up(2), &contact);
    assert_eq!(
        rig.lines(),
        ["a down", "a up"],
        "a fresh Down ends the refusal"
    );
    assert_eq!(moves.get(), 1);
}

/// A panic of a cancel handler is resumed once every contact of the surface
/// ended, and the second one is reported by its phase.
#[test]
fn a_failing_cancel_is_resumed_after_every_contact_ended() {
    let rig = Rig::new();
    let (surface, id) = rig.surface();
    let failing = |label: &'static str, message: &'static str| {
        let target = rig.target(label, move || std::panic::panic_any(message));
        path_of(target)
    };
    let (a, b, c) = (
        failing("a", "first cancel failure"),
        failing("b", "second cancel failure"),
        rig.path("c"),
    );
    rig.send(surface, &down(1), &a);
    rig.send(surface, &down(2), &b);
    rig.send(surface, &down(3), &c);
    rig.lines();

    let (failed, captured) =
        flui_testing::log_capture::capture(|| catch_unwind(AssertUnwindSafe(|| rig.withdraw(id))));
    let payload = failed.expect_err("the first failure is resumed");
    assert_eq!(
        payload.downcast_ref::<&str>().copied(),
        Some("first cancel failure")
    );
    assert_eq!(
        rig.lines(),
        ["a cancel", "b cancel", "c cancel"],
        "every contact ended before the failure surfaced"
    );
    let reported: Vec<_> = captured
        .records()
        .iter()
        .filter_map(|record| record.field("phase"))
        .collect();
    assert_eq!(reported, ["withdrawn-surface cancel"], "{captured}");
    assert_eq!(rig.binding.active_pointer_count(), 0);
}

/// A region the surface hovered whose exit fails: the failure is resumed by
/// the withdrawal, and one that follows a failing cancel is reported by phase.
#[test]
fn a_failing_hover_exit_is_resumed_and_reported_behind_an_earlier_failure() {
    for (cancel_fails, expected) in [
        (false, Some("hover exit failure")),
        (true, Some("cancel failure")),
    ] {
        let rig = Rig::new();
        let (surface, id) = rig.surface();
        let region = rig.lane.enter(|| {
            rig.lane
                .dispatch_handle()
                .register_mouse_region(MouseRegionCallbacks {
                    on_exit: Some(Rc::new(|_, _| std::panic::panic_any("hover exit failure"))),
                    ..MouseRegionCallbacks::default()
                })
                .expect("region")
        });
        let mut hovered = HitTestResult::new();
        let region_id = RenderId::new(7);
        hovered.add(
            HitTestEntry::new(region_id)
                .mouse_annotation(MouseTrackerAnnotation::new(region_id, region)),
        );
        let mut hover =
            make_move_event_for_id(pointer(9), Offset::ZERO, PointerKind::Mouse).expect("hover");
        if let PointerEvent::Move(update) = &mut hover {
            update.pointer = update
                .pointer
                .with_device(flui_interaction::ids::DeviceId::try_from(9_u64).expect("device"));
        }
        rig.send(surface, &hover, &hovered);
        let contact = if cancel_fails {
            path_of(rig.target("a", || std::panic::panic_any("cancel failure")))
        } else {
            rig.path("a")
        };
        rig.send(surface, &down(1), &contact);
        rig.lines();

        let (failed, captured) = flui_testing::log_capture::capture(|| {
            catch_unwind(AssertUnwindSafe(|| rig.withdraw(id)))
        });
        let payload = failed.expect_err("a failing exit is resumed");
        assert_eq!(payload.downcast_ref::<&str>().copied(), expected);
        let reported: Vec<_> = captured
            .records()
            .iter()
            .filter_map(|record| record.field("phase"))
            .collect();
        let want: &[&str] = if cancel_fails {
            &["withdrawn-surface hover"]
        } else {
            &[]
        };
        assert_eq!(reported, want, "{captured}");
    }
}

/// Hover moves the surface queued for the next frame are dropped with it; the
/// window's and another surface's are delivered.
#[test]
fn a_withdrawal_drops_the_surfaces_queued_hover_moves_only() {
    use flui_interaction::pointer::PointerRouteHandler;

    let rig = Rig::new();
    let (surface, id) = rig.surface();
    let (other, _) = rig.surface();
    let delivered: Rc<RefCell<Vec<u64>>> = Rc::default();
    let heard = Rc::clone(&delivered);
    let handler: PointerRouteHandler = Rc::new(move |event| {
        if let PointerEvent::Move(update) = event {
            heard.borrow_mut().push(update.pointer.id.get().get());
        }
    });
    rig.binding.pointer_router().add_global_handler(handler);
    let hover = |source: u64| {
        make_move_event_for_id(pointer(source), Offset::new(1.0, 1.0), PointerKind::Mouse)
            .expect("hover")
    };
    for (on, source) in [(InputSurface::Window, 1), (surface, 2), (other, 3)] {
        rig.send(on, &hover(source), &HitTestResult::new());
    }
    assert_eq!(rig.binding.pending_move_count(), 3);
    rig.withdraw(id);
    assert_eq!(rig.binding.pending_move_count(), 2);
    rig.lane.enter(|| rig.binding.flush_pending_moves());
    let mut delivered = delivered.take();
    delivered.sort_unstable();
    assert_eq!(delivered, [1, 3], "the surface's queued move never arrives");
}

/// A touchpad swipe of the surface is cancelled, oldest first; the window's,
/// another surface's and the ones that follow a swipe of the surface in the
/// open list stay.
#[test]
fn a_withdrawal_cancels_the_surfaces_touchpad_swipes_and_no_others() {
    use flui_platform::input::pointer::{TouchpadSwipeEvent, TouchpadSwipePhase};

    let rig = Rig::new();
    let (surface, id) = rig.surface();
    let (other, _) = rig.surface();
    let swipes: Rc<RefCell<Vec<String>>> = Rc::default();
    let target = {
        let seen = Rc::clone(&swipes);
        rig.lane.enter(|| {
            rig.lane
                .dispatch_handle()
                .register_pointer(move |dispatch| {
                    if let PointerEvent::TouchpadSwipe(swipe) = dispatch.local {
                        let phase = match swipe.phase {
                            TouchpadSwipePhase::Start => "start",
                            TouchpadSwipePhase::Update(_) => "update",
                            TouchpadSwipePhase::End => "end",
                            TouchpadSwipePhase::Cancelled => "cancelled",
                        };
                        seen.borrow_mut()
                            .push(format!("{} {phase}", swipe.pointer().id.get()));
                    }
                })
                .expect("swipe target")
        })
    };
    let path = path_of(target);
    let swipe = |id: u64, phase| {
        PointerEvent::TouchpadSwipe(TouchpadSwipeEvent::new(
            PointerSource::new(pointer(id), PointerKind::Trackpad),
            EventTime::from_nanos(1),
            PointerPosition::try_new(Point::new(10.0, 10.0)).expect("finite"),
            std::num::NonZeroU8::new(3).expect("three fingers"),
            phase,
        ))
    };
    // The surface's swipes are first, between, and last in the open list.
    for (on, pointer) in [
        (surface, 1),
        (InputSurface::Window, 2),
        (surface, 3),
        (other, 4),
        (surface, 5),
    ] {
        rig.send(on, &swipe(pointer, TouchpadSwipePhase::Start), &path);
    }
    swipes.borrow_mut().clear();

    rig.withdraw(id);
    assert_eq!(
        *swipes.borrow(),
        ["1 cancelled", "3 cancelled", "5 cancelled"]
    );
    swipes.borrow_mut().clear();

    for (on, pointer) in [
        (surface, 1),
        (InputSurface::Window, 2),
        (surface, 3),
        (other, 4),
        (surface, 5),
    ] {
        rig.send(on, &swipe(pointer, TouchpadSwipePhase::End), &path);
    }
    assert_eq!(
        *swipes.borrow(),
        ["2 end", "4 end"],
        "a swipe of the surface ended with its cancel; the others end on their own"
    );
}

mod wheel {
    use super::*;

    const SOURCE_ID: u64 = 3;

    fn source() -> PointerSource {
        PointerSource::new(pointer(SOURCE_ID), PointerKind::Mouse)
    }

    fn packet(phase: ScrollPhase, precision: ScrollPrecision, nanos: u64) -> PointerEvent {
        PointerEvent::Scroll(
            ScrollEvent::new(
                source(),
                EventTime::from_nanos(nanos),
                PointerPosition::try_new(Point::new(50.0, 60.0)).expect("position"),
                ScrollDelta::try_new(ScrollUnit::Pixels, 0.0, 10.0).expect("delta"),
            )
            .with_precision(precision)
            .with_phase(phase),
        )
    }

    fn pan(phase: ScrollPhase, nanos: u64) -> PointerEvent {
        packet(phase, ScrollPrecision::Precise, nanos)
    }

    /// A path with a declared touchpad feed that logs the contact it sees
    /// (`<label> down|up|cancel <time in ms>`) and a scroll target that logs
    /// `<label> scroll`.
    fn feed_and_scroll(rig: &Rig, label: &'static str) -> HitTestResult {
        let log = Rc::clone(&rig.log);
        let scrolled = Rc::clone(&rig.log);
        let handle = rig.lane.dispatch_handle();
        rig.lane.enter(|| {
            let feed = handle
                .register_pointer(move |dispatch| {
                    let entry = match dispatch.global {
                        PointerEvent::Down(_) => format!("{label} down"),
                        PointerEvent::Up(_) => format!("{label} up"),
                        PointerEvent::Cancel(cancel) => {
                            format!("{label} cancel {}", cancel.time.as_nanos() / 1_000_000)
                        }
                        _ => return,
                    };
                    log.borrow_mut().push(entry);
                })
                .expect("feed");
            handle
                .declare_scroll_contact_feed(feed)
                .expect("declaration");
            let scroll = handle
                .register_scroll(move |_| {
                    scrolled.borrow_mut().push(format!("{label} scroll"));
                    EventPropagation::Stop
                })
                .expect("scroll target");
            let mut path = HitTestResult::new();
            path.add(HitTestEntry::new(RenderId::new(1)).pointer_target(feed));
            path.add(HitTestEntry::new(RenderId::new(2)).scroll_target(scroll));
            path
        })
    }

    /// A pan that opened a contact on the surface ends with a `Cancel` stamped
    /// by the binding's clock at the withdrawal, and only the surface's
    /// contact is cancelled: the window's and another surface's pan go on.
    #[test]
    fn a_withdrawal_cancels_the_surfaces_pan_contact_at_the_withdrawal() {
        let rig = Rig::new();
        let (surface, id) = rig.surface();
        let (other, _) = rig.surface();
        let paths = [
            (InputSurface::Window, feed_and_scroll(&rig, "window")),
            (surface, feed_and_scroll(&rig, "surface")),
            (other, feed_and_scroll(&rig, "other")),
        ];
        for (on, path) in &paths {
            rig.send(*on, &pan(ScrollPhase::Began, 1), path);
        }
        rig.lines();
        rig.clock.advance(Duration::from_millis(250));

        rig.withdraw(id);
        assert_eq!(
            rig.lines(),
            ["surface cancel 250"],
            "one cancel, at the clock's now, for the surface's contact only"
        );

        for (on, path) in &paths {
            rig.send(*on, &pan(ScrollPhase::Ended, 3), path);
        }
        assert_eq!(
            rig.lines(),
            ["window up", "surface scroll", "other up"],
            "the surface's contact ended with the withdrawal: its feed hears no Up, its scroll target the packet"
        );
    }

    /// A touchpad pan whose momentum was handed to nobody is forgotten for
    /// the withdrawn surface only: its momentum scrolls again, the window's
    /// and another surface's stays dropped.
    #[test]
    fn a_withdrawal_forgets_the_surfaces_dropped_momentum_only() {
        let rig = Rig::new();
        let (surface, id) = rig.surface();
        let (other, _) = rig.surface();
        let paths = [
            (InputSurface::Window, feed_and_scroll(&rig, "window")),
            (surface, feed_and_scroll(&rig, "surface")),
            (other, feed_and_scroll(&rig, "other")),
        ];
        for (on, path) in &paths {
            for (phase, nanos) in [(ScrollPhase::Began, 1), (ScrollPhase::Ended, 2)] {
                rig.send(*on, &pan(phase, nanos), path);
            }
        }
        rig.lines();

        rig.withdraw(id);
        for (on, path) in &paths {
            rig.send(*on, &pan(ScrollPhase::MomentumBegan, 4), path);
        }
        assert_eq!(
            rig.lines(),
            ["surface scroll"],
            "momentum the recognizer already ended with stays dropped on the other surfaces"
        );
    }
}

mod pan_zoom {
    use super::*;

    fn packet(id: u64, phase: PanZoomPhase) -> PointerEvent {
        PointerEvent::PanZoom(PanZoomEvent::new(
            PointerSource::new(pointer(id), PointerKind::Trackpad),
            EventTime::from_nanos(0),
            PointerPosition::try_new(Point::ZERO).expect("position"),
            phase,
        ))
    }

    /// A pan-zoom target that does not claim and stages the retirement
    /// `<label>` for each Start it hears.
    fn staged(rig: &Rig, label: String) -> HitTestResult {
        let log = Rc::clone(&rig.log);
        rig.lane.enter(|| {
            let target = rig
                .lane
                .dispatch_handle()
                .register_pan_zoom(move |dispatch| {
                    let log = Rc::clone(&log);
                    let label = label.clone();
                    dispatch
                        .on_retirement(move || log.borrow_mut().push(format!("retired {label}")));
                    EventPropagation::Continue
                })
                .expect("pan-zoom target");
            let mut path = HitTestResult::new();
            path.add(HitTestEntry::new(RenderId::new(1)).pan_zoom_target(target));
            path
        })
    }

    /// The sessions of the surface retire their staged admissions, in source
    /// order; the window's and another surface's stay staged.
    #[test]
    fn a_withdrawal_retires_the_surfaces_sessions_in_source_order() {
        let rig = Rig::new();
        let (surface, id) = rig.surface();
        let (other, _) = rig.surface();
        // Enough sources that a hash layout does not happen to be the order.
        let sources: Vec<u64> = (1..=24).rev().collect();
        for &source in &sources {
            let path = staged(&rig, format!("surface {source:02}"));
            rig.send(surface, &packet(source, PanZoomPhase::Start), &path);
        }
        let window = staged(&rig, "window".into());
        rig.send(
            InputSurface::Window,
            &packet(1, PanZoomPhase::Start),
            &window,
        );
        let elsewhere = staged(&rig, "other".into());
        rig.send(other, &packet(1, PanZoomPhase::Start), &elsewhere);
        assert_eq!(rig.lines(), Vec::<String>::new(), "nothing retires yet");

        rig.withdraw(id);
        let expected: Vec<String> = (1..=24)
            .map(|source| format!("retired surface {source:02}"))
            .collect();
        assert_eq!(rig.lines(), expected);

        rig.send(InputSurface::Window, &packet(1, PanZoomPhase::End), &window);
        rig.send(other, &packet(1, PanZoomPhase::End), &elsewhere);
        assert_eq!(
            rig.lines(),
            ["retired window", "retired other"],
            "the sessions the withdrawal spared end on their own"
        );
    }
}

mod held_contests {
    use flui_interaction::gesture::{
        DoubleTapGestureRecognizer, GestureRecognizer as _, TapGestureRecognizer,
    };

    use super::*;

    /// A tap and a double tap sharing one subtree's contacts, and what each
    /// reported.
    struct Detector {
        taps: Rc<Cell<u32>>,
        doubles: Rc<Cell<u32>>,
        path: HitTestResult,
    }

    fn detector(rig: &Rig) -> Detector {
        let taps = Rc::new(Cell::new(0));
        let doubles = Rc::new(Cell::new(0));
        let tap = TapGestureRecognizer::builder(rig.binding.arena().clone())
            .on_tap({
                let taps = Rc::clone(&taps);
                move |_| taps.set(taps.get() + 1)
            })
            .build();
        let double_tap = DoubleTapGestureRecognizer::builder(rig.binding.arena().clone())
            .on_double_tap({
                let doubles = Rc::clone(&doubles);
                move |_| doubles.set(doubles.get() + 1)
            })
            .build();
        let target = rig.lane.enter(|| {
            rig.lane
                .dispatch_handle()
                .register_pointer(move |dispatch| {
                    if matches!(dispatch.local, PointerEvent::Down(_)) {
                        tap.add_pointer(dispatch);
                        double_tap.add_pointer(dispatch);
                    } else {
                        tap.handle_event(dispatch);
                        double_tap.handle_event(dispatch);
                    }
                })
                .expect("pointer target")
        });
        Detector {
            taps,
            doubles,
            path: path_of(target),
        }
    }

    fn tap(rig: &Rig, surface: InputSurface, id: u64, on: &Detector) {
        rig.send(surface, &down(id), &on.path);
        rig.send(surface, &up(id), &on.path);
        rig.lane
            .enter(|| rig.binding.drain_deferred_arena_resolutions());
    }

    /// Advance the clock by `ms` in 16 ms frames, each serving the deadlines.
    fn frames(rig: &Rig, ms: u64) {
        for _ in 0..ms.div_ceil(16) {
            rig.clock.advance(Duration::from_millis(16));
            rig.lane.enter(|| {
                rig.binding.tick_deadlines();
                rig.binding.drain_deferred_arena_resolutions();
            });
        }
    }

    /// A tap whose contest the double tap holds after its Up ends with the
    /// surface: the tap never fires when the double-tap timeout passes, and a
    /// tap after the withdrawal is a first tap, not the second of a double
    /// tap. The window's held contest is spared and completes its double tap.
    #[test]
    fn a_withdrawal_ends_the_contests_held_after_the_surfaces_contacts_ended() {
        let rig = Rig::new();
        let (surface, id) = rig.surface();
        let embedded = detector(&rig);
        let window = detector(&rig);

        tap(&rig, surface, 1, &embedded);
        assert!(
            rig.binding.arena().has_pending_deadlines(),
            "the double tap holds the tap's contest until its timeout"
        );
        rig.withdraw(id);
        assert!(
            rig.binding.arena().is_empty() && !rig.binding.arena().has_pending_deadlines(),
            "the held contest and its deadline end with the surface"
        );
        frames(&rig, 400);
        assert_eq!(embedded.taps.get(), 0, "the withdrawn tap never fires");

        tap(&rig, surface, 2, &embedded);
        tap(&rig, InputSurface::Window, 3, &window);
        frames(&rig, 100);
        rig.withdraw(id);
        frames(&rig, 50);
        tap(&rig, surface, 4, &embedded);
        tap(&rig, InputSurface::Window, 5, &window);
        assert_eq!(
            embedded.doubles.get(),
            0,
            "a tap after the withdrawal is no second tap"
        );
        assert_eq!(window.doubles.get(), 1, "the window's double tap completes");
        frames(&rig, 400);
        assert_eq!(
            (embedded.taps.get(), window.taps.get()),
            (1, 0),
            "only the tap after the withdrawal fires"
        );
        assert!(rig.binding.arena().is_empty());
    }
}
