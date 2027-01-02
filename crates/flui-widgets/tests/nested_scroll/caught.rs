//! A remainder that reaches an ancestor running motion of its own, and the
//! settle the sequence owes every ancestor it moved (ADR-0209 §6a).

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use flui_foundation::geometry::{Offset, Vec2};
use flui_interaction::gesture::{GestureSettingsSource, RemainderHandoff};
use flui_protocol::input::PointerDevice;
use flui_view::{BoxedView, ViewExt};
use flui_widgets::{
    Column, NestedScroll, PageSnap, ScrollCause, ScrollController, ScrollEndReason, ScrollView,
    SingleChildScrollView, SizedBox, ViewportFraction,
};

use flui_testing::scenario::{HeldPointer, Tester};

use super::{
    DEVICES, Device, Probe, SAMPLE, ScrollEvent, at, framed, line, list, remainder_preset, seq,
    show,
};

/// A 200-pixel list at the top of a bouncing outer list, `middle` between
/// them and `top` above the outer list, under the remainder rule `handoff`.
fn list_at_the_top_of_a_springing_list(
    outer: &ScrollController,
    inner: &ScrollController,
    middle: &Rc<Probe>,
    top: &Rc<Probe>,
    handoff: RemainderHandoff,
) -> BoxedView {
    let content = Column::new(vec![
        SizedBox::new(300.0, 200.0)
            .child(NestedScroll::new(middle.connection(), list(inner)))
            .boxed(),
        SizedBox::new(300.0, 4800.0).boxed(),
    ]);
    let tree = crate::scroll::FlingProfile {
        provider: GestureSettingsSource::new(remainder_preset(handoff)).provider(),
        child: NestedScroll::new(
            top.connection(),
            SingleChildScrollView::new()
                .controller(outer.clone())
                .physics(std::rc::Rc::new(flui_widgets::BouncingScrollPhysics::new()))
                .child(content),
        )
        .boxed(),
    };
    tree.boxed()
}

/// The springing layout's controllers and probes, mounted.
struct Springing {
    t: Tester,
    outer: ScrollController,
    inner: ScrollController,
    middle: Rc<Probe>,
}

impl Springing {
    fn new(handoff: RemainderHandoff, inner_at: f64) -> Self {
        let (outer, inner, middle, top) = (
            ScrollController::new(),
            ScrollController::new(),
            Probe::new(),
            Probe::new(),
        );
        let mut t = show(
            300.0,
            300.0,
            list_at_the_top_of_a_springing_list(&outer, &inner, &middle, &top, handoff),
        );
        inner.jump_to(inner_at).expect("no build is running");
        t.pump();
        Self {
            t,
            outer,
            inner,
            middle,
        }
    }

    /// Drag the outer list down past its top by its own content and let it
    /// go at rest: its spring runs.
    fn pull_past_the_top(&mut self, device: Device) -> f64 {
        self.t
            .perform(&seq::slow(device, at(150.0, 205.0), at(150.0, 299.0)));
        let pulled = self.outer.pixels();
        assert!(
            pulled < -10.0,
            "{device:?}: the outer list is past its top, at {pulled}"
        );
        self.middle.take();
        pulled
    }
}

const HANDOFFS: [RemainderHandoff; 2] = [
    RemainderHandoff::NextSequence,
    RemainderHandoff::AtEdgeWithinSequence,
];

/// How many remainders `probe` was offered.
fn posts(probe: &Probe) -> usize {
    probe
        .scroll_events()
        .iter()
        .filter(|scroll_event| matches!(scroll_event, ScrollEvent::Post(_)))
        .count()
}

/// A remainder that moves an ancestor whose spring runs stops the spring:
/// from then on the ancestor moves by the remainder alone, once, and holds
/// still while the finger does.
#[test]
pub(crate) fn a_remainder_catches_a_springing_ancestor_and_moves_it_once() {
    for handoff in HANDOFFS {
        for device in DEVICES {
            let mut scene = Springing::new(handoff, 800.0);
            scene.pull_past_the_top(device);
            let mut track = Vec::new();
            let (outer, middle) = (scene.outer.clone(), Rc::clone(&scene.middle));
            seq::slow_watched(
                &mut scene.t,
                device,
                at(150.0, 200.0),
                at(150.0, 100.0),
                |_, _| {
                    track.push((posts(&middle), outer.pixels()));
                },
            );
            let caught = track
                .iter()
                .position(|(posts, _)| *posts > 0)
                .unwrap_or_else(|| panic!("{device:?}/{handoff:?}: a remainder reached it"));
            let lift = track.len() - 1;
            assert!(
                lift - caught >= 3,
                "{device:?}/{handoff:?}: moves follow the first remainder: {track:?}"
            );
            for index in caught + 1..=lift {
                let moved = track[index].1 - track[index - 1].1;
                let finger = if index == lift { 0.0 } else { 10.0 };
                assert!(
                    (moved - finger).abs() < 1e-9,
                    "{device:?}/{handoff:?}: step {index} moves the caught list by the \
                     finger's step alone, {moved} for {finger}: {track:?}"
                );
            }
            scene.t.finish();
        }
    }
}

