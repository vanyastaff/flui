//! Rows of the sticky-row mode of `RenderSliverList` and `RenderSliverVariedExtentList`
//! (`crates/flui-objects/src/sliver/sticky_rows.rs`, `band_parts.rs`): the header of the
//! section at the leading edge is painted there, over the rows and last, until the next header
//! pushes it off; it is hit before the row it covers, its extent is the list's scroll
//! obstruction, and a header the band has left is laid out by the sticky rule alone and named
//! as the index the list keeps outside its band. Every row runs on both lists, the measured one
//! and the authored one.
//!
//! The render tester services no child request, so a row seeds the children it reads with their
//! logical indices, as the element tree stamps them; a seeded child the band has left stays
//! attached, which is where the element would keep the stuck header.

use std::cell::Cell;
use std::rc::Rc;

use flui_foundation::Leaf;
use flui_foundation::geometry::{Point, Rect, Size};
use flui_foundation::inspect::{Fields, Inspect};
use flui_objects::{
    EAGER_EXTENT_LIMIT, ItemExtentDelegate, ItemExtentDimensions, RenderColoredBox,
    RenderSliverList, RenderSliverVariedExtentList, RenderViewport, StickyRows,
};
use flui_painting::styling::Color;
use flui_rendering::RenderResult;
use flui_rendering::constraints::{AxisDirection, SliverGeometry};
use flui_rendering::context::BoxLayoutContext;
use flui_rendering::parent_data::{BoxParentData, SliverMultiBoxAdaptorParentData};
use flui_rendering::testing::{FrameRun, ParentDataSeed, Probe, TreeNode, box_node, sliver_node};
use flui_rendering::traits::RenderBox;
use flui_rendering::view::{ScrollPosition, ViewportOffset};

use super::child_sized_header::CountsPaints;
use super::sliver_testing::{
    AXES, CROSS, MAIN, at, filler, fixed, frame, hits, physical, sized, viewport,
};

/// The rows of every list here: a thousand, 20 px along the axis.
const COUNT: usize = 1_000;
const ROW: f64 = 20.0;

/// The headers of every list here: row 0 and row 100, which starts 2 000 px in.
const HEADERS: [usize; 2] = [0, 100];

/// A scroll offset whose band (the cache reaches 250 px back) has left row 0: row 50 is at the
/// leading edge and the band starts at row 37.
const PAST_THE_BAND: f64 = 1_000.0;

/// Which of the two lists with sticky rows a row runs on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum List {
    /// `RenderSliverList`: a row's extent is its child's size.
    Measured,
    /// `RenderSliverVariedExtentList`: a row's extent is its delegate's answer.
    Authored,
}

const LISTS: [List; 2] = [List::Measured, List::Authored];

/// Rows [`ROW`] long and headers `header` long.
#[derive(Debug)]
struct Extents {
    header: f64,
}

impl Extents {
    fn of(&self, index: usize) -> f64 {
        if HEADERS.contains(&index) {
            self.header
        } else {
            ROW
        }
    }
}

impl ItemExtentDelegate for Extents {
    fn extent(&self, index: usize, _dimensions: &ItemExtentDimensions) -> f64 {
        self.of(index)
    }

    fn depends_on_dimensions(&self) -> bool {
        false
    }

    fn should_relayout(&self, _old: &dyn ItemExtentDelegate) -> bool {
        false
    }
}

/// The label of row `index`.
fn label(index: usize) -> &'static str {
    Box::leak(format!("row{index}").into_boxed_str())
}

/// The headers of every list here.
fn headers() -> Rc<StickyRows> {
    Rc::new(StickyRows::try_new(HEADERS).expect("increasing"))
}

/// Header 0 is blue, the other headers green and the rows red, each a box as long as its
/// extent along `axis` and [`CROSS`] across.
fn row_box(axis: AxisDirection, index: usize, extents: &Extents) -> RenderColoredBox {
    let size = sized(axis, extents.of(index), CROSS);
    let color = match index {
        0 => [0.0, 0.0, 1.0, 1.0],
        _ if HEADERS.contains(&index) => [0.0, 1.0, 0.0, 1.0],
        _ => [1.0, 0.0, 0.0, 1.0],
    };
    RenderColoredBox::new(color, size)
}

