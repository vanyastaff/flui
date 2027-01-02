//! `InteractiveViewer` as a leaf of the nested scroll channel (ADR-0209)
//! and its paths besides the gesture: wheel and keys, assistive actions, the
//! double tap, degenerate geometry and a rebuild from its own callback.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use flui_foundation::TextDirection;
use flui_foundation::geometry::{EdgeInsets, Matrix4, Offset, Point};
use flui_painting::styling::Color;
use flui_platform::input::keyboard::{Code, Key, KeyEvent, KeyPress, KeyState, NamedKey};
use flui_platform::input::pointer::{
    PanZoomEvent, PanZoomPhase, PanZoomTransform, PointerEvent, PointerId, PointerKind,
    PointerPosition, PointerSource, SmartZoomEvent,
};
use flui_platform::{EventTime, input::keyboard::Modifiers};
use flui_protocol::audit::AuditRule;
use flui_protocol::geometry::LogicalPoint;
use flui_protocol::input::{ActionSequence, PointerDevice};
use flui_testing::a11y::{Action, ActionData, ActionRequest, TreeId};
use flui_testing::fixture::SharedSignal;
use flui_testing::scenario::gesture::{Gesture, Keys, Pointer, Wheel};
use flui_testing::scenario::{HeldPointer, TestWindow, Tester, WindowSpec, find};
use flui_view::prelude::*;
use flui_view::{BoxedView, View, ViewExt};
use flui_widgets::{
    ColoredBox, Directionality, Focus, InteractiveViewer, NestedScroll, PageController, PageView,
    Row, ScrollCause, ScrollController, ScrollEndReason, ScrollView, Semantics,
    SingleChildScrollView, SizedBox, Text, Transform, TransformationController, WheelScaleGate,
};

use crate::common::{in_window, loosely, viewer_alternatives};
use crate::nested_scroll::{ALL_DEVICES, Device, Probe, ScrollEvent, at, line, seq, show};

const PAGE: f64 = 300.0;

/// Why a rule of the screen is broken on purpose.
const BARE: &str = "the subject stands alone, without what an application puts around it";

/// Names `viewer` for assistive technology: the viewer's zoom range sits above
/// its focus, so a `Semantics::label` around it names the slider node.
fn scene(viewer: impl IntoView) -> Semantics {
    Semantics::new().label("Scene").child(viewer)
}

fn photo(controller: &TransformationController) -> InteractiveViewer {
    InteractiveViewer::new(
        viewer_alternatives(),
        ColoredBox::new(Color::rgb(20, 40, 60)),
    )
    .controller(controller.clone())
    .double_tap_zoom(false)
    .max_scale(4.0)
}

/// A three-page horizontal pager whose first page is `viewer`, in
/// `direction`.
fn photo_pager(
    pager: &PageController,
    viewer: InteractiveViewer,
    direction: TextDirection,
) -> Directionality {
    let pages: Vec<BoxedView> = vec![
        scene(viewer).boxed(),
        SizedBox::new(PAGE, PAGE).boxed(),
        SizedBox::new(PAGE, PAGE).boxed(),
    ];
    Directionality::new(
        direction,
        PageView::new(crate::common::pager_alternatives(), pages).controller(pager.clone()),
    )
}

fn page_of(pager: &PageController) -> f64 {
    pager.page().expect("a t-out pager has a page")
}

/// The scene zoomed twice about the viewport's centre.
fn zoomed() -> Matrix4 {
    Matrix4::translation(-PAGE / 2.0, -PAGE / 2.0, 0.0) * Matrix4::scaling(2.0, 2.0, 1.0)
}

fn translation_x(controller: &TransformationController) -> f64 {
    controller.value().translation_component().0
}

fn scale_of(controller: &TransformationController) -> f64 {
    let m = controller.value().to_col_major_array();
    m[0].hypot(m[1])
}

/// A zoom scales the plane, not depth: the transform's z row and column stay
/// the identity's, so the compositor can draw it. The engine admits only
/// two-dimensional affine transforms (ADR-0102); a depth scale failed every
/// frame after the first zoom.
fn assert_planar(controller: &TransformationController, case: &str) {
    let m = controller.value().to_col_major_array();
    assert!(
        [m[2], m[6], m[8], m[9], m[11], m[14]] == [0.0; 6] && m[10] == 1.0,
        "{case}: the transform scales or moves depth: {:?}",
        controller.value()
    );
}

fn assert_finite(controller: &TransformationController, case: &str) {
    assert!(
        controller
            .value()
            .to_col_major_array()
            .iter()
            .all(|value| value.is_finite()),
        "{case}: the published transform is finite: {:?}",
        controller.value()
    );
}

/// The latch lives in the leaf's plane (ADR-0209 §3): a photo turned 30° on
/// its page, zoomed to its own horizontal edge, takes the vertical share of a
/// pan along its own axes and leaves its horizontal share free, so the pager
/// follows the finger as it does for an upright photo. Latched in the
/// screen's axes, the photo's motion would show on both and keep the whole
/// contact.
#[test]
pub(crate) fn a_turned_photo_at_its_edge_frees_the_axis_it_cannot_pan() {
    let angle = std::f64::consts::FRAC_PI_6;
    let (sin, cos) = angle.sin_cos();
    let (pager, transform) = (PageController::new(), TransformationController::new());
    // At the photo's far horizontal edge, mid-way vertically.
    transform
        .set_value(Matrix4::translation(-PAGE, -PAGE / 2.0, 0.0) * Matrix4::scaling(2.0, 2.0, 1.0));
    let pages: Vec<BoxedView> = vec![
        Transform::rotation(angle)
            .child(scene(photo(&transform)))
            .boxed(),
        SizedBox::new(PAGE, PAGE).boxed(),
        SizedBox::new(PAGE, PAGE).boxed(),
    ];
    let mut t = show(
        PAGE,
        PAGE,
        PageView::new(crate::common::pager_alternatives(), pages).controller(pager.clone()),
    );

    // The finger moves 100 along the photo's horizontal axis, past its edge,
    // and 60 along its vertical, which it can pan.
    let (across, down) = (-100.0, 60.0);
    let from = at(180.0, 150.0);
    let to = at(
        from.dx + across * cos - down * sin,
        from.dy + across * sin + down * cos,
    );
    let before = transform.value();
    let mut moved = 0.0_f64;
    seq::slow_stepped(&mut t, Device::Touch, from, to, || {
        moved = moved.max(page_of(&pager));
    });
    assert_ne!(
        transform.value(),
        before,
        "the photo panned along its vertical axis"
    );
    assert!(
        moved > 0.05,
        "the pager followed the share the photo could not pan, to {moved}"
    );
    t.finish();
}

