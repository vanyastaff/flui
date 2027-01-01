//! A box whose layout and whose answers about its size are one body (`flui_rendering::layout`,
//! ADR-0521 §2): the room it is asked in, the child it asks, lays out, places or leaves out, and
//! what a question leaves behind.

use std::cell::Cell;
use std::rc::Rc;

use flui_foundation::geometry::{Axis, EdgeInsets, Offset, Size};
use flui_foundation::inspect::{Fields, Inspect};
use flui_foundation::{Leaf, Single};
use flui_objects::{RenderColoredBox, RenderOffstage, RenderOpacity};
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::context::{
    BoxDryBaselineContext, BoxDryLayoutContext, BoxIntrinsicsContext, BoxLayoutContext,
};
use flui_rendering::layout::{
    BoxLayout, End, Hooks, Kid, KidsOf, LayoutContext, Limit, Line, Many, Mounted, One, Render,
    RenderConfig, Room, Through,
};
use flui_rendering::parent_data::BoxParentData;
use flui_rendering::protocol::BoxProtocol;
use flui_rendering::storage::IntrinsicDimension;
use flui_rendering::testing::{BoxQueryRun, Probe, RenderTester, TreeNode, box_node};
use flui_rendering::traits::{RenderBox, TextBaseline};
use flui_rendering::{RenderError, RenderResult};

const INF: f64 = f64::INFINITY;

/// How often each part of a leaf ran.
#[derive(Debug, Default, PartialEq)]
struct Calls {
    layouts: Cell<u32>,
    questions: Cell<u32>,
}

impl Calls {
    fn count(calls: &Cell<u32>) {
        calls.set(calls.get() + 1);
    }
}

/// Words in lines 10 high: 100 wide in one line and 20 at the least. The first line stands 8 below
/// the top.
#[derive(Debug)]
struct Words(Rc<Calls>);

impl Words {
    fn size_in(constraints: BoxConstraints) -> Size {
        let width = constraints.constrain_width(100.0);
        constraints.constrain(Size::new(width, Self::height_at(width)))
    }

    fn height_at(width: f64) -> f64 {
        10.0 * (100.0 / width.clamp(20.0, 100.0)).ceil()
    }
}

impl Inspect for Words {
    fn kind(&self) -> &'static str {
        "Words"
    }

    fn inspect(&self, _: &mut Fields<'_>) {}
}

impl RenderBox for Words {
    type Arity = Leaf;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Leaf, BoxParentData>,
    ) -> RenderResult<Size> {
        Calls::count(&self.0.layouts);
        Ok(Self::size_in(*ctx.constraints()))
    }

    fn compute_distance_to_actual_baseline(&self, _: TextBaseline) -> RenderResult<Option<f64>> {
        Ok(Some(8.0))
    }

    fn compute_min_intrinsic_width(
        &self,
        _: f64,
        _: &mut BoxIntrinsicsContext<'_>,
    ) -> RenderResult<f64> {
        Calls::count(&self.0.questions);
        Ok(20.0)
    }

    fn compute_max_intrinsic_width(
        &self,
        _: f64,
        _: &mut BoxIntrinsicsContext<'_>,
    ) -> RenderResult<f64> {
        Calls::count(&self.0.questions);
        Ok(100.0)
    }

    fn compute_min_intrinsic_height(
        &self,
        width: f64,
        _: &mut BoxIntrinsicsContext<'_>,
    ) -> RenderResult<f64> {
        Calls::count(&self.0.questions);
        Ok(Self::height_at(width))
    }

    fn compute_max_intrinsic_height(
        &self,
        width: f64,
        _: &mut BoxIntrinsicsContext<'_>,
    ) -> RenderResult<f64> {
        Calls::count(&self.0.questions);
        Ok(Self::height_at(width))
    }

    fn compute_dry_layout(
        &self,
        constraints: BoxConstraints,
        _: &mut BoxDryLayoutContext<'_>,
    ) -> RenderResult<Size> {
        Calls::count(&self.0.questions);
        Ok(Self::size_in(constraints))
    }

    fn compute_dry_baseline(
        &self,
        _: BoxConstraints,
        _: TextBaseline,
        _: &mut BoxDryBaselineContext<'_>,
    ) -> RenderResult<Option<f64>> {
        Calls::count(&self.0.questions);
        Ok(Some(8.0))
    }
}

/// Lays its child out in its own bounds and keeps the line that layout gave it.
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

