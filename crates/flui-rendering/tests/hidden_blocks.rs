//! A repaint of a long parent steps over its hidden children by blocks of sixteen (ADR-0490 §5), and
//! shows what a look at each of them would have.
//!
//! The fixture is `paint_reach`'s window, 100 x 50, over a [`Column`] of 20 px strips.

use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use flui_foundation::geometry::{DevicePixelRatio, Offset, Rect, Size};
use flui_foundation::{RenderId, Variable};
use flui_painting::styling::Color;
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::context::{BoxHitTestContext, BoxLayoutContext, PaintContext};
use flui_rendering::parent_data::BoxParentData;
use flui_rendering::pipeline::PipelineOwner;
use flui_rendering::testing::{
    DrawList, SceneHost, TreeNode, box_node, tree, update_render_object,
};
use flui_rendering::traits::RenderBox;
use flui_rendering::{RenderError, RenderUpdateImpact};

use crate::measured_children::{draw_label, drawn};
use crate::paint_reach::{STRIP_HEIGHT, Strip, Window};

/// A paint of a [`Column`].
type Draw = Rc<dyn Fn(&mut PaintContext<'_, Variable>)>;

/// Lays its rows out `pitch` px apart, wherever their own boxes end, and paints with `draw`.
pub(crate) struct Column {
    pub(crate) pitch: f64,
    pub(crate) draw: Draw,
    /// Whether its layout ends with an error, its rows placed or not.
    fails: bool,
}

impl Column {
    pub(crate) fn new(
        pitch: f64,
        draw: impl Fn(&mut PaintContext<'_, Variable>) + 'static,
    ) -> Self {
        Self {
            pitch,
            draw: Rc::new(draw),
            fails: false,
        }
    }
}

impl std::fmt::Debug for Column {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Column")
            .field("pitch", &self.pitch)
            .finish_non_exhaustive()
    }
}

impl flui_foundation::inspect::Inspect for Column {
    fn kind(&self) -> &'static str {
        "Column"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderBox for Column {
    type Arity = Variable;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Variable, BoxParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        if self.fails {
            return Err(RenderError::contract_violation("Column", "asked to fail"));
        }
        let mut top = 0.0;
        for i in 0..ctx.child_count() {
            let _ = ctx.layout_child(i, BoxConstraints::loose(Size::new(100.0, 50.0)))?;
            ctx.position_child(i, Offset::new(0.0, top));
            top += self.pitch;
        }
        Ok(ctx.constrain(Size::new(100.0, top)))
    }

    fn paint(&self, ctx: &mut PaintContext<'_, Variable>) {
        (self.draw)(ctx);
    }

    fn hit_test(&self, _: &mut BoxHitTestContext<'_, Variable, BoxParentData>) -> bool {
        false
    }
}

/// A window over a column of `rows` strips.
struct Page {
    owner: PipelineOwner,
    scene: SceneHost,
    window: RenderId,
    column: RenderId,
    rows: Vec<RenderId>,
}

impl Page {
    fn new(rows: usize, draw: impl Fn(&mut PaintContext<'_, Variable>) + 'static) -> Self {
        let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
        let strip = || Strip {
            paints: Arc::default(),
            rise: 0.0,
            unplaced: false,
            sunk: 0.0,
            anchored: false,
            flood: false,
            ruled: false,
            clipped: false,
            fails: false,
            by_ratio: false,
            stated: None,
            color: Color::rgb(255, 0, 0),
        };
        let column = (0..rows).fold(
            box_node(Column::new(STRIP_HEIGHT, draw)).label("column"),
            |column: TreeNode, _| column.child(box_node(strip())),
        );
        // A window of one child paints it wherever it is; one of two measures what it hides.
        let root = box_node(Window::new())
            .label("window")
            .child(column)
            .child(drawn(|_| {}));
        let (root, labels) = tree::mount(&mut owner, root);
        owner.set_root_id(Some(root));
        owner.set_root_constraints(Some(BoxConstraints::tight(Size::new(100.0, 50.0))));
        let column = labels.get("column").expect("the column is labelled");
        let rows = owner
            .render_tree()
            .get(column)
            .expect("the column is mounted")
            .children()
            .to_vec();
        Self {
            owner,
            scene: SceneHost::new(),
            window: root,
            column,
            rows,
        }
    }

    /// Runs a frame, and answers the tops of the rects it shows and how many children its paint
    /// looked at.
    fn frame(&mut self) -> (Vec<f64>, u64) {
        let before = self.owner.probes();
        let _ = self
            .scene
            .run_frame(&mut self.owner)
            .expect("the frame succeeds");
        let looked = self.owner.probes().since(before).children_looked_at;
        let drawn = DrawList::of_scene(Some(self.scene.version()), |_| true).rects();
        let ratio = self.owner.device_pixel_ratio().get();
        let window = Rect::from_ltrb(0.0, 0.0, 100.0 * ratio, 50.0 * ratio);
        let tops = drawn
            .into_iter()
            .map(|(rect, _)| rect)
            .filter(|rect| rect.overlaps(&window))
            .map(|rect| rect.min.y / ratio)
            .collect();
        (tops, looked)
    }

    fn scroll(&mut self, scroll: f64) {
        update_render_object::<Window>(&mut self.owner, self.window, |window| {
            window.scroll = scroll;
            RenderUpdateImpact::PAINT
        });
    }

    /// Has `row` draw `sunk` px below its box.
    fn sink(&mut self, row: usize, sunk: f64) {
        update_render_object::<Strip>(&mut self.owner, self.rows[row], |strip| {
            strip.sunk = sunk;
            RenderUpdateImpact::PAINT
        });
    }
}

/// A repaint of a column of 3 000 rows looks at the rows of the blocks the window shows, wherever it
/// is scrolled to, and a changed row out of view has its own block looked at with them.
///
/// Fails against a walk that asks each child: 3 002 of them.
#[test]
pub(crate) fn a_repaint_of_a_long_column_looks_at_the_rows_of_the_blocks_in_view() {
    let mut page = Page::new(3000, paint_rows);
    assert_eq!(page.frame(), (vec![0.0, 20.0, 40.0], 3002), "each is new");
    page.owner.mark_needs_paint(page.column);
    // The column is painted alone: neither child of the window is looked at.
    assert_eq!(page.frame(), (vec![0.0, 20.0, 40.0], 16));
    page.sink(2000, 5.0);
    assert_eq!(page.frame(), (vec![0.0, 20.0, 40.0], 16 + 16));
    // The two children of the window are among them.
    page.scroll(20_010.0);
    assert_eq!(page.frame(), (vec![-10.0, 10.0, 30.0], 2 + 16));
    // Rows 1 007 and 1 008 are of two blocks.
    page.scroll(20_150.0);
    assert_eq!(page.frame(), (vec![-10.0, 10.0, 30.0], 2 + 16 + 16));
}

/// A row that starts to reach the window in the frame its column leaves it shows, though a measure of
/// the column took the flags of both and ended before it came to the row.
///
/// Fails against a measure that drops the blocks once the column has recorded, with blocks that ask their
/// children only for a mark the paint itself finds: the row is
/// stepped over by its old reach, and holds a flag no later mark gets past.
#[test]
pub(crate) fn a_row_that_changes_as_a_measure_of_its_column_panics_shows() {
    let reads = Rc::new(Cell::new(false));
    let reading = Rc::clone(&reads);
    let mut page = Page::new(40, move |ctx| {
        if reading.get() {
            draw_label(ctx);
            // A measure keeps no text.
            let holds_text = ctx.canvas().display_list().iter().next().is_some();
            assert!(holds_text, "a text is drawn");
        }
        ctx.paint_children();
    });
    let _ = page.frame();
    reads.set(true);
    page.owner.mark_needs_paint(page.column);
    page.scroll(2_000.0);
    page.sink(20, 1_610.0);
    assert_eq!(page.frame().0, [10.0]);
    assert!(page.owner.take_paint_panics().panics.is_empty());
    page.sink(20, 1_615.0);
    assert_eq!(page.frame().0, [15.0]);
}

/// A row whose reach a measure of its column learned anew, while the column was out of view, shows once
/// the column is back.
///
/// Fails against blocks that outlive a measure: each row holds a reach, and the block the union of the
/// ones before.
#[test]
pub(crate) fn a_row_measured_with_its_column_out_of_view_shows_when_it_is_back() {
    let mut page = Page::new(40, paint_rows);
    let _ = page.frame();
    page.scroll(2_000.0);
    page.sink(20, -390.0);
    assert_eq!(page.frame().0, [0.0; 0]);
    page.scroll(0.0);
    assert_eq!(page.frame().0, [0.0, 20.0, 40.0, 10.0]);
}

/// A row that changed while its column did not paint it is looked at once the column does again, though
/// nothing marks the column then.
///
/// Fails against a paint that vouches for the blocks it did not come to: the row is stepped over by
/// the reach it had before.
#[test]
pub(crate) fn a_row_that_changed_while_it_was_not_painted_is_looked_at_when_it_is() {
    let band: Rc<Cell<(usize, usize)>> = Rc::new(Cell::new((0, 40)));
    let painted = Rc::clone(&band);
    let mut page = Page::new(40, move |ctx| {
        // Where the anchor is decides what the column paints: a move of it paints the column, unmarked.
        let _ = ctx.paint_anchor();
        let (first, end) = painted.get();
        let rows: Range<usize> = first..end;
        for row in rows {
            ctx.paint_child(row);
        }
    });
    assert_eq!(page.frame().0, [0.0, 20.0, 40.0]);
    band.set((0, 16));
    page.sink(35, -690.0);
    assert_eq!(page.frame().0, [0.0, 20.0, 40.0]);
    band.set((0, 40));
    page.scroll(5.0);
    assert_eq!(page.frame().0, [-5.0, 15.0, 35.0, 5.0]);
}

/// A column whose repaint stepped over its hidden rows still reaches as far as they do: scrolled until
/// only they are in view, it is painted.
///
/// Fails against a step that leaves the blocks out of what the column's paint learned.
#[test]
pub(crate) fn a_column_that_stepped_over_its_rows_still_reaches_them() {
    let mut page = Page::new(40, paint_rows);
    let _ = page.frame();
    page.owner.mark_needs_paint(page.column);
    assert_eq!(page.frame().0, [0.0, 20.0, 40.0]);
    page.scroll(400.0);
    assert_eq!(page.frame().0, [0.0, 20.0, 40.0]);
}

/// A hidden row whose ink depends on the pixel ratio shows at the ratio that brings it into view.
///
/// Fails against blocks that outlive the reaches a new ratio forgets.
#[test]
pub(crate) fn a_row_a_new_pixel_ratio_brings_into_view_shows() {
    let mut page = Page::new(40, paint_rows);
    update_render_object::<Strip>(&mut page.owner, page.rows[20], |strip| {
        strip.by_ratio = true;
        strip.sunk = -330.0;
        RenderUpdateImpact::PAINT
    });
    assert_eq!(page.frame().0, [0.0, 20.0, 40.0]);
    let ratio = DevicePixelRatio::try_new(2.0).expect("2 is a pixel ratio");
    page.owner.set_device_pixel_ratio(ratio);
    // The row draws from 30 above the 70 it is at.
    assert_eq!(page.frame().0, [0.0, 20.0, 40.0, 40.0]);
}

/// Rows that change places in a frame whose layout of their column fails are painted by where they
/// stand, and not by the reach of the rows that stood in their slots.
///
/// Fails against blocks that outlive a change of the parent's child list: no layout is committed to
/// tell them apart, and the row that was in view is stepped over in the block of the one it changed
/// places with.
#[test]
pub(crate) fn a_row_that_changed_places_before_a_failed_layout_shows() {
    let mut page = Page::new(40, paint_rows);
    assert_eq!(page.frame().0, [0.0, 20.0, 40.0]);
    update_render_object::<Column>(&mut page.owner, page.column, |column| {
        column.fails = true;
        RenderUpdateImpact::LAYOUT
    });
    let mut rows = page.rows.clone();
    rows.swap(0, 20);
    assert!(page.owner.set_render_children(page.column, &rows));
    assert_eq!(page.frame().0, [20.0, 40.0, 0.0]);
}

/// Over a list wide enough for coarse 256-child blocks, a second sibling marked in the same frame
/// after an earlier sibling already flagged the column still unsettles its own fine block across
/// frames that skip the tail, while leaving sibling blocks stepped over.
#[test]
pub(crate) fn a_second_sibling_marked_under_a_coarse_block_wakes_its_fine_block() {
    let band: Rc<Cell<(usize, usize)>> = Rc::new(Cell::new((0, 600)));
    let painted = Rc::clone(&band);
    let mut page = Page::new(600, move |ctx| {
        let _ = ctx.paint_anchor();
        let (first, end) = painted.get();
        for row in first..end {
            ctx.paint_child(row);
        }
    });
    assert_eq!(page.frame(), (vec![0.0, 20.0, 40.0], 602));

    // Row 1 marks the column first; row 400 (inside coarse block 256..512) marks while the column
    // already carries `NEEDS_PAINT`, and this frame stops at row 16 before reaching 256..512.
    // The column is painted alone: neither child of the window is looked at.
    band.set((0, 16));
    page.sink(1, 5.0);
    page.sink(400, -7_990.0);
    assert_eq!(page.frame(), (vec![0.0, 25.0, 40.0], 16));

    // Restoring the full range and moving the anchor repaints the column unmarked: it steps over
    // every clean fine and coarse block and still walks 400..416 so row 400's ink appears.
    band.set((0, 600));
    page.scroll(5.0);
    assert_eq!(page.frame(), (vec![-5.0, 20.0, 35.0, 5.0], 2 + 16 + 16));
}

/// Paints every row, first to last.
fn paint_rows(ctx: &mut PaintContext<'_, Variable>) {
    ctx.paint_children();
}
