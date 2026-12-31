//! What each recognizer says it takes, which an audit asks another way for (ADR-0596 §1).

use std::rc::Rc;

use flui_foundation::PointerGestures;
use flui_foundation::geometry::Axis;
use flui_interaction::gesture::{
    DoubleTapGestureRecognizer, DragAxis, DragGestureRecognizer, ForcePressGestureRecognizer,
    GestureArena, GestureRecognizer, HoldGestureRecognizer, LongPressGestureRecognizer,
    MultiDragAxis, MultiDragGestureRecognizer, MultiTapCount, MultiTapGestureRecognizer,
    PhysicalEdge, ScaleGestureRecognizer, SwipeGestureRecognizer, SwipeStart,
    TapAndDragGestureRecognizer, TapGestureRecognizer,
};

/// A press alone is no gesture another way is asked for, nor is a contact held down; a drag names its axis, and a tap
/// the secondary button once it listens to it.
#[test]
fn every_recognizer_names_the_gestures_it_takes() {
    use PointerGestures as Taken;

    let arena = GestureArena::new();
    let drag = |axis| DragGestureRecognizer::builder(arena.clone(), axis).build();
    let each = |axis| MultiDragGestureRecognizer::builder(arena.clone(), axis).build();
    let swipe = |start| SwipeGestureRecognizer::builder(arena.clone(), start).build();
    let rows: [(&str, Rc<dyn GestureRecognizer>, Taken); 17] = [
        (
            "a tap",
            TapGestureRecognizer::builder(arena.clone())
                .on_tap(|_| {})
                .build(),
            Taken::NONE,
        ),
        (
            "a tap of either button",
            TapGestureRecognizer::builder(arena.clone())
                .on_tap(|_| {})
                .on_secondary_tap(|_| {})
                .build(),
            Taken::SECONDARY_TAP,
        ),
        (
            "a double tap",
            DoubleTapGestureRecognizer::builder(arena.clone()).build(),
            Taken::DOUBLE_TAP,
        ),
        (
            "a tap of two fingers",
            MultiTapGestureRecognizer::builder(arena.clone(), MultiTapCount::TWO).build(),
            Taken::MULTIPOINT,
        ),
        (
            "a long press",
            LongPressGestureRecognizer::builder(arena.clone()).build(),
            Taken::LONG_PRESS,
        ),
        (
            "a hold",
            HoldGestureRecognizer::builder(arena.clone()).build(),
            Taken::NONE,
        ),
        (
            "a force press",
            ForcePressGestureRecognizer::builder(arena.clone()).build(),
            Taken::FORCE_PRESS,
        ),
        (
            "a tap and drag",
            TapAndDragGestureRecognizer::builder(arena.clone()).build(),
            Taken::DOUBLE_TAP | Taken::DRAG,
        ),
        (
            "a scale",
            ScaleGestureRecognizer::builder(arena.clone()).build(),
            Taken::MULTIPOINT | Taken::DRAG,
        ),
        (
            "a drag to the side",
            drag(DragAxis::Horizontal),
            Taken::DRAG_X,
        ),
        ("a drag up or down", drag(DragAxis::Vertical), Taken::DRAG_Y),
        ("a drag any way", drag(DragAxis::Free), Taken::DRAG),
        (
            "drags to the side",
            each(MultiDragAxis::Horizontal),
            Taken::DRAG_X,
        ),
        (
            "drags up or down",
            each(MultiDragAxis::Vertical),
            Taken::DRAG_Y,
        ),
        ("drags any way", each(MultiDragAxis::Free), Taken::DRAG),
        (
            "a swipe to the side",
            swipe(SwipeStart::Anywhere(Axis::Horizontal)),
            Taken::DRAG_X,
        ),
        (
            "a swipe from the top",
            swipe(SwipeStart::FromEdge(PhysicalEdge::Top)),
            Taken::DRAG_Y,
        ),
    ];
    for (name, recognizer, taken) in rows {
        assert_eq!(recognizer.gestures(), taken, "{name}");
    }
}
