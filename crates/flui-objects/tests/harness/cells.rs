//! What a table and a grid ask of their cells, and where a cell is hit whose layout failed: it keeps
//! the size it had, which may be past the cell it is given now.

use std::cell::Cell;
use std::rc::Rc;

use flui_foundation::geometry::{Axis, Size};
use flui_foundation::inspect::Inspect;
use flui_objects::{RenderGrid, RenderTable, TrackSize};
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::layout::{
    BoxLayout, Hooks, LayoutContext, Mounted, Render, RenderConfig, Room,
};
use flui_rendering::testing::{BoxQueryRun, Probe, RenderTester, TreeNode, box_node};
use flui_rendering::{RenderResult, RenderUpdateImpact};

use crate::flex_hit::probes_at;

/// What a test asks of a [`KnobBox`] and reads from it.
#[derive(Debug, Default)]
struct Knobs {
    panics: Cell<bool>,
    /// How many times it was asked for its height.
    asked_height: Cell<usize>,
}

/// As wide as it may be and 20 high.
#[derive(RenderConfig, Inspect)]
struct KnobBox {
    #[affects(by = marks_nothing)]
    #[inspect(skip)]
    knobs: Rc<Knobs>,
}

fn marks_nothing(_: &Rc<Knobs>, _: &Rc<Knobs>) -> RenderUpdateImpact {
    RenderUpdateImpact::NONE
}

impl Render for KnobBox {
    type Children = ();
    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE;
}

impl BoxLayout for KnobBox {
    fn layout(&self, room: Room, (): (), _: &mut LayoutContext<'_, Self>) -> RenderResult<Size> {
        assert!(
            !self.knobs.panics.get(),
            "deliberate test failure in a cell"
        );
        if room.asks(Axis::Horizontal).is_none() {
            self.knobs
                .asked_height
                .set(self.knobs.asked_height.get() + 1);
        }
        Ok(room.fill(Size::new(30.0, 20.0)))
    }
}

fn cell(label: &'static str, knobs: &Rc<Knobs>) -> TreeNode {
    let knobs = Rc::clone(knobs);
    box_node(Mounted::new(KnobBox { knobs })).label(label)
}

const THIRDS: [TrackSize; 3] = [
    TrackSize::Flex(1.0),
    TrackSize::Flex(1.0),
    TrackSize::Flex(1.0),
];

/// Two cells of the first row fail in columns that became narrower, and keep the width they had, so that
/// each lies over the ones after it. Every point of them is found.
#[test]
fn harness_a_cell_that_failed_is_hit_where_it_lies() {
    let boxes = [
        ("table", box_node(Mounted::new(RenderTable::new(THIRDS)))),
        (
            "grid",
            box_node(Mounted::new(
                // Of rows that ask no cell for its height, which would fail the grid.
                RenderGrid::new()
                    .with_columns(THIRDS)
                    .with_implicit_track(TrackSize::Fixed(20.0)),
            )),
        ),
    ];
    for (name, parent) in boxes {
        let (failing, sound) = (Rc::<Knobs>::default(), Rc::<Knobs>::default());
        let mut parent = parent.label("box");
        for (label, knobs) in [
            ("a", &failing),
            ("b", &failing),
            ("c", &sound),
            ("d", &sound),
            ("e", &sound),
            ("f", &sound),
        ] {
            parent = parent.child(cell(label, knobs));
        }
        let mut run = RenderTester::mount(parent)
            .with_constraints(BoxConstraints::loose(Size::new(360.0, 200.0)))
            .run_frame();
        assert_eq!(
            run.box_geometry(run.id("a")),
            Size::new(120.0, 20.0),
            "{name}"
        );
        let reads = probes_at(run.owner(), 10.0, 5.0).hit_test_child_rects_read;
        assert!(reads > 0, "{name}: premise: sound cells are searched");

        failing.panics.set(true);
        run.owner_mut()
            .set_root_constraints(Some(BoxConstraints::loose(Size::new(150.0, 200.0))));
        run.pump();
        // A later layout is served the size they had.
        let parent = run.id("box");
        run.owner_mut().mark_needs_layout(parent);
        run.pump();
        assert_eq!(
            run.box_geometry(run.id("a")),
            Size::new(120.0, 20.0),
            "{name}: premise: a cell that failed keeps the size it had"
        );
        assert_eq!(run.offset(run.id("b")).dx, 50.0, "{name}");
        for (x, hit) in [(10.0, "a"), (60.0, "b"), (90.0, "b"), (110.0, "c")] {
            assert_eq!(run.hit_first(x, 5.0), Some(run.id(hit)), "{name} at {x}");
        }
    }
}

/// The width of a table is that of its columns, so no cell is asked for a height, which could shape its
/// text once more; and a last row that is not whole still has the columns.
#[test]
fn harness_a_table_asked_for_its_width_asks_for_no_height() {
    let knobs = Rc::<Knobs>::default();
    let columns = [TrackSize::Intrinsic { flex: None }, TrackSize::Fixed(40.0)];
    let table = box_node(Mounted::new(RenderTable::new(columns)));
    let run = RenderTester::mount(table.label("table").child(cell("only", &knobs)))
        .with_constraints(BoxConstraints::loose(Size::new(200.0, 200.0)))
        .run_layout();
    let table = run.id("table");
    assert_eq!(run.box_geometry(table), Size::new(40.0, 0.0));

    let columns = [TrackSize::Intrinsic { flex: None }];
    let table = box_node(Mounted::new(RenderTable::new(columns)));
    let mut run = RenderTester::mount(table.label("table").child(cell("only", &knobs)))
        .with_constraints(BoxConstraints::loose(Size::new(200.0, 200.0)))
        .run_layout();
    let table = run.id("table");
    knobs.asked_height.set(0);
    assert_eq!(run.max_intrinsic_width(table, f64::INFINITY), 30.0);
    assert_eq!(run.min_intrinsic_width(table, f64::INFINITY), 30.0);
    assert_eq!(knobs.asked_height.get(), 0);
    assert_eq!(run.max_intrinsic_height(table, 200.0), 20.0);
    assert!(
        knobs.asked_height.get() > 0,
        "premise: a height asks for one"
    );
}
