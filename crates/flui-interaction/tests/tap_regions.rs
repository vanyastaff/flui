//! Tap regions at the gesture binding (ADR-0424 §1 to §4): the record of a contact built
//! from the answer of its down's hit test, the events and sides its members hear, every end
//! of a contact, the hold a consuming region takes, and the latch that makes a held contact
//! no tap. A region here is a `ScriptedTapRegion`, whose liveness the test sets; the widget
//! and its render object are read in `flui-widgets`' `tap_region` tests.

use std::{
    cell::{Cell, RefCell},
    num::NonZeroU8,
    panic::{AssertUnwindSafe, catch_unwind},
    rc::Rc,
    time::Duration,
};

use flui_foundation::{
    ManualClock,
    geometry::{Offset, Point},
};
use flui_interaction::{
    __runtime::{CloseMode, close_gestures},
    binding::GestureBinding,
    events::{
        PointerButton, PointerEvent, PointerKind, make_cancel_event_for_id,
        make_down_event_for_id_with_button, make_move_event_for_id, make_pinch_gesture_event,
        make_scroll_event, make_up_event_for_id_with_button,
    },
    gesture::{
        DoubleTapGestureRecognizer, DragAxis, DragGestureRecognizer, GestureArenaMember,
        GestureContest, HoldGestureRecognizer, RecognizerSet, TapGestureRecognizer,
    },
    ids::{DeviceId, InputSurface, PointerId},
    pointer::{
        DownHit, FirstClickTarget, HitMetadata, HitTestEntry, HitTestResult, InteractionLane,
        PointerCapture, PointerTarget, RenderId, TapPhase, TapRegionCell, TapRegionScopeMark,
        TapSide,
    },
    testing::ScriptedTapRegion,
};
use flui_platform::{
    EventTime,
    input::pointer::{
        CancelReason, PointerDeviceChange, PointerPosition, PointerSample, TouchpadSwipeEvent,
        TouchpadSwipePhase,
    },
};

use TapPhase::{Cancel, Down, Tap, Up};
use TapSide::{Inside, Outside};

type Log = Rc<RefCell<Vec<String>>>;

fn id(raw: u64) -> PointerId {
    PointerId::try_from(raw).expect("nonzero pointer id")
}

fn at(x: f64, y: f64) -> Offset<f64> {
    Offset::new(x, y)
}

fn down_with(
    pointer: u64,
    position: Offset<f64>,
    kind: PointerKind,
    button: PointerButton,
) -> PointerEvent {
    make_down_event_for_id_with_button(id(pointer), position, kind, button).expect("finite down")
}

fn down(pointer: u64, position: Offset<f64>) -> PointerEvent {
    down_with(
        pointer,
        position,
        PointerKind::Touch,
        PointerButton::PRIMARY,
    )
}

fn up_with(
    pointer: u64,
    position: Offset<f64>,
    kind: PointerKind,
    button: PointerButton,
) -> PointerEvent {
    make_up_event_for_id_with_button(id(pointer), position, kind, button).expect("finite up")
}

fn up(pointer: u64, position: Offset<f64>) -> PointerEvent {
    up_with(
        pointer,
        position,
        PointerKind::Touch,
        PointerButton::PRIMARY,
    )
}

fn moved(pointer: u64, position: Offset<f64>, kind: PointerKind) -> PointerEvent {
    make_move_event_for_id(id(pointer), position, kind).expect("finite move")
}

fn event_name(event: &PointerEvent) -> &'static str {
    match event {
        PointerEvent::Down(_) => "down",
        PointerEvent::Move(_) => "move",
        PointerEvent::Up(_) => "up",
        PointerEvent::Cancel(cancel) if cancel.reason == CancelReason::Claimed => "claimed",
        PointerEvent::Cancel(_) => "cancel",
        _ => "other",
    }
}

/// A binding on a manual clock, an owner lane for its targets, and one log the targets and
/// the regions write to.
struct Bed {
    lane: InteractionLane,
    clock: ManualClock,
    binding: Rc<GestureBinding>,
    log: Log,
}

impl Bed {
    fn new() -> Self {
        let clock = ManualClock::new();
        Self {
            lane: InteractionLane::try_new().expect("owner lane"),
            binding: Rc::new(GestureBinding::with_clock(Rc::new(clock.clone()))),
            clock,
            log: Log::default(),
        }
    }

    /// A live region in a group of its own that logs what it hears as `name`.
    fn region(&self, name: &'static str) -> Rc<ScriptedTapRegion> {
        let region = ScriptedTapRegion::register(self.binding.tap_regions());
        let log = Rc::clone(&self.log);
        region.on_deliver(move |event, side| {
            log.borrow_mut()
                .push(format!("{name} {:?} {side:?}", event.phase));
        });
        region
    }

    /// A pointer target that logs what it hears as `name` and feeds `set`.
    fn target(&self, name: &'static str, set: RecognizerSet) -> PointerTarget {
        let log = Rc::clone(&self.log);
        self.lane.enter(|| {
            self.lane
                .dispatch_handle()
                .register_pointer(move |dispatch| {
                    log.borrow_mut()
                        .push(format!("{name} {}", event_name(dispatch.local)));
                    set.dispatch(dispatch);
                })
                .expect("register target")
        })
    }

    fn listener(&self, name: &'static str) -> PointerTarget {
        self.target(name, RecognizerSet::default())
    }

    fn send(&self, event: &PointerEvent, route: &HitTestResult) {
        self.lane.enter(|| {
            self.binding.handle_pointer_event(event, |_| route.clone());
            self.binding.flush_pending_moves();
            self.binding.drain_deferred_arena_resolutions();
        });
    }

    fn send_hit(&self, surface: InputSurface, event: &PointerEvent, hit: impl FnOnce() -> DownHit) {
        self.lane.enter(|| {
            let _ = self.binding.dispatch_pointer_on(surface, event, |_| hit());
            self.binding.flush_pending_moves();
            self.binding.drain_deferred_arena_resolutions();
        });
    }

    fn lines(&self) -> Vec<String> {
        std::mem::take(&mut *self.log.borrow_mut())
    }
}

/// A path of `entries`, leaf first.
fn path(entries: impl IntoIterator<Item = HitTestEntry>) -> HitTestResult {
    let mut result = HitTestResult::new();
    for entry in entries {
        result.add(entry);
    }
    result
}

