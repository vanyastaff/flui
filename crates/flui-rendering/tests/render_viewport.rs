//! Minimal `RenderViewport` driver for sliver children.

use flui_foundation::Leaf;
use flui_foundation::geometry::{Offset, Point, Rect, Size};
use flui_objects::{RenderShrinkWrappingViewport, RenderViewport};
use flui_rendering::constraints::AxisDirection;
use flui_rendering::input_regions::{InputRegion, InputRegionKind};
use flui_rendering::{
    constraints::{GrowthDirection, SliverGeometry},
    context::{SliverHitTestContext, SliverLayoutContext},
    parent_data::SliverParentData,
    pipeline::PipelineOwner,
    testing::inspect,
    traits::RenderSliver,
    view::{OffsetWriteCause, ScrollPosition, ViewportOffset},
};

use crate::common::{BoxedSliverObject, laid_out_tight_100x100 as laid_out};

fn render_offset(owner: &PipelineOwner, id: flui_foundation::RenderId) -> Offset {
    inspect::render_offset(owner, id).expect("node exists")
}

const fn test_cross_axis_direction(axis_direction: AxisDirection) -> AxisDirection {
    match axis_direction {
        AxisDirection::TopToBottom | AxisDirection::BottomToTop => AxisDirection::LeftToRight,
        AxisDirection::LeftToRight | AxisDirection::RightToLeft => AxisDirection::TopToBottom,
    }
}

#[derive(Debug)]
struct FixedSliver {
    scroll_extent: f64,
    paint_extent: f64,
    layout_extent: Option<f64>,
    /// Cross-axis extent captured at layout, read by the `&self`-only
    /// `hit_test_self` (the sliver hit-test context does not carry it).
    cross_axis_extent: f64,
    /// When `Some`, updated each layout with the child's growth direction.
    recorded_growth_direction: Option<GrowthDirection>,
    /// Whether the sliver claims its painted area as a system-gesture exclusion region.
    excludes_system_gestures: bool,
}

impl FixedSliver {
    fn new(scroll_extent: f64) -> Self {
        Self {
            scroll_extent,
            paint_extent: scroll_extent,
            layout_extent: None,
            cross_axis_extent: 0.0,
            recorded_growth_direction: None,
            excludes_system_gestures: false,
        }
    }
}

impl flui_foundation::inspect::Inspect for FixedSliver {
    fn kind(&self) -> &'static str {
        "FixedSliver"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderSliver for FixedSliver {
    const REPORTS_INPUT_REGIONS: bool = true;

    type Arity = Leaf;
    type ParentData = SliverParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut SliverLayoutContext<'_, Leaf, Self::ParentData>,
    ) -> flui_rendering::RenderResult<SliverGeometry> {
        Ok({
            let constraints = *ctx.constraints();
            self.cross_axis_extent = constraints.cross_axis_extent;
            if self.recorded_growth_direction.is_some() {
                self.recorded_growth_direction = Some(constraints.growth_direction);
            }
            let paint_extent = self.calculate_paint_offset(&constraints, 0.0, self.paint_extent);
            let layout_extent = self.layout_extent.unwrap_or(paint_extent);
            let cache_extent = self.calculate_cache_offset(&constraints, 0.0, self.paint_extent);
            SliverGeometry::with_extents(
                self.scroll_extent,
                paint_extent,
                layout_extent,
                cache_extent,
            )
            .with_max_paint_extent(self.paint_extent)
            .with_visual_overflow(
                self.scroll_extent > constraints.remaining_paint_extent
                    || constraints.scroll_offset > 0.0,
            )
        })
    }

    fn hit_test(&self, ctx: &mut SliverHitTestContext<'_, Leaf, Self::ParentData>) -> bool {
        self.hit_test_self(ctx.main_axis(), ctx.cross_axis())
    }

    fn hit_test_self(&self, main: f64, cross: f64) -> bool {
        cross >= 0.0 && cross < self.cross_axis_extent && main >= 0.0
    }

    fn describe_input_regions(
        &self,
        size: Size,
        regions: &mut flui_rendering::input_regions::InputRegionSink,
    ) {
        if self.excludes_system_gestures {
            regions.add(
                InputRegionKind::SystemGestureExclusion,
                Rect::from_origin_size(Point::ZERO, size),
            );
        }
    }
}

