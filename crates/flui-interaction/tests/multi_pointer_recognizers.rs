//! Scale, force-press and tap-and-drag recognizers driven through the
//! production `GestureBinding`: the binding closes each arena after Down,
//! sweeps it after Up, and the frame drains lone-member default wins, exactly
//! as a presentation drives them.
use flui_interaction::gesture::{
    GestureArenaEntry, GestureArenaMember, GestureContest, GestureDisposition,
};
use std::{
    cell::{Cell, RefCell},
    f64::consts::PI,
    panic::{AssertUnwindSafe, catch_unwind},
    rc::{Rc, Weak},
    time::Duration,
};

use flui_foundation::ManualClock;
use flui_foundation::geometry::Offset;
use flui_interaction::events::{
    PointerEvent, PointerKind, make_cancel_event_for_id, make_down_event_for_id,
    make_move_event_for_id, make_up_event_for_id,
};
use flui_interaction::gesture::GestureArena;
use flui_interaction::gesture::{ScaleEndDetails, ScaleStartMode, ScaleUpdateDetails};
use flui_interaction::pointer::PointerDispatch;
use flui_interaction::{
    binding::GestureBinding,
    gesture::{
        DragAxis, DragGestureRecognizer, ForcePressGestureRecognizer, GestureRecognizer,
        ScaleGestureRecognizer, TapAndDragGestureRecognizer, TapGestureRecognizer,
    },
    ids::PointerId,
    pointer::HitTestResult,
};

// ============================================================================
// Rig
// ============================================================================

type Route = (Option<u64>, Rc<Cell<bool>>, Rc<dyn Fn(&PointerEvent)>);

/// A binding whose global pointer handler forwards to attached recognizers
/// the way a detector does: Down admission, then every later event through
/// `handle_event`. Routes borrow ownership through `Weak` for each call.
struct Rig {
    binding: Rc<GestureBinding>,
    clock: ManualClock,
    routes: Rc<RefCell<Vec<Route>>>,
}

fn id(raw: u64) -> PointerId {
    PointerId::new(std::num::NonZeroU64::new(raw).expect("nonzero pointer id"))
}

fn pointer_of(event: &PointerEvent) -> Option<u64> {
    let info = match event {
        PointerEvent::Down(data) => &data.pointer,
        PointerEvent::Up(data) => &data.pointer,
        PointerEvent::Move(data) => &data.pointer,
        PointerEvent::Cancel(info) => &info.pointer,
        _ => return None,
    };
    Some(info.id.get().get())
}

impl Rig {
    fn new() -> Self {
        let clock = ManualClock::new();
        let binding = Rc::new(GestureBinding::with_clock(Rc::new(clock.clone())));
        let routes: Rc<RefCell<Vec<Route>>> = Rc::new(RefCell::new(Vec::new()));
        let dispatch = Rc::clone(&routes);
        binding
            .pointer_router()
            .add_global_handler(Rc::new(move |event: &PointerEvent| {
                // Snapshot, then release: a callback may attach or detach.
                let snapshot: Vec<Route> = dispatch.borrow().clone();
                for (only, live, route) in snapshot {
                    if live.get() && (only.is_none() || only == pointer_of(event)) {
                        route(event);
                    }
                }
            }));
        Self {
            binding,
            clock,
            routes,
        }
    }

    /// Route events to `recognizer`, optionally for one pointer only. The
    /// returned flag stops delivery (a detector unmounting it).
    fn attach<R: GestureRecognizer + ?Sized + 'static>(
        &self,
        recognizer: &Rc<R>,
        only: Option<u64>,
    ) -> Rc<Cell<bool>> {
        self.attach_with_global(recognizer, only, PointerEvent::clone)
    }

    /// [`attach`](Self::attach), delivering `global(event)` as the root-space
    /// event that accompanies each local one.
    fn attach_with_global<R: GestureRecognizer + ?Sized + 'static>(
        &self,
        recognizer: &Rc<R>,
        only: Option<u64>,
        global: impl Fn(&PointerEvent) -> PointerEvent + 'static,
    ) -> Rc<Cell<bool>> {
        let live = Rc::new(Cell::new(true));
        let recognizer = Rc::downgrade(recognizer);
        let alive = Rc::clone(&live);
        let route: Rc<dyn Fn(&PointerEvent)> = Rc::new(move |event| {
            let Some(recognizer) = recognizer.upgrade() else {
                return;
            };
            let global = global(event);
            let dispatch = PointerDispatch::new(event, &global);
            if matches!(event, PointerEvent::Down(_)) {
                recognizer.add_pointer(dispatch);
            } else if alive.get() {
                recognizer.handle_event(dispatch);
            }
        });
        self.routes
            .borrow_mut()
            .push((only, Rc::clone(&live), route));
        live
    }

    fn send(&self, event: &PointerEvent) {
        self.binding
            .handle_pointer_event(event, |_| HitTestResult::new());
    }

    fn down_with(&self, pointer: u64, x: f64, y: f64, kind: PointerKind, pressure: f32) {
        let mut event = make_down_event_for_id(id(pointer), Offset::new(x, y), kind)
            .expect("valid fixture sample");
        if let PointerEvent::Down(data) = &mut event {
            data.sample.pressure = Some(
                flui_platform::input::pointer::Pressure::try_new(pressure)
                    .expect("valid pressure fixture"),
            );
        }
        self.send(&event);
    }

    fn down(&self, pointer: u64, x: f64, y: f64) {
        self.down_with(pointer, x, y, PointerKind::Touch, 0.5);
    }

    fn move_with(&self, pointer: u64, x: f64, y: f64, kind: PointerKind, pressure: f32) {
        let mut event = make_move_event_for_id(id(pointer), Offset::new(x, y), kind)
            .expect("valid fixture sample");
        if let PointerEvent::Move(data) = &mut event {
            {
                let sample = data.current().with_pressure(
                    flui_platform::input::pointer::Pressure::try_new(pressure)
                        .expect("valid pressure fixture"),
                );
                *data =
                    flui_interaction::events::PointerMove::new(data.pointer, data.buttons, sample)
                        .with_modifiers(data.modifiers)
                        .with_coalesced(data.coalesced().to_vec())
                        .with_predicted(data.predicted().to_vec());
            };
        }
        self.send(&event);
        self.frame();
    }

    fn move_to(&self, pointer: u64, x: f64, y: f64) {
        self.move_with(pointer, x, y, PointerKind::Touch, 0.5);
    }

    fn up_with(&self, pointer: u64, x: f64, y: f64, kind: PointerKind) {
        self.send(
            &make_up_event_for_id(id(pointer), Offset::new(x, y), kind)
                .expect("valid fixture sample"),
        );
    }

    fn up(&self, pointer: u64, x: f64, y: f64) {
        self.up_with(pointer, x, y, PointerKind::Touch);
    }

    fn cancel(&self, pointer: u64) {
        self.send(&make_cancel_event_for_id(id(pointer), PointerKind::Touch));
    }

    /// End of input/frame: flush coalesced moves, drain lone-member wins.
    fn frame(&self) {
        self.binding.flush_pending_moves();
        self.binding.drain_deferred_arena_resolutions();
    }

    fn advance(&self, ms: u64) {
        self.clock.advance(Duration::from_millis(ms));
    }
}

/// Run `op`, which must panic with a callback's payload.
fn expect_panic(what: &str, op: impl FnOnce()) {
    let result = catch_unwind(AssertUnwindSafe(op));
    assert!(result.is_err(), "{what}: the callback panic must propagate");
}

/// A one-shot panic switch for a callback.
fn trip(flag: &Cell<bool>, message: &str) {
    assert!(!flag.replace(false), "{message}");
}

fn run_rows(family: &str, rows: &[(&str, fn())]) {
    let mut failures = Vec::new();
    for (name, row) in rows {
        if catch_unwind(*row).is_err() {
            failures.push(*name);
        }
    }
    assert!(failures.is_empty(), "{family} rows failed: {failures:?}");
}

// ============================================================================
// Scale
// ============================================================================

#[derive(Default)]
struct ScaleLog {
    starts: Cell<usize>,
    updates: RefCell<Vec<ScaleUpdateDetails>>,
    ends: RefCell<Vec<ScaleEndDetails>>,
    cancels: Cell<usize>,
    panic_start: Cell<bool>,
    panic_update: Cell<bool>,
    panic_end: Cell<bool>,
}

impl ScaleLog {
    fn last_update(&self) -> ScaleUpdateDetails {
        self.updates.borrow().last().cloned().expect("an update")
    }

    fn all_finite(&self) -> bool {
        self.updates.borrow().iter().all(|u| {
            u.scale.is_finite()
                && u.horizontal_scale.is_finite()
                && u.vertical_scale.is_finite()
                && u.rotation.is_finite()
                && u.focal_point.is_finite()
        })
    }
}

fn scale_on(rig: &Rig) -> (Rc<ScaleGestureRecognizer>, Rc<ScaleLog>) {
    let log = Rc::new(ScaleLog::default());
    let (s, u, e, c) = (log.clone(), log.clone(), log.clone(), log.clone());
    let recognizer = ScaleGestureRecognizer::builder(rig.binding.arena().clone())
        .on_start(move |_| {
            s.starts.set(s.starts.get() + 1);
            trip(&s.panic_start, "scale start callback panic");
        })
        .on_update(move |d| {
            u.updates.borrow_mut().push(d);
            trip(&u.panic_update, "scale update callback panic");
        })
        .on_end(move |d| {
            e.ends.borrow_mut().push(d);
            trip(&e.panic_end, "scale end callback panic");
        })
        .on_cancel(move || c.cancels.set(c.cancels.get() + 1))
        .build();
    rig.attach(&recognizer, None);
    (recognizer, log)
}

/// The binding's native stream reaches the same Scale actor without fake Downs.
pub(crate) fn scale_recognizes_native_pan_zoom_source_lifecycle() {
    use flui_foundation::geometry::Point;
    use flui_platform::{
        EventTime,
        input::pointer::{
            DeviceId, PanZoomEvent, PanZoomPhase, PanZoomTransform, PointerPosition, PointerSource,
        },
    };
    let rig = Rig::new();
    let (_scale, log) = scale_on(&rig);
    let source = PointerSource::new(id(90), PointerKind::Touch)
        .with_device(DeviceId::try_from(19_u64).expect("nonzero device"));
    let packet = |millis: u64, phase| {
        PointerEvent::PanZoom(PanZoomEvent::new(
            source,
            EventTime::from_nanos(millis * 1_000_000),
            PointerPosition::try_new(Point::new(150.0, 120.0)).expect("finite focal point"),
            phase,
        ))
    };
    rig.send(&packet(0, PanZoomPhase::Start));
    for (millis, scale, rotation) in [(10, 1.2, 0.2), (20, 1.5, 0.4), (30, 1.5, 0.4)] {
        rig.send(&packet(
            millis,
            PanZoomPhase::Update(
                PanZoomTransform::try_new(scale, rotation).expect("finite native transform"),
            ),
        ));
    }
    rig.send(&packet(31, PanZoomPhase::End));
    assert_eq!(
        log.starts.get(),
        1,
        "native source has one recognition start"
    );
    assert_eq!(log.updates.borrow().len(), 3);
    let last = log.last_update();
    assert_eq!(last.scale, 1.5, "native transform is cumulative");
    assert_eq!(last.rotation, 0.4);
    assert_eq!(log.ends.borrow().len(), 1);
    assert_eq!(log.cancels.get(), 0);

    rig.send(&packet(40, PanZoomPhase::Start));
    rig.send(&packet(
        50,
        PanZoomPhase::Update(PanZoomTransform::try_new(1.1, 0.0).expect("finite native recovery")),
    ));
    rig.send(&packet(51, PanZoomPhase::Cancelled));
    assert_eq!(log.starts.get(), 2, "next source session is admitted");
    assert_eq!(log.ends.borrow().len(), 1, "cancellation does not complete");
    assert_eq!(log.cancels.get(), 1);
}

/// Two contacts 200 px apart on a horizontal line, spread to 300 px.
fn pinch_out(rig: &Rig, a: u64, b: u64) {
    rig.down(a, 100.0, 200.0);
    rig.down(b, 300.0, 200.0);
    rig.frame();
    rig.move_to(a, 50.0, 200.0);
    rig.move_to(b, 350.0, 200.0);
}

