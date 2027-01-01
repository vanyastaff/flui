//! `Positioned` parent-data parity — a `Positioned` child contributes a
//! `StackParentData` (edge insets + explicit size) that `RenderStack` reads to
//! place and stretch the child. Proves the ParentDataView seam for the Stack
//! family end-to-end (offsets and resolved sizes).

use crate::common::boxes_under_fixture;
use flui_foundation::TextDirection;
use flui_foundation::geometry::{Offset, Rect, Size};
use flui_objects::RenderStack;
use flui_painting::paint::Clip;
use flui_rendering::layout::Mounted;
use flui_testing::fixture::Constrain;
use flui_testing::scenario::Tester;
use flui_view::{IntoView, ViewExt};
use flui_widgets::{Directionality, IndexedStack, Positioned, SizedBox, Stack};

/// `view` laid out at exactly 200 × 200.
fn mount_square(view: impl IntoView) -> Tester {
    Tester::mount(Constrain::tight(Size::new(200.0, 200.0)).child(view))
}

/// The stack's one child: its size and offset.
fn only_child(t: &mut Tester) -> (Option<Size>, Offset) {
    let [child] = boxes_under_fixture(t)[..] else {
        panic!("the stack holds one child");
    };
    (child.size, child.offset)
}

#[test]
fn positioned_places_child_at_explicit_edges() {
    // A 200×200 stack with a 50×50 child pinned 10 from the left, 20 from top.
    let mut t = mount_square(Stack::new((Positioned::new(SizedBox::new(50.0, 50.0))
        .left(10.0)
        .top(20.0),)));

    let stack = t.frame().only::<Mounted<RenderStack>>().expect("one stack");
    assert_eq!(stack.size, Some(Size::new(200.0, 200.0)));
    assert_eq!(
        only_child(&mut t),
        (Some(Size::new(50.0, 50.0)), Offset::new(10.0, 20.0))
    );
    t.finish();
}

/// `Positioned::directional`'s `start`/`end` resolve against the ambient `Directionality`:
/// `start` is the left edge in LTR and the right edge in RTL.
#[test]
fn positioned_start_resolves_against_directionality() {
    let child = || {
        Positioned::directional(SizedBox::new(50.0, 50.0))
            .start(10.0)
            .top(20.0)
    };

    for (direction, x, case) in [
        (TextDirection::Ltr, 10.0, "start = left in LTR"),
        (
            TextDirection::Rtl,
            140.0,
            "start = right in RTL: 200 - 10 - 50",
        ),
    ] {
        let mut t = mount_square(Directionality::new(direction, Stack::new((child(),))));
        assert_eq!(only_child(&mut t).1, Offset::new(x, 20.0), "{case}");
        t.finish();
    }
}