pub(crate) fn viewport_lays_out_forward_slivers_and_applies_content_dimensions() {
    let viewport = RenderViewport::with_offset(
        AxisDirection::TopToBottom,
        AxisDirection::LeftToRight,
        ScrollPosition::fixed(40.0),
    );

    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let root_id = owner.insert(Box::new(viewport));
    let first_id = owner
        .insert_sliver_child_render_object(
            root_id,
            Box::new(FixedSliver::new(70.0)) as BoxedSliverObject,
        )
        .expect("first sliver");
    let second_id = owner
        .insert_sliver_child_render_object(
            root_id,
            Box::new(FixedSliver::new(90.0)) as BoxedSliverObject,
        )
        .expect("second sliver");

    let owner = laid_out(owner, root_id);
    let laid_out_size = owner
        .render_tree()
        .get(root_id)
        .and_then(flui_rendering::storage::RenderNode::geometry_box)
        .expect("root viewport has committed box geometry");
    let viewport = owner
        .render_tree()
        .get(root_id)
        .and_then(|node| node.as_box())
        .and_then(|entry| {
            entry
                .render_object()
                .downcast_ref::<RenderViewport<ScrollPosition>>()
        })
        .expect("root is RenderViewport");

    assert_eq!(laid_out_size, Size::new(100.0, 100.0));
    assert_eq!(viewport.offset().viewport_dimension(), 100.0);
    assert_eq!(viewport.offset().max_scroll_extent(), 60.0);
    assert_eq!(viewport.offset().pixels(), 40.0);
    assert_eq!(
        render_offset(&owner, first_id),
        Offset::new(0.0, 0.0),
        "first forward sliver paints at the viewport origin when scroll_offset is consumed by constraints",
    );
    assert_eq!(
        render_offset(&owner, second_id),
        Offset::new(0.0, 30.0),
        "second sliver advances by first.layout_extent after the first sliver consumes 40px of scroll",
    );
}

/// A position seeded past content that fits the viewport is clamped by the
/// first layout, although the extents it reports equal the position's initial
/// `0.0` pair: under either viewport, with a sliver or with none.
pub(crate) fn a_position_seeded_past_content_that_fits_is_clamped_by_its_first_layout() {
    #[derive(Debug, Clone, Copy)]
    enum Viewport {
        Plain,
        ShrinkWrapping,
    }
    // Each case's offset and, with a sliver, how much of the sliver's 70 px it
    // paints: laid out at an offset of 500, it would paint none of them.
    let mut laid_out_at = Vec::new();
    for viewport in [Viewport::Plain, Viewport::ShrinkWrapping] {
        for with_sliver in [true, false] {
            let (written, _writer) = ScrollPosition::with_writer(500.0);
            for (seed, position) in [
                ("fixed", ScrollPosition::fixed(500.0)),
                ("with_writer", written),
            ] {
                let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
                let root_id = match viewport {
                    Viewport::Plain => owner.insert(Box::new(RenderViewport::with_offset(
                        AxisDirection::TopToBottom,
                        AxisDirection::LeftToRight,
                        position.clone(),
                    ))),
                    Viewport::ShrinkWrapping => {
                        owner.insert(Box::new(RenderShrinkWrappingViewport::with_offset(
                            AxisDirection::TopToBottom,
                            AxisDirection::LeftToRight,
                            position.clone(),
                        )))
                    }
                };
                let sliver_id = with_sliver.then(|| {
                    owner
                        .insert_sliver_child_render_object(
                            root_id,
                            Box::new(FixedSliver::new(70.0)) as BoxedSliverObject,
                        )
                        .expect("the sliver")
                });

                let owner = laid_out(owner, root_id);

                let painted = sliver_id.map(|sliver_id| {
                    owner
                        .render_tree()
                        .get(sliver_id)
                        .and_then(flui_rendering::storage::RenderNode::geometry_sliver)
                        .map(|geometry| geometry.paint_extent)
                });
                laid_out_at.push((
                    format!("{viewport:?}, sliver: {with_sliver}, {seed}"),
                    position.max_scroll_extent(),
                    position.pixels(),
                    painted,
                ));
            }
        }
    }
    let expected: Vec<(String, f64, f64, Option<Option<f64>>)> = laid_out_at
        .iter()
        .map(|(case, ..)| {
            let painted = case.contains("sliver: true").then_some(Some(70.0));
            (case.clone(), 0.0, 0.0, painted)
        })
        .collect();
    assert_eq!(
        laid_out_at, expected,
        "the content fits the 100 px viewport, so 500 clamps to 0 and the sliver paints whole",
    );
}

