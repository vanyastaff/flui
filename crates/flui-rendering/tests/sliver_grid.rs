//! `RenderSliverGrid` — golden tests.
//!
//! All expected values are derived by hand from the grid layout algorithm
//! and verified independently in the plan comments.
//!
//! Primary scenario: vertical grid, `SliverGridDelegateWithFixedCrossAxisCount(2)`,
//! no spacing, aspect 1.0, `cross_axis_extent=200` → tiles are 100×100.
//! 8 children, `scroll_offset=100`, `remaining_paint_extent=200`,
//! `remaining_cache_extent=200`, `cache_origin=0`.
//!
//! In-band window: `[scroll_offset + cache_origin, scroll_offset + cache_origin +
//! remaining_cache_extent)` = `[100, 300)`.
//! - `first = get_min(100) = floor(100/100)*2 = 2`
//! - `last  = min(get_max(300), 7) = min(ceil(300/100)*2−1, 7) = min(5,7) = 5`
//!
//! Children 2..=5 are laid out; 0,1,6,7 are out of band.
//! Paint offsets (vertical forward, scroll_offset=100):
//!   child 2 → scroll_offset=100, cross=0   → Offset(0,   0)
//!   child 3 → scroll_offset=100, cross=100 → Offset(100, 0)
//!   child 4 → scroll_offset=200, cross=0   → Offset(0,   100)
//!   child 5 → scroll_offset=200, cross=100 → Offset(100, 100)
//!
//! SliverGeometry: scroll_extent=400, paint_extent=200, layout_extent=200,
//! max_paint_extent=400, cache_extent=200, hit_test_extent=200,
//! has_visual_overflow=true.

use flui_foundation::Leaf;
use flui_foundation::geometry::{Rect, Size};
use flui_objects::RenderSliverGrid;
use flui_rendering::{
    constraints::{BoxConstraints, SliverConstraints},
    context::{BoxHitTestContext, BoxLayoutContext},
    delegates::SliverGridDelegateWithFixedCrossAxisCount,
    parent_data::{BoxParentData, SliverMultiBoxAdaptorParentData},
    pipeline::PipelineOwner,
    testing::sliver as sliver_presets,
    traits::RenderBox,
};

use crate::common::{BoxedRenderObject, BoxedSliverObject, sliver_geometry};

// ── helpers ──────────────────────────────────────────────────────────────────

/// A minimal hittable Box child that sizes to `desired` and accepts all hits
/// within its own bounds.
#[derive(Debug)]
struct FixedHitBox {
    desired: Size,
}

impl FixedHitBox {
    fn new(width: f64, height: f64) -> Self {
        Self {
            desired: Size::new(width, height),
        }
    }
}

impl flui_foundation::inspect::Inspect for FixedHitBox {
    fn kind(&self) -> &'static str {
        "FixedHitBox"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderBox for FixedHitBox {
    type Arity = Leaf;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Leaf, Self::ParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        Ok(ctx.constraints().constrain(self.desired))
    }

    fn hit_test(&self, ctx: &mut BoxHitTestContext<'_, Leaf, Self::ParentData>) -> bool {
        ctx.is_within_bounds(Rect::from_origin_size(
            flui_foundation::geometry::Point::ZERO,
            ctx.own_size(),
        ))
    }
}

/// A Box root that drives one sliver child with fixed `SliverConstraints`.
#[derive(Debug)]
struct SliverHost {
    constraints: SliverConstraints,
}

impl flui_foundation::inspect::Inspect for SliverHost {
    fn kind(&self) -> &'static str {
        "SliverHost"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderBox for SliverHost {
    type Arity = flui_foundation::Variable;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, flui_foundation::Variable, Self::ParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        Ok({
            if ctx.child_count() > 0 {
                let _ = ctx.layout_sliver_child(0, self.constraints)?;
            }
            ctx.constraints().biggest()
        })
    }