fn listener_entry(target: &PointerTarget, raw: usize) -> HitTestEntry {
    HitTestEntry::new(RenderId::new(raw)).pointer_target(target.clone())
}

fn recognizer_set<R: flui_interaction::gesture::GestureRecognizer + 'static>(
    recognizer: &Rc<R>,
) -> RecognizerSet {
    let mut set = RecognizerSet::default();
    set.attach(recognizer);
    set
}

#[test]
fn a_drag_that_starts_outside_reports_down_and_up_but_no_tap() {
    let bed = Bed::new();
    let region = bed.region("region");
    let empty = path([]);
    bed.send(&down(1, at(0.0, 0.0)), &empty);
    bed.send(&moved(1, at(40.0, 0.0), PointerKind::Touch), &empty);
    bed.send(&moved(1, at(80.0, 0.0), PointerKind::Touch), &empty);
    bed.send(&up(1, at(80.0, 0.0)), &empty);
    assert_eq!(region.phases(), [(Down, Outside), (Up, Outside)]);
    // A press that stays put is a tap, so the drag's lack of one is the slop's.
    region.clear();
    bed.send(&down(2, at(0.0, 0.0)), &empty);
    bed.send(&up(2, at(1.0, 0.0)), &empty);
    assert_eq!(
        region.phases(),
        [(Down, Outside), (Up, Outside), (Tap, Outside)]
    );
}

#[test]
fn a_contact_that_leaves_its_slop_and_returns_is_no_tap() {
    for kind in [PointerKind::Touch, PointerKind::Mouse] {
        let bed = Bed::new();
        let region = bed.region("region");
        let empty = path([]);
        // Out past the slop and back, across two moves.
        bed.send(
            &down_with(1, at(0.0, 0.0), kind, PointerButton::PRIMARY),
            &empty,
        );
        bed.send(&moved(1, at(100.0, 0.0), kind), &empty);
        bed.send(&moved(1, at(0.0, 0.0), kind), &empty);
        bed.send(
            &up_with(1, at(0.0, 0.0), kind, PointerButton::PRIMARY),
            &empty,
        );
        assert_eq!(
            region.phases(),
            [(Down, Outside), (Up, Outside)],
            "{kind:?}"
        );
        // Out and back inside one coalesced batch: the far reading is in the history of a
        // move whose latest reading is back at the down.
        region.clear();
        bed.send(
            &down_with(2, at(0.0, 0.0), kind, PointerButton::PRIMARY),
            &empty,
        );
        let PointerEvent::Move(back) = moved(2, at(0.0, 0.0), kind) else {
            unreachable!("a move builder builds a move")
        };
        let far = PointerSample::new(
            EventTime::from_nanos(0),
            PointerPosition::try_new(Point::new(100.0, 0.0)).expect("finite"),
        );
        bed.send(&PointerEvent::Move(back.with_coalesced(vec![far])), &empty);
        bed.send(
            &up_with(2, at(0.0, 0.0), kind, PointerButton::PRIMARY),
            &empty,
        );
        assert_eq!(
            region.phases(),
            [(Down, Outside), (Up, Outside)],
            "{kind:?}: one batch"
        );
        // Within the slop the whole time, it is a tap.
        region.clear();
        bed.send(
            &down_with(3, at(0.0, 0.0), kind, PointerButton::PRIMARY),
            &empty,
        );
        bed.send(&moved(3, at(1.0, 0.0), kind), &empty);
        bed.send(
            &up_with(3, at(0.0, 0.0), kind, PointerButton::PRIMARY),
            &empty,
        );
        assert_eq!(
            region.phases(),
            [(Down, Outside), (Up, Outside), (Tap, Outside)],
            "{kind:?}: within the slop"
        );
    }
}

#[test]
fn a_secondary_button_outside_is_reported_with_its_button() {
    let bed = Bed::new();
    let region = bed.region("region");
    let empty = path([]);
    bed.send(
        &down_with(
            1,
            at(0.0, 0.0),
            PointerKind::Mouse,
            PointerButton::SECONDARY,
        ),
        &empty,
    );
    bed.send(
        &up_with(
            1,
            at(0.0, 0.0),
            PointerKind::Mouse,
            PointerButton::SECONDARY,
        ),
        &empty,
    );
    let heard = region.heard();
    let phases: Vec<_> = heard.iter().map(|(event, _)| event.phase).collect();
    assert_eq!(phases, [Down, Up, Tap]);
    for (event, side) in heard {
        assert_eq!(side, Outside);
        assert!(
            event.buttons.contains(PointerButton::SECONDARY),
            "{:?} carries the secondary button latched at the down",
            event.phase
        );
        assert!(
            !event.buttons.contains(PointerButton::PRIMARY),
            "{:?}",
            event.phase
        );
    }
}

#[test]
fn two_contacts_outside_a_region_end_with_their_own_ids() {
    let bed = Bed::new();
    let region = bed.region("region");
    let empty = path([]);
    bed.send(&down(1, at(0.0, 0.0)), &empty);
    bed.send(&down(2, at(50.0, 0.0)), &empty);
    bed.send(&up(2, at(50.0, 0.0)), &empty);
    bed.send(&up(1, at(0.0, 0.0)), &empty);
    let heard = region.heard();
    let downs: Vec<_> = heard
        .iter()
        .filter(|(event, _)| event.phase == Down)
        .map(|(event, _)| event.contact)
        .collect();
    let ups: Vec<_> = heard
        .iter()
        .filter(|(event, _)| event.phase == Up)
        .map(|(event, _)| event.contact)
        .collect();
    assert_eq!(downs.len(), 2);
    assert_ne!(downs[0], downs[1], "each contact has its own id");
    assert_eq!(ups, [downs[1], downs[0]], "each up names its own down");

    // An activation during a contact: its three phases carry an id of their own, and the
    // contact's up still names its down.
    let bed = Bed::new();
    let region = bed.region("region");
    bed.send(&down(1, at(0.0, 0.0)), &empty);
    let told = bed.binding.tap_regions().tell_activation(
        flui_interaction::events::PointerButtons::only(PointerButton::PRIMARY),
        &[],
        &|_| false,
    );
    assert!(!told.is_held(), "no callback panicked");
    bed.send(&up(1, at(0.0, 0.0)), &empty);
    let heard = region.heard();
    let ids = |phase: TapPhase| {
        heard
            .iter()
            .filter(|(event, _)| event.phase == phase)
            .map(|(event, _)| event.contact)
            .collect::<Vec<_>>()
    };
    let (downs, ups, taps) = (ids(Down), ids(Up), ids(Tap));
    assert_eq!(downs.len(), 2, "the contact's down and the activation's");
    assert_ne!(downs[0], downs[1], "the activation has its own id");
    assert_eq!(ups, [downs[1], downs[0]], "each up names its own down");
    assert_eq!(taps, [downs[1], downs[0]], "each tap names its own down");
    assert!(
        heard
            .iter()
            .filter(|(event, _)| event.contact == downs[1])
            .all(
                |(event, side)| event.origin == flui_interaction::pointer::TapOrigin::Semantics
                    && *side == Outside
            ),
        "the activation is told from the semantics origin, outside: {heard:?}"
    );
}