/// A position's first extents bound it even when they equal its initial
/// `0.0` pair: called directly, as a `ScrollController` does, and through a
/// layout proposal. A proposal taken before them is stale, since accepting it
/// would take them back.
pub(crate) fn a_position_applies_its_first_extents_although_they_equal_its_initial_ones() {
    use flui_rendering::error::RenderError;
    use flui_rendering::view::ViewportLayout as _;

    let mut position = ScrollPosition::fixed(500.0);
    let first = position.apply_content_dimensions(0.0, 0.0);
    let after_first = position.pixels();
    let second = position.apply_content_dimensions(0.0, 0.0);
    assert_eq!(
        (first, after_first, second),
        (false, 0.0, true),
        "the first extents clamp 500 to 0, so the layout is not accepted; the same extents again change nothing",
    );

    let mut position = ScrollPosition::fixed(500.0);
    let mut proposal = position.begin_layout();
    let accepted = proposal.apply_content_dimensions(0.0, 0.0);
    position
        .accept_layout(proposal)
        .expect("nothing changed the position while the proposal was measured");
    assert_eq!((accepted, position.pixels()), (false, 0.0));

    let mut position = ScrollPosition::fixed(0.0);
    let proposal = position.begin_layout();
    assert!(position.apply_content_dimensions(0.0, 0.0));
    assert!(
        matches!(
            position.accept_layout(proposal),
            Err(RenderError::ViewportOffsetChanged)
        ),
        "the proposal predates the first extents",
    );
}

/// A position seeded with a NaN starts at zero, before any extents and after them: a NaN names no
/// place, and no extents could clamp it into their range. An infinite seed names an end, which the
/// first extents give.
pub(crate) fn a_position_seeded_with_a_nan_starts_at_zero() {
    for (seed, start, bounded) in [
        (f64::NAN, 0.0, 0.0),
        (f64::INFINITY, f64::INFINITY, 300.0),
        (f64::NEG_INFINITY, f64::NEG_INFINITY, 0.0),
    ] {
        let (written, _writer) = ScrollPosition::with_writer(seed);
        for (constructor, mut position) in [
            ("fixed", ScrollPosition::fixed(seed)),
            ("with_writer", written),
        ] {
            assert_eq!(position.pixels(), start, "{constructor}({seed})");
            let _ = position.apply_content_dimensions(0.0, 300.0);
            assert_eq!(position.pixels(), bounded, "{constructor}({seed}), bounded");
        }
    }
}

/// A sliver reports its painted area in its own paint coordinates; the
/// viewport's scroll places it in the window.
pub(crate) fn a_sliver_reports_its_painted_area_as_an_input_region() {
    let viewport = RenderViewport::with_offset(
        AxisDirection::TopToBottom,
        AxisDirection::LeftToRight,
        ScrollPosition::fixed(40.0),
    );
    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let root_id = owner.insert(Box::new(viewport));
    owner
        .insert_sliver_child_render_object(
            root_id,
            Box::new(FixedSliver::new(70.0)) as BoxedSliverObject,
        )
        .expect("first sliver");
    let mut reporting = FixedSliver::new(90.0);
    reporting.excludes_system_gestures = true;
    owner
        .insert_sliver_child_render_object(root_id, Box::new(reporting) as BoxedSliverObject)
        .expect("second sliver");

    let owner = laid_out(owner, root_id);

    // Scrolled 40 px: the first sliver paints 30 px, so the second paints the
    // remaining 70 px from y = 30.
    assert_eq!(
        owner.input_regions(),
        vec![InputRegion::new(
            InputRegionKind::SystemGestureExclusion,
            Rect::from_ltrb(0.0, 30.0, 100.0, 100.0),
        )],
    );
}

