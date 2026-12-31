//! Rows of `RenderSingleChildViewport`
//! (`crates/flui-objects/src/sliver/viewport/single_child.rs`): the viewport over one box takes
//! that box's size as far as its parent allows, on an unbounded axis too, places it by its scroll
//! direction and offset, publishes what is left to scroll, and clips, hits and publishes to
//! semantics only what its window reaches. The offset subscription it shares with the viewports
//! over slivers is held by the root's `harness_viewport_*` rows, which run over all three.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use flui_foundation::geometry::{Axis, Offset, Point, Rect, Size};
use flui_objects::{
    AspectRatioFactor, RenderAlign, RenderAspectRatio, RenderColoredBox, RenderConstrainedBox,
    RenderFlex, RenderPadding, RenderSemanticsAnnotations, RenderSingleChildViewport, RenderWrap,
};
use flui_painting::Alignment;
use flui_painting::styling::Color;
use flui_rendering::constraints::{AxisDirection, BoxConstraints};
use flui_rendering::layout::Mounted;
use flui_rendering::testing::{
    BoxQueryRun, FrameRun, LayoutRun, Probe, RenderTester, TreeNode, box_node, inspect,
    update_render_object,
};
use flui_rendering::traits::RenderBox as _;
use flui_rendering::view::{OffsetWriteCause, ScrollPosition, ViewportOffset as _};

use super::{PanicAfterNBoxLayouts, annotated, announced_labels, labelled};

const DIRECTIONS: [AxisDirection; 4] = [
    AxisDirection::TopToBottom,
    AxisDirection::BottomToTop,
    AxisDirection::LeftToRight,
    AxisDirection::RightToLeft,
];

/// A viewport scrolling in `direction` by `position` over `content`, labelled `viewport`.
fn viewport(direction: AxisDirection, position: &ScrollPosition, content: TreeNode) -> TreeNode {
    box_node(RenderSingleChildViewport::with_offset(
        direction,
        position.clone(),
    ))
    .label("viewport")
    .child(content)
}

/// A red box of `width` by `height`, labelled `content`.
fn content(width: f64, height: f64) -> TreeNode {
    box_node(RenderColoredBox::red(width, height)).label("content")
}