#[test]
fn a_wheel_a_pan_zoom_and_a_swipe_reach_no_region() {
    let bed = Bed::new();
    let region = bed.region("region");
    let marked = path([region.entry(RenderId::new(1))]);
    bed.send(
        &make_scroll_event(at(5.0, 5.0), at(0.0, 10.0)).expect("finite wheel"),
        &marked,
    );
    bed.send(
        &make_pinch_gesture_event(at(5.0, 5.0), 0.2).expect("finite pinch"),
        &marked,
    );
    let swipe = |phase| {
        PointerEvent::TouchpadSwipe(TouchpadSwipeEvent::new(
            flui_platform::input::pointer::PointerSource::new(id(40), PointerKind::Trackpad),
            EventTime::from_nanos(1),
            PointerPosition::try_new(Point::new(5.0, 5.0)).expect("finite"),
            NonZeroU8::new(3).expect("three fingers"),
            phase,
        ))
    };
    bed.send(&swipe(TouchpadSwipePhase::Start), &marked);
    bed.send(&swipe(TouchpadSwipePhase::End), &marked);
    assert_eq!(region.phases(), [], "no contact opened for the regions");
    // The same path pressed is inside the region.
    bed.send(&down(1, at(5.0, 5.0)), &marked);
    assert_eq!(region.phases(), [(Down, Inside)]);
}

#[test]
fn a_region_hears_its_events_in_order_with_the_route() {
    // The down after a `Listener` under the region; the up before it.
    let bed = Bed::new();
    let _region = bed.region("region");
    let listener = bed.listener("listener");
    let route = path([listener_entry(&listener, 1)]);
    bed.send(&down(1, at(0.0, 0.0)), &route);
    bed.send(&up(1, at(0.0, 0.0)), &route);
    assert_eq!(
        bed.lines(),
        [
            "listener down",
            "region Down Outside",
            "region Up Outside",
            "region Tap Outside",
            "listener up",
        ]
    );
    // The tap before the detector under it acts.
    let bed = Bed::new();
    let _region = bed.region("region");
    let log = Rc::clone(&bed.log);
    let tap = TapGestureRecognizer::builder(bed.binding.arena().clone())
        .on_tap(move |_| log.borrow_mut().push("detector tap".to_owned()))
        .build();
    let detector = bed.target("detector", recognizer_set(&tap));
    let route = path([listener_entry(&detector, 1)]);
    bed.send(&down(1, at(0.0, 0.0)), &route);
    bed.send(&up(1, at(0.0, 0.0)), &route);
    let lines = bed.lines();
    let position = |line: &str| {
        lines
            .iter()
            .position(|logged| logged == line)
            .unwrap_or_else(|| panic!("{line} in {lines:?}"))
    };
    assert!(
        position("region Tap Outside") < position("detector tap"),
        "{lines:?}"
    );
}

#[test]
fn a_tap_inside_a_group_member_is_inside_every_member() {
    let bed = Bed::new();
    let group = bed.binding.tap_regions().mint_group().expect("group");
    let opener = ScriptedTapRegion::register_in(bed.binding.tap_regions(), group);
    let popup = ScriptedTapRegion::register_in(bed.binding.tap_regions(), group);
    let elsewhere = bed.region("elsewhere");
    let route = path([popup.entry(RenderId::new(1))]);
    bed.send(&down(1, at(0.0, 0.0)), &route);
    bed.send(&up(1, at(0.0, 0.0)), &route);
    let inside = [(Down, Inside), (Up, Inside), (Tap, Inside)];
    assert_eq!(popup.phases(), inside);
    assert_eq!(
        opener.phases(),
        inside,
        "a member of the group off the path"
    );
    assert_eq!(
        elsewhere.phases(),
        [(Down, Outside), (Up, Outside), (Tap, Outside)]
    );
}

#[test]
fn an_up_is_classified_against_the_path_of_its_down() {
    let bed = Bed::new();
    let region = bed.region("region");
    let route = path([region.entry(RenderId::new(1))]);
    bed.send(&down(1, at(0.0, 0.0)), &route);
    // The up's own position is never hit-tested.
    bed.lane.enter(|| {
        bed.binding
            .handle_pointer_event(&up(1, at(1.0, 0.0)), |_| panic!("an up is not hit-tested"));
    });
    assert_eq!(
        region.phases(),
        [(Down, Inside), (Up, Inside), (Tap, Inside)]
    );
}

#[test]
fn a_consumed_outside_tap_reaches_no_detector() {
    for consumes in [false, true] {
        let bed = Bed::new();
        let region = bed.region("region");
        region.set_consumes_outside(consumes);
        let taps = Rc::new(Cell::new(0));
        let counted = Rc::clone(&taps);
        let tap = TapGestureRecognizer::builder(bed.binding.arena().clone())
            .on_tap(move |_| counted.set(counted.get() + 1))
            .build();
        let detector = bed.target("detector", recognizer_set(&tap));
        let route = path([listener_entry(&detector, 1)]);
        bed.send(&down(1, at(0.0, 0.0)), &route);
        bed.send(&up(1, at(0.0, 0.0)), &route);
        assert_eq!(
            region.phases(),
            [(Down, Outside), (Up, Outside), (Tap, Outside)]
        );
        assert_eq!(taps.get(), usize::from(!consumes), "consumes {consumes}");
    }
}