/// Row `index` as a child of a lazy list, stamped with its logical index.
fn item(index: usize, node: TreeNode) -> TreeNode {
    node.label(label(index))
        .with_parent_data_seed(ParentDataSeed::SliverMultiBoxAdaptor(
            SliverMultiBoxAdaptorParentData::new(index),
        ))
}

/// The list `list` along `axis`, labelled `list`, over [`COUNT`] rows whose headers are
/// `header` long, sticking [`HEADERS`] when `sticky`, holding a child for each of `seeded`.
fn list(list: List, axis: AxisDirection, header: f64, sticky: bool, seeded: &[usize]) -> TreeNode {
    list_of(list, axis, header, COUNT, sticky.then(headers), seeded)
}

/// The list `list` along `axis`, labelled `list`, over `count` rows whose headers are `header`
/// long, sticking `rows`, holding a child for each of `seeded`.
fn list_of(
    list: List,
    axis: AxisDirection,
    header: f64,
    count: usize,
    rows: Option<Rc<StickyRows>>,
    seeded: &[usize],
) -> TreeNode {
    let node = match list {
        List::Measured => {
            let mut render = RenderSliverList::new(count, ROW);
            let _impact = render.set_sticky_rows(rows.as_ref());
            sliver_node(render)
        }
        List::Authored => {
            let mut render = RenderSliverVariedExtentList::new(Rc::new(Extents { header }), count);
            let _impact = render.set_sticky_rows(rows.as_ref());
            sliver_node(render)
        }
    };
    let extents = Extents { header };
    seeded.iter().fold(node.label("list"), |node, &index| {
        node.child(item(index, box_node(row_box(axis, index, &extents))))
    })
}

/// Scrolls the viewport labelled `viewport` to `pixels` and runs a frame.
fn scroll_to(run: &mut FrameRun, pixels: f64) {
    let viewport = run.id("viewport");
    run.update::<RenderViewport<ScrollPosition>>(viewport, |viewport| {
        let _impact = viewport.set_offset(ScrollPosition::fixed(pixels));
    });
    run.pump();
}

/// `sliver` in a viewport along `axis` scrolled to `pixels`, then a frame.
fn mounted(
    axis: AxisDirection,
    pixels: f64,
    slivers: impl IntoIterator<Item = TreeNode>,
) -> FrameRun {
    let mut run = frame(axis, viewport(axis, 0.0, slivers));
    scroll_to(&mut run, pixels);
    run
}

/// Where the node labelled `label` lies in the root's coordinates.
fn rect_in_root(run: &FrameRun, label: &str) -> Rect {
    let id = run.id(label);
    let size = run.box_geometry(id);
    let mut origin = Point::ZERO;
    let mut at = Some(id);
    while let Some(node) = at {
        let offset = run.offset(node);
        origin = Point::new(origin.x + offset.dx, origin.y + offset.dy);
        at = run.owner().render_tree().parent(node);
    }
    Rect::from_origin_size(origin, size)
}

/// The stuck header the region that the list labelled `list` committed keeps: the index the region
/// is the same region with.
fn kept(run: &FrameRun, list: List) -> Option<usize> {
    let id = run.id("list");
    let owner = run.owner();
    let demand = match list {
        List::Measured => owner
            .render_object::<RenderSliverList>(id)
            .expect("a measured list")
            .demand(),
        List::Authored => owner
            .render_object::<RenderSliverVariedExtentList>(id)
            .expect("an authored list")
            .demand(),
    };
    let band = demand.region().expect("a layout settled a region");
    (0..COUNT).find(|&index| band.keeping(Some(index)) == band)
}

/// The scroll offset of the viewport labelled `viewport`.
fn pixels(run: &FrameRun) -> f64 {
    run.owner()
        .render_object::<RenderViewport<ScrollPosition>>(run.id("viewport"))
        .expect("a viewport")
        .offset()
        .pixels()
}