type Body = fn(Room, Kid<'_>) -> RenderResult<Size>;

/// A box over one child, laid out by the function it holds.
#[derive(RenderConfig)]
struct Runs {
    #[affects(none)]
    asked: Rc<Calls>,
    #[affects(none)]
    body: BodyOf,
}

/// Every two are one to an update.
struct BodyOf(Body);

impl PartialEq for BodyOf {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Inspect for Runs {
    fn kind(&self) -> &'static str {
        "Runs"
    }

    fn inspect(&self, _: &mut Fields<'_>) {}
}

impl Render for Runs {
    type Children = One<BoxProtocol>;
    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE;
}

impl BoxLayout for Runs {
    fn layout(
        &self,
        room: Room,
        child: KidsOf<'_, Self>,
        _: &mut LayoutContext<'_, Self>,
    ) -> RenderResult<Size> {
        Calls::count(&self.asked.questions);
        child.map_or(Ok(Size::ZERO), |child| (self.body.0)(room, child))
    }
}

fn runs(body: Body) -> TreeNode {
    runs_counted(&Rc::default(), body)
}

fn runs_counted(asked: &Rc<Calls>, body: Body) -> TreeNode {
    box_node(Mounted::new(Runs {
        asked: Rc::clone(asked),
        body: BodyOf(body),
    }))
}

fn words(calls: &Rc<Calls>) -> TreeNode {
    box_node(Words(Rc::clone(calls))).label("words")
}

fn tight(width: f64, height: f64) -> BoxConstraints {
    BoxConstraints::tight(Size::new(width, height))
}

fn loose(width: f64, height: f64) -> BoxConstraints {
    BoxConstraints::loose(Size::new(width, height))
}

/// A child that is not placed is not shown, whether it was laid out or dropped before: nothing of
/// it is painted or hit, and its line is not the line of the box, told of the layout as of the
/// question before it.
#[test]
fn a_child_that_is_not_placed_is_hidden() {
    let bodies: [(&str, Body, Option<f64>); 3] = [
        (
            "placed",
            |room, child| {
                child.layout(room)?.place(Offset::new(0.0, 3.0));
                Ok(room.fill(Size::ZERO))
            },
            Some(11.0),
        ),
        (
            "dropped",
            |room, child| {
                drop(child);
                Ok(room.fill(Size::ZERO))
            },
            None,
        ),
        (
            "laid out and dropped",
            |room, child| {
                drop(child.layout(room)?);
                Ok(room.fill(Size::ZERO))
            },
            None,
        ),
    ];
    let bounds = tight(50.0, 50.0);
    for (name, body, expected) in bodies {
        let line = Rc::default();
        let mut run = RenderTester::mount(
            box_node(ReadsLine(Rc::clone(&line)))
                .child(runs(body).label("runs").child(words(&Rc::default()))),
        )
        .with_constraints(bounds)
        .run_layout();
        let runs_id = run.id("runs");
        assert_eq!(line.get(), expected, "{name}: its line");
        assert_eq!(
            run.dry_baseline(runs_id, bounds, TextBaseline::Alphabetic),
            expected,
            "{name}: the answer about its line"
        );

        let run = RenderTester::mount(
            runs(body).child(box_node(RenderColoredBox::red(50.0, 50.0)).label("red")),
        )
        .with_constraints(bounds)
        .run_frame();
        let shown = expected.is_some();
        assert_eq!(
            run.draw_list().colors().is_empty(),
            !shown,
            "{name}: painted"
        );
        assert_eq!(
            run.hit_first(5.0, 5.0) == Some(run.id("red")),
            shown,
            "{name}: hit"
        );
    }
}

/// What a box answers is what its layout then does, line included, and answering lays nothing out.
#[test]
fn a_question_answers_what_the_layout_does_and_leaves_nothing() {
    let body: Body = |room, child| {
        let child = child.layout(room.deflate(EdgeInsets::all(5.0)))?;
        let size = child.size();
        child.place(Offset::new(5.0, 7.0));
        Ok(Size::new(size.width + 10.0, size.height + 10.0))
    };
    let calls: Rc<Calls> = Rc::default();
    let mut run = RenderTester::mount(runs(body).child(words(&calls)))
        .with_constraints(loose(60.0, 200.0))
        .run_layout();
    let (root, child) = (run.root(), run.id("words"));
    assert_eq!(run.box_geometry(root), Size::new(60.0, 30.0));
    assert_eq!(calls.layouts.get(), 1);

    let narrow = loose(35.0, 200.0);
    assert_eq!(run.dry_layout(root, narrow), Size::new(35.0, 50.0));
    assert_eq!(
        run.dry_baseline(root, narrow, TextBaseline::Alphabetic),
        Some(15.0)
    );
    assert_eq!(run.max_intrinsic_width(root, INF), 110.0);
    assert_eq!(run.min_intrinsic_width(root, INF), 30.0);
    assert_eq!(run.max_intrinsic_height(root, 35.0), 50.0);

    assert_eq!(calls.layouts.get(), 1, "no question laid the child out");
    assert_eq!(run.box_geometry(root), Size::new(60.0, 30.0));
    assert_eq!(run.box_geometry(child), Size::new(50.0, 20.0));
    assert_eq!(run.offset(child), Offset::new(5.0, 7.0));
}

/// A box may ask its child any question before it lays it out, and the answers are kept: the next
/// layout of the box under other bounds asks the child nothing it has said.
#[test]
fn the_child_is_asked_once_for_what_it_has_said() {
    let body: Body = |room, child| {
        let width = child.ask(room.asking(Axis::Horizontal, End::Most))?.width;
        let least = child.ask(room.asking(Axis::Horizontal, End::Least))?.width;
        let child = child.layout(room.give(Axis::Horizontal, least..=width))?;
        let size = child.size();
        child.place(Offset::ZERO);
        Ok(size)
    };
    let calls: Rc<Calls> = Rc::default();
    let asked: Rc<Calls> = Rc::default();
    let mut run = RenderTester::mount(runs_counted(&asked, body).child(words(&calls)))
        .with_constraints(loose(60.0, INF))
        .run_layout();
    let root = run.root();
    assert_eq!(run.box_geometry(root), Size::new(60.0, 10.0));
    let said = calls.questions.get();
    run.owner_mut().mark_needs_layout(root);
    run.relayout();
    assert_eq!(calls.questions.get(), said);

    // So are those of the box itself, until something below it changes.
    let widths = |run: &mut flui_rendering::testing::LayoutRun| run.max_intrinsic_width(root, INF);
    assert_eq!(widths(&mut run), 100.0);
    let runs = asked.questions.get();
    assert_eq!(widths(&mut run), 100.0);
    assert_eq!(asked.questions.get(), runs);
    let child = run.id("words");
    run.owner_mut().mark_needs_layout(child);
    assert_eq!(widths(&mut run), 100.0);
    assert_eq!(asked.questions.get(), runs + 1);
}

fn no_height() -> RenderError {
    RenderError::contract_violation("NeedsBounds", "a side of the room is open")
}

/// A scroll view in small: all of the room it has, no size where a side of the room is open, and a
/// content of nothing. Where it has no size it answers the error it was made with.
#[derive(Debug)]
struct NeedsBounds(fn() -> RenderError);

impl Inspect for NeedsBounds {
    fn kind(&self) -> &'static str {
        "NeedsBounds"
    }

    fn inspect(&self, _: &mut Fields<'_>) {}
}

impl RenderBox for NeedsBounds {
    type Arity = Leaf;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Leaf, BoxParentData>,
    ) -> RenderResult<Size> {
        Ok(ctx.constraints().biggest())
    }

    fn compute_dry_layout(
        &self,
        constraints: BoxConstraints,
        _: &mut BoxDryLayoutContext<'_>,
    ) -> RenderResult<Size> {
        if constraints.has_bounded_width() && constraints.has_bounded_height() {
            Ok(constraints.biggest())
        } else {
            Err((self.0)())
        }
    }
}

/// Asks its child how wide it is at the most before it lays it out in 40 by 40, and keeps the answer.
#[derive(Debug)]
struct ReadsWidth(Rc<Cell<f64>>);

impl Inspect for ReadsWidth {
    fn kind(&self) -> &'static str {
        "ReadsWidth"
    }

    fn inspect(&self, _: &mut Fields<'_>) {}
}

impl RenderBox for ReadsWidth {
    type Arity = Single;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Single, BoxParentData>,
    ) -> RenderResult<Size> {
        self.0.set(ctx.child_max_intrinsic_width(0, INF)?);
        ctx.layout_child(0, tight(40.0, 40.0))
    }
}

