//! Rows of the headers sized by their children (`sliver/child_sized_header.rs`):
//! `RenderPinnedHeaderSliver`, which pins at its child's extent,
//! `RenderSliverResizingHeader`, which shrinks from a maximum to a minimum
//! extent measured by prototype children, and `RenderSliverFloatingHeader`,
//! which returns on a scroll back, all writing what their layout decided to a
//! `HeaderFrameRecord`; and the group rows over them and the pinned
//! persistent header. The shared row of the resizing header's shown record is
//! in `shown.rs`.

use std::cell::Cell;
use std::rc::Rc;

use flui_animation::AnimationController;

use flui_foundation::RenderId;
use flui_foundation::geometry::{Axis, Point, Rect, Size};
use flui_foundation::inspect::{Fields, Inspect};
use flui_foundation::{Leaf, Single};
use flui_objects::{
    FloatingHeaderSnapConfiguration, FloatingHeaderSnapMode, HeaderFrameRecord, HeaderLayout,
    HeaderPrototypes, RenderAlign, RenderColoredBox, RenderConstrainedBox,
    RenderPinnedHeaderSliver, RenderSemanticsAnnotations, RenderShrinkWrappingViewport,
    RenderSliverCrossAxisGroup, RenderSliverFloatingHeader, RenderSliverFloatingPersistentHeader,
    RenderSliverFloatingPinnedPersistentHeader, RenderSliverMainAxisGroup,
    RenderSliverPinnedPersistentHeader, RenderSliverResizingHeader, RenderSliverToBoxAdapter,
    RenderViewport, SnapAction, SnapCommand,
};
use flui_painting::Alignment;
use flui_painting::paint::Paint;
use flui_painting::styling::Color;
use flui_rendering::constraints::{AxisDirection, BoxConstraints, SliverGeometry};
use flui_rendering::context::{
    BoxIntrinsicsContext, BoxLayoutContext, PaintContext, SliverLayoutContext,
};
use flui_rendering::layout::Mounted;
use flui_rendering::parent_data::{BoxParentData, SliverPhysicalParentData};
use flui_rendering::testing::{
    FrameRun, Probe, RenderTester, TreeNode, box_node, seam, sliver_node,
};
use flui_rendering::traits::{RenderBox, RenderSliver};
use flui_rendering::view::{ScrollDirection, ScrollPosition};
use flui_rendering::{RenderError, RenderResult, RenderUpdateImpact};

use super::{RenderTestBox, annotated, labelled};

const AXES: [AxisDirection; 4] = [
    AxisDirection::TopToBottom,
    AxisDirection::BottomToTop,
    AxisDirection::LeftToRight,
    AxisDirection::RightToLeft,
];

/// The viewport's extent along its axis, and across it.
const MAIN: f64 = 100.0;
const CROSS: f64 = 80.0;

/// A size of `main` along `axis` and `cross` across it.
fn sized(axis: AxisDirection, main: f64, cross: f64) -> Size {
    if axis.axis() == Axis::Vertical {
        Size::new(cross, main)
    } else {
        Size::new(main, cross)
    }
}

/// The physical point `main` from the viewport's leading edge along `axis` and
/// `cross` across it.
fn at(axis: AxisDirection, main: f64, cross: f64) -> Point {
    match axis {
        AxisDirection::TopToBottom => Point::new(cross, main),
        AxisDirection::BottomToTop => Point::new(cross, MAIN - main),
        AxisDirection::LeftToRight => Point::new(main, cross),
        AxisDirection::RightToLeft => Point::new(MAIN - main, cross),
    }
}

/// A viewport along `axis` scrolled to `pixels`, around `slivers`.
fn viewport(
    axis: AxisDirection,
    pixels: f64,
    slivers: impl IntoIterator<Item = TreeNode>,
) -> TreeNode {
    let cross = if axis.axis() == Axis::Vertical {
        AxisDirection::LeftToRight
    } else {
        AxisDirection::TopToBottom
    };
    slivers.into_iter().fold(
        box_node(RenderViewport::with_offset(
            axis,
            cross,
            ScrollPosition::fixed(pixels),
        ))
        .label("viewport"),
        TreeNode::child,
    )
}

/// Mounts `root` in a viewport-sized window along `axis` and runs a frame.
fn frame(axis: AxisDirection, root: TreeNode) -> FrameRun {
    RenderTester::mount(root)
        .with_size(sized(axis, MAIN, CROSS))
        .run_frame()
}

/// Scrolls the viewport labelled `viewport` to `pixels` and runs a frame.
fn scroll_to(run: &mut FrameRun, pixels: f64) {
    let viewport = run.id("viewport");
    run.update::<RenderViewport<ScrollPosition>>(viewport, |viewport| {
        let _impact = viewport.set_offset(ScrollPosition::fixed(pixels));
    });
    run.pump();
}

/// A colored box `main` long along `axis`, labelled `label`.
fn leaf(axis: AxisDirection, main: f64, label: &'static str) -> TreeNode {
    let size = sized(axis, main, CROSS);
    box_node(RenderColoredBox::red(size.width, size.height)).label(label)
}

/// A sliver of a box `main` long, labelled `label`.
fn adapted(axis: AxisDirection, main: f64, label: &'static str) -> TreeNode {
    sliver_node(RenderSliverToBoxAdapter::new()).child(leaf(axis, main, label))
}

/// A pinned header over a child `main` long, labelled `header` and `child`.
fn pinned(axis: AxisDirection, main: f64, frame: &HeaderFrameRecord) -> TreeNode {
    sliver_node(RenderPinnedHeaderSliver::new(frame.clone()))
        .label("header")
        .child(leaf(axis, main, "child"))
}

/// A resizing header whose prototypes measure `min` and `max` and whose child
/// is a box that fills its constraints.
fn resizing(axis: AxisDirection, min: f64, max: f64, frame: &HeaderFrameRecord) -> TreeNode {
    sliver_node(RenderSliverResizingHeader::new(
        frame.clone(),
        HeaderPrototypes {
            min_extent: true,
            max_extent: true,
        },
    ))
    .label("header")
    .child(leaf(axis, 1_000.0, "child"))
    .child(leaf(axis, min, "min"))
    .child(leaf(axis, max, "max"))
}

/// Where the node `id` paints from in the root's coordinates.
fn origin_in_root(run: &FrameRun, id: RenderId) -> Point {
    let mut origin = Point::ZERO;
    let mut node = Some(id);
    while let Some(at) = node {
        let offset = run.offset(at);
        origin = Point::new(origin.x + offset.dx, origin.y + offset.dy);
        node = run.owner().render_tree().parent(at);
    }
    origin
}

/// Whether the point hits the node labelled `label`.
fn hits(run: &FrameRun, label: &str, point: Point) -> bool {
    run.hit(point.x, point.y).contains(&run.id(label))
}

/// The record's layout after a frame.
fn layout_of(frame: &HeaderFrameRecord) -> HeaderLayout {
    frame.layout().expect("the header was laid out")
}

/// A pinned header takes its child's extent as its scroll extent, its maximum
/// paint extent and its scroll obstruction, paints it from the viewport's
/// leading edge at every scroll offset in the four axis directions, gives the
/// space it has left to the sliver after it, and follows its child when the
/// child's size changes while it is pinned. A header with no child takes no
/// space, and one past the viewport takes its child's extent of cache.
#[test]
fn harness_pinned_header_takes_its_extent_from_its_child() {
    for axis in AXES {
        let record = HeaderFrameRecord::new();
        let mut run = frame(
            axis,
            viewport(
                axis,
                0.0,
                [pinned(axis, 30.0, &record), adapted(axis, 500.0, "after")],
            ),
        );
        for pixels in [0.0, 20.0, 200.0] {
            scroll_to(&mut run, pixels);
            let case = format!("{axis:?} at {pixels}");
            let geometry = run.sliver_geometry(run.id("header"));
            assert_eq!(geometry.scroll_extent, 30.0, "{case}");
            assert_eq!(geometry.paint_extent, 30.0, "{case}");
            assert_eq!(geometry.paint_origin, 0.0, "{case}");
            assert_eq!(
                geometry.layout_extent,
                (30.0_f64 - pixels).max(0.0),
                "{case}"
            );
            assert_eq!(geometry.max_paint_extent, 30.0, "{case}");
            assert_eq!(geometry.max_scroll_obstruction_extent, 30.0, "{case}");
            assert!(geometry.has_visual_overflow, "{case}");
            assert!(hits(&run, "child", at(axis, 5.0, 10.0)), "{case}");
            assert!(hits(&run, "child", at(axis, 29.0, 10.0)), "{case}");
            assert!(!hits(&run, "child", at(axis, 31.0, 10.0)), "{case}");
            assert!(hits(&run, "after", at(axis, 31.0, 10.0)), "{case}");
            // The header draws its child and the adapter draws `after`.
            assert_eq!(run.draw_list().len(), 2, "{case}");
            let layout = layout_of(&record);
            assert_eq!(
                (layout.min_extent(), layout.max_extent()),
                (30.0, 30.0),
                "{case}"
            );
        }

        // The child grows while the header is pinned.
        let child = run.id("child");
        let grown = sized(axis, 50.0, CROSS);
        run.update::<RenderColoredBox>(child, |leaf| {
            let _impact = leaf.set_preferred_size(grown);
        });
        run.pump();
        let geometry = run.sliver_geometry(run.id("header"));
        assert_eq!(
            (geometry.scroll_extent, geometry.paint_extent),
            (50.0, 50.0),
            "{axis:?}: the header follows its child"
        );
        assert_eq!(geometry.max_scroll_obstruction_extent, 50.0, "{axis:?}");
        assert!(hits(&run, "child", at(axis, 49.0, 10.0)), "{axis:?}");
        assert_eq!(layout_of(&record).max_extent(), 50.0, "{axis:?}");
    }

    let record = HeaderFrameRecord::new();
    let axis = AxisDirection::TopToBottom;
    let run = frame(
        axis,
        viewport(
            axis,
            0.0,
            [
                sliver_node(RenderPinnedHeaderSliver::new(record.clone())).label("header"),
                adapted(axis, 500.0, "after"),
            ],
        ),
    );
    let geometry = run.sliver_geometry(run.id("header"));
    assert!(geometry.is_zero(), "a childless header: {geometry:?}");
    assert_eq!(geometry.max_scroll_obstruction_extent, 0.0);
    assert!(hits(&run, "after", at(axis, 1.0, 10.0)));
    assert_eq!(layout_of(&record).max_extent(), 0.0);

    // Past the viewport's trailing edge, inside its cache area: the header
    // paints nothing and takes its child's extent of cache.
    let record = HeaderFrameRecord::new();
    let run = frame(
        axis,
        viewport(
            axis,
            0.0,
            [adapted(axis, 150.0, "before"), pinned(axis, 30.0, &record)],
        ),
    );
    let geometry = run.sliver_geometry(run.id("header"));
    assert_eq!(
        (geometry.paint_extent, geometry.cache_extent),
        (0.0, 30.0),
        "a header in the cache area"
    );
}

/// A pinned or resizing header whose child is longer than the viewport paints
/// the room the viewport has, never more, at every scroll offset, with the
/// child's leading edge at the viewport's, and every extent it reports stays
/// finite; in a shrink-wrapping viewport it paints the whole child.
#[test]
fn harness_pinned_header_taller_than_the_viewport_stays_finite() {
    for axis in AXES {
        for name in ["pinned", "resizing"] {
            let record = HeaderFrameRecord::new();
            let header = if name == "pinned" {
                pinned(axis, 1_000.0, &record)
            } else {
                resizing(axis, 20.0, 1_000.0, &record)
            };
            let mut run = frame(
                axis,
                viewport(axis, 0.0, [header, adapted(axis, 500.0, "after")]),
            );
            for pixels in [0.0, 500.0, 990.0, 1_400.0] {
                scroll_to(&mut run, pixels);
                let case = format!("{name} {axis:?} at {pixels}");
                let child_extent = if name == "pinned" {
                    1_000.0
                } else {
                    (1_000.0_f64 - pixels).max(20.0)
                };
                let geometry = run.sliver_geometry(run.id("header"));
                assert_eq!(geometry.validation_error(), None, "{case}");
                assert_eq!(
                    geometry.paint_extent,
                    child_extent.min(MAIN),
                    "{case}: paints the viewport"
                );
                assert_eq!(
                    geometry.layout_extent,
                    (1_000.0_f64 - pixels).clamp(0.0, child_extent.min(MAIN)),
                    "{case}"
                );
                assert_eq!(geometry.scroll_extent, 1_000.0, "{case}");
                // The viewport caches 250 past each edge: the first sliver may
                // cache from `pixels - 250` on, at most `MAIN + 250` past where
                // the scroll starts plus what the scroll has used of the 250
                // before it.
                let remaining = (MAIN + 250.0 + pixels).min(MAIN + 500.0);
                let cached = (child_extent.min(pixels + remaining) - (pixels - 250.0).max(0.0))
                    .clamp(0.0, remaining);
                assert_eq!(geometry.cache_extent, cached, "{case}: the cache it takes");
                assert!(hits(&run, "child", at(axis, 1.0, 10.0)), "{case}");
                // The child's top or left edge: at the viewport's on a forward
                // axis; on a reversed one the child's bottom or right edge is
                // the viewport's.
                let origin = origin_in_root(&run, run.id("child"));
                let origin = if axis.axis() == Axis::Vertical {
                    origin.y
                } else {
                    origin.x
                };
                let leading = match axis {
                    AxisDirection::TopToBottom | AxisDirection::LeftToRight => 0.0,
                    AxisDirection::BottomToTop | AxisDirection::RightToLeft => MAIN - child_extent,
                };
                assert_eq!(origin, leading, "{case}: where the child paints from");
            }
        }
    }

    let record = HeaderFrameRecord::new();
    let run = RenderTester::mount(
        box_node(RenderShrinkWrappingViewport::new(
            AxisDirection::TopToBottom,
        ))
        .child(pinned(AxisDirection::TopToBottom, 1_000.0, &record)),
    )
    .with_constraints(BoxConstraints::new(0.0, CROSS, 0.0, f64::INFINITY))
    .run_frame();
    let geometry = run.sliver_geometry(run.id("header"));
    assert_eq!(geometry.validation_error(), None);
    assert_eq!(
        (geometry.paint_extent, geometry.layout_extent),
        (1_000.0, 1_000.0)
    );
}