/// The viewport takes its child's size within its parent's constraints. On an axis the parent
/// leaves unbounded, along the scroll axis or across it, that is the child's extent; the child is
/// laid out unbounded along the scroll axis whatever the viewport is given there, and the offset
/// is told what does not fit.
pub(super) fn harness_single_child_viewport_takes_the_size_of_its_child() {
    use AxisDirection::{LeftToRight, TopToBottom};
    const UNBOUNDED: f64 = f64::INFINITY;

    struct Case {
        what: &'static str,
        direction: AxisDirection,
        constraints: BoxConstraints,
        size: Size,
        content: Size,
        left_to_scroll: f64,
    }
    // The content asks for 300 by 40 along x, 40 by 300 along y.
    let cases = [
        Case {
            what: "a horizontal view as the row of a vertical list",
            direction: LeftToRight,
            constraints: BoxConstraints::new(200.0, 200.0, 0.0, UNBOUNDED),
            size: Size::new(200.0, 40.0),
            content: Size::new(300.0, 40.0),
            left_to_scroll: 100.0,
        },
        Case {
            what: "a vertical view as the column of a horizontal list",
            direction: TopToBottom,
            constraints: BoxConstraints::new(0.0, UNBOUNDED, 200.0, 200.0),
            size: Size::new(40.0, 200.0),
            content: Size::new(40.0, 300.0),
            left_to_scroll: 100.0,
        },
        Case {
            what: "a vertical view as the row of a vertical list",
            direction: TopToBottom,
            constraints: BoxConstraints::new(200.0, 200.0, 0.0, UNBOUNDED),
            size: Size::new(200.0, 300.0),
            content: Size::new(200.0, 300.0),
            left_to_scroll: 0.0,
        },
        Case {
            what: "a view with both axes unbounded",
            direction: LeftToRight,
            constraints: BoxConstraints::new(0.0, UNBOUNDED, 0.0, UNBOUNDED),
            size: Size::new(300.0, 40.0),
            content: Size::new(300.0, 40.0),
            left_to_scroll: 0.0,
        },
        Case {
            what: "a view under a loose window",
            direction: LeftToRight,
            constraints: BoxConstraints::new(0.0, 200.0, 0.0, 100.0),
            size: Size::new(200.0, 40.0),
            content: Size::new(300.0, 40.0),
            left_to_scroll: 100.0,
        },
        Case {
            what: "a view under tight constraints",
            direction: LeftToRight,
            constraints: BoxConstraints::tight(Size::new(400.0, 100.0)),
            size: Size::new(400.0, 100.0),
            content: Size::new(300.0, 100.0),
            left_to_scroll: 0.0,
        },
    ];
    for case in cases {
        let what = case.what;
        let (width, height) = match case.direction {
            LeftToRight => (300.0, 40.0),
            _ => (40.0, 300.0),
        };
        let position = ScrollPosition::fixed(0.0);
        let mut run =
            RenderTester::mount(viewport(case.direction, &position, content(width, height)))
                .with_constraints(case.constraints)
                .run_layout();
        let root = run.root();
        assert_eq!(run.box_geometry(root), case.size, "{what}");
        assert_eq!(
            run.box_geometry(run.id("content")),
            case.content,
            "{what}: the content's own size"
        );
        assert_eq!(
            position.max_scroll_extent(),
            case.left_to_scroll,
            "{what}: what is left to scroll"
        );
        assert_eq!(
            run.dry_layout(root, case.constraints),
            case.size,
            "{what}: the dry layout is the size the layout takes"
        );
    }

    let constraints = BoxConstraints::new(20.0, 200.0, 10.0, UNBOUNDED);
    let mut run = RenderTester::mount(box_node(RenderSingleChildViewport::new(TopToBottom)))
        .with_constraints(constraints)
        .run_layout();
    let root = run.root();
    let least = Size::new(20.0, 10.0);
    assert_eq!(
        (run.box_geometry(root), run.dry_layout(root, constraints)),
        (least, least),
        "a viewport with no child takes the least its parent allows"
    );
    assert_eq!(
        [
            run.min_intrinsic_width(root, 50.0),
            run.max_intrinsic_width(root, 50.0),
            run.min_intrinsic_height(root, 50.0),
            run.max_intrinsic_height(root, 50.0),
        ],
        [0.0; 4],
        "and asks for no extent"
    );
}

/// Where the content of [`scrolled`] stands when it is scrolled by `pixels`: a reverse axis
/// starts with its far edge at the viewport's.
fn place(direction: AxisDirection, pixels: f64) -> Offset {
    match direction {
        AxisDirection::TopToBottom => Offset::new(0.0, -pixels),
        AxisDirection::BottomToTop => Offset::new(0.0, pixels - 200.0),
        AxisDirection::LeftToRight => Offset::new(-pixels, 0.0),
        AxisDirection::RightToLeft => Offset::new(pixels - 200.0, 0.0),
    }
}

/// A 100 by 100 window at (10, 10) of a 120 by 120 root, over content 300 long along the scroll
/// axis and 100 across it. The padding around the window is hit too, so only the viewport keeps
/// a point there from its content.
fn scrolled(direction: AxisDirection, position: &ScrollPosition) -> FrameRun {
    let content = match direction {
        AxisDirection::TopToBottom | AxisDirection::BottomToTop => content(100.0, 300.0),
        AxisDirection::LeftToRight | AxisDirection::RightToLeft => content(300.0, 100.0),
    };
    RenderTester::mount(
        box_node(Mounted::new(RenderPadding::all(10.0)))
            .child(viewport(direction, position, content)),
    )
    .with_size(Size::new(120.0, 120.0))
    .run_frame()
}

/// The window of [`scrolled`] in the space its viewport paints in.
fn window() -> Rect {
    Rect::from_xywh(0.0, 0.0, 100.0, 100.0)
}

/// The rectangles the frame clips to.
fn clips(run: &FrameRun) -> Vec<Rect> {
    run.layer_tree().map_or_default(inspect::clip_rects)
}

