//! ADR-0208 rows of `gesture_lifecycle_matrix`: nested composition, the
//! `Sequenced` hand-off, the delay ceiling, device admission and the
//! cancellation a claimed contact sends the rest of its route.

use flui_interaction::gesture::GestureContest;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::Duration,
};

use flui_foundation::ManualClock;
use flui_foundation::geometry::Offset;
use flui_interaction::events::{
    PointerButton, PointerEvent, PointerKind, make_down_event_for_id_with_button,
    make_move_event_for_id, make_up_event_for_id_with_button,
};
use flui_interaction::gesture::{
    CompositionError, CompositionKind, GestureArena, GestureArenaMember, GestureComposition,
    GestureDisposition, GestureObservation, GestureProfiles, GestureSettings,
    GestureSettingsProvider, ObservedComposition,
};
use flui_interaction::pointer::PointerDispatch;
use flui_interaction::{
    binding::GestureBinding,
    gesture::{
        DragAxis, DragGestureRecognizer, LongPressGestureRecognizer, RecognizerSet,
        ScaleGestureRecognizer, ScaleStartMode,
    },
    ids::PointerId,
    pointer::{HitTestEntry, HitTestResult, InteractionLane, RenderId},
};
use flui_platform::input::capabilities::PointerKindSet;
use flui_platform::{GesturePreferences, input::pointer::CancelReason, input::pointer::PenTool};

