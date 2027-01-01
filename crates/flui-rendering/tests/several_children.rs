//! A box of several children written as its configuration (`Many`, ADR-0521 §3): what it is told of
//! each, whose line of text is its own, whether one it shows leaves it, and a child laid out for
//! later.

use std::cell::Cell;
use std::rc::Rc;

use flui_foundation::geometry::{Axis, Offset, Size};
use flui_foundation::inspect::{Fields, Inspect};
use flui_foundation::{Leaf, Single};
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::context::{
    BoxDryBaselineContext, BoxDryLayoutContext, BoxIntrinsicsContext, BoxLayoutContext,
};
use flui_rendering::layout::{
    BoxLayout, Hooks, Kept, KidsOf, LayoutContext, Line, Many, Mounted, Render, RenderConfig, Room,
};
use flui_rendering::parent_data::{BoxParentData, StackParentData};
use flui_rendering::protocol::BoxProtocol;
use flui_rendering::storage::IntrinsicDimension;
use flui_rendering::testing::unwind::{Trigger, unwinds_under};
use flui_rendering::testing::{FrameRun, Probe, RenderTester, TreeNode, box_node};
use flui_rendering::traits::{RenderBox, TextBaseline};
use flui_rendering::{RenderError, RenderResult, RenderUpdateImpact};

/// The side of an item.
const SIDE: f64 = 20.0;

/// The size of the rack, in the room it is given here.
const RACK: Size = Size::new(100.0, 50.0);

/// What an item does, and how often it was laid out and asked.
#[derive(Debug, Default)]
struct Script {
    /// Where its line is, from its top.
    line: Cell<Option<f64>>,
    fails: Cell<bool>,
    layouts: Cell<u32>,
    questions: Cell<u32>,
    lines_read: Cell<u32>,
}

/// `SIDE` by `SIDE`.
#[derive(Debug)]
struct Item(Rc<Script>);

impl Item {
    fn asked(&self) {
        self.0.questions.set(self.0.questions.get() + 1);
    }
}

impl Inspect for Item {
    fn kind(&self) -> &'static str {
        "Item"
    }

    fn inspect(&self, _: &mut Fields<'_>) {}
}

impl RenderBox for Item {
    type Arity = Leaf;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        _: &mut BoxLayoutContext<'_, Leaf, BoxParentData>,
    ) -> RenderResult<Size> {
        self.0.layouts.set(self.0.layouts.get() + 1);
        if self.0.fails.get() {
            return Err(RenderError::contract_violation("Item", "told to"));
        }
        Ok(Size::new(SIDE, SIDE))
    }

    fn compute_distance_to_actual_baseline(&self, _: TextBaseline) -> RenderResult<Option<f64>> {
        self.0.lines_read.set(self.0.lines_read.get() + 1);
        Ok(self.0.line.get())
    }

    fn compute_max_intrinsic_width(
        &self,
        _: f64,
        _: &mut BoxIntrinsicsContext<'_>,
    ) -> RenderResult<f64> {
        self.asked();
        Ok(SIDE)
    }

    fn compute_dry_layout(
        &self,
        _: BoxConstraints,
        _: &mut BoxDryLayoutContext<'_>,
    ) -> RenderResult<Size> {
        self.asked();
        Ok(Size::new(SIDE, SIDE))
    }

    fn compute_dry_baseline(
        &self,
        _: BoxConstraints,
        _: TextBaseline,
        _: &mut BoxDryBaselineContext<'_>,
    ) -> RenderResult<Option<f64>> {
        self.asked();
        Ok(self.0.line.get())
    }
}

/// What the rack does with a child.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Role {
    Shown,
    /// Laid out and not placed.
    Prepared,
    /// Dropped.
    LeftOut,
}

/// Whether a child the rack showed left it, as its hooks read it.
#[derive(Debug, Clone, Default, PartialEq)]
struct Overflows(Rc<Cell<bool>>);

/// As wide as the right end of its last child, at the most as the room, with each child as far
/// down as the child says, and its slot times ten to the right.
#[derive(Debug, RenderConfig)]
struct Rack {
    #[affects(layout)]
    roles: [Role; 3],
    /// Whether each child is given its size, and so is laid out alone when it alone changes.
    #[affects(layout)]
    tight: bool,
    /// Whose line is its own.
    #[affects(layout)]
    line: Line,
    #[affects(none)]
    overflows: Overflows,
}