/// The content stands at its offset in each direction, follows a write of the position without
/// being laid out again, and is painted clipped to the window and hit only inside it.
pub(super) fn harness_single_child_viewport_scrolls_its_child() {
    for direction in DIRECTIONS {
        let (position, writer) = ScrollPosition::with_writer(0.0);
        let mut run = scrolled(direction, &position);
        let content = run.id("content");
        assert_eq!(run.offset(content), place(direction, 0.0), "{direction:?}");

        let laid_out = run.owner().counters().nodes_laid_out;
        writer.set_pixels(30.0, OffsetWriteCause::Programmatic);
        run.pump();
        assert_eq!(
            run.offset(content),
            place(direction, 30.0),
            "{direction:?}: a write of the position moves the content in the next frame"
        );
        assert_eq!(
            run.owner().counters().nodes_laid_out - laid_out,
            1,
            "{direction:?}: a scroll lays out the viewport and not its content"
        );

        let drawn = run.draw_list();
        assert_eq!(
            clips(&run),
            [window()],
            "{direction:?}: the content is clipped to the window"
        );
        let at = place(direction, 30.0) + Offset::new(10.0, 10.0);
        let size = run.box_geometry(content);
        assert_eq!(
            drawn.rects_of(Color::RED),
            [Rect::from_xywh(at.dx, at.dy, size.width, size.height)],
            "{direction:?}: the content is painted where it was scrolled to"
        );
        assert!(
            run.hit(60.0, 60.0).contains(&content),
            "{direction:?}: the content is hit inside the window"
        );
        for (x, y) in [(5.0, 60.0), (115.0, 60.0), (60.0, 5.0), (60.0, 115.0)] {
            assert!(
                !run.hit(x, y).contains(&content),
                "{direction:?}: the content is not hit outside the window, at ({x}, {y})"
            );
        }
    }
}

/// A new direction places the content along the new axis, and an equal one asks for nothing.
pub(super) fn harness_single_child_viewport_turns_with_its_direction() {
    let position = ScrollPosition::fixed(30.0);
    let mut run = scrolled(AxisDirection::TopToBottom, &position);
    let (viewport, content) = (run.id("viewport"), run.id("content"));
    let turn = |run: &mut FrameRun, direction: AxisDirection| {
        update_render_object::<RenderSingleChildViewport>(run.owner_mut(), viewport, |object| {
            object.set_axis_direction(direction)
        });
        run.pump().painted
    };
    assert!(!turn(&mut run, AxisDirection::TopToBottom));
    assert!(turn(&mut run, AxisDirection::BottomToTop));
    assert_eq!(
        run.offset(content),
        place(AxisDirection::BottomToTop, 30.0),
        "the content is measured from the far edge"
    );
}

/// Content that fits is not clipped, and content that shrinks under the offset takes the offset
/// back with it.
pub(super) fn harness_single_child_viewport_follows_the_size_of_its_content() {
    let position = ScrollPosition::fixed(150.0);
    let mut run = scrolled(AxisDirection::TopToBottom, &position);
    assert_eq!(
        (position.pixels(), position.max_scroll_extent()),
        (150.0, 200.0)
    );

    let content = run.id("content");
    let resize = |run: &mut FrameRun, height: f64| {
        run.update::<RenderColoredBox>(content, |object| {
            *object = RenderColoredBox::red(100.0, height);
        });
        run.pump();
    };
    resize(&mut run, 180.0);
    assert_eq!(
        (position.pixels(), position.max_scroll_extent()),
        (80.0, 80.0),
        "the offset is no further than the content reaches"
    );
    assert_eq!(run.offset(content), Offset::new(0.0, -80.0));
    assert_eq!(clips(&run), [window()]);

    resize(&mut run, 100.0);
    assert_eq!(
        (position.pixels(), position.max_scroll_extent()),
        (0.0, 0.0)
    );
    assert_eq!(clips(&run), [], "nothing is left to clip");
}