/// A remainder an ancestor past its top cannot take, pointing farther out,
/// leaves its spring running: it comes back to its top while the finger
/// pulls the other way.
#[test]
pub(crate) fn an_outward_remainder_leaves_the_spring_running() {
    for handoff in HANDOFFS {
        for device in DEVICES {
            let mut scene = Springing::new(handoff, 0.0);
            let pulled = scene.pull_past_the_top(device);
            let mut track = Vec::new();
            let outer = scene.outer.clone();
            seq::drag_watched(
                &mut scene.t,
                device,
                &line(at(150.0, 120.0), at(150.0, 280.0), 16),
                SAMPLE,
                Duration::from_millis(300),
                |_, _| track.push(outer.pixels()),
            );
            assert!(
                posts(&scene.middle) > 0,
                "{device:?}/{handoff:?}: the inner list left its pull to the chain"
            );
            assert!(
                track.iter().all(|pixels| *pixels >= pulled),
                "{device:?}/{handoff:?}: nothing pulls it farther out: {track:?}"
            );
            assert_eq!(
                *track.last().expect("a track"),
                0.0,
                "{device:?}/{handoff:?}: its spring brings it back while the finger moves: \
                 {track:?}"
            );
            scene.t.finish();
        }
    }
}

/// A press on the inner list holds a springing ancestor still until the
/// inner list's drag takes the contact; then the ancestor settles from
/// where it was held (ADR-0208 rule 4).
#[test]
pub(crate) fn a_new_contact_holds_a_springing_ancestor_until_the_inner_drag_takes_it() {
    for device in DEVICES {
        let mut scene = Springing::new(RemainderHandoff::NextSequence, 400.0);
        scene.pull_past_the_top(device);
        let mut track = Vec::new();
        let (outer, middle) = (scene.outer.clone(), Rc::clone(&scene.middle));
        seq::drag_watched(
            &mut scene.t,
            device,
            &line(at(150.0, 200.0), at(150.0, 140.0), 20),
            SAMPLE,
            Duration::from_millis(300),
            |_, _| {
                let dragging = middle
                    .steps()
                    .iter()
                    .any(|step| step.cause == ScrollCause::UserInput);
                track.push((dragging, outer.pixels()));
            },
        );
        let taken = track
            .iter()
            .position(|(dragging, _)| *dragging)
            .unwrap_or_else(|| panic!("{device:?}: the inner list's drag starts"));
        assert!(
            taken > 1,
            "{device:?}: the drag waits for its slop: {track:?}"
        );
        // The step before the first scroll is the one that takes the contact: its frame already
        // moves the ancestor on.
        assert!(
            track[..taken - 1]
                .iter()
                .all(|(_, pixels)| *pixels == track[0].1),
            "{device:?}: the ancestor holds still from the press to the drag: {track:?}"
        );
        scene.t.settle();
        assert_eq!(
            scene.outer.pixels(),
            0.0,
            "{device:?}: then settles on its top"
        );
        assert!(
            scene.inner.pixels() > 400.0,
            "{device:?}: the drag moved the list"
        );
        scene.t.finish();
    }
}

/// A vertical pager of three-hundred-pixel pages whose first page is a
/// list, `top` above the pager.
fn list_on_the_first_page_of_a_pager(
    pager: &ScrollController,
    inner: &ScrollController,
    top: &Rc<Probe>,
) -> BoxedView {
    let pages = Column::new(vec![
        SizedBox::new(300.0, 300.0).child(list(inner)).boxed(),
        SizedBox::new(300.0, 900.0).boxed(),
    ]);
    pager_over(pager, top, pages.boxed())
}

fn pager_over(pager: &ScrollController, top: &Rc<Probe>, pages: BoxedView) -> BoxedView {
    NestedScroll::new(
        top.connection(),
        SingleChildScrollView::new()
            .controller(pager.clone())
            .snap_policy(Rc::new(PageSnap::new(ViewportFraction::FULL)))
            .child(pages),
    )
    .boxed()
}