/// The colors the frame painted, in paint order.
fn painted(run: &FrameRun) -> Vec<Color> {
    run.draw_list().colors()
}

/// Within its section the header of the first visible row is at the leading edge: at the top
/// of the list, scrolled a little, scrolled past its own row, and scrolled so far that the band
/// has left it, where it is laid out by the sticky rule and painted last. The region names it at
/// each, so its element follows it when the data moves. At
/// every offset it is drawn once: the band step does not show the header the sticky step shows.
pub(super) fn harness_sticky_row_stays_at_the_leading_edge_within_its_section() {
    let axis = AxisDirection::TopToBottom;
    for list_kind in LISTS {
        let mut run = mounted(
            axis,
            0.0,
            [list(list_kind, axis, ROW, true, &[0, 1, 2, 3, 50, 51])],
        );
        for pixels in [0.0, 30.0, PAST_THE_BAND] {
            scroll_to(&mut run, pixels);
            assert_eq!(
                rect_in_root(&run, "row0"),
                physical(axis, (0.0, ROW), (0.0, CROSS)),
                "{list_kind:?} at {pixels}: the header is at the leading edge"
            );
            assert_eq!(
                kept(&run, list_kind),
                Some(0),
                "{list_kind:?} at {pixels}: the header the region keeps"
            );
            assert_eq!(
                painted(&run).last(),
                Some(&Color::BLUE),
                "{list_kind:?} at {pixels}: the header is painted last, over the rows"
            );
            assert_eq!(
                painted(&run)
                    .iter()
                    .filter(|&&color| color == Color::BLUE)
                    .count(),
                1,
                "{list_kind:?} at {pixels}: the header is drawn once, by the sticky step alone"
            );
        }
        assert_eq!(
            rect_in_root(&run, "row50"),
            physical(axis, (0.0, ROW), (0.0, CROSS)),
            "{list_kind:?}: the row at the leading edge lies under the header"
        );
    }
}

/// The next header pushes the stuck one off: 10 px before header 100 reaches the leading edge,
/// header 0 ends where header 100 begins; once header 100 is there it sticks, header 0 is
/// neither painted nor kept, and header 100 stays at the leading edge past its own row.
pub(super) fn harness_sticky_row_is_pushed_off_by_the_next_header() {
    let axis = AxisDirection::TopToBottom;
    for list_kind in LISTS {
        let mut run = mounted(
            axis,
            1_990.0,
            [list(list_kind, axis, ROW, true, &[0, 99, 100, 101])],
        );
        assert_eq!(
            rect_in_root(&run, "row0"),
            physical(axis, (-10.0, 10.0), (0.0, CROSS)),
            "{list_kind:?}: header 0 ends where header 100 begins"
        );
        assert_eq!(
            rect_in_root(&run, "row100"),
            physical(axis, (10.0, 30.0), (0.0, CROSS)),
            "{list_kind:?}: header 100 at its own place"
        );
        assert_eq!(kept(&run, list_kind), Some(0), "{list_kind:?}");

        scroll_to(&mut run, 2_010.0);
        assert_eq!(
            rect_in_root(&run, "row100"),
            physical(axis, (0.0, ROW), (0.0, CROSS)),
            "{list_kind:?}: header 100 sticks past its own row"
        );
        assert!(
            !painted(&run).contains(&Color::BLUE),
            "{list_kind:?}: header 0 is no longer painted"
        );
        assert_eq!(
            kept(&run, list_kind),
            Some(100),
            "{list_kind:?}: the region keeps header 100 and header 0 is released"
        );
        assert_eq!(painted(&run).last(), Some(&Color::GREEN), "{list_kind:?}");
    }
}

