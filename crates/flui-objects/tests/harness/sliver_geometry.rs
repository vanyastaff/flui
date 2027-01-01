//! Rows of sliver geometry: each table mounts one sliver in a viewport and
//! asserts its `SliverGeometry` (scroll, paint, layout, max paint and cache
//! extents) and its children's positions at several scroll offsets, in both
//! axis directions of both axes; every table but the padding one also runs with
//! the cross axis reversed.
//!
//! The expected numbers follow Flutter 3.50.1's algorithm for the same render
//! object, and each case's comment gives the formula it comes from. A table
//! collects every mismatching case before it fails, so one broken offset does
//! not hide the others.
//!
//! # The viewport the tables share
//!
//! The viewport is [`VIEWPORT_MAIN`] along its axis (a table may override it)
//! and [`VIEWPORT_CROSS`] across it, with the default cache extent of 250. For
//! a scroll offset `s` of a first sliver the viewport hands it
//!
//! - `scroll_offset = s`, `remaining_paint_extent = main`,
//! - `cache_origin = -min(s, 250)`,
//! - `remaining_cache_extent = min(main + 250 + s, main + 500)`,
//!
//! and a sliver `n` slivers in sees the same values reduced by what the
//! slivers before it consumed.
//!
//! A child's place is stated as its distance from the viewport's leading edge
//! along the axis (negative once it has scrolled past), whatever the axis
//! direction; [`Child::physical`] mirrors it for a reversed axis, so one case
//! pins all four axis directions.

use std::fmt::Debug;

use flui_foundation::geometry::{EdgeInsets, Size};
use flui_objects::{
    RenderColoredBox, RenderSizedBox, RenderSliverCrossAxisGroup, RenderSliverFillRemaining,
    RenderSliverFillRemainingAndOverscroll, RenderSliverFillRemainingWithScrollable,
    RenderSliverFillViewport, RenderSliverFixedExtentList, RenderSliverFloatingPersistentHeader,
    RenderSliverFloatingPinnedPersistentHeader, RenderSliverGrid, RenderSliverList,
    RenderSliverMainAxisGroup, RenderSliverPadding, RenderSliverPinnedPersistentHeader,
    RenderSliverScrollingPersistentHeader, RenderSliverToBoxAdapter, RenderViewport,
};
use flui_rendering::constraints::AxisDirection;
use flui_rendering::delegates::SliverGridDelegateWithFixedCrossAxisCount;
use flui_rendering::lazy::IndexBand;
use flui_rendering::parent_data::SliverMultiBoxAdaptorParentData;
use flui_rendering::testing::{
    LayoutRun, ParentDataSeed, Probe, RenderTester, TreeNode, box_node, sliver_node,
};
use flui_rendering::view::{OffsetWriteCause, ScrollPosition};

use super::lazy_demand::take_demand;

/// The viewport's main-axis extent unless a table says otherwise.
const VIEWPORT_MAIN: f64 = 100.0;
/// The viewport's cross-axis extent.
const VIEWPORT_CROSS: f64 = 100.0;

use AxisDirection::{BottomToTop, LeftToRight, RightToLeft, TopToBottom};

/// The four axis directions, each with its default cross axis.
const MAIN_AXES: [(AxisDirection, AxisDirection); 4] = [
    (TopToBottom, LeftToRight),
    (BottomToTop, LeftToRight),
    (LeftToRight, TopToBottom),
    (RightToLeft, TopToBottom),
];

/// The four axis directions and a reversed cross axis on each axis.
const ALL_AXES: [(AxisDirection, AxisDirection); 6] = [
    (TopToBottom, LeftToRight),
    (BottomToTop, LeftToRight),
    (LeftToRight, TopToBottom),
    (RightToLeft, TopToBottom),
    (TopToBottom, RightToLeft),
    (LeftToRight, BottomToTop),
];

/// Labels for a sliver's children, in index order.
const LABELS: [&str; 12] = [
    "c0", "c1", "c2", "c3", "c4", "c5", "c6", "c7", "c8", "c9", "c10", "c11",
];

/// The mismatches a table found, each named by its case.
#[derive(Default)]
struct Mismatches(Vec<String>);

impl Mismatches {
    fn check<T: PartialEq + Debug>(&mut self, case: &str, what: &str, actual: T, expected: T) {
        if actual != expected {
            self.0.push(format!(
                "{case}: {what} is {actual:?}, expected {expected:?}"
            ));
        }
    }

    fn assert_none(self, table: &str) {
        assert!(
            self.0.is_empty(),
            "{table}: {} mismatches:\n{}",
            self.0.len(),
            self.0.join("\n")
        );
    }
}

/// The extents a sliver commits.
#[derive(Clone, Copy)]
struct Extents {
    scroll: f64,
    paint: f64,
    layout: f64,
    max_paint: f64,
    cache: f64,
}

/// The extents a sliver commits, in the order of the fields of [`Extents`]: scroll, paint,
/// layout, max paint and cache.
const fn extents(scroll: f64, paint: f64, layout: f64, max_paint: f64, cache: f64) -> Extents {
    Extents {
        scroll,
        paint,
        layout,
        max_paint,
        cache,
    }
}

/// A box child, placed from the viewport's leading edge.
#[derive(Clone, Copy)]
struct Child {
    label: &'static str,
    /// Distance from the viewport's leading edge along the axis to the child's
    /// leading edge.
    main: f64,
    /// Offset from the cross axis's start edge, in the cross axis direction.
    cross: f64,
    main_extent: f64,
    cross_extent: f64,
}

/// A child at the cross axis's start edge and as wide as the viewport.
const fn full(label: &'static str, main: f64, main_extent: f64) -> Child {
    Child {
        label,
        main,
        cross: 0.0,
        main_extent,
        cross_extent: VIEWPORT_CROSS,
    }
}

impl Child {
    /// The child's top-left corner and size in the viewport, as
    /// `((x, y), (width, height))`.
    fn physical(
        &self,
        axis: AxisDirection,
        cross_axis: AxisDirection,
        viewport_main: f64,
    ) -> ((f64, f64), (f64, f64)) {
        let main = if axis.is_reversed() {
            viewport_main - self.main - self.main_extent
        } else {
            self.main
        };
        let cross = if cross_axis.is_reversed() {
            VIEWPORT_CROSS - self.cross - self.cross_extent
        } else {
            self.cross
        };
        if axis.axis() == flui_foundation::geometry::Axis::Vertical {
            ((cross, main), (self.cross_extent, self.main_extent))
        } else {
            ((main, cross), (self.main_extent, self.cross_extent))
        }
    }
}

/// One scroll offset of a table.
struct Case {
    name: &'static str,
    scroll: f64,
    sliver: Extents,
    children: &'static [Child],
}

/// A viewport of `main` along `axis` over `slivers`, laid out at `scroll`.
fn mount(
    axis: AxisDirection,
    cross_axis: AxisDirection,
    scroll: f64,
    main: f64,
    slivers: Vec<TreeNode>,
) -> LayoutRun {
    mount_at(
        axis,
        cross_axis,
        ScrollPosition::fixed(scroll),
        main,
        slivers,
    )
}

/// [`mount`] with the viewport's own scroll position.
fn mount_at(
    axis: AxisDirection,
    cross_axis: AxisDirection,
    position: ScrollPosition,
    main: f64,
    slivers: Vec<TreeNode>,
) -> LayoutRun {
    let viewport = slivers.into_iter().fold(
        box_node(RenderViewport::with_offset(axis, cross_axis, position)),
        TreeNode::child,
    );
    let size = if axis.axis() == flui_foundation::geometry::Axis::Vertical {
        Size::new(VIEWPORT_CROSS, main)
    } else {
        Size::new(main, VIEWPORT_CROSS)
    };
    RenderTester::mount(viewport).with_size(size).run_layout()
}

/// A box that fills the sliver's cross axis and is `main` long along `axis`.
fn sized(axis: AxisDirection, main: f64) -> TreeNode {
    box_node(
        if axis.axis() == flui_foundation::geometry::Axis::Vertical {
            RenderSizedBox::fixed(VIEWPORT_CROSS, main)
        } else {
            RenderSizedBox::fixed(main, VIEWPORT_CROSS)
        },
    )
}

/// A box the sliver sizes: it asks for far more than any tight constraint the
/// tables hand it, in both dimensions.
fn leaf() -> TreeNode {
    box_node(RenderColoredBox::red(10_000.0, 10_000.0))
}

/// A sliver that adapts a box `main` long, labelled `label`, to give the
/// viewport scroll room after the sliver under test.
fn adapter(axis: AxisDirection, main: f64, label: &'static str) -> TreeNode {
    sliver_node(RenderSliverToBoxAdapter::new()).child(sized(axis, main).label(label))
}

/// `children`, each seeded with its logical index, as a multi-box adaptor's
/// children are when the element tree has adopted them.
fn seeded(mut sliver: TreeNode, children: impl IntoIterator<Item = TreeNode>) -> TreeNode {
    for (index, child) in children.into_iter().enumerate() {
        sliver = sliver.child(
            child.with_parent_data_seed(ParentDataSeed::SliverMultiBoxAdaptor(
                SliverMultiBoxAdaptorParentData::new(index),
            )),
        );
    }
    sliver
}