#[test]
fn a_drag_that_starts_outside_a_consuming_region_still_scrolls() {
    let bed = Bed::new();
    let region = bed.region("region");
    region.set_consumes_outside(true);
    let starts = Rc::new(Cell::new(0));
    let started = Rc::clone(&starts);
    let drag = DragGestureRecognizer::builder(bed.binding.arena().clone(), DragAxis::Vertical)
        .on_start(move |_| started.set(started.get() + 1))
        .build();
    let scroller = bed.target("scroller", recognizer_set(&drag));
    let route = path([listener_entry(&scroller, 1)]);
    bed.send(&down(1, at(0.0, 0.0)), &route);
    bed.send(&moved(1, at(0.0, 60.0), PointerKind::Touch), &route);
    bed.send(&moved(1, at(0.0, 120.0), PointerKind::Touch), &route);
    bed.send(&up(1, at(0.0, 120.0)), &route);
    assert_eq!(starts.get(), 1, "the drag took the contact from the hold");
    assert_eq!(region.phases(), [(Down, Outside), (Up, Outside)]);
}

#[test]
fn a_consumed_outside_tap_cancels_no_listener() {
    let bed = Bed::new();
    let region = bed.region("region");
    region.set_consumes_outside(true);
    let tap = TapGestureRecognizer::builder(bed.binding.arena().clone())
        .on_tap(|_| {})
        .build();
    let detector = bed.target("detector", recognizer_set(&tap));
    let listener = bed.listener("listener");
    let route = path([listener_entry(&detector, 1), listener_entry(&listener, 2)]);
    bed.send(&down(1, at(0.0, 0.0)), &route);
    bed.send(&up(1, at(0.0, 0.0)), &route);
    let listener_lines: Vec<_> = bed
        .lines()
        .into_iter()
        .filter(|line| line.starts_with("listener"))
        .collect();
    assert_eq!(listener_lines, ["listener down", "listener up"]);
}

#[test]
fn a_contact_held_on_its_down_reports_down_and_up_but_no_tap() {
    // A scrollable touched while it moves holds the contact.
    let bed = Bed::new();
    let region = bed.region("region");
    let hold = HoldGestureRecognizer::builder(bed.binding.arena().clone()).build();
    let scrollable = bed.target("scrollable", recognizer_set(&hold));
    let route = path([listener_entry(&scrollable, 1)]);
    bed.send(&down(1, at(0.0, 0.0)), &route);
    bed.send(&up(1, at(0.0, 0.0)), &route);
    assert_eq!(
        region.phases(),
        [(Down, Outside), (Up, Outside)],
        "a moving scrollable"
    );
    // A double tap's bounced second down.
    let bed = Bed::new();
    let region = bed.region("region");
    let double = DoubleTapGestureRecognizer::builder(bed.binding.arena().clone())
        .on_double_tap(|_| {})
        .build();
    let detector = bed.target("detector", recognizer_set(&double));
    let route = path([listener_entry(&detector, 1)]);
    bed.send(&down(1, at(100.0, 100.0)), &route);
    bed.clock.advance(Duration::from_millis(10));
    bed.send(&up(1, at(100.0, 100.0)), &route);
    region.clear();
    bed.clock.advance(Duration::from_millis(20));
    bed.send(&down(1, at(100.0, 100.0)), &route);
    bed.clock.advance(Duration::from_millis(20));
    bed.send(&up(1, at(100.0, 100.0)), &route);
    assert_eq!(
        region.phases(),
        [(Down, Outside), (Up, Outside)],
        "a bounced down"
    );
}

#[test]
fn a_first_click_inside_a_region_is_inside_it() {
    let bed = Bed::new();
    let region = bed.region("region");
    let listener = bed.listener("listener");
    // Leaf first: the target, the first-click box over it, then the region around both.
    let route = path([
        listener_entry(&listener, 1),
        HitTestEntry::new(RenderId::new(2))
            .metadata(HitMetadata::new(FirstClickTarget))
            .subtree_entries(1),
        region.entry(RenderId::new(3)).subtree_entries(2),
    ]);
    let PointerEvent::Down(press) =
        down_with(1, at(0.0, 0.0), PointerKind::Mouse, PointerButton::PRIMARY)
    else {
        unreachable!("a down builder builds a down")
    };
    bed.send(&PointerEvent::Down(press.with_first_click()), &route);
    assert_eq!(
        region.phases(),
        [(Down, Inside)],
        "classified from the whole path"
    );
    assert_eq!(bed.lines(), ["listener down", "region Down Inside"]);
}

#[test]
fn a_click_that_only_activates_its_window_reaches_no_region() {
    let bed = Bed::new();
    let region = bed.region("region");
    let route = path([region.entry(RenderId::new(1))]);
    let PointerEvent::Down(press) =
        down_with(1, at(0.0, 0.0), PointerKind::Mouse, PointerButton::PRIMARY)
    else {
        unreachable!("a down builder builds a down")
    };
    bed.send(&PointerEvent::Down(press.with_first_click()), &route);
    bed.send(
        &up_with(1, at(0.0, 0.0), PointerKind::Mouse, PointerButton::PRIMARY),
        &route,
    );
    assert_eq!(region.phases(), []);
}

#[test]
fn a_down_refused_for_identities_or_the_cap_reaches_no_region() {
    // Identities exhausted.
    let clock = ManualClock::new();
    let binding = GestureBinding::with_clock(Rc::new(clock)).with_sequences_after(u64::MAX);
    let region = ScriptedTapRegion::register(binding.tap_regions());
    let route = path([region.entry(RenderId::new(1))]);
    binding.handle_pointer_event(&down(1, at(0.0, 0.0)), |_| route.clone());
    binding.handle_pointer_event(&up(1, at(0.0, 0.0)), |_| route.clone());
    assert_eq!(region.phases(), [], "identities exhausted");
    // The cap: the oldest contact's cancellation admits another, so the down finds no room.
    let bed = Bed::new();
    let region = bed.region("region");
    let binding = Rc::downgrade(&bed.binding);
    let readmitted = Rc::new(Cell::new(false));
    let once = Rc::clone(&readmitted);
    let oldest = bed.lane.enter(|| {
        bed.lane
            .dispatch_handle()
            .register_pointer(move |dispatch| {
                if matches!(dispatch.local, PointerEvent::Cancel(_)) && !once.replace(true) {
                    let binding = binding.upgrade().expect("live binding");
                    binding.handle_pointer_event(&down(99, at(0.0, 0.0)), |_| HitTestResult::new());
                }
            })
            .expect("register target")
    });
    bed.send(&down(1, at(0.0, 0.0)), &path([listener_entry(&oldest, 1)]));
    for pointer in 2..=32 {
        bed.send(&down(pointer, at(0.0, 0.0)), &path([]));
    }
    bed.send(
        &down(33, at(0.0, 0.0)),
        &path([region.entry(RenderId::new(2))]),
    );
    assert!(readmitted.get(), "the oldest contact was evicted");
    assert!(!bed.binding.has_hit_test(id(33)), "the down was refused");
    assert!(
        !region.phases().contains(&(Down, Inside)),
        "the refused down reached no region: {:?}",
        region.phases()
    );
}

