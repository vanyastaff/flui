//! Integration tests for `GridView::builder` (RenderSliverGrid → the
//! lazy-sliver element-wiring backend).
//!
//! A frame serves the demand `RenderSliverGrid::perform_layout`
//! states, so a visible window settles over the frames the window presents
//! after its mount.

use flui_foundation::geometry::Size;
use flui_objects::RenderRepaintBoundary;
use flui_rendering::delegates::SliverGridDelegateWithFixedCrossAxisCount;
use flui_rendering::layout::Mounted;
use flui_testing::fixture::Constrain;
use flui_testing::scenario::Tester;
use flui_view::ViewExt;
use flui_widgets::prelude::*;

fn two_column_delegate() -> SliverGridDelegateWithFixedCrossAxisCount {
    SliverGridDelegateWithFixedCrossAxisCount::new(2)
}

// ============================================================================
// 2-D positions
// ============================================================================

/// A 2-column 200 px-wide grid with square 100×100 tiles must place tiles at
/// (0, 0), (100, 0), (0, 100), (100, 100), proving the delegate-windowed
/// geometry holds when the children arrive through the element tree instead
/// of being pre-seeded directly.
///
/// Tiles are read by render type rather than by walking
/// `RenderSliverGrid`'s child list: the lazy backend's `ChildManager`
/// attaches each built tile's *parent* link but does not push it onto the
/// sliver's own `children()` array (shared behavior with the `RenderSliverList`
/// lazy backend), so the offsets are compared as an unordered set instead of
/// by slot index.
///
/// Red-check: the grid delegate placing every tile at column 0.
/// ```diff
/// /crates/flui-rendering/src/delegates/sliver_grid_delegate.rs
/// -        let column = index % self.columns();
/// +        let column = 0_usize;
/// ```
#[test]
pub(crate) fn lazy_grid_view_builder_places_tiles_at_oracle_positions() {
    let mut t = Tester::mount(
        Constrain::tight(Size::new(200.0, 200.0)).child(GridView::builder(
            two_column_delegate(),
            4,
            |i| {
                if i < 4 {
                    Some(SizedBox::square(100.0).boxed())
                } else {
                    None
                }
            },
        )),
    );
    t.pump();

    // The grid positions the per-item `RenderRepaintBoundary`; the tile inside
    // it sits at (0, 0) relative to that. Reading the leaf's offset would give
    // four zeroes: the delegates wrap children in a boundary by default.
    let tiles = t.frame().render_all::<Mounted<RenderRepaintBoundary>>();
    assert_eq!(
        tiles.len(),
        4,
        "all 4 tiles must be built and attached; got {tiles:?}"
    );

    let mut tile_positions: Vec<(f64, f64)> = tiles
        .iter()
        .map(|tile| (tile.offset.dx, tile.offset.dy))
        .collect();
    tile_positions.sort_by(|a, b| a.partial_cmp(b).expect("finite tile offsets"));

    let expected_positions = vec![(0.0, 0.0), (0.0, 100.0), (100.0, 0.0), (100.0, 100.0)];

    assert_eq!(
        tile_positions, expected_positions,
        "tile offsets must match the 2-column grid oracle \
         (col0/row0, col1/row0, col0/row1, col1/row1)"
    );
    assert!(
        tiles
            .iter()
            .all(|tile| tile.size == Some(Size::new(100.0, 100.0)))
    );
    t.finish();
}