/// A photo in a pager hands what its pan cannot carry to the pager through
/// the channel: unzoomed at any start angle (30° and 50° off horizontal), at
/// its edge on the next contact (edge at start), with a second finger
/// pinching after the pager took the first one's motion, and back to rest
/// when the contact is cancelled. Under the default remainder rule a photo
/// that moved first keeps the whole contact, even at its edge.
#[test]
pub(crate) fn photo_in_pager_hands_pan_remainder_to_pager() {
    let paged = |pager: &PageController, transform: &TransformationController| {
        show(
            PAGE,
            PAGE,
            photo_pager(pager, photo(transform), TextDirection::Ltr),
        )
    };
    for device in ALL_DEVICES {
        // Unzoomed, at 0°, 30° and 50°: the pager takes the horizontal share
        // and lands on the next page; the photo does not move.
        for (degrees, from, to) in [
            (0.0, at(250.0, 150.0), at(50.0, 150.0)),
            (30.0, at(250.0, 220.0), at(50.0, 104.5)),
            (50.0, at(250.0, 260.0), at(80.0, 57.4)),
        ] {
            let (pager, transform) = (PageController::new(), TransformationController::new());
            let mut t = paged(&pager, &transform);
            t.perform(&seq::slow(device, from, to));
            t.settle();
            assert_eq!(
                page_of(&pager),
                1.0,
                "{device:?} at {degrees}°: an unzoomed photo's pan turns the page"
            );
            assert_eq!(
                transform.value(),
                Matrix4::IDENTITY,
                "{device:?} at {degrees}°: and the photo stays"
            );
            t.finish();
        }

        // Zoomed: the photo pans first and keeps the contact at its edge;
        // the next contact, starting at the edge, turns the page.
        let (pager, transform) = (PageController::new(), TransformationController::new());
        transform.set_value(zoomed());
        let mut t = paged(&pager, &transform);
        t.perform(&seq::slow(device, at(250.0, 150.0), at(50.0, 150.0)));
        t.settle();
        assert_eq!(
            translation_x(&transform),
            -PAGE,
            "{device:?}: a zoomed photo pans to its edge"
        );
        assert_eq!(
            page_of(&pager),
            0.0,
            "{device:?}: and keeps the contact past it"
        );
        t.perform(&seq::slow(device, at(250.0, 150.0), at(50.0, 150.0)));
        t.settle();
        assert_eq!(
            page_of(&pager),
            1.0,
            "{device:?}: a contact that starts at the edge turns the page"
        );
        assert_eq!(
            translation_x(&transform),
            -PAGE,
            "{device:?}: the photo rests"
        );
        t.finish();

        // Cancelled after the pager took the motion: the pager returns.
        let (pager, transform) = (PageController::new(), TransformationController::new());
        let mut t = paged(&pager, &transform);
        let finger = HeldPointer::touch();
        finger.press(&mut t, seq::point(at(250.0, 150.0)));
        let mut moved = 0.0_f64;
        for point in line(at(250.0, 150.0), at(150.0, 150.0), 10)
            .into_iter()
            .skip(1)
        {
            finger.move_to(&mut t, seq::point(point));
            moved = moved.max(page_of(&pager));
        }
        finger.cancel(&mut t);
        t.settle();
        assert!(moved > 0.2, "the pager followed the contact, to {moved}");
        assert_eq!(
            page_of(&pager),
            0.0,
            "a cancelled contact settles the pager from rest, back onto its page"
        );
        t.finish();
    }

    // A second finger after the pager took the first one's motion: the
    // pinch zooms the photo, and the pager still lands on a page.
    let (pager, transform) = (PageController::new(), TransformationController::new());
    let mut t = paged(&pager, &transform);
    let first = HeldPointer::named("first-finger", PointerDevice::Touch);
    let second = HeldPointer::named("second-finger", PointerDevice::Touch);
    let mut turned = 0.0_f64;
    first.press(&mut t, LogicalPoint::new(200.0, 150.0));
    for x in [190.0, 180.0, 170.0, 160.0] {
        first.move_to(&mut t, LogicalPoint::new(x, 150.0));
        turned = turned.max(page_of(&pager));
    }
    second.press(&mut t, LogicalPoint::new(100.0, 150.0));
    for step in 1..=8 {
        let spread = f64::from(step) * 10.0;
        first.move_to(&mut t, LogicalPoint::new(160.0 + spread, 150.0));
        second.move_to(&mut t, LogicalPoint::new(100.0 - spread, 150.0));
        turned = turned.max(page_of(&pager));
    }
    t.pump_for(Duration::from_millis(200));
    first.release(&mut t);
    second.release(&mut t);
    t.settle();
    assert!(turned > 0.0, "the pager took the first finger's motion");
    assert!(
        scale_of(&transform) > 1.5,
        "the second finger pinches the photo, to {}",
        scale_of(&transform)
    );
    assert_eq!(page_of(&pager).fract(), 0.0, "the pager rests on a page");
    t.finish();
}

/// In a right-to-left pager the next page is to the left: the photo's
/// remainder moves the pager toward the reading end.
#[test]
pub(crate) fn photo_in_rtl_pager_turns_toward_the_reading_end() {
    for device in ALL_DEVICES {
        let (pager, transform) = (PageController::new(), TransformationController::new());
        let mut t = show(
            PAGE,
            PAGE,
            photo_pager(&pager, photo(&transform), TextDirection::Rtl),
        );
        t.perform(&seq::slow(device, at(250.0, 150.0), at(50.0, 150.0)));
        t.settle();
        assert_eq!(
            page_of(&pager),
            0.0,
            "{device:?}: a leftward pan is backward in a right-to-left pager"
        );
        t.perform(&seq::slow(device, at(50.0, 150.0), at(250.0, 150.0)));
        t.settle();
        assert_eq!(
            page_of(&pager),
            1.0,
            "{device:?}: a rightward pan turns to the next page"
        );
        assert_eq!(transform.value(), Matrix4::IDENTITY);
        t.finish();
    }
}

/// The viewer's inertia is the releasing sequence's motion: a probe above it
/// sees the contact's user steps, then side-effect steps under the same
/// sequence, and the sequence end once, after the run rests at the boundary.
#[test]
pub(crate) fn viewer_inertia_is_a_side_effect_of_the_releasing_sequence() {
    for device in ALL_DEVICES {
        let (transform, probe) = (TransformationController::new(), Probe::new());
        // The margin leaves a third of the photo in view at the boundary: the viewer's node
        // takes its name from its content, and loses it with content that has left the view.
        let viewer = photo(&transform).boundary_margin(EdgeInsets::all(200.0));
        let mut t = show(
            PAGE,
            PAGE,
            NestedScroll::new(probe.connection(), scene(viewer)),
        );
        t.perform(&seq::fling(device, at(250.0, 150.0), at(130.0, 150.0)));
        let released = translation_x(&transform);
        t.settle();
        assert!(
            translation_x(&transform) < released,
            "{device:?}: the photo coasts past where it was released"
        );
        assert_eq!(
            translation_x(&transform),
            -200.0,
            "{device:?}: and rests at its boundary"
        );
        let scroll_events = probe.scroll_events();
        let started = probe.started();
        assert_eq!(
            started.len(),
            1,
            "{device:?}: one sequence: {scroll_events:?}"
        );
        let sequence = started[0];
        let causes: Vec<ScrollCause> = probe
            .steps()
            .iter()
            .inspect(|step| assert_eq!(step.sequence, sequence, "{device:?}: one sequence"))
            .map(|step| step.cause)
            .collect();
        let first_side_effect = causes
            .iter()
            .position(|cause| *cause == ScrollCause::SideEffect)
            .expect("the inertia's steps reach the probe");
        assert!(
            first_side_effect > 0
                && causes[..first_side_effect]
                    .iter()
                    .all(|cause| *cause == ScrollCause::UserInput)
                && causes[first_side_effect..]
                    .iter()
                    .all(|cause| *cause == ScrollCause::SideEffect),
            "{device:?}: user steps, then the run's: {causes:?}"
        );
        assert!(
            scroll_events
                .iter()
                .any(|scroll_event| matches!(scroll_event, ScrollEvent::Released(_))),
            "{device:?}: the release is announced"
        );
        assert_eq!(
            probe.ended(),
            [(sequence, ScrollEndReason::Released)],
            "{device:?}: the sequence ends once, after the run"
        );
        t.finish();
    }
}