#[test]
fn a_down_the_tree_could_not_answer_reaches_no_region() {
    let bed = Bed::new();
    let region = bed.region("region");
    bed.send_hit(InputSurface::Window, &down(1, at(0.0, 0.0)), || {
        DownHit::Unanswered
    });
    assert!(
        bed.binding.has_hit_test(id(1)),
        "the contact is admitted as before"
    );
    bed.send(&up(1, at(0.0, 0.0)), &path([]));
    assert_eq!(region.phases(), []);
}

#[test]
fn a_down_whose_hit_test_panicked_is_outside_no_region() {
    let bed = Bed::new();
    let on_path = bed.region("on path");
    let off_path = bed.region("off path");
    off_path.set_consumes_outside(true);
    let taps = Rc::new(Cell::new(0));
    let counted = Rc::clone(&taps);
    let tap = TapGestureRecognizer::builder(bed.binding.arena().clone())
        .on_tap(move |_| counted.set(counted.get() + 1))
        .build();
    let detector = bed.target("detector", recognizer_set(&tap));
    let route = path([
        listener_entry(&detector, 1),
        on_path.entry(RenderId::new(2)),
    ]);
    bed.send_hit(InputSurface::Window, &down(1, at(0.0, 0.0)), || {
        DownHit::Answered {
            path: route.clone(),
            enclosing: smallvec::SmallVec::new(),
            cut: true,
        }
    });
    bed.send(&up(1, at(0.0, 0.0)), &route);
    assert_eq!(
        on_path.phases(),
        [(Down, Inside), (Up, Inside), (Tap, Inside)]
    );
    assert_eq!(off_path.phases(), [], "no region is answered outside");
    assert_eq!(taps.get(), 1, "no hold was taken");
}

#[test]
fn a_press_on_an_embedded_view_is_inside_the_region_around_it() {
    let bed = Bed::new();
    let around = bed.region("around");
    let surface = bed.binding.embed_surface().expect("surface id");
    let mut enclosing = smallvec::SmallVec::new();
    enclosing.push((RenderId::new(9), around.mark()));
    bed.send_hit(surface, &down(1, at(0.0, 0.0)), move || DownHit::Answered {
        path: path([]),
        enclosing,
        cut: false,
    });
    bed.send(&up(1, at(0.0, 0.0)), &path([]));
    assert_eq!(
        around.phases(),
        [(Down, Inside), (Up, Inside), (Tap, Inside)]
    );
}

#[test]
fn a_scope_on_the_path_hides_the_regions_drawn_under_it() {
    let bed = Bed::new();
    let beneath = bed.region("beneath");
    let above = bed.region("above");
    let scope = RenderId::new(5);
    beneath.hide_under(scope);
    let route = path([HitTestEntry::new(scope).metadata(HitMetadata::new(TapRegionScopeMark))]);
    bed.send(&down(1, at(0.0, 0.0)), &route);
    assert_eq!(beneath.phases(), []);
    assert_eq!(above.phases(), [(Down, Outside)]);
}

/// How a row ends its contact.
type Ending = fn(&Bed, &Rc<ScriptedTapRegion>);