/// A point over the stuck header and the row under it hits the header and not the row; a point
/// past the header hits the row below it.
pub(super) fn harness_sticky_row_is_hit_before_the_row_it_covers() {
    let axis = AxisDirection::TopToBottom;
    for list_kind in LISTS {
        let run = mounted(
            axis,
            PAST_THE_BAND,
            [list(list_kind, axis, ROW, true, &[0, 50, 51])],
        );
        let over = at(axis, 10.0, 40.0);
        assert!(hits(&run, "row0", over), "{list_kind:?}: the header is hit");
        assert!(
            !hits(&run, "row50", over),
            "{list_kind:?}: the row under the header is not"
        );
        assert!(
            hits(&run, "row51", at(axis, 30.0, 40.0)),
            "{list_kind:?}: the row below the header is hit"
        );
    }
}

/// The list's scroll obstruction is the stuck header's extent, 30 px over rows of 20, at the
/// top and past the band; the viewport sums it. With the leading edge at the list's end or past
/// it, no header sticks and the list obstructs nothing. The authored list reveals a row 30 px
/// before its offset, so it lands below the header, and a header at its own offset. A header
/// first laid out past the band is laid out by the sticky rule at its own extent, and what it
/// adds above the leading row is the list's scroll-offset correction.
pub(super) fn harness_sticky_row_reports_its_extent_as_obstruction() {
    const HEADER: f64 = 30.0;
    let axis = AxisDirection::TopToBottom;
    for list_kind in LISTS {
        let mut run = mounted(
            axis,
            0.0,
            [
                list(list_kind, axis, HEADER, true, &[0, 1, 2, 50, 51, 100]),
                filler(axis, 500.0),
            ],
        );
        for pixels in [0.0, PAST_THE_BAND] {
            scroll_to(&mut run, pixels);
            let geometry = run.sliver_geometry(run.id("list"));
            assert_eq!(
                geometry.max_scroll_obstruction_extent, HEADER,
                "{list_kind:?} at {pixels}"
            );
            assert_eq!(
                geometry.pinned_extent, 0.0,
                "{list_kind:?} at {pixels}: the header leaves with the list"
            );
            let viewport = run
                .owner()
                .render_object::<RenderViewport<ScrollPosition>>(run.id("viewport"))
                .expect("a viewport")
                .max_scroll_obstruction_extent();
            assert_eq!(viewport, HEADER, "{list_kind:?} at {pixels}: the viewport");
        }
        let list_end = run.sliver_geometry(run.id("list")).scroll_extent;
        for (pixels, at) in [
            (list_end, "at the list's end"),
            (list_end + 100.0, "past it"),
        ] {
            scroll_to(&mut run, pixels);
            assert_eq!(
                run.sliver_geometry(run.id("list"))
                    .max_scroll_obstruction_extent,
                0.0,
                "{list_kind:?}: scrolled {at}"
            );
            assert!(
                !painted(&run).contains(&Color::GREEN),
                "{list_kind:?}: scrolled {at}, no header is painted"
            );
        }
        // Mounted past the band, the header is laid out first by the sticky rule: measured
        // or asked there at 30 px against the 20 px it was taken for, and stored. The 10 px it
        // adds above row 50 is the list's scroll-offset correction: the viewport's offset ends
        // 10 px past where the same list without sticky rows leaves it, so row 50 stays at the
        // leading edge under the header in this frame and the next. The authored list asks
        // every row of a count within its eager limit at once, so its count here is above the
        // limit, where an unasked row is estimated.
        let count = match list_kind {
            List::Measured => COUNT,
            List::Authored => 2 * EAGER_EXTENT_LIMIT,
        };
        let fresh_list = |rows: Option<Rc<StickyRows>>| {
            frame(
                axis,
                viewport(
                    axis,
                    PAST_THE_BAND,
                    [list_of(list_kind, axis, HEADER, count, rows, &[0, 50, 51])],
                ),
            )
        };
        let fresh = fresh_list(Some(headers()));
        assert_eq!(
            rect_in_root(&fresh, "row0"),
            physical(axis, (0.0, HEADER), (0.0, CROSS)),
            "{list_kind:?}: a header first laid out past the band"
        );
        assert_eq!(
            rect_in_root(&fresh, "row50"),
            physical(axis, (0.0, ROW), (0.0, CROSS)),
            "{list_kind:?}: row 50 at the leading edge under the header"
        );
        assert_eq!(
            pixels(&fresh),
            pixels(&fresh_list(None)) + (HEADER - ROW),
            "{list_kind:?}: the header's extra 10 px corrects the scroll offset"
        );
        assert_eq!(
            fresh
                .sliver_geometry(fresh.id("list"))
                .max_scroll_obstruction_extent,
            HEADER,
            "{list_kind:?}: mounted past the band"
        );
        if list_kind == List::Authored {
            let list = run
                .owner()
                .render_object::<RenderSliverVariedExtentList>(run.id("list"))
                .expect("an authored list");
            let offset = list.item_offset(50).expect("row 50");
            assert_eq!(list.reveal_offset(50), Some(offset - HEADER));
            assert_eq!(list.reveal_offset(100), list.item_offset(100));
        }
    }
}

