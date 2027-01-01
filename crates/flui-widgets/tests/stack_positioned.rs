//! `Positioned` parent-data parity — a `Positioned` child contributes a
//! `StackParentData` (edge insets + explicit size) that `RenderStack` reads to
//! place and stretch the child. Proves the ParentDataView seam for the Stack
//! family end-to-end (offsets and resolved sizes).

use crate::common::{boxes_under_fixture, lay_out, offset, size, tight};
use flui_foundation::TextDirection;
use flui_foundation::geometry::{Offset, Size};
use flui_objects::RenderStack;
use flui_rendering::layout::Mounted;
use flui_testing::fixture::Constrain;
use flui_testing::scenario::Tester;
use flui_view::IntoView;
use flui_widgets::{Directionality, Positioned, SizedBox, Stack};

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
pub(crate) fn positioned_places_child_at_explicit_edges() {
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
pub(crate) fn positioned_start_resolves_against_directionality() {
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
pub(crate) fn stack_options_reach_the_render_stack() {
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
            (Some(size(40.0, 20.0)), offset(160.0, 180.0)),
        ),
        // the child is held to the minimum 50×40
        (
            "stack fit passthrough",
            between(Stack::new((leaf(),)).fit(StackFit::Passthrough)),
            (Some(size(50.0, 40.0)), offset(0.0, 0.0)),
        ),
        (
            "stack fit expand",
            between(Stack::new((leaf(),)).fit(StackFit::Expand)),
            (Some(size(200.0, 150.0)), offset(0.0, 0.0)),
        ),
        (
            "stack fit loose",
            between(Stack::new((leaf(),)).fit(StackFit::Loose)),
            (Some(size(40.0, 20.0)), offset(0.0, 0.0)),
        ),
        (
            "indexed stack alignment",
            square(
                IndexedStack::new((leaf(),))
                    .index(Some(0))
                    .alignment(Alignment::BOTTOM_RIGHT),
            ),
            (Some(size(40.0, 20.0)), offset(160.0, 180.0)),
        ),
        (
            "indexed stack fit expand",
            between(
                IndexedStack::new((leaf(),))
                    .index(Some(0))
                    .fit(StackFit::Expand),
            ),
            (Some(size(200.0, 150.0)), offset(0.0, 0.0)),
        ),
        // 200 − 10 − 40, 200 − 30 − 20
        (
            "positioned right and bottom",
            square(Stack::new((Positioned::new(leaf())
                .right(10.0)
                .bottom(30.0),))),
            (Some(size(40.0, 20.0)), offset(150.0, 150.0)),
        ),
        (
            "positioned width and height",
            square(Stack::new((Positioned::new(leaf())
                .left(10.0)
                .top(20.0)
                .width(70.0)
                .height(60.0),))),
            (Some(size(70.0, 60.0)), offset(10.0, 20.0)),
        ),
        // 200 − 10 − 30 wide
        (
            "positioned left and right",
            square(Stack::new(
                (Positioned::new(leaf()).left(10.0).right(30.0),),
            )),
            (Some(size(160.0, 20.0)), offset(10.0, 0.0)),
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

/// `Stack` and `IndexedStack` clip the paint of a positioned child that
/// overflows them to their own box, with the behavior asked for (`HardEdge`
/// by default), and let it paint outside with `Clip::None`, at creation and on
/// every rebuild. A child inside the box is not clipped, and the child keeps
/// its layout either way. A pointer outside the stack reaches nothing, even
/// with `Clip::None`.
///
/// It stays on the widget harness: a frame's layer outline names each layer's kind, not a
/// clip's behavior or rect, and the tester has no hit test at a point.
#[test]
pub(crate) fn a_stack_clips_overflow_unless_its_clip_behavior_is_none() {
    use crate::common::LaidOut;
    use flui_foundation::geometry::{Offset, Point, Rect};
    use flui_interaction::events::PointerKind;
    use flui_layer::Layer;
    use flui_painting::paint::Clip;
    use flui_view::ViewExt;
    use flui_widgets::IndexedStack;

    /// The clip layers that clip: each one's behavior and rect.
    fn clips(laid: &LaidOut) -> Vec<(Clip, Rect<f64>)> {
        laid.layer_tree().map_or_else(Vec::new, |tree| {
            tree.iter()
                .filter_map(|(_, node)| match node.layer() {
                    Layer::ClipRect(clip) if clip.clip_behavior() != Clip::None => {
                        Some((clip.clip_behavior(), clip.clip_rect()))
                    }
                    _ => None,
                })
                .collect()
        })
    }
    let own_box = Rect::from_origin_size(Point::ZERO, size(200.0, 200.0));
    // A 40×40 positioned child of a 200×200 stack at `(left, top)`.
    let at = |left: f64, top: f64| {
        Positioned::new(SizedBox::new(40.0, 40.0))
            .left(left)
            .top(top)
    };
    // (child position, overflows). `None` as a clip builds the widget with
    // its default, `Clip::HardEdge`.
    let positions = [
        ((220.0, 0.0), true),  // wholly past the right edge
        ((180.0, 10.0), true), // straddling the right edge
        ((-10.0, 10.0), true), // a negative offset past the left edge
        ((80.0, 80.0), false), // inside the box
    ];
    let sequence = [
        Some(Clip::None),
        None,
        Some(Clip::None),
        Some(Clip::AntiAlias),
    ];
    let expected = |clip: Option<Clip>, overflows: bool| match clip {
        Some(Clip::None) => vec![],
        _ if !overflows => vec![],
        clip => vec![(clip.unwrap_or(Clip::HardEdge), own_box)],
    };

    for ((left, top), overflows) in positions {
        let stack = |clip: Option<Clip>| {
            let stack = Stack::new((at(left, top),));
            match clip {
                Some(clip) => stack.clip_behavior(clip),
                None => stack,
            }
        };
        let indexed = |clip: Option<Clip>| {
            let stack = IndexedStack::new(vec![at(left, top).boxed()]);
            match clip {
                Some(clip) => stack.clip_behavior(clip),
                None => stack,
            }
        };
        let mut stacked = lay_out(stack(sequence[0]), tight(200.0, 200.0));
        let mut shown = lay_out(indexed(sequence[0]), tight(200.0, 200.0));
        for (index, &clip) in sequence.iter().enumerate() {
            if index > 0 {
                stacked.pump_widget(stack(clip));
                shown.pump_widget(indexed(clip));
            }
            for (name, laid) in [("Stack", &stacked), ("IndexedStack", &shown)] {
                let case = format!("{name} with {clip:?}, child at ({left}, {top})");
                assert_eq!(clips(laid), expected(clip, overflows), "{case}");
                let child = laid.only_child(laid.root());
                assert_eq!(laid.offset(child), offset(left, top), "{case}");
                assert!(
                    laid.hit_test_pointer(Offset::new(230.0, 20.0), PointerKind::Mouse)
                        .path()
                        .is_empty(),
                    "{case}: a pointer outside the stack reaches nothing"
                );
            }
        }
    }
}

/// An indexed stack is heard only through the child it shows, and switching the index
/// switches what is heard.
#[test]
pub(crate) fn an_indexed_stack_is_heard_only_through_its_shown_child() {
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