#[test]
fn a_contact_that_ends_without_an_up_reports_cancel_once() {
    let rows: [(&str, Ending, bool); 11] = [
        (
            "platform cancel",
            |bed, _| {
                bed.send(
                    &make_cancel_event_for_id(id(1), PointerKind::Touch),
                    &path([]),
                );
            },
            true,
        ),
        (
            "second down on the pointer",
            |bed, _| {
                bed.send(&down(1, at(5.0, 5.0)), &path([]));
            },
            true,
        ),
        (
            "eviction at the pointer cap",
            |bed, _| {
                for pointer in 2..=33 {
                    bed.send(&down(pointer, at(0.0, 0.0)), &path([]));
                }
            },
            true,
        ),
        (
            "lost capture",
            |bed, _| {
                // Row set-up holds the capture in the target; releasing it ends the contact.
                CAPTURE.with(|held| drop(held.borrow_mut().take()));
                bed.send(&moved(1, at(1.0, 0.0), PointerKind::Touch), &path([]));
            },
            true,
        ),
        (
            "window lost focus",
            |bed, _| bed.binding.cancel_active_pointers(),
            true,
        ),
        (
            "removed device",
            |bed, _| {
                bed.send(
                    &PointerEvent::DeviceRemoved(PointerDeviceChange::new(
                        DeviceId::try_from(7_u64).expect("device"),
                        PointerKind::Touch,
                        EventTime::from_nanos(1),
                    )),
                    &path([]),
                );
            },
            true,
        ),
        (
            "withdrawn surface",
            |bed, _| {
                if let Some(InputSurface::Embedded(surface)) = SURFACE.with(Cell::get) {
                    bed.binding.withdraw_surface(surface);
                }
            },
            true,
        ),
        ("route replaced at admission", |_, _| {}, true),
        (
            "lifecycle pause",
            |bed, _| bed.binding.handle_lifecycle_pause(),
            true,
        ),
        (
            "closing presentation",
            |bed, _| close_gestures(&bed.binding, CloseMode::Ordinary),
            true,
        ),
        (
            "close preserving a failure",
            |bed, _| {
                close_gestures(&bed.binding, CloseMode::PreservingFailure);
            },
            false,
        ),
    ];
    for (name, end, tells) in rows {
        let bed = Bed::new();
        let region = bed.region("region");
        let capturing = bed.lane.enter(|| {
            bed.lane
                .dispatch_handle()
                .register_pointer(|dispatch| {
                    if let Ok(capture) = dispatch.capture() {
                        CAPTURE.with(|held| *held.borrow_mut() = Some(capture));
                    }
                })
                .expect("register target")
        });
        let route = path([listener_entry(&capturing, 1)]);
        let surface = match name {
            "withdrawn surface" => {
                let surface = bed.binding.embed_surface().expect("surface id");
                SURFACE.with(|cell| cell.set(Some(surface)));
                surface
            }
            _ => InputSurface::Window,
        };
        let mut first = down(1, at(0.0, 0.0));
        if let PointerEvent::Down(press) = &mut first {
            press.pointer = press
                .pointer
                .with_device(DeviceId::try_from(7_u64).expect("device"));
        }
        if name == "route replaced at admission" {
            // The hit test of a second down on the pointer admits a contact for it first;
            // the second down's admission replaces that one.
            bed.send(&first, &route);
            region.clear();
            let binding = Rc::downgrade(&bed.binding);
            bed.lane.enter(|| {
                bed.binding
                    .handle_pointer_event(&down(1, at(2.0, 2.0)), |_| {
                        let binding = binding.upgrade().expect("live binding");
                        binding
                            .handle_pointer_event(&down(1, at(3.0, 3.0)), |_| HitTestResult::new());
                        HitTestResult::new()
                    });
            });
            let heard = region.heard();
            // The first contact hears its cancellation first; the inner one is the first down.
            let inner = heard
                .iter()
                .find(|(event, _)| event.phase == Down)
                .expect("the inner contact was heard")
                .0
                .contact;
            let inner_events: Vec<_> = heard
                .iter()
                .filter(|(event, _)| event.contact == inner)
                .map(|(event, _)| event.phase)
                .collect();
            assert_eq!(inner_events, [Down, Cancel], "{name}");
            CAPTURE.with(|held| drop(held.borrow_mut().take()));
            SURFACE.with(|cell| cell.set(None));
            continue;
        }
        bed.send_hit(surface, &first, || DownHit::answered(route.clone()));
        let contact = region.heard()[0].0.contact;
        end(&bed, &region);
        // Whatever follows names another contact or nothing.
        bed.binding.cancel_active_pointers();
        let of_contact: Vec<_> = region
            .heard()
            .into_iter()
            .filter(|(event, _)| event.contact == contact)
            .map(|(event, _)| event.phase)
            .collect();
        let expected: &[TapPhase] = if tells { &[Down, Cancel] } else { &[Down] };
        assert_eq!(of_contact, expected, "{name}");
        CAPTURE.with(|held| drop(held.borrow_mut().take()));
        SURFACE.with(|cell| cell.set(None));
    }
}

thread_local! {
    static CAPTURE: RefCell<Option<PointerCapture>> = const { RefCell::new(None) };
    static SURFACE: Cell<Option<InputSurface>> = const { Cell::new(None) };
}

/// An arena member that logs its verdicts.
struct Probe {
    log: Log,
}

impl GestureArenaMember for Probe {
    fn accept_gesture(&self, _: GestureContest) {
        self.log.borrow_mut().push("member accepted".to_owned());
    }
    fn reject_gesture(&self, _: GestureContest) {
        self.log.borrow_mut().push("member rejected".to_owned());
    }
}

#[test]
fn a_close_tells_regions_as_it_tells_arena_members() {
    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Row {
        Ordinary,
        Preserving,
        DuringTerminal,
        TurnedPreserving,
    }
    for row in [
        Row::Ordinary,
        Row::Preserving,
        Row::DuringTerminal,
        Row::TurnedPreserving,
    ] {
        let bed = Bed::new();
        let region = bed.region("region");
        let probe = Rc::new(Probe {
            log: Rc::clone(&bed.log),
        });
        let binding = Rc::downgrade(&bed.binding);
        let target = bed.lane.enter(|| {
            bed.lane
                .dispatch_handle()
                .register_pointer(move |dispatch| {
                    let binding = binding.upgrade().expect("live binding");
                    match (row, dispatch.local) {
                        (Row::DuringTerminal, PointerEvent::Move(_)) => {
                            close_gestures(&binding, CloseMode::Ordinary);
                        }
                        (Row::TurnedPreserving, PointerEvent::Move(_)) => {
                            close_gestures(&binding, CloseMode::Ordinary);
                            std::panic::panic_any("a callback after the close panics");
                        }
                        _ => {}
                    }
                })
                .expect("register target")
        });
        let route = path([listener_entry(&target, 1)]);
        bed.send(&down(1, at(0.0, 0.0)), &route);
        // Two members, so the closed arena resolves nothing before the up sweeps it.
        let _entry = bed.binding.arena().add(id(1), &probe);
        let _second = bed.binding.arena().add(id(1), &probe);
        bed.lines();
        match row {
            Row::Ordinary => close_gestures(&bed.binding, CloseMode::Ordinary),
            Row::Preserving => close_gestures(&bed.binding, CloseMode::PreservingFailure),
            Row::DuringTerminal | Row::TurnedPreserving => {
                // The up's owed motion runs the callback that closes the presentation.
                bed.lane.enter(|| {
                    bed.binding
                        .handle_pointer_event(&moved(1, at(1.0, 0.0), PointerKind::Touch), |_| {
                            HitTestResult::new()
                        });
                    let ended = catch_unwind(AssertUnwindSafe(|| {
                        bed.binding
                            .handle_pointer_event(&up(1, at(1.0, 0.0)), |_| HitTestResult::new());
                    }));
                    assert_eq!(ended.is_err(), row == Row::TurnedPreserving, "{row:?}");
                });
            }
        }
        // The drain rejects the arena's members in an ordinary close and none in a
        // preserving one; the regions follow the same mode. In the rows closed from an up's
        // owed motion the up's sweep has already accepted the contact's member, so the
        // drain finds nothing to reject.
        let expected: &[&str] = match row {
            Row::Ordinary => &[
                "member rejected",
                "member rejected",
                "region Cancel Outside",
            ],
            Row::Preserving => &[],
            Row::DuringTerminal => &["member accepted", "region Cancel Outside"],
            Row::TurnedPreserving => &["member accepted"],
        };
        assert_eq!(bed.lines(), expected, "{row:?}");
        assert!(
            !region
                .phases()
                .iter()
                .any(|(phase, _)| matches!(phase, Up | Tap)),
            "{row:?}: a terminal the close took over tells no up: {:?}",
            region.phases()
        );
    }
}