type Log = Rc<RefCell<Vec<(&'static str, GestureDisposition)>>>;

struct Probe {
    name: &'static str,
    log: Log,
}

impl GestureArenaMember for Probe {
    fn accept_gesture(&self, _: GestureContest) {
        self.log
            .borrow_mut()
            .push((self.name, GestureDisposition::Accepted));
    }
    fn reject_gesture(&self, _: GestureContest) {
        self.log
            .borrow_mut()
            .push((self.name, GestureDisposition::Rejected));
    }
}

fn probe(name: &'static str, log: &Log) -> Rc<Probe> {
    Rc::new(Probe {
        name,
        log: Rc::clone(log),
    })
}

fn id(raw: u64) -> PointerId {
    PointerId::new(std::num::NonZeroU64::new(raw).expect("nonzero pointer id"))
}

fn at(x: f64, y: f64) -> Offset<f64> {
    Offset::new(x, y)
}

fn down(pointer: PointerId, position: Offset<f64>, kind: PointerKind) -> PointerEvent {
    make_down_event_for_id_with_button(pointer, position, kind, PointerButton::PRIMARY)
        .expect("valid fixture sample")
}

use GestureDisposition::{Accepted, Rejected};

pub(crate) fn nested_composition_waits_on_an_enclosing_preferred_branch() {
    let arena = GestureArena::new();
    let (preferred, fallback) = arena
        .compose(GestureComposition::RequireFailure)
        .expect("root composition")
        .into_branches();
    let (nested, sibling) = fallback
        .compose(GestureComposition::Exclusive)
        .expect("a branch composes again")
        .into_branches();
    assert_eq!(
        nested.composition_path().collect::<Vec<_>>(),
        [CompositionKind::Exclusive, CompositionKind::RequireFailure],
        "each node reports its kind, innermost first"
    );
    let log = Log::default();
    let pointer = id(1);
    let (first, inner, other) = (
        probe("preferred", &log),
        probe("nested", &log),
        probe("sibling", &log),
    );
    let preferred_entry = preferred.add(pointer, &first);
    let nested_entry = nested.add(pointer, &inner);
    let _sibling_entry = sibling.add(pointer, &other);
    arena.close(pointer);

    nested_entry.resolve(Accepted);
    assert!(
        log.borrow().is_empty(),
        "a fallback one level down still waits for the enclosing preferred branch"
    );
    preferred_entry.resolve(Rejected);
    assert_eq!(
        *log.borrow(),
        [
            ("preferred", Rejected),
            ("sibling", Rejected),
            ("nested", Accepted)
        ]
    );
}

pub(crate) fn sequenced_hold_hands_its_won_contact_to_the_successor() {
    let arena = GestureArena::new();
    let branch = arena.sequenced().expect("sequenced composition");
    assert_eq!(
        branch.successor().composition_path().collect::<Vec<_>>(),
        [CompositionKind::Sequenced]
    );
    let log = Log::default();
    let joined = Rc::new(RefCell::new(Vec::new()));
    let observed = Rc::clone(&joined);
    let _observer = arena
        .observe(move |observation: &GestureObservation| {
            if let GestureObservation::Joined { composition, .. } = observation {
                observed
                    .borrow_mut()
                    .push(composition.first().map(ObservedComposition::kind));
            }
        })
        .expect("observer registration");
    let pointer = id(2);
    let (hold, successor, competitor) = (
        probe("hold", &log),
        probe("successor", &log),
        probe("competitor", &log),
    );
    let hold_entry = branch.hold().add(pointer, &hold);
    let successor_entry = branch.successor().add(pointer, &successor);
    let _competitor_entry = arena.add(pointer, &competitor);
    arena.close(pointer);
    assert_eq!(
        *joined.borrow(),
        [
            Some(CompositionKind::Sequenced),
            Some(CompositionKind::Sequenced),
            None
        ],
        "each admission reports the relation it joined under"
    );

    successor_entry.resolve(Accepted);
    assert!(
        log.borrow().is_empty(),
        "a successor never wins the arena itself"
    );
    hold_entry.resolve(Accepted);
    assert_eq!(
        *log.borrow(),
        [("competitor", Rejected), ("hold", Accepted)],
        "the hold's win keeps its successor admitted"
    );
    assert!(branch.hand_off(pointer), "the won contact hands off");
    assert_eq!(log.borrow().last(), Some(&("successor", Accepted)));
    assert!(!branch.hand_off(pointer), "a contact hands off once");
    assert_eq!(log.borrow().len(), 3, "every member settles exactly once");
}

/// An earlier generation a hold kept past its Up sweeps while the same
/// pointer's next contact is down, its hold won and its successor carried:
/// the sweep ends only its own contest's successors.
pub(crate) fn a_swept_earlier_generation_keeps_the_next_contacts_successors() {
    let arena = GestureArena::new();
    let branch = arena.sequenced().expect("sequenced composition");
    let log = Log::default();
    let pointer = id(1);
    let earlier = probe("earlier", &log);
    let earlier_entry = arena.add(pointer, &earlier);
    earlier_entry.hold();
    arena.close(pointer);
    arena.sweep(pointer);

    let (hold, successor) = (probe("hold", &log), probe("successor", &log));
    let hold_entry = branch.hold().add(pointer, &hold);
    let _successor_entry = branch.successor().add(pointer, &successor);
    arena.close(pointer);
    hold_entry.resolve(Accepted);
    earlier_entry.release();
    assert_eq!(
        *log.borrow(),
        [("hold", Accepted), ("earlier", Accepted)],
        "the earlier contest settles alone"
    );
    assert!(branch.hand_off(pointer), "the next contact still hands off");
    assert_eq!(log.borrow().last(), Some(&("successor", Accepted)));
}

/// A fallback that asked for a contact its preferred member still blocked takes it at the next
/// frame once that member is gone, dropped with nobody to report it, and not only at the Up.
///
/// Red-check: let a drain queue the lone default winner alone, and it settles nothing here.
/// ```diff
/// src/gesture/arena/mod.rs
/// -                ArenaFollowUp::DeferDefault | ArenaFollowUp::ResolveInFavorOf(_) => {
/// +                ArenaFollowUp::DeferDefault => {
///                      self.queue_default_resolution(slot.pointer, &slot);
///                  }
/// +                ArenaFollowUp::ResolveInFavorOf(_) => {}
/// ```
pub(crate) fn a_waiting_fallback_wins_once_its_preferred_member_is_gone() {
    let arena = GestureArena::new();
    let (preferred, fallback) = arena
        .compose(GestureComposition::RequireFailure)
        .expect("composition")
        .into_branches();
    let log = Log::default();
    let pointer = id(1);
    let (first, second, peer) = (
        probe("preferred", &log),
        probe("fallback", &log),
        probe("peer", &log),
    );
    let _preferred_entry = preferred.add(pointer, &first);
    let fallback_entry = fallback.add(pointer, &second);
    let _peer_entry = arena.add(pointer, &peer);
    arena.close(pointer);
    fallback_entry.resolve(Accepted);
    arena.drain_deferred_resolutions();
    assert_eq!(*log.borrow(), [], "the preferred member still competes");
    drop(first);
    arena.drain_deferred_resolutions();
    assert_eq!(*log.borrow(), [("peer", Rejected), ("fallback", Accepted)]);
}

/// What a successor says after its hold won counts at the hand-off, as what it said before does: a
/// refusal ends its membership at once, and a request puts it before those that did not ask.
/// Through its entry and through the arena alike.
///
/// Red-check: leave the votes of a resolved contest unread, and `one` gets the contact each time.
/// ```diff
/// src/gesture/arena/mod.rs
/// -        let index = carried.iter().position(named)?;
/// +        let _ = named;
/// +        let index: usize = None?;
/// ```
pub(crate) fn a_successor_votes_until_its_contact_is_handed_off() {
    for through in ["entry", "arena", "arena.resolve"] {
        for vote in [Rejected, Accepted] {
            let arena = GestureArena::new();
            let branch = arena.sequenced().expect("sequenced composition");
            let log = Log::default();
            let pointer = id(1);
            let (hold, one, two) = (probe("hold", &log), probe("one", &log), probe("two", &log));
            let hold_entry = branch.hold().add(pointer, &hold);
            let one_entry = branch.successor().add(pointer, &one);
            let two_entry = branch.successor().add(pointer, &two);
            arena.close(pointer);
            hold_entry.resolve(Accepted);
            let (voter, entry) = match vote {
                Rejected => (&one, &one_entry),
                Accepted => (&two, &two_entry),
            };
            let voter: Rc<dyn GestureArenaMember> = Rc::clone(voter) as _;
            match (through, vote) {
                ("entry", _) => entry.resolve(vote),
                ("arena.resolve", Accepted) => arena.resolve(pointer, Some(&voter)),
                (_, Accepted) => arena.accept(pointer, &voter),
                (_, Rejected) => arena.reject(pointer, &voter),
            }
            let refused = vote == Rejected;
            assert_eq!(log.borrow().last() == Some(&("one", Rejected)), refused);
            assert!(branch.hand_off(pointer));
            assert_eq!(
                *log.borrow(),
                [("hold", Accepted), ("one", Rejected), ("two", Accepted)],
                "{vote:?} through the {through}"
            );
        }
    }
}

/// A binding that closes while a contact waits for its hand-off ends that contact: the successor
/// hears it lost, once, or nothing where the close owes a failure, and a later vote reaches nobody.
///
/// Red-check: detach the pointers with a contest alone at the close, and the successor never hears
/// of it, then is rejected by a vote it casts on a closed arena.
/// ```diff
/// src/gesture/arena/mod.rs
///          // A contact whose hold won has no contest left, only the successors it carries.
/// -        pointers.extend(
/// -            self.shared
/// -                .carried
/// -                .borrow()
/// -                .iter()
/// -                .map(|carried| carried.contest.pointer()),
/// -        );
/// ```
pub(crate) fn a_close_ends_the_contact_a_successor_waits_for() {
    use flui_interaction::__runtime::CloseMode;
    for (mode, told) in [
        (CloseMode::Ordinary, true),
        (CloseMode::PreservingFailure, false),
    ] {
        let lane = InteractionLane::try_new().expect("lane");
        let binding = GestureBinding::with_clock(Rc::new(ManualClock::new()));
        let branch = binding.arena().sequenced().expect("sequenced");
        let log = Log::default();
        let pointer = id(1);
        let (hold, successor) = (probe("hold", &log), probe("successor", &log));
        let hold_entry = branch.hold().add(pointer, &hold);
        let successor_entry = branch.successor().add(pointer, &successor);
        binding.arena().close(pointer);
        hold_entry.resolve(Accepted);
        lane.enter(|| flui_interaction::__runtime::close_gestures(&binding, mode));
        let lost = || {
            let heard = log.borrow();
            heard
                .iter()
                .filter(|heard| **heard == ("successor", Rejected))
                .count()
        };
        assert_eq!(lost(), usize::from(told), "{mode:?}: at the close");
        successor_entry.resolve(Rejected);
        assert!(!branch.hand_off(pointer), "the arena is closed");
        assert_eq!(lost(), usize::from(told), "{mode:?}: after a late vote");
    }
}

/// A drag that got its contact from a long press owns its motion as one that won the arena itself
/// does: hover freezes under it until the contact ends.
///
/// Red-check: hand the contact over without latching it, and hover goes on under the drag.
/// ```diff
/// src/gesture/arena/mod.rs
/// -        if chosen.moves {
/// +        if false {
///              self.latch_motion(pointer);
/// ```
pub(crate) fn hover_freezes_under_a_drag_a_long_press_handed_over() {
    let clock = ManualClock::new();
    let lane = InteractionLane::try_new().expect("lane");
    let binding = GestureBinding::with_clock(Rc::new(clock.clone()));
    let branch = Rc::new(binding.arena().sequenced().expect("sequenced"));
    let pointer = id(9);
    let handing = Rc::clone(&branch);
    let hold = LongPressGestureRecognizer::builder(branch.hold())
        .on_long_press(move || assert!(handing.hand_off(pointer)))
        .build();
    let drag = DragGestureRecognizer::builder(branch.successor(), DragAxis::Free).build();
    let mut set = RecognizerSet::default();
    set.attach(&hold);
    set.attach(&drag);
    let mut route = HitTestResult::new();
    let target = lane.enter(|| {
        lane.dispatch_handle()
            .register_pointer(move |dispatch| set.dispatch(dispatch))
            .expect("register target")
    });
    route.add(HitTestEntry::new(RenderId::new(1)).pointer_target(target));
    let send = |event: PointerEvent| {
        lane.enter(|| {
            binding.handle_pointer_event(&event, |_| route.clone());
            binding.flush_pending_moves();
            binding.drain_deferred_arena_resolutions();
        });
    };
    send(down(pointer, at(0.0, 0.0), PointerKind::Mouse));
    assert!(!binding.is_hover_frozen(), "nothing moves yet");
    clock.advance(Duration::from_millis(700));
    lane.enter(|| binding.tick_deadlines());
    assert!(binding.is_hover_frozen(), "the drag has the contact");
    send(
        make_up_event_for_id_with_button(
            pointer,
            at(0.0, 0.0),
            PointerKind::Mouse,
            PointerButton::PRIMARY,
        )
        .expect("finite up"),
    );
    assert!(!binding.is_hover_frozen(), "the contact ended");
}

pub(crate) fn sequenced_successor_fails_with_its_hold() {
    let arena = GestureArena::new();
    let branch = arena.sequenced().expect("sequenced composition");
    let log = Log::default();
    let pointer = id(3);
    let (hold, successor, competitor) = (
        probe("hold", &log),
        probe("successor", &log),
        probe("competitor", &log),
    );
    let hold_entry = branch.hold().add(pointer, &hold);
    let _successor_entry = branch.successor().add(pointer, &successor);
    let _competitor_entry = arena.add(pointer, &competitor);
    arena.close(pointer);

    hold_entry.resolve(Rejected);
    assert_eq!(
        *log.borrow(),
        [("hold", Rejected), ("successor", Rejected)],
        "a successor whose hold failed fails with it"
    );
    arena.drain_deferred_resolutions();
    assert_eq!(log.borrow().last(), Some(&("competitor", Accepted)));
}

pub(crate) fn unhanded_successor_is_rejected_when_its_contact_ends() {
    let arena = GestureArena::new();
    let branch = arena.sequenced().expect("sequenced composition");
    let log = Log::default();
    let pointer = id(4);
    let (hold, successor) = (probe("hold", &log), probe("successor", &log));
    let hold_entry = branch.hold().add(pointer, &hold);
    let _successor_entry = branch.successor().add(pointer, &successor);
    arena.close(pointer);
    hold_entry.resolve(Accepted);
    arena.sweep(pointer);
    assert_eq!(*log.borrow(), [("hold", Accepted), ("successor", Rejected)]);
    assert!(
        !branch.hand_off(pointer),
        "an ended contact cannot hand off"
    );
}

pub(crate) fn composition_refuses_a_path_past_the_delay_ceiling() {
    let hold = Duration::from_millis(1300);
    let arena =
        GestureArena::new().with_settings(GestureSettings::default().with_long_press_timeout(hold));
    let sequenced = arena
        .sequenced()
        .expect("a 1300 ms hold fits the 1500 ms ceiling");
    assert_eq!(
        sequenced
            .hold()
            .compose(GestureComposition::RequireFailure)
            .err(),
        Some(CompositionError::DelayCeilingExceeded {
            sum: hold + GestureSettings::default().double_tap_timeout(),
            ceiling: GestureSettings::default().max_resolution_delay(),
        }),
        "a double-tap wait below the hold exceeds the ceiling"
    );

    // The host's touch-and-hold floor raises the hold this scope uses, but the
    // ceiling sums authored values (ADR-0212 §3).
    let observed = GestureSettings::resolve_preferences(
        &GestureSettings::default(),
        &GesturePreferences::default().with_long_press_timeout(hold),
        None,
    )
    .expect("observation resolves");
    let scope = GestureSettingsProvider::from(GestureProfiles::uniform(observed))
        .overridden_by(GestureSettings::default());
    assert_eq!(
        scope.snapshot_for(PointerKind::Touch).long_press_timeout(),
        hold,
        "the floor applies to the scope's contacts"
    );
    let floored = GestureArena::new().with_settings(scope);
    assert!(
        floored
            .sequenced()
            .expect("authored hold")
            .hold()
            .compose(GestureComposition::RequireFailure)
            .is_ok(),
        "a raised floor never turns a valid tree into a composition error"
    );
}

pub(crate) fn closed_arena_refuses_composition() {
    let lane = InteractionLane::try_new().expect("owner lane");
    let binding = GestureBinding::with_clock(Rc::new(ManualClock::new()));
    lane.enter(|| {
        flui_interaction::__runtime::close_gestures(
            &binding,
            flui_interaction::__runtime::CloseMode::Ordinary,
        );
    });
    assert_eq!(
        binding.arena().compose(GestureComposition::Exclusive).err(),
        Some(CompositionError::Closed)
    );
}

pub(crate) fn allowed_devices_refuse_other_kinds_before_the_arena() {
    let arena = GestureArena::new();
    let pen_only = DragGestureRecognizer::builder(arena.clone(), DragAxis::Free)
        .allowed_devices(PointerKindSet::PEN)
        .build();
    let mut set = RecognizerSet::default();
    set.attach(&pen_only);
    let finger = down(id(5), at(0.0, 0.0), PointerKind::Touch);
    set.dispatch(PointerDispatch::at_root(&finger));
    assert_eq!(arena.member_count(id(5)), 0, "a finger is refused");
    let pen = down(id(6), at(0.0, 0.0), PointerKind::Pen { tool: PenTool::Tip });
    set.dispatch(PointerDispatch::at_root(&pen));
    assert_eq!(arena.member_count(id(6)), 1, "the pen is admitted");
}

type Events = Rc<RefCell<Vec<&'static str>>>;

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

/// The winner's listener keeps the contact; every other listener on the
/// route, losers' and observers' alike, hears one `Cancel(Claimed)` and
/// nothing more (ADR-0208 rule 5).
pub(crate) fn claimed_contact_cancels_every_other_listener_once() {
    for kind in [PointerKind::Touch, PointerKind::Mouse] {
        let lane = InteractionLane::try_new().expect("owner lane");
        let binding = GestureBinding::with_clock(Rc::new(ManualClock::new()));
        let arena = binding.arena().clone();
        let starts = Events::default();
        let started = Rc::clone(&starts);
        let winner = DragGestureRecognizer::builder(arena.clone(), DragAxis::Horizontal)
            .on_start(move |_| started.borrow_mut().push("winner"))
            .build();
        let loser = DragGestureRecognizer::builder(arena, DragAxis::Vertical).build();
        let (inner, outer, observer) = (Events::default(), Events::default(), Events::default());
        let route = lane.enter(|| {
            let handle = lane.dispatch_handle();
            let target = |recognizer: Option<&Rc<DragGestureRecognizer>>, log: &Events| {
                let mut set = RecognizerSet::default();
                if let Some(recognizer) = recognizer {
                    set.attach(recognizer);
                }
                let log = Rc::clone(log);
                handle
                    .register_pointer(move |dispatch| {
                        log.borrow_mut().push(event_name(dispatch.local));
                        set.dispatch(dispatch);
                    })
                    .expect("register target")
            };
            let targets = [
                target(Some(&winner), &inner),
                target(Some(&loser), &outer),
                target(None, &observer),
            ];
            let mut route = HitTestResult::new();
            for (index, target) in targets.into_iter().enumerate() {
                route.add(HitTestEntry::new(RenderId::new(index + 1)).pointer_target(target));
            }
            route
        });
        let pointer = id(7);
        let send = |event: PointerEvent| {
            lane.enter(|| {
                binding.handle_pointer_event(&event, |_| route.clone());
                binding.flush_pending_moves();
                binding.drain_deferred_arena_resolutions();
            });
        };
        send(down(pointer, at(0.0, 0.0), kind));
        send(make_move_event_for_id(pointer, at(40.0, 2.0), kind).expect("finite move"));
        send(make_move_event_for_id(pointer, at(60.0, 2.0), kind).expect("finite move"));
        send(
            make_up_event_for_id_with_button(pointer, at(60.0, 2.0), kind, PointerButton::PRIMARY)
                .expect("finite up"),
        );
        assert_eq!(*starts.borrow(), ["winner"], "{kind:?}");
        assert_eq!(*inner.borrow(), ["down", "move", "move", "up"], "{kind:?}");
        // The claiming Move was already committed to the whole route.
        for (name, log) in [("loser", &outer), ("observer", &observer)] {
            assert_eq!(
                *log.borrow(),
                ["down", "move", "claimed"],
                "{name}, {kind:?}"
            );
        }
    }
}

/// A win nobody claimed cancels no listener (ADR-0208 rule 5): a lone member's
/// default win leaves a raw listener beside it the whole contact, and a hold
/// whose win carries a successor claims the contact only at the hand-off.
pub(crate) fn unclaimed_wins_cancel_no_listener() {
    use flui_interaction::gesture::{LongPressGestureRecognizer, TapGestureRecognizer};
    for kind in [PointerKind::Touch, PointerKind::Mouse] {
        let lane = InteractionLane::try_new().expect("owner lane");
        let clock = ManualClock::new();
        let binding = GestureBinding::with_clock(Rc::new(clock.clone()));
        let arena = binding.arena().clone();
        let tap = TapGestureRecognizer::builder(arena.clone()).build();
        let branch = Rc::new(arena.sequenced().expect("sequenced composition"));
        let hold = LongPressGestureRecognizer::builder(branch.hold()).build();
        let successor = DragGestureRecognizer::builder(branch.successor(), DragAxis::Free).build();
        let rival = TapGestureRecognizer::builder(arena).build();
        let (lone, held, observer) = (Events::default(), Events::default(), Events::default());
        let routes = lane.enter(|| {
            let handle = lane.dispatch_handle();
            let target = |set: RecognizerSet, log: &Events| {
                let log = Rc::clone(log);
                handle
                    .register_pointer(move |dispatch| {
                        log.borrow_mut().push(event_name(dispatch.local));
                        set.dispatch(dispatch);
                    })
                    .expect("register target")
            };
            let mut tap_set = RecognizerSet::default();
            tap_set.attach(&tap);
            let mut hold_set = RecognizerSet::default();
            hold_set.attach(&hold);
            hold_set.attach(&successor);
            // A competitor, so the hold wins by claiming at its deadline.
            hold_set.attach(&rival);
            let observing = target(RecognizerSet::default(), &observer);
            [target(tap_set, &lone), target(hold_set, &held)].map(|inner| {
                let mut route = HitTestResult::new();
                route.add(HitTestEntry::new(RenderId::new(1)).pointer_target(inner));
                route.add(HitTestEntry::new(RenderId::new(2)).pointer_target(observing.clone()));
                route
            })
        });
        let send = |event: PointerEvent, route: &HitTestResult| {
            lane.enter(|| {
                binding.handle_pointer_event(&event, |_| route.clone());
                binding.flush_pending_moves();
                binding.drain_deferred_arena_resolutions();
            });
        };
        let moved = |pointer, x| make_move_event_for_id(pointer, at(x, 0.0), kind).expect("move");
        let up = |pointer, x| {
            make_up_event_for_id_with_button(pointer, at(x, 0.0), kind, PointerButton::PRIMARY)
                .expect("up")
        };

        let pointer = id(8);
        send(down(pointer, at(0.0, 0.0), kind), &routes[0]);
        send(moved(pointer, 0.5), &routes[0]);
        send(up(pointer, 0.5), &routes[0]);
        assert_eq!(*lone.borrow(), ["down", "move", "up"], "{kind:?}");
        assert_eq!(
            *observer.borrow(),
            ["down", "move", "up"],
            "a default win claims nothing: {kind:?}"
        );

        observer.borrow_mut().clear();
        let pointer = id(9);
        send(down(pointer, at(0.0, 0.0), kind), &routes[1]);
        clock.advance(Duration::from_millis(700));
        lane.enter(|| {
            binding.tick_deadlines();
            binding.drain_deferred_arena_resolutions();
        });
        send(moved(pointer, 0.5), &routes[1]);
        assert_eq!(
            *observer.borrow(),
            ["down", "move"],
            "the hold's win carries its successor and claims nothing: {kind:?}"
        );
        lane.enter(|| assert!(branch.hand_off(pointer), "{kind:?}"));
        send(moved(pointer, 40.0), &routes[1]);
        send(up(pointer, 40.0), &routes[1]);
        assert_eq!(
            *observer.borrow(),
            ["down", "move", "claimed"],
            "the hand-off claims the contact: {kind:?}"
        );
        assert_eq!(*held.borrow(), ["down", "move", "move", "up"], "{kind:?}");
    }
}

/// Hover freezes while a moving member owns a contact (ADR-0208 rule 6): no
/// region is entered or exited, by the dragging mouse or by another one
/// hovering, until the contact ends; the first refresh after it hit-tests,
/// under the revision of the refresh before the latch too,
/// where each source went, and the end of the latch asks for the frame that
/// runs it.
///
/// Red-check: leave a followed move's refresh remembered, and the mouse that
/// moved under the latch enters nothing.
/// ```diff
/// src/pointer/mouse_tracker.rs
///          // The position this records was never hit-tested: the next refresh must run.
/// -        inner.refreshed_at = None;
/// ```
pub(crate) fn hover_freezes_while_a_scroll_is_latched() {
    use flui_interaction::events::PointerButtons;
    use flui_interaction::pointer::{HitRevision, MouseRegionCallbacks, MouseTrackerAnnotation};
    // (dragging device, the device whose hover is watched, heard under the
    // latch, heard after the refresh that follows it)
    type Case = (
        PointerKind,
        PointerId,
        &'static [&'static str],
        &'static [&'static str],
    );
    let cases: [Case; 2] = [
        (PointerKind::Mouse, id(22), &[], &["enter B"]),
        (
            PointerKind::Touch,
            id(21),
            &["enter A"],
            &["enter A", "exit A", "enter B"],
        ),
    ];
    for (dragging, hovering, frozen_heard, heard) in cases {
        let lane = InteractionLane::try_new().expect("owner lane");
        let binding = GestureBinding::with_clock(Rc::new(ManualClock::new()));
        // A window that counts the frames asked of it.
        let window = Rc::new(
            flui_platform::testing::MockWindow::new()
                .with_size(100.0, 100.0)
                .focused(true),
        );
        let wake_window = Rc::clone(&window);
        let wake: Rc<dyn Fn()> =
            Rc::new(move || flui_platform::PlatformWindow::request_redraw(&*wake_window));
        flui_interaction::__runtime::set_pointer_capture_wake(&binding, Rc::downgrade(&wake));
        let arena = binding.arena().clone();
        let scroll = DragGestureRecognizer::builder(arena, DragAxis::Horizontal).build();
        let log = Events::default();
        let (regions, scroller) = lane.enter(|| {
            let handle = lane.dispatch_handle();
            let region = |enter: &'static str, exit: &'static str| {
                let (entered, exited) = (Rc::clone(&log), Rc::clone(&log));
                handle
                    .register_mouse_region(MouseRegionCallbacks {
                        on_enter: Some(Rc::new(move |_, _| entered.borrow_mut().push(enter))),
                        on_exit: Some(Rc::new(move |_, _| exited.borrow_mut().push(exit))),
                        ..MouseRegionCallbacks::default()
                    })
                    .expect("register region")
            };
            let mut set = RecognizerSet::default();
            set.attach(&scroll);
            let scroller = handle
                .register_pointer(move |dispatch| set.dispatch(dispatch))
                .expect("register scroller");
            (
                [region("enter A", "exit A"), region("enter B", "exit B")],
                scroller,
            )
        });
        // Region A left of x = 50, region B right of it, over one scroller.
        let route = |position: Offset<f64>| {
            let (index, region) = if position.dx < 50.0 {
                (1, regions[0].clone())
            } else {
                (2, regions[1].clone())
            };
            let id = RenderId::new(index);
            let mut route = HitTestResult::new();
            route.add(
                HitTestEntry::new(id).mouse_annotation(MouseTrackerAnnotation::new(id, region)),
            );
            route.add(HitTestEntry::new(RenderId::new(3)).pointer_target(scroller.clone()));
            route
        };
        let send = |event: PointerEvent| {
            lane.enter(|| {
                binding.handle_pointer_event(&event, route);
                binding.flush_pending_moves();
                binding.drain_deferred_arena_resolutions();
            });
        };
        let hover = |x: f64| {
            let mut event =
                make_move_event_for_id(hovering, at(x, 0.0), PointerKind::Mouse).expect("move");
            if let PointerEvent::Move(update) = &mut event {
                update.buttons = PointerButtons::NONE;
            }
            event
        };
        let contact = id(22);
        let moved = |x: f64| make_move_event_for_id(contact, at(x, 0.0), dragging).expect("move");
        if dragging == PointerKind::Touch {
            send(hover(10.0));
        }
        // A refresh before the latch, under the revision the one after it is told: a move
        // the latch only followed is probed all the same (issue #3589).
        let revision = Some(HitRevision::new(1));
        lane.enter(|| {
            binding
                .mouse_tracker()
                .refresh_devices(revision, |_, position, _| route(position));
        });
        send(down(contact, at(10.0, 0.0), dragging));
        send(moved(40.0));
        assert!(binding.is_hover_frozen(), "the drag owns the contact");
        if dragging == PointerKind::Mouse {
            send(moved(80.0));
        } else {
            send(hover(80.0));
        }
        let frozen: Vec<_> = log.borrow().clone();
        let requested = window.redraw_requests();
        send(
            make_up_event_for_id_with_button(
                contact,
                at(80.0, 0.0),
                dragging,
                PointerButton::PRIMARY,
            )
            .expect("finite up"),
        );
        assert!(!binding.is_hover_frozen(), "{dragging:?}");
        assert!(
            window.redraw_requests() > requested,
            "{dragging:?}: the latch's end asks for the frame whose refresh catches hover up"
        );
        lane.enter(|| {
            binding
                .mouse_tracker()
                .refresh_devices(revision, |_, position, _| route(position));
        });
        assert_eq!(frozen, frozen_heard, "{dragging:?}: frozen under the latch");
        assert_eq!(
            *log.borrow(),
            heard,
            "{dragging:?}: the refresh after the latch"
        );
    }
}