/// In each of the four axis directions the stuck header lies at the leading edge past the band,
/// is hit there, and is pushed off toward the leading edge by the next header.
pub(super) fn harness_sticky_row_works_in_all_four_axis_directions() {
    for axis in AXES {
        for list_kind in LISTS {
            let mut run = mounted(
                axis,
                PAST_THE_BAND,
                [list(list_kind, axis, ROW, true, &[0, 50, 99, 100])],
            );
            assert_eq!(
                rect_in_root(&run, "row0"),
                physical(axis, (0.0, ROW), (0.0, CROSS)),
                "{axis:?} {list_kind:?}: at the leading edge"
            );
            assert!(
                hits(&run, "row0", at(axis, 10.0, 40.0)),
                "{axis:?} {list_kind:?}: hit at the leading edge"
            );
            assert!(
                !hits(&run, "row50", at(axis, 10.0, 40.0)),
                "{axis:?} {list_kind:?}: the row under it is not hit"
            );
            scroll_to(&mut run, 1_990.0);
            assert_eq!(
                rect_in_root(&run, "row0"),
                physical(axis, (-10.0, 10.0), (0.0, CROSS)),
                "{axis:?} {list_kind:?}: pushed off by header 100"
            );
        }
    }
}

/// A pinned sliver before the list that paints 30 px it takes no layout room for: the list's
/// leading edge is the end of that overlap, so the header of the row there sticks below the
/// pinned sliver. At 1 000 px row 50 is at the overlap's end and header 0 lies 30 px down; at
/// 2 010 px header 100 is at the overlap's end and sticks, where the list's own scroll offset
/// (1 980 px, row 99) would still stick header 0.
pub(super) fn harness_sticky_row_sticks_below_a_pinned_sliver_before_the_list() {
    const PINNED: f64 = 30.0;
    let axis = AxisDirection::TopToBottom;
    let pinned = || {
        fixed(
            SliverGeometry::new(PINNED, PINNED, 0.0)
                .with_layout_extent(0.0)
                .with_max_scroll_obstruction(PINNED),
        )
    };
    for list_kind in LISTS {
        let mut run = mounted(
            axis,
            PAST_THE_BAND,
            [
                pinned(),
                list(list_kind, axis, ROW, true, &[0, 50, 99, 100, 101]),
            ],
        );
        assert_eq!(
            rect_in_root(&run, "row0"),
            physical(axis, (PINNED, PINNED + ROW), (0.0, CROSS)),
            "{list_kind:?}: header 0 sticks at the end of the overlap"
        );
        scroll_to(&mut run, 2_010.0);
        assert_eq!(
            rect_in_root(&run, "row100"),
            physical(axis, (PINNED, PINNED + ROW), (0.0, CROSS)),
            "{list_kind:?}: header 100, at the end of the overlap, sticks"
        );
        assert!(
            !painted(&run).contains(&Color::BLUE),
            "{list_kind:?}: header 0 is not stuck"
        );
    }
}