    fn hit_test(
        &self,
        ctx: &mut BoxHitTestContext<'_, flui_foundation::Variable, Self::ParentData>,
    ) -> bool {
        ctx.hit_test_child_at_layout_offset(0)
    }
}

/// Builds a pipeline tree, runs layout, and returns the laid-out owner plus IDs.
///
/// Returns `(owner, root_id, grid_sliver_id, child_ids)`.
fn build_grid_tree(
    constraints: SliverConstraints,
    delegate: SliverGridDelegateWithFixedCrossAxisCount,
    child_count: usize,
) -> (
    PipelineOwner,
    flui_foundation::RenderId,
    flui_foundation::RenderId,
    Vec<flui_foundation::RenderId>,
) {
    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());

    let root_id = owner.insert(Box::new(SliverHost { constraints }) as BoxedRenderObject);
    let grid_id = owner
        .insert_child_render_object(
            root_id,
            Box::new(RenderSliverGrid::new(delegate, child_count)) as BoxedSliverObject,
        )
        .expect("grid sliver inserted");

    let mut child_ids = Vec::with_capacity(child_count);
    for index in 0..child_count {
        let child_id = owner
            .insert_child_render_object(
                grid_id,
                Box::new(FixedHitBox::new(1000.0, 1000.0)) as BoxedRenderObject,
            )
            .expect("box child inserted");
        // The logical index the element tree stamps at adoption (mirrors
        // `crates/flui-rendering/tests/sliver_fixed_extent_list.rs`'s
        // `fixed_extent_tree`): the request-strategy grid reconciles resident
        // children by reading this back before its own layout pass, so it
        // must already be correct, not merely default-initialized.
        crate::common::seed_parent_data(
            &mut owner,
            child_id,
            Box::new(SliverMultiBoxAdaptorParentData::new(index)),
        );
        child_ids.push(child_id);
    }

    owner.set_root_id(Some(root_id));
    owner.set_root_constraints(Some(BoxConstraints::tight(Size::new(200.0, 200.0))));
    owner.layout_pass().run_layout().expect("layout succeeds");

    (owner, root_id, grid_id, child_ids)
}

// ── oracle golden test ────────────────────────────────────────────────────────

/// Primary oracle scenario.
///
/// vertical grid, FixedCrossAxisCount(2), no spacing, aspect 1.0,
/// cross_axis_extent=200 → tiles 100×100.
/// 8 children, scroll_offset=100, remaining_paint_extent=200,
/// remaining_cache_extent=200, cache_origin=0.
fn primary_constraints() -> SliverConstraints {
    sliver_presets::vertical()
        .scroll_offset(100.0)
        .remaining_paint_extent(200.0)
        .cross_axis_extent(200.0)
        .viewport_main_axis_extent(200.0)
        .remaining_cache_extent(200.0)
        .build()
}

fn two_column_delegate() -> SliverGridDelegateWithFixedCrossAxisCount {
    SliverGridDelegateWithFixedCrossAxisCount::new(2)
}

fn primary_geometry() {
    // Oracle: scroll_extent=400, paint_extent=200, layout_extent=200,
    // max_paint_extent=400, cache_extent=200, has_visual_overflow=true.
    let (owner, _root, grid, _children) =
        build_grid_tree(primary_constraints(), two_column_delegate(), 8);

    let geom = sliver_geometry(&owner, grid);

    assert_eq!(
        geom.scroll_extent, 400.0,
        "8 children / 2 cols = 4 rows × 100px stride = 400px total",
    );
    assert_eq!(
        geom.paint_extent, 200.0,
        "rows 1+2 within the 200px remaining_paint_extent",
    );
    assert_eq!(
        geom.layout_extent, 200.0,
        "layout_extent matches paint_extent for a basic grid",
    );
    assert_eq!(
        geom.max_paint_extent, 400.0,
        "max_paint_extent equals scroll_extent",
    );
    assert_eq!(
        geom.cache_extent, 200.0,
        "cache_extent matches remaining_cache_extent (no cache origin offset)",
    );
    assert!(
        geom.has_visual_overflow,
        "scroll_extent(400) > paint_extent(200) → has_visual_overflow must be true",
    );
}