/// Compares what `run` committed with `case`: the extents of the node labelled
/// `sliver`, and the place and size of each of the case's children.
fn check_case(
    m: &mut Mismatches,
    run: &LayoutRun,
    axis: AxisDirection,
    cross_axis: AxisDirection,
    viewport_main: f64,
    case: &Case,
) {
    let name = format!("{} [{axis:?}/{cross_axis:?}]", case.name);
    let geometry = run.sliver_geometry(run.id("sliver"));
    m.check(
        &name,
        "scroll_extent",
        geometry.scroll_extent,
        case.sliver.scroll,
    );
    m.check(
        &name,
        "paint_extent",
        geometry.paint_extent,
        case.sliver.paint,
    );
    m.check(
        &name,
        "layout_extent",
        geometry.layout_extent,
        case.sliver.layout,
    );
    m.check(
        &name,
        "max_paint_extent",
        geometry.max_paint_extent,
        case.sliver.max_paint,
    );
    m.check(
        &name,
        "cache_extent",
        geometry.cache_extent,
        case.sliver.cache,
    );
    for child in case.children {
        let id = run.id(child.label);
        let corner = run
            .owner()
            .transform_to(id, run.root())
            .expect("a laid-out child has a transform to the viewport")
            .transform_point(0.0, 0.0);
        let size = run.box_geometry(id);
        let (expected_corner, expected_size) = child.physical(axis, cross_axis, viewport_main);
        m.check(
            &name,
            &format!("{} corner", child.label),
            corner,
            expected_corner,
        );
        m.check(
            &name,
            &format!("{} size", child.label),
            (size.width, size.height),
            expected_size,
        );
    }
}

/// Runs every case of `cases` on each of `axes`, over the slivers `build`
/// makes for that axis.
fn run_table(
    table: &str,
    axes: &[(AxisDirection, AxisDirection)],
    cases: &[Case],
    build: impl Fn(AxisDirection) -> Vec<TreeNode>,
) {
    let mut m = Mismatches::default();
    for case in cases {
        for &(axis, cross_axis) in axes {
            let run = mount(axis, cross_axis, case.scroll, VIEWPORT_MAIN, build(axis));
            check_case(&mut m, &run, axis, cross_axis, VIEWPORT_MAIN, case);
        }
    }
    m.assert_none(table);
}

// ============================================================================
// RenderSliverFixedExtentList
// ============================================================================

/// Eight 40 px items (320 px) over a 100 px viewport, then a 500 px filler.
///
/// For scroll offset `s` the list lays out the items whose extent meets the
/// cache window `[max(s - 250, 0), that + remaining_cache_extent]` (first
/// index `floor(start / 40)`, last `ceil(end / 40) - 1` capped at 7) and
/// reports, with leading and trailing the offsets of those items,
/// `paint = calcPaint(leading, trailing)` and `cache = calcCache(leading,
/// trailing)`, where `calcPaint(a, b) = max(0, min(b, s + 100) - max(a, s))`
/// and `calcCache(a, b) = min(max(0, min(b, s + origin + rce) - max(a, s + origin)),
/// rce)`. The scroll and max paint extents are the whole 320.
#[test]
fn harness_sliver_fixed_extent_list_geometry_by_scroll_offset() {
    const CASES: &[Case] = &[
        // s = 0: window [0, 350] holds items 0..=7; paint = min(320, 100) - 0
        // = 100; cache = min(320, 350) - 0 = 320; item k at 40k.
        Case {
            name: "at the start",
            scroll: 0.0,
            sliver: extents(320.0, 100.0, 100.0, 320.0, 320.0),
            children: &[
                full("c0", 0.0, 40.0),
                full("c1", 40.0, 40.0),
                full("c7", 280.0, 40.0),
            ],
        },
        // s = 30: window [0, 380]; paint = min(320, 130) - max(0, 30) = 100;
        // cache = min(320, 380) - max(0, 0) = 320; item k at 40k - 30.
        Case {
            name: "scrolled 30",
            scroll: 30.0,
            sliver: extents(320.0, 100.0, 100.0, 320.0, 320.0),
            children: &[
                full("c0", -30.0, 40.0),
                full("c1", 10.0, 40.0),
                full("c3", 90.0, 40.0),
                full("c4", 130.0, 40.0),
            ],
        },
        // s = 130: window [0, 480]; paint = min(320, 230) - 130 = 100; cache =
        // min(320, 480) - 0 = 320; item k at 40k - 130.
        Case {
            name: "scrolled 130",
            scroll: 130.0,
            sliver: extents(320.0, 100.0, 100.0, 320.0, 320.0),
            children: &[
                full("c0", -130.0, 40.0),
                full("c3", -10.0, 40.0),
                full("c4", 30.0, 40.0),
                full("c7", 150.0, 40.0),
            ],
        },
        // s = 250: the list's last 70 px; paint = min(320, 350) - 250 = 70;
        // layout = 70; cache = min(320, 600) - max(0, 0) = 320; item k at
        // 40k - 250.
        Case {
            name: "last 70 px visible",
            scroll: 250.0,
            sliver: extents(320.0, 70.0, 70.0, 320.0, 320.0),
            children: &[
                full("c0", -250.0, 40.0),
                full("c6", -10.0, 40.0),
                full("c7", 30.0, 40.0),
            ],
        },
        // s = 400, past the list: window [150, 750] starts in item 3 (floor
        // 3.75), so leading = 120 and trailing = 320; paint = min(320, 500) -
        // max(120, 400) < 0 = 0; cache = min(320, 750) - max(120, 150) = 170;
        // item k at 40k - 400.
        Case {
            name: "scrolled past the end",
            scroll: 400.0,
            sliver: extents(320.0, 0.0, 0.0, 320.0, 170.0),
            children: &[
                full("c3", -280.0, 40.0),
                full("c4", -240.0, 40.0),
                full("c7", -120.0, 40.0),
            ],
        },
    ];
    run_table("fixed extent list", &ALL_AXES, CASES, |axis| {
        let items = (0..8).map(|index| leaf().label(LABELS[index]));
        vec![
            seeded(
                sliver_node(RenderSliverFixedExtentList::new(40.0, 8)),
                items,
            )
            .label("sliver"),
            adapter(axis, 500.0, "filler"),
        ]
    });
}

// ============================================================================
// RenderSliverList
// ============================================================================

/// Six children of 30, 50, 20, 60, 40 and 40 px (240 px, at offsets 0, 30, 80,
/// 100, 160 and 200) over a 100 px viewport, then a 500 px filler.
///
/// The list measures each child in its first layout, at scroll offset 0, where
/// the cache window `[0, 350]` covers them all. Every later offset is then
/// laid out from measured extents, so the scroll extent is the sum, 240, and
/// the geometry is Flutter's for a fully built list: `paint = calcPaint(0,
/// 240) = max(0, min(240, s + 100) - max(0, s))` and `cache = calcCache(0,
/// 240) = min(max(0, min(240, s + origin + rce) - max(0, s + origin)), rce)`.
#[test]
fn harness_sliver_list_geometry_by_scroll_offset() {
    const HEIGHTS: [f64; 6] = [30.0, 50.0, 20.0, 60.0, 40.0, 40.0];
    const CASES: &[Case] = &[
        // s = 0: paint = min(240, 100) - 0 = 100; cache = min(240, 350) - 0 =
        // 240; child k at its offset.
        Case {
            name: "at the start",
            scroll: 0.0,
            sliver: extents(240.0, 100.0, 100.0, 240.0, 240.0),
            children: &[
                full("c0", 0.0, 30.0),
                full("c1", 30.0, 50.0),
                full("c3", 100.0, 60.0),
                full("c5", 200.0, 40.0),
            ],
        },
        // s = 90: paint = min(240, 190) - max(0, 90) = 100; cache = min(240,
        // 440) - max(0, 0) = 240; child k at its offset - 90.
        Case {
            name: "scrolled 90",
            scroll: 90.0,
            sliver: extents(240.0, 100.0, 100.0, 240.0, 240.0),
            children: &[
                full("c0", -90.0, 30.0),
                full("c1", -60.0, 50.0),
                full("c2", -10.0, 20.0),
                full("c3", 10.0, 60.0),
                full("c4", 70.0, 40.0),
                full("c5", 110.0, 40.0),
            ],
        },
        // s = 170: the last 70 px; paint = min(240, 270) - 170 = 70; cache =
        // min(240, 520) - max(0, 0) = 240; child k at its offset - 170.
        Case {
            name: "last 70 px visible",
            scroll: 170.0,
            sliver: extents(240.0, 70.0, 70.0, 240.0, 240.0),
            children: &[
                full("c0", -170.0, 30.0),
                full("c3", -70.0, 60.0),
                full("c4", -10.0, 40.0),
                full("c5", 30.0, 40.0),
            ],
        },
        // s = 300, past the list: paint = min(240, 400) - max(0, 300) < 0 = 0;
        // cache = min(240, 650) - max(0, 300 - 250) = 190; the cache window
        // starts at 50, inside child 1, so children 1 to 5 stay laid out at
        // their offset - 300.
        Case {
            name: "scrolled past the end",
            scroll: 300.0,
            sliver: extents(240.0, 0.0, 0.0, 240.0, 190.0),
            children: &[
                full("c2", -220.0, 20.0),
                full("c3", -200.0, 60.0),
                full("c4", -140.0, 40.0),
                full("c5", -100.0, 40.0),
            ],
        },
    ];
    let mut m = Mismatches::default();
    for &(axis, cross_axis) in &ALL_AXES {
        let list = seeded(
            sliver_node(RenderSliverList::new(HEIGHTS.len(), 48.0)),
            HEIGHTS
                .iter()
                .enumerate()
                .map(|(index, &height)| sized(axis, height).label(LABELS[index])),
        )
        .label("sliver");
        let mut run = mount(
            axis,
            cross_axis,
            0.0,
            VIEWPORT_MAIN,
            vec![list, adapter(axis, 500.0, "filler")],
        );
        let viewport = run.root();
        for case in CASES {
            run.update::<RenderViewport<ScrollPosition>>(viewport, |viewport| {
                let _ = viewport.set_offset(ScrollPosition::fixed(case.scroll));
            });
            run.relayout();
            check_case(&mut m, &run, axis, cross_axis, VIEWPORT_MAIN, case);
        }
    }
    m.assert_none("list");
}