/// A box that knows its width keeps it over a child that has no height to give, asked by a parent
/// that is laid out as from outside, and neither of the two is taken for a failed one.
#[test]
fn a_child_that_refuses_a_height_does_not_take_the_width() {
    let hundred_wide: Body = |room, child| {
        let own = room.within(Axis::Horizontal, 100.0..=100.0);
        let child = child.layout(own)?;
        let size = child.size();
        child.place(Offset::ZERO);
        Ok(own.clamp(size))
    };
    let padded: Body = |room, child| {
        let child = child.layout(room.deflate(EdgeInsets::all(5.0)))?;
        let size = child.size();
        child.place(Offset::new(5.0, 5.0));
        Ok(Size::new(size.width + 10.0, size.height + 10.0))
    };
    for (name, body, expected) in [
        ("a width", hundred_wide, 100.0),
        ("a padding", padded, 10.0),
    ] {
        let read = Rc::default();
        let mut run = RenderTester::mount(
            box_node(ReadsWidth(Rc::clone(&read))).child(
                runs(body)
                    .label("runs")
                    .child(box_node(NeedsBounds(no_height)).label("needy")),
            ),
        )
        .with_constraints(tight(40.0, 40.0))
        .run_layout();
        let (id, needy) = (run.id("runs"), run.id("needy"));
        assert_eq!(read.get(), expected, "{name}: asked in a layout");
        assert_eq!(run.max_intrinsic_width(id, INF), expected, "{name}");
        assert_eq!(run.min_intrinsic_width(id, INF), expected, "{name}");
        assert_eq!(run.min_intrinsic_width(id, 30.0), expected, "{name}");
        for node in [id, needy] {
            assert!(!run.owner().is_layout_poisoned(node), "{name}: {node:?}");
        }
        assert!(
            run.owner_mut()
                .box_dry_layout(id, BoxConstraints::UNCONSTRAINED)
                .is_err(),
            "{name}: a size in an open room is refused as a layout there would be"
        );
    }
}