// The `center` is always a direct child, so
// a lone reverse-growth sliver — the old `center_sliver_index(Some(0))`,
// which meant "every child reverse" — is unrepresentable under the new
// model: with one child, the only valid `center` is `0`, and `center == 0`
// means every child grows FORWARD (empty reverse group). The reverse rows
// below model it as the smallest representable tree instead: a reverse
// child (index 0) before a forward filler (index 1), `center: Some(1)`,
// with `anchor: 1.0` so the reverse group claims the WHOLE viewport
// (`center_offset == main_axis_extent * 1.0 == main_axis_extent`) — giving
// `forward_remaining_paint_extent == 0` (the filler paints nothing but
// still lays out) and `layout_offset == main_axis_extent * (1 - anchor) ==
// 0` for the reverse group, so its physical offset —
// `size - layout_offset(0) - paint_extent(40) == size - 40` on the
// paint-origin axis — is EXACTLY the old all-reverse row's expected value.
pub(crate) fn viewport_positions_first_sliver_for_axis_and_growth_matrix() {
    let cases = [
        (
            AxisDirection::TopToBottom,
            GrowthDirection::Forward,
            Offset::new(0.0, 0.0),
        ),
        (
            AxisDirection::TopToBottom,
            GrowthDirection::Reverse,
            Offset::new(0.0, 60.0),
        ),
        (
            AxisDirection::BottomToTop,
            GrowthDirection::Forward,
            Offset::new(0.0, 60.0),
        ),
        (
            AxisDirection::BottomToTop,
            GrowthDirection::Reverse,
            Offset::new(0.0, 0.0),
        ),
        (
            AxisDirection::LeftToRight,
            GrowthDirection::Forward,
            Offset::new(0.0, 0.0),
        ),
        (
            AxisDirection::LeftToRight,
            GrowthDirection::Reverse,
            Offset::new(60.0, 0.0),
        ),
        (
            AxisDirection::RightToLeft,
            GrowthDirection::Forward,
            Offset::new(60.0, 0.0),
        ),
        (
            AxisDirection::RightToLeft,
            GrowthDirection::Reverse,
            Offset::new(0.0, 0.0),
        ),
    ];

    for (axis_direction, growth, expected_offset) in cases {
        let mut viewport = RenderViewport::with_offset(
            axis_direction,
            test_cross_axis_direction(axis_direction),
            ScrollPosition::fixed(0.0),
        );
        if growth == GrowthDirection::Reverse {
            assert_eq!(
                viewport.set_center(Some(1)),
                flui_rendering::RenderUpdateImpact::LAYOUT,
            );
            assert_eq!(
                viewport.set_anchor(1.0),
                flui_rendering::RenderUpdateImpact::LAYOUT,
            );
        }

        let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
        let root_id = owner.insert(Box::new(viewport));
        let sliver_id = owner
            .insert_sliver_child_render_object(
                root_id,
                Box::new(FixedSliver::new(40.0)) as BoxedSliverObject,
            )
            .expect("sliver");
        if growth == GrowthDirection::Reverse {
            owner
                .insert_sliver_child_render_object(
                    root_id,
                    Box::new(FixedSliver::new(20.0)) as BoxedSliverObject,
                )
                .expect("forward filler");
        }

        let owner = laid_out(owner, root_id);

        assert_eq!(
            render_offset(&owner, sliver_id),
            expected_offset,
            "{axis_direction:?} {growth:?} must place a 40px sliver at the expected paint offset",
        );
    }
}

// `viewport_center_at_child_count_behaves_like_no_center` tested FLUI's old
// "no center" spelling, `center_sliver_index(Some(child_count))` — under
// the current model `center` is always a direct child, so `Some(n) ==
// child_count` is invalid configuration, not a synonym for `None`. That
// state does not exist any more; there is nothing left for this test to
// pin, so it is deleted rather than rewritten.

/// A listener is user code. One that panics while a scroll position notifies leaves the rest of
/// that round and every later change delivered, and every listener reads the committed offset.
///
/// Fails when the panic skips the listeners after it, or leaves the position believing it is
/// still notifying: the next write then only counts a pass nobody runs, and the viewport never
/// hears of another scroll.
#[test]
fn a_listener_that_panics_leaves_the_scroll_position_notifying() {
    use std::{
        cell::{Cell, RefCell},
        panic::{AssertUnwindSafe, catch_unwind},
        rc::Rc,
    };

    let (position, writer) = ScrollPosition::with_writer(0.0);
    let armed = Rc::new(Cell::new(true));
    let failing: Rc<dyn Fn()> = Rc::new({
        let armed = Rc::clone(&armed);
        move || assert!(!armed.replace(false), "the first listener fails once")
    });
    let heard = Rc::new(RefCell::new(Vec::new()));
    let counting: Rc<dyn Fn()> = Rc::new({
        let (heard, position) = (Rc::clone(&heard), position.clone());
        move || heard.borrow_mut().push(position.pixels())
    });
    position.add_listener(Rc::clone(&failing));
    position.add_listener(Rc::clone(&counting));

    let unwound = catch_unwind(AssertUnwindSafe(|| {
        writer.set_pixels(10.0, OffsetWriteCause::UserInput);
    }));
    assert!(unwound.is_err(), "the listener's panic continues");
    assert_eq!(
        *heard.borrow(),
        vec![10.0],
        "the listener after the failing one still ran, and read the committed offset"
    );

    writer.set_pixels(20.0, OffsetWriteCause::UserInput);
    assert_eq!(
        *heard.borrow(),
        vec![10.0, 20.0],
        "the next change reached the listeners"
    );

    position.remove_listener(&counting);
    writer.set_pixels(30.0, OffsetWriteCause::UserInput);
    assert_eq!(heard.borrow().len(), 2, "a removed listener is not told");
}