fn scale_axis_with_zero_baseline_holds_finite() {
    let rig = Rig::new();
    let (_scale, log) = scale_on(&rig);
    // Placed on one vertical line: the horizontal span starts at zero.
    rig.down(1, 200.0, 100.0);
    rig.down(2, 200.0, 300.0);
    rig.frame();
    rig.move_to(1, 200.0, 50.0);
    rig.move_to(2, 200.0, 350.0);
    rig.up(1, 200.0, 50.0);
    rig.up(2, 200.0, 350.0);
    assert!(log.starts.get() == 1 && log.all_finite());
    let last = log.last_update();
    assert_eq!(last.horizontal_scale, 1.0);
    assert!((last.vertical_scale - 1.5).abs() < 1e-9);
}

fn input_barrier_preserves_pinch_contacts_and_continuity() {
    for resampling in [false, true] {
        let rig = Rig::new();
        rig.binding
            .set_resampling_enabled(resampling)
            .expect("before contacts");
        let (_scale, log) = scale_on(&rig);
        rig.down(1, 100.0, 200.0);
        rig.down(2, 300.0, 200.0);
        rig.frame();
        for (left, right, expected) in [(50.0, 350.0, 1.5), (0.0, 400.0, 2.0)] {
            for (pointer, x) in [(1, left), (2, right)] {
                rig.send(
                    &make_move_event_for_id(id(pointer), Offset::new(x, 200.0), PointerKind::Touch)
                        .expect("finite pinch position"),
                );
            }
            assert_eq!(rig.binding.flush_pending_input(), 2);
            rig.binding.drain_deferred_arena_resolutions();
            assert!((log.last_update().scale - expected).abs() < 1e-9);
            assert_eq!(
                rig.binding.active_pointer_count(),
                2,
                "barrier must not end contact"
            );
            let updates = log.updates.borrow().len();
            assert_eq!(rig.binding.flush_pending_input(), 0);
            assert_eq!(log.updates.borrow().len(), updates, "no duplicate delivery");
        }
        rig.up(1, 0.0, 200.0);
        rig.up(2, 400.0, 200.0);
        assert_eq!(rig.binding.active_pointer_count(), 0);
        assert_eq!(log.starts.get(), 1);
        assert_eq!(log.ends.borrow().len(), 1);
        assert!(log.all_finite());
    }
}

fn scale_from_coincident_contacts_stays_finite() {
    let rig = Rig::new();
    let (_scale, log) = scale_on(&rig);
    rig.down(1, 200.0, 200.0);
    rig.down(2, 200.0, 200.0);
    rig.frame();
    rig.move_to(1, 150.0, 200.0);
    rig.move_to(2, 250.0, 200.0);
    rig.move_to(2, 300.0, 200.0);
    assert!(log.all_finite(), "{:?}", log.updates.borrow());
    assert_eq!(log.updates.borrow()[0].scale, 1.0);
    assert!(log.last_update().scale > 1.0);
}

fn scale_claims_the_second_contacts_arena() {
    let rig = Rig::new();
    let (_scale, log) = scale_on(&rig);
    // A pan that only sees the second contact competes for its arena.
    let pans = Rc::new(Cell::new(0));
    let counted = pans.clone();
    let pan = DragGestureRecognizer::builder(rig.binding.arena().clone(), DragAxis::Free)
        .on_start(move |_| counted.set(counted.get() + 1))
        .build();
    rig.attach(&pan, Some(2));
    rig.down(1, 100.0, 200.0);
    rig.down(2, 300.0, 200.0);
    rig.frame();
    rig.move_to(2, 400.0, 200.0);
    rig.move_to(2, 450.0, 200.0);
    rig.up(2, 450.0, 200.0);
    rig.up(1, 100.0, 200.0);
    assert_eq!(log.starts.get(), 1, "the scale starts");
    assert_eq!(pans.get(), 0, "the pinch's second contact is the scale's");
}

fn scale_that_won_its_first_contact_starts_on_the_second() {
    let rig = Rig::new();
    let (_scale, log) = scale_on(&rig);
    rig.down(1, 100.0, 200.0);
    rig.frame(); // a lone member wins the first contact by default
    rig.down(2, 300.0, 200.0);
    rig.frame();
    rig.move_to(1, 50.0, 200.0);
    rig.move_to(2, 350.0, 200.0);
    assert_eq!(log.starts.get(), 1);
    assert!((log.last_update().scale - 1.5).abs() < 1e-9);
}

fn scale_is_continuous_across_added_and_lifted_contacts() {
    let rig = Rig::new();
    let (_scale, log) = scale_on(&rig);
    pinch_out(&rig, 1, 2);
    assert!((log.last_update().scale - 1.5).abs() < 1e-9);
    // A third contact at the focal point halves nothing on its own.
    rig.down(3, 200.0, 200.0);
    rig.frame();
    rig.move_to(3, 200.5, 200.0);
    let with_three = log.last_update();
    assert_eq!(with_three.pointer_count, 3);
    assert!(
        (with_three.scale - 1.5).abs() < 0.01,
        "added contact jumped the scale to {}",
        with_three.scale
    );
    rig.up(3, 200.5, 200.0);
    rig.move_to(1, 50.5, 200.0);
    assert!(
        (log.last_update().scale - 1.5).abs() < 0.01,
        "lifted contact jumped the scale to {}",
        log.last_update().scale
    );
    rig.up(1, 50.5, 200.0);
    assert_eq!(
        log.ends.borrow().len(),
        1,
        "below two contacts the scale ends"
    );
}

fn scale_rotation_keeps_counting_past_half_a_turn() {
    let rig = Rig::new();
    let (_scale, log) = scale_on(&rig);
    let at = |angle_deg: f64, radius: f64| {
        let a = angle_deg.to_radians();
        (200.0 + radius * a.cos(), 200.0 + radius * a.sin())
    };
    rig.down(1, 300.0, 200.0);
    rig.down(2, 100.0, 200.0);
    rig.frame();
    // Pinch out to start, then turn the pair 220 degrees in 20-degree steps.
    rig.move_to(1, 360.0, 200.0);
    rig.move_to(2, 40.0, 200.0);
    for step in 1..=11 {
        let angle = f64::from(step) * 20.0;
        let (x1, y1) = at(angle, 160.0);
        let (x2, y2) = at(angle + 180.0, 160.0);
        rig.move_to(1, x1, y1);
        rig.move_to(2, x2, y2);
    }
    let rotation = log.last_update().rotation;
    assert!(
        (rotation - 220.0_f64.to_radians()).abs() < 1e-6,
        "rotation {rotation} rad, expected {}",
        220.0_f64.to_radians()
    );
    assert!(rotation > PI);
}

fn scale_start_panic_then_next_gesture() {
    let rig = Rig::new();
    let (_scale, log) = scale_on(&rig);
    log.panic_start.set(true);
    rig.down(1, 100.0, 200.0);
    rig.down(2, 300.0, 200.0);
    expect_panic("on_start", || rig.frame());
    rig.move_to(1, 50.0, 200.0);
    rig.up(1, 50.0, 200.0);
    rig.up(2, 300.0, 200.0);
    let ends = log.ends.borrow().len();
    pinch_out(&rig, 3, 4);
    rig.up(3, 50.0, 200.0);
    rig.up(4, 350.0, 200.0);
    assert_eq!(log.starts.get(), 2);
    assert_eq!(log.ends.borrow().len(), ends + 1);
}

fn scale_update_and_end_panics_then_next_gesture() {
    let rig = Rig::new();
    let (_scale, log) = scale_on(&rig);
    rig.down(1, 100.0, 200.0);
    rig.down(2, 300.0, 200.0);
    rig.frame();
    log.panic_update.set(true);
    expect_panic("on_update", || rig.move_to(1, 50.0, 200.0));
    rig.move_to(2, 350.0, 200.0);
    assert!((log.last_update().scale - 1.5).abs() < 1e-9);
    log.panic_end.set(true);
    expect_panic("on_end", || rig.up(1, 50.0, 200.0));
    rig.up(2, 350.0, 200.0);
    pinch_out(&rig, 3, 4);
    rig.up(3, 50.0, 200.0);
    assert_eq!(log.starts.get(), 2);
    assert_eq!(log.ends.borrow().len(), 2);
}

fn scale_cancel_mid_gesture_then_next_gesture() {
    let rig = Rig::new();
    let (_scale, log) = scale_on(&rig);
    pinch_out(&rig, 1, 2);
    rig.cancel(1);
    rig.move_to(2, 400.0, 200.0);
    rig.up(2, 400.0, 200.0);
    assert_eq!(log.cancels.get(), 1);
    assert!(log.ends.borrow().is_empty());
    let updates = log.updates.borrow().len();
    pinch_out(&rig, 3, 4);
    assert_eq!(log.starts.get(), 2);
    assert!(log.updates.borrow().len() > updates);
}

fn scale_ended_from_its_start_publishes_no_update() {
    let rig = Rig::new();
    let slot: Rc<RefCell<Option<Rc<ScaleGestureRecognizer>>>> = Rc::default();
    let log = Rc::new(ScaleLog::default());
    let (s, st, u, e) = (slot.clone(), log.clone(), log.clone(), log.clone());
    let scale = ScaleGestureRecognizer::builder(rig.binding.arena().clone())
        .on_start(move |_| {
            st.starts.set(st.starts.get() + 1);
            // Lifting one of two contacts from inside the start ends the scale.
            let ending = s.borrow_mut().take();
            if let Some(scale) = ending {
                let up = make_up_event_for_id(id(1), Offset::new(50.0, 200.0), PointerKind::Touch)
                    .expect("valid fixture sample");
                scale.handle_event(PointerDispatch::at_root(&up));
            }
        })
        .on_update(move |d| u.updates.borrow_mut().push(d))
        .on_end(move |d| e.ends.borrow_mut().push(d))
        .build();
    rig.attach(&scale, None);
    *slot.borrow_mut() = Some(Rc::clone(&scale));
    // A pan on the second contact keeps the arena contested, so the scale
    // starts by claiming it on the move that crosses the slop.
    let pan = DragGestureRecognizer::builder(rig.binding.arena().clone(), DragAxis::Free).build();
    rig.attach(&pan, Some(2));
    pinch_out(&rig, 1, 2);
    assert_eq!(log.starts.get(), 1);
    assert_eq!(log.ends.borrow().len(), 1, "the start ended the scale");
    assert!(
        log.updates.borrow().is_empty(),
        "no update after the gesture ended"
    );
}

/// A member that claims each contact in the arena the moment it goes down, or keeps its entries for
/// the test to resolve.
struct Claimant {
    arena: GestureArena,
    this: Weak<Claimant>,
    kept: Option<RefCell<Vec<GestureArenaEntry>>>,
}

impl Claimant {
    fn new(arena: GestureArena) -> Rc<Self> {
        Self::with(arena, None)
    }

    fn waiting(arena: GestureArena) -> Rc<Self> {
        Self::with(arena, Some(RefCell::default()))
    }

    fn with(arena: GestureArena, kept: Option<RefCell<Vec<GestureArenaEntry>>>) -> Rc<Self> {
        Rc::new_cyclic(|this| Self {
            arena,
            this: this.clone(),
            kept,
        })
    }
}

impl GestureArenaMember for Claimant {
    fn accept_gesture(&self, _: GestureContest) {}
    fn reject_gesture(&self, _: GestureContest) {}
}

impl GestureRecognizer for Claimant {
    fn takes_down(&self, _: PointerDispatch<'_>) -> Option<flui_interaction::gesture::DownTake> {
        Some(flui_interaction::gesture::DownTake::Press)
    }

    fn gestures(&self) -> flui_interaction::gesture::PointerGestures {
        flui_interaction::gesture::PointerGestures::NONE
    }
    fn add_pointer(&self, down: PointerDispatch<'_>) {
        let Some(pointer) = pointer_of(down.local) else {
            return;
        };
        let member = self.this.upgrade().expect("BUG: the claimant is alive");
        let entry = self.arena.add(id(pointer), &member);
        match &self.kept {
            Some(kept) => kept.borrow_mut().push(entry),
            None => entry.resolve(GestureDisposition::Accepted),
        }
    }