/// The width of its child at the most, asked before the child is laid out in it.
#[derive(Debug)]
struct AsWideAsAsked;

impl Inspect for AsWideAsAsked {
    fn kind(&self) -> &'static str {
        "AsWideAsAsked"
    }

    fn inspect(&self, _: &mut Fields<'_>) {}
}

impl RenderBox for AsWideAsAsked {
    type Arity = Single;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Single, BoxParentData>,
    ) -> RenderResult<Size> {
        let width = ctx.child_max_intrinsic_width(0, INF)?;
        ctx.layout_child(0, tight(width, 40.0))
    }
}

thread_local! {
    static WIDTH: Cell<f64> = const { Cell::new(100.0) };
}

/// An answer used and not kept, over a child that refused a dry layout, is asked again when what
/// gave it changes, though the box that gave it keeps its size in the room it has.
#[test]
fn a_width_that_was_not_kept_is_asked_again() {
    let as_wide: Body = |room, child| {
        let width = WIDTH.get();
        let own = room.within(Axis::Horizontal, width..=width);
        let child = child.layout(own)?;
        let size = child.size();
        child.place(Offset::ZERO);
        Ok(own.clamp(size))
    };
    let mut run = RenderTester::mount(
        box_node(AsWideAsAsked).label("reader").child(
            runs(as_wide)
                .label("runs")
                .child(box_node(NeedsBounds(no_height))),
        ),
    )
    .with_constraints(BoxConstraints::loose(Size::new(400.0, 400.0)))
    .run_layout();
    let (reader, id) = (run.id("reader"), run.id("runs"));
    assert_eq!(run.box_geometry(reader).width, 100.0);
    WIDTH.set(120.0);
    run.owner_mut().mark_needs_layout(id);
    run.relayout();
    assert_eq!(run.box_geometry(reader).width, 120.0);
}

/// Only an object that has no size for its limits counts as empty: a defect of the tree reaches the
/// one who asked.
#[test]
fn a_broken_child_is_not_taken_for_an_empty_one() {
    let hundred_wide: Body = |room, child| {
        let own = room.within(Axis::Horizontal, 100.0..=100.0);
        let child = child.layout(own)?;
        let size = child.size();
        child.place(Offset::ZERO);
        Ok(own.clamp(size))
    };
    let mismatch = || RenderError::ProtocolMismatch {
        constraints_protocol: "sliver",
        node_protocol: "box",
    };
    let mut run = RenderTester::mount(
        runs(hundred_wide)
            .label("runs")
            .child(box_node(NeedsBounds(mismatch))),
    )
    .with_constraints(tight(40.0, 40.0))
    .run_layout();
    let id = run.id("runs");
    let answer = run
        .owner_mut()
        .box_intrinsic_dimension(id, IntrinsicDimension::MaxWidth, INF);
    assert!(
        matches!(answer, Err(RenderError::ProtocolMismatch { .. })),
        "{answer:?}"
    );
}