// ============================================================================
// RenderSliverGrid
// ============================================================================

/// A tile `main` from the leading edge in column `column` of a two-column
/// grid: 45 px wide and 30 px long, the second column 55 px over.
const fn tile(label: &'static str, main: f64, column: u8) -> Child {
    Child {
        label,
        main,
        cross: 55.0 * column as f64,
        main_extent: 30.0,
        cross_extent: 45.0,
    }
}

/// Ten tiles in two columns over a 100 px cross axis, 10 px between columns
/// and 6 px between rows, tiles at aspect ratio 1.5, then a 500 px filler.
///
/// Tile width `(100 - 10) / 2 = 45`, height `45 / 1.5 = 30`, row stride 36,
/// column stride 55, five rows: `scroll = 5 * 36 - 6 = 174`. For scroll
/// offset `s` the grid lays out rows `floor(start / 36)` to `ceil(end / 36) -
/// 1` of its cache window, and reports `paint = calcPaint(min(s, leading),
/// trailing)` and `cache = calcCache(leading, trailing)` over those rows.
/// A reversed cross axis mirrors the columns.
#[test]
fn harness_sliver_grid_geometry_by_scroll_offset() {
    const CASES: &[Case] = &[
        // s = 0: window [0, 350] holds every row; paint = min(174, 100) - 0 =
        // 100; cache = min(174, 350) - 0 = 174; tile k in row k / 2 at 36 *
        // row.
        Case {
            name: "at the start",
            scroll: 0.0,
            sliver: extents(174.0, 100.0, 100.0, 174.0, 174.0),
            children: &[
                tile("c0", 0.0, 0),
                tile("c1", 0.0, 1),
                tile("c2", 36.0, 0),
                tile("c3", 36.0, 1),
                tile("c9", 144.0, 1),
            ],
        },
        // s = 50: paint = min(174, 150) - max(0, 50) = 100; cache = min(174,
        // 400) - 0 = 174; tile in row r at 36r - 50.
        Case {
            name: "scrolled 50",
            scroll: 50.0,
            sliver: extents(174.0, 100.0, 100.0, 174.0, 174.0),
            children: &[
                tile("c0", -50.0, 0),
                tile("c2", -14.0, 0),
                tile("c4", 22.0, 0),
                tile("c6", 58.0, 0),
                tile("c9", 94.0, 1),
            ],
        },
        // s = 120: paint = min(174, 220) - max(0, 120) = 54; cache = min(174,
        // 470) - 0 = 174; tile in row r at 36r - 120.
        Case {
            name: "last 54 px visible",
            scroll: 120.0,
            sliver: extents(174.0, 54.0, 54.0, 174.0, 174.0),
            children: &[
                tile("c6", -12.0, 0),
                tile("c8", 24.0, 0),
                tile("c9", 24.0, 1),
            ],
        },
        // s = 200, past the grid: paint = min(174, 300) - max(0, 200) < 0 = 0;
        // cache = min(174, 550) - max(0, 0) = 174; tile in row r at 36r - 200.
        Case {
            name: "scrolled past the end",
            scroll: 200.0,
            sliver: extents(174.0, 0.0, 0.0, 174.0, 174.0),
            children: &[tile("c8", -56.0, 0), tile("c9", -56.0, 1)],
        },
        // s = 300: the cache window [50, 650] starts in row 1 (floor 1.38),
        // so leading = 36 and trailing = 174; paint = min(174, 400) - max(36,
        // 300) < 0 = 0; cache = min(174, 650) - max(36, 50) = 124; tile in row
        // r at 36r - 300.
        Case {
            name: "window starts in the second row",
            scroll: 300.0,
            sliver: extents(174.0, 0.0, 0.0, 174.0, 124.0),
            children: &[
                tile("c2", -264.0, 0),
                tile("c3", -264.0, 1),
                tile("c9", -156.0, 1),
            ],
        },
    ];
    run_table("grid", &ALL_AXES, CASES, |axis| {
        let delegate = SliverGridDelegateWithFixedCrossAxisCount::new(2)
            .with_main_axis_spacing(6.0)
            .with_cross_axis_spacing(10.0)
            .with_child_aspect_ratio(1.5);
        let tiles = (0..10).map(|index| leaf().label(LABELS[index]));
        vec![
            seeded(sliver_node(RenderSliverGrid::new(delegate, 10)), tiles).label("sliver"),
            adapter(axis, 500.0, "filler"),
        ]
    });
}

// ============================================================================
// RenderSliverPadding
// ============================================================================

/// The insets that put `before` ahead of and `after` behind the content along
/// `axis`, and `cross_start` and `cross_end` across it, in physical sides.
fn padding_for(
    axis: AxisDirection,
    before: f64,
    after: f64,
    cross_start: f64,
    cross_end: f64,
) -> EdgeInsets {
    // EdgeInsets::new(top, right, bottom, left)
    match axis {
        TopToBottom => EdgeInsets::new(before, cross_end, after, cross_start),
        BottomToTop => EdgeInsets::new(after, cross_end, before, cross_start),
        LeftToRight => EdgeInsets::new(cross_start, after, cross_end, before),
        RightToLeft => EdgeInsets::new(cross_start, before, cross_end, after),
    }
}

/// A 150 px adapter inside padding of 20 px before it, 30 px after it, 10 px
/// at the cross start and 15 px at the cross end (so 75 px wide), then a 500
/// px filler.
///
/// With `p(a, b) = max(0, min(b, s + 100) - max(a, s))` the padding paints
/// `min(p(0, 20) + max(child_paint, child_layout + p(170, 200)), 100)`, lays
/// out `min(p(0, 20) + p(170, 200) + child_layout, paint)`, scrolls `20 + 30 +
/// 150 = 200`, and caches `min(c(0, 20) + c(170, 200) + child_cache, rce)`.
/// The adapter inside sees `scroll_offset = max(0, s - 20)` and
/// `remaining_paint_extent = 100 - p(0, 20)`.
#[test]
fn harness_sliver_padding_geometry_by_scroll_offset() {
    const fn content(main: f64) -> Child {
        Child {
            label: "c0",
            main,
            cross: 10.0,
            main_extent: 150.0,
            cross_extent: 75.0,
        }
    }
    const CASES: &[Case] = &[
        // s = 0: p(0, 20) = 20, p(170, 200) = 0; adapter: scroll 0, remaining
        // 80, paint 80, cache min(150, 330) = 150; padding paint = min(20 +
        // max(80, 80 + 0), 100) = 100, layout = min(20 + 0 + 80, 100) = 100,
        // cache = 20 + 30 + 150 = 200; the box at 20.
        Case {
            name: "at the start",
            scroll: 0.0,
            sliver: extents(200.0, 100.0, 100.0, 200.0, 200.0),
            children: &[content(20.0)],
        },
        // s = 60: p(0, 20) = 0, p(170, 200) = 0; adapter: scroll 40, remaining
        // 100, paint = min(150, 140) - 40 = 100; padding paint = min(0 +
        // max(100, 100), 100) = 100, layout 100, cache 200; the box at 20 - 60.
        Case {
            name: "scrolled 60",
            scroll: 60.0,
            sliver: extents(200.0, 100.0, 100.0, 200.0, 200.0),
            children: &[content(-40.0)],
        },
        // s = 120: p(170, 200) = min(200, 220) - max(170, 120) = 30; adapter:
        // scroll 100, paint = min(150, 200) - 100 = 50, layout 50; padding
        // paint = min(0 + max(50, 50 + 30), 100) = 80, layout = min(30 + 50,
        // 80) = 80; the box at 20 - 120.
        Case {
            name: "after padding in view",
            scroll: 120.0,
            sliver: extents(200.0, 80.0, 80.0, 200.0, 200.0),
            children: &[content(-100.0)],
        },
        // s = 180: p(170, 200) = 20; adapter: scroll 160, paint = min(150,
        // 260) - 160 < 0 = 0, layout 0; padding paint = min(0 + max(0, 0 +
        // 20), 100) = 20, layout = min(20 + 0, 20) = 20; the box at 20 - 180.
        Case {
            name: "only the after padding in view",
            scroll: 180.0,
            sliver: extents(200.0, 20.0, 20.0, 200.0, 200.0),
            children: &[content(-160.0)],
        },
    ];
    run_table("padding", &MAIN_AXES, CASES, |axis| {
        vec![
            sliver_node(RenderSliverPadding::new(padding_for(
                axis, 20.0, 30.0, 10.0, 15.0,
            )))
            .label("sliver")
            .child(
                sliver_node(RenderSliverToBoxAdapter::new()).child(sized(axis, 150.0).label("c0")),
            ),
            adapter(axis, 500.0, "filler"),
        ]
    });
}

// ============================================================================
// RenderSliverFillRemaining and its two variants
// ============================================================================

/// A fill sliver after an adapter of `before` px, its child `child` px long
/// (its intrinsic extent), mounted at each of `cases`.
struct FillGroup {
    before: f64,
    child: f64,
    cases: &'static [Case],
}