#[test]
fn a_claimed_hand_off_tells_no_region() {
    let bed = Bed::new();
    let region = bed.region("region");
    let drag =
        DragGestureRecognizer::builder(bed.binding.arena().clone(), DragAxis::Horizontal).build();
    let dragger = bed.target("dragger", recognizer_set(&drag));
    // A rival makes the win a claim; a lone member wins unclaimed.
    let rival =
        DragGestureRecognizer::builder(bed.binding.arena().clone(), DragAxis::Vertical).build();
    let rival = bed.target("rival", recognizer_set(&rival));
    let listener = bed.listener("listener");
    let route = path([
        listener_entry(&dragger, 1),
        listener_entry(&rival, 2),
        listener_entry(&listener, 3),
    ]);
    bed.send(&down(1, at(0.0, 0.0)), &route);
    bed.send(&moved(1, at(60.0, 0.0), PointerKind::Touch), &route);
    bed.send(&moved(1, at(90.0, 0.0), PointerKind::Touch), &route);
    let lines = bed.lines();
    assert!(
        lines.iter().any(|line| line == "listener claimed"),
        "{lines:?}"
    );
    assert_eq!(
        region.phases(),
        [(Down, Outside)],
        "the hand-off ended no contact"
    );
    bed.send(&up(1, at(90.0, 0.0)), &route);
    assert_eq!(region.phases(), [(Down, Outside), (Up, Outside)]);
}

#[test]
fn a_contact_ended_from_a_down_callback_reports_its_terminal_once() {
    let bed = Bed::new();
    // Told newest first: `ending` hears the down before `later`.
    let later = bed.region("later");
    let ending = bed.region("ending");
    let binding = Rc::downgrade(&bed.binding);
    let log = Rc::clone(&bed.log);
    ending.on_deliver(move |event, side| {
        log.borrow_mut()
            .push(format!("ending {:?} {side:?}", event.phase));
        if event.phase == Down {
            let binding = binding.upgrade().expect("live binding");
            binding
                .handle_pointer_event(&make_cancel_event_for_id(id(1), PointerKind::Touch), |_| {
                    HitTestResult::new()
                });
        }
    });
    let listener = bed.listener("listener");
    let route = path([listener_entry(&listener, 1)]);
    bed.send(&down(1, at(0.0, 0.0)), &route);
    bed.binding.cancel_active_pointers();
    assert_eq!(ending.phases(), [(Down, Outside), (Cancel, Outside)]);
    assert_eq!(
        later.phases(),
        [],
        "a member that had not heard the down hears nothing"
    );
    assert_eq!(
        bed.lines()
            .into_iter()
            .filter(|line| line.starts_with("listener"))
            .collect::<Vec<_>>(),
        ["listener down", "listener cancel"]
    );
}

#[test]
fn a_second_down_from_a_region_callback_leaves_the_new_contact_whole() {
    let bed = Bed::new();
    let region = bed.region("region");
    let binding = Rc::downgrade(&bed.binding);
    let pressed_again = Rc::new(Cell::new(false));
    let once = Rc::clone(&pressed_again);
    let taps = Rc::new(Cell::new(0));
    let counted = Rc::clone(&taps);
    let tap = TapGestureRecognizer::builder(bed.binding.arena().clone())
        .on_tap(move |_| counted.set(counted.get() + 1))
        .build();
    let detector = bed.target("detector", recognizer_set(&tap));
    let route = path([listener_entry(&detector, 1)]);
    let second_route = route.clone();
    region.on_deliver(move |event, _| {
        if event.phase == Down && !once.replace(true) {
            let binding = binding.upgrade().expect("live binding");
            binding.handle_pointer_event(&down(1, at(1.0, 1.0)), |_| second_route.clone());
        }
    });
    bed.send(&down(1, at(0.0, 0.0)), &route);
    assert!(pressed_again.get());
    bed.send(&up(1, at(1.0, 1.0)), &route);
    let heard = region.heard();
    let first = heard[0].0.contact;
    let second = heard
        .iter()
        .map(|(event, _)| event.contact)
        .find(|contact| *contact != first)
        .expect("the second contact was heard");
    let phases_of = |contact| {
        heard
            .iter()
            .filter(|(event, _)| event.contact == contact)
            .map(|(event, _)| event.phase)
            .collect::<Vec<_>>()
    };
    assert_eq!(phases_of(first), [Down, Cancel]);
    assert_eq!(phases_of(second), [Down, Up, Tap]);
    assert_eq!(taps.get(), 1, "the new contact's tap");
    assert!(bed.binding.arena().is_empty());
}

#[test]
fn a_cancel_caused_by_a_down_callback_arrives_after_that_callback() {
    let bed = Bed::new();
    let region = bed.region("region");
    let binding = Rc::downgrade(&bed.binding);
    let log = Rc::clone(&bed.log);
    region.on_deliver(move |event, _| {
        log.borrow_mut().push(format!("region {:?}", event.phase));
        if event.phase == Down {
            let binding = binding.upgrade().expect("live binding");
            binding
                .handle_pointer_event(&make_cancel_event_for_id(id(1), PointerKind::Touch), |_| {
                    HitTestResult::new()
                });
            log.borrow_mut().push("down callback returns".to_owned());
        }
    });
    bed.send(&down(1, at(0.0, 0.0)), &path([]));
    assert_eq!(
        bed.lines(),
        ["region Down", "down callback returns", "region Cancel"]
    );
}

#[test]
fn a_region_mounted_during_a_contact_hears_nothing_of_it() {
    // Its own group.
    let bed = Bed::new();
    let first = bed.region("first");
    let route = path([first.entry(RenderId::new(1))]);
    bed.send(&down(1, at(0.0, 0.0)), &route);
    let mounted = bed.region("mounted");
    bed.send(&up(1, at(0.0, 0.0)), &route);
    assert_eq!(mounted.phases(), [], "its own group");
    // A group the record lists.
    let bed = Bed::new();
    let group = bed.binding.tap_regions().mint_group().expect("group");
    let listed = ScriptedTapRegion::register_in(bed.binding.tap_regions(), group);
    let route = path([listed.entry(RenderId::new(1))]);
    bed.send(&down(1, at(0.0, 0.0)), &route);
    let joined = ScriptedTapRegion::register_in(bed.binding.tap_regions(), group);
    bed.send(&up(1, at(0.0, 0.0)), &route);
    assert_eq!(joined.phases(), [], "a group the record lists");
    assert_eq!(
        listed.phases(),
        [(Down, Inside), (Up, Inside), (Tap, Inside)]
    );
}