/// One release starts two runs, one on each axis, under one sequence: a photo at its lower edge
/// keeps the sideways share of a diagonal fling, and the page under it takes the other. Both move
/// at once and neither waits for the other to rest. A connection between the two hears the photo's
/// run; one above the page hears both, under the same sequence id. Each hears one end.
/// A table that scrolls across in a page that scrolls down stands on it (ADR-0560 §5).
#[test]
pub(crate) fn one_release_flings_a_viewer_and_its_page_on_an_axis_each() {
    for device in ALL_DEVICES {
        let (page, transform) = (ScrollController::new(), TransformationController::new());
        let (between, above) = (Probe::new(), Probe::new());
        // Four times as large, 300 in from its side and at its lower edge.
        transform.set_value(
            Matrix4::translation(-PAGE, -3.0 * PAGE, 0.0) * Matrix4::scaling(4.0, 4.0, 1.0),
        );
        let photo = NestedScroll::new(between.connection(), scene(photo(&transform)));
        let content = flui_widgets::Column::new(vec![
            SizedBox::new(PAGE, PAGE).child(photo).boxed(),
            SizedBox::new(PAGE, 5000.0).boxed(),
        ]);
        let scroll = SingleChildScrollView::new()
            .controller(page.clone())
            .child(content);
        let mut t = show(PAGE, PAGE, NestedScroll::new(above.connection(), scroll));
        t.perform(&seq::fling(device, at(250.0, 250.0), at(130.0, 130.0)));

        let mut places = vec![(translation_x(&transform), page.pixels())];
        for _ in 0..5 {
            t.pump_for(Duration::from_millis(16));
            places.push((translation_x(&transform), page.pixels()));
        }
        assert!(
            places
                .windows(2)
                .all(|pair| pair[1].0 < pair[0].0 && pair[1].1 > pair[0].1),
            "{device:?}: the photo and the page glide in the same frames: {places:?}"
        );
        assert!(
            between.ended().is_empty() && above.ended().is_empty(),
            "{device:?}: the sequence outlives the contact"
        );
        t.settle();

        let sequence = between.started()[0];
        let releases = |probe: &Probe| {
            let scroll_events = probe.scroll_events();
            scroll_events
                .iter()
                .filter(|scroll_event| matches!(scroll_event, ScrollEvent::Released(_)))
                .count()
        };
        assert_eq!(between.started(), [sequence], "{device:?}: one start");
        assert_eq!(releases(&between), 1, "{device:?}: one release");
        let end = (sequence, ScrollEndReason::Released);
        assert_eq!(between.ended(), [end], "{device:?}: and one end");

        assert!(
            above.started().iter().all(|id| *id == sequence)
                && above.steps().iter().all(|step| step.sequence == sequence),
            "{device:?}: the page glides under the contact's sequence"
        );
        let glides = |down: bool| {
            above.steps().iter().any(|step| {
                let along = if down {
                    step.available.y
                } else {
                    step.available.x
                };
                step.cause == ScrollCause::SideEffect && along != 0.0
            })
        };
        assert!(
            glides(true) && glides(false),
            "{device:?}: the connection above hears both runs"
        );
        assert_eq!(above.ended(), [end], "{device:?}: one end for both runs");
        t.finish();
    }
}

/// A participant that panics at the release costs the others nothing: the
/// viewer's inertia still runs as the sequence's motion, the sequence ends
/// once for every participant, and the failure resumes once.
#[test]
pub(crate) fn viewer_release_failure_still_ends_the_sequence() {
    for device in ALL_DEVICES {
        let (transform, near, far) = (TransformationController::new(), Probe::new(), Probe::new());
        near.set_observe(|scroll_event| {
            if matches!(scroll_event, ScrollEvent::Released(_)) {
                panic!("a participant fails at the release");
            }
        });
        let viewer = photo(&transform).boundary_margin(EdgeInsets::all(400.0));
        let mut t = show(
            PAGE,
            PAGE,
            NestedScroll::new(
                far.connection(),
                NestedScroll::new(near.connection(), viewer),
            ),
        );
        let contact = HeldPointer::named("flick", device.pointer());
        let path: Vec<_> = line(at(250.0, 150.0), at(10.0, 150.0), 6)
            .into_iter()
            .map(seq::point)
            .collect();
        contact.press(&mut t, path[0]);
        let released = flui_foundation::panic::catch(|| contact.flick(&mut t, &path[1..]));
        let failures: Vec<String> = released
            .err()
            .and_then(|payload| payload.text().map(str::to_owned))
            .into_iter()
            .collect();
        for _ in 0..120 {
            t.pump_for(Duration::from_millis(16));
        }
        assert_eq!(
            failures,
            vec!["a participant fails at the release".to_owned()],
            "{device:?}: the failure resumes, once"
        );
        let sequence = far.started()[0];
        assert_eq!(
            far.ended(),
            [(sequence, ScrollEndReason::Released)],
            "{device:?}: the sequence still ends for the others: {:?}",
            far.scroll_events()
        );
        assert_eq!(
            translation_x(&transform),
            -400.0,
            "{device:?}: and the photo's inertia still runs to its boundary"
        );
        t.finish_unchecked("the contained panic poisoned the tester");
    }
}

/// A wheel turned `dy` pixels with the cursor over the viewer.
fn wheel(dy: f64) -> ActionSequence {
    Gesture::new()
        .wheel(Wheel::at(LogicalPoint::new(100.0, 100.0)).scroll(0.0, dy))
        .build()
}

/// `key` goes down and stays down (`held`), or comes up.
fn key(key: &str, held: bool) -> ActionSequence {
    let keys = if held {
        Keys::new().down(key)
    } else {
        Keys::new().up(key)
    };
    Gesture::new().keys(keys).build()
}

/// Under the ctrl gate a plain wheel pans the viewer as a step of the
/// binding's latch; the viewer at its edge leaves the next latch to the list
/// around it, while Ctrl+wheel still zooms.
#[test]
pub(crate) fn plain_wheel_pans_the_viewer_then_leaves_its_edge_to_the_list() {
    let (transform, list) = (TransformationController::new(), ScrollController::new());
    let viewer = scene(
        InteractiveViewer::new(viewer_alternatives(), SizedBox::new(300.0, 300.0))
            .controller(transform.clone())
            .wheel_scale_gate(WheelScaleGate::CtrlWheel)
            .boundary_margin(EdgeInsets::all(60.0)),
    );
    let mut t = show(
        300.0,
        300.0,
        SingleChildScrollView::new()
            .controller(list.clone())
            .child(SizedBox::new(300.0, 1000.0).child(viewer)),
    );
    let idle = flui_interaction::gesture::GestureSettings::default().contactless_latch_idle();
    t.perform(&wheel(40.0));
    assert_eq!(
        transform.value().translation_component().1,
        -40.0,
        "a plain tick pans the viewer"
    );
    assert_eq!(list.pixels(), 0.0, "and not the list");
    t.perform(&wheel(40.0));
    assert_eq!(
        transform.value().translation_component().1,
        -60.0,
        "the latch keeps the viewer up to its edge"
    );
    assert_eq!(list.pixels(), 0.0, "the latched viewer keeps its remainder");
    t.pump_for(idle);
    t.perform(&wheel(40.0));
    assert_eq!(
        list.pixels(),
        40.0,
        "the next latch at the edge is the list's"
    );
    t.pump_for(idle);
    t.perform(&key("Control", true));
    t.perform(&wheel(-53.0));
    t.perform(&key("Control", false));
    assert!(scale_of(&transform) > 1.0, "Ctrl+wheel zooms");
    assert_eq!(list.pixels(), 40.0, "without scrolling the list");
    t.finish();
}

