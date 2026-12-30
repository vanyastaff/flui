//! Tables that share a [`ColumnContent`] (ADR-0538 §3): each is one row of the same table, so a
//! column stands in one place in all of them, whichever measured the widest cell.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use flui_foundation::geometry::{Offset, Size};
use flui_foundation::inspect::{Fields, Inspect};
use flui_foundation::{Leaf, RenderId};
use flui_objects::{ColumnContent, RenderStack, RenderTable, TrackSize};
use flui_rendering::RenderResult;
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::context::{BoxDryLayoutContext, BoxIntrinsicsContext, BoxLayoutContext};
use flui_rendering::error::RenderError;
use flui_rendering::layout::Mounted;
use flui_rendering::parent_data::BoxParentData;
use flui_rendering::testing::{
    BoxQueryRun, FrameRun, Probe, RenderTester, TreeNode, box_node, edit_render_object,
    update_render_object,
};
use flui_rendering::traits::RenderBox;

/// How a cell fails to answer for its width.
#[derive(Debug, Clone, Copy)]
enum Failure {
    /// The walk of the layout answers zero for the cell.
    Contained,
    /// The error leaves the layout of the table.
    EndsTheLayout,
}

/// What a test asks of a cell and reads from it.
#[derive(Debug, Default)]
struct Knobs {
    width: Cell<f64>,
    /// The minimum intrinsic width, where it is not `width`.
    least: Cell<Option<f64>>,
    fails: Cell<Option<Failure>>,
    asked: Cell<usize>,
}

impl Knobs {
    fn wide(width: f64) -> Rc<Self> {
        Rc::new(Self {
            width: Cell::new(width),
            ..Self::default()
        })
    }
}

/// A cell 10 tall whose intrinsic widths are its knobs'.
#[derive(Debug)]
struct Measured(Rc<Knobs>);

impl Measured {
    fn answer(&self, width: f64) -> RenderResult<f64> {
        self.0.asked.set(self.0.asked.get() + 1);
        match self.0.fails.get() {
            None => Ok(width),
            Some(Failure::Contained) => {
                Err(RenderError::contract_violation("Measured", "told to fail"))
            }
            Some(Failure::EndsTheLayout) => Err(RenderError::TextContextBusy),
        }
    }
}

impl Inspect for Measured {
    fn kind(&self) -> &'static str {
        "Measured"
    }

    fn inspect(&self, _: &mut Fields<'_>) {}
}

impl RenderBox for Measured {
    type Arity = Leaf;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Leaf, BoxParentData>,
    ) -> RenderResult<Size> {
        Ok(ctx.constraints().constrain(Size::new(0.0, 10.0)))
    }

    fn compute_dry_layout(
        &self,
        constraints: BoxConstraints,
        _: &mut BoxDryLayoutContext<'_>,
    ) -> RenderResult<Size> {
        Ok(constraints.constrain(Size::new(0.0, 10.0)))
    }

    fn compute_min_intrinsic_width(
        &self,
        _: f64,
        _: &mut BoxIntrinsicsContext<'_>,
    ) -> RenderResult<f64> {
        self.answer(self.0.least.get().unwrap_or(self.0.width.get()))
    }

    fn compute_max_intrinsic_width(
        &self,
        _: f64,
        _: &mut BoxIntrinsicsContext<'_>,
    ) -> RenderResult<f64> {
        self.answer(self.0.width.get())
    }
}

/// A table of one row of two cells, whose columns are as wide as their content.
fn row(content: Option<&ColumnContent>, first: &Rc<Knobs>, second: &Rc<Knobs>) -> TreeNode {
    let table = RenderTable::new(vec![TrackSize::Intrinsic { flex: None }; 2])
        .with_shared_content(content.cloned());
    box_node(Mounted::new(table))
        .child(box_node(Measured(first.clone())))
        .child(box_node(Measured(second.clone())))
}

/// `tables` in a stack of 400 by 100, labelled "a", "b" and "c".
fn shown<const TABLES: usize>(tables: [TreeNode; TABLES]) -> FrameRun {
    let mut stack = box_node(Mounted::new(RenderStack::new()));
    for (table, label) in tables.into_iter().zip(["a", "b", "c"]) {
        stack = stack.child(table.label(label));
    }
    let mut run = RenderTester::mount(stack)
        .with_size(Size::new(400.0, 100.0))
        .run_frame();
    run.pump();
    run
}