/// A wrapper that takes its child's size passes a question about a line on, and asks for no size that
/// the child may have none of.
#[test]
fn a_wrapper_asks_for_a_line_without_asking_for_a_size() {
    let mut run = RenderTester::mount(
        box_node(Mounted::new(RenderOpacity::new(0.5))).child(box_node(NeedsBounds(no_height))),
    )
    .with_constraints(tight(40.0, 40.0))
    .run_layout();
    let root = run.root();
    let line = run.owner_mut().box_dry_baseline(
        root,
        BoxConstraints::UNCONSTRAINED,
        TextBaseline::Alphabetic,
    );
    assert!(matches!(line, Ok(None)), "{line:?}");
}

/// The box that fails to answer is the one that is not asked again, whichever walk asked it.
#[test]
fn a_failed_answer_is_the_failure_of_the_box_that_gave_it() {
    let padded: Body = |room, child| {
        let child = child.layout(room)?;
        let size = child.size();
        child.place(Offset::ZERO);
        Ok(size)
    };
    let fails: Body = |room, child| {
        if room.is_content() {
            return Err(RenderError::contract_violation("fails", "asked"));
        }
        let child = child.layout(room)?;
        let size = child.size();
        child.place(Offset::ZERO);
        Ok(size)
    };
    let tree = |fails: Body| {
        runs(padded)
            .label("above")
            .child(runs(fails).label("fails").child(words(&Rc::default())))
    };
    let mut asked_after = RenderTester::mount(tree(fails))
        .with_constraints(tight(40.0, 40.0))
        .run_layout();
    let above = asked_after.id("above");
    let answer =
        asked_after
            .owner_mut()
            .box_intrinsic_dimension(above, IntrinsicDimension::MaxWidth, INF);
    assert!(answer.is_err(), "{answer:?}");
    assert!(
        asked_after
            .owner()
            .is_layout_poisoned(asked_after.id("fails"))
    );

    let asked_within = RenderTester::mount(box_node(ReadsWidth(Rc::default())).child(tree(fails)))
        .with_constraints(tight(40.0, 40.0))
        .run_layout();
    assert!(
        asked_within
            .owner()
            .is_layout_poisoned(asked_within.id("fails"))
    );
}

/// Out of the picture, a box says it takes no room without asking what it hides.
#[test]
fn an_offstage_box_asks_nothing() {
    let calls: Rc<Calls> = Rc::default();
    let mut run =
        RenderTester::mount(box_node(Mounted::new(RenderOffstage::new(true))).child(words(&calls)))
            .with_constraints(loose(60.0, 60.0))
            .run_layout();
    let root = run.root();
    assert_eq!(run.max_intrinsic_width(root, INF), 0.0);
    assert_eq!(run.min_intrinsic_height(root, 30.0), 0.0);
    assert_eq!(run.dry_layout(root, loose(50.0, 50.0)), Size::ZERO);
    assert_eq!(calls.questions.get(), 0);
}

/// A box is laid out in numbers: one that gives its child a question in place of a room is told so
/// by its own name.
#[test]
fn a_layout_in_a_room_that_asks_is_refused() {
    let body: Body = |room, child| {
        let child = child.layout(room.asking(Axis::Vertical, End::Least))?;
        let size = child.size();
        child.place(Offset::ZERO);
        Ok(size)
    };
    let calls: Rc<Calls> = Rc::default();
    let refused = RenderTester::mount(runs(body).child(words(&calls)))
        .with_constraints(loose(60.0, 60.0))
        .try_run_layout()
        .expect_err("a question is no room to lay out in");
    let RenderError::ContractViolation { render_object, .. } = &refused else {
        panic!("a broken contract, got {refused:?}");
    };
    assert_eq!(*render_object, "Runs");
    assert_eq!(calls.layouts.get(), 0);
}

/// The size a body answers is brought into the room, in a layout as in an answer.
#[test]
fn a_size_out_of_the_room_is_brought_into_it() {
    let mut run = RenderTester::mount(
        runs(|room, child| {
            child.layout(room)?.place(Offset::ZERO);
            Ok(Size::new(500.0, 1.0))
        })
        .child(words(&Rc::default())),
    )
    .with_constraints(BoxConstraints::new(0.0, 60.0, 30.0, 60.0))
    .run_layout();
    let root = run.root();
    assert_eq!(run.box_geometry(root), Size::new(60.0, 30.0));
    assert_eq!(
        run.dry_layout(root, BoxConstraints::new(0.0, 80.0, 40.0, 60.0)),
        Size::new(80.0, 40.0)
    );
}