/// A list the viewport has not reached at scroll 0, behind a sliver longer than the viewport,
/// sticks no header: within the cache it obstructs nothing and paints no header, and past the
/// cache it names no index to keep outside its band, so an unreached list builds no row.
pub(super) fn harness_sticky_row_sticks_nothing_in_a_list_the_viewport_has_not_reached() {
    let axis = AxisDirection::TopToBottom;
    for list_kind in LISTS {
        for (before, at) in [(MAIN + 100.0, "within the cache"), (10.0 * MAIN, "past it")] {
            let run = mounted(
                axis,
                0.0,
                [
                    filler(axis, before),
                    list(list_kind, axis, ROW, true, &[0, 1, 2]),
                ],
            );
            assert_eq!(
                run.sliver_geometry(run.id("list"))
                    .max_scroll_obstruction_extent,
                0.0,
                "{list_kind:?} {at}: the list obstructs nothing"
            );
            assert!(
                !painted(&run).contains(&Color::BLUE),
                "{list_kind:?} {at}: no header is painted"
            );
            assert_eq!(
                kept(&run, list_kind),
                None,
                "{list_kind:?} {at}: the region keeps no header"
            );
        }
    }
}

/// Headers listed past the item count (headers computed for a longer list, or data that shrank)
/// change nothing: the last header within the count sticks to the list's end and no layout
/// asks the offset index for an index it does not hold.
pub(super) fn harness_sticky_row_ignores_a_header_past_the_item_count() {
    let axis = AxisDirection::TopToBottom;
    let rows = || Rc::new(StickyRows::try_new([0, 100, 5 * COUNT]).expect("increasing"));
    for list_kind in LISTS {
        let mut run = mounted(
            axis,
            2_010.0,
            [list_of(
                list_kind,
                axis,
                ROW,
                COUNT,
                Some(rows()),
                &[0, 100, 101, 998, 999],
            )],
        );
        assert_eq!(
            rect_in_root(&run, "row100"),
            physical(axis, (0.0, ROW), (0.0, CROSS)),
            "{list_kind:?}: header 100 sticks"
        );
        let list_end = run.sliver_geometry(run.id("list")).scroll_extent;
        scroll_to(&mut run, list_end - MAIN);
        assert_eq!(
            rect_in_root(&run, "row100"),
            physical(axis, (0.0, ROW), (0.0, CROSS)),
            "{list_kind:?}: header 100 sticks to the list's end"
        );
        assert_eq!(kept(&run, list_kind), Some(100), "{list_kind:?}");
    }
}

/// Without sticky rows, or with sticky rows set and taken away again, a list paints and hits as
/// it did: past the band row 0 is neither painted nor kept, the row at the leading edge takes
/// the hit and nothing obstructs. A header at its own place at the top of the list lies where
/// the row would lie without the mode.
pub(super) fn harness_the_list_without_sticky_rows_paints_and_hits_as_before() {
    let axis = AxisDirection::TopToBottom;
    for list_kind in LISTS {
        let seeded = [0, 1, 2, 50, 51];
        let mut plain = mounted(
            axis,
            PAST_THE_BAND,
            [list(list_kind, axis, ROW, false, &seeded)],
        );
        let mut removed = mounted(
            axis,
            PAST_THE_BAND,
            [list(list_kind, axis, ROW, true, &seeded)],
        );
        let id = removed.id("list");
        match list_kind {
            List::Measured => removed.update::<RenderSliverList>(id, |list| {
                let _impact = list.set_sticky_rows(None);
            }),
            List::Authored => removed.update::<RenderSliverVariedExtentList>(id, |list| {
                let _impact = list.set_sticky_rows(None);
            }),
        }
        removed.pump();
        for (name, run) in [("plain", &plain), ("taken away", &removed)] {
            assert!(
                !painted(run).contains(&Color::BLUE),
                "{list_kind:?} {name}: row 0 is not painted past the band"
            );
            assert_eq!(kept(run, list_kind), None, "{list_kind:?} {name}");
            assert!(
                hits(run, "row50", at(axis, 10.0, 40.0)),
                "{list_kind:?} {name}: the row at the leading edge is hit"
            );
            assert_eq!(
                run.sliver_geometry(run.id("list"))
                    .max_scroll_obstruction_extent,
                0.0,
                "{list_kind:?} {name}"
            );
        }

        scroll_to(&mut plain, 0.0);
        let sticky = mounted(axis, 0.0, [list(list_kind, axis, ROW, true, &seeded)]);
        for row in ["row0", "row1", "row2"] {
            assert_eq!(
                rect_in_root(&sticky, row),
                rect_in_root(&plain, row),
                "{list_kind:?}: {row} at the top of the list"
            );
        }
    }
}

