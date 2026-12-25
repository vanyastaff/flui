//! Tables that share a [`ColumnContent`] (ADR-0538 §3): each is one row of the same table, so a
//! column stands in one place in all of them, whichever measured the widest cell.

use std::cell::Cell;
use std::rc::Rc;

use flui_foundation::geometry::{Offset, Size};
use flui_foundation::inspect::{Fields, Inspect};
use flui_foundation::{Leaf, RenderId};
use flui_objects::{ColumnContent, RenderStack, RenderTable, TrackSize};
use flui_rendering::RenderResult;
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::context::{BoxDryLayoutContext, BoxIntrinsicsContext, BoxLayoutContext};

use flui_rendering::parent_data::BoxParentData;
use flui_rendering::testing::{
    BoxQueryRun, FrameRun, Probe, RenderTester, TreeNode, box_node, edit_render_object,
    update_render_object,
};
use flui_rendering::traits::RenderBox;

/// What a test asks of a cell and reads from it.
#[derive(Debug, Default)]
struct Knobs {
    width: Cell<f64>,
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

/// A cell 10 tall whose intrinsic widths are its knob's.
#[derive(Debug)]
struct Measured(Rc<Knobs>);

impl Measured {
    fn answer(&self) -> f64 {
        self.0.asked.set(self.0.asked.get() + 1);
        self.0.width.get()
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
        Ok(self.answer())
    }

    fn compute_max_intrinsic_width(
        &self,
        _: f64,
        _: &mut BoxIntrinsicsContext<'_>,
    ) -> RenderResult<f64> {
        Ok(self.answer())
    }
}

/// A table of one row of two cells, whose columns are as wide as their content.
fn row(content: Option<&Rc<ColumnContent>>, first: &Rc<Knobs>, second: &Rc<Knobs>) -> TreeNode {
    let mut table =
        RenderTable::new(2).with_default_column_width(TrackSize::Intrinsic { flex: None });
    let _ = table.set_shared_content(content.cloned());
    box_node(table)
        .child(box_node(Measured(first.clone())))
        .child(box_node(Measured(second.clone())))
}

/// `tables` in a stack of 400 by 100, the first two of them labelled.
fn shown(tables: [TreeNode; 2]) -> FrameRun {
    let [a, b] = tables;
    let mut run = RenderTester::mount(
        box_node(RenderStack::new())
            .child(a.label("a"))
            .child(b.label("b")),
    )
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
    let content = Rc::new(ColumnContent::new());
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

    // A narrower cell narrows no column.
    cells[0].width.set(5.0);
    lay_out_again(&mut run, "a");
    assert_eq!(columns(&run, "a"), (70.0, 120.0));
    assert!(run.is_clean(), "nothing grew, so nothing is marked");
}

#[test]
fn a_width_no_column_can_have_widens_none() {
    let content = Rc::new(ColumnContent::new());
    let cells = [30.0, 20.0, 10.0, 10.0].map(Knobs::wide);
    let mut run = shown([
        row(Some(&content), &cells[0], &cells[1]),
        row(Some(&content), &cells[2], &cells[3]),
    ]);
    for second in [f64::INFINITY, f64::MAX] {
        cells[0]
            .width
            .set(if second.is_finite() { f64::MAX } else { 90.0 });
        cells[1].width.set(second);
        mark_cells(&mut run, "a");
        let _ = run.try_pump();
        lay_out_again(&mut run, "b");
        assert_eq!(columns(&run, "b"), (30.0, 50.0), "beside {second}");
    }
    cells[0].width.set(90.0);
    cells[1].width.set(20.0);
    lay_out_again(&mut run, "a");
    assert_eq!(
        columns(&run, "b"),
        (90.0, 110.0),
        "the next measurement does"
    );
}

#[test]
fn a_closed_record_asks_no_cell_for_an_intrinsic_width() {
    let content = Rc::new(ColumnContent::new());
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
}

#[test]
fn a_dry_layout_writes_no_record() {
    let content = Rc::new(ColumnContent::new());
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
    let content = Rc::new(ColumnContent::new());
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

/// Gives the table `at` another record.
fn share(run: &mut FrameRun, at: RenderId, content: Option<&Rc<ColumnContent>>) {
    update_render_object::<RenderTable>(run.owner_mut(), at, |table| {
        table.set_shared_content(content.cloned())
    });
    run.pump();
}

#[test]
fn another_record_moves_the_table_to_it() {
    let [first, second] = [(); 2].map(|()| Rc::new(ColumnContent::new()));
    let cells = [30.0, 20.0, 10.0, 10.0].map(Knobs::wide);
    let mut run = shown([
        row(Some(&first), &cells[0], &cells[1]),
        row(Some(&first), &cells[2], &cells[3]),
    ]);
    let b = run.id("b");
    share(&mut run, b, Some(&second));
    assert_eq!(columns(&run, "b"), (10.0, 20.0), "by its own cells alone");
    assert_eq!((told(&first), told(&second)), ("1".into(), "1".into()));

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
    let same = edit_render_object::<RenderTable, _>(run.owner_mut(), b, |table| {
        table.set_shared_content(None)
    });
    assert_eq!(same, flui_rendering::RenderUpdateImpact::NONE);
}

#[test]
fn a_table_of_one_row_fills_a_tight_height_only_with_a_shared_record() {
    use flui_rendering::parent_data::TableCellVerticalAlignment::Bottom;
    let content = Rc::new(ColumnContent::new());
    for (content, top) in [(Some(&content), 38.0), (None, 0.0)] {
        let cells = [30.0, 20.0].map(Knobs::wide);
        let mut table = RenderTable::new(2).with_default_vertical_alignment(Bottom);
        let _ = table.set_shared_content(content.cloned());
        let run = RenderTester::mount(
            box_node(table)
                .child(box_node(Measured(cells[0].clone())).label("cell"))
                .child(box_node(Measured(cells[1].clone()))),
        )
        .with_size(Size::new(100.0, 48.0))
        .run_layout();
        assert_eq!(run.offset(run.id("cell")).dy, top);
    }
}