/// Hold on Down (ADR-0208 rule 4): a contact pressed on a moving scrollable
/// admits a hold member that beats tap and long-press on that contact, not a
/// drag. The press stays hit-testable: the tap and the long press are
/// admitted, then lose to the hold.
pub(crate) fn hold_on_down_beats_tap_and_long_press_not_drag() {
    use flui_interaction::gesture::{
        HoldEnd, HoldGestureRecognizer, LongPressGestureRecognizer, TapGestureRecognizer,
    };
    type Case = (&'static [f64], Duration, &'static [&'static str]);
    let cases: [Case; 3] = [
        (&[], Duration::from_millis(16), &["hold", "released Lifted"]),
        (
            &[],
            Duration::from_millis(700),
            &["hold", "released Lifted"],
        ),
        (
            &[2.0, 40.0, 60.0],
            Duration::from_millis(16),
            &["hold", "released Yielded", "list"],
        ),
    ];
    // The item inside the scrollable joins before the hold and loses to it;
    // a tap around the scrollable joins after it and is refused.
    for (kind, tap_outside) in [
        (PointerKind::Touch, false),
        (PointerKind::Mouse, false),
        (PointerKind::Touch, true),
    ] {
        for (moves, wait, heard) in cases {
            let lane = InteractionLane::try_new().expect("owner lane");
            let clock = ManualClock::new();
            let binding = GestureBinding::with_clock(Rc::new(clock.clone()));
            let arena = binding.arena().clone();
            let log = Events::default();
            let entry = |name: &'static str| {
                let log = Rc::clone(&log);
                move || log.borrow_mut().push(name)
            };
            let (on_tap, on_long_press, on_list, on_hold) = (
                entry("tap"),
                entry("long press"),
                entry("list"),
                entry("hold"),
            );
            let tap = TapGestureRecognizer::builder(arena.clone())
                .on_tap(move |_| on_tap())
                .build();
            let long_press = LongPressGestureRecognizer::builder(arena.clone())
                .on_long_press(on_long_press)
                .build();
            let list = DragGestureRecognizer::builder(arena.clone(), DragAxis::Vertical)
                .on_start(move |_| on_list())
                .build();
            let released = Rc::clone(&log);
            let hold = HoldGestureRecognizer::builder(arena.clone())
                .on_hold(move |_| on_hold())
                .on_release(move |end| {
                    released.borrow_mut().push(match end {
                        HoldEnd::Lifted => "released Lifted",
                        HoldEnd::Yielded => "released Yielded",
                        _ => "released otherwise",
                    });
                })
                .build();
            let reasons = Rc::new(RefCell::new(Vec::new()));
            let seen = Rc::clone(&reasons);
            let _observer = arena
                .observe(
                    move |observation: &flui_interaction::gesture::GestureObservation| {
                        if let flui_interaction::gesture::GestureObservation::Rejected {
                            reason,
                            ..
                        } = observation
                        {
                            seen.borrow_mut().push(*reason);
                        }
                    },
                )
                .expect("observer registration");
            let route = lane.enter(|| {
                let handle = lane.dispatch_handle();
                let mut item = RecognizerSet::default();
                item.attach(&tap);
                item.attach(&long_press);
                let mut scrollable = RecognizerSet::default();
                scrollable.attach(&list);
                scrollable.attach(&hold);
                let levels = if tap_outside {
                    [scrollable, item]
                } else {
                    [item, scrollable]
                };
                let mut route = HitTestResult::new();
                for (index, set) in levels.into_iter().enumerate() {
                    let target = handle
                        .register_pointer(move |dispatch| set.dispatch(dispatch))
                        .expect("register target");
                    route.add(HitTestEntry::new(RenderId::new(index + 1)).pointer_target(target));
                }
                route
            });
            let send = |event: PointerEvent| {
                lane.enter(|| {
                    binding.handle_pointer_event(&event, |_| route.clone());
                    binding.flush_pending_moves();
                    binding.drain_deferred_arena_resolutions();
                });
            };
            let pointer = id(10);
            send(down(pointer, at(0.0, 0.0), kind));
            clock.advance(wait);
            lane.enter(|| {
                binding.tick_deadlines();
                binding.drain_deferred_arena_resolutions();
            });
            let mut y = 0.0;
            for &step in moves {
                y = step;
                send(make_move_event_for_id(pointer, at(0.0, y), kind).expect("finite move"));
            }
            send(
                make_up_event_for_id_with_button(pointer, at(0.0, y), kind, PointerButton::PRIMARY)
                    .expect("finite up"),
            );
            assert_eq!(
                *log.borrow(),
                heard,
                "{kind:?}, tap outside: {tap_outside}, moves {moves:?}, held {wait:?}"
            );
            // The tap and long press that joined before the hold are rejected
            // as held out; ones that would join after it are never admitted.
            let held_out = reasons
                .borrow()
                .iter()
                .filter(|reason| **reason == flui_interaction::gesture::RejectionReason::HeldOut)
                .count();
            assert_eq!(
                held_out,
                if tap_outside { 0 } else { 2 },
                "{kind:?}, tap outside: {tap_outside}: rejections {:?}",
                reasons.borrow()
            );
        }
    }
}

/// A hold records its contact before the members it beats hear they lost
/// (ADR-0208 rule 4): a beaten member whose rejection fails leaves the hold
/// tracking, announced and released, and one whose rejection abandons the
/// contest leaves no hold announced for it.
pub(crate) fn a_hold_tracks_its_contact_before_beaten_members_hear() {
    use flui_interaction::gesture::GestureRecognizer;
    use flui_interaction::gesture::{HoldEnd, HoldGestureRecognizer};

    struct Beaten {
        on_reject: Box<dyn Fn()>,
    }
    impl GestureArenaMember for Beaten {
        fn accept_gesture(&self, _: GestureContest) {}
        fn reject_gesture(&self, _: GestureContest) {
            (self.on_reject)();
        }
    }

    type Case = (
        &'static str,
        fn(&GestureArena, PointerId),
        bool,
        &'static [&'static str],
    );
    let cases: [Case; 2] = [
        (
            "a failing rejection",
            |_, _| std::panic::panic_any("beaten member failure"),
            true,
            &["hold", "released Lifted"],
        ),
        (
            "a rejection that abandons the contest",
            |arena, pointer| arena.abandon(pointer),
            false,
            &[],
        ),
    ];
    for (name, on_reject, fails, heard) in cases {
        let arena = GestureArena::new();
        let log = Events::default();
        let (held, released) = (Rc::clone(&log), Rc::clone(&log));
        let hold = HoldGestureRecognizer::builder(arena.clone())
            .on_hold(move |_| held.borrow_mut().push("hold"))
            .on_release(move |end| {
                released.borrow_mut().push(match end {
                    HoldEnd::Lifted => "released Lifted",
                    HoldEnd::Yielded => "released Yielded",
                    _ => "released otherwise",
                });
            })
            .build();
        let pointer = id(1);
        let reentry = arena.clone();
        let beaten = Rc::new(Beaten {
            on_reject: Box::new(move || on_reject(&reentry, pointer)),
        });
        let _beaten_entry = arena.add(pointer, &beaten);
        let pressed = down(pointer, at(0.0, 0.0), PointerKind::Touch);
        let admitted = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            hold.add_pointer(PointerDispatch::at_root(&pressed));
        }));
        assert_eq!(
            admitted.is_err(),
            fails,
            "{name}: the beaten member's failure"
        );
        let lifted = make_up_event_for_id_with_button(
            pointer,
            at(0.0, 0.0),
            PointerKind::Touch,
            PointerButton::PRIMARY,
        )
        .expect("finite up");
        hold.handle_event(PointerDispatch::at_root(&lifted));
        assert_eq!(*log.borrow(), heard, "{name}");
    }
}