/// A semantics container labelled `label` over a colored box `main` long,
/// the box labelled `label` too.
fn seen(axis: AxisDirection, main: f64, label: &'static str) -> TreeNode {
    annotated(RenderSemanticsAnnotations::from_configuration(labelled(label)).with_container(true))
        .child(leaf(axis, main, label))
}

/// The labels the semantics tree of the last frame publishes.
fn published_labels(run: &FrameRun) -> Vec<String> {
    let owner = run.owner().semantics_owner().expect("semantics enabled");
    let mut out = Vec::new();
    let mut stack: Vec<flui_foundation::SemanticsId> = owner.root().into_iter().collect();
    while let Some(id) = stack.pop() {
        let node = owner.get(id).expect("rooted semantics node");
        if let Some(label) = node.label() {
            out.push(label.to_owned());
        }
        stack.extend(node.children().iter().rev().copied());
    }
    out
}

/// A resizing header lays its prototypes out and never paints, hits or
/// publishes them: only its child is drawn, hit and in the semantics tree,
/// in the four axis directions, at rest and shrunk.
#[test]
fn harness_resizing_header_never_paints_hits_or_publishes_its_prototypes() {
    for axis in AXES {
        for pixels in [0.0, 30.0] {
            let case = format!("{axis:?} at {pixels}");
            let header = sliver_node(RenderSliverResizingHeader::new(
                HeaderFrameRecord::new(),
                HeaderPrototypes {
                    min_extent: true,
                    max_extent: true,
                },
            ))
            .label("header")
            .child(seen(axis, 1_000.0, "child"))
            .child(seen(axis, 20.0, "min"))
            .child(seen(axis, 60.0, "max"));
            let run = RenderTester::mount(viewport(
                axis,
                pixels,
                [header, adapted(axis, 500.0, "after")],
            ))
            .with_size(sized(axis, MAIN, CROSS))
            .with_semantics_enabled()
            .run_frame();
            for prototype in ["min", "max"] {
                let id = run.id(prototype);
                assert!(
                    run.try_box_geometry(id)
                        .is_some_and(|size| size.width > 0.0 && size.height > 0.0),
                    "{case}: the {prototype} prototype is laid out"
                );
            }
            let header = run.id("header");
            let object = run
                .owner()
                .render_object::<RenderSliverResizingHeader>(header)
                .expect("the header");
            assert!(
                RenderSliver::visits_child_for_semantics(object, 0, Size::ZERO),
                "{case}"
            );
            for slot in [1, 2] {
                assert!(
                    !RenderSliver::visits_child_for_semantics(object, slot, Size::ZERO),
                    "{case}: slot {slot} is not published"
                );
            }
            assert_eq!(
                published_labels(&run),
                vec!["child".to_owned()],
                "{case}: only the child is in the semantics tree"
            );
            let extent = (60.0_f64 - pixels).max(20.0);
            let mut main = 0.5;
            while main < MAIN {
                let point = at(axis, main, 10.0);
                assert!(
                    !hits(&run, "min", point) && !hits(&run, "max", point),
                    "{case}: no prototype is hit at {point:?}"
                );
                assert_eq!(
                    hits(&run, "child", point),
                    main < extent,
                    "{case}: the child is hit at {point:?} where it paints"
                );
                main += 5.0;
            }
            // The header draws its child and the adapter draws `after`; a
            // prototype drawn would add a rectangle.
            assert_eq!(run.draw_list().len(), 2, "{case}");
        }
    }
}

/// A resizing header reports its minimum as its scroll obstruction at every
/// offset, and the viewport counts it before the sliver after it; its child
/// shrinks from the maximum to the minimum, in the four axis directions.
#[test]
fn harness_resizing_header_reports_its_minimum_as_obstruction() {
    for axis in AXES {
        let record = HeaderFrameRecord::new();
        let mut run = frame(
            axis,
            viewport(
                axis,
                0.0,
                [
                    resizing(axis, 20.0, 60.0, &record),
                    adapted(axis, 500.0, "after"),
                ],
            ),
        );
        for (pixels, extent) in [(0.0, 60.0), (30.0, 30.0), (45.0, 20.0), (100.0, 20.0)] {
            scroll_to(&mut run, pixels);
            let case = format!("{axis:?} at {pixels}");
            let geometry = run.sliver_geometry(run.id("header"));
            assert_eq!(geometry.max_scroll_obstruction_extent, 20.0, "{case}");
            assert_eq!(geometry.scroll_extent, 60.0, "{case}");
            assert_eq!(geometry.max_paint_extent, 60.0, "{case}");
            assert_eq!(geometry.paint_extent, extent, "{case}");
            assert_eq!(
                geometry.layout_extent,
                (60.0_f64 - pixels).clamp(0.0, extent),
                "{case}"
            );
            assert!(hits(&run, "child", at(axis, extent - 1.0, 10.0)), "{case}");
            assert!(!hits(&run, "child", at(axis, extent + 1.0, 10.0)), "{case}");
        }
    }
}

/// A leaf whose intrinsic queries fail.
#[derive(Debug)]
struct RefusedIntrinsics;

impl Inspect for RefusedIntrinsics {
    fn kind(&self) -> &'static str {
        "RefusedIntrinsics"
    }

    fn inspect(&self, _out: &mut Fields<'_>) {}
}