impl Inspect for Rack {
    fn kind(&self) -> &'static str {
        "Rack"
    }

    fn inspect(&self, _: &mut Fields<'_>) {}
}

impl Render for Rack {
    type Children = Many<BoxProtocol, StackParentData, Kept>;
    const HOOKS: Hooks<Self> =
        Hooks::<Self>::NONE
            .line(|rack, _| rack.line)
            .hit_self(|shown, _| {
                shown.node.overflows.0.set(shown.overflows());
                true
            });
}

impl BoxLayout for Rack {
    fn layout(
        &self,
        room: Room,
        children: KidsOf<'_, Self>,
        _: &mut LayoutContext<'_, Self>,
    ) -> RenderResult<Size> {
        let inside = if self.tight {
            [Axis::Horizontal, Axis::Vertical]
                .into_iter()
                .fold(room, |room, axis| room.give(axis, SIDE..=SIDE))
        } else {
            room.loosen()
        };
        let mut right = 0.0_f64;
        for (slot, child) in children.enumerate() {
            let top = child.data().top.unwrap_or(0.0);
            let left = 10.0 * slot as f64;
            match self.roles[slot] {
                Role::Shown => {
                    let child = child.layout(inside)?;
                    // A child that starts lower stands further to the right, so that a size shows
                    // what the child said.
                    right = right.max(left + top + child.size().width);
                    child.place(Offset::new(left, top));
                }
                Role::Prepared => child.prepare(inside)?,
                Role::LeftOut => drop(child),
            }
        }
        Ok(room.clamp(Size::new(right, 0.0)))
    }
}

/// Keeps the line of its child, read in its layout.
#[derive(Debug)]
struct ReadsLine(Rc<Cell<Option<f64>>>);

impl Inspect for ReadsLine {
    fn kind(&self) -> &'static str {
        "ReadsLine"
    }

    fn inspect(&self, _: &mut Fields<'_>) {}
}

impl RenderBox for ReadsLine {
    type Arity = Single;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Single, BoxParentData>,
    ) -> RenderResult<Size> {
        let size = ctx.layout_child(0, *ctx.constraints())?;
        self.0
            .set(ctx.child_distance_to_actual_baseline(0, TextBaseline::Alphabetic)?);
        ctx.position_child(0, Offset::ZERO);
        Ok(size)
    }
}

/// A rack of three items below a reader of its line.
struct Scene {
    run: FrameRun,
    items: [Rc<Script>; 3],
    overflows: Overflows,
    line: Rc<Cell<Option<f64>>>,
}

const LABELS: [&str; 3] = ["0", "1", "2"];

fn at_top(top: f64) -> StackParentData {
    StackParentData::new().with_top(top)
}

impl Scene {
    /// Each item with its role, its top and its line.
    fn new(of: [(Role, f64, Option<f64>); 3]) -> Self {
        Self::with(false, Line::Highest, of)
    }

    fn with(tight: bool, reads: Line, of: [(Role, f64, Option<f64>); 3]) -> Self {
        let items: [Rc<Script>; 3] = Default::default();
        let overflows = Overflows::default();
        let line = Rc::<Cell<Option<f64>>>::default();
        let mut rack: TreeNode = box_node(Mounted::new(Rack {
            tight,
            line: reads,
            roles: of.map(|(role, ..)| role),
            overflows: overflows.clone(),
        }))
        .label("rack");
        for (slot, (_, top, line)) in of.into_iter().enumerate() {
            items[slot].line.set(line);
            rack = rack.child(
                box_node(Item(Rc::clone(&items[slot])))
                    .label(LABELS[slot])
                    .with_stack_parent_data(at_top(top)),
            );
        }
        let run = RenderTester::mount(box_node(ReadsLine(Rc::clone(&line))).child(rack))
            .with_constraints(BoxConstraints::tight(RACK))
            .run_frame();
        Self {
            run,
            items,
            overflows,
            line,
        }
    }

    fn overflows(&self) -> bool {
        let _ = self.run.hit(RACK.width - 1.0, RACK.height - 1.0);
        self.overflows.0.get()
    }

    /// What the rack answers of the highest line, and of its greatest width.
    fn answers(&mut self) -> (Option<f64>, f64) {
        let rack = self.run.id("rack");
        let owner = self.run.owner_mut();
        (
            owner
                .box_dry_baseline(rack, BoxConstraints::tight(RACK), TextBaseline::Alphabetic)
                .expect("a dry baseline"),
            owner
                .box_intrinsic_dimension(rack, IntrinsicDimension::MaxWidth, f64::INFINITY)
                .expect("a width"),
        )
    }
}