/// Limits of the box's own hold the answer about its content, and the child is asked without
/// them: what it takes is its own.
#[test]
fn own_limits_hold_in_a_question_and_stay_with_their_node() {
    let mut run = RenderTester::mount(
        runs(|room, child| {
            let own = room.within(Axis::Horizontal, 30.0..=70.0);
            let content = child.ask(own)?;
            // The words are 20 to 100 wide whatever the limits above them are.
            if room.asks(Axis::Horizontal).is_some() {
                assert!([20.0, 100.0].contains(&content.width), "{content:?}");
            }
            let child = child.layout(own)?;
            let size = own.clamp(child.size());
            child.place(Offset::ZERO);
            Ok(size)
        })
        .child(words(&Rc::default())),
    )
    .with_constraints(loose(200.0, 200.0))
    .run_layout();
    let root = run.root();
    assert_eq!(run.box_geometry(root), Size::new(70.0, 20.0));
    assert_eq!(run.min_intrinsic_width(root, INF), 30.0);
    assert_eq!(run.max_intrinsic_width(root, INF), 70.0);
}

/// The bounds of a room along the width, and what it asks there.
fn width(room: Room) -> (f64, Limit) {
    (room.least(Axis::Horizontal), room.limit(Axis::Horizontal))
}

/// A question passes through what a box does to its room, and the bounds change as numbers do.
#[test]
fn a_room_keeps_its_question_through_what_is_done_to_it() {
    let room = Room::from(BoxConstraints::new(20.0, 100.0, 0.0, INF));
    assert_eq!(width(room), (20.0, Limit::At(100.0)));
    assert_eq!(room.limit(Axis::Vertical), Limit::Open);
    assert_eq!(
        width(room.deflate(EdgeInsets::all(15.0))),
        (0.0, Limit::At(70.0))
    );
    assert_eq!(
        width(room.deflate(EdgeInsets::all(60.0))),
        (0.0, Limit::At(0.0))
    );
    let grown = |by| width(room.deflate(EdgeInsets::new(0.0, 0.0, 0.0, -by)));
    assert_eq!(grown(30.0), (50.0, Limit::At(130.0)));
    let most = f64::MAX;
    assert_eq!(grown(most), (most, Limit::At(most)), "an end stays one");
    assert_eq!(width(room.loosen()), (0.0, Limit::At(100.0)));
    let own = room.within(Axis::Horizontal, 5.0..=50.0);
    assert_eq!(width(own), (20.0, Limit::At(50.0)));
    assert_eq!(
        width(room.within(Axis::Horizontal, 200.0..=300.0)),
        (100.0, Limit::At(100.0))
    );

    for end in [End::Least, End::Most] {
        let asked = room.asking(Axis::Horizontal, end);
        for room in [
            asked,
            asked.deflate(EdgeInsets::all(15.0)),
            asked.loosen(),
            asked.within(Axis::Horizontal, 5.0..=50.0),
        ] {
            assert_eq!(width(room), (0.0, Limit::Content(end)));
            assert_eq!(room.asks(Axis::Horizontal), Some(end));
            assert!(room.is_content());
            assert_eq!(room.constraints(), None);
        }
        // One size leaves nothing to ask.
        let one = asked.within(Axis::Horizontal, 40.0..=40.0);
        assert_eq!(width(one), (40.0, Limit::At(40.0)));
        assert!(one.is_tight_along(Axis::Horizontal) && !asked.is_tight_along(Axis::Horizontal));
        // Limits hold beside others and through the padding around them.
        let nested = asked
            .within(Axis::Horizontal, 30.0..=80.0)
            .within(Axis::Horizontal, 0.0..=60.0);
        assert_eq!(nested.clamp(Size::new(5.0, 0.0)).width, 30.0);
        assert_eq!(nested.fill(Size::new(500.0, 0.0)).width, 60.0);
        // A lower limit without end is no size to answer with.
        let expanded = asked.within(Axis::Horizontal, INF..=INF);
        assert_eq!(expanded.clamp(Size::new(5.0, 0.0)).width, 5.0);
    }
}