impl RenderBox for RefusedIntrinsics {
    type Arity = Leaf;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Leaf, Self::ParentData>,
    ) -> RenderResult<Size> {
        Ok(ctx.constraints().biggest())
    }

    fn paint(&self, _ctx: &mut PaintContext<'_, Leaf>) {}

    fn compute_max_intrinsic_width(
        &self,
        _height: f64,
        _ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> RenderResult<f64> {
        Err(RenderError::invalid_constraints(
            "RefusedIntrinsics",
            "refused",
        ))
    }

    fn compute_max_intrinsic_height(
        &self,
        _width: f64,
        _ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> RenderResult<f64> {
        Err(RenderError::invalid_constraints(
            "RefusedIntrinsics",
            "refused",
        ))
    }
}

/// A resizing header with no maximum prototype takes its child's maximum
/// intrinsic extent along its axis as its maximum, in the four axis
/// directions; an answer below the minimum is raised to it, and a child whose
/// query fails measures nothing, so before any measured layout the header
/// takes its minimum as its maximum and records nothing.
#[test]
fn harness_resizing_header_without_a_maximum_prototype_takes_its_child_intrinsic_extent() {
    for axis in AXES {
        for (min, expected) in [(None, 70.0), (Some(20.0), 70.0), (Some(90.0), 90.0)] {
            let case = format!("{axis:?} with minimum {min:?}");
            let record = HeaderFrameRecord::new();
            // Its intrinsic extent is 70 on the main axis and 5 across, and it
            // lays out at the size its constraints allow nearest that.
            let child = if axis.axis() == Axis::Vertical {
                RenderTestBox::new(5.0, 5.0, 70.0, 70.0)
            } else {
                RenderTestBox::new(70.0, 70.0, 5.0, 5.0)
            };
            let mut header = sliver_node(RenderSliverResizingHeader::new(
                record.clone(),
                HeaderPrototypes {
                    min_extent: min.is_some(),
                    max_extent: false,
                },
            ))
            .label("header")
            .child(box_node(child).label("child"));
            if let Some(min) = min {
                header = header.child(leaf(axis, min, "min"));
            }
            let run = frame(axis, viewport(axis, 0.0, [header]));
            let geometry = run.sliver_geometry(run.id("header"));
            assert_eq!(geometry.scroll_extent, expected, "{case}");
            assert_eq!(geometry.paint_extent, expected, "{case}");
            assert_eq!(layout_of(&record).max_extent(), expected, "{case}");
            assert_eq!(
                layout_of(&record).min_extent(),
                min.unwrap_or(0.0),
                "{case}"
            );
        }

        let refused = HeaderFrameRecord::new();
        let header = sliver_node(RenderSliverResizingHeader::new(
            refused.clone(),
            HeaderPrototypes {
                min_extent: true,
                max_extent: false,
            },
        ))
        .label("header")
        .child(box_node(RefusedIntrinsics).label("child"))
        .child(leaf(axis, 25.0, "min"));
        let run = frame(axis, viewport(axis, 0.0, [header]));
        let geometry = run.sliver_geometry(run.id("header"));
        assert_eq!(
            (geometry.scroll_extent, geometry.paint_extent),
            (25.0, 25.0),
            "{axis:?}: a refused query leaves the minimum as the maximum"
        );
        assert_eq!(
            refused.layout(),
            None,
            "{axis:?}: a refused query is not a measure, so nothing is recorded"
        );
    }
}

/// What an [`AnsweredIntrinsic`] does when it is laid out.
#[derive(Debug, Clone, Copy, PartialEq)]
enum AnsweredLayout {
    /// Takes its size.
    Measures,
    /// Panics, which poisons it.
    Panics,
    /// Returns a recoverable error, which reaches its parent as an `Err`.
    Busy,
}

/// A box `main` long along the viewport's axis and `CROSS` across whose
/// maximum intrinsic extent along either axis is what `answer` holds when it
/// is asked, and a refusal while it holds `None`; its layout does what
/// `layout` holds.
struct AnsweredIntrinsic {
    main: f64,
    answer: Rc<Cell<Option<f64>>>,
    layout: Rc<Cell<AnsweredLayout>>,
}

impl AnsweredIntrinsic {
    /// One that lays out healthy while `layout` says so, answering what
    /// `answer` holds.
    fn node(
        main: f64,
        answer: &Rc<Cell<Option<f64>>>,
        layout: &Rc<Cell<AnsweredLayout>>,
        label: &'static str,
    ) -> TreeNode {
        box_node(Self {
            main,
            answer: Rc::clone(answer),
            layout: Rc::clone(layout),
        })
        .label(label)
    }
}

impl Inspect for AnsweredIntrinsic {
    fn kind(&self) -> &'static str {
        "AnsweredIntrinsic"
    }

    fn inspect(&self, _out: &mut Fields<'_>) {}
}

impl AnsweredIntrinsic {
    fn answer(&self) -> RenderResult<f64> {
        self.answer.get().ok_or(RenderError::contract_violation(
            "AnsweredIntrinsic",
            "the test refuses the query",
        ))
    }
}

impl RenderBox for AnsweredIntrinsic {
    type Arity = Leaf;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Leaf, Self::ParentData>,
    ) -> RenderResult<Size> {
        match self.layout.get() {
            AnsweredLayout::Measures => {
                Ok(ctx.constraints().constrain(Size::new(CROSS, self.main)))
            }
            AnsweredLayout::Panics => panic!("deliberate test failure of a header's child"),
            AnsweredLayout::Busy => Err(RenderError::TextContextBusy),
        }
    }

    fn paint(&self, _ctx: &mut PaintContext<'_, Leaf>) {}

    fn compute_max_intrinsic_width(
        &self,
        _height: f64,
        _ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> RenderResult<f64> {
        self.answer()
    }

    fn compute_max_intrinsic_height(
        &self,
        _width: f64,
        _ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> RenderResult<f64> {
        self.answer()
    }
}

/// The `Layout` record's line of the node `kind`.
fn layout_line(run: &FrameRun, kind: &str) -> String {
    seam::layout(run.owner())
        .lines()
        .map(str::trim_start)
        .find(|line| line.starts_with(&format!("{kind} ")))
        .expect("the node is in the record")
        .to_owned()
}

/// Asserts that the resizing header labelled `header` laid out with the
/// maximum `kept` holds, wrote nothing over it to `record` and reports
/// `measured=false`, after `step`.
fn keeps_the_layout(run: &FrameRun, record: &HeaderFrameRecord, kept: HeaderLayout, step: &str) {
    assert_eq!(
        run.sliver_geometry(run.id("header")).scroll_extent,
        kept.max_extent(),
        "{step}: the measured maximum is kept"
    );
    assert_eq!(layout_of(record), kept, "{step}: nothing is written");
    assert!(
        layout_line(run, "RenderSliverResizingHeader").contains("  measured=false"),
        "{step}: {}",
        layout_line(run, "RenderSliverResizingHeader")
    );
}

/// A header whose measure is a stand-in (a prototype or a pinned header's
/// child that fails its layout and is then served poisoned, a refused or
/// non-finite intrinsic answer, the answer of a child whose last layout was a
/// stand-in or degraded the pass) writes nothing, so it runs no wake even for
/// a scroll that puts content under it, reports `measured=false`, and lays
/// out with both extents of its last measured layout, or zero for each
/// stand-in before it has one; a measure again is recorded.
#[test]
fn harness_child_sized_header_keeps_its_measured_extents_over_a_stand_in() {
    use std::sync::Arc;
    use std::sync::atomic::AtomicUsize;

    let axis = AxisDirection::TopToBottom;
    // A box that lays out healthy `healthy_layouts` times, then panics.
    let fragile = move |main: f64, label: &'static str, healthy_layouts: usize| {
        box_node(super::PanicAfterNBoxLayouts {
            size: sized(axis, main, CROSS),
            layouts: Arc::new(AtomicUsize::new(0)),
            healthy_layouts,
        })
        .label(label)
    };
    let resizing_over = move |min: TreeNode, max: TreeNode, record: &HeaderFrameRecord| {
        sliver_node(RenderSliverResizingHeader::new(
            record.clone(),
            HeaderPrototypes {
                min_extent: true,
                max_extent: true,
            },
        ))
        .label("header")
        .child(leaf(axis, 1_000.0, "child"))
        .child(min)
        .child(max)
    };
    // The case, the header over its record, the node that fails, the kind
    // the `Layout` record names, and the minimum and maximum it measured.
    type Case = (
        &'static str,
        Box<dyn Fn(&HeaderFrameRecord) -> TreeNode>,
        &'static str,
        &'static str,
        (f64, f64),
    );
    let cases: [Case; 4] = [
        (
            "floating header's child",
            Box::new(move |record: &HeaderFrameRecord| {
                sliver_node(RenderSliverFloatingHeader::new(record.clone(), None))
                    .label("header")
                    .child(fragile(30.0, "child", 1))
            }),
            "child",
            "RenderSliverFloatingHeader",
            (0.0, 30.0),
        ),
        (
            "pinned header's child",
            Box::new(move |record: &HeaderFrameRecord| {
                sliver_node(RenderPinnedHeaderSliver::new(record.clone()))
                    .label("header")
                    .child(fragile(30.0, "child", 1))
            }),
            "child",
            "RenderPinnedHeaderSliver",
            (30.0, 30.0),
        ),
        (
            "minimum prototype",
            Box::new(move |record: &HeaderFrameRecord| {
                resizing_over(fragile(20.0, "min", 1), leaf(axis, 90.0, "max"), record)
            }),
            "min",
            "RenderSliverResizingHeader",
            (20.0, 90.0),
        ),
        (
            "maximum prototype",
            Box::new(move |record: &HeaderFrameRecord| {
                resizing_over(leaf(axis, 20.0, "min"), fragile(90.0, "max", 1), record)
            }),
            "max",
            "RenderSliverResizingHeader",
            (20.0, 90.0),
        ),
    ];
    for (case, header, failing, kind, (min, max)) in cases {
        let record = HeaderFrameRecord::new();
        let mut run = frame(
            axis,
            viewport(axis, 0.0, [header(&record), adapted(axis, 500.0, "after")]),
        );
        let measured = layout_of(&record);
        assert_eq!(
            (measured.min_extent(), measured.max_extent()),
            (min, max),
            "{case}: premise: the healthy layout"
        );
        let wakes = Rc::new(Cell::new(0));
        record.set_wake(Some(Rc::new({
            let wakes = Rc::clone(&wakes);
            move || wakes.set(wakes.get() + 1)
        })));

        let failing = run.id(failing);
        run.owner_mut().mark_needs_layout(failing);
        scroll_to(&mut run, 10.0);
        assert!(
            run.owner().is_layout_poisoned(failing),
            "{case}: premise: it failed"
        );
        // Served poisoned on a later pass, it is still a stand-in.
        scroll_to(&mut run, 15.0);
        let geometry = run.sliver_geometry(run.id("header"));
        assert_eq!(
            (
                geometry.scroll_extent,
                geometry.max_scroll_obstruction_extent
            ),
            (max, min),
            "{case}: the geometry keeps the measured extents"
        );
        assert_eq!(layout_of(&record), measured, "{case}: nothing is written");
        assert_eq!(wakes.get(), 0, "{case}: so no wake runs");
        assert!(
            layout_line(&run, kind).contains("  measured=false"),
            "{case}: {}",
            layout_line(&run, kind)
        );
    }

    // Before it has a measured layout, a header lays a stand-in out as zero
    // and writes nothing: a pinned header's child, or a resizing header's
    // failing minimum (beside a measured maximum) or failing maximum.
    let resizing_flagged = move |prototypes: HeaderPrototypes, record: &HeaderFrameRecord| {
        sliver_node(RenderSliverResizingHeader::new(record.clone(), prototypes))
            .label("header")
            .child(leaf(axis, 1_000.0, "child"))
    };
    // The case, the header over its record, the kind the `Layout` record
    // names, and its scroll extent and obstruction.
    type FirstCase = (
        &'static str,
        Box<dyn Fn(&HeaderFrameRecord) -> TreeNode>,
        &'static str,
        (f64, f64),
    );
    let first_cases: [FirstCase; 4] = [
        (
            "floating header's child",
            Box::new(move |record: &HeaderFrameRecord| {
                sliver_node(RenderSliverFloatingHeader::new(record.clone(), None))
                    .label("header")
                    .child(fragile(30.0, "child", 0))
            }),
            "RenderSliverFloatingHeader",
            (0.0, 0.0),
        ),
        (
            "pinned header's child",
            Box::new(move |record: &HeaderFrameRecord| {
                sliver_node(RenderPinnedHeaderSliver::new(record.clone()))
                    .label("header")
                    .child(fragile(30.0, "child", 0))
            }),
            "RenderPinnedHeaderSliver",
            (0.0, 0.0),
        ),
        (
            "minimum prototype",
            Box::new(move |record: &HeaderFrameRecord| {
                resizing_over(fragile(20.0, "min", 0), leaf(axis, 90.0, "max"), record)
            }),
            "RenderSliverResizingHeader",
            (90.0, 0.0),
        ),
        (
            "maximum prototype",
            Box::new(move |record: &HeaderFrameRecord| {
                let prototypes = HeaderPrototypes {
                    min_extent: false,
                    max_extent: true,
                };
                resizing_flagged(prototypes, record).child(fragile(90.0, "max", 0))
            }),
            "RenderSliverResizingHeader",
            (0.0, 0.0),
        ),
    ];
    for (case, header, kind, extents) in first_cases {
        let record = HeaderFrameRecord::new();
        let run = frame(
            axis,
            viewport(axis, 0.0, [header(&record), adapted(axis, 500.0, "after")]),
        );
        let geometry = run.sliver_geometry(run.id("header"));
        assert_eq!(
            (
                geometry.scroll_extent,
                geometry.max_scroll_obstruction_extent
            ),
            extents,
            "{case}: a stand-in is laid out as zero"
        );
        assert_eq!(record.layout(), None, "{case}: nothing is written");
        assert!(
            layout_line(&run, kind).contains("  measured=false"),
            "{case}: {}",
            layout_line(&run, kind)
        );
    }

    // A resizing header with one stand-in lays out with both extents of its
    // last measured layout, not a fresh measure of the other: its maximum
    // prototype grows while its minimum prototype fails.
    let record = HeaderFrameRecord::new();
    let mut run = frame(
        axis,
        viewport(
            axis,
            0.0,
            [
                resizing_over(
                    fragile(20.0, "min", 1),
                    box_node(Mounted::new(RenderConstrainedBox::new(
                        BoxConstraints::tight(sized(axis, 100.0, CROSS)),
                    )))
                    .label("max"),
                    &record,
                ),
                adapted(axis, 500.0, "after"),
            ],
        ),
    );
    let measured = layout_of(&record);
    assert_eq!(
        (measured.min_extent(), measured.max_extent()),
        (20.0, 100.0),
        "premise: the healthy layout"
    );
    let min = run.id("min");
    run.owner_mut().mark_needs_layout(min);
    let max = run.id("max");
    run.update::<Mounted<RenderConstrainedBox>>(max, |max| {
        let _impact = max.update(&mut RenderConstrainedBox::new(BoxConstraints::tight(
            sized(axis, 200.0, CROSS),
        )));
    });
    scroll_to(&mut run, 10.0);
    assert!(run.owner().is_layout_poisoned(min), "premise: it failed");
    let geometry = run.sliver_geometry(run.id("header"));
    assert_eq!(
        (
            geometry.scroll_extent,
            geometry.max_scroll_obstruction_extent
        ),
        (100.0, 20.0),
        "both extents of the measured layout"
    );
    assert_eq!(layout_of(&record), measured, "nothing is written");

    // A resizing header's own child is no measure of its extents: over a
    // stand-in the header still writes them, and takes the extent it offered
    // the child.
    let record = HeaderFrameRecord::new();
    let header = sliver_node(RenderSliverResizingHeader::new(
        record.clone(),
        HeaderPrototypes {
            min_extent: true,
            max_extent: true,
        },
    ))
    .label("header")
    .child(fragile(1_000.0, "child", 1))
    .child(leaf(axis, 20.0, "min"))
    .child(leaf(axis, 90.0, "max"));
    let mut run = frame(
        axis,
        viewport(axis, 0.0, [header, adapted(axis, 500.0, "after")]),
    );
    let child = run.id("child");
    run.owner_mut().mark_needs_layout(child);
    scroll_to(&mut run, 15.0);
    assert!(run.owner().is_layout_poisoned(child), "premise: it failed");
    let geometry = run.sliver_geometry(run.id("header"));
    assert_eq!(
        geometry.paint_extent, 75.0,
        "the extent offered after a scroll of 15"
    );
    let written = layout_of(&record);
    assert_eq!(
        (written.max_extent(), written.is_scrolled_under()),
        (90.0, true),
        "the extents are still written"
    );

    // Without a maximum prototype the child's answer is the maximum. The
    // viewport sits in a box whose width the test changes, under a centre that
    // loosens the window's constraints.
    let answer = Rc::new(Cell::new(Some(70.0)));
    let layout = Rc::new(Cell::new(AnsweredLayout::Measures));
    let record = HeaderFrameRecord::new();
    let header = sliver_node(RenderSliverResizingHeader::new(
        record.clone(),
        HeaderPrototypes {
            min_extent: true,
            max_extent: false,
        },
    ))
    .label("header")
    .child(AnsweredIntrinsic::node(70.0, &answer, &layout, "child"))
    .child(leaf(axis, 20.0, "min"));
    let mut run = frame(
        axis,
        box_node(Mounted::new(RenderAlign::new(Alignment::CENTER))).child(
            box_node(Mounted::new(RenderConstrainedBox::new(
                BoxConstraints::tight(Size::new(CROSS, MAIN)),
            )))
            .label("width")
            .child(viewport(axis, 0.0, [header, adapted(axis, 500.0, "after")])),
        ),
    );
    let measured = layout_of(&record);
    assert_eq!(measured.max_extent(), 70.0, "premise: the intrinsic answer");
    let child = run.id("child");
    // An infinite answer from a healthy child is no measure.
    answer.set(Some(f64::INFINITY));
    run.owner_mut().mark_needs_layout(child);
    scroll_to(&mut run, 5.0);
    keeps_the_layout(&run, &record, measured, "an infinite answer");
    // A refused answer degrades the pass and poisons the child.
    answer.set(None);
    run.owner_mut().mark_needs_layout(child);
    scroll_to(&mut run, 10.0);
    keeps_the_layout(&run, &record, measured, "a refused answer");
    assert!(
        run.owner().is_layout_poisoned(child),
        "premise: the refusal poisons the child"
    );
    // Asked again with no invalidation, the poisoned child answers zero
    // without degrading the pass: it served a stand-in, so its answer is no
    // measure.
    answer.set(Some(50.0));
    scroll_to(&mut run, 12.0);
    keeps_the_layout(&run, &record, measured, "the poisoned child's answer");
    // An invalidated child is un-poisoned, so it answers and lays out healthy
    // on the very next pass.
    answer.set(Some(60.0));
    run.owner_mut().mark_needs_layout(child);
    scroll_to(&mut run, 14.0);
    let remeasured = layout_of(&record);
    assert_eq!(
        (remeasured.max_extent(), remeasured.is_scrolled_under()),
        (60.0, true),
        "a measure again is recorded"
    );
    assert!(layout_line(&run, "RenderSliverResizingHeader").contains("  measured=true"));

    // A child whose layout panics is poisoned under the constraints it failed
    // under. Laid out under others (a narrower viewport) it earns a fresh
    // attempt and lays out measured, but its answer was asked first, at a
    // width it has no cached answer for, and came from its poison: the
    // header keeps the measured extents for that pass and measures on the
    // next.
    answer.set(Some(60.0));
    layout.set(AnsweredLayout::Panics);
    run.owner_mut().mark_needs_layout(child);
    scroll_to(&mut run, 20.0);
    assert!(
        run.owner().is_layout_poisoned(child),
        "premise: the child's layout failed"
    );
    let kept = layout_of(&record);
    assert_eq!(kept.max_extent(), 60.0, "premise: its answer was a measure");
    layout.set(AnsweredLayout::Measures);
    let width = run.id("width");
    run.update::<Mounted<RenderConstrainedBox>>(width, |width| {
        let _impact = width.update(&mut RenderConstrainedBox::new(BoxConstraints::tight(
            Size::new(60.0, MAIN),
        )));
    });
    run.pump();
    assert!(
        !run.owner().is_layout_poisoned(child),
        "premise: the child recovered"
    );
    keeps_the_layout(&run, &record, kept, "the recovered child's first answer");
    scroll_to(&mut run, 25.0);
    assert_eq!(
        layout_of(&record).max_extent(),
        60.0,
        "the next layout measures"
    );
    assert!(layout_line(&run, "RenderSliverResizingHeader").contains("  measured=true"));

    // A child that lays out measured in a pass that degraded (a descendant
    // failed) is no source of a measure on the next pass either: its answer
    // can be built on the descendant's poison.
    let answer = Rc::new(Cell::new(Some(70.0)));
    let layout = Rc::new(Cell::new(AnsweredLayout::Measures));
    let record = HeaderFrameRecord::new();
    let header = sliver_node(RenderSliverResizingHeader::new(
        record.clone(),
        HeaderPrototypes {
            min_extent: true,
            max_extent: false,
        },
    ))
    .label("header")
    .child(
        box_node(Mounted::new(RenderConstrainedBox::new(
            BoxConstraints::UNCONSTRAINED,
        )))
        .child(AnsweredIntrinsic::node(70.0, &answer, &layout, "inner")),
    )
    .child(leaf(axis, 20.0, "min"));
    let mut run = frame(
        axis,
        box_node(Mounted::new(RenderAlign::new(Alignment::CENTER))).child(
            box_node(Mounted::new(RenderConstrainedBox::new(
                BoxConstraints::tight(Size::new(CROSS, MAIN)),
            )))
            .label("width")
            .child(viewport(axis, 0.0, [header, adapted(axis, 500.0, "after")])),
        ),
    );
    let inner = run.id("inner");
    layout.set(AnsweredLayout::Panics);
    run.owner_mut().mark_needs_layout(inner);
    scroll_to(&mut run, 10.0);
    assert!(
        run.owner().is_layout_poisoned(inner),
        "premise: the descendant failed"
    );
    let kept = layout_of(&record);
    assert_eq!(
        (kept.max_extent(), kept.is_scrolled_under()),
        (70.0, true),
        "premise: the answer was asked before the descendant failed"
    );
    let width = run.id("width");
    run.update::<Mounted<RenderConstrainedBox>>(width, |width| {
        let _impact = width.update(&mut RenderConstrainedBox::new(BoxConstraints::tight(
            Size::new(60.0, MAIN),
        )));
    });
    run.pump();
    keeps_the_layout(&run, &record, kept, "a narrower viewport");
    scroll_to(&mut run, 12.0);
    keeps_the_layout(&run, &record, kept, "a scroll");
}

/// A header clears its `measured` fact when a layout starts: a layout that
/// returns an error (a child's recoverable error, a resizing header's
/// mismatched children) reports `measured=false`, and one that measured
/// reports `measured=true` even when the record's wake then panics. A
/// floating header's next layout then moves it by its own scroll alone.
#[test]
fn harness_child_sized_header_reports_whether_its_last_layout_measured() {
    let axis = AxisDirection::TopToBottom;
    let answer = Rc::new(Cell::new(Some(0.0)));
    let measured_line = |run: &FrameRun, kind: &str, measured: bool| {
        let line = layout_line(run, kind);
        assert!(line.contains(&format!("  measured={measured}")), "{line}");
        line
    };
    // A child's recoverable error reaches the header's layout as an `Err`.
    for kind in [
        "RenderPinnedHeaderSliver",
        "RenderSliverResizingHeader",
        "RenderSliverFloatingHeader",
    ] {
        let layout = Rc::new(Cell::new(AnsweredLayout::Measures));
        let header = match kind {
            "RenderPinnedHeaderSliver" => {
                sliver_node(RenderPinnedHeaderSliver::new(HeaderFrameRecord::new()))
                    .label("header")
                    .child(AnsweredIntrinsic::node(30.0, &answer, &layout, "failing"))
            }
            "RenderSliverFloatingHeader" => sliver_node(RenderSliverFloatingHeader::new(
                HeaderFrameRecord::new(),
                None,
            ))
            .label("header")
            .child(AnsweredIntrinsic::node(30.0, &answer, &layout, "failing")),
            _ => resizing_over_minimum(
                axis,
                AnsweredIntrinsic::node(20.0, &answer, &layout, "failing"),
                &HeaderFrameRecord::new(),
            ),
        };
        let mut run = frame(
            axis,
            viewport(axis, 0.0, [header, adapted(axis, 500.0, "after")]),
        );
        measured_line(&run, kind, true);
        layout.set(AnsweredLayout::Busy);
        let failing = run.id("failing");
        run.owner_mut().mark_needs_layout(failing);
        assert!(run.try_pump().is_err(), "{kind}: premise: the frame fails");
        measured_line(&run, kind, false);
    }

    // Mismatched children refuse the layout, and the header shows nothing.
    let kind = "RenderSliverResizingHeader";
    let record = HeaderFrameRecord::new();
    let mut run = frame(
        axis,
        viewport(
            axis,
            0.0,
            [
                resizing(axis, 20.0, 90.0, &record),
                adapted(axis, 500.0, "after"),
            ],
        ),
    );
    measured_line(&run, kind, true);
    let id = run.id("header");
    run.update::<RenderSliverResizingHeader>(id, |header| {
        let _impact = header.set_prototypes(HeaderPrototypes::default());
    });
    run.pump();
    assert!(
        run.owner().is_layout_poisoned(id),
        "premise: the mismatch is refused"
    );
    let line = measured_line(&run, kind, false);
    assert!(line.contains("  shown=0"), "{line}");

    // The next layout measures, writes a change and runs a wake that panics.
    record.set_wake(Some(Rc::new(|| {
        panic!("deliberate test failure of a header's wake")
    })));
    run.update::<RenderSliverResizingHeader>(id, |header| {
        let _impact = header.set_prototypes(HeaderPrototypes {
            min_extent: true,
            max_extent: true,
        });
    });
    scroll_to(&mut run, 10.0);
    assert!(
        layout_of(&record).is_scrolled_under(),
        "premise: the layout wrote a change"
    );
    assert!(
        run.owner().is_layout_poisoned(id),
        "premise: the wake failed the layout"
    );
    measured_line(&run, kind, true);

    // A floating header records the scroll offset of a layout that measured
    // before the record's wake runs: after a wake that panics, the next
    // layout moves the header by its own scroll alone.
    let kind = "RenderSliverFloatingHeader";
    let record = HeaderFrameRecord::new();
    let mut run = frame(
        axis,
        viewport(
            axis,
            0.0,
            [
                floating(axis, 50.0, &record, None),
                adapted(axis, 1_000.0, "after"),
            ],
        ),
    );
    record.set_wake(Some(Rc::new(|| {
        panic!("deliberate test failure of a header's wake")
    })));
    user_scroll_to(&mut run, 300.0, ScrollDirection::Reverse);
    assert!(
        layout_of(&record).is_scrolled_under(),
        "premise: the layout wrote a change"
    );
    assert!(
        run.owner().is_layout_poisoned(run.id("header")),
        "premise: the wake failed the layout"
    );
    measured_line(&run, kind, true);
    assert_eq!(effective_of(&run), 300.0, "premise: hidden");
    record.set_wake(None);
    user_scroll_to(&mut run, 280.0, ScrollDirection::Forward);
    assert_eq!(
        effective_of(&run),
        30.0,
        "the header returns by the 20 of the scroll toward the start"
    );
}

/// A resizing header whose minimum prototype is `min` and whose maximum
/// prototype is a box 90 long, over a box that fills its constraints.
fn resizing_over_minimum(
    axis: AxisDirection,
    min: TreeNode,
    record: &HeaderFrameRecord,
) -> TreeNode {
    sliver_node(RenderSliverResizingHeader::new(
        record.clone(),
        HeaderPrototypes {
            min_extent: true,
            max_extent: true,
        },
    ))
    .label("header")
    .child(leaf(axis, 1_000.0, "child"))
    .child(min)
    .child(leaf(axis, 90.0, "max"))
}

/// A sliver that lays its child out under its own constraints with the
/// overlap 10 past the remaining paint extent, which no viewport hands out,
/// and takes no space itself.
#[derive(Debug)]
struct OverlapPastTheRoom;

impl Inspect for OverlapPastTheRoom {
    fn kind(&self) -> &'static str {
        "OverlapPastTheRoom"
    }

    fn inspect(&self, _out: &mut Fields<'_>) {}
}

impl RenderSliver for OverlapPastTheRoom {
    type Arity = Single;
    type ParentData = SliverPhysicalParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut SliverLayoutContext<'_, Single, Self::ParentData>,
    ) -> RenderResult<SliverGeometry> {
        let mut constraints = *ctx.constraints();
        constraints.overlap = constraints.remaining_paint_extent + 10.0;
        let _child = ctx.layout_child(0, constraints)?;
        Ok(SliverGeometry::ZERO)
    }
}

/// Each header writes its minimum and maximum extent and whether content is
/// scrolled under it to its record on every layout that measured them, and
/// runs the record's wake only when one of them changed: content is
/// scrolled under a header when its own leading edge has scrolled past the
/// viewport's or a preceding pinned sliver overlaps it, and not at rest; a
/// parent whose overlap passes the remaining paint extent gets a header that
/// paints nothing.
#[test]
fn harness_child_sized_header_publishes_its_extents_and_overlap() {
    let axis = AxisDirection::TopToBottom;
    type Header = fn(AxisDirection, &HeaderFrameRecord) -> TreeNode;
    let headers: [(&str, Header, (f64, f64)); 2] = [
        (
            "pinned",
            |axis, record| pinned(axis, 30.0, record),
            (30.0, 30.0),
        ),
        (
            "resizing",
            |axis, record| resizing(axis, 20.0, 60.0, record),
            (20.0, 60.0),
        ),
    ];
    for (name, header, (min, max)) in headers {
        let record = HeaderFrameRecord::new();
        let wakes = Rc::new(Cell::new(0));
        record.set_wake(Some(Rc::new({
            let wakes = Rc::clone(&wakes);
            move || wakes.set(wakes.get() + 1)
        })));
        let mut run = frame(
            axis,
            viewport(
                axis,
                0.0,
                [header(axis, &record), adapted(axis, 500.0, "after")],
            ),
        );
        let layout = layout_of(&record);
        assert_eq!(
            (
                layout.min_extent(),
                layout.max_extent(),
                layout.is_scrolled_under()
            ),
            (min, max, false),
            "{name} at rest"
        );
        assert_eq!(wakes.get(), 1, "{name}: the first layout is a change");

        let header_id = run.id("header");
        run.owner_mut().mark_needs_layout(header_id);
        run.pump();
        assert_eq!(
            wakes.get(),
            1,
            "{name}: a layout that changes nothing wakes nobody"
        );

        scroll_to(&mut run, 10.0);
        assert!(layout_of(&record).is_scrolled_under(), "{name} scrolled");
        assert_eq!(wakes.get(), 2, "{name}: content scrolled under it");
        scroll_to(&mut run, 15.0);
        assert_eq!(wakes.get(), 2, "{name}: a scroll that changes no value");
        scroll_to(&mut run, 0.0);
        assert!(
            !layout_of(&record).is_scrolled_under(),
            "{name} back at rest"
        );
        assert_eq!(wakes.get(), 3, "{name}: back at rest");

        // Under a preceding pinned sliver 40 long, scrolled so that the header
        // lies 10 under it while its own leading edge has not reached the
        // viewport's.
        let record = HeaderFrameRecord::new();
        let run =
            frame(
                axis,
                viewport(
                    axis,
                    10.0,
                    [
                        sliver_node(RenderSliverPinnedPersistentHeader::new(40.0, 40.0))
                            .child(leaf(axis, 40.0, "preceding")),
                        header(axis, &record),
                        adapted(axis, 500.0, "after"),
                    ],
                ),
            );
        let geometry = run.sliver_geometry(run.id("header"));
        assert_eq!(
            geometry.paint_origin, 10.0,
            "{name}: premise: the preceding sliver overlaps it"
        );
        assert!(
            layout_of(&record).is_scrolled_under(),
            "{name}: an overlap is content scrolled under it"
        );
        assert_eq!(
            origin_in_root(&run, run.id("child")).y,
            40.0,
            "{name}: it paints below the preceding sliver"
        );

        // A child 90 long under the same overlap: the header paints the 60
        // the viewport leaves after the overlap, not the 70 after its own
        // leading edge.
        let record = HeaderFrameRecord::new();
        let tall = if name == "pinned" {
            pinned(axis, 90.0, &record)
        } else {
            resizing(axis, 20.0, 90.0, &record)
        };
        let run =
            frame(
                axis,
                viewport(
                    axis,
                    10.0,
                    [
                        sliver_node(RenderSliverPinnedPersistentHeader::new(40.0, 40.0))
                            .child(leaf(axis, 40.0, "preceding")),
                        tall,
                        adapted(axis, 500.0, "after"),
                    ],
                ),
            );
        let geometry = run.sliver_geometry(run.id("header"));
        assert_eq!(geometry.validation_error(), None, "{name}");
        assert_eq!(
            (geometry.paint_origin, geometry.paint_extent),
            (10.0, 60.0),
            "{name}: a long child paints the room after the overlap"
        );

        // A parent that breaks the viewport's contract with an overlap past
        // the remaining paint extent: the header paints nothing.
        let record = HeaderFrameRecord::new();
        let header = if name == "pinned" {
            pinned(axis, 30.0, &record)
        } else {
            resizing(axis, 20.0, 30.0, &record)
        };
        let run = frame(
            axis,
            viewport(
                axis,
                0.0,
                [sliver_node(OverlapPastTheRoom)
                    .label("parent")
                    .child(header)],
            ),
        );
        let header = run.id("header");
        assert!(!run.owner().is_layout_poisoned(header), "{name}");
        let geometry = run.sliver_geometry(header);
        assert_eq!(geometry.validation_error(), None, "{name}");
        assert_eq!(
            geometry.paint_extent, 0.0,
            "{name}: no room after the overlap"
        );
    }
}

/// A capture of a wake that reads its record through `Debug`, which borrows
/// the record's wake, when it drops, and counts its drops.
struct ReadsOnDrop {
    record: HeaderFrameRecord,
    drops: Rc<Cell<u32>>,
}

impl Drop for ReadsOnDrop {
    fn drop(&mut self) {
        let _read = format!("{:?}", self.record);
        self.drops.set(self.drops.get() + 1);
    }
}

/// A delivery stays owed until a wake returns: a change written while no wake
/// is installed reaches the wake installed later, at the next layout, and a
/// wake that panics is run again by the next layout though the value did not
/// change again. A removed wake is not run. A wake that replaces itself and
/// reads the record, and a replaced wake whose capture reads the record as it
/// drops, run with no borrow of the record held.
#[test]
fn harness_a_header_frame_is_delivered_until_a_wake_returns() {
    let axis = AxisDirection::TopToBottom;
    let record = HeaderFrameRecord::new();
    let mut run = frame(
        axis,
        viewport(
            axis,
            0.0,
            [pinned(axis, 30.0, &record), adapted(axis, 500.0, "after")],
        ),
    );
    let header = run.id("header");
    let wakes = Rc::new(Cell::new(0));
    let panics = Rc::new(Cell::new(1));
    record.set_wake(Some(Rc::new({
        let wakes = Rc::clone(&wakes);
        let panics = Rc::clone(&panics);
        move || {
            wakes.set(wakes.get() + 1);
            if panics.get() > 0 {
                panics.set(panics.get() - 1);
                panic!("the wake fails");
            }
        }
    })));
    run.owner_mut().mark_needs_layout(header);
    run.pump();
    assert!(
        run.owner().is_layout_poisoned(header),
        "the wake's panic poisons the header's layout"
    );
    assert_eq!(
        wakes.get(),
        1,
        "the first layout's change, owed with no wake"
    );
    assert_eq!(
        layout_of(&record).max_extent(),
        30.0,
        "the value is recorded"
    );

    run.owner_mut().mark_needs_layout(header);
    run.pump();
    assert_eq!(wakes.get(), 2, "the panicked delivery is owed");
    assert!(
        !run.owner().is_layout_poisoned(header),
        "and the header lays out again"
    );
    run.owner_mut().mark_needs_layout(header);
    run.pump();
    assert_eq!(wakes.get(), 2, "and delivered once");
    for _ in 0..2 {
        run.owner_mut().mark_needs_layout(header);
        run.pump();
    }
    assert_eq!(wakes.get(), 2, "layouts that change nothing owe nothing");

    record.set_wake(None);
    scroll_to(&mut run, 10.0);
    assert_eq!(wakes.get(), 2, "a removed wake is not run");

    // A wake that replaces itself and reads the record, and replaced wakes
    // whose captures read the record when they drop: each runs with no borrow
    // of the record held. The change of the last scroll is still owed.
    let replaced_drops = Rc::new(Cell::new(0));
    let later_wakes = Rc::new(Cell::new(0));
    let reads_on_drop = ReadsOnDrop {
        record: record.clone(),
        drops: Rc::clone(&replaced_drops),
    };
    record.set_wake(Some(Rc::new({
        let record = record.clone();
        let later_wakes = Rc::clone(&later_wakes);
        let wakes = Rc::clone(&wakes);
        move || {
            let _captured = &reads_on_drop;
            wakes.set(wakes.get() + 1);
            let later_wakes = Rc::clone(&later_wakes);
            record.set_wake(Some(Rc::new(move || {
                later_wakes.set(later_wakes.get() + 1);
            })));
            let _read = format!("{record:?}");
        }
    })));
    run.owner_mut().mark_needs_layout(header);
    run.pump();
    assert!(
        !run.owner().is_layout_poisoned(header),
        "a wake that replaces itself is not refused"
    );
    assert_eq!(
        (wakes.get(), replaced_drops.get()),
        (3, 1),
        "it ran once and was dropped after it returned"
    );
    scroll_to(&mut run, 0.0);
    assert_eq!(later_wakes.get(), 1, "the wake it installed runs next");

    record.set_wake(Some(Rc::new({
        let reads_on_drop = ReadsOnDrop {
            record: record.clone(),
            drops: Rc::clone(&replaced_drops),
        };
        move || {
            let _captured = &reads_on_drop;
        }
    })));
    record.set_wake(None);
    assert_eq!(
        replaced_drops.get(),
        2,
        "a wake replaced from outside a layout drops after the record lets go"
    );
}

/// A resizing header whose child count is not one plus the prototypes its
/// flags name refuses to lay out with a structural error, so it is poisoned
/// at once and the next sliver takes its place, and lays out again once a
/// setter makes its flags match; a setter that changes nothing reports no
/// impact. The error's wording is pinned beside the code, since the
/// viewport swaps the error for a stand-in.
#[test]
fn harness_resizing_header_refuses_children_that_differ_from_its_prototype_flags() {
    let axis = AxisDirection::TopToBottom;
    let both = HeaderPrototypes {
        min_extent: true,
        max_extent: true,
    };
    let min_only = HeaderPrototypes {
        min_extent: true,
        max_extent: false,
    };
    let max_only = HeaderPrototypes {
        min_extent: false,
        max_extent: true,
    };
    let none = HeaderPrototypes::default();
    // `matching` is the flags that name the children, where some do.
    for (flags, children, matching) in [
        (none, 0, None),
        (none, 2, Some(min_only)),
        (none, 3, Some(both)),
        (none, 4, None),
        (min_only, 0, None),
        (min_only, 1, Some(none)),
        (max_only, 3, Some(both)),
        (max_only, 5, None),
        (both, 0, None),
        (both, 1, Some(none)),
        (both, 2, Some(max_only)),
        (both, 4, None),
    ] {
        let case = format!("{flags:?} over {children} children");
        let record = HeaderFrameRecord::new();
        let mut header =
            sliver_node(RenderSliverResizingHeader::new(record.clone(), flags)).label("header");
        for index in 0..children {
            let main = 10.0 * f64::from(index + 1);
            header = header.child(box_node(RenderColoredBox::red(CROSS, main)));
        }
        let mut run =
            RenderTester::mount(viewport(axis, 0.0, [header, adapted(axis, 500.0, "after")]))
                .with_size(sized(axis, MAIN, CROSS))
                .run_frame();
        let id = run.id("header");
        // A contract violation is structural: one failed layout poisons the
        // header, where a retriable error is tried again first.
        assert!(run.owner().is_layout_poisoned(id), "{case}: refused");
        assert_eq!(
            run.try_sliver_geometry(id),
            None,
            "{case}: no geometry committed"
        );
        assert_eq!(record.layout(), None, "{case}: nothing recorded");
        assert_eq!(
            origin_in_root(&run, run.id("after")).y,
            0.0,
            "{case}: the next sliver takes the header's place"
        );
        let Some(matching) = matching else { continue };
        run.update::<RenderSliverResizingHeader>(id, |header| {
            assert_eq!(header.set_prototypes(matching), RenderUpdateImpact::LAYOUT);
        });
        run.pump();
        assert!(
            !run.owner().is_layout_poisoned(id),
            "{case}: matching flags lay it out"
        );
        assert!(record.layout().is_some(), "{case}: and record its extents");
        assert!(
            run.sliver_geometry(id).scroll_extent > 0.0,
            "{case}: with an extent"
        );
    }

    // Flags corrected through the setter lay the header out.
    let record = HeaderFrameRecord::new();
    let header = sliver_node(RenderSliverResizingHeader::new(record.clone(), none))
        .label("header")
        .child(leaf(axis, 1_000.0, "child"))
        .child(leaf(axis, 20.0, "min"));
    let mut run = RenderTester::mount(viewport(axis, 0.0, [header]))
        .with_size(sized(axis, MAIN, CROSS))
        .run_mount();
    let id = run.id("header");
    let mut impacts = Vec::new();
    run.update::<RenderSliverResizingHeader>(id, |header| {
        impacts.push(header.set_prototypes(min_only));
        impacts.push(header.set_prototypes(min_only));
    });
    assert_eq!(
        impacts,
        [RenderUpdateImpact::LAYOUT, RenderUpdateImpact::NONE]
    );
    run.relayout();
    assert_eq!(layout_of(&record).min_extent(), 20.0);
    assert_eq!(run.sliver_geometry(id).max_scroll_obstruction_extent, 20.0);
    let snapshot = run.render_snapshot();
    let described = snapshot
        .find_by_kind("RenderSliverResizingHeader")
        .unique()
        .expect("one header");
    assert_eq!(described.get::<bool>("min_extent_prototype"), Ok(true));
    assert_eq!(described.get::<bool>("max_extent_prototype"), Ok(false));
}

// ============================================================================
// Groups
// ============================================================================

/// The headers a group row runs: the pinned persistent header, the pinned
/// header and the resizing header.
#[derive(Clone, Copy, Debug)]
enum GroupHeader {
    Persistent,
    Pinned,
    Resizing,
}

const GROUP_HEADERS: [GroupHeader; 3] = [
    GroupHeader::Persistent,
    GroupHeader::Pinned,
    GroupHeader::Resizing,
];

impl GroupHeader {
    /// The header, `label`led, over a child labelled `child`, `main` long at
    /// rest; the resizing header shrinks to half of it.
    fn node(self, main: f64, label: &'static str, child: &'static str) -> TreeNode {
        let axis = AxisDirection::TopToBottom;
        match self {
            Self::Persistent => sliver_node(RenderSliverPinnedPersistentHeader::new(main, main))
                .label(label)
                .child(leaf(axis, main, child)),
            Self::Pinned => sliver_node(RenderPinnedHeaderSliver::new(HeaderFrameRecord::new()))
                .label(label)
                .child(leaf(axis, main, child)),
            Self::Resizing => sliver_node(RenderSliverResizingHeader::new(
                HeaderFrameRecord::new(),
                HeaderPrototypes {
                    min_extent: true,
                    max_extent: true,
                },
            ))
            .label(label)
            .child(leaf(axis, 1_000.0, child))
            .child(box_node(RenderColoredBox::red(CROSS, main / 2.0)))
            .child(box_node(RenderColoredBox::red(CROSS, main))),
        }
    }

    /// The extent the header's child takes at `pixels` past its own leading
    /// edge.
    fn extent_at(self, main: f64, pixels: f64) -> f64 {
        match self {
            Self::Persistent | Self::Pinned => main,
            Self::Resizing => (main - pixels.max(0.0)).max(main / 2.0),
        }
    }
}

/// A pinned header in a main-axis group stays at the viewport's leading edge
/// while its group does, is pushed off by the end of its group, and is gone
/// once the group is (Flutter #178808).
#[test]
fn harness_a_pinned_header_in_a_group_leaves_with_its_group() {
    let axis = AxisDirection::TopToBottom;
    for kind in GROUP_HEADERS {
        let group = sliver_node(RenderSliverMainAxisGroup::new())
            .label("group")
            .child(kind.node(30.0, "header", "child"))
            .child(adapted(axis, 100.0, "content"));
        let mut run = frame(
            axis,
            viewport(axis, 0.0, [group, adapted(axis, 500.0, "after")]),
        );
        let scroll_extent = run.sliver_geometry(run.id("group")).scroll_extent;
        assert_eq!(scroll_extent, 130.0, "{kind:?}");
        for pixels in [0.0, 50.0, 110.0, 125.0] {
            scroll_to(&mut run, pixels);
            let case = format!("{kind:?} at {pixels}");
            let extent = kind.extent_at(30.0, pixels);
            let remaining = scroll_extent - pixels;
            let top = (remaining - extent).min(0.0);
            assert_eq!(
                origin_in_root(&run, run.id("child")).y,
                top,
                "{case}: the header is pinned inside its group"
            );
            assert!(
                hits(&run, "child", Point::new(10.0, top + extent - 1.0)),
                "{case}"
            );
            assert!(
                !hits(&run, "child", Point::new(10.0, top + extent + 1.0)),
                "{case}"
            );
        }
        scroll_to(&mut run, 200.0);
        assert!(
            !hits(&run, "child", Point::new(10.0, 1.0))
                && hits(&run, "after", Point::new(10.0, 1.0)),
            "{kind:?}: the header left with its group"
        );
    }
}

/// Two pinned headers in one main-axis group stack at the viewport's leading
/// edge, the second below the first (Flutter #155758).
#[test]
fn harness_two_pinned_headers_in_one_group_stack() {
    let axis = AxisDirection::TopToBottom;
    for kind in GROUP_HEADERS {
        let group = sliver_node(RenderSliverMainAxisGroup::new())
            .child(kind.node(30.0, "first_header", "first"))
            .child(kind.node(20.0, "second_header", "second"))
            .child(adapted(axis, 300.0, "content"));
        let mut run = frame(
            axis,
            viewport(axis, 0.0, [group, adapted(axis, 500.0, "after")]),
        );
        for pixels in [60.0, 150.0] {
            scroll_to(&mut run, pixels);
            let case = format!("{kind:?} at {pixels}");
            let first = origin_in_root(&run, run.id("first")).y;
            let first_extent = run.box_geometry(run.id("first")).height;
            assert_eq!(first, 0.0, "{case}: the first header is pinned");
            assert_eq!(
                origin_in_root(&run, run.id("second")).y,
                first + first_extent,
                "{case}: the second header stacks below the first"
            );
            let second_extent = run.box_geometry(run.id("second")).height;
            assert!(
                hits(
                    &run,
                    "second",
                    Point::new(10.0, first_extent + second_extent - 1.0)
                ),
                "{case}"
            );
        }
    }
}

/// A pinned header in a cross-axis group after a pinned sliver sits below that
/// sliver once both are pinned (Flutter #134535, #147704).
#[test]
fn harness_a_pinned_header_in_a_cross_axis_group_sits_below_a_preceding_pinned_sliver() {
    let axis = AxisDirection::TopToBottom;
    for kind in GROUP_HEADERS {
        let group = sliver_node(RenderSliverCrossAxisGroup::new())
            .child(kind.node(30.0, "header", "child"))
            .child(adapted(axis, 300.0, "content"));
        let mut run =
            frame(
                axis,
                viewport(
                    axis,
                    0.0,
                    [
                        sliver_node(RenderSliverPinnedPersistentHeader::new(40.0, 40.0))
                            .child(leaf(axis, 40.0, "preceding")),
                        group,
                        adapted(axis, 500.0, "after"),
                    ],
                ),
            );
        for pixels in [20.0, 100.0] {
            scroll_to(&mut run, pixels);
            let case = format!("{kind:?} at {pixels}");
            assert_eq!(
                origin_in_root(&run, run.id("child")).y,
                40.0,
                "{case}: the header sits below the preceding pinned sliver"
            );
            let extent = run.box_geometry(run.id("child")).height;
            assert!(
                hits(&run, "child", Point::new(5.0, 40.0 + extent - 1.0)),
                "{case}"
            );
            assert!(hits(&run, "preceding", Point::new(5.0, 39.0)), "{case}");
        }
    }
}

// =============================================================================
// RenderSliverFloatingHeader
// =============================================================================

/// A floating header over a child `main` long, labelled `header` and `child`,
/// snapping with `controller` when one is given.
fn floating(
    axis: AxisDirection,
    main: f64,
    frame: &HeaderFrameRecord,
    controller: Option<AnimationController>,
) -> TreeNode {
    sliver_node(RenderSliverFloatingHeader::new(frame.clone(), controller))
        .label("header")
        .child(leaf(axis, main, "child"))
}

/// Scrolls the viewport labelled `viewport` to `pixels` by a user scroll moving
/// in `direction`, and runs a frame.
fn user_scroll_to(run: &mut FrameRun, pixels: f64, direction: ScrollDirection) {
    let (position, writer) = ScrollPosition::with_writer(pixels);
    writer.set_is_scrolling(direction != ScrollDirection::Idle);
    writer.set_user_scroll_direction(direction);
    let viewport = run.id("viewport");
    run.update::<RenderViewport<ScrollPosition>>(viewport, |viewport| {
        let _impact = viewport.set_offset(position);
    });
    run.pump();
}

/// The floating header's effective scroll offset after the last frame: the
/// `effective_scroll_offset` fact its layout reports in the `Layout` record.
fn effective_of(run: &FrameRun) -> f64 {
    layout_line(run, "RenderSliverFloatingHeader")
        .split("  ")
        .find_map(|field| field.strip_prefix("effective_scroll_offset="))
        .expect("the header was laid out")
        .parse::<f64>()
        .expect("the fact is a number")
}

/// The distance from the viewport's leading edge along `axis` to the leading
/// edge of the node `id`, which is `main` long.
fn leading_edge(run: &FrameRun, axis: AxisDirection, id: RenderId, main: f64) -> f64 {
    let origin = origin_in_root(run, id);
    match axis {
        AxisDirection::TopToBottom => origin.y,
        AxisDirection::LeftToRight => origin.x,
        AxisDirection::BottomToTop => MAIN - origin.y - main,
        AxisDirection::RightToLeft => MAIN - origin.x - main,
    }
}

/// A floating header scrolls away with the content, and a scroll back toward
/// the start returns it by the distance scrolled, wherever the content is,
/// with its child sliding in from the viewport's leading edge, in the four
/// axis directions. A scroll toward the end while it shows hides it at the
/// rate the content moves; a scroll toward the start that is not a reveal
/// moves nothing. The header returns over the content after it, which keeps
/// its place; with `FloatingHeaderSnapMode::Scroll` it pushes that content.
/// Each layout writes a minimum of zero and the child's extent to its record.
#[test]
fn harness_floating_header_returns_by_the_distance_scrolled_back() {
    use ScrollDirection::{Forward, Idle, Reverse};
    for axis in AXES {
        let record = HeaderFrameRecord::new();
        let mut run = frame(
            axis,
            viewport(
                axis,
                0.0,
                [
                    floating(axis, 50.0, &record, None),
                    adapted(axis, 500.0, "after"),
                ],
            ),
        );
        let child = run.id("child");
        let after = run.id("after");
        // The real offset, its direction, the effective offset, the paint
        // and layout extents, and where the child and `after` begin.
        let steps = [
            (0.0, Idle, 0.0, 50.0, 50.0, 0.0, 50.0, "at rest"),
            (
                30.0,
                Reverse,
                30.0,
                20.0,
                20.0,
                -30.0,
                20.0,
                "leaves with the content",
            ),
            (
                20.0,
                Idle,
                20.0,
                30.0,
                30.0,
                -20.0,
                30.0,
                "at its place, not a reveal: the real offset holds it",
            ),
            (
                20.0,
                Reverse,
                20.0,
                30.0,
                30.0,
                -20.0,
                30.0,
                "scrolled with the content",
            ),
            (
                200.0,
                Reverse,
                200.0,
                0.0,
                0.0,
                -150.0,
                -150.0,
                "scrolled away",
            ),
            (
                180.0,
                Forward,
                30.0,
                20.0,
                0.0,
                -30.0,
                -130.0,
                "returns by 20",
            ),
            (150.0, Forward, 0.0, 50.0, 0.0, 0.0, -100.0, "returns whole"),
            (140.0, Forward, 0.0, 50.0, 0.0, 0.0, -90.0, "stays whole"),
            (
                170.0,
                Reverse,
                30.0,
                20.0,
                0.0,
                -30.0,
                -120.0,
                "hides as content moves",
            ),
            (165.0, Idle, 30.0, 20.0, 0.0, -30.0, -115.0, "not a reveal"),
        ];
        for (pixels, direction, effective, paint, layout, child_at, after_at, why) in steps {
            user_scroll_to(&mut run, pixels, direction);
            let case = format!("{axis:?} at {pixels} {direction:?}: {why}");
            assert_eq!(effective_of(&run), effective, "{case}");
            let geometry = run.sliver_geometry(run.id("header"));
            assert_eq!(geometry.validation_error(), None, "{case}");
            assert_eq!(geometry.scroll_extent, 50.0, "{case}");
            assert_eq!(geometry.max_paint_extent, 50.0, "{case}");
            assert_eq!(
                (geometry.paint_extent, geometry.layout_extent),
                (paint, layout),
                "{case}"
            );
            assert_eq!(geometry.paint_origin, 0.0, "{case}");
            assert!(geometry.has_visual_overflow, "{case}");
            if paint > 0.0 {
                assert_eq!(leading_edge(&run, axis, child, 50.0), child_at, "{case}");
                assert!(hits(&run, "child", at(axis, paint - 1.0, 10.0)), "{case}");
            } else {
                assert_eq!(
                    leading_edge(&run, axis, child, 50.0),
                    -50.0,
                    "{case}: a hidden child ends at the paint origin"
                );
            }
            assert!(!hits(&run, "child", at(axis, paint + 1.0, 10.0)), "{case}");
            assert!(hits(&run, "after", at(axis, paint + 1.0, 10.0)), "{case}");
            assert_eq!(leading_edge(&run, axis, after, 500.0), after_at, "{case}");
            let written = layout_of(&record);
            assert_eq!(
                (
                    written.min_extent(),
                    written.max_extent(),
                    written.is_scrolled_under()
                ),
                (0.0, 50.0, pixels > 0.0),
                "{case}"
            );
            assert!(
                layout_line(&run, "RenderSliverFloatingHeader").contains("  measured=true"),
                "{case}"
            );
        }

        // Pushing the content: the layout extent is the paint extent.
        let id = run.id("header");
        run.update::<RenderSliverFloatingHeader>(id, |header| {
            let impact = header.set_snap_mode(FloatingHeaderSnapMode::Scroll);
            assert_eq!(impact, RenderUpdateImpact::LAYOUT, "{axis:?}");
            let unchanged = header.set_snap_mode(FloatingHeaderSnapMode::Scroll);
            assert_eq!(unchanged, RenderUpdateImpact::NONE, "{axis:?}");
        });
        run.pump();
        let configured = seam::configuration(run.owner());
        assert!(
            configured.lines().map(str::trim_start).any(|line| {
                line.starts_with("RenderSliverFloatingHeader ")
                    && line.contains(r#"snap_mode="scroll""#)
            }),
            "{axis:?}: {configured}"
        );
        let geometry = run.sliver_geometry(run.id("header"));
        assert_eq!(
            (geometry.paint_extent, geometry.layout_extent),
            (20.0, 20.0),
            "{axis:?}: the scroll mode pushes the content"
        );
        assert_eq!(
            leading_edge(&run, axis, after, 500.0),
            -95.0,
            "{axis:?}: `after` moves down by the header's 20"
        );
    }

    // A header with no child takes no space and writes a zero extent.
    let axis = AxisDirection::TopToBottom;
    let record = HeaderFrameRecord::new();
    let run = frame(
        axis,
        viewport(
            axis,
            0.0,
            [
                sliver_node(RenderSliverFloatingHeader::new(record.clone(), None)).label("header"),
                adapted(axis, 500.0, "after"),
            ],
        ),
    );
    assert!(run.sliver_geometry(run.id("header")).is_zero());
    assert_eq!(layout_of(&record).max_extent(), 0.0);
    assert!(hits(&run, "after", at(axis, 1.0, 10.0)));

    // Past the viewport's trailing edge, inside its cache area: the header
    // paints nothing and takes its child's extent of cache.
    let record = HeaderFrameRecord::new();
    let run = frame(
        axis,
        viewport(
            axis,
            0.0,
            [
                adapted(axis, 150.0, "before"),
                floating(axis, 30.0, &record, None),
            ],
        ),
    );
    let geometry = run.sliver_geometry(run.id("header"));
    assert_eq!(
        (geometry.paint_extent, geometry.cache_extent),
        (0.0, 30.0),
        "a header in the cache area"
    );
}

/// A floating header after a pinned sliver returns below it, by the distance
/// scrolled back, and hides under it again as the content moves on, in the
/// four axis directions: it paints from the overlap the pinned sliver leaves,
/// its child slides out from under that sliver's trailing edge, and the
/// pinned sliver keeps the hits on what it covers. A child longer than the
/// room after the overlap paints only that room.
#[test]
fn harness_floating_header_returns_under_a_preceding_pinned_sliver() {
    use ScrollDirection::{Forward, Reverse};
    for axis in AXES {
        for (child_main, room) in [(50.0, 70.0), (90.0, 70.0)] {
            let mut run = frame(
                axis,
                viewport(
                    axis,
                    0.0,
                    [
                        sliver_node(RenderPinnedHeaderSliver::new(HeaderFrameRecord::new()))
                            .label("pinned")
                            .child(leaf(axis, 30.0, "bar")),
                        floating(axis, child_main, &HeaderFrameRecord::new(), None),
                        adapted(axis, 1_000.0, "after"),
                    ],
                ),
            );
            let child = run.id("child");
            // The real offset, its direction, and what of the child shows.
            let steps = [
                (400.0, Reverse, 0.0, "hidden under the pinned sliver"),
                (380.0, Forward, 20.0, "returns by 20 below it"),
                (390.0, Reverse, 10.0, "hides as the content moves"),
                (300.0, Forward, child_main, "returns whole"),
            ];
            for (pixels, direction, shown, why) in steps {
                user_scroll_to(&mut run, pixels, direction);
                let case = format!("{axis:?} over {child_main} at {pixels} {direction:?}: {why}");
                let geometry = run.sliver_geometry(run.id("header"));
                assert_eq!(geometry.validation_error(), None, "{case}");
                let paint = shown.min(room);
                assert_eq!(
                    geometry.paint_origin, 30.0,
                    "{case}: below the pinned sliver"
                );
                assert_eq!(geometry.paint_extent, paint, "{case}");
                assert!(hits(&run, "bar", at(axis, 29.0, 10.0)), "{case}");
                if paint > 0.0 {
                    assert_eq!(
                        leading_edge(&run, axis, child, child_main),
                        30.0 + shown - child_main,
                        "{case}: the child's trailing edge follows what shows"
                    );
                    assert!(hits(&run, "child", at(axis, 31.0, 10.0)), "{case}");
                    assert!(
                        hits(&run, "child", at(axis, 30.0 + paint - 1.0, 10.0)),
                        "{case}"
                    );
                }
                if 30.0 + paint < MAIN {
                    assert!(
                        hits(&run, "after", at(axis, 30.0 + paint + 1.0, 10.0)),
                        "{case}"
                    );
                } else {
                    assert!(!hits(&run, "after", at(axis, MAIN - 1.0, 10.0)), "{case}");
                }
            }
            // At its place, under no overlap, a child longer than the room
            // takes only the room of the layout too.
            user_scroll_to(&mut run, 0.0, Forward);
            let case = format!("{axis:?} over {child_main} at rest");
            let geometry = run.sliver_geometry(run.id("header"));
            assert_eq!(geometry.validation_error(), None, "{case}");
            let paint = child_main.min(room);
            assert_eq!(
                (
                    geometry.paint_origin,
                    geometry.paint_extent,
                    geometry.layout_extent
                ),
                (0.0, paint, paint),
                "{case}"
            );
        }
    }
}

/// The persistent floating headers return below a preceding pinned sliver as the child-sized one
/// does: 20 px scrolled back show 20 px of the header, all of them clear of that sliver. The one
/// that stays pinned keeps its minimum there while the other is hidden.
#[test]
fn harness_persistent_floating_headers_return_under_a_preceding_pinned_sliver() {
    use ScrollDirection::{Forward, Reverse};
    for axis in AXES {
        for (pins, min) in [(false, 0.0), (true, 10.0)] {
            let header = if pins {
                sliver_node(RenderSliverFloatingPinnedPersistentHeader::new(
                    min, 50.0, None,
                ))
            } else {
                sliver_node(RenderSliverFloatingPersistentHeader::new(min, 50.0, None))
            };
            let mut run = frame(
                axis,
                viewport(
                    axis,
                    0.0,
                    [
                        sliver_node(RenderPinnedHeaderSliver::new(HeaderFrameRecord::new()))
                            .label("pinned")
                            .child(leaf(axis, 30.0, "bar")),
                        header.label("header").child(leaf(axis, 1_000.0, "child")),
                        adapted(axis, 1_000.0, "after"),
                    ],
                ),
            );
            for (pixels, direction, shown) in [(400.0, Reverse, min), (380.0, Forward, 20.0)] {
                user_scroll_to(&mut run, pixels, direction);
                let case = format!("{axis:?}, pins {pins}, at {pixels} {direction:?}");
                let geometry = run.sliver_geometry(run.id("header"));
                assert_eq!(geometry.paint_origin, 30.0, "{case}");
                assert_eq!(geometry.paint_extent, shown, "{case}");
                assert_eq!(geometry.layout_extent, 0.0, "{case}");
                assert!(hits(&run, "bar", at(axis, 29.0, 10.0)), "{case}");
                if shown > 0.0 {
                    assert!(hits(&run, "child", at(axis, 31.0, 10.0)), "{case}");
                    assert!(hits(&run, "child", at(axis, 29.0 + shown, 10.0)), "{case}");
                }
                assert!(hits(&run, "after", at(axis, 31.0 + shown, 10.0)), "{case}");
            }
        }
    }
}

/// A pinned header whose child stands shorter than the header is still as long as the room it
/// takes from the layout, so what follows is placed where the header ends.
#[test]
fn harness_pinned_persistent_header_paints_the_room_it_takes_over_a_short_child() {
    for axis in AXES {
        let run = frame(
            axis,
            viewport(
                axis,
                0.0,
                [
                    sliver_node(RenderSliverPinnedPersistentHeader::new(20.0, 60.0))
                        .label("header")
                        .child(leaf(axis, 25.0, "child")),
                    adapted(axis, 1_000.0, "after"),
                ],
            ),
        );
        let geometry = run.sliver_geometry(run.id("header"));
        assert_eq!(geometry.content_contract_violation(), None, "{axis:?}");
        assert_eq!(
            (geometry.layout_extent, geometry.paint_extent),
            (60.0, 60.0),
            "{axis:?}"
        );
        assert_eq!(
            leading_edge(&run, axis, run.id("child"), 25.0),
            0.0,
            "{axis:?}: the child stays at the leading edge"
        );
    }
}

/// A settle snaps a partly shown floating header to the nearer edge over the
/// configured duration: open when more than half of it shows, hidden
/// otherwise. A header shown whole or hidden, or still at its own place,
/// does not snap; a stop halts a snap in flight; a command is applied once
/// per epoch; a real scroll after a snap moves the header from where the
/// snap left it. A header with no controller does not snap. The controller
/// asks an attached header for layout as it moves, and a removed header
/// hears none. A settle keeps the direction of the scroll that ended, so a
/// wheel scroll back after it reveals.
#[test]
fn harness_floating_header_snaps_open_when_released_past_half() {
    use ScrollDirection::{Forward, Idle, Reverse};
    use flui_animation::__runtime::VsyncDriver;
    use flui_animation::{Animation, MotionClock, SharedCurve, curves};
    use std::time::Duration;

    let axis = AxisDirection::TopToBottom;
    let driver = VsyncDriver::new();
    let mut clock = MotionClock::new();
    let mut elapsed = 0;
    let mut tick = |run: &mut FrameRun, millis: u64| {
        elapsed += millis;
        driver.tick_all(&clock.frame(Duration::from_millis(elapsed)));
        run.pump();
    };
    let settle = |run: &mut FrameRun, epoch: u64, action: SnapAction| {
        let id = run.id("header");
        run.update::<RenderSliverFloatingHeader>(id, |header| {
            let _impact = header.apply_snap_command(SnapCommand { epoch, action });
        });
        run.pump();
    };
    let mount = |controller: Option<AnimationController>| {
        let mut run = frame(
            axis,
            viewport(
                axis,
                0.0,
                [
                    floating(axis, 50.0, &HeaderFrameRecord::new(), controller),
                    adapted(axis, 1_000.0, "after"),
                ],
            ),
        );
        let id = run.id("header");
        run.update::<RenderSliverFloatingHeader>(id, |header| {
            header.set_snap_configuration(FloatingHeaderSnapConfiguration::new(
                SharedCurve::new(curves::LINEAR),
                Duration::from_millis(100),
            ));
        });
        run
    };
    let controller =
        || AnimationController::builder(Duration::from_millis(1)).build_on(Some(driver.vsync()));

    // 30 of 50 shows: past half, the header snaps open over 100 ms while the
    // offset stays.
    let snap = controller();
    let mut run = mount(Some(snap.controller().clone()));
    user_scroll_to(&mut run, 300.0, Reverse);
    user_scroll_to(&mut run, 270.0, Forward);
    assert_eq!(effective_of(&run), 20.0, "premise: 30 shows");
    settle(&mut run, 1, SnapAction::Settle(Forward));
    tick(&mut run, 0);
    tick(&mut run, 50);
    assert_eq!(effective_of(&run), 10.0, "half way through the snap");
    assert_eq!(run.sliver_geometry(run.id("header")).paint_extent, 40.0);
    tick(&mut run, 50);
    tick(&mut run, 16);
    assert_eq!(effective_of(&run), 0.0, "the header snapped open");
    assert_eq!(run.sliver_geometry(run.id("header")).paint_extent, 50.0);
    // The same epoch again starts nothing; a real scroll moves the header
    // from where the snap left it.
    settle(&mut run, 1, SnapAction::Settle(Reverse));
    tick(&mut run, 50);
    assert_eq!(effective_of(&run), 0.0, "an applied epoch is refused");
    user_scroll_to(&mut run, 280.0, Reverse);
    assert_eq!(effective_of(&run), 10.0, "the scroll is not pulled back");
    user_scroll_to(&mut run, 290.0, Reverse);
    assert_eq!(effective_of(&run), 20.0, "nor is the next one");
    // 30 of 50 shows again, and the applied epoch still starts nothing.
    settle(&mut run, 1, SnapAction::Settle(Forward));
    tick(&mut run, 0);
    tick(&mut run, 116);
    assert_eq!(
        effective_of(&run),
        20.0,
        "an applied epoch is refused while the header is partly shown"
    );

    // 20 of 50 shows: the header snaps hidden, whatever the direction.
    let snap = controller();
    let mut run = mount(Some(snap.controller().clone()));
    user_scroll_to(&mut run, 300.0, Reverse);
    user_scroll_to(&mut run, 280.0, Forward);
    settle(&mut run, 1, SnapAction::Settle(Forward));
    tick(&mut run, 0);
    tick(&mut run, 50);
    assert_eq!(effective_of(&run), 40.0, "half way to hidden");
    // A stop halts it where it is.
    settle(&mut run, 2, SnapAction::Stop);
    tick(&mut run, 50);
    assert_eq!(effective_of(&run), 40.0, "stopped");
    settle(&mut run, 3, SnapAction::Settle(Idle));
    tick(&mut run, 0);
    assert_eq!(
        effective_of(&run),
        40.0,
        "the next snap starts where the stop left the header"
    );
    tick(&mut run, 100);
    tick(&mut run, 16);
    assert_eq!(
        effective_of(&run),
        280.0,
        "the header snapped hidden, where the real offset takes over"
    );
    assert_eq!(run.sliver_geometry(run.id("header")).paint_extent, 0.0);

    // A child that grows while the header snaps hidden moves the snap's end
    // to where the grown header hides.
    let snap = controller();
    let mut run = mount(Some(snap.controller().clone()));
    user_scroll_to(&mut run, 300.0, Reverse);
    user_scroll_to(&mut run, 280.0, Forward);
    settle(&mut run, 1, SnapAction::Settle(Forward));
    tick(&mut run, 0);
    tick(&mut run, 50);
    assert_eq!(effective_of(&run), 40.0, "premise: half way to hidden");
    let child = run.id("child");
    run.update::<RenderColoredBox>(child, |leaf| {
        let _impact = leaf.set_preferred_size(sized(axis, 80.0, CROSS));
    });
    run.pump();
    tick(&mut run, 50);
    tick(&mut run, 16);
    assert_eq!(
        run.sliver_geometry(run.id("header")).paint_extent,
        0.0,
        "the grown header snapped hidden, at {}",
        effective_of(&run)
    );

    // A settle delivered before the layout of the scroll's last steps is
    // decided by that layout: from where the header shows once they are in.
    type Returns = &'static [(f64, ScrollDirection)];
    let late: [(&str, Returns, f64); 2] = [
        ("hidden, then 30 returned", &[(300.0, Reverse)], 270.0),
        (
            "20 shown, then 20 more returned",
            &[(300.0, Reverse), (280.0, Forward)],
            260.0,
        ),
    ];
    for (case, scrolls, last) in late {
        let snap = controller();
        let mut run = mount(Some(snap.controller().clone()));
        for &(pixels, direction) in scrolls {
            user_scroll_to(&mut run, pixels, direction);
        }
        let (position, _writer) = ScrollPosition::with_writer(last);
        let viewport = run.id("viewport");
        run.update::<RenderViewport<ScrollPosition>>(viewport, |viewport| {
            let _impact = viewport.set_offset(position);
        });
        let id = run.id("header");
        run.update::<RenderSliverFloatingHeader>(id, |header| {
            let _impact = header.apply_snap_command(SnapCommand {
                epoch: 1,
                action: SnapAction::Settle(Forward),
            });
        });
        run.pump();
        tick(&mut run, 0);
        tick(&mut run, 116);
        assert_eq!(
            effective_of(&run),
            0.0,
            "{case}: more than half shows once the last steps are in, so it snaps open"
        );
    }

    // A stop admitted before that layout drops the settle.
    let snap = controller();
    let mut run = mount(Some(snap.controller().clone()));
    user_scroll_to(&mut run, 300.0, Reverse);
    user_scroll_to(&mut run, 270.0, Forward);
    let id = run.id("header");
    run.update::<RenderSliverFloatingHeader>(id, |header| {
        for (epoch, action) in [(1, SnapAction::Settle(Forward)), (2, SnapAction::Stop)] {
            let _impact = header.apply_snap_command(SnapCommand { epoch, action });
        }
    });
    run.pump();
    tick(&mut run, 0);
    assert!(
        !snap.controller().is_animating(),
        "a stop before the layout starts no snap"
    );

    // Exactly half is not past half.
    let snap = controller();
    let mut run = mount(Some(snap.controller().clone()));
    user_scroll_to(&mut run, 300.0, Reverse);
    user_scroll_to(&mut run, 275.0, Forward);
    settle(&mut run, 1, SnapAction::Settle(Forward));
    tick(&mut run, 0);
    tick(&mut run, 116);
    assert_eq!(
        run.sliver_geometry(run.id("header")).paint_extent,
        0.0,
        "half hides"
    );

    // No snap: shown whole, hidden, at its own place, without a controller.
    // `Scrolls` are the real offsets and directions of the scrolls before the
    // settle.
    type Scrolls = &'static [(f64, ScrollDirection)];
    let returned: Scrolls = &[(300.0, Reverse), (270.0, Forward)];
    let unsnapped: [(&str, Scrolls, bool); 5] = [
        ("shown whole", &[(300.0, Reverse), (150.0, Forward)], true),
        ("hidden", &[(300.0, Reverse)], true),
        (
            "at its place, more than half shown",
            &[(10.0, Reverse)],
            true,
        ),
        (
            "at its place, less than half shown",
            &[(30.0, Reverse)],
            true,
        ),
        ("no controller", returned, false),
    ];
    for (case, scrolls, controlled) in unsnapped {
        let snap = controller();
        let mut run = mount(controlled.then(|| snap.controller().clone()));
        for &(pixels, direction) in scrolls {
            user_scroll_to(&mut run, pixels, direction);
        }
        let before = effective_of(&run);
        settle(&mut run, 1, SnapAction::Settle(Forward));
        tick(&mut run, 0);
        assert!(!snap.controller().is_animating(), "{case}: no snap starts");
        tick(&mut run, 116);
        assert_eq!(effective_of(&run), before, "{case}: no snap");
    }

    // A settle keeps the direction of the scroll that ended, so a wheel
    // scroll toward the start, which names no direction, still reveals.
    let mut run = mount(None);
    user_scroll_to(&mut run, 300.0, Reverse);
    settle(&mut run, 1, SnapAction::Settle(Forward));
    user_scroll_to(&mut run, 280.0, Idle);
    assert_eq!(
        effective_of(&run),
        30.0,
        "the header returns by 20 after a settle of a startward scroll"
    );

    // The controller asks an attached header for layout as it moves, and a
    // removed header hears none.
    let snap = controller();
    let mut run = mount(Some(snap.controller().clone()));
    let id = run.id("header");
    let clean = run.owner().layout_roots_total();
    snap.controller()
        .set_value(0.25)
        .expect("no build is running");
    run.pump();
    assert!(
        run.owner().layout_roots_total() > clean,
        "the controller asks for layout"
    );
    run.owner_mut().remove_render_object(id);
    run.pump();
    snap.controller()
        .set_value(0.75)
        .expect("no build is running");
    assert_eq!(
        run.owner_mut().drain_pending_dirty(),
        0,
        "a removed header asks for no layout"
    );
}

/// A resizing header without a maximum prototype whose child wraps a descendant
/// that becomes layout-poisoned at one cross-axis extent and recovers when the
/// viewport resizes to another must not cache the poisoned descendant's
/// zero-based intrinsic answer as the header's maximum.
#[test]
fn harness_resizing_header_does_not_cache_poisoned_descendant_intrinsic_across_resize_recovery() {
    use std::cell::Cell;
    use std::rc::Rc;

    use flui_foundation::Leaf;
    use flui_foundation::geometry::EdgeInsets;
    use flui_objects::RenderPadding;

    /// A leaf with intrinsic height 90 that fails layout when `fail_narrow` is
    /// set and `max_width <= CROSS`, and recovers when resized wider.
    struct ResizeRecoveringLeaf {
        fail_narrow: Rc<Cell<bool>>,
    }

    impl flui_foundation::inspect::Inspect for ResizeRecoveringLeaf {
        fn kind(&self) -> &'static str {
            "ResizeRecoveringLeaf"
        }
        fn inspect(&self, _out: &mut flui_foundation::inspect::Fields<'_>) {}
    }

    impl RenderBox for ResizeRecoveringLeaf {
        type Arity = Leaf;
        type ParentData = BoxParentData;

        fn perform_layout(
            &mut self,
            ctx: &mut BoxLayoutContext<'_, Leaf, BoxParentData>,
        ) -> RenderResult<Size> {
            let c = *ctx.constraints();
            assert!(
                !(self.fail_narrow.get() && c.max_width <= CROSS),
                "simulated narrow layout failure"
            );
            Ok(c.constrain(Size::new(c.max_width, 90.0)))
        }

        fn compute_max_intrinsic_height(
            &self,
            _width: f64,
            _ctx: &mut BoxIntrinsicsContext<'_>,
        ) -> RenderResult<f64> {
            Ok(90.0)
        }
    }

    let axis = AxisDirection::TopToBottom;
    let fail_narrow = Rc::new(Cell::new(false));
    let record = HeaderFrameRecord::new();
    let header = sliver_node(RenderSliverResizingHeader::new(
        record.clone(),
        HeaderPrototypes {
            min_extent: true,
            max_extent: false,
        },
    ))
    .label("header")
    .child(
        box_node(Mounted::new(RenderPadding::new(EdgeInsets::ZERO)))
            .label("wrapper")
            .child(
                box_node(ResizeRecoveringLeaf {
                    fail_narrow: Rc::clone(&fail_narrow),
                })
                .label("leaf"),
            ),
    )
    .child(leaf(axis, 20.0, "min"));

    let mut run = frame(
        axis,
        viewport(axis, 0.0, [header, adapted(axis, 500.0, "after")]),
    );
    let initial = layout_of(&record);
    assert_eq!(
        (initial.min_extent(), initial.max_extent()),
        (20.0, 90.0),
        "premise: healthy layout measures 20..90"
    );

    // Poison the descendant at the narrow width (CROSS).
    let leaf_id = run.id("leaf");
    fail_narrow.set(true);
    for _ in 0..8 {
        run.owner_mut().mark_needs_layout(leaf_id);
        run.pump();
    }
    assert!(
        run.owner().is_layout_poisoned(leaf_id),
        "premise: leaf is layout-poisoned before resize"
    );

    // Resize the viewport to a wider cross-axis extent (CROSS + 100.0) where
    // `wrapper` has no cached intrinsic answer and `leaf` recovers under the
    // new constraints during child layout.
    let wider = Size::new(CROSS + 100.0, MAIN);
    run.owner_mut()
        .set_root_constraints(Some(BoxConstraints::tight(wider)));
    run.pump();
    assert!(
        !run.owner().is_layout_poisoned(leaf_id),
        "premise: leaf recovered under the wider constraints"
    );
    let after_resize = layout_of(&record);
    assert_eq!(
        after_resize.max_extent(),
        90.0,
        "header keeps its measured maximum instead of collapsing to minimum on the degraded resize pass"
    );

    // On the next layout at the wider width, `wrapper` must NOT have cached
    // the poisoned 0.0 answer: it re-queries the recovered leaf and measures 90.
    let header_id = run.id("header");
    run.owner_mut().mark_needs_layout(header_id);
    run.pump();
    let recovered = layout_of(&record);
    assert_eq!(
        (recovered.min_extent(), recovered.max_extent()),
        (20.0, 90.0),
        "header measures the recovered 90.0 maximum, not a stale 0.0/20.0 cache"
    );
}

/// A floating persistent header whose settle command is delivered before the layout of the
/// scroll's last step decides its snap after that layout advances the effective scroll offset,
/// not from the previous layout's offset. Covers both `RenderSliverFloatingPersistentHeader` and
/// `RenderSliverFloatingPinnedPersistentHeader`, including:
/// - a last scroll step that reaches the fully-open edge starts no snap,
/// - a last scroll step that reveals part of the header starts the snap from that revealed
///   offset rather than jumping back to the prior layout's offset,
/// - a `Stop` admitted before that layout drops the owed settle.
#[test]
fn harness_floating_persistent_header_settle_waits_for_the_last_scroll_steps_layout() {
    use flui_animation::__runtime::VsyncDriver;
    use flui_animation::{Animation, MotionClock, SharedCurve, curves};
    use flui_objects::{
        RenderSliverFloatingPersistentHeader, RenderSliverFloatingPinnedPersistentHeader,
    };
    use flui_rendering::view::ScrollDirection::{Forward, Reverse};
    use std::time::Duration;

    let driver = VsyncDriver::new();
    let mut clock = MotionClock::new();
    let mut elapsed = 0;
    let mut tick = |run: &mut FrameRun, millis: u64| {
        elapsed += millis;
        driver.tick_all(&clock.frame(Duration::from_millis(elapsed)));
        run.pump();
    };
    let controller =
        || AnimationController::builder(Duration::from_millis(1)).build_on(Some(driver.vsync()));
    let scrolled = |pixels: f64, direction: ScrollDirection| -> ScrollPosition {
        let (position, writer) = ScrollPosition::with_writer(pixels);
        writer.set_is_scrolling(direction != ScrollDirection::Idle);
        writer.set_user_scroll_direction(direction);
        position
    };

    macro_rules! check {
        ($header:ty) => {{
            // Case 1: 40px hidden (effective=40), last scroll step moves 40px Forward to fully
            // open (effective=0) and settles in the same frame before layout. Must start no snap.
            let snap = controller();
            let header = <$header>::new(40.0, 120.0, Some(snap.controller().clone()))
                .with_snap_configuration(FloatingHeaderSnapConfiguration::new(
                    SharedCurve::new(curves::LINEAR),
                    Duration::from_millis(200),
                ));
            let mut run = frame(
                AxisDirection::TopToBottom,
                viewport(
                    AxisDirection::TopToBottom,
                    0.0,
                    [
                        sliver_node(header)
                            .label("header")
                            .child(box_node(RenderColoredBox::red(300.0, 1000.0))),
                        adapted(AxisDirection::TopToBottom, 2_000.0, "after"),
                    ],
                ),
            );
            let (header_id, vp_id) = (run.id("header"), run.id("viewport"));
            for &(pixels, dir) in &[(300.0, Reverse), (220.0, Forward)] {
                run.update::<RenderViewport<ScrollPosition>>(vp_id, |vp| {
                    let _ = vp.set_offset(scrolled(pixels, dir));
                });
                run.pump();
            }
            // Effective is 40.0 (80px shown). Now scroll 40px Forward (to 180.0) and deliver
            // Settle(Forward) before layout runs.
            run.update::<RenderViewport<ScrollPosition>>(vp_id, |vp| {
                let _ = vp.set_offset(scrolled(180.0, Forward));
            });
            run.update::<$header>(header_id, |h| {
                let _ = h.apply_snap_command(SnapCommand {
                    epoch: 1,
                    action: SnapAction::Settle(Forward),
                });
            });
            run.pump();
            assert!(
                !snap.controller().is_animating(),
                "{}: last scroll step reached fully open (effective=0), so settle must start no snap",
                stringify!($header)
            );

            // Case 2: hidden (effective=120), last scroll step reveals 40px (to 260.0, effective=80)
            // and settles in the same frame before layout. Snap must start from 80.0 (not 120.0),
            // so at half duration effective is 40.0 (paint_extent=80.0), not 60.0 (paint_extent=60.0).
            let snap = controller();
            let header = <$header>::new(40.0, 120.0, Some(snap.controller().clone()))
                .with_snap_configuration(FloatingHeaderSnapConfiguration::new(
                    SharedCurve::new(curves::LINEAR),
                    Duration::from_millis(200),
                ));
            let mut run = frame(
                AxisDirection::TopToBottom,
                viewport(
                    AxisDirection::TopToBottom,
                    0.0,
                    [
                        sliver_node(header)
                            .label("header")
                            .child(box_node(RenderColoredBox::red(300.0, 1000.0))),
                        adapted(AxisDirection::TopToBottom, 2_000.0, "after"),
                    ],
                ),
            );
            let (header_id, vp_id) = (run.id("header"), run.id("viewport"));
            run.update::<RenderViewport<ScrollPosition>>(vp_id, |vp| {
                let _ = vp.set_offset(scrolled(300.0, Reverse));
            });
            run.pump();
            run.update::<RenderViewport<ScrollPosition>>(vp_id, |vp| {
                let _ = vp.set_offset(scrolled(260.0, Forward));
            });
            run.update::<$header>(header_id, |h| {
                let _ = h.apply_snap_command(SnapCommand {
                    epoch: 1,
                    action: SnapAction::Settle(Forward),
                });
            });
            run.pump();
            assert!(
                snap.controller().is_animating(),
                "{}: partly revealed header must snap open",
                stringify!($header)
            );
            tick(&mut run, 0);
            tick(&mut run, 100);
            let paint_extent = run.sliver_geometry(header_id).paint_extent;
            assert!(
                (paint_extent - 80.0).abs() < 1.0,
                "{}: snap must start from post-step effective=80 (midpoint paint_extent ~80), got {paint_extent}",
                stringify!($header)
            );

            // Case 3: Stop admitted before layout drops the owed settle.
            let snap = controller();
            let header = <$header>::new(40.0, 120.0, Some(snap.controller().clone()))
                .with_snap_configuration(FloatingHeaderSnapConfiguration::new(
                    SharedCurve::new(curves::LINEAR),
                    Duration::from_millis(200),
                ));
            let mut run = frame(
                AxisDirection::TopToBottom,
                viewport(
                    AxisDirection::TopToBottom,
                    0.0,
                    [
                        sliver_node(header)
                            .label("header")
                            .child(box_node(RenderColoredBox::red(300.0, 1000.0))),
                        adapted(AxisDirection::TopToBottom, 2_000.0, "after"),
                    ],
                ),
            );
            let (header_id, vp_id) = (run.id("header"), run.id("viewport"));
            for &(pixels, dir) in &[(300.0, Reverse), (260.0, Forward)] {
                run.update::<RenderViewport<ScrollPosition>>(vp_id, |vp| {
                    let _ = vp.set_offset(scrolled(pixels, dir));
                });
                run.pump();
            }
            run.update::<$header>(header_id, |h| {
                let _ = h.apply_snap_command(SnapCommand {
                    epoch: 1,
                    action: SnapAction::Settle(Forward),
                });
                let _ = h.apply_snap_command(SnapCommand {
                    epoch: 2,
                    action: SnapAction::Stop,
                });
            });
            run.pump();
            assert!(
                !snap.controller().is_animating(),
                "{}: Stop before layout must drop the owed settle",
                stringify!($header)
            );
        }};
    }

    check!(RenderSliverFloatingPersistentHeader);
    check!(RenderSliverFloatingPinnedPersistentHeader);
}

/// A box `main` long along `axis` that counts its paints.
#[derive(Debug)]
pub(super) struct CountsPaints {
    size: Size,
    paints: Rc<Cell<usize>>,
}

impl CountsPaints {
    pub(super) fn long(axis: AxisDirection, main: f64, paints: &Rc<Cell<usize>>) -> Self {
        Self {
            size: sized(axis, main, CROSS),
            paints: paints.clone(),
        }
    }
}

impl Inspect for CountsPaints {
    fn kind(&self) -> &'static str {
        "CountsPaints"
    }

    fn inspect(&self, _out: &mut Fields<'_>) {}
}

impl RenderBox for CountsPaints {
    type Arity = Leaf;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Leaf, Self::ParentData>,
    ) -> RenderResult<Size> {
        Ok(ctx.constraints().constrain(self.size))
    }

    fn paint(&self, ctx: &mut PaintContext<'_, Leaf>) {
        self.paints.set(self.paints.get() + 1);
        let own = Rect::from_origin_size(Point::ZERO, ctx.size());
        ctx.canvas().draw_rect(own, &Paint::fill(Color::BLUE));
    }
}

/// What a header holds at the edge of the viewport is painted as it comes there and not again while
/// the content scrolls under it, whichever header it is, on its own or in a group, in the four axis
/// directions (ADR-0622 §5). It is drawn where it is hit.
///
/// Red-check: paint the child of each in the space of the rows.
/// ```diff
/// src/sliver/child_sized_header.rs
/// -        // It stands still while the space around it scrolls (ADR-0622 §5).
/// -        ctx.paint_child_in_own_space(self.stays);
/// +        ctx.paint_child();
/// ```
/// ```diff
/// src/sliver/child_sized_header.rs
/// -        // It stands or slides while the space around it scrolls (ADR-0622 §5).
/// -        ctx.paint_child_in_own_space(self.stays);
/// +        ctx.paint_child();
/// ```
/// ```diff
/// src/sliver/child_sized_header.rs
/// -        pass.show_in_own_space(0, kept_place::pinned(&constraints));
/// +        pass.show(0, None);
/// ```
/// ```diff
/// src/sliver/sliver_persistent_header.rs
/// -        // It stands still while the space around it scrolls (ADR-0622 §5).
/// -        ctx.paint_child_in_own_space(self.core.stays);
/// +        ctx.paint_child();
/// ```
/// ```diff
/// src/sliver/sliver_persistent_header.rs
/// -        // It stands or slides while the space around it scrolls (ADR-0622 §5).
/// -        ctx.paint_child_in_own_space(self.core.stays);
/// +        ctx.paint_child();
/// ```
#[test]
fn harness_a_header_at_the_edge_is_painted_once_while_the_content_scrolls() {
    use ScrollDirection::{Forward, Reverse};
    const HEADER: f64 = 30.0;
    let record = HeaderFrameRecord::new;
    type Kind = (&'static str, fn(HeaderFrameRecord) -> TreeNode);
    let kinds: [Kind; 6] = [
        ("pinned", |record| {
            sliver_node(RenderPinnedHeaderSliver::new(record))
        }),
        ("floating", |record| {
            sliver_node(RenderSliverFloatingHeader::new(record, None))
        }),
        ("resizing", |record| {
            let prototypes = HeaderPrototypes {
                min_extent: true,
                max_extent: true,
            };
            sliver_node(RenderSliverResizingHeader::new(record, prototypes))
        }),
        ("persistent, pinned", |_| {
            sliver_node(RenderSliverPinnedPersistentHeader::new(HEADER, HEADER))
        }),
        ("persistent, floating", |_| {
            sliver_node(RenderSliverFloatingPersistentHeader::new(
                HEADER, HEADER, None,
            ))
        }),
        ("persistent, floating and pinned", |_| {
            sliver_node(RenderSliverFloatingPinnedPersistentHeader::new(
                HEADER, HEADER, None,
            ))
        }),
    ];
    for (kind, header) in kinds {
        for axis in AXES {
            for grouped in [false, true] {
                let paints = Rc::new(Cell::new(0));
                let child = CountsPaints::long(axis, HEADER, &paints);
                let header = header(record()).child(box_node(child).label("child"));
                let header = match kind {
                    "resizing" => header.child(leaf(axis, HEADER, "min")).child(leaf(
                        axis,
                        2.0 * HEADER,
                        "max",
                    )),
                    _ => header,
                };
                let content = [header, adapted(axis, 1_000.0, "after")];
                let slivers = if grouped {
                    let group = sliver_node(RenderSliverMainAxisGroup::new());
                    vec![content.into_iter().fold(group, TreeNode::child)]
                } else {
                    Vec::from(content)
                };
                let mut run = frame(axis, viewport(axis, 0.0, slivers));
                user_scroll_to(&mut run, 200.0, Reverse);
                // Far enough back for one that floats to stand whole at the edge.
                user_scroll_to(&mut run, 120.0, Forward);
                let there = paints.replace(0);
                assert!(there > 0, "{kind}, {axis:?}: premise: it was painted");
                for pixels in [113.0, 105.5, 90.0] {
                    user_scroll_to(&mut run, pixels, Forward);
                    let case = format!("{kind}, {axis:?}, grouped: {grouped}, at {pixels}");
                    assert_eq!(paints.get(), 0, "{case}");
                    let near = at(axis, 0.0, 0.0);
                    let far = at(axis, HEADER, CROSS);
                    let drawn = (run.draw_list().rects().into_iter())
                        .find_map(|(rect, color)| (color == Color::BLUE).then_some(rect));
                    assert_eq!(drawn, Some(Rect::from_points(near, far)), "{case}");
                    assert!(hits(&run, "child", at(axis, 1.0, 10.0)), "{case}");
                }
            }
        }
    }
}