/// Where the second column of the table `at` starts, and how wide the table is.
fn columns(run: &FrameRun, at: &str) -> (f64, f64) {
    let table = run.id(at);
    let second = run.owner().render_tree().children(table)[1];
    let Offset { dx, .. } = run.offset(second);
    (dx, run.box_geometry(table).width)
}

/// Marks the cells of the table `at`, whose knobs a test turned, for layout.
fn mark_cells(run: &mut FrameRun, at: &str) {
    let table = run.id(at);
    for cell in run.owner().render_tree().children(table).to_vec() {
        run.owner_mut().mark_needs_layout(cell);
    }
}

/// Lays the table `at` out again with its cells, and then the tables it marked. This run has no
/// build that could lay them out in the frame of the mark, so they wait for the next one.
fn lay_out_again(run: &mut FrameRun, at: &str) {
    mark_cells(run, at);
    run.pump();
    run.pump();
}

#[test]
fn tables_of_one_record_line_up_whichever_of_them_grew_it() {
    let content = ColumnContent::new();
    let cells = [30.0, 20.0, 10.0, 50.0].map(Knobs::wide);
    let mut run = shown([
        row(Some(&content), &cells[0], &cells[1]),
        row(Some(&content), &cells[2], &cells[3]),
    ]);
    assert_eq!(columns(&run, "a"), (30.0, 80.0));
    assert_eq!(columns(&run, "b"), (30.0, 80.0));

    // The first table grows a column, and the second, which nothing else marks, follows.
    cells[0].width.set(70.0);
    lay_out_again(&mut run, "a");
    assert_eq!(columns(&run, "a"), (70.0, 120.0));
    assert_eq!(columns(&run, "b"), (70.0, 120.0));

    // The table that grew is not marked by its own cells.
    cells[2].width.set(75.0);
    mark_cells(&mut run, "b");
    run.pump();
    assert_eq!(run.owner_mut().drain_pending_dirty(), 1, "the other alone");
    run.pump();
    assert_eq!(columns(&run, "a"), (75.0, 125.0));

    // A narrower cell narrows no column.
    cells[0].width.set(5.0);
    lay_out_again(&mut run, "a");
    assert_eq!(columns(&run, "a"), (75.0, 125.0));
    assert!(run.is_clean(), "nothing grew, so nothing is marked");
}

#[test]
fn a_width_no_column_can_have_widens_none() {
    let content = ColumnContent::new();
    let cells = [30.0, 20.0, 10.0, 10.0].map(Knobs::wide);
    let mut run = shown([
        row(Some(&content), &cells[0], &cells[1]),
        row(Some(&content), &cells[2], &cells[3]),
    ]);
    for (first, second, least, starts) in [
        (90.0, f64::INFINITY, 10.0, 90.0),
        (f64::MAX, f64::MAX, 10.0, 90.0),
        (95.0, 20.0, f64::MAX, 95.0),
        (100.0, 20.0, 10.0, 100.0),
    ] {
        cells[0].width.set(first);
        cells[1].width.set(second);
        cells[0].least.set(Some(least));
        cells[1].least.set(Some(least));
        lay_out_again(&mut run, "a");
        for at in ["a", "b"] {
            assert_eq!(
                columns(&run, at),
                (starts, starts + 20.0),
                "{at} after {first} beside {second}, at least {least}"
            );
        }
    }
}

/// The answer of one cell takes no width from the other rows of its table.
#[test]
fn a_width_no_column_can_have_leaves_the_other_rows_theirs() {
    let content = ColumnContent::new();
    let cells = [30.0, 20.0, f64::INFINITY, 40.0].map(Knobs::wide);
    let mut table = row(Some(&content), &cells[0], &cells[1]);
    for cell in &cells[2..] {
        table = table.child(box_node(Measured(cell.clone())));
    }
    let run = shown([table]);
    assert_eq!(columns(&run, "a"), (30.0, 70.0));
}