    fn handle_event(&self, _: PointerDispatch<'_>) {}

    fn cancel(&self) -> flui_interaction::gesture::CancelOutcome {
        flui_interaction::gesture::CancelOutcome::Idle
    }
}

fn scale_contact_lost_to_a_competitor_cancels_the_scale() {
    let rig = Rig::new();
    // A claimant that sees only the third contact takes its arena first.
    let claimant = Claimant::new(rig.binding.arena().clone());
    rig.attach(&claimant, Some(3));
    let (_scale, log) = scale_on(&rig);
    pinch_out(&rig, 1, 2);
    assert_eq!(log.starts.get(), 1);
    rig.down(3, 200.0, 250.0);
    rig.frame();
    assert_eq!(log.cancels.get(), 1, "losing a contact's arena cancels");
    let updates = log.updates.borrow().len();
    rig.move_to(1, 20.0, 200.0);
    rig.up(1, 20.0, 200.0);
    rig.up(2, 350.0, 200.0);
    rig.up(3, 200.0, 250.0);
    assert_eq!(
        log.updates.borrow().len(),
        updates,
        "a cancelled scale is over"
    );
    assert!(log.ends.borrow().is_empty());
    pinch_out(&rig, 4, 5);
    assert_eq!(log.starts.get(), 2, "the next gesture starts clean");
}

fn scale_disposed_from_its_update() {
    let rig = Rig::new();
    let slot: Rc<RefCell<Option<Rc<ScaleGestureRecognizer>>>> = Rc::default();
    let live_slot: Rc<RefCell<Option<Rc<Cell<bool>>>>> = Rc::default();
    let updates = Rc::new(Cell::new(0));
    let (s, l, n) = (slot.clone(), live_slot.clone(), updates.clone());
    let recognizer = ScaleGestureRecognizer::builder(rig.binding.arena().clone())
        .on_update(move |_| {
            n.set(n.get() + 1);
            if let Some(live) = l.borrow().as_ref() {
                live.set(false);
            }
            let retiring = s.borrow_mut().take();
            drop(retiring);
        })
        .build();
    *live_slot.borrow_mut() = Some(rig.attach(&recognizer, None));
    *slot.borrow_mut() = Some(recognizer);
    pinch_out(&rig, 1, 2);
    rig.up(1, 50.0, 200.0);
    rig.up(2, 350.0, 200.0);
    assert_eq!(updates.get(), 1, "a disposed scale publishes nothing more");
}

fn queue_move(rig: &Rig, pointer: u64, x: f64, y: f64) {
    rig.send(
        &make_move_event_for_id(id(pointer), Offset::new(x, y), PointerKind::Touch)
            .expect("valid fixture sample"),
    );
}

/// Both fingers of a pinch move between two frames: the pinch is measured
/// once, with both where they went, not once with only the first moved.
fn a_flush_measures_a_pinch_once_with_every_contact_moved() {
    let rig = Rig::new();
    let (_scale, log) = scale_on(&rig);
    pinch_out(&rig, 1, 2);
    let before = log.updates.borrow().len();
    queue_move(&rig, 1, 20.0, 200.0);
    queue_move(&rig, 2, 380.0, 200.0);
    rig.frame();
    let updates = log.updates.borrow();
    assert_eq!(
        updates.len(),
        before + 1,
        "one update for the two fingers of the frame"
    );
    let scale = updates.last().expect("an update").scale;
    assert!(
        (scale - 1.8).abs() < 1e-9,
        "the scale of the final spread, not of the first finger alone (1.65): {scale}"
    );
}

/// A finger that goes down, moves past the slop and is cancelled in one pointer frame began
/// nothing: the move the frame still held goes with the contact.
///
/// Red-check: apply the held moves before the cancel, and the scale starts, updates and cancels.
/// ```diff
/// src/gesture/recognizers/scale.rs
/// -        self.frame_moves.borrow_mut().clear();
/// +        drop(state);
/// +        self.settle_frame_moves();
/// +        let mut state = self.gesture_state.borrow_mut();
/// ```
fn a_cancel_in_the_frame_of_the_move_begins_no_scale() {
    let rig = Rig::new();
    let heard = Rc::new(Cell::new(0));
    let count = || {
        let heard = Rc::clone(&heard);
        move || heard.set(heard.get() + 1)
    };
    let (start, update, cancel) = (count(), count(), count());
    let recognizer = ScaleGestureRecognizer::builder(rig.binding.arena().clone())
        .start_mode(ScaleStartMode::PanOrScale)
        .on_start(move |_| start())
        .on_update(move |_| update())
        .on_cancel(cancel)
        .build();
    let _live = rig.attach(&recognizer, None);
    rig.down(1, 100.0, 100.0);
    rig.binding.pointer_frame(|| {
        for event in [
            make_move_event_for_id(id(1), Offset::new(180.0, 100.0), PointerKind::Touch)
                .expect("valid fixture sample"),
            make_cancel_event_for_id(id(1), PointerKind::Touch),
        ] {
            recognizer.handle_event(PointerDispatch::at_root(&event));
        }
    });
    assert_eq!(heard.get(), 0, "a cancelled contact began nothing");
}

/// A competitor takes one finger of a pinch in the pointer frame that moved it: the held move
/// leaves with the finger, so the scale neither claims the other finger nor starts.
///
/// Red-check: settle the held moves before the contact is removed, and the scale takes the second
/// finger from its rival, starts, updates and cancels.
/// ```diff
/// src/gesture/recognizers/scale.rs
/// -        let now = self.membership.arena().sample_now();
/// -        let mut state = self.gesture_state.borrow_mut();
/// -        let Some(index) = state.index_of(pointer) else {
/// +        self.settle_frame_moves();
/// +        let now = self.membership.arena().sample_now();
/// +        let mut state = self.gesture_state.borrow_mut();
/// +        let Some(index) = state.index_of(pointer) else {
///              return;
///          };
///          if state.contacts[index].id != id {
///              return;
///          }
///          if state.phase == ScalePhase::Started {
/// ```
fn a_loss_in_the_frame_of_the_move_begins_no_scale() {
    let rig = Rig::new();
    let arena = rig.binding.arena().clone();
    let rival = Claimant::waiting(arena.clone());
    let _live = rig.attach(&rival, None);
    let (scale, log) = scale_on(&rig);
    rig.down(1, 100.0, 200.0);
    rig.down(2, 300.0, 200.0);
    rig.binding.pointer_frame(|| {
        let event = make_move_event_for_id(id(1), Offset::new(20.0, 200.0), PointerKind::Touch)
            .expect("valid fixture sample");
        scale.handle_event(PointerDispatch::at_root(&event));
        let entry = rival.kept.as_ref().expect("a waiting rival").borrow()[0].clone();
        entry.resolve(GestureDisposition::Accepted);
    });
    assert_eq!(
        (
            log.starts.get(),
            log.updates.borrow().len(),
            log.cancels.get()
        ),
        (0, 0, 0),
        "starts, updates and cancels of a scale that lost a finger"
    );
    assert!(
        arena.contains(id(2)),
        "the second finger's contest is still open"
    );
}

/// A callback that fails while the moves a frame held are settled before an Up does not cost the
/// Up: the finger is lifted, and the next gesture starts with two contacts.
///
/// Red-check: let the failure leave before the contact is lifted, and the next pinch counts three.
/// ```diff
/// src/gesture/recognizers/scale.rs
/// -        let mut first = caught(|| self.settle_frame_moves());
/// -        keep_first(&mut first, caught(then), "scale contact change");
/// +        self.settle_frame_moves();
/// +        let mut first = caught(then);
/// ```
fn a_failed_start_from_held_moves_still_lifts_the_finger() {
    let rig = Rig::new();
    let counts = Rc::new(RefCell::new(Vec::new()));
    let log = Rc::clone(&counts);
    let recognizer = ScaleGestureRecognizer::builder(rig.binding.arena().clone())
        .start_mode(ScaleStartMode::PanOrScale)
        .on_start(move |start| {
            log.borrow_mut().push(start.pointer_count);
            assert!(log.borrow().len() > 1, "the first start fails");
        })
        .build();
    let _live = rig.attach(&recognizer, None);
    rig.down(1, 100.0, 100.0);
    expect_panic("the held start", || {
        rig.binding.pointer_frame(|| {
            for event in [
                make_move_event_for_id(id(1), Offset::new(180.0, 100.0), PointerKind::Touch)
                    .expect("valid fixture sample"),
                make_up_event_for_id(id(1), Offset::new(180.0, 100.0), PointerKind::Touch)
                    .expect("valid fixture sample"),
            ] {
                recognizer.handle_event(PointerDispatch::at_root(&event));
            }
        });
    });
    pinch_out(&rig, 2, 3);
    rig.up(2, 50.0, 200.0);
    rig.up(3, 350.0, 200.0);
    assert_eq!(*counts.borrow(), [1, 2]);
}

/// A frame the platform reported delivers every event in order, with the
/// frame open for each, and ends once however many events panic.
fn a_pointer_frame_delivers_every_event_and_closes_after_a_failure() {
    let rig = Rig::new();
    let arena = rig.binding.arena().clone();
    let seen = Rc::new(RefCell::new(Vec::new()));
    let log = Rc::clone(&seen);
    let inside = arena.clone();
    rig.binding
        .pointer_router()
        .add_global_handler(Rc::new(move |event: &PointerEvent| {
            let pointer = pointer_of(event).expect("a contact event");
            log.borrow_mut().push((pointer, inside.in_pointer_frame()));
            assert!(pointer != 1, "the first contact's handler fails");
        }));
    let frame = [
        make_down_event_for_id(id(1), Offset::new(10.0, 10.0), PointerKind::Touch)
            .expect("valid fixture sample"),
        make_down_event_for_id(id(2), Offset::new(90.0, 10.0), PointerKind::Touch)
            .expect("valid fixture sample"),
    ];
    expect_panic("a frame event", || {
        rig.binding.dispatch_pointer_frame_on(
            flui_interaction::ids::InputSurface::Window,
            &frame,
            |_| HitTestResult::new(),
        );
    });
    assert_eq!(
        *seen.borrow(),
        [(1, true), (2, true)],
        "the second event of the frame is delivered after the first failed"
    );
    assert!(
        !arena.in_pointer_frame(),
        "the frame ended with the failure"
    );
}

#[test]
fn scale_publishes_finite_continuous_values_and_owns_its_contacts() {
    run_rows(
        "scale",
        &[
            (
                "input barrier preserves contacts",
                input_barrier_preserves_pinch_contacts_and_continuity,
            ),
            (
                "native pan zoom lifecycle",
                scale_recognizes_native_pan_zoom_source_lifecycle as fn(),
            ),
            (
                "extreme finite contacts",
                scale_measures_extreme_finite_contacts,
            ),
            (
                "three contacts at the largest coordinate",
                scale_measures_three_contacts_at_the_largest_coordinate,
            ),
            (
                "contacts spanning the whole range",
                scale_measures_contacts_spanning_the_whole_range,
            ),
            (
                "zero horizontal baseline",
                scale_axis_with_zero_baseline_holds_finite,
            ),
            (
                "coincident contacts",
                scale_from_coincident_contacts_stays_finite,
            ),
            (
                "second contact's arena",
                scale_claims_the_second_contacts_arena,
            ),
            (
                "won first contact by default",
                scale_that_won_its_first_contact_starts_on_the_second,
            ),
            (
                "added and lifted contacts",
                scale_is_continuous_across_added_and_lifted_contacts,
            ),
            (
                "rotation past half a turn",
                scale_rotation_keeps_counting_past_half_a_turn,
            ),
            ("start panic", scale_start_panic_then_next_gesture),
            (
                "update and end panics",
                scale_update_and_end_panics_then_next_gesture,
            ),
            ("cancel", scale_cancel_mid_gesture_then_next_gesture),
            (
                "contact lost to a competitor",
                scale_contact_lost_to_a_competitor_cancels_the_scale,
            ),
            ("dispose from update", scale_disposed_from_its_update),
            (
                "ended from its start",
                scale_ended_from_its_start_publishes_no_update,
            ),
            (
                "a flush measures a pinch once",
                a_flush_measures_a_pinch_once_with_every_contact_moved,
            ),
            (
                "a cancel in the frame of the move",
                a_cancel_in_the_frame_of_the_move_begins_no_scale,
            ),
            (
                "a loss in the frame of the move",
                a_loss_in_the_frame_of_the_move_begins_no_scale,
            ),
            (
                "a failed start from held moves",
                a_failed_start_from_held_moves_still_lifts_the_finger,
            ),
            (
                "a pointer frame delivers every event",
                a_pointer_frame_delivers_every_event_and_closes_after_a_failure,
            ),
        ],
    );
}

// ============================================================================
// Force press
// ============================================================================

#[derive(Default)]
struct PressLog {
    starts: Cell<usize>,
    updates: Cell<usize>,
    peaks: Cell<usize>,
    ends: Cell<usize>,
    panic_start: Cell<bool>,
}

fn press_on(rig: &Rig) -> (Rc<ForcePressGestureRecognizer>, Rc<PressLog>) {
    let log = Rc::new(PressLog::default());
    let (s, p, u, e) = (log.clone(), log.clone(), log.clone(), log.clone());
    let recognizer = ForcePressGestureRecognizer::builder(rig.binding.arena().clone())
        .on_start(move |_| {
            s.starts.set(s.starts.get() + 1);
            trip(&s.panic_start, "force press start callback panic");
        })
        .on_peak(move |_| p.peaks.set(p.peaks.get() + 1))
        .on_update(move |_| u.updates.set(u.updates.get() + 1))
        .on_end(move |_| e.ends.set(e.ends.get() + 1))
        .build();
    (recognizer, log)
}

/// A pen with a real sensor pressing at `pressures`, in place.
fn press(rig: &Rig, pointer: u64, pressures: &[f32]) {
    rig.down_with(
        pointer,
        100.0,
        100.0,
        PointerKind::Pen {
            tool: flui_platform::input::pointer::PenTool::Tip,
        },
        0.2,
    );
    rig.frame();
    for &pressure in pressures {
        rig.move_with(
            pointer,
            100.0,
            100.0,
            PointerKind::Pen {
                tool: flui_platform::input::pointer::PenTool::Tip,
            },
            pressure,
        );
    }
    rig.up_with(
        pointer,
        100.0,
        100.0,
        PointerKind::Pen {
            tool: flui_platform::input::pointer::PenTool::Tip,
        },
    );
}

fn sensorless_contacts_never_force_press() {
    for kind in [PointerKind::Mouse, PointerKind::Touch] {
        let rig = Rig::new();
        let (press, log) = press_on(&rig);
        rig.attach(&press, None);
        rig.send(
            &make_down_event_for_id(id(1), Offset::new(100.0, 100.0), kind)
                .expect("finite sensorless Down"),
        );
        rig.frame();
        rig.send(
            &make_move_event_for_id(id(1), Offset::new(100.0, 100.0), kind)
                .expect("finite sensorless Move"),
        );
        rig.frame();
        rig.up_with(1, 100.0, 100.0, kind);
        assert_eq!(
            log.starts.get(),
            0,
            "{kind:?} without a declared sensor must not force press"
        );
    }
}

fn force_press_claims_the_arena_before_starting() {
    let rig = Rig::new();
    let taps = Rc::new(Cell::new(0));
    let counted = taps.clone();
    let tap = TapGestureRecognizer::builder(rig.binding.arena().clone())
        .on_tap(move |_| counted.set(counted.get() + 1))
        .build();
    rig.attach(&tap, None);
    let (press_rec, log) = press_on(&rig);
    rig.attach(&press_rec, None);
    press(&rig, 1, &[0.3, 0.7, 0.9]);
    assert_eq!(
        (log.starts.get(), log.peaks.get(), log.ends.get()),
        (1, 1, 1)
    );
    assert_eq!(taps.get(), 0, "a force press that started owns the contact");
}

fn force_press_start_panic_then_next_press() {
    let rig = Rig::new();
    let (press_rec, log) = press_on(&rig);
    rig.attach(&press_rec, None);
    log.panic_start.set(true);
    rig.down_with(
        1,
        100.0,
        100.0,
        PointerKind::Pen {
            tool: flui_platform::input::pointer::PenTool::Tip,
        },
        0.2,
    );
    rig.frame();
    expect_panic("on_start", || {
        rig.move_with(
            1,
            100.0,
            100.0,
            PointerKind::Pen {
                tool: flui_platform::input::pointer::PenTool::Tip,
            },
            0.7,
        );
    });
    rig.up_with(
        1,
        100.0,
        100.0,
        PointerKind::Pen {
            tool: flui_platform::input::pointer::PenTool::Tip,
        },
    );
    press(&rig, 2, &[0.7]);
    assert_eq!(log.starts.get(), 2);
    assert_eq!(log.ends.get(), 2);
}

fn force_press_start_panic_still_delivers_peak_and_end() {
    let rig = Rig::new();
    let (press_rec, log) = press_on(&rig);
    rig.attach(&press_rec, None);
    log.panic_start.set(true);
    rig.down_with(
        1,
        100.0,
        100.0,
        PointerKind::Pen {
            tool: flui_platform::input::pointer::PenTool::Tip,
        },
        0.2,
    );
    rig.frame(); // the lone member wins by default
    // Start and peak are one transition; the start's panic must not drop the peak.
    expect_panic("on_start", || {
        rig.move_with(
            1,
            100.0,
            100.0,
            PointerKind::Pen {
                tool: flui_platform::input::pointer::PenTool::Tip,
            },
            0.9,
        );
    });
    rig.up_with(
        1,
        100.0,
        100.0,
        PointerKind::Pen {
            tool: flui_platform::input::pointer::PenTool::Tip,
        },
    );
    assert_eq!(
        (log.starts.get(), log.peaks.get(), log.ends.get()),
        (1, 1, 1)
    );
}

fn force_press_cancel_ends_once() {
    let rig = Rig::new();
    let (press_rec, log) = press_on(&rig);
    rig.attach(&press_rec, None);
    rig.down_with(
        1,
        100.0,
        100.0,
        PointerKind::Pen {
            tool: flui_platform::input::pointer::PenTool::Tip,
        },
        0.2,
    );
    rig.frame();
    rig.move_with(
        1,
        100.0,
        100.0,
        PointerKind::Pen {
            tool: flui_platform::input::pointer::PenTool::Tip,
        },
        0.7,
    );
    rig.cancel(1);
    assert_eq!((log.starts.get(), log.ends.get()), (1, 1));
    press(&rig, 2, &[0.7]);
    assert_eq!((log.starts.get(), log.ends.get()), (2, 2));
}

fn force_press_released_from_its_start_publishes_no_peak() {
    let rig = Rig::new();
    let slot: Rc<RefCell<Option<Rc<ForcePressGestureRecognizer>>>> = Rc::default();
    let log = Rc::new(PressLog::default());
    let (s, st, p, e) = (slot.clone(), log.clone(), log.clone(), log.clone());
    let recognizer = ForcePressGestureRecognizer::builder(rig.binding.arena().clone())
        .on_start(move |_| {
            st.starts.set(st.starts.get() + 1);
            let ending = s.borrow_mut().take();
            if let Some(recognizer) = ending {
                let up = make_up_event_for_id(id(1), Offset::new(100.0, 100.0), PointerKind::Touch)
                    .expect("valid fixture sample");
                recognizer.handle_event(PointerDispatch::at_root(&up));
                let at = Offset::new(100.0, 100.0);
                let down = make_down_event_for_id(
                    id(1),
                    at,
                    PointerKind::Pen {
                        tool: flui_platform::input::pointer::PenTool::Tip,
                    },
                )
                .expect("valid fixture sample");
                recognizer.add_pointer(PointerDispatch::at_root(&down));
            }
        })
        .on_peak(move |_| p.peaks.set(p.peaks.get() + 1))
        .on_end(move |_| e.ends.set(e.ends.get() + 1))
        .build();
    rig.attach(&recognizer, None);
    *slot.borrow_mut() = Some(Rc::clone(&recognizer));
    rig.down_with(
        1,
        100.0,
        100.0,
        PointerKind::Pen {
            tool: flui_platform::input::pointer::PenTool::Tip,
        },
        0.2,
    );
    rig.frame(); // the lone member wins by default
    // Start and peak in one sample; the start retires the press.
    rig.move_with(
        1,
        100.0,
        100.0,
        PointerKind::Pen {
            tool: flui_platform::input::pointer::PenTool::Tip,
        },
        0.9,
    );
    assert_eq!(
        (log.starts.get(), log.peaks.get(), log.ends.get()),
        (1, 0, 1),
        "no peak after the press ended"
    );
}

fn force_press_disposed_from_its_start() {
    let rig = Rig::new();
    let slot: Rc<RefCell<Option<Rc<ForcePressGestureRecognizer>>>> = Rc::default();
    let live_slot: Rc<RefCell<Option<Rc<Cell<bool>>>>> = Rc::default();
    let ends = Rc::new(Cell::new(0));
    let (s, l, e) = (slot.clone(), live_slot.clone(), ends.clone());
    let recognizer = ForcePressGestureRecognizer::builder(rig.binding.arena().clone())
        .on_start(move |_| {
            if let Some(live) = l.borrow().as_ref() {
                live.set(false);
            }
            let retiring = s.borrow_mut().take();
            drop(retiring);
        })
        .on_end(move |_| e.set(e.get() + 1))
        .build();
    *live_slot.borrow_mut() = Some(rig.attach(&recognizer, None));
    *slot.borrow_mut() = Some(recognizer);
    press(&rig, 1, &[0.7, 0.9]);
    assert_eq!(ends.get(), 0, "a disposed force press reports nothing more");
}

#[test]
fn force_press_needs_a_sensor_and_the_arena() {
    run_rows(
        "force press",
        &[
            ("sensor-less 0.5", sensorless_contacts_never_force_press),
            (
                "declared constant sensor",
                declared_constant_pressure_sensor_force_presses,
            ),
            (
                "claims the arena",
                force_press_claims_the_arena_before_starting,
            ),
            ("start panic", force_press_start_panic_then_next_press),
            (
                "start panic keeps peak and end",
                force_press_start_panic_still_delivers_peak_and_end,
            ),
            ("cancel", force_press_cancel_ends_once),
            ("dispose from start", force_press_disposed_from_its_start),
            (
                "released from its start",
                force_press_released_from_its_start_publishes_no_peak,
            ),
            (
                "mouse at full pressure",
                a_mouse_at_full_pressure_never_force_presses,
            ),
            (
                "touch at constant full pressure",
                a_touch_at_constant_full_pressure_never_force_presses,
            ),
            (
                "non-finite pressure ignored",
                force_press_ignores_a_non_finite_pressure_sample,
            ),
        ],
    );
}

// ============================================================================
// Tap and drag
// ============================================================================

#[derive(Default)]
struct TapDragLog {
    events: RefCell<Vec<String>>,
    counts: RefCell<Vec<u32>>,
    panic_down: Cell<bool>,
    panic_up: Cell<bool>,
    panic_update: Cell<bool>,
}

impl TapDragLog {
    fn count(&self, name: &str) -> usize {
        self.events.borrow().iter().filter(|e| *e == name).count()
    }
}

fn tap_drag_on(rig: &Rig) -> (Rc<TapAndDragGestureRecognizer>, Rc<TapDragLog>) {
    let log = Rc::new(TapDragLog::default());
    let push = |log: &Rc<TapDragLog>, name: &'static str| {
        let log = log.clone();
        move || log.events.borrow_mut().push(name.to_owned())
    };
    let (start, end, cancel) = (push(&log, "start"), push(&log, "end"), push(&log, "cancel"));
    let (down_log, up_log, update_log) = (log.clone(), log.clone(), log.clone());
    let recognizer = TapAndDragGestureRecognizer::builder(rig.binding.arena().clone())
        .on_tap_down(move |_| {
            down_log.events.borrow_mut().push("down".to_owned());
            trip(&down_log.panic_down, "tap-and-drag down callback panic");
        })
        .on_tap_up(move |d| {
            up_log.events.borrow_mut().push("up".to_owned());
            up_log.counts.borrow_mut().push(d.consecutive_tap_count);
            trip(&up_log.panic_up, "tap-and-drag up callback panic");
        })
        .on_drag_start(move |_| start())
        .on_drag_update(move |_| {
            update_log.events.borrow_mut().push("update".to_owned());
            trip(
                &update_log.panic_update,
                "tap-and-drag update callback panic",
            );
        })
        .on_drag_end(move |_| end())
        .on_cancel(cancel)
        .build();
    (recognizer, log)
}