/// Runs every case of every group, over the adapter and the fill sliver
/// `fill` makes (labelled `sliver`, its child `c0`).
fn run_fill_table(table: &str, groups: &[FillGroup], fill: impl Fn() -> TreeNode) {
    let mut m = Mismatches::default();
    for group in groups {
        for case in group.cases {
            for &(axis, cross_axis) in &ALL_AXES {
                let slivers = vec![
                    adapter(axis, group.before, "before"),
                    fill()
                        .label("sliver")
                        .child(sized(axis, group.child).label("c0")),
                ];
                let run = mount(axis, cross_axis, case.scroll, VIEWPORT_MAIN, slivers);
                check_case(&mut m, &run, axis, cross_axis, VIEWPORT_MAIN, case);
            }
        }
    }
    m.assert_none(table);
}

/// A fill sliver after an adapter of 30 px or 180 px, with a child whose
/// intrinsic extent is 10 px or 120 px.
///
/// Its extent is `max(100 - preceding, child)`, which it also scrolls; it
/// paints `calcPaint(0, extent)` and caches `calcCache(0, extent)`. Its max paint extent is its
/// extent, which a clip and a decoration around it cover once it is scrolled. The child fills the
/// extent, at the sliver's layout offset less its scroll offset.
#[test]
fn harness_sliver_fill_remaining_geometry_by_scroll_offset() {
    const SHORT_CHILD_AFTER_30: &[Case] = &[
        // extent = max(100 - 30, 10) = 70; remaining 70, scroll 0: paint =
        // min(70, 70) = 70; cache = min(70, 350 - 30) = 70; child at 30.
        Case {
            name: "short child, nothing to scroll",
            scroll: 0.0,
            sliver: extents(70.0, 70.0, 70.0, 70.0, 70.0),
            children: &[full("c0", 30.0, 70.0)],
        },
    ];
    const TALL_CHILD_AFTER_30: &[Case] = &[
        // extent = max(70, 120) = 120; remaining 70: paint = min(120, 70) =
        // 70; cache = min(120, 320) = 120; child at 30.
        Case {
            name: "tall child at the start",
            scroll: 0.0,
            sliver: extents(120.0, 70.0, 70.0, 120.0, 120.0),
            children: &[full("c0", 30.0, 120.0)],
        },
        // s = 30: the adapter is gone, scroll 0, remaining 100: paint =
        // min(120, 0 + 100) - 0 = 100; child at 0.
        Case {
            name: "tall child at the top",
            scroll: 30.0,
            sliver: extents(120.0, 100.0, 100.0, 120.0, 120.0),
            children: &[full("c0", 0.0, 120.0)],
        },
        // s = 50: scroll 20: paint = min(120, 120) - 20 = 100; cache = min(120,
        // 370) - max(0, 20 - 20) = 120; child at -20.
        Case {
            name: "tall child scrolled 20",
            scroll: 50.0,
            sliver: extents(120.0, 100.0, 100.0, 120.0, 120.0),
            children: &[full("c0", -20.0, 120.0)],
        },
    ];
    const SHORT_CHILD_AFTER_180: &[Case] = &[
        // The adapter fills the viewport (layout 100), so the sliver has no
        // room: remaining 0, extent = max(100 - 180, 10) = 10; paint =
        // min(10, 0) = 0; cache = min(10, 350 - 180) = 10; child at 180, past the viewport.
        Case {
            name: "short child after a full viewport",
            scroll: 0.0,
            sliver: extents(10.0, 0.0, 0.0, 10.0, 10.0),
            children: &[full("c0", 180.0, 10.0)],
        },
        // s = 90: the adapter lays out 90, remaining 10: paint = min(10, 10) =
        // 10; child at 90.
        Case {
            name: "short child at the end",
            scroll: 90.0,
            sliver: extents(10.0, 10.0, 10.0, 10.0, 10.0),
            children: &[full("c0", 90.0, 10.0)],
        },
    ];
    run_fill_table(
        "fill remaining",
        &[
            FillGroup {
                before: 30.0,
                child: 10.0,
                cases: SHORT_CHILD_AFTER_30,
            },
            FillGroup {
                before: 30.0,
                child: 120.0,
                cases: TALL_CHILD_AFTER_30,
            },
            FillGroup {
                before: 180.0,
                child: 10.0,
                cases: SHORT_CHILD_AFTER_180,
            },
        ],
        || sliver_node(RenderSliverFillRemaining::new()),
    );
}

/// The same fill sliver for a scrollable child: it scrolls one viewport,
/// whatever its child, and gives the child the remaining paint extent.
///
/// extent = `remaining_paint_extent`, `scroll = 100`, `paint = calcPaint(0,
/// extent)`, `cache = calcCache(0, 100)`, and an extent of 0 with a nonzero
/// cache extent gives the child that cache extent as its maximum.
#[test]
fn harness_sliver_fill_remaining_with_scrollable_geometry_by_scroll_offset() {
    const AFTER_30: &[Case] = &[
        // remaining 70: paint = min(70, 70) = 70; cache = min(100, 350 - 30) =
        // 100; the child is 70 long, at 30.
        Case {
            name: "after 30 px, at the start",
            scroll: 0.0,
            sliver: extents(100.0, 70.0, 70.0, 70.0, 100.0),
            children: &[full("c0", 30.0, 70.0)],
        },
        // s = 30: remaining 100, scroll 0: paint 100; cache = min(100, 350) =
        // 100; the child is 100 long, at 0.
        Case {
            name: "after 30 px, scrolled to it",
            scroll: 30.0,
            sliver: extents(100.0, 100.0, 100.0, 100.0, 100.0),
            children: &[full("c0", 0.0, 100.0)],
        },
    ];
    const AFTER_180: &[Case] = &[
        // remaining 0, so extent 0; cache = min(100, 350 - 180) = 100 > 0, so
        // the child may be 100 long: it takes it. paint 0; child at 180.
        Case {
            name: "after a full viewport, at the start",
            scroll: 0.0,
            sliver: extents(100.0, 0.0, 0.0, 0.0, 100.0),
            children: &[full("c0", 180.0, 100.0)],
        },
        // s = 90: remaining 10: paint = min(10, 10) = 10; the child is 10
        // long, at 90.
        Case {
            name: "after a full viewport, 10 px in view",
            scroll: 90.0,
            sliver: extents(100.0, 10.0, 10.0, 10.0, 100.0),
            children: &[full("c0", 90.0, 10.0)],
        },
        // s = 180: remaining 100, scroll 0: paint 100; the child is 100 long,
        // at 0.
        Case {
            name: "after a full viewport, scrolled to it",
            scroll: 180.0,
            sliver: extents(100.0, 100.0, 100.0, 100.0, 100.0),
            children: &[full("c0", 0.0, 100.0)],
        },
    ];
    run_fill_table(
        "fill remaining with scrollable",
        &[
            FillGroup {
                before: 30.0,
                child: 10_000.0,
                cases: AFTER_30,
            },
            FillGroup {
                before: 180.0,
                child: 10_000.0,
                cases: AFTER_180,
            },
        ],
        || sliver_node(RenderSliverFillRemainingWithScrollable::new()),
    );
    // No child: the geometry of "after 30 px, at the start", and nothing to
    // lay out or place.
    let childless = Case {
        name: "no child, after 30 px",
        scroll: 0.0,
        sliver: extents(100.0, 70.0, 70.0, 70.0, 100.0),
        children: &[],
    };
    let mut m = Mismatches::default();
    for &(axis, cross_axis) in &ALL_AXES {
        let slivers = vec![
            adapter(axis, 30.0, "before"),
            sliver_node(RenderSliverFillRemainingWithScrollable::new()).label("sliver"),
        ];
        let run = mount(axis, cross_axis, 0.0, VIEWPORT_MAIN, slivers);
        check_case(&mut m, &run, axis, cross_axis, VIEWPORT_MAIN, &childless);
    }
    m.assert_none("fill remaining with scrollable, no child");
}