// ── horizontal axis ───────────────────────────────────────────────────────────

// ── RTL mirror ───────────────────────────────────────────────────────────────

// ── cross-axis spacing ────────────────────────────────────────────────────────

// ── should_relayout on delegate swap ─────────────────────────────────────────

// ── empty grid ───────────────────────────────────────────────────────────────

fn huge_finite_cache_lays_out_all_existing_items() {
    let constraints = sliver_presets::vertical()
        .scroll_offset(0.0)
        .remaining_paint_extent(200.0)
        .cross_axis_extent(200.0)
        .viewport_main_axis_extent(200.0)
        .remaining_cache_extent(1e300)
        .build();
    let (owner, _root, grid, children) = build_grid_tree(constraints, two_column_delegate(), 8);
    let geometry = sliver_geometry(&owner, grid);
    assert_eq!(geometry.scroll_extent, 400.0);
    assert_eq!(geometry.paint_extent, 200.0);
    assert_eq!(geometry.cache_extent, 400.0);
    for child in children {
        let size = owner
            .render_tree()
            .get(child)
            .expect("grid child")
            .as_box()
            .expect("box child")
            .state()
            .geometry()
            .expect("item laid out");
        assert_eq!(size, Size::new(100.0, 100.0));
    }
}

fn huge_finite_scroll_has_no_visible_items() {
    let constraints = sliver_presets::vertical()
        .scroll_offset(1e300)
        .remaining_paint_extent(200.0)
        .cross_axis_extent(200.0)
        .viewport_main_axis_extent(200.0)
        .remaining_cache_extent(200.0)
        .build();
    let (owner, _root, grid, _children) = build_grid_tree(constraints, two_column_delegate(), 8);
    let geometry = sliver_geometry(&owner, grid);
    assert_eq!(geometry.scroll_extent, 400.0);
    assert_eq!(geometry.max_paint_extent, 400.0);
    assert_eq!(geometry.paint_extent, 0.0);
    assert_eq!(geometry.cache_extent, 0.0);
    assert!(!geometry.visible);
}

pub(crate) fn sliver_grid_golden_geometry() {
    crate::run_table(&[
        ("ordinary grid band", primary_geometry),
        (
            "huge finite cache",
            huge_finite_cache_lays_out_all_existing_items,
        ),
        (
            "huge finite scroll",
            huge_finite_scroll_has_no_visible_items,
        ),
    ]);
}

/// A delegate that answers no columns lays its tiles out in one, rather than divide by zero.
#[test]
pub(crate) fn a_grid_layout_of_no_columns_reads_as_one_column() {
    let none = flui_rendering::delegates::SliverGridLayout {
        cross_axis_count: 0,
        main_axis_stride: 10.0,
        cross_axis_stride: 20.0,
        child_main_axis_extent: 8.0,
        child_cross_axis_extent: 16.0,
        reverse_cross_axis: false,
    };
    let one = flui_rendering::delegates::SliverGridLayout {
        cross_axis_count: 1,
        ..none
    };
    for layout in [
        none,
        flui_rendering::delegates::SliverGridLayout {
            reverse_cross_axis: true,
            ..none
        },
    ] {
        assert_eq!(layout.scroll_offset_of_child(3), 30.0);
        assert_eq!(layout.cross_axis_offset_of_child(3), 0.0);
        assert_eq!(layout.min_child_index_for_scroll_offset(25.0), 2);
        assert_eq!(layout.max_child_index_for_scroll_offset(25.0), 2);
        assert_eq!(
            layout.compute_max_scroll_offset(4),
            one.compute_max_scroll_offset(4)
        );
    }
}