fn click(rig: &Rig, x: f64, y: f64) {
    rig.down_with(1, x, y, PointerKind::Mouse, 0.5);
    rig.frame();
    rig.up_with(1, x, y, PointerKind::Mouse);
    rig.frame();
}

fn tap_wins_against_a_later_tap_recognizer() {
    let rig = Rig::new();
    let (tad, log) = tap_drag_on(&rig);
    rig.attach(&tad, None);
    let taps = Rc::new(Cell::new(0));
    let counted = taps.clone();
    let tap = TapGestureRecognizer::builder(rig.binding.arena().clone())
        .on_tap(move |_| counted.set(counted.get() + 1))
        .build();
    rig.attach(&tap, None);
    rig.down(1, 100.0, 100.0);
    rig.frame();
    rig.up(1, 100.0, 100.0);
    rig.frame();
    assert_eq!(*log.events.borrow(), ["down", "up"]);
    assert_eq!(taps.get(), 0);
}

fn drag_claims_the_arena_before_starting() {
    let rig = Rig::new();
    let (tad, log) = tap_drag_on(&rig);
    rig.attach(&tad, None);
    let pans = Rc::new(Cell::new(0));
    let counted = pans.clone();
    let pan = DragGestureRecognizer::builder(rig.binding.arena().clone(), DragAxis::Free)
        .on_start(move |_| counted.set(counted.get() + 1))
        .build();
    rig.attach(&pan, None);
    rig.down(1, 100.0, 100.0);
    rig.frame();
    rig.move_to(1, 200.0, 100.0);
    rig.move_to(1, 220.0, 100.0);
    rig.up(1, 220.0, 100.0);
    assert_eq!(
        *log.events.borrow(),
        ["down", "start", "update", "update", "end"]
    );
    assert_eq!(pans.get(), 0, "the competing pan lost the claimed contact");
}