/// A recognizer that recognized nothing by its release leaves the contest:
/// an inner long press released early, a force press on a device without
/// pressure or a swipe that never crossed its slop cannot win the Up sweep by
/// its place on the route, so the outer tap still fires.
pub(crate) fn an_unrecognized_inner_gesture_leaves_the_outer_tap_its_contact() {
    use flui_foundation::geometry::Axis;
    use flui_interaction::gesture::{
        ForcePressGestureRecognizer, LongPressGestureRecognizer, SwipeGestureRecognizer,
        SwipeStart, TapGestureRecognizer,
    };
    /// Builds the inner recognizer into the leaf's set; the result keeps it alive.
    type Inner = fn(&GestureArena, Events, &mut RecognizerSet) -> Rc<dyn std::any::Any>;
    let inners: [(&str, Inner); 3] = [
        ("long press", |arena, log, set| {
            let recognizer = LongPressGestureRecognizer::builder(arena.clone())
                .on_long_press(move || log.borrow_mut().push("inner"))
                .build();
            set.attach(&recognizer);
            recognizer
        }),
        ("force press", |arena, log, set| {
            let recognizer = ForcePressGestureRecognizer::builder(arena.clone())
                .on_start(move |_| log.borrow_mut().push("inner"))
                .build();
            set.attach(&recognizer);
            recognizer
        }),
        ("swipe", |arena, log, set| {
            let recognizer = SwipeGestureRecognizer::builder(
                arena.clone(),
                SwipeStart::Anywhere(Axis::Horizontal),
            )
            .on_swipe(move |_| log.borrow_mut().push("inner"))
            .build();
            set.attach(&recognizer);
            recognizer
        }),
    ];
    for (name, inner) in inners {
        let lane = InteractionLane::try_new().expect("owner lane");
        let clock = ManualClock::new();
        let binding = GestureBinding::with_clock(Rc::new(clock.clone()));
        let arena = binding.arena().clone();
        let log = Events::default();
        let tapped = Rc::clone(&log);
        let tap = TapGestureRecognizer::builder(arena.clone())
            .on_tap(move |_| tapped.borrow_mut().push("outer tap"))
            .build();
        let mut leaf = RecognizerSet::default();
        let _inner = inner(&arena, Rc::clone(&log), &mut leaf);
        let mut outer = RecognizerSet::default();
        outer.attach(&tap);
        let route = lane.enter(|| {
            let handle = lane.dispatch_handle();
            let mut route = HitTestResult::new();
            for (index, set) in [leaf, outer].into_iter().enumerate() {
                let target = handle
                    .register_pointer(move |dispatch| set.dispatch(dispatch))
                    .expect("register target");
                route.add(HitTestEntry::new(RenderId::new(index + 1)).pointer_target(target));
            }
            route
        });
        let send = |event: PointerEvent| {
            lane.enter(|| {
                binding.handle_pointer_event(&event, |_| route.clone());
                binding.flush_pending_moves();
                binding.drain_deferred_arena_resolutions();
            });
        };
        let pointer = id(30);
        send(down(pointer, at(0.0, 0.0), PointerKind::Touch));
        clock.advance(Duration::from_millis(100));
        lane.enter(|| {
            binding.tick_deadlines();
            binding.drain_deferred_arena_resolutions();
        });
        send(
            make_up_event_for_id_with_button(
                pointer,
                at(0.0, 0.0),
                PointerKind::Touch,
                PointerButton::PRIMARY,
            )
            .expect("finite up"),
        );
        assert_eq!(*log.borrow(), ["outer tap"], "inner {name}");
        assert!(arena.is_empty(), "inner {name}: the contest settled");
    }
}