/// The same fill sliver that also takes the overscroll: its maximum extent
/// is `remaining_paint_extent - min(overlap, 0)`, at least its
/// extent, and it paints `min(max_extent, remaining_paint_extent)`.
#[test]
fn harness_sliver_fill_remaining_and_overscroll_geometry_by_scroll_offset() {
    const SHORT_CHILD_AFTER_30: &[Case] = &[
        // extent = max(70, 10) = 70, max_extent = 70 + 0 = 70: paint = 70, max
        // paint 70, cache = min(70, 320) = 70; child at 30.
        Case {
            name: "short child, nothing to scroll",
            scroll: 0.0,
            sliver: extents(70.0, 70.0, 70.0, 70.0, 70.0),
            children: &[full("c0", 30.0, 70.0)],
        },
    ];
    const TALL_CHILD_AFTER_30: &[Case] = &[
        // extent = max(70, 120) = 120, max_extent = max(120, 70 + 0) = 120:
        // paint = min(120, 70) = 70, max paint 120, cache = min(120, 320) =
        // 120; child at 30.
        Case {
            name: "tall child at the start",
            scroll: 0.0,
            sliver: extents(120.0, 70.0, 70.0, 120.0, 120.0),
            children: &[full("c0", 30.0, 120.0)],
        },
        // s = 30: scroll 0, remaining 100: max_extent = max(120, 100) = 120;
        // paint = min(120, 100) = 100; child at 0.
        Case {
            name: "tall child at the top",
            scroll: 30.0,
            sliver: extents(120.0, 100.0, 100.0, 120.0, 120.0),
            children: &[full("c0", 0.0, 120.0)],
        },
        // s = 50: scroll 20, remaining 100: max_extent = max(120, 100) =
        // 120; paint = 100; cache = min(120, 370) - 0 = 120; child at -20.
        Case {
            name: "tall child scrolled 20",
            scroll: 50.0,
            sliver: extents(120.0, 100.0, 100.0, 120.0, 120.0),
            children: &[full("c0", -20.0, 120.0)],
        },
    ];
    const SHORT_CHILD_AFTER_180: &[Case] = &[
        // remaining 0: extent = max(100 - 180, 10) = 10, max_extent = max(10,
        // 0 + 0) = 10; paint = min(10, 0) = 0, max paint 10, cache 10; child
        // at 180, past the viewport.
        Case {
            name: "short child after a full viewport",
            scroll: 0.0,
            sliver: extents(10.0, 0.0, 0.0, 10.0, 10.0),
            children: &[full("c0", 180.0, 10.0)],
        },
        // s = 90: remaining 10: max_extent = max(10, 10) = 10; paint = 10;
        // child at 90.
        Case {
            name: "short child at the end",
            scroll: 90.0,
            sliver: extents(10.0, 10.0, 10.0, 10.0, 10.0),
            children: &[full("c0", 90.0, 10.0)],
        },
    ];
    run_fill_table(
        "fill remaining and overscroll",
        &[
            FillGroup {
                before: 30.0,
                child: 10.0,
                cases: SHORT_CHILD_AFTER_30,
            },
            FillGroup {
                before: 30.0,
                child: 120.0,
                cases: TALL_CHILD_AFTER_30,
            },
            FillGroup {
                before: 180.0,
                child: 10.0,
                cases: SHORT_CHILD_AFTER_180,
            },
        ],
        || sliver_node(RenderSliverFillRemainingAndOverscroll::new()),
    );

    // A position written past the content, which a clamped position cannot be:
    // the 30 px adapter and a 10 px child leave 70 px of content in a 100 px
    // viewport, and the offset is 70. The sliver sees scroll 40 and remaining
    // 100: extent = max(100 - 30, 10) = 70, max_extent = max(70, 100 - 0) =
    // 100 (the scroll offset is not added), so it paints min(100, 100) = 100,
    // scrolls 70 and caches calcCache(0, 70) = 70. The child is 70 long, the
    // extent, and sits at -40.
    const OVERSCROLLED: Case = Case {
        name: "overscrolled past the content",
        scroll: 70.0,
        sliver: extents(70.0, 100.0, 100.0, 100.0, 70.0),
        children: &[full("c0", -40.0, 70.0)],
    };
    let mut m = Mismatches::default();
    for &(axis, cross_axis) in &ALL_AXES {
        let (position, writer) = ScrollPosition::with_writer(0.0);
        let slivers = vec![
            adapter(axis, 30.0, "before"),
            sliver_node(RenderSliverFillRemainingAndOverscroll::new())
                .label("sliver")
                .child(sized(axis, 10.0).label("c0")),
        ];
        let mut run = mount_at(axis, cross_axis, position, VIEWPORT_MAIN, slivers);
        writer.set_pixels(OVERSCROLLED.scroll, OffsetWriteCause::UserInput);
        let viewport = run.root();
        run.update::<RenderViewport<ScrollPosition>>(viewport, |_| {});
        run.relayout();
        check_case(&mut m, &run, axis, cross_axis, VIEWPORT_MAIN, &OVERSCROLLED);
    }
    m.assert_none("fill remaining and overscroll, overscrolled");
}

// ============================================================================
// RenderSliverFillViewport
// ============================================================================

/// Five children, each `fraction` of the 100 px viewport, at several scroll
/// offsets.
///
/// Each child is `100 * fraction` long and the sliver scrolls `5 * extent`.
/// It paints `calcPaint(0, scroll)` and caches `calcCache(0, scroll)`.
#[test]
fn harness_sliver_fill_viewport_geometry_by_scroll_offset() {
    const HALF: &[Case] = &[
        // fraction 0.5, extent 50, scroll 250. s = 0: paint = min(250, 100) =
        // 100; cache = min(250, 350) = 250; child k at 50k.
        Case {
            name: "half, at the start",
            scroll: 0.0,
            sliver: extents(250.0, 100.0, 100.0, 250.0, 250.0),
            children: &[
                full("c0", 0.0, 50.0),
                full("c1", 50.0, 50.0),
                full("c4", 200.0, 50.0),
            ],
        },
        // s = 75: paint = min(250, 175) - 75 = 100; cache = min(250, 425) - 0 =
        // 250; child k at 50k - 75.
        Case {
            name: "half, scrolled 75",
            scroll: 75.0,
            sliver: extents(250.0, 100.0, 100.0, 250.0, 250.0),
            children: &[
                full("c0", -75.0, 50.0),
                full("c1", -25.0, 50.0),
                full("c2", 25.0, 50.0),
                full("c3", 75.0, 50.0),
                full("c4", 125.0, 50.0),
            ],
        },
        // s = 150, the end: paint = min(250, 250) - 150 = 100; child k at 50k
        // - 150.
        Case {
            name: "half, at the end",
            scroll: 150.0,
            sliver: extents(250.0, 100.0, 100.0, 250.0, 250.0),
            children: &[
                full("c0", -150.0, 50.0),
                full("c3", 0.0, 50.0),
                full("c4", 50.0, 50.0),
            ],
        },
    ];
    const THREE_QUARTERS: &[Case] = &[
        // fraction 0.75, extent 75, scroll 375. s = 0: paint = 100; cache =
        // min(375, 350) - 0 = 350; child k at 75k.
        Case {
            name: "three quarters, at the start",
            scroll: 0.0,
            sliver: extents(375.0, 100.0, 100.0, 375.0, 350.0),
            children: &[
                full("c0", 0.0, 75.0),
                full("c1", 75.0, 75.0),
                full("c4", 300.0, 75.0),
            ],
        },
        // s = 200: paint = min(375, 300) - 200 = 100; cache = min(375, 550) -
        // 0 = 375, below the remaining 550; child k at 75k - 200.
        Case {
            name: "three quarters, scrolled 200",
            scroll: 200.0,
            sliver: extents(375.0, 100.0, 100.0, 375.0, 375.0),
            children: &[
                full("c0", -200.0, 75.0),
                full("c2", -50.0, 75.0),
                full("c3", 25.0, 75.0),
                full("c4", 100.0, 75.0),
            ],
        },
        // s = 275, the end: paint = min(375, 375) - 275 = 100; cache =
        // min(375, 625) - max(0, 275 - 250) = 350; child k at 75k - 275.
        Case {
            name: "three quarters, at the end",
            scroll: 275.0,
            sliver: extents(375.0, 100.0, 100.0, 375.0, 350.0),
            children: &[full("c0", -275.0, 75.0), full("c4", 25.0, 75.0)],
        },
    ];
    let mut m = Mismatches::default();
    for (fraction, cases) in [(0.5, HALF), (0.75, THREE_QUARTERS)] {
        for case in cases {
            for &(axis, cross_axis) in &ALL_AXES {
                let pages = (0..5).map(|index| leaf().label(LABELS[index]));
                let fill = pages.fold(
                    sliver_node(RenderSliverFillViewport::new(fraction)).label("sliver"),
                    TreeNode::child,
                );
                let run = mount(axis, cross_axis, case.scroll, VIEWPORT_MAIN, vec![fill]);
                check_case(&mut m, &run, axis, cross_axis, VIEWPORT_MAIN, case);
            }
        }
    }
    m.assert_none("fill viewport");
}

// ============================================================================
// RenderSliverMainAxisGroup
// ============================================================================

/// Three adapters of 60, 90 and 50 px (200 px) in a group, then a 300 px
/// filler.
///
/// The group lays each child out with the scroll offset and paint room the
/// children before it left (`scroll_offset = max(0, s - scrolled)`,
/// `remaining_paint_extent = 100 - calcPaint(0, scrolled)`), places each at
/// the sum of the layout extents before it, or at its place in the content where it is not
/// reached yet, scrolls their sum, 200, and paints
/// the furthest paint end of a child, at most the remaining paint extent.
#[test]
fn harness_sliver_main_axis_group_geometry_by_scroll_offset() {
    const CASES: &[Case] = &[
        // s = 0: the children paint min(60, 100) = 60, min(90, 40) = 40 and
        // min(50, 0) = 0, laid out at 0 and 60; the third is not reached yet and stands where a
        // scroll brings it in from, 60 + 90 = 150. The group paints 100 and caches
        // min(200, 350) = 200.
        Case {
            name: "at the start",
            scroll: 0.0,
            sliver: extents(200.0, 100.0, 100.0, 200.0, 200.0),
            children: &[
                full("b1", 0.0, 60.0),
                full("b2", 60.0, 90.0),
                full("b3", 150.0, 50.0),
            ],
        },
        // s = 40: paints 20, 80 and 0, layout offsets 0 and 20, the third at 150 - 40; the first
        // box is scrolled 40.
        Case {
            name: "first child scrolled 40",
            scroll: 40.0,
            sliver: extents(200.0, 100.0, 100.0, 200.0, 200.0),
            children: &[
                full("b1", -40.0, 60.0),
                full("b2", 20.0, 90.0),
                full("b3", 110.0, 50.0),
            ],
        },
        // s = 100: the first child is gone (paint 0), the second paints 50
        // from scroll 40, the third 50: layout offsets 0, 0 and 50.
        Case {
            name: "second child scrolled 40",
            scroll: 100.0,
            sliver: extents(200.0, 100.0, 100.0, 200.0, 200.0),
            children: &[
                full("b1", -100.0, 60.0),
                full("b2", -40.0, 90.0),
                full("b3", 50.0, 50.0),
            ],
        },
        // s = 150: only the third child paints, 50, from its start: the group
        // paints 50.
        Case {
            name: "last child at the top",
            scroll: 150.0,
            sliver: extents(200.0, 50.0, 50.0, 200.0, 200.0),
            children: &[
                full("b1", -150.0, 60.0),
                full("b2", -90.0, 90.0),
                full("b3", 0.0, 50.0),
            ],
        },
        // s = 230, past the group: nothing paints, every child sits at its
        // scroll offset less 230 from layout offset 0.
        Case {
            name: "scrolled past the group",
            scroll: 230.0,
            sliver: extents(200.0, 0.0, 0.0, 200.0, 200.0),
            children: &[
                full("b1", -230.0, 60.0),
                full("b2", -170.0, 90.0),
                full("b3", -80.0, 50.0),
            ],
        },
    ];
    run_table("main axis group", &ALL_AXES, CASES, |axis| {
        vec![
            sliver_node(RenderSliverMainAxisGroup::new())
                .label("sliver")
                .child(adapter(axis, 60.0, "b1"))
                .child(adapter(axis, 90.0, "b2"))
                .child(adapter(axis, 50.0, "b3")),
            adapter(axis, 300.0, "filler"),
        ]
    });
}