fn consecutive_clicks_count_up_and_reset() {
    let rig = Rig::new();
    let (tad, log) = tap_drag_on(&rig);
    rig.attach(&tad, None);
    click(&rig, 100.0, 100.0);
    rig.advance(100);
    click(&rig, 102.0, 100.0);
    rig.advance(100);
    click(&rig, 101.0, 101.0);
    rig.advance(1000);
    click(&rig, 100.0, 100.0);
    rig.advance(100);
    click(&rig, 400.0, 100.0);
    assert_eq!(*log.counts.borrow(), [1, 2, 3, 1, 1]);
}

fn tap_up_panic_then_next_tap() {
    let rig = Rig::new();
    let (tad, log) = tap_drag_on(&rig);
    rig.attach(&tad, None);
    rig.down(1, 100.0, 100.0);
    rig.frame();
    log.panic_up.set(true);
    expect_panic("on_tap_up", || rig.up(1, 100.0, 100.0));
    rig.down(2, 100.0, 100.0);
    rig.frame();
    rig.up(2, 100.0, 100.0);
    assert_eq!(log.count("up"), 2);
}

fn drag_update_panic_then_drag_continues() {
    let rig = Rig::new();
    let (tad, log) = tap_drag_on(&rig);
    rig.attach(&tad, None);
    rig.down(1, 100.0, 100.0);
    rig.frame();
    log.panic_update.set(true);
    expect_panic("on_drag_update", || rig.move_to(1, 200.0, 100.0));
    rig.move_to(1, 220.0, 100.0);
    rig.up(1, 220.0, 100.0);
    assert_eq!((log.count("start"), log.count("end")), (1, 1));
    click(&rig, 100.0, 100.0);
    assert_eq!(log.count("up"), 1);
}

fn tap_down_panic_still_starts_and_ends_the_drag() {
    let rig = Rig::new();
    let (tad, log) = tap_drag_on(&rig);
    rig.attach(&tad, None);
    // A competing pan keeps the arena open, so the claim delivers tap-down,
    // drag-start and the first update as one transition.
    let pan = DragGestureRecognizer::builder(rig.binding.arena().clone(), DragAxis::Free).build();
    rig.attach(&pan, None);
    rig.down(1, 100.0, 100.0);
    rig.frame();
    log.panic_down.set(true);
    expect_panic("on_tap_down", || rig.move_to(1, 200.0, 100.0));
    rig.move_to(1, 220.0, 100.0);
    rig.up(1, 220.0, 100.0);
    assert_eq!(
        *log.events.borrow(),
        ["down", "start", "update", "update", "end"]
    );
}

fn tap_down_panic_still_delivers_the_tap_up() {
    let rig = Rig::new();
    let (tad, log) = tap_drag_on(&rig);
    rig.attach(&tad, None);
    // A competing tap keeps the arena open until the sweep on up, which
    // delivers tap-down and tap-up together.
    let tap = TapGestureRecognizer::builder(rig.binding.arena().clone())
        .on_tap(|_| {})
        .build();
    rig.attach(&tap, None);
    rig.down(1, 100.0, 100.0);
    rig.frame();
    log.panic_down.set(true);
    expect_panic("on_tap_down", || rig.up(1, 100.0, 100.0));
    assert_eq!(*log.events.borrow(), ["down", "up"]);
}

fn tap_down_admitting_the_next_contact_keeps_the_tap_up() {
    let rig = Rig::new();
    let slot: Rc<RefCell<Option<Rc<TapAndDragGestureRecognizer>>>> = Rc::default();
    let log = Rc::new(TapDragLog::default());
    let (s, d, u) = (slot.clone(), log.clone(), log.clone());
    let tad = TapAndDragGestureRecognizer::builder(rig.binding.arena().clone())
        .on_tap_down(move |_| {
            d.events.borrow_mut().push("down".to_owned());
            // The next contact arrives while the completed tap is delivered.
            let ending = s.borrow_mut().take();
            if let Some(tad) = ending {
                let at = Offset::new(300.0, 100.0);
                let down = make_down_event_for_id(id(2), at, PointerKind::Touch)
                    .expect("valid fixture sample");
                tad.add_pointer(PointerDispatch::at_root(&down));
            }
        })
        .on_tap_up(move |details| {
            u.events.borrow_mut().push("up".to_owned());
            u.counts.borrow_mut().push(details.consecutive_tap_count);
        })
        .build();
    rig.attach(&tad, None);
    *slot.borrow_mut() = Some(Rc::clone(&tad));
    // A competing tap keeps the arena open until the sweep on up, which
    // delivers tap-down and tap-up together.
    let tap = TapGestureRecognizer::builder(rig.binding.arena().clone()).build();
    rig.attach(&tap, None);
    rig.down(1, 100.0, 100.0);
    rig.frame();
    rig.up(1, 100.0, 100.0);
    assert_eq!(*log.events.borrow(), ["down", "up"]);
    assert_eq!(*log.counts.borrow(), [1]);
}

/// The checked wire refuses nonfinite global samples before dispatch; a valid
/// sample remains deliverable after that refusal.
fn nan_after_down(event: &PointerEvent) -> PointerEvent {
    let pointer = id(pointer_of(event).expect("event carries an id"));
    let nan = Offset::new(f64::NAN, f64::NAN);
    match event {
        PointerEvent::Move(_) => {
            assert!(
                make_move_event_for_id(pointer, nan, PointerKind::Touch).is_err(),
                "checked wire refuses NaN Move"
            );
            event.clone()
        }
        PointerEvent::Up(_) => {
            assert!(
                make_up_event_for_id(pointer, nan, PointerKind::Touch).is_err(),
                "checked wire refuses NaN Up"
            );
            event.clone()
        }
        _ => event.clone(),
    }
}

fn tap_drag_publishes_no_non_finite_global_position() {
    let rig = Rig::new();
    let globals: Rc<RefCell<Vec<Offset<f64>>>> = Rc::default();
    let (s, u, e, t) = (
        globals.clone(),
        globals.clone(),
        globals.clone(),
        globals.clone(),
    );
    let tad = TapAndDragGestureRecognizer::builder(rig.binding.arena().clone())
        .on_drag_start(move |d| s.borrow_mut().push(d.global_position))
        .on_drag_update(move |d| u.borrow_mut().push(d.global_position))
        .on_drag_end(move |d| e.borrow_mut().push(d.global_position))
        .on_tap_up(move |d| t.borrow_mut().push(d.global_position))
        .build();
    rig.attach_with_global(&tad, None, nan_after_down);
    rig.down(1, 100.0, 100.0);
    rig.frame();
    rig.move_to(1, 200.0, 100.0);
    rig.move_to(1, 220.0, 100.0);
    rig.up(1, 220.0, 100.0);
    rig.down(2, 100.0, 100.0);
    rig.frame();
    rig.up(2, 100.0, 100.0);
    let globals = globals.borrow();
    assert_eq!(globals.len(), 5, "start, two updates, end, tap up");
    assert!(globals.iter().all(|g| g.is_finite()), "{globals:?}");
}

fn cancel_mid_drag_cancels_once() {
    let rig = Rig::new();
    let (tad, log) = tap_drag_on(&rig);
    rig.attach(&tad, None);
    rig.down(1, 100.0, 100.0);
    rig.frame();
    rig.move_to(1, 200.0, 100.0);
    rig.cancel(1);
    assert_eq!((log.count("cancel"), log.count("end")), (1, 0));
    click(&rig, 100.0, 100.0);
    assert_eq!(log.count("up"), 1);
}

fn finite_tap_drag_inputs_cannot_publish_overflowing_motion() {
    for (initial, first, later, measured_history, fail_cancel) in [
        (-f64::MAX, f64::MAX, None, None, false),
        (0.0, -f64::MAX, Some(f64::MAX), None, false),
        (-f64::MAX, f64::MAX, None, None, true),
        (0.0, -f64::MAX, Some(f64::MAX), None, true),
        (-f64::MAX, -f64::MAX, None, Some(f64::MAX), false),
        (-f64::MAX, -f64::MAX, None, Some(f64::MAX), true),
        (
            -f64::MAX,
            -f64::MAX / 2.0,
            Some(-f64::MAX / 2.0),
            Some(f64::MAX),
            false,
        ),
        (
            -f64::MAX,
            -f64::MAX / 2.0,
            Some(-f64::MAX / 2.0),
            Some(f64::MAX),
            true,
        ),
    ] {
        let arena = GestureArena::new();
        let deltas = Rc::new(RefCell::new(Vec::<Offset<f64>>::new()));
        let observed = deltas.clone();
        let starts = Rc::new(Cell::new(0_usize));
        let started = starts.clone();
        let cancelled = Rc::new(Cell::new(0));
        let cancellation = cancelled.clone();
        let fail = Rc::new(Cell::new(fail_cancel));
        let cancel_failure = fail;
        let recognizer = TapAndDragGestureRecognizer::builder(arena.clone())
            .on_drag_start(move |_| started.set(started.get() + 1))
            .on_drag_update(move |details| observed.borrow_mut().push(details.delta))
            .on_cancel(move || {
                cancellation.set(cancellation.get() + 1);
                assert!(
                    !cancel_failure.replace(false),
                    "overflow cancellation failure"
                );
            })
            .build();
        let down = make_down_event_for_id(id(1), Offset::new(initial, 0.0), PointerKind::Touch)
            .expect("finite Down is admitted by checked vocabulary");
        recognizer.add_pointer(PointerDispatch::at_root(&down));
        arena.close(id(1));
        arena.drain_deferred_resolutions();
        let result = catch_unwind(AssertUnwindSafe(|| {
            for (index, x) in std::iter::once(first).chain(later).enumerate() {
                let mut movement =
                    make_move_event_for_id(id(1), Offset::new(x, 0.0), PointerKind::Touch)
                        .expect("finite Move is admitted by checked vocabulary");
                if index == usize::from(later.is_some())
                    && let Some(x) = measured_history
                {
                    let historical =
                        make_move_event_for_id(id(1), Offset::new(x, 0.0), PointerKind::Touch)
                            .expect("finite measured history endpoint");
                    let (PointerEvent::Move(current), PointerEvent::Move(older)) =
                        (&mut movement, historical)
                    else {
                        unreachable!("Move fixture");
                    };
                    *current = current.clone().with_coalesced(vec![*older.current()]);
                }
                recognizer.handle_event(PointerDispatch::at_root(&movement));
            }
        }));
        assert!(
            deltas.borrow().iter().all(|delta| delta.is_finite()),
            "finite input must not publish infinite delta: {:?}",
            *deltas.borrow()
        );
        assert_eq!(
            cancelled.get(),
            1,
            "invalid derived displacement cancels the contact once"
        );
        assert_eq!(
            starts.get(),
            usize::from(later.is_some()),
            "overflowing measured history must not start a new drag"
        );
        if fail_cancel {
            let payload = result.expect_err("cancellation callback failure propagates");
            assert_eq!(
                payload.downcast_ref::<&str>(),
                Some(&"overflow cancellation failure")
            );
        } else {
            result.expect("finite-input refusal does not panic");
        }
        assert_eq!(
            recognizer.cancel(),
            flui_interaction::gesture::CancelOutcome::Idle
        );
        deltas.borrow_mut().clear();
        let down = make_down_event_for_id(id(1), Offset::ZERO, PointerKind::Touch)
            .expect("finite recovery Down");
        recognizer.add_pointer(PointerDispatch::at_root(&down));
        arena.close(id(1));
        arena.drain_deferred_resolutions();
        let movement = make_move_event_for_id(id(1), Offset::new(40.0, 0.0), PointerKind::Touch)
            .expect("finite recovery Move");
        recognizer.handle_event(PointerDispatch::at_root(&movement));
        let up = make_up_event_for_id(id(1), Offset::new(40.0, 0.0), PointerKind::Touch)
            .expect("finite recovery Up");
        recognizer.handle_event(PointerDispatch::at_root(&up));
        assert_eq!(
            &*deltas.borrow(),
            &[Offset::new(40.0, 0.0)],
            "same-ID recovery delivers actual finite displacement"
        );
        assert_eq!(cancelled.get(), 1);
        assert_eq!(
            starts.get(),
            usize::from(later.is_some()) + 1,
            "same-ID recovery admits a fresh healthy drag"
        );
    }
}