/// A failure the layout walk contains counts the cell as zero; one that ends the layout of the
/// table, which waits for its text, tells nobody of any cell.
#[test]
fn a_cell_that_fails_to_measure_widens_no_column() {
    for (failure, starts) in [(Failure::Contained, 90.0), (Failure::EndsTheLayout, 30.0)] {
        let content = ColumnContent::new();
        let cells = [30.0, 20.0, 10.0, 10.0].map(Knobs::wide);
        let mut run = shown([
            row(Some(&content), &cells[0], &cells[1]),
            row(Some(&content), &cells[2], &cells[3]),
        ]);
        cells[0].width.set(90.0);
        cells[1].width.set(80.0);
        cells[1].fails.set(Some(failure));
        mark_cells(&mut run, "a");
        assert_eq!(
            run.try_pump().is_err(),
            matches!(failure, Failure::EndsTheLayout),
            "{failure:?}"
        );
        cells[0].width.set(30.0);
        cells[1].width.set(20.0);
        cells[1].fails.set(None);
        lay_out_again(&mut run, "a");
        assert_eq!(columns(&run, "b"), (starts, starts + 20.0), "{failure:?}");
    }
}

/// The host's wake runs in the layout of the table that grew a column: its panic fails no table.
#[test]
fn a_wake_that_panics_fails_no_table() {
    let content = ColumnContent::new();
    let cells = [30.0, 20.0, 10.0, 10.0].map(Knobs::wide);
    let mut run = shown([
        row(Some(&content), &cells[0], &cells[1]),
        row(Some(&content), &cells[2], &cells[3]),
        row(Some(&content), &cells[2], &cells[3]),
    ]);
    cells[0].width.set(70.0);
    mark_cells(&mut run, "a");
    let armed = Arc::new(AtomicBool::new(true));
    let wakes = armed.clone();
    run.owner_mut().set_on_need_visual_update(move || {
        assert!(
            !wakes.swap(false, Ordering::Relaxed),
            "the host's wake panics"
        );
    });
    run.pump();
    assert!(!armed.load(Ordering::Relaxed), "the mark woke the host");
    assert_eq!(columns(&run, "a"), (70.0, 90.0));
    run.pump();
    for at in ["b", "c"] {
        assert_eq!(columns(&run, at), (70.0, 90.0), "the mark of {at} was kept");
    }
}

/// A table moved with its element, as a `GlobalKey` moves it, is told of a column again.
#[test]
fn a_table_moved_in_the_tree_joins_its_record_again() {
    let content = ColumnContent::new();
    let cells = [30.0, 20.0, 10.0, 10.0].map(Knobs::wide);
    let mut run = shown([
        row(Some(&content), &cells[0], &cells[1]),
        row(Some(&content), &cells[2], &cells[3]),
    ]);
    let (root, b) = (run.root(), run.id("b"));
    let token = run
        .owner_mut()
        .detach_render_subtrees(&[b])
        .expect("the table detaches");
    assert_eq!(told(&content), "1");
    flui_rendering::testing::append_child(run.owner_mut(), root, b);
    run.owner_mut()
        .attach_render_subtrees(token)
        .expect("the table attaches");
    run.pump();
    cells[0].width.set(70.0);
    lay_out_again(&mut run, "a");
    assert_eq!(columns(&run, "b"), (70.0, 90.0));
}

#[test]
fn a_closed_record_asks_no_cell_for_an_intrinsic_width() {
    let content = ColumnContent::new();
    let cells = [30.0, 20.0, 10.0, 10.0].map(Knobs::wide);
    let mut run = shown([
        row(Some(&content), &cells[0], &cells[1]),
        row(Some(&content), &cells[2], &cells[3]),
    ]);
    content.close();
    let asked = || cells.each_ref().map(|cell| cell.asked.get());
    let before = asked();
    cells[0].width.set(90.0);
    lay_out_again(&mut run, "a");
    assert_eq!(columns(&run, "a"), (30.0, 50.0), "the columns stay");
    assert_eq!(asked(), before);

    // A table that comes to the record now lays out by it, and not by its cells.
    let b = run.id("b");
    share(&mut run, b, None);
    assert_eq!(columns(&run, "b"), (10.0, 20.0));
    share(&mut run, b, Some(&content));
    assert_eq!(columns(&run, "b"), (30.0, 50.0));
}

#[test]
fn a_dry_layout_writes_no_record() {
    let content = ColumnContent::new();
    let cells = [30.0, 20.0, 10.0, 10.0].map(Knobs::wide);
    let mut run = shown([
        row(Some(&content), &cells[0], &cells[1]),
        row(Some(&content), &cells[2], &cells[3]),
    ]);
    let a = run.id("a");
    cells[0].width.set(60.0);
    mark_cells(&mut run, "a");
    let room = BoxConstraints::loose(Size::new(400.0, 100.0));
    assert_eq!(run.dry_layout(a, room).width, 80.0, "its own cells count");
    assert_eq!(run.max_intrinsic_width(a, 100.0), 80.0);
    cells[0].width.set(5.0);
    lay_out_again(&mut run, "a");
    assert_eq!(columns(&run, "a"), (30.0, 50.0), "nobody was told of 60");
    mark_cells(&mut run, "a");
    assert_eq!(run.dry_layout(a, room).width, 50.0, "the record counts too");
}