// ============================================================================
// RenderSliverCrossAxisGroup
// ============================================================================

/// A box `main` from the leading edge in the track at `cross`, 50 px wide.
const fn track(label: &'static str, main: f64, cross: f64, main_extent: f64) -> Child {
    Child {
        label,
        main,
        cross,
        main_extent,
        cross_extent: 50.0,
    }
}

/// Two tracks of equal flex over a 100 px cross axis, holding adapters of 60
/// and 150 px, then a 300 px filler.
///
/// Each track is 50 px wide and sees the group's scroll offset. The group
/// takes the longest track's extents: it scrolls 150, paints `calcPaint(0,
/// 150)`, caches `calcCache(0, 150)`, and every track's box sits at `-s`.
#[test]
fn harness_sliver_cross_axis_group_geometry_by_scroll_offset() {
    const CASES: &[Case] = &[
        // s = 0: the long track paints min(150, 100) = 100 (the short one 60);
        // cache = min(150, 350) = 150.
        Case {
            name: "at the start",
            scroll: 0.0,
            sliver: extents(150.0, 100.0, 100.0, 150.0, 150.0),
            children: &[track("a", 0.0, 0.0, 60.0), track("b", 0.0, 50.0, 150.0)],
        },
        // s = 30: the long track paints min(150, 130) - 30 = 100 (the short
        // one 30).
        Case {
            name: "scrolled 30",
            scroll: 30.0,
            sliver: extents(150.0, 100.0, 100.0, 150.0, 150.0),
            children: &[track("a", -30.0, 0.0, 60.0), track("b", -30.0, 50.0, 150.0)],
        },
        // s = 100: the short track is gone; the long one paints min(150, 200)
        // - 100 = 50.
        Case {
            name: "short track gone",
            scroll: 100.0,
            sliver: extents(150.0, 50.0, 50.0, 150.0, 150.0),
            children: &[
                track("a", -100.0, 0.0, 60.0),
                track("b", -100.0, 50.0, 150.0),
            ],
        },
        // s = 150, the end of both tracks: nothing paints; cache = min(150,
        // 500) - max(0, 150 - 150) = 150.
        Case {
            name: "scrolled past both tracks",
            scroll: 150.0,
            sliver: extents(150.0, 0.0, 0.0, 150.0, 150.0),
            children: &[
                track("a", -150.0, 0.0, 60.0),
                track("b", -150.0, 50.0, 150.0),
            ],
        },
    ];
    run_table("cross axis group", &ALL_AXES, CASES, |axis| {
        vec![
            sliver_node(RenderSliverCrossAxisGroup::new())
                .label("sliver")
                .child(adapter(axis, 60.0, "a"))
                .child(adapter(axis, 150.0, "b")),
            adapter(axis, 300.0, "filler"),
        ]
    });
}

// ============================================================================
// Persistent headers
// ============================================================================

/// The viewport the header tables share: 200 px, taller than the header.
const HEADER_VIEWPORT: f64 = 200.0;

/// A header of 40 px minimum and 120 px maximum extent over a 600 px content
/// box, in a 200 px viewport.
///
/// The header's child is laid out `max(40, 120 - min(s, 120))` long, and the
/// header's `child_position` is the child's offset from the sliver's leading
/// edge.
fn run_header_table(table: &str, cases: &[Case], header: impl Fn() -> TreeNode) {
    let mut m = Mismatches::default();
    for case in cases {
        for &(axis, cross_axis) in &ALL_AXES {
            let slivers = vec![
                header().label("sliver").child(leaf().label("h")),
                adapter(axis, 600.0, "content"),
            ];
            let run = mount(axis, cross_axis, case.scroll, HEADER_VIEWPORT, slivers);
            check_case(&mut m, &run, axis, cross_axis, HEADER_VIEWPORT, case);
        }
    }
    m.assert_none(table);
}

/// The scrolling header (min 40, max 120): it shrinks by the scroll offset
/// down to its minimum, then scrolls off with its child kept at `min(0, paint
/// - child_extent)`.
///
/// `paint = clamp(120 - s, 0, 200)`, `layout = paint`, `scroll = max paint =
/// 120`, `cache = calcCache(0, 120)`, and the content after it starts at the
/// header's layout extent less its own scroll offset `max(0, s - 120)`.
#[test]
fn harness_sliver_persistent_header_scrolling_geometry_by_scroll_offset() {
    const CASES: &[Case] = &[
        // s = 0: paint 120, child 120 at 0; cache = min(120, 450) = 120;
        // content at 120.
        Case {
            name: "expanded",
            scroll: 0.0,
            sliver: extents(120.0, 120.0, 120.0, 120.0, 120.0),
            children: &[full("h", 0.0, 120.0), full("content", 120.0, 600.0)],
        },
        // s = 50: paint 70, child max(40, 70) = 70 at min(0, 70 - 70) = 0;
        // content at 70.
        Case {
            name: "shrinking",
            scroll: 50.0,
            sliver: extents(120.0, 70.0, 70.0, 120.0, 120.0),
            children: &[full("h", 0.0, 70.0), full("content", 70.0, 600.0)],
        },
        // s = 100: paint 20, child max(40, 20) = 40 at min(0, 20 - 40) = -20;
        // content at 20.
        Case {
            name: "shrunk to its minimum and leaving",
            scroll: 100.0,
            sliver: extents(120.0, 20.0, 20.0, 120.0, 120.0),
            children: &[full("h", -20.0, 40.0), full("content", 20.0, 600.0)],
        },
        // s = 150: paint clamp(-30) = 0, child 40 at min(0, -30 - 40) = -70;
        // content scrolled 30 at 0 - 30.
        Case {
            name: "scrolled off",
            scroll: 150.0,
            sliver: extents(120.0, 0.0, 0.0, 120.0, 120.0),
            children: &[full("h", -70.0, 40.0), full("content", -30.0, 600.0)],
        },
        // s = 400: the cache window [150, 850] starts past the header, so
        // cache = min(120, 850) - max(0, 150) < 0 = 0; child at min(0, -280 -
        // 40) = -320; content scrolled 280.
        Case {
            name: "far past the header",
            scroll: 400.0,
            sliver: extents(120.0, 0.0, 0.0, 120.0, 0.0),
            children: &[full("h", -320.0, 40.0), full("content", -280.0, 600.0)],
        },
    ];
    run_header_table("scrolling header", CASES, || {
        sliver_node(RenderSliverScrollingPersistentHeader::new(40.0, 120.0))
    });
}

/// The pinned header (min 40, max 120): its child stays at the leading edge,
/// `max(40, 120 - min(s, 120))` long.
///
/// `layout = clamp(120 - s, 0, 200)`, `paint = child extent`, `scroll = max
/// paint = 120` and, with a layout extent left, `cache = -cache_origin +
/// layout`, otherwise the layout extent, 0.
#[test]
fn harness_sliver_persistent_header_pinned_geometry_by_scroll_offset() {
    const CASES: &[Case] = &[
        // s = 0: layout 120, paint 120; cache = 0 + 120.
        Case {
            name: "expanded",
            scroll: 0.0,
            sliver: extents(120.0, 120.0, 120.0, 120.0, 120.0),
            children: &[full("h", 0.0, 120.0), full("content", 120.0, 600.0)],
        },
        // s = 50: layout 70, paint 70; cache = 50 + 70 = 120.
        Case {
            name: "shrinking",
            scroll: 50.0,
            sliver: extents(120.0, 70.0, 70.0, 120.0, 120.0),
            children: &[full("h", 0.0, 70.0), full("content", 70.0, 600.0)],
        },
        // s = 100: layout 20, paint max(40, 20) = 40: it covers 20 px of the
        // content; cache = 100 + 20 = 120.
        Case {
            name: "pinned over the content",
            scroll: 100.0,
            sliver: extents(120.0, 40.0, 20.0, 120.0, 120.0),
            children: &[full("h", 0.0, 40.0), full("content", 20.0, 600.0)],
        },
        // s = 150: layout 0, so cache 0; paint stays 40; content scrolled 30.
        Case {
            name: "content scrolled 30",
            scroll: 150.0,
            sliver: extents(120.0, 40.0, 0.0, 120.0, 0.0),
            children: &[full("h", 0.0, 40.0), full("content", -30.0, 600.0)],
        },
        // s = 400: the same header, content scrolled 280.
        Case {
            name: "far past the header",
            scroll: 400.0,
            sliver: extents(120.0, 40.0, 0.0, 120.0, 0.0),
            children: &[full("h", 0.0, 40.0), full("content", -280.0, 600.0)],
        },
    ];
    run_header_table("pinned header", CASES, || {
        sliver_node(RenderSliverPinnedPersistentHeader::new(40.0, 120.0))
    });
}