fn tap_drag_disposed_from_its_drag_start() {
    let rig = Rig::new();
    let slot: Rc<RefCell<Option<Rc<TapAndDragGestureRecognizer>>>> = Rc::default();
    let live_slot: Rc<RefCell<Option<Rc<Cell<bool>>>>> = Rc::default();
    let later = Rc::new(Cell::new(0));
    let (s, l, n, m) = (
        slot.clone(),
        live_slot.clone(),
        later.clone(),
        later.clone(),
    );
    let recognizer = TapAndDragGestureRecognizer::builder(rig.binding.arena().clone())
        .on_drag_start(move |_| {
            if let Some(live) = l.borrow().as_ref() {
                live.set(false);
            }
            let retiring = s.borrow_mut().take();
            if let Some(recognizer) = retiring.as_ref() {
                // Unmount cancels before releasing its owner; this delivery
                // still holds the route's upgraded Rc until it returns.
                recognizer.cancel();
            }
            drop(retiring);
        })
        .on_drag_update(move |_| n.set(n.get() + 1))
        .on_drag_end(move |_| m.set(m.get() + 1))
        .build();
    *live_slot.borrow_mut() = Some(rig.attach(&recognizer, None));
    *slot.borrow_mut() = Some(recognizer);
    rig.down(1, 100.0, 100.0);
    rig.frame();
    rig.move_to(1, 200.0, 100.0);
    rig.up(1, 200.0, 100.0);
    assert_eq!(later.get(), 0, "a disposed recogniser reports nothing more");
}

fn tap_drag_cancelled_from_its_start_recovers() {
    let rig = Rig::new();
    let slot = Rc::new(RefCell::new(
        std::rc::Weak::<TapAndDragGestureRecognizer>::new(),
    ));
    let cancel_once = Rc::new(Cell::new(true));
    let log = Rc::new(TapDragLog::default());
    let (s, c, start, update, end, cancelled) = (
        slot.clone(),
        cancel_once,
        log.clone(),
        log.clone(),
        log.clone(),
        log.clone(),
    );
    let recognizer = TapAndDragGestureRecognizer::builder(rig.binding.arena().clone())
        .on_drag_start(move |_| {
            start.events.borrow_mut().push("start".to_owned());
            if c.replace(false) {
                let recognizer = s.borrow().upgrade().expect("active owner");
                recognizer.cancel();
            }
        })
        .on_drag_update(move |_| update.events.borrow_mut().push("update".to_owned()))
        .on_drag_end(move |_| end.events.borrow_mut().push("end".to_owned()))
        .on_cancel(move || cancelled.events.borrow_mut().push("cancel".to_owned()))
        .build();
    *slot.borrow_mut() = Rc::downgrade(&recognizer);
    rig.attach(&recognizer, None);
    rig.down(1, 100.0, 100.0);
    rig.frame();
    rig.move_to(1, 200.0, 100.0);
    rig.move_to(1, 220.0, 100.0);
    rig.up(1, 220.0, 100.0);
    assert_eq!(*log.events.borrow(), ["start", "cancel"]);
    rig.down(2, 300.0, 100.0);
    rig.frame();
    rig.move_to(2, 400.0, 100.0);
    rig.move_to(2, 420.0, 100.0);
    rig.up(2, 420.0, 100.0);
    assert_eq!(
        *log.events.borrow(),
        ["start", "cancel", "start", "update", "update", "end"]
    );
}

#[test]
fn tap_and_drag_resolves_through_the_shared_arena() {
    run_rows(
        "tap and drag",
        &[
            (
                "input barrier keeps out-and-back motion",
                input_barrier_keeps_out_and_back_motion,
            ),
            (
                "queued out-and-back motion",
                queued_out_and_back_motion_is_a_drag,
            ),
            (
                "coalesced start reentry",
                coalesced_drag_start_reentry_finishes_the_old_generation,
            ),
            (
                "long press measured excursion",
                long_press_measured_excursion,
            ),
            (
                "double tap measured excursion",
                double_tap_measured_excursion,
            ),
            ("multi tap measured excursion", multi_tap_measured_excursion),
            (
                "multi drag measured excursion",
                multi_drag_measured_excursion,
            ),
            ("tap drag measured excursion", tap_drag_measured_excursion),
            ("scale measured excursion", scale_measured_excursion),
            ("tap measured excursion", tap_measured_excursion),
            ("drag measured excursion", drag_measured_excursion),
            (
                "prediction does not admit drag",
                prediction_does_not_admit_drag,
            ),
            (
                "double tap rejects 39 ms bounce",
                double_tap_rejects_39ms_bounce,
            ),
            (
                "double tap admits exact 40 ms",
                double_tap_admits_exact_40ms,
            ),
            (
                "double tap bounce yields no tap",
                double_tap_bounce_yields_no_tap_of_its_own,
            ),
            (
                "a bounce outliving the first attempt yields no tap",
                a_bounce_outliving_the_first_attempt_yields_no_tap,
            ),
            (
                "slops in root pixels inside a transform",
                slops_measure_root_pixels_inside_a_transform,
            ),
            ("tap against a tap", tap_wins_against_a_later_tap_recognizer),
            ("drag against a pan", drag_claims_the_arena_before_starting),
            ("consecutive clicks", consecutive_clicks_count_up_and_reset),
            ("tap up panic", tap_up_panic_then_next_tap),
            ("drag update panic", drag_update_panic_then_drag_continues),
            (
                "tap down panic in a drag",
                tap_down_panic_still_starts_and_ends_the_drag,
            ),
            (
                "tap down panic in a tap",
                tap_down_panic_still_delivers_the_tap_up,
            ),
            (
                "non-finite global position",
                tap_drag_publishes_no_non_finite_global_position,
            ),
            (
                "finite endpoints cannot overflow published delta",
                finite_tap_drag_inputs_cannot_publish_overflowing_motion,
            ),
            ("cancel mid drag", cancel_mid_drag_cancels_once),
            (
                "tap down admits the next contact",
                tap_down_admitting_the_next_contact_keeps_the_tap_up,
            ),
            (
                "dispose from drag start",
                tap_drag_disposed_from_its_drag_start,
            ),
            (
                "cancel from drag start then recover",
                tap_drag_cancelled_from_its_start_recovers,
            ),
        ],
    );
}

fn queue_excursion(rig: &Rig, coalesced_packet: bool) {
    let outward = make_move_event_for_id(id(1), Offset::new(200.0, 100.0), PointerKind::Touch)
        .expect("finite excursion");
    let mut returned = make_move_event_for_id(id(1), Offset::new(100.0, 100.0), PointerKind::Touch)
        .expect("finite return");
    if coalesced_packet {
        let PointerEvent::Move(outward) = outward else {
            unreachable!()
        };
        let PointerEvent::Move(current) = &mut returned else {
            unreachable!()
        };
        *current = current.clone().with_coalesced(vec![*outward.current()]);
    } else {
        rig.send(&outward);
    }
    rig.send(&returned);
    rig.frame();
}

fn prediction_does_not_admit_drag() {
    let rig = Rig::new();
    let starts = Rc::new(Cell::new(0));
    let taps = Rc::new(Cell::new(0));
    let (started, tapped) = (starts.clone(), taps.clone());
    let drag = DragGestureRecognizer::builder(rig.binding.arena().clone(), DragAxis::Free)
        .on_start(move |_| started.set(started.get() + 1))
        .build();
    let tap = TapGestureRecognizer::builder(rig.binding.arena().clone())
        .on_tap(move |_| tapped.set(tapped.get() + 1))
        .build();
    rig.attach(&drag, None);
    rig.attach(&tap, None);
    rig.down(1, 100.0, 100.0);
    let future = make_move_event_for_id(id(1), Offset::new(200.0, 100.0), PointerKind::Touch)
        .expect("finite prediction");
    let PointerEvent::Move(future) = future else {
        unreachable!()
    };
    let mut future = *future.current();
    let mut current = make_move_event_for_id(id(1), Offset::new(100.0, 100.0), PointerKind::Touch)
        .expect("finite measured position");
    let PointerEvent::Move(movement) = &mut current else {
        unreachable!()
    };
    future.time = flui_platform::EventTime::from_nanos(movement.current().time.as_nanos() + 1);
    *movement = movement.clone().with_predicted(vec![future]);
    assert_eq!(
        movement.predicted().len(),
        1,
        "the packet contains the distant future reading"
    );
    rig.send(&current);
    rig.frame();
    rig.up(1, 100.0, 100.0);
    assert_eq!(
        (starts.get(), taps.get()),
        (0, 1),
        "predictions cannot cross measured slop"
    );
}

fn double_tap_minimum_interval(gap_ms: u64) {
    use flui_interaction::gesture::DoubleTapGestureRecognizer;
    for kind in [PointerKind::Mouse, PointerKind::Touch] {
        for first_press_ms in [0, 250] {
            let rig = Rig::new();
            let downs = Rc::new(Cell::new(0));
            let doubles = Rc::new(Cell::new(0));
            let (second_down, completed) = (downs.clone(), doubles.clone());
            let owner = DoubleTapGestureRecognizer::builder(rig.binding.arena().clone())
                .on_double_tap_down(move |_| second_down.set(second_down.get() + 1))
                .on_double_tap(move |_| completed.set(completed.get() + 1))
                .build();
            rig.attach(&owner, None);
            let down = || {
                make_down_event_for_id(id(1), Offset::new(100.0, 100.0), kind)
                    .expect("finite primary Down")
            };
            let up = || {
                make_up_event_for_id(id(1), Offset::new(100.0, 100.0), kind)
                    .expect("finite primary Up")
            };
            rig.send(&down());
            rig.advance(first_press_ms);
            rig.send(&up());
            rig.advance(gap_ms);
            rig.send(&down());
            let admitted = usize::from(gap_ms >= 40);
            assert_eq!(
                downs.get(),
                admitted,
                "{kind:?}, first press {first_press_ms} ms: second Down uses the interval since first Up"
            );
            // Crossing the boundary while this second contact is held cannot
            // retroactively admit a Down that arrived inside the debounce.
            rig.advance(1);
            rig.send(&up());
            assert_eq!(
                doubles.get(),
                admitted,
                "{kind:?}: only a second contact admitted at Down completes a double tap"
            );
            rig.advance(400);
            rig.binding.arena().poll_deadlines();
            rig.frame();
            rig.send(&down());
            rig.send(&up());
            rig.advance(40);
            rig.send(&down());
            rig.send(&up());
            assert_eq!(
                (downs.get(), doubles.get()),
                (admitted + 1, admitted + 1),
                "{kind:?}: the next healthy pair recovers with the reused pointer identity"
            );
        }
    }
}

fn double_tap_rejects_39ms_bounce() {
    double_tap_minimum_interval(39);
}

/// A bounce still down when the first attempt times out keeps its hold until
/// it lifts: its lift is no tap, though the first tap has fired.
fn a_bounce_outliving_the_first_attempt_yields_no_tap() {
    use flui_interaction::gesture::DoubleTapGestureRecognizer;
    for kind in [PointerKind::Mouse, PointerKind::Touch] {
        let rig = Rig::new();
        let taps = Rc::new(Cell::new(0));
        let tapped = taps.clone();
        let tap = TapGestureRecognizer::builder(rig.binding.arena().clone())
            .on_tap(move |_| tapped.set(tapped.get() + 1))
            .build();
        let double = DoubleTapGestureRecognizer::builder(rig.binding.arena().clone())
            .on_double_tap(|_| {})
            .build();
        rig.attach(&tap, None);
        rig.attach(&double, None);
        let at = Offset::new(100.0, 100.0);
        let send = |lifts: bool| {
            let event = if lifts {
                make_up_event_for_id(id(1), at, kind).expect("finite primary Up")
            } else {
                make_down_event_for_id(id(1), at, kind).expect("finite primary Down")
            };
            rig.send(&event);
            rig.frame();
        };
        send(false);
        rig.advance(10);
        send(true);
        rig.advance(20);
        send(false);
        rig.advance(400);
        rig.binding.arena().poll_deadlines();
        rig.frame();
        assert_eq!(
            taps.get(),
            1,
            "{kind:?}: the first tap fires at its timeout"
        );
        rig.advance(10);
        send(true);
        assert_eq!(taps.get(), 1, "{kind:?}: the bounce's lift is no tap");
        assert!(rig.binding.arena().is_empty(), "{kind:?}");
    }
}