/// With focus in the viewer, the arrows pan it one step, an arrow that
/// cannot move it bubbles to the list around it, and `+`, `=` and `-` zoom
/// about the centre.
#[test]
pub(crate) fn viewer_keys_pan_and_zoom_from_the_focused_row() {
    let (transform, list) = (TransformationController::new(), ScrollController::new());
    let mut t = show(
        300.0,
        300.0,
        SingleChildScrollView::new()
            .controller(list.clone())
            .child(flui_widgets::Column::new(vec![
                SizedBox::new(300.0, 300.0)
                    .child(scene(
                        InteractiveViewer::new(viewer_alternatives(), SizedBox::new(300.0, 300.0))
                            .controller(transform.clone())
                            .boundary_margin(EdgeInsets::all(100.0)),
                    ))
                    .boxed(),
                SizedBox::new(300.0, 700.0).boxed(),
            ])),
    );
    t.press_keys(&["Tab"]);
    assert_eq!(list.pixels(), 0.0, "the focused viewer is in view");
    t.press_keys(&["ArrowRight"]);
    assert_eq!(
        transform.value().translation_component(),
        (-53.0, 0.0, 0.0),
        "ArrowRight reveals what is to the right"
    );
    t.press_keys(&["ArrowDown", "ArrowDown"]);
    assert_eq!(
        transform.value().translation_component().1,
        -100.0,
        "ArrowDown reveals what is below, up to the boundary"
    );
    assert_eq!(list.pixels(), 0.0, "the list stays while the viewer moves");
    t.press_keys(&["ArrowDown"]);
    assert!(
        list.pixels() > 0.0,
        "an arrow the viewer cannot take bubbles to the list"
    );
    assert_eq!(transform.value().translation_component().1, -100.0);
    t.press_keys(&["Shift++"]);
    assert_eq!(scale_of(&transform), 2.0, "+ zooms in one step");
    assert_planar(&transform, "+");
    t.press_keys(&["Control+-"]);
    assert_eq!(scale_of(&transform), 1.0, "Ctrl+- zooms back out");
    t.finish();
}

/// A text field inside the viewer keeps the keys it types and moves its caret
/// with: `+`, `=`, `-` and the caret's arrows pressed in it neither zoom nor
/// pan the viewer, whose own bindings for them answer only what bubbles past
/// a field (a single-line field's ArrowDown does, as it does to a list).
#[test]
pub(crate) fn keys_typed_in_a_field_inside_the_viewer_stay_in_the_field() {
    use flui_interaction::focus::FocusNode;
    use flui_widgets::{EditableText, TextEditingController};

    let transform = TransformationController::new();
    let field = FocusNode::with_debug_label("field");
    let mut t = in_window(
        InteractiveViewer::new(
            viewer_alternatives(),
            SizedBox::new(300.0, 50.0).child(EditableText::new(
                TextEditingController::new(),
                Rc::clone(&field),
            )),
        )
        .controller(transform.clone())
        .boundary_margin(EdgeInsets::all(100.0)),
        800,
        600,
    );
    let _ = field.request_focus();
    t.pump();
    assert!(field.has_primary_focus(), "the field has the focus");
    let before = transform.value();
    for (key, code, modifiers) in [
        (Key::character("+"), Code::Equal, Modifiers::SHIFT),
        (Key::character("="), Code::Equal, Modifiers::NONE),
        (Key::character("-"), Code::Minus, Modifiers::NONE),
        (
            Key::Named(NamedKey::ArrowLeft),
            Code::ArrowLeft,
            Modifiers::NONE,
        ),
        (
            Key::Named(NamedKey::ArrowRight),
            Code::ArrowRight,
            Modifiers::NONE,
        ),
    ] {
        for state in [KeyState::Down(KeyPress::First), KeyState::Up] {
            let event = KeyEvent::new(state, key.clone(), code, EventTime::from_nanos(0))
                .with_modifiers(modifiers);
            let _ = t.platform().key(event);
        }
        assert_eq!(
            transform.value(),
            before,
            "{key:?} typed in the field leaves the viewer as it was"
        );
    }
    assert!(field.has_primary_focus(), "and the field keeps the focus");
    t.expect_finding(AuditRule::Unnamed, BARE);
    t.finish();
}

fn viewer_node(t: &mut Tester) -> flui_testing::a11y::NodeId {
    let tree = t.platform().accessibility_tree();
    tree.nodes()
        .find(|node| node.supports_action(Action::Increment))
        .expect("the viewer publishes its zoom")
        .id()
}

fn request(t: &mut Tester, action: Action, data: Option<ActionData>) {
    let target_node = viewer_node(t);
    t.platform()
        .accessibility_action(ActionRequest {
            action,
            target_tree: TreeId::ROOT,
            target_node,
            data,
        })
        .expect("the viewer routes its action");
}

/// Assistive technology zooms the viewer by increment, decrement and an
/// exact value within the scale bounds, and pans it with the scroll actions.
#[test]
pub(crate) fn viewer_assistive_actions_zoom_and_pan() {
    let transform = TransformationController::new();
    let mut t = in_window(
        scene(
            InteractiveViewer::new(viewer_alternatives(), SizedBox::new(300.0, 300.0))
                .controller(transform.clone())
                .min_scale(0.5)
                .max_scale(3.0)
                .boundary_margin(EdgeInsets::all(f64::INFINITY)),
        ),
        300,
        300,
    );
    t.pump();
    let numeric = |t: &mut Tester| {
        let node = viewer_node(t);
        let tree = t.platform().accessibility_tree();
        tree.nodes()
            .find(|candidate| candidate.id() == node)
            .and_then(|node| node.raw().numeric_value())
    };
    assert_eq!(numeric(&mut t), Some(1.0), "the scale is the node's value");
    request(&mut t, Action::Increment, None);
    t.pump();
    assert_eq!(scale_of(&transform), 2.0, "increment zooms in one step");
    assert_planar(&transform, "increment");
    assert_eq!(numeric(&mut t), Some(2.0));
    request(&mut t, Action::Increment, None);
    t.pump();
    assert_eq!(scale_of(&transform), 3.0, "clamped to the maximum");
    request(&mut t, Action::Decrement, None);
    t.pump();
    assert_eq!(scale_of(&transform), 1.5, "decrement zooms out one step");
    request(
        &mut t,
        Action::SetValue,
        Some(ActionData::NumericValue(0.75)),
    );
    t.pump();
    assert!(
        (scale_of(&transform) - 0.75).abs() < 1e-12,
        "a set value is the scale, at {}",
        scale_of(&transform)
    );
    let before = transform.value().translation_component();
    request(&mut t, Action::ScrollRight, None);
    t.pump();
    let after = transform.value().translation_component();
    assert!(
        after.0 < before.0,
        "scroll right reveals the right: {after:?}"
    );
    assert_eq!(after.1, before.1, "on its own axis");

    t.finish();

    // The viewer names the keys that zoom it, and one that may not scale offers no zoom at all.
    for (scales, keys) in [(true, Some("Plus -")), (false, None)] {
        let mut t = in_window(
            scene(
                InteractiveViewer::new(viewer_alternatives(), SizedBox::new(300.0, 300.0))
                    .scale_enabled(scales),
            ),
            300,
            300,
        );
        t.pump();
        let tree = t.platform().accessibility_tree();
        let zooms = tree.nodes().any(|node| {
            node.supports_action(accesskit::Action::Increment)
                || node.supports_action(accesskit::Action::SetValue)
                || !node.raw().custom_actions().is_empty()
        });
        let named = tree
            .nodes()
            .find_map(|node| node.raw().keyboard_shortcut().map(str::to_owned));
        assert_eq!(
            (zooms, named.as_deref()),
            (scales, keys),
            "scales: {scales}"
        );
        t.finish();
    }
}