/// The floating header and the floating pinned header (min 40, max 120), laid
/// out once at each offset so that their effective scroll offset is the
/// offset itself.
///
/// Floating: `paint = clamp(120 - s, 0, 200)`, `layout = paint`, `cache =
/// layout`, child at `min(0, paint - child_extent)`. Floating pinned: the
/// paint is held to at least the 40 px minimum, the layout is `clamp(120 - s,
/// 0, paint)` and the child stays at 0.
#[test]
fn harness_sliver_persistent_header_floating_and_floating_pinned_geometry_by_scroll_offset() {
    const FLOATING: &[Case] = &[
        // s = 0: paint 120, child 120 at 0.
        Case {
            name: "floating, expanded",
            scroll: 0.0,
            sliver: extents(120.0, 120.0, 120.0, 120.0, 120.0),
            children: &[full("h", 0.0, 120.0), full("content", 120.0, 600.0)],
        },
        // s = 50: paint 70, child 70 at min(0, 0) = 0; cache = layout = 70.
        Case {
            name: "floating, shrinking",
            scroll: 50.0,
            sliver: extents(120.0, 70.0, 70.0, 120.0, 70.0),
            children: &[full("h", 0.0, 70.0), full("content", 70.0, 600.0)],
        },
        // s = 100: paint 20, child 40 at min(0, 20 - 40) = -20.
        Case {
            name: "floating, leaving",
            scroll: 100.0,
            sliver: extents(120.0, 20.0, 20.0, 120.0, 20.0),
            children: &[full("h", -20.0, 40.0), full("content", 20.0, 600.0)],
        },
        // s = 150: paint 0, child at min(0, -30 - 40) = -70; content scrolled
        // 30.
        Case {
            name: "floating, scrolled off",
            scroll: 150.0,
            sliver: extents(120.0, 0.0, 0.0, 120.0, 0.0),
            children: &[full("h", -70.0, 40.0), full("content", -30.0, 600.0)],
        },
        // s = 400: child at min(0, -280 - 40) = -320; content scrolled 280.
        Case {
            name: "floating, far past",
            scroll: 400.0,
            sliver: extents(120.0, 0.0, 0.0, 120.0, 0.0),
            children: &[full("h", -320.0, 40.0), full("content", -280.0, 600.0)],
        },
    ];
    const FLOATING_PINNED: &[Case] = &[
        // s = 0: paint 120, layout 120.
        Case {
            name: "floating pinned, expanded",
            scroll: 0.0,
            sliver: extents(120.0, 120.0, 120.0, 120.0, 120.0),
            children: &[full("h", 0.0, 120.0), full("content", 120.0, 600.0)],
        },
        // s = 50: paint clamp(70, 40, 200) = 70, layout 70.
        Case {
            name: "floating pinned, shrinking",
            scroll: 50.0,
            sliver: extents(120.0, 70.0, 70.0, 120.0, 70.0),
            children: &[full("h", 0.0, 70.0), full("content", 70.0, 600.0)],
        },
        // s = 100: paint clamp(20, 40, 200) = 40, layout clamp(20, 0, 40) =
        // 20; the child stays at 0.
        Case {
            name: "floating pinned, pinned over the content",
            scroll: 100.0,
            sliver: extents(120.0, 40.0, 20.0, 120.0, 20.0),
            children: &[full("h", 0.0, 40.0), full("content", 20.0, 600.0)],
        },
        // s = 150: paint 40, layout clamp(-30, 0, 40) = 0.
        Case {
            name: "floating pinned, content scrolled 30",
            scroll: 150.0,
            sliver: extents(120.0, 40.0, 0.0, 120.0, 0.0),
            children: &[full("h", 0.0, 40.0), full("content", -30.0, 600.0)],
        },
        // s = 400: the same header, content scrolled 280.
        Case {
            name: "floating pinned, far past",
            scroll: 400.0,
            sliver: extents(120.0, 40.0, 0.0, 120.0, 0.0),
            children: &[full("h", 0.0, 40.0), full("content", -280.0, 600.0)],
        },
    ];
    run_header_table("floating header", FLOATING, || {
        sliver_node(RenderSliverFloatingPersistentHeader::new(40.0, 120.0, None))
    });
    run_header_table("floating pinned header", FLOATING_PINNED, || {
        sliver_node(RenderSliverFloatingPinnedPersistentHeader::new(
            40.0, 120.0, None,
        ))
    });
}

/// `RenderSliverPadding` and `RenderSliverList` stop counting and retaining
/// items at `scroll_offset + cache_origin + remaining_cache_extent` rather
/// than overshooting by `|cache_origin|`, and `RenderSliverPadding` advances
/// `cache_origin` by `before_pad_cache` when scrolled past `cache_extent`.
#[test]
fn harness_sliver_padding_cache_offset_stops_at_cache_window_end() {
    // 1. At s = 150 in a 100 px viewport (cache_extent = 250):
    //    cache_origin = -150, remaining_cache_extent = 500 -> cache window [0, 500].
    //    Padding has before = 10 ([0..10]), pinned header child (min 40, max 120,
    //    scroll_extent = 120, cache_extent = 0 once scrolled past 120 at child_scroll = 140),
    //    and after = 400 ([130..530]).
    //    Intersection of [130..530] with [0..500] is 370 (not 400!), so total cache_extent = 380.
    for &(axis, cross_axis) in &MAIN_AXES {
        let slivers = vec![
            sliver_node(RenderSliverPadding::new(padding_for(
                axis, 10.0, 400.0, 0.0, 0.0,
            )))
            .label("sliver")
            .child(
                sliver_node(RenderSliverPinnedPersistentHeader::new(40.0, 120.0))
                    .child(leaf().label("h")),
            ),
            adapter(axis, 500.0, "filler"),
        ];
        let run = mount(axis, cross_axis, 150.0, VIEWPORT_MAIN, slivers);
        let geom = run.sliver_geometry(run.id("sliver"));
        assert_eq!(
            geom.cache_extent, 380.0,
            "[{axis:?}/{cross_axis:?}] padding cache_extent must stop at cache window end 500"
        );
    }

    // 2. Scrolled past cache_extent (s = 300, cache_origin = -250, remaining_cache_extent = 600,
    //    window [50, 650]): padding with before = 100 ([0..100], before_pad_cache = 50) and
    //    after = 400 ([600..1000], after_pad_cache = 50) wrapping a 500 px adapter ([100..600])
    //    must hand the child cache_origin = -200, remaining_cache_extent = 550 (window [0, 550]
    //    in child coords = [100, 650] in parent coords, child cache = 500), reporting total
    //    cache_extent = min(50 + 500 + 50, 600) = 600.0 (not 550.0!).
    for &(axis, cross_axis) in &MAIN_AXES {
        let slivers = vec![
            sliver_node(RenderSliverPadding::new(padding_for(
                axis, 100.0, 400.0, 0.0, 0.0,
            )))
            .label("sliver")
            .child(adapter(axis, 500.0, "inner")),
            adapter(axis, 500.0, "filler"),
        ];
        let run = mount(axis, cross_axis, 300.0, VIEWPORT_MAIN, slivers);
        let geom = run.sliver_geometry(run.id("sliver"));
        assert_eq!(
            geom.cache_extent, 600.0,
            "[{axis:?}/{cross_axis:?}] padding scrolled past cache_extent must keep child cache window aligned"
        );
    }

    // 3. `RenderSliverList` (`constraints_to_scroll_window`) stops the region it keeps at
    //    `scroll_offset + cache_origin + remaining_cache_extent`: 20 items x 40 px (800 px) at
    //    s = 150 (cache window [0, 500]) retains items 0..13 ([0..520]), NOT 0..17 ([0..680])!
    let list_children = (0..20).map(|_| sized(TopToBottom, 40.0));
    let list = seeded(
        sliver_node(RenderSliverList::new(20, 40.0)).label("vlist"),
        list_children,
    );
    let mut run = mount(
        TopToBottom,
        LeftToRight,
        0.0,
        VIEWPORT_MAIN,
        vec![list, adapter(TopToBottom, 500.0, "filler")],
    );
    let vp = run.root();
    run.update::<RenderViewport<ScrollPosition>>(vp, |viewport| {
        let _ = viewport.set_offset(ScrollPosition::fixed(150.0));
    });
    run.relayout();
    let vlist_id = run.id("vlist");
    let (_, band) = take_demand::<RenderSliverList>(run.owner_mut(), vlist_id)
        .expect("the scrolled layout settles a band");
    assert_eq!(
        band.showing(0..13),
        IndexBand::new(0..13),
        "RenderSliverList at s = 150 (window [0, 500], 40 px items) must keep 0..13, not overshoot to 0..17"
    );
}