/// Who took a steady gesture along `heading` in steps of `step`: a vertical list, the viewer around
/// it, or neither. Of two `fingers` the second goes the opposite way, over a list of its own.
fn taker_of_a_drag(
    heading: Offset<f64>,
    step: f64,
    mode: ScaleStartMode,
    fingers: usize,
) -> [bool; 2] {
    let binding = GestureBinding::with_clock(Rc::new(ManualClock::new()));
    let lane = InteractionLane::try_new().expect("owner lane");
    let (listed, viewed) = (Rc::new(Cell::new(false)), Rc::new(Cell::new(false)));
    let by_viewer = Rc::clone(&viewed);
    let viewer = ScaleGestureRecognizer::builder(binding.arena().clone())
        .start_mode(mode)
        .on_start(move |_| by_viewer.set(true))
        .build();
    let lists = [(); 2].map(|()| {
        let by_list = Rc::clone(&listed);
        DragGestureRecognizer::builder(binding.arena().clone(), DragAxis::Vertical)
            .on_start(move |_| by_list.set(true))
            .build()
    });
    let routes = lane.enter(|| {
        let target = |attach: &dyn Fn(&mut RecognizerSet)| {
            let mut set = RecognizerSet::default();
            attach(&mut set);
            lane.dispatch_handle()
                .register_pointer(move |dispatch| {
                    set.dispatch(dispatch);
                })
                .expect("pointer target")
        };
        let around = target(&|set| set.attach(&viewer));
        lists.each_ref().map(|list| {
            let mut route = HitTestResult::new();
            let inner = target(&|set| set.attach(list));
            route.add(HitTestEntry::new(RenderId::new(1)).pointer_target(inner));
            route.add(HitTestEntry::new(RenderId::new(2)).pointer_target(around.clone()));
            route
        })
    });
    let send = |finger: usize, event: &PointerEvent| {
        lane.enter(|| {
            binding.handle_pointer_event(event, |_| routes[finger].clone());
            binding.flush_pending_moves();
            binding.drain_deferred_arena_resolutions();
        });
    };
    let pointers = [id(1), id(2)];
    // Away from the origin, and as far from it on both axes, so that rounding keeps 45° exact.
    let from = [at(100.0, -100.0), at(200.0, -100.0)];
    for finger in 0..fingers {
        let event = down(pointers[finger], from[finger], PointerKind::Touch);
        send(finger, &event);
    }
    let length = heading.dx.hypot(heading.dy);
    let mut along = 0.0;
    while along < 100.0 && !listed.get() && !viewed.get() {
        along += step;
        for (finger, way) in [(0, 1.0), (1, -1.0)].into_iter().take(fingers) {
            let there = from[finger] + heading * (way * along / length);
            let event = make_move_event_for_id(pointers[finger], there, PointerKind::Touch)
                .expect("valid move");
            send(finger, &event);
        }
    }
    [listed.get(), viewed.get()]
}

/// A drag within 45° of a list's axis is the list's inside a viewer that pans with one contact,
/// however slowly the finger goes: the viewer crosses its slop on the length of the motion and the
/// list on its part along the axis, so the viewer often asks first (ADR-0208 §2, rule 3).
///
/// Red-check: let `ScaleGestureRecognizer` accept outright, and the viewer takes the drag of the
/// first two headings.
/// ```diff
/// src/gesture/recognizers/scale.rs
/// -                .map(|c| (c.entry.clone(), lone.then(|| c.global_position - c.down)))
/// +                .map(|c| (c.entry.clone(), None))
/// ```
pub(crate) fn a_viewer_leaves_a_list_the_drag_along_its_axis() {
    for (heading, list_owns) in [
        (at(10.0, 17.0), true),
        (at(16.9, 17.0), true),
        (at(17.0, 17.0), true),
        (at(17.0, 16.9), false),
        (at(17.0, 10.0), false),
        (at(17.0, 0.0), false),
    ] {
        for step in [1.0, 19.0, 40.0] {
            assert_eq!(
                taker_of_a_drag(heading, step, ScaleStartMode::PanOrScale, 1),
                [list_owns, !list_owns],
                "[list, viewer] of a drag along {heading:?} in steps of {step}"
            );
        }
    }
}