fn on_a_page(pixels: f64) -> bool {
    let page = (pixels / 300.0).round() * 300.0;
    (pixels - page).abs() < 0.5
}

/// The release of a `Scrollable` whose remainder moved its ancestor settles
/// the ancestor under the same sequence, with the release velocity on the
/// axis it holds: a pager lands on a page, the next one for a fling, and a
/// bouncing list caught past its top comes back to it.
#[test]
pub(crate) fn a_caught_ancestor_settles_at_release_with_the_latched_velocity() {
    for device in DEVICES {
        for flung in [false, true] {
            let (pager, inner, top) = (
                ScrollController::new(),
                ScrollController::new(),
                Probe::new(),
            );
            let mut t = show(
                300.0,
                300.0,
                list_on_the_first_page_of_a_pager(&pager, &inner, &top),
            );
            inner.jump_to(700.0).expect("no build is running");
            t.pump();
            top.take();
            let (points, sample, hold) = if flung {
                (
                    line(at(150.0, 250.0), at(150.0, 180.0), 6),
                    Duration::from_millis(8),
                    Duration::ZERO,
                )
            } else {
                (
                    line(at(150.0, 250.0), at(150.0, 150.0), 10),
                    SAMPLE,
                    Duration::from_millis(300),
                )
            };
            let dragged = Cell::new(0.0);
            seq::drag_watched(&mut t, device, &points, sample, hold, |_, _| {
                dragged.set(pager.pixels());
            });
            assert!(
                dragged.get() > 0.0 && !on_a_page(dragged.get()),
                "{device:?}/flung={flung}: the remainder moved the pager off its page, to {}",
                dragged.get()
            );
            t.settle();
            assert_eq!(
                pager.pixels(),
                if flung { 300.0 } else { 0.0 },
                "{device:?}/flung={flung}: the release lands it on a page"
            );
            assert_eq!(inner.pixels(), 700.0, "{device:?}: the list runs nothing");
            let contact = top.started()[0];
            assert_eq!(
                top.ended()
                    .iter()
                    .filter(|(id, _)| *id == contact)
                    .copied()
                    .collect::<Vec<_>>(),
                vec![(contact, ScrollEndReason::Released)],
                "{device:?}/flung={flung}: the settle runs under the contact's sequence, \
                 which ends once: {:?}",
                top.scroll_events()
            );
            t.finish();
        }

        // A pull that latches the pager and then reverses: the list could
        // fling the way the finger left, but the pager holds the axis, so
        // the release settles the pager alone. A participant between the
        // two hears no step of a run of the list's.
        let (pager, inner, middle) = (
            ScrollController::new(),
            ScrollController::new(),
            Probe::new(),
        );
        let pages = Column::new(vec![
            SizedBox::new(300.0, 300.0)
                .child(NestedScroll::new(middle.connection(), list(&inner)))
                .boxed(),
            SizedBox::new(300.0, 900.0).boxed(),
        ]);
        let mut t = show(
            300.0,
            300.0,
            pager_over(&pager, &Probe::new(), pages.boxed()),
        );
        inner.jump_to(700.0).expect("no build is running");
        t.pump();
        let mut points = line(at(150.0, 250.0), at(150.0, 150.0), 10);
        points.extend(
            line(at(150.0, 150.0), at(150.0, 230.0), 4)
                .into_iter()
                .skip(1),
        );
        t.perform(&seq::drag(
            device,
            &points,
            Duration::from_millis(8),
            Duration::ZERO,
        ));
        t.settle();
        assert_eq!(
            pager.pixels(),
            0.0,
            "{device:?}: the pager settles back on its page"
        );
        assert_eq!(inner.pixels(), 700.0, "{device:?}: the list never moves");
        assert!(
            !middle
                .steps()
                .iter()
                .any(|step| step.cause == ScrollCause::SideEffect),
            "{device:?}: the list runs no fling of its own: {:?}",
            middle.scroll_events()
        );

        for handoff in HANDOFFS {
            let mut scene = Springing::new(handoff, 800.0);
            scene.pull_past_the_top(device);
            let held = Cell::new(0.0);
            let outer = scene.outer.clone();
            seq::drag_watched(
                &mut scene.t,
                device,
                &line(at(150.0, 200.0), at(150.0, 176.0), 8),
                SAMPLE,
                Duration::from_millis(300),
                |_, _| held.set(outer.pixels()),
            );
            assert!(
                held.get() < 0.0 && posts(&scene.middle) > 0,
                "{device:?}/{handoff:?}: caught past its top, at {}",
                held.get()
            );
            scene.t.settle();
            assert_eq!(
                scene.outer.pixels(),
                0.0,
                "{device:?}/{handoff:?}: the release settles it on its top"
            );
            scene.t.finish();
        }
        t.finish();
    }
}