/// `RenderSliverMainAxisGroup` deducts `cache_extent_correction` from
/// `remaining_cache_extent`, reports `max_scroll_obstruction_extent` from
/// pinned children, walks `GrowthDirection::Reverse`, spills cleanly past eight
/// children, and allocates zero heap blocks during `perform_layout` for up to
/// eight children.
#[test]
fn harness_sliver_main_axis_group_propagates_cache_correction_obstruction_and_zero_allocs() {
    use flui_foundation::testing::heap::CountingAllocator;
    assert!(
        CountingAllocator::is_installed(),
        "render_object_harness must install CountingAllocator"
    );

    // 1. Pinned header (40..120, scroll 120, cache 0 at s = 150) + 100 px adapter ([120..220])
    //    + 10 x 40 px fixed-extent list ([220..620]) at s = 150 in a 100 px viewport:
    //    Group cache window is [0, 500]. After the pinned header (scroll 120, cache 0) and
    //    the 100 px adapter (cache_extent_correction = -120, cache 100), the list at 220
    //    must receive remaining_cache_extent = 500 - 100 + (-120) = 280 (not 520!), so only
    //    items 0..=6 ([220..500]) are in cache and items 7..=9 ([500..620]) stay unlaid-out;
    //    and the group reports max_scroll_obstruction_extent == 40.0.
    let items = (0..10).map(|index| leaf().label(LABELS[index]));
    let group = sliver_node(RenderSliverMainAxisGroup::new())
        .label("sliver")
        .child(
            sliver_node(RenderSliverPinnedPersistentHeader::new(40.0, 120.0))
                .child(leaf().label("h")),
        )
        .child(adapter(TopToBottom, 100.0, "mid"))
        .child(seeded(
            sliver_node(RenderSliverFixedExtentList::new(40.0, 10)).label("list"),
            items,
        ));
    let run = mount(
        TopToBottom,
        LeftToRight,
        150.0,
        VIEWPORT_MAIN,
        vec![group, adapter(TopToBottom, 500.0, "filler")],
    );
    let group_geom = run.sliver_geometry(run.id("sliver"));
    assert_eq!(
        group_geom.max_scroll_obstruction_extent, 40.0,
        "group must propagate pinned child's max_scroll_obstruction_extent"
    );
    let list_geom = run.sliver_geometry(run.id("list"));
    assert_eq!(
        list_geom.cache_extent, 280.0,
        "list inside group at offset 220 with cache window [0, 500] must cache 280 px, not 400 px"
    );

    // 2. Zero heap allocations for an 8-child `RenderSliverMainAxisGroup` across all 4 main axes.
    for &(axis, cross_axis) in &MAIN_AXES {
        let meter = flui_rendering::testing::SliverLayoutHeapMeter::default();
        let last_layout = std::rc::Rc::clone(&meter.last_layout);
        let mut group_node = sliver_node(RenderSliverMainAxisGroup::new()).label("group8");
        for &label in &LABELS[..8] {
            group_node = group_node.child(adapter(axis, 30.0, label));
        }
        let meter = sliver_node(meter).child(group_node);
        let mut run = mount(
            axis,
            cross_axis,
            45.0,
            VIEWPORT_MAIN,
            vec![meter, adapter(axis, 400.0, "filler")],
        );
        let viewport = run.root();
        run.update::<RenderViewport<ScrollPosition>>(viewport, |vp| {
            let _ = vp.set_offset(ScrollPosition::fixed(75.0));
        });
        run.relayout();
        let counts = last_layout.get();
        assert_eq!(
            counts.allocations, 0,
            "[{axis:?}/{cross_axis:?}] 8-child RenderSliverMainAxisGroup perform_layout must allocate 0 heap blocks, got {counts:?}"
        );
    }

    // 3. `> INLINE_GROUP_CHILDREN` (10 children) spills cleanly to the heap and places each child
    //    at its cumulative main-axis offset (`25 * i - 50` at scroll = 50 in a 300 px viewport).
    let mut group10 = sliver_node(RenderSliverMainAxisGroup::new()).label("group10");
    for &label in &LABELS[..10] {
        group10 = group10.child(adapter(TopToBottom, 25.0, label));
    }
    let run10 = mount(
        TopToBottom,
        LeftToRight,
        50.0,
        300.0,
        vec![group10, adapter(TopToBottom, 300.0, "filler")],
    );
    assert_eq!(
        run10.sliver_geometry(run10.id("group10")).scroll_extent,
        250.0
    );
    for (i, &label) in LABELS[..10].iter().enumerate() {
        let corner = run10
            .owner()
            .transform_to(run10.id(label), run10.root())
            .expect("transform to viewport")
            .transform_point(0.0, 0.0);
        assert_eq!(
            corner,
            (0.0, (i as f64) * 25.0 - 50.0),
            "10-child spill child {label}"
        );
    }

    // 4. `GrowthDirection::Reverse` (group placed BEFORE `center` child 1 in `RenderViewport`):
    //    in reverse growth (`child_count - 1 - walked`), child 2 (50 px) is closest to the center
    //    line (`scroll = -100` puts the center line at `y = 100`), so from the center line upward
    //    child 2 sits at `[50..100]`, child 1 (30 px) at `[20..50]`, and child 0 (20 px) at `[0..20]`.
    let rev_group = sliver_node(RenderSliverMainAxisGroup::new())
        .label("rev_group")
        .child(adapter(TopToBottom, 20.0, "r0"))
        .child(adapter(TopToBottom, 30.0, "r1"))
        .child(adapter(TopToBottom, 50.0, "r2"));
    let (pos, writer) = ScrollPosition::with_writer(0.0);
    let mut rev_vp = RenderViewport::with_offset(TopToBottom, LeftToRight, pos);
    let _ = rev_vp.set_center(Some(1));
    let mut rev_run = RenderTester::mount(box_node(rev_vp).child(rev_group).child(adapter(
        TopToBottom,
        200.0,
        "center_child",
    )))
    .with_size(Size::new(VIEWPORT_CROSS, VIEWPORT_MAIN))
    .run_layout();
    writer.set_pixels(-100.0, OffsetWriteCause::UserInput);
    let root = rev_run.root();
    rev_run.update::<RenderViewport<ScrollPosition>>(root, |_| {});
    rev_run.relayout();
    for (label, expected_y) in [("r0", 0.0), ("r1", 20.0), ("r2", 50.0)] {
        let corner = rev_run
            .owner()
            .transform_to(rev_run.id(label), rev_run.root())
            .expect("reverse child transform")
            .transform_point(0.0, 0.0);
        assert_eq!(
            corner,
            (0.0, expected_y),
            "Reverse growth RenderSliverMainAxisGroup child {label} must sit at y = {expected_y}"
        );
    }
}

/// A `RenderSliverList` whose walk fails partway through after measuring a
/// child that shifted the shown row must return that correction only to a next
/// layout whose offset still names that row, and not to a layout at another
/// row's offset.
#[test]
fn sliver_list_returns_failed_walk_correction_only_at_same_row() {
    use std::cell::Cell;
    use std::rc::Rc;

    use flui_foundation::Leaf;
    use flui_foundation::inspect::{Fields, Inspect};
    use flui_rendering::context::BoxLayoutContext;
    use flui_rendering::error::RenderError;
    use flui_rendering::parent_data::BoxParentData;
    use flui_rendering::traits::RenderBox;
    use flui_rendering::view::{CacheExtentStyle, ViewportOffset};

    #[derive(Debug)]
    struct FailWhenArmed {
        height: f64,
        armed: Rc<Cell<bool>>,
    }

    impl Inspect for FailWhenArmed {
        fn kind(&self) -> &'static str {
            "FailWhenArmed"
        }

        fn inspect(&self, _out: &mut Fields<'_>) {}
    }

    impl RenderBox for FailWhenArmed {
        type Arity = Leaf;
        type ParentData = BoxParentData;

        fn perform_layout(
            &mut self,
            ctx: &mut BoxLayoutContext<'_, Leaf, BoxParentData>,
        ) -> flui_rendering::RenderResult<Size> {
            if self.armed.get() {
                return Err(RenderError::TextContextBusy);
            }
            Ok(ctx
                .constraints()
                .constrain(Size::new(VIEWPORT_CROSS, self.height)))
        }
    }

    for (case, retry_offset, expected_offset) in [
        ("same row offset keeps the correction", 200.0, 230.0),
        (
            "another row offset drops the stale correction",
            400.0,
            400.0,
        ),
    ] {
        let armed = Rc::new(Cell::new(false));
        let items = (0..12).map(|index| {
            if index == 5 {
                box_node(FailWhenArmed {
                    height: 50.0,
                    armed: Rc::clone(&armed),
                })
            } else {
                let height = if index == 3 { 80.0 } else { 50.0 };
                sized(TopToBottom, height)
            }
        });
        let list = seeded(sliver_node(RenderSliverList::new(12, 50.0)), items).label("list");
        let (position, writer) = ScrollPosition::with_writer(0.0);
        let mut vp = RenderViewport::with_offset(TopToBottom, LeftToRight, position.clone());
        let _ = vp.set_cache_extent(0.0, CacheExtentStyle::Pixel);
        let mut run = RenderTester::mount(box_node(vp).label("vp").child(list))
            .with_size(Size::new(VIEWPORT_CROSS, VIEWPORT_MAIN))
            .run_layout();
        let vp_id = run.id("vp");

        // Layout 1 ran at offset 0 with cache_extent 0 (so only rows 0..2 were
        // measured, leaving row 3 at its 50.0 estimate). Now arm row 5 to fail
        // with a recoverable error, set cache_extent 60, and move to offset 200
        // (row 4): the walk measures row 3 (80.0, shifting row 4 by +30.0) and
        // fails at row 5.
        armed.set(true);
        writer.set_pixels(200.0, OffsetWriteCause::UserInput);
        run.update::<RenderViewport<ScrollPosition>>(vp_id, |viewport| {
            let _ = viewport.set_cache_extent(60.0, CacheExtentStyle::Pixel);
        });
        assert!(
            run.owner_mut().layout_pass().run_layout().is_err(),
            "{case}: premise: the walk fails partway at row 5"
        );

        // Disarm row 5 and lay out at `retry_offset`.
        armed.set(false);
        writer.set_pixels(retry_offset, OffsetWriteCause::UserInput);
        run.update::<RenderViewport<ScrollPosition>>(vp_id, |_| {});
        run.relayout();
        assert!(
            (position.pixels() - expected_offset).abs() < 0.5,
            "{case}: got offset {}, expected {expected_offset}",
            position.pixels()
        );
    }
}