/// Two fingers going opposite ways are the viewer's own shape: it takes both, though each goes
/// along the axis of the list under it. Red-check: claim a pinch by each finger's motion, and the
/// lists take it.
/// ```diff
/// src/gesture/recognizers/scale.rs
/// -                .map(|c| (c.entry.clone(), lone.then(|| c.global_position - c.down)))
/// +                .map(|c| (c.entry.clone(), Some(c.global_position - c.down)))
/// ```
pub(crate) fn a_viewer_takes_a_pinch_over_two_lists() {
    for mode in [ScaleStartMode::Scale, ScaleStartMode::PanOrScale] {
        let pinch = taker_of_a_drag(at(-10.0, 17.0), 1.0, mode, 2);
        assert_eq!(pinch, [false, true], "[list, viewer] of a pinch: {mode:?}");
    }
}

#[test]
fn scale_cancel_discards_buffered_frame_moves_without_firing_start() {
    use flui_interaction::gesture::{ScaleGestureRecognizer, ScaleStartMode};

    let lane = InteractionLane::try_new().expect("lane");
    let binding = GestureBinding::new();
    let arena = binding.arena().clone();

    let started = Rc::new(std::cell::Cell::new(0_usize));
    let updated = Rc::new(std::cell::Cell::new(0_usize));
    let scale = ScaleGestureRecognizer::builder(arena)
        .start_mode(ScaleStartMode::PanOrScale)
        .on_start({
            let started = Rc::clone(&started);
            move |_| started.set(started.get() + 1)
        })
        .on_update({
            let updated = Rc::clone(&updated);
            move |_| updated.set(updated.get() + 1)
        })
        .build();

    let mut set = RecognizerSet::default();
    set.attach(&scale);
    let route = lane.enter(|| {
        let handle = lane.dispatch_handle();
        let target = handle
            .register_pointer(move |d| set.dispatch(d))
            .expect("target");
        let mut hit = HitTestResult::new();
        hit.add(HitTestEntry::new(RenderId::new(1)).pointer_target(target));
        hit
    });

    let p = id(106);
    lane.enter(|| {
        binding.handle_pointer_event(&down(p, at(0.0, 0.0), PointerKind::Touch), |_| {
            route.clone()
        });
        // Dispatch a Move past slop and a Cancel in the same pointer frame:
        // the Cancel must discard the buffered frame move instead of settling and firing on_start.
        let frame = [
            make_move_event_for_id(p, at(40.0, 0.0), PointerKind::Touch).expect("move"),
            flui_interaction::events::make_cancel_event_for_id(p, PointerKind::Touch),
        ];
        binding.dispatch_pointer_frame_on(
            flui_interaction::ids::InputSurface::Window,
            &frame,
            |_| route.clone(),
        );
    });

    assert_eq!(
        started.get(),
        0,
        "cancelling a scale contact must discard buffered frame moves instead of firing on_start"
    );
    assert_eq!(
        updated.get(),
        0,
        "cancelling a scale contact must not fire on_update"
    );
}

#[test]
fn long_press_waits_for_arena_acceptance_under_require_failure() {
    use flui_interaction::gesture::{CancelOutcome, GestureRecognizer, LongPressGestureRecognizer};

    // (a) Winning branch: held while blocked, fires once preferred rejects.
    {
        let clock = ManualClock::new();
        let binding = GestureBinding::with_clock(Rc::new(clock.clone()));
        let arena = binding.arena().clone();
        let (preferred, fallback) = arena
            .compose(GestureComposition::RequireFailure)
            .expect("compose")
            .into_branches();

        let log = Log::default();
        let pref = probe("pref", &log);
        let fired = Rc::new(Cell::new(0_usize));
        let long_press = LongPressGestureRecognizer::builder(fallback)
            .on_long_press({
                let fired = Rc::clone(&fired);
                move || fired.set(fired.get() + 1)
            })
            .build();

        let p = id(107);
        let press = down(p, at(10.0, 10.0), PointerKind::Touch);
        let pref_entry = preferred.add(p, &pref);
        long_press.add_pointer(PointerDispatch::at_root(&press));
        arena.close(p);

        clock.advance(Duration::from_millis(600));
        binding.tick_deadlines();
        binding.drain_deferred_arena_resolutions();

        assert_eq!(
            fired.get(),
            0,
            "LongPress on RequireFailure::Second must not fire callbacks while the preferred branch is still undecided"
        );

        pref_entry.resolve(GestureDisposition::Rejected);
        binding.drain_deferred_arena_resolutions();

        assert_eq!(
            fired.get(),
            1,
            "LongPress must fire once the preferred branch rejects and the arena accepts it"
        );
    }

    // (b) Losing branch after Up in Claiming: preferred accepts -> pending_up clears and cancels.
    // (c) Explicit cancel() after Up in Claiming: clears pending_up, cancels, and ignores later win.
    for explicit_cancel in [false, true] {
        let clock = ManualClock::new();
        let binding = GestureBinding::with_clock(Rc::new(clock.clone()));
        let arena = binding.arena().clone();
        let (preferred, fallback) = arena
            .compose(GestureComposition::RequireFailure)
            .expect("compose")
            .into_branches();

        let log = Log::default();
        let pref = probe("pref", &log);
        let fired = Rc::new(Cell::new(0_usize));
        let cancelled = Rc::new(Cell::new(0_usize));
        let long_press = LongPressGestureRecognizer::builder(fallback)
            .on_long_press({
                let fired = Rc::clone(&fired);
                move || fired.set(fired.get() + 1)
            })
            .on_long_press_cancel({
                let cancelled = Rc::clone(&cancelled);
                move |_| cancelled.set(cancelled.get() + 1)
            })
            .build();

        let p = id(if explicit_cancel { 121 } else { 120 });
        let press = down(p, at(10.0, 10.0), PointerKind::Touch);
        let release = make_up_event_for_id_with_button(
            p,
            at(10.0, 10.0),
            PointerKind::Touch,
            PointerButton::PRIMARY,
        )
        .expect("up");
        let pref_entry = preferred.add(p, &pref);
        long_press.add_pointer(PointerDispatch::at_root(&press));
        arena.close(p);

        clock.advance(Duration::from_millis(600));
        binding.tick_deadlines();
        long_press.handle_event(PointerDispatch::at_root(&release));
        assert_eq!(fired.get(), 0, "still blocked in pending_up");

        if explicit_cancel {
            assert_eq!(
                long_press.cancel(),
                CancelOutcome::Cancelled,
                "cancel() must clear pending_up and return Cancelled"
            );
            assert_eq!(cancelled.get(), 1);
            pref_entry.resolve(GestureDisposition::Rejected);
            binding.drain_deferred_arena_resolutions();
            assert_eq!(
                fired.get(),
                0,
                "cancelled LongPress must not fire after preferred later rejects"
            );
        } else {
            pref_entry.resolve(GestureDisposition::Accepted);
            binding.drain_deferred_arena_resolutions();
            assert_eq!(
                fired.get(),
                0,
                "LongPress must not fire when preferred wins"
            );
            assert_eq!(
                cancelled.get(),
                1,
                "LongPress must fire on_long_press_cancel when pending_up loses the arena"
            );
        }
    }
}