/// A sequence that moved an ancestor and ends without a release (cancelled,
/// or its list unmounted mid-drag) settles the ancestor from rest before it
/// ends, and every participant hears the end once.
#[test]
pub(crate) fn a_caught_ancestor_settles_when_the_sequence_ends_without_release() {
    for unmount in [false, true] {
        let (pager, inner, top) = (
            ScrollController::new(),
            ScrollController::new(),
            Probe::new(),
        );
        let mut t = show(
            300.0,
            300.0,
            list_on_the_first_page_of_a_pager(&pager, &inner, &top),
        );
        inner.jump_to(700.0).expect("no build is running");
        t.pump();
        top.take();
        let finger = HeldPointer::touch();
        let path = line(at(150.0, 250.0), at(150.0, 150.0), 10);
        finger.press(&mut t, seq::point(path[0]));
        for next in &path[1..] {
            finger.move_to(&mut t, seq::point(*next));
        }
        let dragged = Cell::new(pager.pixels());
        if unmount {
            t.replace_root(framed(
                300.0,
                300.0,
                pager_over(&pager, &top, SizedBox::new(300.0, 1200.0).boxed()),
            ));
            finger.release(&mut t);
        } else {
            finger.cancel(&mut t);
        }
        assert!(
            dragged.get() > 0.0 && !on_a_page(dragged.get()),
            "unmount={unmount}: the remainder moved the pager off its page, to {}",
            dragged.get()
        );
        t.settle();
        assert_eq!(pager.pixels(), 0.0, "unmount={unmount}: it rests on a page");
        let contact = top.started()[0];
        assert_eq!(
            top.ended().iter().filter(|(id, _)| *id == contact).count(),
            1,
            "unmount={unmount}: the sequence ends once: {:?}",
            top.scroll_events()
        );
        t.finish();
    }
}

/// A finger on the caught ancestor itself takes it over: the inner list's
/// release leaves it to that finger, and that finger's release settles it.
/// Touch only: one mouse has one contact.
#[test]
pub(crate) fn a_caught_ancestor_touched_directly_follows_its_own_contact() {
    let mut scene = Springing::new(RemainderHandoff::NextSequence, 800.0);
    scene.pull_past_the_top(Device::Touch);
    let (first, second) = (
        HeldPointer::named("first finger", PointerDevice::Touch),
        HeldPointer::named("second finger", PointerDevice::Touch),
    );
    let mut track = Vec::new();
    let outer = scene.outer.clone();
    let t = &mut scene.t;
    let mut follow = |t: &mut Tester, finger: &HeldPointer, path: &[Offset<f64>]| {
        for next in path.iter().skip(1) {
            finger.move_to(t, seq::point(*next));
            track.push(outer.pixels());
        }
    };
    first.press(t, seq::point(at(150.0, 200.0)));
    follow(t, &first, &line(at(150.0, 200.0), at(150.0, 150.0), 5));
    second.press(t, seq::point(at(150.0, 290.0)));
    follow(t, &second, &line(at(150.0, 290.0), at(150.0, 230.0), 6));
    // The inner list lifts first.
    let held = outer.pixels();
    first.release(t);
    let lifted = outer.pixels();
    follow(t, &second, &line(at(150.0, 230.0), at(150.0, 200.0), 3));
    t.pump_for(Duration::from_millis(300));
    second.release(t);
    track.push(outer.pixels());
    assert!(
        posts(&scene.middle) > 0,
        "the inner list's remainder reached the outer one"
    );
    assert_eq!(
        lifted, held,
        "the inner list's release starts nothing on the outer one, which its own finger \
         holds: {track:?}"
    );
    assert!(track[11] > lifted, "which it goes on following: {track:?}");
    let lifted_outer = *track.last().expect("a track");
    scene.t.settle();
    assert!(
        lifted_outer >= 0.0 && scene.outer.pixels() == lifted_outer,
        "its own finger brought it into its range, where its release leaves it: {track:?}"
    );
    scene.t.finish();
}