/// How many attached tables `content` tells when a column grows.
fn told(content: &ColumnContent) -> String {
    let shown = format!("{content:?}");
    let (_, tables) = shown.split_once("tables: ").expect("it counts its tables");
    tables.trim_end_matches(" }").to_owned()
}

#[test]
fn a_detached_table_leaves_the_record() {
    let content = ColumnContent::new();
    let cells = [30.0, 20.0, 10.0, 10.0].map(Knobs::wide);
    let mut run = shown([
        row(Some(&content), &cells[0], &cells[1]),
        row(Some(&content), &cells[2], &cells[3]),
    ]);
    assert_eq!(told(&content), "2");
    let b = run.id("b");
    run.owner_mut().remove_render_object(b);
    assert_eq!(told(&content), "1");
    cells[0].width.set(70.0);
    lay_out_again(&mut run, "a");
    assert_eq!(columns(&run, "a"), (70.0, 90.0));
}

/// `table`, with its columns shared by `content`.
fn sharing(table: &Mounted<RenderTable>, content: Option<&ColumnContent>) -> RenderTable {
    let table = table.configuration().clone();
    table.with_shared_content(content.cloned())
}

/// Gives the table `at` another record.
fn share(run: &mut FrameRun, at: RenderId, content: Option<&ColumnContent>) {
    update_render_object::<Mounted<RenderTable>>(run.owner_mut(), at, |table| {
        table.update(&mut sharing(table, content))
    });
    run.pump();
}

#[test]
fn another_record_moves_the_table_to_it() {
    let [first, second] = [(); 2].map(|()| ColumnContent::new());
    let cells = [30.0, 20.0, 10.0, 10.0].map(Knobs::wide);
    let mut run = shown([
        row(Some(&first), &cells[0], &cells[1]),
        row(Some(&first), &cells[2], &cells[3]),
    ]);
    let b = run.id("b");
    share(&mut run, b, Some(&second));
    assert_eq!(columns(&run, "b"), (10.0, 20.0), "by its own cells alone");
    assert_eq!((told(&first), told(&second)), ("1".into(), "1".into()));

    let same = edit_render_object::<Mounted<RenderTable>, _>(run.owner_mut(), b, |table| {
        table.update(&mut sharing(table, Some(&second)))
    });
    assert_eq!(same, flui_rendering::RenderUpdateImpact::NONE);

    cells[2].width.set(80.0);
    lay_out_again(&mut run, "b");
    assert_eq!(
        columns(&run, "a"),
        (30.0, 50.0),
        "the old record hears nothing"
    );

    share(&mut run, b, None);
    assert_eq!(told(&second), "0");
    assert_eq!(columns(&run, "b"), (80.0, 90.0));
    let same = edit_render_object::<Mounted<RenderTable>, _>(run.owner_mut(), b, |table| {
        table.update(&mut sharing(table, None))
    });
    assert_eq!(same, flui_rendering::RenderUpdateImpact::NONE);
}

#[test]
fn a_table_of_one_row_fills_a_tight_height_only_with_a_shared_record() {
    use flui_rendering::parent_data::TableCellVerticalAlignment::Bottom;
    let content = ColumnContent::new();
    for (content, rows, top) in [
        (Some(&content), 1, 38.0),
        (None, 1, 0.0),
        (Some(&content), 2, 0.0),
    ] {
        let table = RenderTable::new([TrackSize::Flex(1.0)])
            .with_vertical_alignment(Bottom)
            .with_shared_content(content.cloned());
        let cell = || box_node(Measured(Knobs::wide(30.0)));
        let mut node = box_node(Mounted::new(table)).child(cell().label("cell"));
        for _ in 1..rows {
            node = node.child(cell());
        }
        let run = RenderTester::mount(node)
            .with_size(Size::new(100.0, 48.0))
            .run_layout();
        assert_eq!(run.offset(run.id("cell")).dy, top, "{rows} rows");
    }
}