/// A layout over a stand-in for a child whose layout failed keeps the offset and what there is
/// to scroll: the stand-in's extent is not the content's.
pub(super) fn harness_single_child_viewport_keeps_its_offset_over_a_stand_in() {
    let position = ScrollPosition::fixed(150.0);
    let layouts = Arc::new(AtomicUsize::new(0));
    let fragile = box_node(PanicAfterNBoxLayouts {
        size: Size::new(100.0, 300.0),
        layouts: Arc::clone(&layouts),
        healthy_layouts: 1,
    })
    .label("fragile");
    let mut run = RenderTester::mount(viewport(AxisDirection::TopToBottom, &position, fragile))
        .with_size(Size::new(100.0, 100.0))
        .run_layout();
    assert_eq!(
        (position.pixels(), position.max_scroll_extent()),
        (150.0, 200.0)
    );

    let (fragile, viewport) = (run.id("fragile"), run.id("viewport"));
    run.owner_mut().mark_needs_layout(fragile);
    for pass in ["the pass the child fails in", "the pass after it"] {
        run.owner_mut().mark_needs_layout(viewport);
        let _ = run.owner_mut().layout_pass().run_layout();
        assert_eq!(
            (position.pixels(), position.max_scroll_extent()),
            (150.0, 200.0),
            "{pass}"
        );
    }
    assert_eq!(
        layouts.load(Ordering::SeqCst),
        2,
        "precondition: the child failed once and was then served its stand-in"
    );
}

/// A window resized over a stand-in is as large as its constraints say where they leave no choice,
/// and keeps the extent it had where the content decides it; neither moves the offset.
pub(super) fn harness_single_child_viewport_takes_a_given_extent_over_a_stand_in() {
    const NARROWER: f64 = 60.0;
    let tight = |height: f64| BoxConstraints::tight(Size::new(100.0, height));
    let loose = |height: f64| BoxConstraints::loose(Size::new(100.0, height));
    for (what, before, after, extent) in [
        ("a given extent", tight(100.0), tight(NARROWER), NARROWER),
        ("the content's extent", loose(100.0), loose(NARROWER), 100.0),
    ] {
        let position = ScrollPosition::fixed(150.0);
        let layouts = Arc::new(AtomicUsize::new(0));
        let fragile = box_node(PanicAfterNBoxLayouts {
            size: Size::new(100.0, 300.0),
            layouts: Arc::clone(&layouts),
            healthy_layouts: 1,
        })
        .label("fragile");
        let mut run = RenderTester::mount(
            box_node(Mounted::new(RenderAlign::new(Alignment::TOP_LEFT))).child(
                box_node(Mounted::new(RenderConstrainedBox::new(before)))
                    .label("window")
                    .child(viewport(AxisDirection::TopToBottom, &position, fragile)),
            ),
        )
        .with_size(Size::new(100.0, 100.0))
        .run_layout();
        assert_eq!(position.viewport_dimension(), 100.0, "{what}: premise");

        let (fragile, window) = (run.id("fragile"), run.id("window"));
        run.owner_mut().mark_needs_layout(fragile);
        update_render_object::<Mounted<RenderConstrainedBox>>(run.owner_mut(), window, |object| {
            object.update(&mut RenderConstrainedBox::new(after))
        });
        let _ = run.owner_mut().layout_pass().run_layout();
        assert_eq!(
            layouts.load(Ordering::SeqCst),
            2,
            "{what}: premise: the child failed"
        );
        assert_eq!(
            (position.pixels(), position.viewport_dimension()),
            (150.0, extent),
            "{what}"
        );
    }
}

/// A child whose layout failed is drawn at a size this viewport did not see, so the pass over its
/// stand-in clips, though the content of the pass before it fitted.
pub(super) fn harness_single_child_viewport_clips_over_a_stand_in() {
    let fitting = Size::new(100.0, 80.0);
    let layouts = Arc::new(AtomicUsize::new(0));
    let fragile = box_node(PanicAfterNBoxLayouts {
        size: fitting,
        layouts: Arc::clone(&layouts),
        healthy_layouts: 1,
    })
    .label("fragile");
    let window = Size::new(100.0, 100.0);
    let mut run = RenderTester::mount(viewport(
        AxisDirection::TopToBottom,
        &ScrollPosition::fixed(0.0),
        fragile,
    ))
    .with_size(window)
    .run_layout();
    let (fragile, viewport) = (run.id("fragile"), run.id("viewport"));
    let clip = |run: &LayoutRun| {
        run.owner()
            .render_object::<RenderSingleChildViewport>(viewport)
            .expect("the viewport under test")
            .describe_approximate_paint_clip(0, window)
    };
    assert_eq!(clip(&run), None, "content that fits is not clipped");

    run.owner_mut().mark_needs_layout(fragile);
    run.owner_mut().mark_needs_layout(viewport);
    let _ = run.owner_mut().layout_pass().run_layout();
    assert_eq!(
        layouts.load(Ordering::SeqCst),
        2,
        "precondition: the child was laid out again and failed"
    );
    assert_eq!(
        clip(&run),
        Some(Rect::from_origin_size(Point::ZERO, window))
    );
}