/// Two taps of `device` at `point`, 60 ms apart.
fn double_tap(device: Device, point: Offset<f64>) -> ActionSequence {
    let (tap, gap) = (Duration::from_millis(30), Duration::from_millis(60));
    Gesture::new()
        .pointer(
            Pointer::new(device.pointer(), seq::point(point))
                .down()
                .hold(tap)
                .up()
                .hold(gap)
                .down()
                .hold(tap)
                .up(),
        )
        .build()
}

/// The viewer a double tap zooms: one step takes it from its minimum to its maximum.
fn two_step_viewer(transform: &TransformationController) -> Semantics {
    scene(
        InteractiveViewer::new(viewer_alternatives(), SizedBox::new(300.0, 300.0))
            .controller(transform.clone())
            .min_scale(1.0)
            .max_scale(2.0),
    )
}

/// The scene is zoomed one step in, about `tapped`.
fn assert_zoomed_about(transform: &TransformationController, tapped: Offset<f64>, gesture: &str) {
    assert_eq!(scale_of(transform), 2.0, "{gesture}: one step in");
    assert_planar(transform, gesture);
    let scene = transform.to_scene(tapped);
    assert!(
        (scene.dx - tapped.dx).abs() < 1e-9 && (scene.dy - tapped.dy).abs() < 1e-9,
        "{gesture}: the tapped point stays under the tap: {scene:?}"
    );
}

/// A double tap zooms in one step about the tapped point, through the
/// alternatives' first command; at the maximum it zooms back out to the
/// minimum.
#[test]
pub(crate) fn viewer_double_tap_zooms_about_the_tap_and_back_out_at_the_maximum() {
    let tapped = at(90.0, 120.0);
    for device in ALL_DEVICES {
        let gesture = format!("{device:?}");
        let transform = TransformationController::new();
        let mut t = show(300.0, 300.0, two_step_viewer(&transform));
        t.perform(&double_tap(device, tapped));
        t.pump_for(Duration::from_millis(400));
        assert_zoomed_about(&transform, tapped, &gesture);
        t.perform(&double_tap(device, tapped));
        t.pump_for(Duration::from_millis(400));
        assert_eq!(
            scale_of(&transform),
            1.0,
            "{gesture}: back out at the maximum"
        );
        t.finish();
    }
}

/// A trackpad, as the platform names the source of its gestures.
fn trackpad() -> PointerSource {
    PointerSource::new(
        PointerId::try_from(9_u64).expect("a nonzero pointer"),
        PointerKind::Trackpad,
    )
}

/// Two fingers part along the horizontal through the viewport's centre, from 40 px to 120 px.
fn spread() -> ActionSequence {
    let finger = |side: f64| {
        let point = |reach: f64| LogicalPoint::new(150.0 + side * reach, 150.0);
        let path: Vec<LogicalPoint> = (1..=8)
            .map(|step| point(20.0 + 5.0 * f64::from(step)))
            .collect();
        Pointer::touch(point(20.0)).down().through(&path).up()
    };
    Gesture::new()
        .pointer(finger(-1.0))
        .pointer(finger(1.0))
        .build()
}

/// A trackpad's smart zoom zooms as a double tap does: one step in about the
/// cursor, and back out to the minimum at the maximum.
#[test]
pub(crate) fn a_trackpad_smart_zoom_zooms_about_the_cursor_and_back_out_at_the_maximum() {
    let tapped = at(90.0, 120.0);
    let smart_zoom = PointerEvent::SmartZoom(SmartZoomEvent::new(
        trackpad(),
        EventTime::from_nanos(70),
        PointerPosition::try_new(Point::new(tapped.dx, tapped.dy)).expect("a finite position"),
    ));
    let transform = TransformationController::new();
    let mut t = in_window(two_step_viewer(&transform), 300, 300);
    t.platform().pointer(smart_zoom.clone());
    t.pump_for(Duration::from_millis(400));
    assert_zoomed_about(&transform, tapped, "trackpad smart zoom");
    t.platform().pointer(smart_zoom);
    t.pump_for(Duration::from_millis(400));
    assert_eq!(
        scale_of(&transform),
        1.0,
        "trackpad smart zoom: back out at the maximum"
    );
    t.finish();
}

/// Degenerate inputs publish no non-finite transform: a zero-size child
/// moves nothing on any path, equal scale bounds fix the scale while the
/// pan still works, and a not-a-number or huge zoom request clamps.
#[test]
pub(crate) fn viewer_degenerate_geometry_and_bounds_publish_finite_transforms() {
    // A zero-size child.
    let transform = TransformationController::new();
    let mut t = loosely(
        scene(
            InteractiveViewer::new(viewer_alternatives(), SizedBox::new(0.0, 0.0))
                .controller(transform.clone())
                .boundary_margin(EdgeInsets::all(100.0)),
        ),
        300.0,
    );
    t.pump();
    t.perform(&seq::slow(Device::Touch, at(0.0, 0.0), at(40.0, 40.0)));
    request(&mut t, Action::Increment, None);
    t.pump();
    assert_eq!(transform.value(), Matrix4::IDENTITY, "nothing to move");
    assert_finite(&transform, "zero-size child");
    t.expect_finding(AuditRule::Unreachable, "the child has no size on purpose");
    t.finish();

    // Equal bounds: a pinch and a native zoom keep the scale, a pan works.
    let transform = TransformationController::new();
    let mut t = in_window(
        scene(
            InteractiveViewer::new(viewer_alternatives(), SizedBox::new(300.0, 300.0))
                .controller(transform.clone())
                .min_scale(1.0)
                .max_scale(1.0)
                .boundary_margin(EdgeInsets::all(100.0)),
        ),
        300,
        300,
    );
    t.perform(&spread());
    t.settle();
    assert_eq!(
        scale_of(&transform),
        1.0,
        "a pinch comes back to the fixed scale"
    );
    let native = |phase| {
        PointerEvent::PanZoom(PanZoomEvent::new(
            trackpad(),
            EventTime::from_nanos(70),
            PointerPosition::try_new(Point::new(150.0, 150.0)).expect("a finite position"),
            phase,
        ))
    };
    t.platform().pointer(native(PanZoomPhase::Start));
    t.platform().pointer(native(PanZoomPhase::Update(
        PanZoomTransform::try_new(1e300, 0.0).expect("a finite scale"),
    )));
    t.platform().pointer(native(PanZoomPhase::End));
    t.settle();
    assert_eq!(
        scale_of(&transform),
        1.0,
        "a huge native zoom comes back too"
    );
    assert_finite(&transform, "equal bounds");
    t.perform(&seq::slow(
        Device::Touch,
        at(200.0, 150.0),
        at(150.0, 150.0),
    ));
    t.settle();
    assert!(
        translation_x(&transform) < 0.0,
        "a pan still moves the fixed-scale scene"
    );

    // Huge and vanishing native scale factors, whose products overflow or
    // underflow, clamp to the bounds; a not-a-number factor is no event.
    assert!(PanZoomTransform::try_new(f64::NAN, 0.0).is_err());
    for (factor, bound) in [
        (1e300, 4.0),
        (f64::MAX, 4.0),
        (1e-300, 1.0),
        (f64::MIN_POSITIVE, 1.0),
    ] {
        let transform = TransformationController::new();
        let mut t = in_window(
            scene(
                InteractiveViewer::new(viewer_alternatives(), SizedBox::new(300.0, 300.0))
                    .controller(transform.clone())
                    .min_scale(0.5)
                    .max_scale(4.0),
            ),
            300,
            300,
        );
        for _ in 0..2 {
            t.platform().pointer(native(PanZoomPhase::Start));
            t.platform().pointer(native(PanZoomPhase::Update(
                PanZoomTransform::try_new(factor, 0.0).expect("a finite scale"),
            )));
            t.platform().pointer(native(PanZoomPhase::End));
            t.settle();
        }
        assert_finite(&transform, &format!("factor {factor}"));
        assert_eq!(
            scale_of(&transform),
            bound,
            "factor {factor}: clamped to the bound the boundary admits"
        );
        t.finish();
    }
    t.finish();
}