/// Each option of `Stack`, `IndexedStack` and `Positioned` reaches its render
/// object: a 40×20 child moves or resizes as that option's rule says (the rules
/// are the `stack_*` tables of `flui-objects`' render-object harness). The fit
/// rows lay the stack out under `[50, 200] × [40, 150]`, where loose, expand
/// and passthrough each give the child a different size.
#[test]
fn stack_options_reach_the_render_stack() {
    use flui_objects::StackFit;
    use flui_painting::Alignment;
    use flui_rendering::constraints::BoxConstraints;
    use flui_widgets::IndexedStack;

    fn square(view: impl IntoView) -> Constrain {
        Constrain::tight(Size::new(200.0, 200.0)).child(view)
    }
    fn between(view: impl IntoView) -> Constrain {
        Constrain::new(BoxConstraints::new(50.0, 200.0, 40.0, 150.0)).child(view)
    }
    let leaf = || SizedBox::new(40.0, 20.0);
    /// A case: its name, the mounted stack, and the child's expected size and offset.
    type Case = (&'static str, Constrain, (Option<Size>, Offset));
    let rows: Vec<Case> = vec![
        // (200 − 40, 200 − 20)
        (
            "stack alignment",
            square(Stack::new((leaf(),)).alignment(Alignment::BOTTOM_RIGHT)),
            (Some(Size::new(40.0, 20.0)), Offset::new(160.0, 180.0)),
        ),
        // the child is held to the minimum 50×40
        (
            "stack fit passthrough",
            between(Stack::new((leaf(),)).fit(StackFit::Passthrough)),
            (Some(Size::new(50.0, 40.0)), Offset::new(0.0, 0.0)),
        ),
        (
            "stack fit expand",
            between(Stack::new((leaf(),)).fit(StackFit::Expand)),
            (Some(Size::new(200.0, 150.0)), Offset::new(0.0, 0.0)),
        ),
        (
            "stack fit loose",
            between(Stack::new((leaf(),)).fit(StackFit::Loose)),
            (Some(Size::new(40.0, 20.0)), Offset::new(0.0, 0.0)),
        ),
        (
            "indexed stack alignment",
            square(
                IndexedStack::new((leaf(),))
                    .index(Some(0))
                    .alignment(Alignment::BOTTOM_RIGHT),
            ),
            (Some(Size::new(40.0, 20.0)), Offset::new(160.0, 180.0)),
        ),
        (
            "indexed stack fit expand",
            between(
                IndexedStack::new((leaf(),))
                    .index(Some(0))
                    .fit(StackFit::Expand),
            ),
            (Some(Size::new(200.0, 150.0)), Offset::new(0.0, 0.0)),
        ),
        // 200 − 10 − 40, 200 − 30 − 20
        (
            "positioned right and bottom",
            square(Stack::new((Positioned::new(leaf())
                .right(10.0)
                .bottom(30.0),))),
            (Some(Size::new(40.0, 20.0)), Offset::new(150.0, 150.0)),
        ),
        (
            "positioned width and height",
            square(Stack::new((Positioned::new(leaf())
                .left(10.0)
                .top(20.0)
                .width(70.0)
                .height(60.0),))),
            (Some(Size::new(70.0, 60.0)), Offset::new(10.0, 20.0)),
        ),
        // 200 − 10 − 30 wide
        (
            "positioned left and right",
            square(Stack::new(
                (Positioned::new(leaf()).left(10.0).right(30.0),),
            )),
            (Some(Size::new(160.0, 20.0)), Offset::new(10.0, 0.0)),
        ),
    ];
    let mut failures = Vec::new();
    for (case, fixture, expected) in rows {
        let mut t = Tester::mount(fixture);
        let actual = only_child(&mut t);
        if actual != expected {
            failures.push(format!("{case}: {actual:?}, expected {expected:?}"));
        }
        t.finish();
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));

    // The index reaches the render object, which shows only that child.
    let shown = |index| {
        let mut t = Tester::mount(square(
            IndexedStack::new((SizedBox::new(40.0, 20.0), SizedBox::new(60.0, 30.0)))
                .index(Some(index)),
        ));
        let indexes = t
            .frame()
            .read_all::<Mounted<flui_objects::RenderIndexedStack>, Option<usize>>(|node| {
                node.configuration().index()
            });
        t.finish();
        indexes
            .into_iter()
            .map(|(_, index)| index)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        shown(1),
        [Some(1)],
        "IndexedStack::index reaches the render object"
    );
    assert_eq!(
        shown(0),
        [Some(0)],
        "IndexedStack::index reaches the render object"
    );
}

/// Every clip in the scene of `stack`, laid out at 200×200.
fn stack_clips(stack: impl IntoView) -> Vec<(Clip, Rect)> {
    let mut t = mount_square(stack);
    let clips = t.frame().clip_rects();
    t.finish();
    clips
}

/// A 40×40 child of a 200×200 stack at `(left, top)`.
fn placed((left, top): (f64, f64)) -> Positioned {
    Positioned::new(SizedBox::new(40.0, 40.0))
        .left(left)
        .top(top)
}

/// Wholly past the right edge, across it, and across the left one.
const OVERFLOWING: [(f64, f64); 3] = [(220.0, 0.0), (180.0, 10.0), (-10.0, 10.0)];

/// The stack's own 200×200 box.
const OWN_BOX: Rect = Rect::new(0.0, 0.0, 200.0, 200.0);