/// The child's extent along the scroll axis is asked for with the viewport's extent across it,
/// and its extent across it with none along it, as the layout gives it.
pub(super) fn harness_single_child_viewport_asks_its_child_as_it_lays_it_out() {
    for (direction, width_at_50, height_at_50) in [
        // The ratio answers a bounded extent with twice or half of it, and an unbounded one with
        // its child's.
        (AxisDirection::LeftToRight, 100.0, 30.0),
        (AxisDirection::TopToBottom, 30.0, 25.0),
    ] {
        let position = ScrollPosition::fixed(0.0);
        let ratio = box_node(Mounted::new(RenderAspectRatio::new(
            AspectRatioFactor::new_unchecked(2.0),
        )))
        .child(box_node(RenderColoredBox::red(30.0, 30.0)));
        let mut run = RenderTester::mount(viewport(direction, &position, ratio))
            .with_size(Size::new(100.0, 100.0))
            .run_layout();
        let root = run.root();
        assert_eq!(
            (
                run.min_intrinsic_width(root, 50.0),
                run.max_intrinsic_width(root, 50.0),
            ),
            (width_at_50, width_at_50),
            "{direction:?}: the width at a height of 50"
        );
        assert_eq!(
            (
                run.min_intrinsic_height(root, 50.0),
                run.max_intrinsic_height(root, 50.0),
            ),
            (height_at_50, height_at_50),
            "{direction:?}: the height at a width of 50"
        );
    }
}

/// Content past the edge of the window is published to semantics within the cache extent of a
/// sliver viewport, and dropped beyond it.
pub(super) fn harness_single_child_viewport_publishes_what_its_cache_reaches() {
    let row = |label: &'static str| {
        annotated(
            RenderSemanticsAnnotations::from_configuration(labelled(label)).with_container(true),
        )
        .child(box_node(RenderColoredBox::red(100.0, 100.0)))
    };
    let mut rows = box_node(Mounted::new(RenderFlex::column()));
    for label in ["at 0", "at 100", "at 200", "at 300", "at 400", "at 500"] {
        rows = rows.child(row(label));
    }
    let run = RenderTester::mount(viewport(
        AxisDirection::TopToBottom,
        &ScrollPosition::fixed(0.0),
        rows,
    ))
    .with_size(Size::new(100.0, 100.0))
    .with_semantics_enabled()
    .run_frame();
    let mut announced = announced_labels(&run);
    announced.sort_unstable();
    assert_eq!(
        announced,
        ["at 0", "at 100", "at 200", "at 300"],
        "the window ends at 100 and its cache at 350"
    );
}

/// The inspector shows the direction the viewport scrolls in and the offset type it reads.
pub(super) fn harness_single_child_viewport_describes_its_configuration() {
    let position = ScrollPosition::fixed(30.0);
    let run = scrolled(AxisDirection::LeftToRight, &position);
    let tree = run.render_snapshot();
    let node = tree
        .find_by_kind("RenderSingleChildViewport")
        .unique()
        .expect("one viewport");
    let direction = node.field("axis_direction").expect("described");
    assert_eq!(direction.value.to_string(), "LeftToRight");
    assert_eq!(node.kind_args, [std::any::type_name::<ScrollPosition>()]);
}