use Role::{LeftOut, Prepared, Shown};

/// The body reads the same data in its layout and in a question, and the default of a child nothing
/// is said of.
#[test]
fn a_body_is_told_what_each_child_says() {
    let mut scene = Scene::new([(Shown, 5.0, None), (Shown, 9.0, None), (LeftOut, 0.0, None)]);
    let place = |scene: &Scene| scene.run.offset(scene.run.id("1"));
    assert_eq!(place(&scene), Offset::new(10.0, 9.0));
    assert_eq!(scene.answers().1, 10.0 + 9.0 + SIDE);

    let second = scene.run.id("1");
    scene.run.owner_mut().update_parent_data(second, |slot| {
        slot.set(Box::new(at_top(30.0)));
        RenderUpdateImpact::LAYOUT
    });
    scene.run.pump();
    assert_eq!(place(&scene), Offset::new(10.0, 30.0));
    assert_eq!(scene.answers().1, 10.0 + 30.0 + SIDE);

    scene.run.owner_mut().update_parent_data(second, |slot| {
        slot.clear();
        RenderUpdateImpact::LAYOUT
    });
    scene.run.pump();
    assert_eq!(place(&scene), Offset::new(10.0, 0.0));
}

/// The highest line is that of the children the box shows, wherever they stand among them, in the
/// layout and in a question.
#[test]
fn the_highest_line_is_of_the_children_that_are_shown() {
    let line = Some(8.0);
    for (of, expected) in [
        (
            [(Shown, 20.0, line), (Shown, 5.0, line), (Shown, 9.0, line)],
            Some(13.0),
        ),
        (
            [(Shown, 20.0, line), (Shown, 5.0, None), (Shown, 9.0, line)],
            Some(17.0),
        ),
        (
            [
                (Shown, 20.0, line),
                (LeftOut, 5.0, line),
                (Prepared, 9.0, line),
            ],
            Some(28.0),
        ),
        (
            [
                (Shown, 0.0, None),
                (LeftOut, 5.0, line),
                (Prepared, 9.0, line),
            ],
            None,
        ),
    ] {
        let mut scene = Scene::new(of);
        assert_eq!(scene.line.get(), expected, "of the layout: {of:?}");
        assert_eq!(scene.answers().0, expected, "of the question: {of:?}");
    }
}

/// A line moved in an item that is laid out alone lays out the reader above the rack, and leaves it
/// alone where the highest line stays.
#[test]
fn a_moved_line_of_any_child_reaches_the_reader() {
    let mut scene = Scene::with(
        true,
        Line::Highest,
        [
            (Shown, 20.0, Some(8.0)),
            (Shown, 5.0, Some(8.0)),
            (Shown, 9.0, Some(8.0)),
        ],
    );
    for (slot, line, expected, laid_out) in [
        (2, 1.0, 10.0, 2),
        (0, 9.0, 10.0, 1),
        (1, 2.0, 7.0, 2),
        (1, 18.0, 10.0, 2),
    ] {
        let before = scene.run.owner().counters();
        scene.items[slot].line.set(Some(line));
        let item = scene.run.id(LABELS[slot]);
        scene.run.update::<Item>(item, |_| {});
        scene.run.pump();
        assert_eq!(scene.line.get(), Some(expected), "{slot} at {line}");
        assert_eq!(
            scene.run.owner().counters().since(before).nodes_laid_out,
            laid_out,
            "{slot} at {line}: the item, and the reader where the line moved"
        );
    }
}

/// The line of the first child that has one is that of the first in their order, of those the box
/// shows, however low it stands, in the layout and in a question.
#[test]
fn the_first_line_is_of_the_first_child_that_has_one() {
    let line = Some(8.0);
    for (of, expected) in [
        (
            [(Shown, 20.0, line), (Shown, 5.0, line), (Shown, 9.0, line)],
            Some(28.0),
        ),
        (
            [(Shown, 20.0, None), (Shown, 9.0, line), (Shown, 5.0, line)],
            Some(17.0),
        ),
        (
            [
                (LeftOut, 20.0, line),
                (Prepared, 9.0, line),
                (Shown, 5.0, line),
            ],
            Some(13.0),
        ),
        (
            [(Shown, 0.0, None), (Shown, 0.0, None), (LeftOut, 5.0, line)],
            None,
        ),
    ] {
        let mut scene = Scene::with(false, Line::Child, of);
        assert_eq!(scene.line.get(), expected, "of the layout: {of:?}");
        assert_eq!(scene.answers().0, expected, "of the question: {of:?}");
    }
}