/// An ancestor a remainder moved and that a rebuild retires mid-drag hands
/// what the sequence owes it to its successor: the drag goes on moving the
/// successor, and the release settles it (ADR-0209 §8).
#[test]
pub(crate) fn a_caught_ancestor_retired_mid_drag_is_settled_by_its_successor() {
    for device in DEVICES {
        let (pager, inner) = (ScrollController::new(), ScrollController::new());
        let mut t = show(
            300.0,
            300.0,
            list_on_the_first_page_of_a_pager(&pager, &inner, &Probe::new()),
        );
        inner.jump_to(700.0).expect("no build is running");
        t.pump();
        let (rebuilt_at, before, after) = (5, Cell::new(0.0), Cell::new(0.0));
        seq::slow_watched(
            &mut t,
            device,
            at(150.0, 280.0),
            at(150.0, 120.0),
            |t, index| {
                if index == rebuilt_at {
                    before.set(pager.pixels());
                    // A new connection above the pager gives it a new chain
                    // node: its owner retires into a successor on the same
                    // position.
                    t.replace_root(framed(
                        300.0,
                        300.0,
                        list_on_the_first_page_of_a_pager(&pager, &inner, &Probe::new()),
                    ));
                }
                after.set(pager.pixels());
            },
        );
        assert!(
            before.get() > 0.0 && after.get() > before.get(),
            "{device:?}: the drag goes on moving the pager after the rebuild, {} then {}",
            before.get(),
            after.get()
        );
        t.settle();
        assert!(
            on_a_page(pager.pixels()),
            "{device:?}: the release settles the successor on a page, at {}",
            pager.pixels()
        );
        t.finish();
    }
}

/// A participant above a caught ancestor that panics does not cost the
/// ancestor its settle: the release still lands the pager on a page, and the
/// first failure is the one resumed (ADR-0127).
pub(crate) fn a_panic_above_a_caught_ancestor_keeps_its_settle(device: Device) {
    let (pager, inner, top) = (
        ScrollController::new(),
        ScrollController::new(),
        Probe::new(),
    );
    let mut t = show(
        300.0,
        300.0,
        list_on_the_first_page_of_a_pager(&pager, &inner, &top),
    );
    inner.jump_to(700.0).expect("no build is running");
    t.pump();
    let (steps, moved) = (Cell::new(0), pager.clone());
    top.set_pre(move |step| {
        if step.cause == ScrollCause::UserInput && moved.pixels() > 0.0 {
            steps.set(steps.get() + 1);
            assert!(steps.get() != 2, "first participant failure");
        }
        Vec2::ZERO
    });
    let failures = seq::slow_contained(&mut t, device, at(150.0, 250.0), at(150.0, 150.0));
    t.settle();
    assert_eq!(
        failures,
        vec!["first participant failure".to_owned()],
        "{device:?}: the first failure resumes, once"
    );
    assert!(
        pager.pixels() == 0.0 || pager.pixels() == 300.0,
        "{device:?}: the caught pager still settles on a page, at {}",
        pager.pixels()
    );

    t.finish_unchecked("the contained panic poisoned the tester");

    // The pager's own listener fails while the pager publishes the one
    // remainder of the contact: the sequence still owes the pager its
    // settle. A touch whose moves stay under its slop until the last but one
    // has a single step; a mouse's slop is too small for that.
    if device != Device::Touch {
        return;
    }
    let (pager, inner, top) = (
        ScrollController::new(),
        ScrollController::new(),
        Probe::new(),
    );
    let mut t = show(
        300.0,
        300.0,
        list_on_the_first_page_of_a_pager(&pager, &inner, &top),
    );
    inner.jump_to(700.0).expect("no build is running");
    t.pump();
    let (armed, moved) = (Rc::new(Cell::new(true)), pager.clone());
    let trigger = Rc::clone(&armed);
    let _listening = pager.listenable().listen(Rc::new(move || {
        let fails = moved.pixels() > 0.0 && trigger.replace(false);
        assert!(!fails, "first participant failure");
    }));
    let failures = seq::drag_contained(
        &mut t,
        device,
        &[
            at(150.0, 250.0),
            at(150.0, 245.0),
            at(150.0, 240.0),
            at(150.0, 235.0),
            at(150.0, 226.0),
            at(150.0, 220.0),
        ],
        SAMPLE,
        Duration::from_millis(300),
    );
    assert_eq!(
        failures,
        vec!["first participant failure".to_owned()],
        "{device:?}: the listener's failure resumes, pager at {}, list at {}",
        pager.pixels(),
        inner.pixels()
    );
    let moved = pager.pixels();
    assert!(
        moved > 0.0 && !on_a_page(moved),
        "{device:?}: the one remainder moved the pager off its page, to {moved}"
    );
    t.settle();
    assert_eq!(
        pager.pixels(),
        0.0,
        "{device:?}: and the release settles it on its page"
    );
    t.finish_unchecked("the contained panic poisoned the tester");
}