/// A child that wraps first is laid out in the room of the viewport, and in its least extent where
/// the room is less by more than a rounding: only then is there something to scroll. Its dry layout
/// and intrinsic extents say the same, on either axis, and a viewport told so while it is mounted
/// lays it out again.
///
/// Red-check: give the child no bound along the scroll axis; give it the room alone, which cuts it
/// at the edge; let a rounding scroll; ask its extent across the axis with no bound; mark no layout.
/// ```diff
/// src/sliver/viewport/single_child.rs
/// -                (min, if is_too_narrow { least } else { max })
/// +                (min, f64::INFINITY)
/// ```
/// ```diff
/// src/sliver/viewport/single_child.rs
/// -                (min, if is_too_narrow { least } else { max })
/// +                (min, max)
/// ```
/// ```diff
/// src/sliver/viewport/single_child.rs
/// -                let is_too_narrow = least > max + FIT_TOLERANCE;
/// +                let is_too_narrow = least > max;
/// ```
/// ```diff
/// src/sliver/viewport/single_child.rs
/// -            Axis::Horizontal if !self.wraps_first => Ok(f64::INFINITY),
/// +            Axis::Horizontal => Ok(f64::INFINITY),
/// ```
/// ```diff
/// src/sliver/viewport/single_child.rs
/// -            Axis::Vertical if !self.wraps_first => Ok(f64::INFINITY),
/// +            Axis::Vertical => Ok(f64::INFINITY),
/// ```
/// ```diff
/// src/sliver/viewport/single_child.rs
/// -        self.wraps_first = wraps_first;
/// -        RenderUpdateImpact::LAYOUT
/// +        self.wraps_first = wraps_first;
/// +        RenderUpdateImpact::NONE
/// ```
pub(super) fn harness_single_child_viewport_wraps_its_child_before_it_scrolls() {
    use AxisDirection::{LeftToRight, RightToLeft, TopToBottom};
    /// `along` the axis of `direction` and `across` it.
    fn sized(direction: AxisDirection, along: f64, across: f64) -> Size {
        match direction {
            LeftToRight | RightToLeft => Size::new(along, across),
            _ => Size::new(across, along),
        }
    }
    // Four boxes 40 along the axis and 10 across it wrap into runs: 160 at the longest, 40 at the
    // least.
    let cases = [
        ("fits in a run", 200.0, (160.0, 10.0), (160.0, 10.0), 0.0),
        ("wraps", 90.0, (80.0, 20.0), (80.0, 20.0), 0.0),
        ("at its least", 30.0, (30.0, 40.0), (40.0, 40.0), 10.0),
        (
            "narrower by a rounding",
            40.0 - 1e-9,
            (40.0 - 1e-9, 40.0),
            (40.0 - 1e-9, 40.0),
            0.0,
        ),
        (
            "without a bound",
            f64::INFINITY,
            (160.0, 10.0),
            (160.0, 10.0),
            0.0,
        ),
    ];
    for direction in [LeftToRight, RightToLeft, TopToBottom] {
        for (what, room, size, content, left_to_scroll) in cases {
            let what = format!("{direction:?}: {what}");
            let axis = direction.axis();
            let mut runs =
                box_node(Mounted::new(RenderWrap::new().with_direction(axis))).label("content");
            for _ in 0..4 {
                let one = sized(direction, 40.0, 10.0);
                runs = runs.child(box_node(RenderColoredBox::red(one.width, one.height)));
            }
            let position = ScrollPosition::fixed(0.0);
            let most = sized(direction, room, f64::INFINITY);
            let constraints = BoxConstraints::new(0.0, most.width, 0.0, most.height);
            let mut run = RenderTester::mount(viewport(direction, &position, runs))
                .with_constraints(constraints)
                .run_frame();
            let root = run.root();
            update_render_object::<RenderSingleChildViewport>(run.owner_mut(), root, |viewport| {
                viewport.set_wraps_first(true)
            });
            run.pump();
            let size = sized(direction, size.0, size.1);
            assert_eq!(run.box_geometry(root), size, "{what}");
            assert_eq!(
                run.box_geometry(run.id("content")),
                sized(direction, content.0, content.1),
                "{what}: the content"
            );
            assert_eq!(position.max_scroll_extent(), left_to_scroll, "{what}");
            assert_eq!(run.dry_layout(root, constraints), size, "{what}: dry");
            let across = if axis == Axis::Horizontal {
                [
                    run.min_intrinsic_height(root, room),
                    run.max_intrinsic_height(root, room),
                ]
            } else {
                [
                    run.min_intrinsic_width(root, room),
                    run.max_intrinsic_width(root, room),
                ]
            };
            let expected = if axis == Axis::Horizontal {
                size.height
            } else {
                size.width
            };
            assert_eq!(across, [expected; 2], "{what}: across the axis");
        }
    }
}