/// A bound that is no number, negative or below the other gives a room that has a size all the
/// same.
#[test]
fn a_room_of_disordered_bounds_is_ordered() {
    for (least, most, expected) in [
        (f64::NAN, 10.0, (0.0, Limit::At(10.0))),
        (5.0, f64::NAN, (5.0, Limit::At(5.0))),
        (-3.0, -1.0, (0.0, Limit::At(0.0))),
        (8.0, 2.0, (8.0, Limit::At(8.0))),
        (-0.0, -0.0, (0.0, Limit::At(0.0))),
    ] {
        let room = Room::from(BoxConstraints::new(least, most, 0.0, 0.0));
        assert_eq!(width(room), expected, "{least}..={most}");
        assert!(!room.is_content(), "{least}..={most}");
    }
    let room = Room::from(BoxConstraints::new(50.0, 100.0, 0.0, 0.0));
    let own = room.within(Axis::Horizontal, f64::NAN..=80.0);
    assert_eq!(width(own), (50.0, Limit::At(80.0)), "limits within a room");
}

/// A child laid over a box does not decide its size, so a question about the size does not reach
/// it, and one about the line does. The layout shows it where it is put by its own size.
#[test]
fn an_overlay_is_left_out_of_a_question_about_the_size() {
    let body: Body = |room, child| {
        let size = room.clamp(Size::new(40.0, 40.0));
        child.overlay(room.loosen(), |own| {
            Offset::new(size.width - own.width, 5.0)
        })?;
        Ok(size)
    };
    let calls: Rc<Calls> = Rc::default();
    let line = Rc::default();
    let mut run = RenderTester::mount(
        box_node(ReadsLine(Rc::clone(&line))).child(runs(body).label("runs").child(words(&calls))),
    )
    .with_constraints(tight(60.0, 60.0))
    .run_layout();
    let runs_id = run.id("runs");
    assert_eq!(line.get(), Some(13.0));
    assert_eq!(run.offset(run.id("words")), Offset::new(0.0, 5.0));

    assert_eq!(run.max_intrinsic_width(runs_id, INF), 40.0);
    assert_eq!(
        run.dry_layout(runs_id, loose(30.0, 60.0)),
        Size::new(30.0, 40.0)
    );
    assert_eq!(calls.questions.get(), 0, "no question about the size");
    assert_eq!(
        run.dry_baseline(runs_id, loose(30.0, 60.0), TextBaseline::Alphabetic),
        Some(13.0)
    );
    assert!(calls.questions.get() > 0, "one about the line reaches it");
}

/// A body places its child by the child's own line, which it is told in a layout, in a question
/// about the size and in one about the content alike.
#[test]
fn a_body_reads_the_line_of_its_child_everywhere() {
    let body: Body = |room, child| {
        let child = child.layout(room.loosen())?;
        let line = child.line(TextBaseline::Alphabetic)?.unwrap_or(0.0);
        let size = child.size();
        child.place(Offset::new(0.0, line));
        Ok(room.clamp(Size::new(size.width, size.height + line)))
    };
    let mut run = RenderTester::mount(runs(body).child(words(&Rc::default())))
        .with_constraints(loose(100.0, 100.0))
        .run_layout();
    let root = run.root();
    assert_eq!(run.box_geometry(root), Size::new(100.0, 18.0));
    assert_eq!(run.offset(run.id("words")), Offset::new(0.0, 8.0));
    assert_eq!(
        run.dry_layout(root, loose(50.0, 100.0)),
        Size::new(50.0, 28.0)
    );
    assert_eq!(run.max_intrinsic_height(root, 50.0), 28.0);
    assert_eq!(run.max_intrinsic_width(root, INF), 100.0);
}

/// Passes its child through and places its line where no line can be.
#[derive(Debug, RenderConfig)]
struct LineNowhere {}

impl Inspect for LineNowhere {
    fn kind(&self) -> &'static str {
        "LineNowhere"
    }

    fn inspect(&self, _: &mut Fields<'_>) {}
}

impl Render for LineNowhere {
    type Children = Through;
    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE.line(|_, _| Line::At(f64::NAN));
}

/// A line that is no number is none, after a layout as before it, and not the line of the child.
#[test]
fn a_line_that_is_no_number_is_not_the_line_of_the_child() {
    let line = Rc::new(Cell::new(Some(0.0)));
    let nowhere = box_node(Mounted::new(LineNowhere {}))
        .label("nowhere")
        .child(words(&Rc::default()));
    let mut run = RenderTester::mount(box_node(ReadsLine(Rc::clone(&line))).child(nowhere))
        .with_constraints(tight(60.0, 60.0))
        .run_layout();
    assert_eq!(line.get(), None);
    let id = run.id("nowhere");
    assert_eq!(
        run.dry_baseline(id, tight(60.0, 60.0), TextBaseline::Alphabetic),
        None
    );
}