/// The root-space event of a recognizer whose local space is `zoom` times
/// the root's, as inside a scaled viewer.
fn under_zoom(zoom: f64) -> impl Fn(&PointerEvent) -> PointerEvent + 'static {
    move |event| {
        let root = |point: flui_foundation::geometry::Point<f64>| {
            Offset::new(point.x / zoom, point.y / zoom)
        };
        match event {
            PointerEvent::Down(press) => make_down_event_for_id(
                press.pointer.id,
                root(press.sample.position.get()),
                press.pointer.kind,
            )
            .expect("finite root Down"),
            PointerEvent::Move(movement) => make_move_event_for_id(
                movement.pointer.id,
                root(movement.current().position.get()),
                movement.pointer.kind,
            )
            .expect("finite root Move"),
            PointerEvent::Up(release) => make_up_event_for_id(
                release.pointer.id,
                root(release.sample.position.get()),
                release.pointer.kind,
            )
            .expect("finite root Up"),
            other => other.clone(),
        }
    }
}

/// Slops are root pixels: inside a 4x zoom a 6 px jitter (24 local px)
/// still taps, and inside a quarter zoom a 40 px slide (10 local px) still
/// starts a drag.
fn slops_measure_root_pixels_inside_a_transform() {
    let rig = Rig::new();
    let taps = Rc::new(Cell::new(0));
    let tapped = taps.clone();
    let tap = TapGestureRecognizer::builder(rig.binding.arena().clone())
        .on_tap(move |_| tapped.set(tapped.get() + 1))
        .build();
    rig.attach_with_global(&tap, None, under_zoom(4.0));
    rig.down(1, 0.0, 0.0);
    rig.frame();
    rig.move_to(1, 24.0, 0.0);
    rig.up(1, 24.0, 0.0);
    rig.frame();
    assert_eq!(taps.get(), 1, "a 6 root px jitter inside a 4x zoom taps");

    let rig = Rig::new();
    let starts = Rc::new(Cell::new(0));
    let started = starts.clone();
    let drag = DragGestureRecognizer::builder(rig.binding.arena().clone(), DragAxis::Vertical)
        .on_start(move |_| started.set(started.get() + 1))
        .build();
    rig.attach_with_global(&drag, None, under_zoom(0.25));
    rig.down(1, 0.0, 0.0);
    rig.frame();
    rig.move_to(1, 0.0, 10.0);
    assert_eq!(
        starts.get(),
        1,
        "a 40 root px slide inside a quarter zoom drags"
    );
    rig.up(1, 0.0, 10.0);
    rig.frame();
    assert!(rig.binding.arena().is_empty());
}

/// A bounced second Down is not a second tap: no tap on it wins its contact,
/// and the first tap arrives once, when the double tap gives it up.
fn double_tap_bounce_yields_no_tap_of_its_own() {
    use flui_interaction::gesture::DoubleTapGestureRecognizer;
    for kind in [PointerKind::Mouse, PointerKind::Touch] {
        let rig = Rig::new();
        let taps = Rc::new(Cell::new(0));
        let tapped = taps.clone();
        let tap = TapGestureRecognizer::builder(rig.binding.arena().clone())
            .on_tap(move |_| tapped.set(tapped.get() + 1))
            .build();
        let double = DoubleTapGestureRecognizer::builder(rig.binding.arena().clone())
            .on_double_tap(|_| {})
            .build();
        rig.attach(&tap, None);
        rig.attach(&double, None);
        let at = Offset::new(100.0, 100.0);
        for (wait, lifts) in [(0, false), (10, true), (20, false), (20, true)] {
            rig.advance(wait);
            let event = if lifts {
                make_up_event_for_id(id(1), at, kind).expect("finite primary Up")
            } else {
                make_down_event_for_id(id(1), at, kind).expect("finite primary Down")
            };
            rig.send(&event);
            rig.frame();
        }
        assert_eq!(taps.get(), 0, "{kind:?}: the bounce yields no tap");
        rig.advance(300);
        rig.binding.arena().poll_deadlines();
        rig.frame();
        assert_eq!(taps.get(), 1, "{kind:?}: the first tap arrives once");
        assert!(rig.binding.arena().is_empty(), "{kind:?}");
    }
}
fn double_tap_admits_exact_40ms() {
    double_tap_minimum_interval(40);
}

fn stationary_gesture_measured_excursion(family: &str) {
    use flui_interaction::gesture::{
        DoubleTapGestureRecognizer, LongPressGestureRecognizer, MultiTapGestureRecognizer,
    };
    for coalesced_packet in [false, true] {
        let rig = Rig::new();
        let recognized = Rc::new(Cell::new(0));
        let cancelled = Rc::new(Cell::new(0));
        let (r, c) = (recognized.clone(), cancelled.clone());
        let owner: Rc<dyn GestureRecognizer> = match family {
            "tap" => TapGestureRecognizer::builder(rig.binding.arena().clone())
                .on_tap(move |_| r.set(r.get() + 1))
                .on_tap_cancel(move |_| c.set(c.get() + 1))
                .build(),
            "long press" => LongPressGestureRecognizer::builder(rig.binding.arena().clone())
                .on_long_press(move || r.set(r.get() + 1))
                .on_long_press_cancel(move |_| c.set(c.get() + 1))
                .build(),
            "double tap" => DoubleTapGestureRecognizer::builder(rig.binding.arena().clone())
                .on_double_tap(move |_| r.set(r.get() + 1))
                .on_double_tap_cancel(move |_| c.set(c.get() + 1))
                .build(),
            "multi tap" => MultiTapGestureRecognizer::builder(
                rig.binding.arena().clone(),
                flui_interaction::gesture::MultiTapCount::TWO,
            )
            .on_multi_tap(move |_| r.set(r.get() + 1))
            .on_multi_tap_cancel(move |_| c.set(c.get() + 1))
            .build(),
            _ => unreachable!(),
        };
        rig.attach(&owner, None);
        rig.down(1, 100.0, 100.0);
        if family == "multi tap" {
            rig.down(2, 300.0, 100.0);
        }
        if family == "tap" {
            // A tap cancels only a press it showed: the press timeout sends
            // the down.
            rig.advance(100);
            rig.binding.arena().poll_deadlines();
        }
        queue_excursion(&rig, coalesced_packet);
        assert_eq!(
            (recognized.get(), cancelled.get()),
            (0, 1),
            "{family}: a measured excursion cancels before returning to the origin"
        );
        rig.up(1, 100.0, 100.0);
        if family == "multi tap" {
            rig.up(2, 300.0, 100.0);
        }
        rig.advance(1000);
        rig.binding.arena().poll_deadlines();
        rig.down(1, 100.0, 100.0);
        if family == "multi tap" {
            rig.down(2, 300.0, 100.0);
        }
        if family == "long press" {
            rig.advance(1000);
            rig.binding.arena().poll_deadlines();
            rig.frame();
        }
        rig.up(1, 100.0, 100.0);
        if family == "multi tap" {
            rig.up(2, 300.0, 100.0);
        }
        if family == "double tap" {
            rig.advance(100);
            rig.down(1, 100.0, 100.0);
            rig.up(1, 100.0, 100.0);
        }
        assert_eq!(
            recognized.get(),
            1,
            "{family}: a healthy next gesture recovers"
        );
    }
}

fn long_press_measured_excursion() {
    stationary_gesture_measured_excursion("long press");
}
fn tap_measured_excursion() {
    stationary_gesture_measured_excursion("tap");
}
fn double_tap_measured_excursion() {
    stationary_gesture_measured_excursion("double tap");
}
fn multi_tap_measured_excursion() {
    stationary_gesture_measured_excursion("multi tap");
}

fn moving_gesture_measured_excursion(family: &str) {
    use flui_interaction::gesture::ScaleStartMode;
    use flui_interaction::gesture::{GestureSettings, MultiDragAxis, MultiDragGestureRecognizer};
    for coalesced_packet in [false, true] {
        let rig = Rig::new();
        let starts = Rc::new(Cell::new(0));
        let counted = starts.clone();
        let owner: Rc<dyn GestureRecognizer> = match family {
            "drag" => DragGestureRecognizer::builder(rig.binding.arena().clone(), DragAxis::Free)
                .on_start(move |_| counted.set(counted.get() + 1))
                .build(),
            "multi drag" => MultiDragGestureRecognizer::builder(
                rig.binding.arena().clone(),
                MultiDragAxis::Free,
            )
            .on_start(move |_, _| {
                counted.set(counted.get() + 1);
                None
            })
            .build(),
            "tap drag" => TapAndDragGestureRecognizer::builder(rig.binding.arena().clone())
                .on_drag_start(move |_| counted.set(counted.get() + 1))
                .build(),
            "scale" => ScaleGestureRecognizer::builder(rig.binding.arena().clone())
                .start_mode(ScaleStartMode::PanOrScale)
                .on_start(move |_| counted.set(counted.get() + 1))
                .build(),
            _ => unreachable!(),
        };
        // Keep real competition alive so a default arena win cannot stand in
        // for recognizing the measured threshold crossing.
        let rival = DragGestureRecognizer::builder(rig.binding.arena().clone(), DragAxis::Free)
            .settings(
                GestureSettings::default()
                    .try_with_pan_slop(1000.0)
                    .expect("positive slop"),
            )
            .build();
        rig.attach(&owner, None);
        rig.attach(&rival, None);
        rig.down(1, 100.0, 100.0);
        queue_excursion(&rig, coalesced_packet);
        assert_eq!(
            starts.get(),
            1,
            "{family}: the excursion claims before Up's arena sweep"
        );
        rig.up(1, 100.0, 100.0);
        rig.down(1, 100.0, 100.0);
        rig.move_to(1, 200.0, 100.0);
        rig.up(1, 200.0, 100.0);
        assert_eq!(starts.get(), 2, "{family}: the next contact still starts");
    }
}

fn multi_drag_measured_excursion() {
    moving_gesture_measured_excursion("multi drag");
}
fn drag_measured_excursion() {
    moving_gesture_measured_excursion("drag");
}
fn tap_drag_measured_excursion() {
    moving_gesture_measured_excursion("tap drag");
}
fn scale_measured_excursion() {
    moving_gesture_measured_excursion("scale");
}

fn queued_out_and_back_motion_is_a_drag() {
    for coalesced_packet in [false, true] {
        for drag_first in [false, true] {
            let rig = Rig::new();
            let drags = Rc::new(Cell::new(0));
            let taps = Rc::new(Cell::new(0));
            let started = drags.clone();
            let tapped = taps.clone();
            let drag = DragGestureRecognizer::builder(rig.binding.arena().clone(), DragAxis::Free)
                .on_start(move |_| started.set(started.get() + 1))
                .build();
            let tap = TapGestureRecognizer::builder(rig.binding.arena().clone())
                .on_tap(move |_| tapped.set(tapped.get() + 1))
                .build();
            if drag_first {
                rig.attach(&drag, None);
                rig.attach(&tap, None);
            } else {
                rig.attach(&tap, None);
                rig.attach(&drag, None);
            }
            rig.down(1, 100.0, 100.0);
            let outward =
                make_move_event_for_id(id(1), Offset::new(200.0, 100.0), PointerKind::Touch)
                    .expect("finite outward sample");
            let mut returned =
                make_move_event_for_id(id(1), Offset::new(100.0, 100.0), PointerKind::Touch)
                    .expect("finite returning sample");
            if coalesced_packet {
                let (PointerEvent::Move(older), PointerEvent::Move(newer)) =
                    (&outward, &mut returned)
                else {
                    panic!("Move fixtures")
                };
                *newer = newer.clone().with_coalesced(vec![*older.current()]);
            } else {
                rig.send(&outward);
            }
            rig.send(&returned);
            rig.frame();
            rig.up(1, 100.0, 100.0);
            assert_eq!(
                (drags.get(), taps.get()),
                (1, 0),
                "measured excursion crosses slop: packet={coalesced_packet}, drag_first={drag_first}"
            );
            // The old excursion does not leak into the next same-id contact.
            rig.down(1, 100.0, 100.0);
            rig.up(1, 100.0, 100.0);
            assert_eq!(
                (drags.get(), taps.get()),
                (1, 1),
                "healthy same-id tap recovers"
            );
        }
    }
}