#[test]
fn double_tap_and_multi_tap_wait_for_arena_acceptance_under_require_failure() {
    use flui_interaction::gesture::{
        CancelOutcome, DoubleTapGestureRecognizer, GestureRecognizer, MultiTapCount,
        MultiTapGestureRecognizer,
    };

    #[derive(Clone, Copy)]
    enum Outcome {
        Win,
        Lose,
        CancelWhilePending,
    }

    // DoubleTap under RequireFailure::Second (win, lose, and cancel while pending).
    for (offset, outcome) in [
        (0_u64, Outcome::Win),
        (2, Outcome::Lose),
        (4, Outcome::CancelWhilePending),
    ] {
        let clock = ManualClock::new();
        let binding = GestureBinding::with_clock(Rc::new(clock.clone()));
        let arena = binding.arena().clone();
        let (preferred, fallback) = arena
            .compose(GestureComposition::RequireFailure)
            .expect("compose")
            .into_branches();

        let log = Log::default();
        let pref = probe("pref", &log);
        let fired = Rc::new(Cell::new(0_usize));
        let cancelled = Rc::new(Cell::new(0_usize));
        let dt = DoubleTapGestureRecognizer::builder(fallback)
            .on_double_tap({
                let fired = Rc::clone(&fired);
                move |_| fired.set(fired.get() + 1)
            })
            .on_double_tap_cancel({
                let cancelled = Rc::clone(&cancelled);
                move |_| cancelled.set(cancelled.get() + 1)
            })
            .build();

        let p1 = id(108 + offset);
        let d1 = down(p1, at(10.0, 10.0), PointerKind::Touch);
        let u1 = make_up_event_for_id_with_button(
            p1,
            at(10.0, 10.0),
            PointerKind::Touch,
            PointerButton::PRIMARY,
        )
        .expect("u1");
        dt.add_pointer(PointerDispatch::at_root(&d1));
        arena.close(p1);
        clock.advance(Duration::from_millis(10));
        dt.handle_event(PointerDispatch::at_root(&u1));
        arena.sweep(p1);

        clock.advance(Duration::from_millis(60));
        let p2 = id(109 + offset);
        let d2 = down(p2, at(10.0, 10.0), PointerKind::Touch);
        let u2 = make_up_event_for_id_with_button(
            p2,
            at(10.0, 10.0),
            PointerKind::Touch,
            PointerButton::PRIMARY,
        )
        .expect("u2");
        let pref_entry = preferred.add(p2, &pref);
        dt.add_pointer(PointerDispatch::at_root(&d2));
        arena.close(p2);
        clock.advance(Duration::from_millis(10));
        dt.handle_event(PointerDispatch::at_root(&u2));

        assert_eq!(
            fired.get(),
            0,
            "DoubleTap on RequireFailure::Second must not fire while preferred is undecided"
        );
        match outcome {
            Outcome::Win => {
                pref_entry.resolve(GestureDisposition::Rejected);
                binding.drain_deferred_arena_resolutions();
                assert_eq!(fired.get(), 1);
                assert_eq!(cancelled.get(), 0);
            }
            Outcome::Lose => {
                pref_entry.resolve(GestureDisposition::Accepted);
                binding.drain_deferred_arena_resolutions();
                assert_eq!(fired.get(), 0, "DoubleTap must not fire after losing");
                assert_eq!(cancelled.get(), 1, "DoubleTap must cancel after losing");
            }
            Outcome::CancelWhilePending => {
                assert_eq!(
                    dt.cancel(),
                    CancelOutcome::Cancelled,
                    "cancel() must clear pending DoubleTap completion"
                );
                assert_eq!(cancelled.get(), 1);
                pref_entry.resolve(GestureDisposition::Rejected);
                binding.drain_deferred_arena_resolutions();
                assert_eq!(
                    fired.get(),
                    0,
                    "cancelled DoubleTap must not fire after preferred later rejects"
                );
            }
        }
    }

    // MultiTap under RequireFailure::Second (win, lose, and cancel while pending).
    for (offset, outcome) in [
        (0_u64, Outcome::Win),
        (2, Outcome::Lose),
        (4, Outcome::CancelWhilePending),
    ] {
        let arena = GestureArena::new();
        let (preferred, fallback) = arena
            .compose(GestureComposition::RequireFailure)
            .expect("compose")
            .into_branches();
        let log = Log::default();
        let pref = probe("pref", &log);
        let fired = Rc::new(Cell::new(0_usize));
        let cancelled = Rc::new(Cell::new(0_usize));
        let mt = MultiTapGestureRecognizer::builder(fallback, MultiTapCount::TWO)
            .on_multi_tap({
                let fired = Rc::clone(&fired);
                move |_| fired.set(fired.get() + 1)
            })
            .on_multi_tap_cancel({
                let cancelled = Rc::clone(&cancelled);
                move |_| cancelled.set(cancelled.get() + 1)
            })
            .build();

        let p1 = id(130 + offset);
        let p2 = id(131 + offset);
        let d1 = down(p1, at(10.0, 10.0), PointerKind::Touch);
        let d2 = down(p2, at(50.0, 10.0), PointerKind::Touch);
        let u1 = make_up_event_for_id_with_button(
            p1,
            at(10.0, 10.0),
            PointerKind::Touch,
            PointerButton::PRIMARY,
        )
        .expect("u1");
        let u2 = make_up_event_for_id_with_button(
            p2,
            at(50.0, 10.0),
            PointerKind::Touch,
            PointerButton::PRIMARY,
        )
        .expect("u2");

        let pref_entry = preferred.add(p2, &pref);
        mt.add_pointer(PointerDispatch::at_root(&d1));
        arena.close(p1);
        mt.add_pointer(PointerDispatch::at_root(&d2));
        arena.close(p2);

        mt.handle_event(PointerDispatch::at_root(&u1));
        mt.handle_event(PointerDispatch::at_root(&u2));
        assert_eq!(
            fired.get(),
            0,
            "MultiTap on RequireFailure::Second must not fire while preferred is undecided"
        );
        match outcome {
            Outcome::Win => {
                pref_entry.resolve(GestureDisposition::Rejected);
                arena.drain_deferred_resolutions();
                assert_eq!(fired.get(), 1);
                assert_eq!(cancelled.get(), 0);
            }
            Outcome::Lose => {
                pref_entry.resolve(GestureDisposition::Accepted);
                arena.drain_deferred_resolutions();
                assert_eq!(fired.get(), 0, "MultiTap must not fire after losing");
                assert_eq!(cancelled.get(), 1, "MultiTap must cancel after losing");
            }
            Outcome::CancelWhilePending => {
                assert_eq!(
                    mt.cancel(),
                    CancelOutcome::Cancelled,
                    "cancel() must clear pending MultiTap completion"
                );
                assert_eq!(cancelled.get(), 1);
                pref_entry.resolve(GestureDisposition::Rejected);
                arena.drain_deferred_resolutions();
                assert_eq!(
                    fired.get(),
                    0,
                    "cancelled MultiTap must not fire after preferred later rejects"
                );
            }
        }
    }
}

#[test]
fn scale_reject_discards_buffered_moves_and_ignores_untracked_cancel() {
    use flui_interaction::gesture::GestureRecognizer;

    // (a) An untracked pointer cancel inside an open pointer frame must NOT wipe
    //     a tracked contact's buffered move.
    {
        let binding = GestureBinding::new();
        let arena = binding.arena().clone();
        let started = Rc::new(Cell::new(0_usize));
        let updated = Rc::new(Cell::new(0_usize));
        let scale = ScaleGestureRecognizer::builder(arena.clone())
            .start_mode(ScaleStartMode::PanOrScale)
            .on_start({
                let started = Rc::clone(&started);
                move |_| started.set(started.get() + 1)
            })
            .on_update({
                let updated = Rc::clone(&updated);
                move |_| updated.set(updated.get() + 1)
            })
            .build();

        let p1 = id(141);
        let p_other = id(142);
        scale.add_pointer(PointerDispatch::at_root(&down(
            p1,
            at(0.0, 0.0),
            PointerKind::Touch,
        )));
        arena.close(p1);
        arena.drain_deferred_resolutions();
        assert_eq!(
            started.get(),
            1,
            "precondition: lone PanOrScale accepted and started"
        );
        let updates_before = updated.get();

        let move_p1 = make_move_event_for_id(p1, at(40.0, 0.0), PointerKind::Touch).expect("move");
        let cancel_other =
            flui_interaction::events::make_cancel_event_for_id(p_other, PointerKind::Touch);
        binding.pointer_frame(|| {
            scale.handle_event(PointerDispatch::at_root(&move_p1));
            assert_eq!(
                updated.get(),
                updates_before,
                "move must stay buffered while frame is open"
            );
            scale.handle_event(PointerDispatch::at_root(&cancel_other));
        });
        assert_eq!(
            updated.get(),
            updates_before + 1,
            "an untracked pointer cancel must not discard p1's buffered frame move"
        );
    }

    // (b) Rejecting scale while its contact has a buffered move inside an open
    //     pointer frame must discard that move without settling or emitting on_start/on_update.
    {
        let binding = GestureBinding::new();
        let arena = binding.arena().clone();
        let started = Rc::new(Cell::new(0_usize));
        let updated = Rc::new(Cell::new(0_usize));
        let scale = ScaleGestureRecognizer::builder(arena.clone())
            .start_mode(ScaleStartMode::PanOrScale)
            .on_start({
                let started = Rc::clone(&started);
                move |_| started.set(started.get() + 1)
            })
            .on_update({
                let updated = Rc::clone(&updated);
                move |_| updated.set(updated.get() + 1)
            })
            .build();

        let p = id(147);
        let log = Log::default();
        let rival = probe("rival", &log);
        let rival_entry = arena.add(p, &rival);
        scale.add_pointer(PointerDispatch::at_root(&down(
            p,
            at(0.0, 0.0),
            PointerKind::Touch,
        )));
        arena.close(p);

        let move_p = make_move_event_for_id(p, at(40.0, 0.0), PointerKind::Touch).expect("move");
        binding.pointer_frame(|| {
            scale.handle_event(PointerDispatch::at_root(&move_p));
            // Rival wins while the frame is still open and move_p is buffered in frame_moves.
            rival_entry.resolve(GestureDisposition::Accepted);
        });
        assert_eq!(started.get(), 0, "reject_gesture must not start scale");
        assert_eq!(updated.get(), 0, "reject_gesture must not emit update");
    }
}