/// A box [`ROW`] long that counts its layouts.
#[derive(Debug)]
struct CountingBox {
    layouts: Rc<Cell<usize>>,
}

impl Inspect for CountingBox {
    fn kind(&self) -> &'static str {
        "CountingBox"
    }

    fn inspect(&self, _out: &mut Fields<'_>) {}
}

impl RenderBox for CountingBox {
    type Arity = Leaf;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Leaf, BoxParentData>,
    ) -> RenderResult<Size> {
        self.layouts.set(self.layouts.get() + 1);
        Ok(ctx.constraints().constrain(Size::new(CROSS, ROW)))
    }
}

/// A header the band has left that is also pinned (it holds focus) is laid out by the sticky
/// rule: once in a pass, at the sticky rule's offset, and shown, so painted and hit, not only
/// announced. Without the sticky step's layout it is not laid out at all. That the pinned step
/// leaves it out is an economy no reader sees (`band_parts.rs`, the module documentation): the
/// pipeline answers a second layout under the same constraints from its cache.
pub(super) fn harness_a_stuck_header_that_is_also_pinned_is_shown_at_the_sticky_offset() {
    let axis = AxisDirection::TopToBottom;
    for list_kind in LISTS {
        let layouts = Rc::new(Cell::new(0));
        let pinned = [0];
        let rows = Some(headers());
        let node = match list_kind {
            List::Measured => {
                let mut render = RenderSliverList::new(COUNT, ROW);
                let _impact = render.set_sticky_rows(rows.as_ref());
                let _impact = render.set_pinned(&pinned);
                sliver_node(render)
            }
            List::Authored => {
                let mut render =
                    RenderSliverVariedExtentList::new(Rc::new(Extents { header: ROW }), COUNT);
                let _impact = render.set_sticky_rows(rows.as_ref());
                let _impact = render.set_pinned(&pinned);
                sliver_node(render)
            }
        };
        let extents = Extents { header: ROW };
        let node = node.label("list").child(item(
            0,
            box_node(CountingBox {
                layouts: Rc::clone(&layouts),
            }),
        ));
        let node = node.child(item(50, box_node(row_box(axis, 50, &extents))));
        let mut run = mounted(axis, PAST_THE_BAND, [node]);
        let header = run.id("row0");
        layouts.set(0);
        run.update::<CountingBox>(header, |_| {});
        run.pump();
        assert_eq!(
            layouts.get(),
            1,
            "{list_kind:?}: the stuck and pinned header is laid out once"
        );
        assert_eq!(
            rect_in_root(&run, "row0"),
            physical(axis, (0.0, ROW), (0.0, CROSS)),
            "{list_kind:?}: at the sticky rule's offset, not its own"
        );
        assert!(
            hits(&run, "row0", at(axis, 10.0, 40.0)),
            "{list_kind:?}: shown, so hit"
        );
        assert_eq!(kept(&run, list_kind), Some(0), "{list_kind:?}");
    }
}

/// [`Extents`] after a change: header 0 took from row 40 the 10 px it grew by.
#[derive(Debug)]
struct Traded;

impl ItemExtentDelegate for Traded {
    fn extent(&self, index: usize, _dimensions: &ItemExtentDimensions) -> f64 {
        match index {
            0 => ROW + 10.0,
            40 => ROW - 10.0,
            _ => ROW,
        }
    }

    fn depends_on_dimensions(&self) -> bool {
        false
    }

    fn should_relayout(&self, _old: &dyn ItemExtentDelegate) -> bool {
        true
    }
}