/// A line that a child before it gains, or that it loses itself, gives the reader above the rack
/// another child's; one after it says nothing.
#[test]
fn the_first_line_moves_from_child_to_child() {
    let mut scene = Scene::with(
        true,
        Line::Child,
        [
            (Shown, 20.0, None),
            (Shown, 5.0, Some(8.0)),
            (Shown, 9.0, Some(8.0)),
        ],
    );
    for (slot, line, expected, laid_out) in [
        (2, Some(1.0), 13.0, 1),
        (0, Some(9.0), 29.0, 2),
        (1, None, 29.0, 1),
        (0, None, 10.0, 2),
    ] {
        let before = scene.run.owner().counters();
        scene.items[slot].line.set(line);
        let item = scene.run.id(LABELS[slot]);
        scene.run.update::<Item>(item, |_| {});
        scene.run.pump();
        assert_eq!(scene.line.get(), Some(expected), "{slot} at {line:?}");
        assert_eq!(
            scene.run.owner().counters().since(before).nodes_laid_out,
            laid_out,
            "{slot} at {line:?}: the item, and the reader where the line moved"
        );
    }
}

/// Any child the box shows can leave it, and one it does not show cannot.
#[test]
fn a_child_that_is_shown_leaves_the_box() {
    let past = RACK.height - SIDE + 1.0;
    for (of, expected) in [
        ([Shown, Shown, Shown], [0.0, past - 1.0, 0.0], false),
        ([Shown, Shown, Shown], [past, 0.0, 0.0], true),
        ([Shown, Shown, Shown], [0.0, 0.0, past], true),
        ([Shown, Shown, Shown], [0.0, -1.0, 0.0], true),
        ([Shown, LeftOut, Prepared], [0.0, past, past], false),
    ]
    .map(|(roles, tops, expected)| {
        let of = std::array::from_fn(|slot| (roles[slot], tops[slot], None));
        (of, expected)
    }) {
        assert_eq!(Scene::new(of).overflows(), expected, "{of:?}");
    }
}

/// Of a child whose layout failed nothing is known, so it may leave the box; one that is not shown
/// says nothing, and neither does its failure.
#[test]
fn a_failed_child_may_leave_the_box_where_it_is_shown() {
    for (role, expected) in [(Shown, true), (Prepared, false)] {
        for slot in 0..3 {
            let mut of = [(Shown, 0.0, None); 3];
            of[slot].0 = role;
            let mut scene = Scene::new(of);
            assert!(!scene.overflows());
            for fails in [true, false] {
                scene.items[slot].fails.set(fails);
                for label in ["rack", LABELS[slot]] {
                    let node = scene.run.id(label);
                    scene.run.owner_mut().mark_needs_layout(node);
                }
                let _ = scene.run.try_pump();
                assert_eq!(
                    scene.overflows(),
                    expected && fails,
                    "{role:?} {slot}, failing: {fails}"
                );
            }
        }
    }
}

/// A child prepared for later has a geometry and is not asked about the box.
#[test]
fn a_prepared_child_is_laid_out_and_not_asked() {
    let mut scene = Scene::new([
        (Shown, 0.0, Some(8.0)),
        (Prepared, 0.0, Some(1.0)),
        (LeftOut, 0.0, Some(1.0)),
    ]);
    assert_eq!(scene.answers(), (Some(8.0), SIDE));
    let counts = |of: fn(&Script) -> u32| [0, 1, 2].map(|slot| of(&scene.items[slot]) > 0);
    assert_eq!(counts(|item| item.layouts.get()), [true, true, false]);
    assert_eq!(counts(|item| item.questions.get()), [true, false, false]);
}

/// Lays its children over each other, each `SIDE` by `SIDE`, and so each laid out alone when it alone
/// changes. Its line is the highest of theirs.
#[derive(Debug, RenderConfig, Inspect)]
struct Layers {}

impl Render for Layers {
    type Children = Many<BoxProtocol>;
    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE.line(|_, _| Line::Highest);
}

impl BoxLayout for Layers {
    fn layout(
        &self,
        _: Room,
        children: KidsOf<'_, Self>,
        _: &mut LayoutContext<'_, Self>,
    ) -> RenderResult<Size> {
        let side = Size::new(SIDE, SIDE);
        for child in children {
            child.layout(Room::tight(side))?.place(Offset::ZERO);
        }
        Ok(side)
    }
}