#[test]
fn long_press_claiming_move_and_pending_up_win_and_concurrent_cancel_isolation() {
    use flui_interaction::gesture::{GestureRecognizer, LongPressGestureRecognizer};

    // Move during Claiming reports start at timeout origin and follows with move_update;
    // winning pending_up after Up delivers start, up, and end even after gesture #2 cancels.
    let clock = ManualClock::new();
    let binding = GestureBinding::with_clock(Rc::new(clock.clone()));
    let arena = binding.arena().clone();
    let (preferred, fallback) = arena
        .compose(GestureComposition::RequireFailure)
        .expect("compose")
        .into_branches();

    let log = Log::default();
    let pref = probe("pref", &log);
    let starts: Rc<RefCell<Vec<Offset<f64>>>> = Rc::new(RefCell::new(Vec::new()));
    let moves: Rc<RefCell<Vec<Offset<f64>>>> = Rc::new(RefCell::new(Vec::new()));
    let ups = Rc::new(Cell::new(0_usize));
    let ends = Rc::new(Cell::new(0_usize));
    let lp = LongPressGestureRecognizer::builder(fallback)
        .on_long_press_start({
            let starts = Rc::clone(&starts);
            move |d| starts.borrow_mut().push(d.local_position)
        })
        .on_long_press_move_update({
            let moves = Rc::clone(&moves);
            move |d| moves.borrow_mut().push(d.local_position)
        })
        .on_long_press_up({
            let ups = Rc::clone(&ups);
            move |_| ups.set(ups.get() + 1)
        })
        .on_long_press_end({
            let ends = Rc::clone(&ends);
            move |_| ends.set(ends.get() + 1)
        })
        .build();

    // Subcase A: Move while Claiming -> accept delivers start at (10,10) then move_update at (50,50).
    let p1 = id(143);
    let pref1 = preferred.add(p1, &pref);
    lp.add_pointer(PointerDispatch::at_root(&down(
        p1,
        at(10.0, 10.0),
        PointerKind::Touch,
    )));
    arena.close(p1);
    clock.advance(Duration::from_millis(600));
    binding.tick_deadlines();
    clock.advance(Duration::from_millis(16));
    let mv = make_move_event_for_id(p1, at(50.0, 50.0), PointerKind::Touch).expect("mv");
    lp.handle_event(PointerDispatch::at_root(&mv));
    assert!(starts.borrow().is_empty(), "still blocked in Claiming");
    pref1.resolve(GestureDisposition::Rejected);
    binding.drain_deferred_arena_resolutions();
    assert_eq!(
        *starts.borrow(),
        vec![at(10.0, 10.0)],
        "on_long_press_start must report the timeout origin, not the later Claiming move"
    );
    assert_eq!(
        *moves.borrow(),
        vec![at(50.0, 50.0)],
        "movement accumulated during Claiming must be delivered after on_long_press_start"
    );
    let u1 = make_up_event_for_id_with_button(
        p1,
        at(50.0, 50.0),
        PointerKind::Touch,
        PointerButton::PRIMARY,
    )
    .expect("u1");
    lp.handle_event(PointerDispatch::at_root(&u1));
    assert_eq!(ups.get(), 1);
    assert_eq!(ends.get(), 1);

    // Subcase B: Up while Claiming puts gesture #1 in pending_ups; gesture #2 failing
    // slop must NOT cancel waiting gesture #1, which still wins when pref2 rejects.
    starts.borrow_mut().clear();
    let p2 = id(144);
    let pref2 = preferred.add(p2, &pref);
    lp.add_pointer(PointerDispatch::at_root(&down(
        p2,
        at(20.0, 20.0),
        PointerKind::Touch,
    )));
    arena.close(p2);
    clock.advance(Duration::from_millis(600));
    binding.tick_deadlines();
    let u2 = make_up_event_for_id_with_button(
        p2,
        at(20.0, 20.0),
        PointerKind::Touch,
        PointerButton::PRIMARY,
    )
    .expect("u2");
    lp.handle_event(PointerDispatch::at_root(&u2));

    // Start gesture #2 on p3 and cancel it by moving beyond slop.
    let p3 = id(145);
    lp.add_pointer(PointerDispatch::at_root(&down(
        p3,
        at(0.0, 0.0),
        PointerKind::Touch,
    )));
    arena.close(p3);
    let slop = make_move_event_for_id(p3, at(200.0, 0.0), PointerKind::Touch).expect("slop");
    lp.handle_event(PointerDispatch::at_root(&slop));

    // Waiting gesture #1 must still deliver start, up, and end when pref2 rejects.
    pref2.resolve(GestureDisposition::Rejected);
    binding.drain_deferred_arena_resolutions();
    assert_eq!(
        *starts.borrow(),
        vec![at(20.0, 20.0)],
        "cancelling active gesture #2 must not cancel unrelated waiting pending_up #1"
    );
    assert_eq!(ups.get(), 2);
    assert_eq!(ends.get(), 2);
}

#[test]
fn dropping_pending_recognizers_withdraws_their_arena_entries() {
    use flui_interaction::gesture::{
        DoubleTapGestureRecognizer, GestureRecognizer, LongPressGestureRecognizer, MultiTapCount,
        MultiTapGestureRecognizer,
    };

    // LongPress dropped while pending_ups holds a RequireFailure-blocked contest.
    {
        let clock = ManualClock::new();
        let binding = GestureBinding::with_clock(Rc::new(clock.clone()));
        let arena = binding.arena().clone();
        let (preferred, fallback) = arena
            .compose(GestureComposition::RequireFailure)
            .expect("compose")
            .into_branches();
        let log = Log::default();
        let pref = probe("pref", &log);
        let lp = LongPressGestureRecognizer::builder(fallback).build();
        let p = id(150);
        let _pref_entry = preferred.add(p, &pref);
        lp.add_pointer(PointerDispatch::at_root(&down(
            p,
            at(10.0, 10.0),
            PointerKind::Touch,
        )));
        arena.close(p);
        clock.advance(Duration::from_millis(600));
        binding.tick_deadlines();
        let u = make_up_event_for_id_with_button(
            p,
            at(10.0, 10.0),
            PointerKind::Touch,
            PointerButton::PRIMARY,
        )
        .expect("u");
        lp.handle_event(PointerDispatch::at_root(&u));

        drop(lp);
        binding.drain_deferred_arena_resolutions();
        assert_eq!(
            *log.borrow(),
            [("pref", Accepted)],
            "dropping LongPress with pending_ups must withdraw its entry so pref wins"
        );
    }

    // DoubleTap dropped while pending_completions holds a RequireFailure-blocked contest.
    {
        let clock = ManualClock::new();
        let binding = GestureBinding::with_clock(Rc::new(clock.clone()));
        let arena = binding.arena().clone();
        let (preferred, fallback) = arena
            .compose(GestureComposition::RequireFailure)
            .expect("compose")
            .into_branches();
        let log = Log::default();
        let pref = probe("pref", &log);
        let dt = DoubleTapGestureRecognizer::builder(fallback).build();
        let p1 = id(151);
        dt.add_pointer(PointerDispatch::at_root(&down(
            p1,
            at(10.0, 10.0),
            PointerKind::Touch,
        )));
        arena.close(p1);
        clock.advance(Duration::from_millis(10));
        dt.handle_event(PointerDispatch::at_root(
            &make_up_event_for_id_with_button(
                p1,
                at(10.0, 10.0),
                PointerKind::Touch,
                PointerButton::PRIMARY,
            )
            .expect("u1"),
        ));
        arena.sweep(p1);

        clock.advance(Duration::from_millis(50));
        let p2 = id(152);
        let _pref_entry = preferred.add(p2, &pref);
        dt.add_pointer(PointerDispatch::at_root(&down(
            p2,
            at(10.0, 10.0),
            PointerKind::Touch,
        )));
        arena.close(p2);
        clock.advance(Duration::from_millis(10));
        dt.handle_event(PointerDispatch::at_root(
            &make_up_event_for_id_with_button(
                p2,
                at(10.0, 10.0),
                PointerKind::Touch,
                PointerButton::PRIMARY,
            )
            .expect("u2"),
        ));

        drop(dt);
        binding.drain_deferred_arena_resolutions();
        assert_eq!(
            *log.borrow(),
            [("pref", Accepted)],
            "dropping DoubleTap with pending_completions must withdraw its entry so pref wins"
        );
    }

    // MultiTap dropped while pending_completions holds a RequireFailure-blocked contest.
    {
        let arena = GestureArena::new();
        let (preferred, fallback) = arena
            .compose(GestureComposition::RequireFailure)
            .expect("compose")
            .into_branches();
        let log = Log::default();
        let pref = probe("pref", &log);
        let mt = MultiTapGestureRecognizer::builder(fallback, MultiTapCount::TWO).build();
        let p1 = id(153);
        let p2 = id(154);
        let _pref_entry = preferred.add(p2, &pref);
        mt.add_pointer(PointerDispatch::at_root(&down(
            p1,
            at(10.0, 10.0),
            PointerKind::Touch,
        )));
        arena.close(p1);
        mt.add_pointer(PointerDispatch::at_root(&down(
            p2,
            at(50.0, 10.0),
            PointerKind::Touch,
        )));
        arena.close(p2);
        mt.handle_event(PointerDispatch::at_root(
            &make_up_event_for_id_with_button(
                p1,
                at(10.0, 10.0),
                PointerKind::Touch,
                PointerButton::PRIMARY,
            )
            .expect("u1"),
        ));
        mt.handle_event(PointerDispatch::at_root(
            &make_up_event_for_id_with_button(
                p2,
                at(50.0, 10.0),
                PointerKind::Touch,
                PointerButton::PRIMARY,
            )
            .expect("u2"),
        ));

        drop(mt);
        arena.drain_deferred_resolutions();
        assert_eq!(
            *log.borrow(),
            [("pref", Accepted)],
            "dropping MultiTap with pending_completions must withdraw its entries so pref wins"
        );
    }
}