/// The viewer under a parent whose state its own update callback changes.
#[derive(Clone)]
struct Rebuilding {
    transform: TransformationController,
    max_scale: SharedSignal<f64>,
    probe: Rc<Probe>,
    updates: Rc<RefCell<u32>>,
}

impl View for Rebuilding {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateful(self)
    }
}

struct RebuildingState {
    max_scale: Signal<f64>,
}

impl StatefulView for Rebuilding {
    type State = RebuildingState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> RebuildingState {
        RebuildingState {
            max_scale: self.max_scale.bind(ctx),
        }
    }
}

impl ViewState<Rebuilding> for RebuildingState {
    fn build(&self, view: &Rebuilding, ctx: &dyn BuildContext) -> impl IntoView {
        let (signal, updates) = (self.max_scale, Rc::clone(&view.updates));
        NestedScroll::new(
            view.probe.connection(),
            scene(
                InteractiveViewer::new(viewer_alternatives(), SizedBox::new(300.0, 300.0))
                    .controller(view.transform.clone())
                    .max_scale(self.max_scale.get(ctx))
                    .boundary_margin(EdgeInsets::all(f64::INFINITY))
                    .on_interaction_update(move |ctx, _details| {
                        *updates.borrow_mut() += 1;
                        signal.set(ctx, 2.0 + f64::from(*updates.borrow()))
                    }),
            ),
        )
    }
}

/// An update callback that rebuilds the viewer on every move does not cut
/// the gesture: the pan reaches its full distance under one sequence, and
/// each rebuilt configuration applies to the next move.
#[test]
pub(crate) fn viewer_rebuild_from_its_update_callback_keeps_the_gesture() {
    for device in ALL_DEVICES {
        let (transform, probe) = (TransformationController::new(), Probe::new());
        let updates = Rc::new(RefCell::new(0));
        let mut t = show(
            PAGE,
            PAGE,
            Rebuilding {
                transform: transform.clone(),
                max_scale: SharedSignal::new(2.0),
                probe: Rc::clone(&probe),
                updates: Rc::clone(&updates),
            },
        );
        t.perform(&seq::slow(device, at(250.0, 150.0), at(100.0, 150.0)));
        t.settle();
        assert!(
            *updates.borrow() > 3,
            "{device:?}: every move rebuilt the parent"
        );
        let moved = translation_x(&transform);
        assert!(
            (moved + 150.0).abs() < 1e-9,
            "{device:?}: the pan reached the contact's distance, {moved}"
        );
        assert_eq!(
            probe.started().len(),
            1,
            "{device:?}: one sequence across the rebuilds: {:?}",
            probe.scroll_events()
        );
        assert_eq!(
            probe.ended(),
            [(probe.started()[0], ScrollEndReason::Released)],
            "{device:?}: released once, never cut short: {:?}",
            probe.scroll_events()
        );
        t.finish();
    }
}

/// A photo holding its contact pulls past its edge through the rubber band,
/// less far than the contact moves, without handing the pager anything,
/// and comes back to the edge after it lifts.
#[test]
pub(crate) fn viewer_pan_past_its_boundary_stretches_and_snaps_back() {
    for device in ALL_DEVICES {
        let (pager, transform) = (PageController::new(), TransformationController::new());
        transform.set_value(zoomed());
        let mut t = show(
            PAGE,
            PAGE,
            photo_pager(&pager, photo(&transform), TextDirection::Ltr),
        );
        let (mut furthest, mut paged) = (0.0_f64, 0.0_f64);
        seq::slow_stepped(&mut t, device, at(290.0, 150.0), at(-10.0, 150.0), || {
            furthest = furthest.min(translation_x(&transform));
            paged = paged.max(page_of(&pager));
        });
        assert!(
            furthest < -PAGE - 30.0 && furthest > -PAGE - 150.0,
            "{device:?}: pulled past the edge with resistance, to {furthest}"
        );
        assert_eq!(
            paged, 0.0,
            "{device:?}: the pager is not handed the stretch"
        );
        t.settle();
        assert_eq!(
            translation_x(&transform),
            -PAGE,
            "{device:?}: back at the edge after the contact lifts"
        );
        assert_eq!(page_of(&pager), 0.0);
        t.finish();
    }
}

/// The two fingers of a gesture about the viewport's centre, each with its own name.
fn fingers() -> (HeldPointer, HeldPointer) {
    (
        HeldPointer::named("first-finger", PointerDevice::Touch),
        HeldPointer::named("second-finger", PointerDevice::Touch),
    )
}

/// A pinch past a scale bound shows the scene further with resistance,
/// never half an octave past it, and comes back to the bound on release.
#[test]
pub(crate) fn viewer_pinch_past_the_scale_bounds_stretches_and_snaps_back() {
    for (from, to, bound) in [(40.0, 200.0, 2.0), (200.0, 40.0, 1.0)] {
        let transform = TransformationController::new();
        let viewer = scene(
            InteractiveViewer::new(viewer_alternatives(), SizedBox::new(300.0, 300.0))
                .controller(transform.clone())
                .min_scale(1.0)
                .max_scale(2.0)
                .boundary_margin(EdgeInsets::all(f64::INFINITY)),
        );
        let mut t = show(PAGE, PAGE, viewer);
        // The fingers part or close along the horizontal through the centre.
        let pair = |distance: f64| {
            (
                LogicalPoint::new(150.0 - distance / 2.0, 150.0),
                LogicalPoint::new(150.0 + distance / 2.0, 150.0),
            )
        };
        let (left, right) = fingers();
        let (start_left, start_right) = pair(from);
        left.press(&mut t, start_left);
        right.press(&mut t, start_right);
        let mut furthest = 1.0_f64;
        for step in 1..=8 {
            let (to_left, to_right) = pair(from + (to - from) * f64::from(step) / 8.0);
            left.move_to(&mut t, to_left);
            right.move_to(&mut t, to_right);
            let scale = scale_of(&transform);
            if (scale - 1.0).abs() > (furthest - 1.0).abs() {
                furthest = scale;
            }
        }
        left.release(&mut t);
        right.release(&mut t);
        let past = if bound > 1.5 {
            furthest / bound
        } else {
            bound / furthest
        };
        assert!(
            past > 1.05 && past < std::f64::consts::SQRT_2,
            "pinch to {to}: shown at {furthest}, past {bound} with resistance"
        );
        t.settle();
        assert!(
            (scale_of(&transform) - bound).abs() < 1e-12,
            "pinch to {to}: back at {bound}, at {}",
            scale_of(&transform)
        );
        assert_planar(&transform, &format!("pinch to {to}"));
        t.finish();
    }
}