#[test]
fn a_region_whose_group_changes_during_a_contact_keeps_its_answer() {
    let bed = Bed::new();
    let pressed = bed.region("pressed");
    let other = bed.region("other");
    let route = path([pressed.entry(RenderId::new(1))]);
    bed.send(&down(1, at(0.0, 0.0)), &route);
    other.set_group(TapRegionCell::group(&*pressed));
    bed.send(&up(1, at(0.0, 0.0)), &route);
    assert_eq!(
        other.phases(),
        [(Down, Outside), (Up, Outside), (Tap, Outside)]
    );
}

#[test]
fn a_panicking_outside_callback_leaves_the_registry_usable() {
    let bed = Bed::new();
    let calm = bed.region("calm");
    let panicking = bed.region("panicking");
    panicking.on_deliver(|_, _| std::panic::panic_any("an outside callback panics"));
    let failed = catch_unwind(AssertUnwindSafe(|| {
        bed.send(&down(1, at(0.0, 0.0)), &path([]));
    }));
    assert!(
        failed.is_err(),
        "the region's panic resumes after the binding's work"
    );
    assert_eq!(calm.phases(), [(Down, Outside)], "every member is told");
    // The contact goes on: the members it lists hear its end.
    panicking.on_deliver(|_, _| {});
    bed.send(&up(1, at(0.0, 0.0)), &path([]));
    assert_eq!(
        panicking.phases(),
        [(Down, Outside), (Up, Outside), (Tap, Outside)]
    );
    panicking.unregister();
    let later = bed.region("later");
    bed.send(&down(2, at(0.0, 0.0)), &path([]));
    bed.send(&up(2, at(0.0, 0.0)), &path([]));
    assert_eq!(
        calm.phases(),
        [
            (Down, Outside),
            (Up, Outside),
            (Tap, Outside),
            (Down, Outside),
            (Up, Outside),
            (Tap, Outside),
        ]
    );
    assert_eq!(
        later.phases(),
        [(Down, Outside), (Up, Outside), (Tap, Outside)]
    );
    assert_eq!(bed.binding.tap_regions().len(), 2);
}

// Verification of reported input defects: each asserts the behaviour the report says is broken.
mod reported {
    use super::*;
    use flui_platform::input::pointer::{
        PointerSource, ScrollDelta, ScrollEvent, ScrollPhase, ScrollPrecision, ScrollUnit,
    };

    fn pan(phase: ScrollPhase, dy: f64, nanos: u64) -> PointerEvent {
        PointerEvent::Scroll(
            ScrollEvent::new(
                PointerSource::new(id(3), PointerKind::Mouse)
                    .with_device(DeviceId::try_from(1_u64).expect("device")),
                EventTime::from_nanos(nanos),
                PointerPosition::try_new(Point::new(50.0, 60.0)).expect("position"),
                ScrollDelta::try_new(ScrollUnit::Pixels, 0.0, dy).expect("delta"),
            )
            .with_precision(ScrollPrecision::Precise)
            .with_phase(phase),
        )
    }

    fn heard_of_a_pan(dy: f64, feed: bool) -> Vec<(TapPhase, TapSide)> {
        let bed = Bed::new();
        let region = bed.region("menu");
        let target = bed.listener("content");
        if feed {
            bed.lane.enter(|| {
                bed.lane
                    .dispatch_handle()
                    .declare_scroll_contact_feed(target.clone())
                    .expect("feed")
            });
        }
        let route = path([listener_entry(&target, 1)]);
        bed.send(&pan(ScrollPhase::Began, 0.0, 1), &route);
        bed.send(&pan(ScrollPhase::Changed, dy, 2), &route);
        bed.send(&pan(ScrollPhase::Ended, 0.0, 3), &route);
        region.phases()
    }

    #[test]
    fn r2_a_touchpad_scroll_is_no_press_outside_a_region() {
        let short = heard_of_a_pan(2.0, true);
        let long = heard_of_a_pan(80.0, true);
        let undeclared = heard_of_a_pan(2.0, false);
        assert_eq!(
            (short, long, undeclared),
            (vec![], vec![], vec![]),
            "(2 px, 80 px, no feed)"
        );
    }

    #[test]
    fn r6a_a_double_tap_works_again_after_a_hold_took_its_second_press() {
        let bed = Bed::new();
        let taps = Rc::new(Cell::new(0));
        let count = Rc::clone(&taps);
        let double = DoubleTapGestureRecognizer::builder(bed.binding.arena().clone())
            .on_double_tap(move |_| count.set(count.get() + 1))
            .build();
        let hold = HoldGestureRecognizer::builder(bed.binding.arena().clone()).build();
        let (tapped, held) = (
            bed.target("double", recognizer_set(&double)),
            bed.target("hold", recognizer_set(&hold)),
        );
        let plain = path([listener_entry(&tapped, 2)]);
        let moving = path([listener_entry(&held, 1), listener_entry(&tapped, 2)]);
        let tap = |raw: u64, route: &HitTestResult| {
            bed.send(&down(raw, at(0.0, 0.0)), route);
            bed.clock.advance(Duration::from_millis(30));
            bed.send(&up(raw, at(0.0, 0.0)), route);
            bed.clock.advance(Duration::from_millis(80));
        };
        for _ in 0..2 {
            tap(5, &plain);
        }
        assert_eq!(taps.replace(0), 1, "premise: a double tap is heard");
        bed.clock.advance(Duration::from_secs(5));
        bed.lane.enter(|| bed.binding.tick_deadlines());
        tap(1, &plain);
        tap(2, &moving);
        for _ in 0..3 {
            bed.clock.advance(Duration::from_secs(5));
            bed.lane.enter(|| bed.binding.tick_deadlines());
            tap(3, &plain);
            tap(4, &plain);
        }
        assert_eq!(taps.get(), 3, "three later double taps");
    }
}