fn coalesced_drag_start_reentry_finishes_the_old_generation() {
    let rig = Rig::new();
    let starts = Rc::new(Cell::new(0));
    let taps = Rc::new(Cell::new(0));
    let started = starts.clone();
    let binding = Rc::downgrade(&rig.binding);
    let drag = DragGestureRecognizer::builder(rig.binding.arena().clone(), DragAxis::Free)
        .on_start(move |_| {
            started.set(started.get() + 1);
            let binding = binding.upgrade().expect("live owner");
            binding
                .handle_pointer_event(&make_cancel_event_for_id(id(1), PointerKind::Touch), |_| {
                    HitTestResult::new()
                });
            let next = make_down_event_for_id(id(1), Offset::new(100.0, 100.0), PointerKind::Touch)
                .expect("new Down");
            binding.handle_pointer_event(&next, |_| HitTestResult::new());
            let up = make_up_event_for_id(id(1), Offset::new(100.0, 100.0), PointerKind::Touch)
                .expect("new Up");
            binding.handle_pointer_event(&up, |_| HitTestResult::new());
        })
        .build();
    let tapped = taps.clone();
    let tap = TapGestureRecognizer::builder(rig.binding.arena().clone())
        .on_tap(move |_| tapped.set(tapped.get() + 1))
        .build();
    rig.attach(&drag, None);
    rig.attach(&tap, None);
    rig.down(1, 100.0, 100.0);
    for x in [200.0, 100.0] {
        rig.send(
            &make_move_event_for_id(id(1), Offset::new(x, 100.0), PointerKind::Touch)
                .expect("finite motion"),
        );
    }
    rig.frame();
    assert_eq!(
        (starts.get(), taps.get()),
        (1, 1),
        "start callback retires old contact and completes a fresh tap"
    );
    assert_eq!(
        rig.binding.active_pointer_count(),
        0,
        "old history cannot resurrect a retired contact"
    );
    rig.down(1, 100.0, 100.0);
    rig.up(1, 100.0, 100.0);
    assert_eq!(
        (starts.get(), taps.get()),
        (1, 2),
        "next operation recovers"
    );
}

fn input_barrier_keeps_out_and_back_motion() {
    for resampling in [false, true] {
        let rig = Rig::new();
        rig.binding
            .set_resampling_enabled(resampling)
            .expect("before contact");
        let drags = Rc::new(Cell::new(0));
        let taps = Rc::new(Cell::new(0));
        let started = Rc::clone(&drags);
        let tapped = Rc::clone(&taps);
        let drag = DragGestureRecognizer::builder(rig.binding.arena().clone(), DragAxis::Free)
            .on_start(move |_| started.set(started.get() + 1))
            .build();
        let tap = TapGestureRecognizer::builder(rig.binding.arena().clone())
            .on_tap(move |_| tapped.set(tapped.get() + 1))
            .build();
        rig.attach(&drag, None);
        rig.attach(&tap, None);
        rig.down(1, 100.0, 100.0);
        for x in [200.0, 100.0] {
            rig.send(
                &make_move_event_for_id(id(1), Offset::new(x, 100.0), PointerKind::Touch)
                    .expect("finite drag position"),
            );
        }
        rig.binding.flush_pending_input();
        rig.binding.drain_deferred_arena_resolutions();
        rig.up(1, 100.0, 100.0);
        assert_eq!(
            (drags.get(), taps.get()),
            (1, 0),
            "crossing slop cannot disappear, resampling={resampling}"
        );
    }
}

fn route<R: GestureRecognizer>(recognizer: &R, event: &PointerEvent) {
    recognizer.handle_event(PointerDispatch::at_root(event));
}

// The checked pressure boundary refuses a nonfinite reading before it can
/// publish an update or peak from a stale pressure paired with a new position.
fn force_press_ignores_a_non_finite_pressure_sample() {
    assert!(
        flui_platform::input::pointer::Pressure::try_new(f32::NAN).is_err(),
        "the checked sensor boundary refuses NaN before dispatch"
    );
    let updates_after = |pressures: &[f32]| {
        let rig = Rig::new();
        let (press_rec, log) = press_on(&rig);
        rig.attach(&press_rec, None);
        let admitted: Vec<_> = pressures
            .iter()
            .copied()
            .filter(|pressure| pressure.is_finite())
            .collect();
        press(&rig, 1, &admitted);
        log.updates.get()
    };
    assert_eq!(
        updates_after(&[0.7, 0.7, f32::NAN]),
        updates_after(&[0.7, 0.7]),
        "the NaN sample published nothing"
    );
}

/// Contacts at large finite coordinates whose centroid is finite still measure:
/// the scale starts and publishes a finite focal point.
fn scale_measures_extreme_finite_contacts() {
    let rig = Rig::new();
    let (_scale, log) = scale_on(&rig);
    let far = 1.0e308;
    rig.down(1, far - 2.0e292, far);
    rig.down(2, far, far);
    rig.frame();
    rig.move_to(1, far - 4.0e292, far);
    rig.move_to(2, far, far);
    assert_eq!(
        log.starts.get(),
        1,
        "the scale started from a real measurement"
    );
    let updates = log.updates.borrow();
    assert!(!updates.is_empty(), "the gesture published updates");
    assert!(
        updates
            .iter()
            .all(|update| update.focal_point.dx > 1.0e307 && update.focal_point.dy.is_finite()),
        "every focal point is the contacts' real, finite centroid"
    );
}

/// Three contacts at the largest finite coordinate: summing their divided
/// positions would still overflow, but their centroid is finite, so the scale
/// starts and its focal point is that centroid.
fn scale_measures_three_contacts_at_the_largest_coordinate() {
    let rig = Rig::new();
    let (_scale, log) = scale_on(&rig);
    let top = f64::MAX;
    rig.down(1, top, 0.0);
    rig.down(2, top, 100.0);
    rig.down(3, top, 300.0);
    rig.frame();
    rig.move_to(1, top, -50.0);
    rig.move_to(3, top, 350.0);
    assert_eq!(
        log.starts.get(),
        1,
        "the scale started from a real measurement"
    );
    let updates = log.updates.borrow();
    assert!(!updates.is_empty(), "the gesture published updates");
    assert!(
        updates.iter().all(|update| update.focal_point.dx == top),
        "the focal point is the contacts' finite centroid"
    );
}

/// Contacts on both sides of the largest coordinate: each deviation from the
/// finite centroid exceeds the largest finite value before averaging, yet the
/// mean deviation is finite, so the scale still measures and starts.
fn scale_measures_contacts_spanning_the_whole_range() {
    let rig = Rig::new();
    let (_scale, log) = scale_on(&rig);
    let top = f64::MAX;
    rig.down(1, -top, 0.0);
    rig.down(2, -top, 100.0);
    rig.down(3, top, 0.0);
    rig.frame();
    rig.move_to(2, -top, 200.0);
    assert_eq!(
        log.starts.get(),
        1,
        "the scale started from a real measurement"
    );
}

/// A platform's synthetic full mouse pressure is represented by no sensor.
fn a_mouse_at_full_pressure_never_force_presses() {
    let rig = Rig::new();
    let (press_rec, log) = press_on(&rig);
    rig.attach(&press_rec, None);
    rig.send(
        &make_down_event_for_id(id(1), Offset::new(100.0, 100.0), PointerKind::Mouse)
            .expect("finite sensorless mouse Down"),
    );
    rig.frame();
    rig.send(
        &make_move_event_for_id(id(1), Offset::new(100.0, 100.0), PointerKind::Mouse)
            .expect("finite sensorless mouse Move"),
    );
    rig.frame();
    rig.up_with(1, 100.0, 100.0, PointerKind::Mouse);
    assert_eq!(log.starts.get(), 0, "a mouse is not a pressure sensor");
}

/// A platform's synthetic full touch pressure is represented by no sensor.
fn a_touch_at_constant_full_pressure_never_force_presses() {
    let rig = Rig::new();
    let (press_rec, log) = press_on(&rig);
    rig.attach(&press_rec, None);
    rig.send(
        &make_down_event_for_id(id(1), Offset::new(100.0, 100.0), PointerKind::Touch)
            .expect("finite sensorless touch Down"),
    );
    rig.frame();
    for _ in 0..2 {
        rig.send(
            &make_move_event_for_id(id(1), Offset::new(100.0, 100.0), PointerKind::Touch)
                .expect("finite sensorless touch Move"),
        );
        rig.frame();
    }
    rig.up_with(1, 100.0, 100.0, PointerKind::Touch);
    assert_eq!(log.starts.get(), 0, "a constant pressure is not a sensor");
}

fn declared_constant_pressure_sensor_force_presses() {
    for kind in [
        PointerKind::Mouse,
        PointerKind::Touch,
        PointerKind::Pen {
            tool: flui_platform::input::pointer::PenTool::Tip,
        },
    ] {
        let rig = Rig::new();
        let (recognizer, log) = press_on(&rig);
        rig.attach(&recognizer, None);
        rig.down_with(1, 100.0, 100.0, kind, 1.0);
        rig.frame();
        rig.move_with(1, 100.0, 100.0, kind, 1.0);
        rig.up_with(1, 100.0, 100.0, kind);
        assert_eq!(
            log.starts.get(),
            1,
            "{kind:?} declares a real full-pressure sensor"
        );
        assert_eq!(
            log.peaks.get(),
            1,
            "constant pressure does not erase the declared sensor"
        );
        assert_eq!(log.ends.get(), 1, "the sensor's contact completes");
    }
}

struct CancelRival {
    reject: Box<dyn Fn()>,
    accepted: Rc<Cell<usize>>,
}
impl flui_interaction::gesture::GestureArenaMember for CancelRival {
    fn accept_gesture(&self, _: GestureContest) {
        self.accepted.set(self.accepted.get() + 1);
    }
    fn reject_gesture(&self, _: GestureContest) {
        (self.reject)();
    }
}
fn cancellation_reentry<R: GestureRecognizer + 'static>(make: fn(GestureArena) -> Rc<R>) {
    let arena = GestureArena::new();
    let recognizer = make(arena.clone());
    let next = recognizer.clone();
    let at = Offset::new(100.0, 100.0);
    let rival = Rc::new(CancelRival {
        accepted: Rc::new(Cell::new(0)),
        reject: Box::new(move || {
            let down = make_down_event_for_id(id(1), at, PointerKind::Touch)
                .expect("valid fixture sample");
            next.add_pointer(PointerDispatch::at_root(&down));
        }),
    });
    let _rival_entry = arena.add(id(1), &rival);
    let down = make_down_event_for_id(id(1), at, PointerKind::Touch).expect("valid fixture sample");
    recognizer.add_pointer(PointerDispatch::at_root(&down));
    route(
        &*recognizer,
        &make_cancel_event_for_id(id(1), PointerKind::Touch),
    );
    assert!(
        arena.contains(id(1)),
        "old cancellation must not reject the newly admitted contact"
    );
    recognizer.cancel();
}
fn cancelled_scale_keeps_other_contacts_competing() {
    let arena = GestureArena::new();
    let scale = ScaleGestureRecognizer::builder(arena.clone()).build();
    let accepted = Rc::new(Cell::new(0));
    let rejected = Rc::new(Cell::new(0));
    let count = rejected.clone();
    let rival = Rc::new(CancelRival {
        accepted: accepted.clone(),
        reject: Box::new(move || count.set(count.get() + 1)),
    });
    let _rival_entry = arena.add(id(2), &rival);
    let at = Offset::new(100.0, 100.0);
    let first =
        make_down_event_for_id(id(1), at, PointerKind::Touch).expect("valid fixture sample");
    let second =
        make_down_event_for_id(id(2), at, PointerKind::Touch).expect("valid fixture sample");
    scale.add_pointer(PointerDispatch::at_root(&first));
    scale.add_pointer(PointerDispatch::at_root(&second));
    arena.close(id(1));
    arena.close(id(2));
    route(
        &*scale,
        &make_cancel_event_for_id(id(1), PointerKind::Touch),
    );
    arena.drain_deferred_resolutions();
    assert_eq!(
        rejected.get(),
        0,
        "the still-live second contact keeps its competing recognizer"
    );
    assert_eq!(accepted.get(), 1);
}
#[test]
fn cancellation_preserves_reentrant_and_independent_contacts() {
    run_rows(
        "cancellation",
        &[
            ("force reentry", || {
                cancellation_reentry(|arena| ForcePressGestureRecognizer::builder(arena).build());
            }),
            ("scale reentry", || {
                cancellation_reentry(|arena| ScaleGestureRecognizer::builder(arena).build());
            }),
            ("tap and drag reentry", || {
                cancellation_reentry(|arena| TapAndDragGestureRecognizer::builder(arena).build());
            }),
            (
                "other scale contacts",
                cancelled_scale_keeps_other_contacts_competing,
            ),
        ],
    );
}