/// `Stack` and `IndexedStack` clip a child that overflows them to their own box, with a hard edge
/// unless another behavior is asked for, and not at all with `Clip::None`.
#[test]
fn a_stack_clips_overflow_to_its_own_box_as_asked() {
    for at in OVERFLOWING {
        let indexed = || IndexedStack::new(vec![placed(at).boxed()]);
        let stack = || Stack::new((placed(at),));
        for (clips, expected) in [
            (stack_clips(stack()), Some(Clip::HardEdge)),
            (stack_clips(indexed()), Some(Clip::HardEdge)),
            (
                stack_clips(stack().clip_behavior(Clip::AntiAlias)),
                Some(Clip::AntiAlias),
            ),
            (
                stack_clips(indexed().clip_behavior(Clip::AntiAlias)),
                Some(Clip::AntiAlias),
            ),
            (stack_clips(stack().clip_behavior(Clip::None)), None),
            (stack_clips(indexed().clip_behavior(Clip::None)), None),
        ] {
            let expected: Vec<_> = expected.map(|clip| (clip, OWN_BOX)).into_iter().collect();
            assert_eq!(clips, expected, "a child at {at:?}");
        }
    }
}

/// A rebuild that changes the clip reaches the scene and leaves the child where it was, which a
/// stack whose child fits shows with no clip at all.
#[test]
fn a_rebuild_changes_how_a_stack_clips_and_not_where_its_child_is() {
    for (at, overflows) in [(OVERFLOWING[1], true), ((80.0, 80.0), false)] {
        let view = |clip| {
            Constrain::tight(Size::new(200.0, 200.0))
                .child(Stack::new((placed(at),)).clip_behavior(clip))
        };
        let mut t = Tester::mount(view(Clip::None));
        for clip in [
            Clip::None,
            Clip::HardEdge,
            Clip::AntiAlias,
            Clip::None,
            Clip::AntiAlias,
        ] {
            t.replace_root(view(clip));
            let expected: Vec<_> = (overflows && clip != Clip::None)
                .then_some((clip, OWN_BOX))
                .into_iter()
                .collect();
            assert_eq!(t.frame().clip_rects(), expected, "{clip:?} at {at:?}");
            assert_eq!(only_child(&mut t).1, Offset::new(at.0, at.1), "{clip:?}");
        }
        t.finish();
    }
}

/// A pointer outside the stack reaches nothing of it, even where `Clip::None` shows a child there.
#[test]
fn a_pointer_outside_a_stack_reaches_no_child_it_shows_there() {
    use flui_testing::scenario::LogicalPoint;
    use flui_testing::scenario::gesture::tap_at;
    use flui_widgets::Listener;
    use std::cell::Cell;
    use std::rc::Rc;

    let heard = Rc::new(Cell::new(0));
    let hears = Rc::clone(&heard);
    let child = Listener::new()
        .behavior(flui_interaction::pointer::HitTestBehavior::Opaque)
        .on_pointer_down(move |_, _| hears.set(hears.get() + 1))
        .child(SizedBox::new(80.0, 40.0));
    let mut t = mount_square(
        Stack::new((Positioned::new(child).left(180.0).top(0.0),)).clip_behavior(Clip::None),
    );
    t.perform(&tap_at(LogicalPoint::new(230.0, 20.0)));
    assert_eq!(heard.get(), 0, "the part past the stack's edge");
    t.perform(&tap_at(LogicalPoint::new(190.0, 20.0)));
    assert_eq!(heard.get(), 1, "the part inside it");
    t.finish();
}

/// An indexed stack is heard only through the child it shows, and switching the index
/// switches what is heard.
#[test]
fn an_indexed_stack_is_heard_only_through_its_shown_child() {
    use flui_testing::scenario::find;
    use flui_testing::scenario::matcher::{exists, gone};
    use flui_view::ViewExt;
    use flui_widgets::{IndexedStack, Semantics};
    let stack = |index| {
        Constrain::tight(Size::new(100.0, 100.0)).child(
            IndexedStack::new(vec![
                Semantics::new()
                    .label("first")
                    .child(SizedBox::new(20.0, 20.0))
                    .boxed(),
                Semantics::new()
                    .label("second")
                    .child(SizedBox::new(20.0, 20.0))
                    .boxed(),
            ])
            .index(Some(index)),
        )
    };
    let mut t = Tester::mount(stack(0));
    t.expect(&find::text("first"), exists());
    t.expect(&find::text("second"), gone());

    t.replace_root(stack(1));
    t.expect(&find::text("second"), exists());
    t.expect(&find::text("first"), gone());
    t.finish();
}