/// In one frame a row of the band above the leading edge shrinks by what the stuck header, which
/// the band has left, grows. The two moves of the row at the leading edge cancel, and the frame
/// shows it where it was, not where the first of them put it.
pub(super) fn harness_a_stuck_header_that_grows_as_a_row_shrinks_leaves_the_rows_in_place() {
    let axis = AxisDirection::TopToBottom;
    for list_kind in LISTS {
        let every: Vec<usize> = (0..70).collect();
        // Past the limit an authored list asks a row as the walk or the sticky step reaches it.
        let count = EAGER_EXTENT_LIMIT + 1;
        let node = list_of(list_kind, axis, ROW, count, Some(headers()), &every);
        let mut run = mounted(axis, 0.0, [node]);
        // Every row above is measured on the way, so none stands at an estimate that could move.
        for pixels in [300.0, 600.0, PAST_THE_BAND] {
            scroll_to(&mut run, pixels);
        }
        for (label, extent) in [("row0", ROW + 10.0), ("row40", ROW - 10.0)] {
            let row = run.id(label);
            run.update::<RenderColoredBox>(row, |row| {
                let _impact = row.set_preferred_size(sized(axis, extent, CROSS));
            });
        }
        if list_kind == List::Authored {
            let list = run.id("list");
            run.update::<RenderSliverVariedExtentList>(list, |list| {
                let _impact = list.set_delegate(Rc::new(Traded));
            });
        }
        run.pump();
        assert_eq!(pixels(&run), PAST_THE_BAND, "{list_kind:?}");
        assert_eq!(
            rect_in_root(&run, "row0"),
            physical(axis, (0.0, ROW + 10.0), (0.0, CROSS)),
            "{list_kind:?}: the header at the leading edge"
        );
        assert_eq!(
            rect_in_root(&run, "row51"),
            physical(axis, (ROW, 2.0 * ROW), (0.0, CROSS)),
            "{list_kind:?}: the row after the one at the leading edge"
        );
    }
}

/// The header of the section at the leading edge is painted as it comes there and not again while
/// the rows scroll under it (ADR-0622 §5).
///
/// Red-check: show it in the space of the rows.
/// ```diff
/// src/sliver/band_parts.rs
/// -            pass.show_in_own_space(slot);
/// +            pass.show(slot, None);
/// ```
pub(super) fn harness_sticky_row_is_painted_once_while_the_rows_scroll() {
    for list_kind in LISTS {
        for axis in AXES {
            let paints = Rc::new(Cell::new(0));
            let content = |paints: &Rc<Cell<usize>>| {
                let header = item(0, box_node(CountsPaints::long(axis, ROW, paints)));
                let list = list(list_kind, axis, ROW, true, &[]).child(header);
                let rows = (1..12).map(|index| {
                    item(
                        index,
                        box_node(row_box(axis, index, &Extents { header: ROW })),
                    )
                });
                rows.fold(list, TreeNode::child)
            };
            let mut run = mounted(axis, 30.0, [content(&paints)]);
            assert!(paints.replace(0) > 0, "premise: it was painted");
            for pixels in [33.0, 41.5, 60.0] {
                scroll_to(&mut run, pixels);
                let case = format!("{list_kind:?}, {axis:?}, at {pixels}");
                assert_eq!(paints.get(), 0, "{case}");
                let drawn = (run.draw_list().rects().into_iter())
                    .find_map(|(rect, color)| (color == Color::BLUE).then_some(rect));
                let edge = physical(axis, (0.0, ROW), (0.0, CROSS));
                assert_eq!(drawn, Some(edge), "{case}");
            }
            // At its own place it is one of the rows again, and leaves it as the first time.
            for pixels in [0.0, 7.0, 0.0, 41.5] {
                scroll_to(&mut run, pixels);
                let fresh = mounted(axis, pixels, [content(&Rc::default())]);
                assert_eq!(
                    run.draw_list().rects(),
                    fresh.draw_list().rects(),
                    "{list_kind:?}, {axis:?}, back at {pixels}"
                );
            }
        }
    }
}