/// Two fingers turning a quarter about the viewport's centre at a fixed
/// spread, in `steps` samples a frame apart, both moving in each.
fn twist(steps: u32) -> ActionSequence {
    let (center, radius) = (at(150.0, 150.0), 60.0);
    let pair = |step: u32| {
        let angle = std::f64::consts::FRAC_PI_2 * f64::from(step) / f64::from(steps);
        let (sin, cos) = angle.sin_cos();
        let arm = Offset::new(radius * cos, radius * sin);
        (seq::point(center - arm), seq::point(center + arm))
    };
    let (first, second): (Vec<LogicalPoint>, Vec<LogicalPoint>) = (1..=steps).map(pair).unzip();
    let (first_down, second_down) = pair(0);
    Gesture::new()
        .pointer(Pointer::touch(first_down).down().through(&first).up())
        .pointer(Pointer::touch(second_down).down().through(&second).up())
        .build()
}

/// The angle the published transform turns the plane by.
fn rotation_of(controller: &TransformationController) -> f64 {
    let m = controller.value().to_col_major_array();
    m[1].atan2(m[0])
}

/// A two-finger twist turns the scene about the fingers when rotation is
/// enabled, and leaves it upright, at the same scale, when it is not (the
/// default).
#[test]
pub(crate) fn viewer_touch_twist_rotates_only_when_rotation_is_enabled() {
    for enabled in [true, false] {
        let transform = TransformationController::new();
        let viewer = scene(
            InteractiveViewer::new(viewer_alternatives(), SizedBox::new(300.0, 300.0))
                .controller(transform.clone())
                .double_tap_zoom(false)
                .rotation_enabled(enabled)
                .boundary_margin(EdgeInsets::all(f64::INFINITY)),
        );
        let mut t = show(PAGE, PAGE, viewer);
        t.perform(&twist(12));
        t.settle();
        let turned = rotation_of(&transform).abs();
        if enabled {
            assert!(
                turned > std::f64::consts::FRAC_PI_4 && turned < std::f64::consts::FRAC_PI_2 + 1e-6,
                "a quarter twist turns the scene by most of a quarter, by {turned}"
            );
        } else {
            assert_eq!(turned, 0.0, "rotation disabled: the scene stays upright");
        }
        assert!(
            (scale_of(&transform) - 1.0).abs() < 1e-9,
            "rotation enabled {enabled}: a twist at a fixed spread does not zoom, at {}",
            scale_of(&transform)
        );
        assert_planar(&transform, &format!("twist, rotation enabled {enabled}"));
        assert_finite(&transform, &format!("twist, rotation enabled {enabled}"));
        t.finish();
    }
}

/// A fling the boundary stops overshoots past it and settles on it, as the
/// last motion of the releasing sequence.
#[test]
pub(crate) fn viewer_fling_into_its_boundary_overshoots_and_settles() {
    for device in ALL_DEVICES {
        let (transform, probe) = (TransformationController::new(), Probe::new());
        let viewer = photo(&transform).boundary_margin(EdgeInsets::all(100.0));
        let mut t = show(
            PAGE,
            PAGE,
            NestedScroll::new(probe.connection(), scene(viewer)),
        );
        t.perform(&seq::drag(
            device,
            &line(at(200.0, 150.0), at(150.0, 150.0), 5),
            Duration::from_millis(8),
            Duration::ZERO,
        ));
        assert!(
            translation_x(&transform) > -100.0,
            "{device:?}: released inside"
        );
        let mut furthest = 0.0_f64;
        for _ in 0..120 {
            t.pump_for(Duration::from_millis(16));
            furthest = furthest.min(translation_x(&transform));
        }
        assert!(
            furthest < -101.0,
            "{device:?}: the fling overshoots its boundary, to {furthest}"
        );
        assert_eq!(
            translation_x(&transform),
            -100.0,
            "{device:?}: and settles on it"
        );
        assert_eq!(
            probe.ended(),
            [(probe.started()[0], ScrollEndReason::Released)],
            "{device:?}: the overshoot ends the sequence, once"
        );
        t.finish();
    }
}

/// An arrow held on the viewer whose release goes elsewhere, because focus
/// moved meanwhile, still ends the keyboard sequence the press began.
#[test]
pub(crate) fn viewer_key_sequence_ends_when_focus_moves_before_the_release() {
    let (transform, probe) = (TransformationController::new(), Probe::new());
    let elsewhere = flui_interaction::focus::FocusNode::with_debug_label("elsewhere");
    let tree = flui_widgets::Column::new(vec![
        SizedBox::new(300.0, 300.0)
            .child(NestedScroll::new(
                probe.connection(),
                scene(photo(&transform).boundary_margin(EdgeInsets::all(100.0))),
            ))
            .boxed(),
        flui_widgets::Focus::new(SizedBox::new(40.0, 40.0))
            .focus_node(Rc::clone(&elsewhere))
            .boxed(),
    ]);
    let mut t = show(PAGE, 340.0, tree);
    t.press_keys(&["Tab"]);
    t.perform(&key("ArrowRight", true));
    assert_eq!(
        translation_x(&transform),
        -53.0,
        "the arrow pans the focused viewer"
    );
    let held = probe.started()[0];
    let _ = elsewhere.request_focus();
    assert!(elsewhere.has_primary_focus());
    t.perform(&key("ArrowRight", false));
    t.settle();
    assert_eq!(
        probe.ended(),
        [(held, ScrollEndReason::Released)],
        "the release after focus moved ends the sequence, once"
    );
    t.finish();
}

/// A contact on the viewer gives it the keys: an arrow pans it next,
/// without moving focus there first.
#[test]
pub(crate) fn viewer_contact_gives_it_the_keys() {
    for device in ALL_DEVICES {
        let transform = TransformationController::new();
        let mut t = show(
            PAGE,
            PAGE,
            scene(
                InteractiveViewer::new(viewer_alternatives(), SizedBox::new(300.0, 300.0))
                    .controller(transform.clone())
                    .boundary_margin(EdgeInsets::all(100.0)),
            ),
        );
        t.perform(&seq::slow(device, at(150.0, 150.0), at(150.0, 120.0)));
        t.settle();
        let before = transform.value().translation_component().0;
        t.press_keys(&["ArrowRight"]);
        assert_eq!(
            transform.value().translation_component().0,
            before - 53.0,
            "{device:?}: the arrow reaches the viewer and pans it"
        );
        t.finish();
    }
}

/// A surrounding `Semantics::label` stays attached to the viewer's zoom range
/// node even after the scene is panned away from the viewport.
#[test]
pub(crate) fn viewer_preserves_surrounding_semantics_label_when_panned_away() {
    let transform = TransformationController::new();
    let mut t = in_window(
        flui_widgets::Semantics::new().label("Photo canvas").child(
            InteractiveViewer::new(viewer_alternatives(), scene(SizedBox::new(300.0, 300.0)))
                .controller(transform.clone())
                .min_scale(0.5)
                .max_scale(3.0)
                .boundary_margin(EdgeInsets::all(f64::INFINITY)),
        ),
        300,
        300,
    );
    t.pump();
    // Pan the content completely away from the viewport.
    transform.set_value(Matrix4::translation(1000.0, 1000.0, 0.0));
    t.pump();
    let tree = t.platform().accessibility_tree();
    let node_id = viewer_node(&mut t);
    let node = tree
        .nodes()
        .find(|candidate| candidate.id() == node_id)
        .expect("viewer zoom range node is published");
    assert_eq!(
        node.raw().label(),
        Some("Photo canvas"),
        "surrounding Semantics::label stays on the zoom range node when panned away"
    );
    t.finish();
}