/// The highest line is compared once for all the children that changed in a frame, whether or not it
/// moved: a frame that lays out each of them reads each line once, not once for each of the others.
#[test]
fn a_frame_compares_the_highest_line_once() {
    const ITEMS: usize = 50;
    let line = Rc::<Cell<Option<f64>>>::default();
    let items: Vec<Rc<Script>> = std::iter::repeat_with(Rc::default).take(ITEMS).collect();
    let mut layers = box_node(Mounted::new(Layers {})).label("layers");
    for item in &items {
        item.line.set(Some(8.0));
        layers = layers.child(box_node(Item(Rc::clone(item))));
    }
    let mut run = RenderTester::mount(box_node(ReadsLine(Rc::clone(&line))).child(layers))
        .with_constraints(BoxConstraints::loose(RACK))
        .run_frame();
    let nodes = run
        .owner()
        .render_tree()
        .children(run.id("layers"))
        .to_vec();
    // The comparison alone; and with it the read of the reader, laid out again.
    for (moved, reads) in [(8.0, 1), (5.0, 2)] {
        items[ITEMS - 1].line.set(Some(moved));
        for item in &items {
            item.lines_read.set(0);
        }
        for &node in &nodes {
            run.owner_mut().mark_needs_layout(node);
        }
        run.pump();
        let read: Vec<u32> = items.iter().map(|item| item.lines_read.get()).collect();
        assert_eq!(read, [reads; ITEMS], "at {moved}");
        assert_eq!(line.get(), Some(moved));
    }
}

/// A read through boxes nested deeper than a thread's stack holds answers the line.
#[test]
fn a_line_is_read_through_any_depth() {
    const DEPTH: usize = 12_000;
    let line = Rc::<Cell<Option<f64>>>::default();
    let item = Rc::<Script>::default();
    item.line.set(Some(8.0));
    let mut run = RenderTester::mount(box_node(ReadsLine(Rc::clone(&line))))
        .with_constraints(BoxConstraints::tight(RACK))
        .run_mount();
    // Node by node: a tree given whole is mounted by a recursion of its own.
    let owner = run.owner_mut();
    let mut at = owner.root_id().expect("the reader is the root");
    for _ in 0..DEPTH {
        at = owner
            .insert_child_render_object::<BoxProtocol>(at, Box::new(Mounted::new(Layers {})))
            .expect("the parent stands");
    }
    owner
        .insert_child_render_object::<BoxProtocol>(at, Box::new(Item(item)))
        .expect("the parent stands");
    run.relayout();
    assert_eq!(line.get(), Some(8.0));
}

/// A pass that unwinds at one root has marked the reader of a line that moved at a root before it: the
/// next pass owes nothing to what becomes of the root that broke.
#[test]
fn a_pass_that_unwinds_has_marked_the_reader_of_a_moved_line() {
    let line = Rc::<Cell<Option<f64>>>::default();
    let [moves, breaks] = [Rc::<Script>::default(), Rc::<Script>::default()];
    moves.line.set(Some(8.0));
    let layers = || box_node(Mounted::new(Layers {}));
    let mut run = RenderTester::mount(
        layers()
            .child(
                box_node(ReadsLine(Rc::clone(&line)))
                    .label("reader")
                    .child(box_node(Item(Rc::clone(&moves))).label("moves")),
            )
            // Deeper, and so laid out after the other.
            .child(
                layers().child(layers().child(box_node(Item(Rc::clone(&breaks))).label("breaks"))),
            ),
    )
    .with_constraints(BoxConstraints::loose(RACK))
    .run_layout();
    assert_eq!(line.get(), Some(8.0));

    moves.line.set(Some(5.0));
    breaks.fails.set(true);
    let broken = run.id("breaks");
    for node in [run.id("moves"), broken] {
        run.owner_mut().mark_needs_layout(node);
    }
    unwinds_under(
        Trigger::Event {
            target: "flui_rendering::pipeline::owner::layout",
            level: tracing::Level::ERROR,
        },
        || run.owner_mut().layout_pass().run_layout(),
    );
    assert_eq!(moves.layouts.get(), 2, "it was laid out before the panic");
    let reader = run.owner().render_tree().get(run.id("reader"));
    assert!(reader.expect("it stands").needs_layout());
    breaks.fails.set(false);
    run.relayout();
    assert_eq!(line.get(), Some(5.0));
}