/// Lays its children over each other from the last to the first, each a step further down, and
/// leaves out the one in `hides`. With `HAS_LINE` the line of its first child is its own, and its last
/// child is a part of the picture alone.
#[derive(Debug, RenderConfig, Inspect)]
struct Pile<const HAS_LINE: bool> {
    #[affects(layout)]
    hides: Option<usize>,
}

impl<const HAS_LINE: bool> Render for Pile<HAS_LINE> {
    type Children = Many<BoxProtocol>;
    const HOOKS: Hooks<Self> = if HAS_LINE {
        Hooks::<Self>::NONE
            .line(|_, _| Line::Child)
            .only_drawn(|_, slot| slot == 2)
    } else {
        Hooks::<Self>::NONE
    };
}

impl<const HAS_LINE: bool> BoxLayout for Pile<HAS_LINE> {
    fn layout(
        &self,
        room: Room,
        children: KidsOf<'_, Self>,
        _: &mut LayoutContext<'_, Self>,
    ) -> RenderResult<Size> {
        assert_eq!(children.len(), 3, "each child is given");
        let children: Vec<_> = children.enumerate().collect();
        let mut size = Size::ZERO;
        for (slot, child) in children.into_iter().rev() {
            if self.hides == Some(slot) {
                continue;
            }
            let child = child.layout(room.loosen())?;
            size = size.max(child.size());
            child.place(Offset::new(0.0, 5.0 * slot as f64));
        }
        Ok(room.clamp(size))
    }
}

/// Children are painted in their order and hit from the last, whatever order the body placed them in,
/// and one it left out is neither.
#[test]
fn children_keep_their_order_whatever_the_body_does() {
    let pile = |hides| {
        let red = box_node(RenderColoredBox::red(50.0, 50.0)).label("0");
        let green = box_node(RenderColoredBox::green(50.0, 50.0)).label("1");
        let blue = box_node(RenderColoredBox::blue(50.0, 50.0)).label("2");
        RenderTester::mount(
            box_node(Mounted::new(Pile::<false> { hides }))
                .child(red)
                .child(green)
                .child(blue),
        )
        .with_constraints(loose(80.0, 80.0))
        .run_frame()
    };
    let all = pile(None).draw_list().colors();
    let [red, green, blue] = [all[0], all[1], all[2]];

    for (color, one) in [
        (red, RenderColoredBox::red(5.0, 5.0)),
        (green, RenderColoredBox::green(5.0, 5.0)),
        (blue, RenderColoredBox::blue(5.0, 5.0)),
    ] {
        let alone = RenderTester::mount(box_node(one)).run_frame();
        assert_eq!(alone.draw_list().colors(), [color], "in child order");
    }
    for (hides, drawn, hit) in [
        (None, vec![red, green, blue], "2"),
        (Some(1), vec![red, blue], "2"),
        (Some(2), vec![red, green], "1"),
    ] {
        let run = pile(hides);
        assert_eq!(run.draw_list().colors(), drawn, "{hides:?}");
        assert_eq!(run.hit_first(5.0, 20.0), Some(run.id(hit)), "{hides:?}");
    }
}

/// A box of several children has no line of its own accord, and by the hook that of the first, told of
/// a layout as of a question; a child that is a part of the picture alone is not hit.
#[test]
fn a_box_of_several_children_says_which_line_and_which_hits_are_its_own() {
    fn check<const HAS_LINE: bool>(expected: Option<f64>, hit: &str) {
        let line = Rc::default();
        let pile = box_node(Mounted::new(Pile::<HAS_LINE> { hides: None })).label("pile");
        let mut run = RenderTester::mount(
            box_node(ReadsLine(Rc::clone(&line))).child(
                pile.child(words(&Rc::default()))
                    .child(box_node(RenderColoredBox::red(50.0, 50.0)).label("under"))
                    .child(box_node(RenderColoredBox::blue(50.0, 50.0)).label("over")),
            ),
        )
        .with_constraints(loose(100.0, 100.0))
        .run_layout();
        let pile = run.id("pile");
        assert_eq!(line.get(), expected, "of the layout");
        assert_eq!(
            run.dry_baseline(pile, loose(100.0, 100.0), TextBaseline::Alphabetic),
            expected,
            "of the question"
        );
        assert_eq!(run.hit_first(5.0, 20.0), Some(run.id(hit)));
    }
    check::<false>(None, "over");
    check::<true>(Some(8.0), "under");
}