/// A held contact that pans builds nothing: the render object follows the controller, and the node
/// of assistive technology reads what a pan does not change.
///
/// Red-check: a relay that tells of a reading whatever the reading is builds the node at every
/// move.
///
/// ```diff
/// src/scroll/scene_gestures/readings.rs
/// -            if !is_read() {
/// +            if !is_read() || true {
/// ```
#[test]
pub(crate) fn a_pan_builds_nothing() {
    let controller = TransformationController::with_value(Matrix4::scaling(2.0, 2.0, 1.0));
    let mut t = in_window(scene(photo(&controller)), 300, 300);
    let contact = HeldPointer::touch();
    contact.press(&mut t, LogicalPoint::new(200.0, 200.0));
    let mut built = Vec::new();
    for step in 1..=6 {
        contact.move_to(
            &mut t,
            LogicalPoint::new(200.0 - 15.0 * f64::from(step), 200.0),
        );
        built.push(t.frame().report().build.elements_built);
    }
    let (x, _, _) = controller.value().translation_component();
    assert!(x < -30.0, "the contact pans: {x}");
    assert_eq!(built[3..], [0, 0, 0]);
    t.finish();
}

/// A key that moves the focus to what is out of sight in a viewer pans to it, by as little as
/// shows it, and a second one back.
///
/// Red-check: a viewer that hands the reveal on and pans nothing leaves the focus where nobody
/// sees it.
///
/// ```diff
/// src/scroll/scene_gestures/reveal.rs
/// -        if away != Vec2::ZERO && core.input.get().pan_enabled {
/// +        if away == Vec2::ZERO && core.input.get().pan_enabled {
/// ```
#[test]
pub(crate) fn a_viewer_pans_to_what_takes_the_focus() {
    let controller = TransformationController::with_value(Matrix4::scaling(2.0, 2.0, 1.0));
    let button = |name: &'static str| Focus::new(SizedBox::new(40.0, 20.0).child(Text::new(name)));
    let row = Row::new((button("near"), SizedBox::width(PAGE - 80.0), button("far")));
    let viewer = InteractiveViewer::new(viewer_alternatives(), row).controller(controller.clone());
    let mut t = Tester::mount_in(scene(viewer), TestWindow::new(WindowSpec::new(300, 300)));
    let left = |t: &mut Tester, name: &str| t.rect(&find::text(name)).x;
    assert!(t.try_rect(&find::text("far")).is_err(), "out of sight");
    for _ in 0..4 {
        t.press_keys(&["Tab"]);
        if translation_x(&controller) < 0.0 {
            break;
        }
    }
    assert_eq!(left(&mut t, "far"), PAGE - 80.0);
    t.press_keys(&["Shift+Tab"]);
    assert_eq!(left(&mut t, "near"), 0.0);
    t.finish();
}

/// What the application writes while a gesture holds the scene past its bounds stands: the next
/// move of the fingers starts from it, and brings nothing back of what they pulled before.
///
/// Red-check: a pinch that takes what was pulled before it asks where the scene is carries the
/// old pull over the new place.
///
/// ```diff
/// src/scroll/scene_gestures/mounted.rs
/// -        // First: a place written from outside takes the stretch and its travel away.
/// -        let _ = self.base();
///          let mut travel = self.travel.get();
///          let total = travel.log_scale + log_scale;
/// ```
///
/// A pan does too.
///
/// ```diff
/// src/scroll/scene_gestures/mounted.rs
/// -        // First: a place written from outside takes the stretch and its travel away.
/// -        let _ = self.base();
///          let mut travel = self.travel.get();
///          let carried = |axis: usize, value: f64| if held[axis] { value } else { 0.0 };
/// ```
#[test]
pub(crate) fn a_place_written_during_a_gesture_ends_what_it_pulled() {
    let written = Matrix4::scaling(1.5, 1.5, 1.0);

    let transform = TransformationController::new();
    let mut t = show(
        PAGE,
        PAGE,
        scene(
            photo(&transform)
                .max_scale(2.0)
                .boundary_margin(EdgeInsets::all(f64::INFINITY)),
        ),
    );
    let (left, right) = fingers();
    left.press(&mut t, LogicalPoint::new(130.0, 150.0));
    right.press(&mut t, LogicalPoint::new(170.0, 150.0));
    for x in [200.0, 230.0, 270.0] {
        right.move_to(&mut t, LogicalPoint::new(x, 150.0));
    }
    assert!(scale_of(&transform) > 2.05, "{}", scale_of(&transform));
    transform.set_value(written);
    right.move_to(&mut t, LogicalPoint::new(271.0, 150.0));
    let scale = scale_of(&transform);
    assert!((1.5..1.53).contains(&scale), "one pixel further: {scale}");
    left.release(&mut t);
    right.release(&mut t);
    t.settle();
    t.finish();

    // At its left edge a photo that is held goes on past it.
    let transform = TransformationController::with_value(
        Matrix4::translation(-20.0, 0.0, 0.0) * Matrix4::scaling(2.0, 2.0, 1.0),
    );
    let mut t = show(PAGE, PAGE, scene(photo(&transform)));
    let finger = HeldPointer::touch();
    finger.press(&mut t, LogicalPoint::new(60.0, 150.0));
    for x in [80.0, 100.0, 140.0, 200.0] {
        finger.move_to(&mut t, LogicalPoint::new(x, 150.0));
    }
    let (pulled, _, _) = transform.value().translation_component();
    assert!(pulled > 20.0, "past the edge by {pulled}");
    transform.set_value(written);
    finger.move_to(&mut t, LogicalPoint::new(201.0, 150.0));
    let (x, _, _) = transform.value().translation_component();
    assert!(x < 2.0, "one pixel further: {x}");
    finger.release(&mut t);
    t.settle();
    t.finish();
}

/// What the application writes stands also when the finger only lets go, and while what it had
/// pulled past the bounds comes back.
///
/// Red-check: a release that takes the stretch as it was brings the old pull back.
///
/// ```diff
/// src/scroll/scene_gestures/mounted.rs
///      pub(super) fn stretch(&self) -> SceneStretch {
/// -        let _ = self.base();
/// ```
///
/// A run that comes back whatever was written does too.
///
/// ```diff
/// src/scroll/scene_gestures/controller.rs
///          self.hand_over(|| {
/// -            self.retire();
///              self.move_to(place);
/// ```
#[test]
pub(crate) fn a_place_written_past_the_bounds_stands_when_the_finger_lets_go() {
    let written = Matrix4::scaling(1.5, 1.5, 1.0);
    for lets_go_first in [false, true] {
        let transform = TransformationController::with_value(
            Matrix4::translation(-20.0, 0.0, 0.0) * Matrix4::scaling(2.0, 2.0, 1.0),
        );
        let mut t = show(PAGE, PAGE, scene(photo(&transform)));
        let finger = HeldPointer::touch();
        finger.press(&mut t, LogicalPoint::new(60.0, 150.0));
        for x in [80.0, 100.0, 140.0, 200.0] {
            finger.move_to(&mut t, LogicalPoint::new(x, 150.0));
        }
        t.pump_for(Duration::from_millis(300));
        let past = |transform: &TransformationController| {
            let (x, _, _) = transform.value().translation_component();
            assert!(x > 1.0, "past the edge by {x}");
        };
        past(&transform);
        if lets_go_first {
            finger.release(&mut t);
            t.pump_for(Duration::from_millis(16));
            past(&transform);
            transform.set_value(written);
        } else {
            transform.set_value(written);
            finger.release(&mut t);
        }
        for frame in 0..12 {
            t.pump_for(Duration::from_millis(16));
            assert_eq!(
                transform.value(),
                written,
                "frame {frame}, let go first: {lets_go_first}"
            );
        }
        t.settle();
        t.finish();
    }
}
