//! Rows of `RenderTreeSliver` (`crates/flui-objects/src/sliver/sliver_tree/`): a row is set in
//! by its depth and laid out in the cross-axis extent left after it, from the right when the
//! cross axis runs right to left; a block of rows a reveal covers slides from under the row
//! above it and is cut to the part it has uncovered, in paint, hit testing and semantics alike;
//! a revision's edits are spliced into the offset index in order, so only the rows an edit
//! inserts are asked, and the row at the top of the viewport stays where it is; a revision of
//! another roster, or one the edit log no longer reaches, resets the index; the revision is the
//! row count's one source.
//!
//! The render tester services no child request, so a row seeds the children it reads with their
//! logical indices, as the element tree stamps them.

use std::cell::{Cell, RefCell};
use std::fmt;
use std::num::NonZeroU64;
use std::ops::Range;
use std::rc::Rc;

use flui_animation::{Animation, ConstantAnimation};
use flui_foundation::geometry::{Offset, Rect, Size};
use flui_foundation::{IdMint, RenderId};
use flui_objects::{
    EAGER_EXTENT_LIMIT, ItemExtentDimensions, MAX_TREE_REVEALS, RenderColoredBox,
    RenderSliverToBoxAdapter, RenderTreeSliver, RenderViewport, RosterEdit, RosterId,
    RosterRevision, TreeIndentation, TreeReveal, TreeRowDelegate,
};
use flui_rendering::constraints::{AxisDirection, BoxConstraints};
use flui_rendering::parent_data::SliverMultiBoxAdaptorParentData;
use flui_rendering::testing::{
    FrameRun, ParentDataSeed, Probe, RenderTester, TreeNode, box_node, inspect, sliver_node,
};
use flui_rendering::traits::RenderSliver;
use flui_rendering::view::ScrollPosition;
use flui_rendering::{RenderResult, RenderUpdateImpact};

use super::lazy_demand::take_wanted;
use super::sliver_testing::{FailingBox, Failure, assert_refused_extent, reported};

/// The rows a roster's revisions were asked for, in order.
pub(super) type Asked = Rc<RefCell<Vec<usize>>>;

/// The row of a [`Tree`] that answers a refused extent while set, and that answer.
type Refusing = Rc<Cell<Option<(usize, f64)>>>;

/// The row of a [`Tree`] whose extent panics while set.
type Panicking = Rc<Cell<Option<usize>>>;

/// Where a row of the roster a [`Tree`] replaces went among its own rows.
type Follows = Rc<dyn Fn(usize) -> Option<usize>>;

/// A tree's visible rows, each a depth and an extent, edited in place and handed over as
/// immutable revisions ([`Tree::revision`]).
pub(super) struct Tree {
    id: RosterId,
    mint: IdMint<NonZeroU64>,
    edit: NonZeroU64,
    rows: Vec<(usize, f64)>,
    /// Each edit and the revision it made, at most `limit` of the latest.
    log: Vec<(NonZeroU64, RosterEdit)>,
    limit: usize,
    asked: Asked,
    /// Every row is a tenth of the cross-axis extent, read from the dimensions.
    reads_cross_extent: bool,
    /// A row that answers a refused extent while set: its index and the answer.
    refusing: Refusing,
    /// A row whose extent panics while set.
    panicking: Panicking,
    /// Where each row of the roster this one replaces went, when it says.
    follows: Option<Follows>,
}

impl Tree {
    /// A roster of `rows`, each `(depth, extent)`.
    pub(super) fn new(rows: Vec<(usize, f64)>) -> Self {
        let mint = IdMint::new();
        let edit = mint.next().expect("a fresh mint issues");
        Self {
            id: RosterId::try_new().expect("the process has roster identities left"),
            mint,
            edit,
            rows,
            log: Vec::new(),
            limit: usize::MAX,
            asked: Asked::default(),
            reads_cross_extent: false,
            refusing: Refusing::default(),
            panicking: Panicking::default(),
            follows: None,
        }
    }

    /// `count` roots, each `extent` long.
    pub(super) fn flat(count: usize, extent: f64) -> Self {
        Self::new(vec![(0, extent); count])
    }

    /// The same roster, whose log keeps the latest `limit` edits.
    fn logging(mut self, limit: usize) -> Self {
        self.limit = limit;
        self
    }

    /// The same roster, whose rows are each a tenth of the cross-axis extent.
    fn reading_the_cross_extent(mut self) -> Self {
        self.reads_cross_extent = true;
        self
    }

    /// Logs `edit` without making it, as a defective roster does: its revisions name edits that
    /// do not add up to their rows.
    fn log_without_editing(&mut self, edit: RosterEdit) {
        self.edit = self.mint.next().expect("the mint has numbers left");
        self.log.push((self.edit, edit));
    }

    /// The rows every revision of this roster records it was asked for.
    fn asked(&self) -> Asked {
        Rc::clone(&self.asked)
    }

    /// The same roster, which replaces another and says where each of that one's rows went.
    fn following(mut self, follows: impl Fn(usize) -> Option<usize> + 'static) -> Self {
        self.follows = Some(Rc::new(follows));
        self
    }

    /// The cell that makes the extent of a row of every revision panic while it is set.
    fn panicking(&self) -> Panicking {
        Rc::clone(&self.panicking)
    }

    /// The cell that makes a row of every revision answer a refused extent while it is set.
    fn refusing(&self) -> Refusing {
        Rc::clone(&self.refusing)
    }

    /// Replaces `removed` rows at `at` with none, as one edit logged as removing `logged` rows:
    /// more than the rows from `at` on means every one of them.
    fn remove_logged_as(&mut self, at: usize, removed: usize, logged: usize) {
        self.rows.drain(at..at + removed);
        self.edit = self.mint.next().expect("the mint has numbers left");
        self.log.push((self.edit, RosterEdit::new(at, logged, 0)));
    }

    /// Replaces `removed` rows at `at` with `inserted`, as one edit.
    fn edit(&mut self, at: usize, removed: usize, inserted: Vec<(usize, f64)>) {
        let count = inserted.len();
        self.rows.splice(at..at + removed, inserted);
        self.edit = self.mint.next().expect("the mint has numbers left");
        self.log
            .push((self.edit, RosterEdit::new(at, removed, count)));
        if self.log.len() > self.limit {
            self.log.remove(0);
        }
    }

    /// The current revision, which no later edit changes.
    pub(super) fn revision(&self) -> Rc<dyn TreeRowDelegate> {
        Rc::new(Snapshot {
            revision: RosterRevision::new(self.id, self.edit),
            rows: self.rows.clone().into(),
            log: self.log.clone().into(),
            asked: Rc::clone(&self.asked),
            reads_cross_extent: self.reads_cross_extent,
            refusing: Rc::clone(&self.refusing),
            panicking: Rc::clone(&self.panicking),
            follows: self.follows.clone(),
        })
    }
}

/// One revision of a [`Tree`], as a snapshot no later edit changes.
struct Snapshot {
    revision: RosterRevision,
    rows: Rc<[(usize, f64)]>,
    log: Rc<[(NonZeroU64, RosterEdit)]>,
    asked: Asked,
    reads_cross_extent: bool,
    refusing: Refusing,
    panicking: Panicking,
    follows: Option<Follows>,
}

impl fmt::Debug for Snapshot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Snapshot")
            .field("revision", &self.revision)
            .field("rows", &self.rows.len())
            .finish_non_exhaustive()
    }
}

impl TreeRowDelegate for Snapshot {
    fn len(&self) -> usize {
        self.rows.len()
    }

    fn extent(&self, index: usize, dimensions: &ItemExtentDimensions) -> f64 {
        self.asked.borrow_mut().push(index);
        assert!(
            self.panicking.get() != Some(index),
            "the roster panics at row {index}"
        );
        if let Some((refused, answer)) = self.refusing.get()
            && refused == index
        {
            return answer;
        }
        if self.reads_cross_extent {
            dimensions.cross_axis_extent / 10.0
        } else {
            self.rows[index].1
        }
    }

    fn depends_on_dimensions(&self) -> bool {
        self.reads_cross_extent
    }

    fn depth(&self, index: usize) -> usize {
        self.rows[index].0
    }

    fn revision(&self) -> RosterRevision {
        self.revision
    }

    fn edits_since(&self, since: RosterRevision) -> Option<Vec<RosterEdit>> {
        if since.roster() != self.revision.roster() || since.edit() > self.revision.edit() {
            return None;
        }
        if since == self.revision {
            return Some(Vec::new());
        }
        let next = since.edit().get() + 1;
        let first = self.log.iter().position(|(edit, _)| edit.get() == next)?;
        Some(self.log[first..].iter().map(|&(_, edit)| edit).collect())
    }

    fn row_of(&self, _earlier: &dyn TreeRowDelegate, row: usize) -> Option<usize> {
        self.follows.as_ref().and_then(|follows| follows(row))
    }
}

/// The labels of the seeded rows, by position.
const LABELS: [&str; 8] = [
    "row0", "row1", "row2", "row3", "row4", "row5", "row6", "row7",
];

/// The tree sliver over `rows`, set in by `indentation` per level and labelled `tree`, holding a
/// child for each logical index of `seeded`, labelled by its position there.
fn tree_sliver(rows: Rc<dyn TreeRowDelegate>, indentation: f64, seeded: &[usize]) -> TreeNode {
    let indentation = TreeIndentation::try_new(indentation).expect("a valid indentation");
    seeded.iter().zip(LABELS).fold(
        sliver_node(RenderTreeSliver::new(rows, indentation)).label("tree"),
        |node, (&index, label)| {
            node.child(
                box_node(RenderColoredBox::red(300.0, 10.0))
                    .label(label)
                    .with_parent_data_seed(ParentDataSeed::SliverMultiBoxAdaptor(
                        SliverMultiBoxAdaptorParentData::new(index),
                    )),
            )
        },
    )
}

/// `slivers` in a viewport scrolled down to `pixels`, its cross axis running along `cross`,
/// labelled `viewport`.
fn viewport(cross: AxisDirection, pixels: f64, slivers: Vec<TreeNode>) -> TreeNode {
    along(AxisDirection::TopToBottom, cross, pixels, slivers)
}

/// `slivers` in a viewport whose main axis runs along `main` and its cross axis along `cross`,
/// scrolled by `pixels`, labelled `viewport`.
fn along(
    main: AxisDirection,
    cross: AxisDirection,
    pixels: f64,
    slivers: Vec<TreeNode>,
) -> TreeNode {
    slivers.into_iter().fold(
        box_node(RenderViewport::with_offset(
            main,
            cross,
            ScrollPosition::fixed(pixels),
        ))
        .label("viewport"),
        TreeNode::child,
    )
}

/// `sliver` in a viewport scrolled down to `pixels`, its cross axis running right.
fn scrolled(pixels: f64, sliver: TreeNode) -> TreeNode {
    viewport(AxisDirection::LeftToRight, pixels, vec![sliver])
}

/// `tree` laid out and painted in a 300×400 window.
fn frame(tree: TreeNode) -> FrameRun {
    RenderTester::mount(tree)
        .with_size(Size::new(300.0, 400.0))
        .run_frame()
}

/// Where the node labelled `label` is painted in the window.
fn in_window(run: &FrameRun, label: &str) -> Offset {
    let mut origin = Offset::ZERO;
    let mut at = Some(run.id(label));
    while let Some(node) = at {
        origin += run.offset(node);
        at = run.owner().render_tree().parent(node);
    }
    origin
}

/// The root of the render tree.
fn root(run: &FrameRun) -> RenderId {
    let mut at = run.id("viewport");
    while let Some(parent) = run.owner().render_tree().parent(at) {
        at = parent;
    }
    at
}

/// Reads the tree sliver.
fn read<T>(run: &FrameRun, read: impl FnOnce(&RenderTreeSliver) -> T) -> T {
    read(
        run.owner()
            .render_object::<RenderTreeSliver>(run.id("tree"))
            .expect("the tree is a tree sliver"),
    )
}

/// The clip the tree reports for the child in `slot`, in its paint coordinates.
fn clip_of(run: &FrameRun, slot: usize) -> Option<Rect> {
    read(run, |tree| {
        RenderSliver::describe_approximate_paint_clip(tree, slot, Size::ZERO)
    })
}

/// Whether the tree publishes the child in `slot`.
fn publishes(run: &FrameRun, slot: usize) -> bool {
    read(run, |tree| {
        RenderSliver::visits_child_for_semantics(tree, slot, Size::ZERO)
    })
}

/// Whether a hit at `(x, y)` in the window reaches the node labelled `label`.
fn hits(run: &FrameRun, label: &str, x: f64, y: f64) -> bool {
    run.hit(x, y).contains(&run.id(label))
}

/// Applies `edit` to the tree sliver and runs a frame.
fn update(run: &mut FrameRun, edit: impl FnOnce(&mut RenderTreeSliver) -> RenderUpdateImpact) {
    let id = run.id("tree");
    run.update::<RenderTreeSliver>(id, |tree| {
        let _impact = edit(tree);
    });
    run.pump();
}

/// The scroll offset the tree was last laid out at.
fn tree_scroll_offset(run: &FrameRun) -> f64 {
    let (constraints, _) = run
        .owner()
        .sliver_layout(run.id("tree"))
        .expect("the tree was laid out");
    constraints.scroll_offset
}

/// Scrolls the viewport to `pixels` and runs a frame.
fn scroll_to(run: &mut FrameRun, pixels: f64) {
    let viewport = run.id("viewport");
    run.update::<RenderViewport<ScrollPosition>>(viewport, |viewport| {
        let _impact = viewport.set_offset(ScrollPosition::fixed(pixels));
    });
    run.pump();
}

/// Lays the window out at `size` and runs a frame.
fn resize(run: &mut FrameRun, size: Size) {
    run.owner_mut()
        .set_root_constraints(Some(BoxConstraints::tight(size)));
    run.pump();
}

/// The absent rows the last walk wanted, ascending, unless they were already read.
fn requested(run: &mut FrameRun) -> Vec<usize> {
    let tree = run.id("tree");
    take_wanted::<RenderTreeSliver>(run.owner_mut(), tree)
}

/// A sliver adapting one box 50 px long, labelled `failing`, that lays out as `failure` says.
fn failing_adapter(failure: &Rc<Cell<Failure>>) -> TreeNode {
    sliver_node(RenderSliverToBoxAdapter::new()).child(
        box_node(FailingBox {
            size: Size::new(300.0, 50.0),
            failure: Rc::clone(failure),
        })
        .label("failing"),
    )
}

/// Lays the box labelled `failing` out as `how` says, in a frame that may fail.
fn fail(run: &mut FrameRun, failure: &Rc<Cell<Failure>>, how: Failure) -> RenderResult<()> {
    failure.set(how);
    let failing = run.id("failing");
    run.update::<FailingBox>(failing, |_| {});
    run.try_pump().map(|_| ())
}

/// A reveal of `rows` that shows the fraction `shown`.
fn reveal(rows: Range<usize>, shown: f64) -> TreeReveal {
    let progress: Rc<dyn Animation<f64>> = Rc::new(ConstantAnimation::new(shown));
    TreeReveal::new(rows, progress)
}

/// Takes what `asked` holds, sorted.
fn take(asked: &Asked) -> Vec<usize> {
    let mut asked = std::mem::take(&mut *asked.borrow_mut());
    asked.sort_unstable();
    asked
}

/// A row at depth `d` lies `10 d` from the leading edge across the axis and is laid out in the
/// 300 px less that: its offset, its size, the rectangle `transform_to` reports for it and its
/// hit area all include the inset. A row deeper than the sliver is wide is laid out at no width
/// at the trailing edge, never past it. A new indentation moves the rows; a negative or
/// non-finite one is refused; a pinned row outside the band is set in like any other.
pub(super) fn harness_tree_sliver_indents_a_row_by_its_depth() {
    let rows = Tree::new(vec![(0, 50.0), (1, 50.0), (2, 50.0), (40, 50.0)]).revision();
    let run = frame(scrolled(0.0, tree_sliver(rows, 10.0, &[0, 1, 2, 3])));
    let root = root(&run);
    for depth in 0..3_u32 {
        let label = LABELS[depth as usize];
        let inset = 10.0 * f64::from(depth);
        let top = 50.0 * f64::from(depth);
        assert_eq!(in_window(&run, label), Offset::new(inset, top), "{label}");
        assert_eq!(
            run.box_geometry(run.id(label)),
            Size::new(300.0 - inset, 50.0),
            "{label} is laid out in what its inset leaves"
        );
        let transform = run
            .owner()
            .transform_to(run.id(label), root)
            .expect("the row is under the root");
        let origin = transform.transform_point(0.0, 0.0);
        assert_eq!(
            origin,
            (inset, top),
            "{label}: transform_to includes the inset"
        );
        assert!(
            hits(&run, label, inset + 1.0, top + 25.0),
            "{label} is hit past its inset"
        );
        if depth > 0 {
            assert!(
                !hits(&run, label, inset - 1.0, top + 25.0),
                "{label} is not hit inside its inset"
            );
        }
    }
    assert_eq!(in_window(&run, "row3"), Offset::new(300.0, 150.0));
    assert_eq!(run.box_geometry(run.id("row3")), Size::new(0.0, 50.0));

    let mut run = run;
    update(&mut run, |tree| {
        tree.set_indentation(TreeIndentation::try_new(20.0).expect("a valid indentation"))
    });
    assert_eq!(
        in_window(&run, "row2"),
        Offset::new(40.0, 100.0),
        "a new indentation sets row 2 in by two of its levels"
    );
    for refused in [-1.0, f64::NAN, f64::INFINITY] {
        assert!(
            TreeIndentation::try_new(refused).is_err(),
            "an indentation of {refused} is refused"
        );
    }

    // Row 30, at depth 1, pinned outside the band, is set in by its depth too.
    let rows: Vec<(usize, f64)> = (0..40).map(|row| (usize::from(row == 30), 50.0)).collect();
    let mut run = frame(scrolled(
        0.0,
        tree_sliver(Tree::new(rows).revision(), 10.0, &[30]),
    ));
    update(&mut run, |tree| tree.set_pinned(&[30]));
    assert_eq!(
        in_window(&run, "row0").dx,
        10.0,
        "the pinned row is set in by its depth"
    );
}

/// Under a cross axis that runs right to left a row is set in from the right: it starts at the
/// left edge and ends its inset short of the right one.
pub(super) fn harness_tree_sliver_indents_from_the_right_in_rtl() {
    let rows = Tree::new(vec![(0, 50.0), (1, 50.0), (2, 50.0)]).revision();
    let run = frame(viewport(
        AxisDirection::RightToLeft,
        0.0,
        vec![tree_sliver(rows, 10.0, &[0, 1, 2])],
    ));
    for (depth, label) in LABELS.iter().take(3).enumerate() {
        let inset = 10.0 * depth as f64;
        assert_eq!(
            in_window(&run, label),
            Offset::new(0.0, 50.0 * depth as f64)
        );
        assert_eq!(
            run.box_geometry(run.id(label)),
            Size::new(300.0 - inset, 50.0)
        );
        assert!(
            !hits(&run, label, 300.0 - inset + 1.0, 50.0 * depth as f64 + 25.0),
            "{label} is not hit inside its inset on the right"
        );
        assert!(
            hits(&run, label, 1.0, 50.0 * depth as f64 + 25.0),
            "{label}"
        );
    }
}

/// After a 100 px box and scrolled by 700, more than the 400 px window, the tree's own scroll
/// offset is 600: row 12 starts there and is painted at the window's top, row 13 50 below it,
/// set in by its depth.
pub(super) fn harness_tree_sliver_paints_a_row_at_its_offset_minus_the_scroll_offset() {
    let rows: Vec<(usize, f64)> = (0..40).map(|row| (row % 2, 50.0)).collect();
    let header = sliver_node(RenderSliverToBoxAdapter::new())
        .child(box_node(RenderColoredBox::red(300.0, 100.0)));
    let run = frame(viewport(
        AxisDirection::LeftToRight,
        700.0,
        vec![
            header,
            tree_sliver(Tree::new(rows).revision(), 10.0, &[12, 13, 14]),
        ],
    ));
    assert_eq!(tree_scroll_offset(&run), 600.0);
    assert_eq!(in_window(&run, "row0"), Offset::new(0.0, 0.0));
    assert_eq!(in_window(&run, "row1"), Offset::new(10.0, 50.0));
    assert_eq!(in_window(&run, "row2"), Offset::new(0.0, 100.0));
}

/// Rows A, a1, a2, B, each 50 px, with the block a1..a2 under A half revealed: the block's own
/// extent is 100, so it hides 50 and slides up by that. Its clip starts at A's trailing edge,
/// 50, and is 50 long; a1 lies under A and is cut away whole, a2 shows in the clip, B follows
/// the block's edge at 100. The same holds when the parent is row 1, and along a horizontal axis,
/// where the clip runs across the window.
pub(super) fn harness_tree_sliver_reveal_clip_starts_at_the_parent_rows_trailing_edge() {
    for lead in [0_usize, 1] {
        let mut rows = vec![(0, 50.0); lead];
        rows.extend([(0, 50.0), (1, 50.0), (1, 50.0), (0, 50.0)]);
        let parent = lead;
        let seeded: Vec<usize> = (0..rows.len()).collect();
        let mut run = frame(scrolled(
            0.0,
            tree_sliver(Tree::new(rows).revision(), 10.0, &seeded),
        ));
        update(&mut run, |tree| {
            tree.set_reveals(&[reveal(parent + 1..parent + 3, 0.5)])
        });
        let edge = 50.0 * (parent as f64 + 1.0);
        let clip = Rect::from_ltwh(0.0, edge, 300.0, 50.0);
        assert!(
            !publishes(&run, parent + 1),
            "lead {lead}: the first row lies under the parent, cut away whole"
        );
        assert_eq!(
            clip_of(&run, parent + 2),
            Some(clip),
            "lead {lead}: the second row's clip"
        );
        assert_eq!(
            clip_of(&run, parent),
            None,
            "lead {lead}: the parent is not clipped"
        );
        assert_eq!(
            in_window(&run, LABELS[parent + 2]).dy,
            edge,
            "lead {lead}: the second row slid up by half the block"
        );
        assert_eq!(
            in_window(&run, LABELS[parent + 3]).dy,
            edge + 50.0,
            "lead {lead}: the row after the block follows its edge"
        );
        assert_eq!(
            run.sliver_geometry(run.id("tree")).scroll_extent,
            50.0 * (lead as f64 + 3.0),
            "lead {lead}: the block takes half its extent"
        );
    }

    // Along a horizontal main axis the clip is the block's uncovered 50 across, from A's
    // trailing edge, and the window's 400 down; a2 is set in down the cross axis.
    let rows = vec![(0, 50.0), (1, 50.0), (1, 50.0), (0, 50.0)];
    let mut run = frame(along(
        AxisDirection::LeftToRight,
        AxisDirection::TopToBottom,
        0.0,
        vec![tree_sliver(Tree::new(rows).revision(), 10.0, &[0, 1, 2, 3])],
    ));
    update(&mut run, |tree| tree.set_reveals(&[reveal(1..3, 0.5)]));
    assert_eq!(
        clip_of(&run, 2),
        Some(Rect::from_ltwh(50.0, 0.0, 50.0, 400.0)),
        "horizontal: the second row's clip"
    );
    assert_eq!(in_window(&run, "row2"), Offset::new(50.0, 10.0));
}

/// The same half-revealed block scrolled by 30: its clip moves up with the rows to 20..70 in
/// the tree's paint coordinates.
pub(super) fn harness_tree_sliver_reveal_clip_holds_under_a_scroll_offset() {
    let rows = vec![(0, 50.0), (1, 50.0), (1, 50.0), (0, 50.0), (0, 400.0)];
    let mut run = frame(scrolled(
        30.0,
        tree_sliver(Tree::new(rows).revision(), 10.0, &[0, 1, 2, 3]),
    ));
    update(&mut run, |tree| tree.set_reveals(&[reveal(1..3, 0.5)]));
    assert_eq!(
        tree_scroll_offset(&run),
        30.0,
        "precondition: scrolled by 30"
    );
    assert_eq!(
        clip_of(&run, 2),
        Some(Rect::from_ltwh(0.0, 20.0, 300.0, 50.0))
    );
    assert_eq!(in_window(&run, "row2").dy, 20.0);
}

/// A quarter-revealed block of two 50 px rows hides 75: a1 lies at -25..25 and a2 at 25..75,
/// cut to 50..75. A tap on a1's rectangle reaches A, never a1, and a1 is not published; a tap
/// inside the clip reaches a2, and one below it reaches B. Paint draws a2 under that clip and
/// a1 not at all.
pub(super) fn harness_tree_sliver_a_row_under_the_reveal_clip_takes_no_hit() {
    let rows = vec![(0, 50.0), (1, 50.0), (1, 50.0), (0, 50.0)];
    let mut run = frame(scrolled(
        0.0,
        tree_sliver(Tree::new(rows).revision(), 0.0, &[0, 1, 2, 3]),
    ));
    update(&mut run, |tree| tree.set_reveals(&[reveal(1..3, 0.25)]));
    assert_eq!(
        in_window(&run, "row1").dy,
        -25.0,
        "precondition: a1 slid under A"
    );
    assert!(!hits(&run, "row1", 150.0, 10.0), "a1 is cut away whole");
    assert!(hits(&run, "row0", 150.0, 10.0));
    assert!(!publishes(&run, 1), "a1 is not published");
    assert!(publishes(&run, 2));
    assert!(hits(&run, "row2", 150.0, 60.0), "a2 inside the clip");
    assert!(!hits(&run, "row2", 150.0, 40.0), "a2 above the clip");
    assert!(hits(&run, "row3", 150.0, 80.0), "B below the block");

    // Paint cuts the same: a1 is not drawn, and a2, drawn from 25 to 75, is the one picture
    // under a clip layer of the block's uncovered 50..75, between A's picture and B's.
    let drawn: Vec<Rect> = run
        .draw_list()
        .rects()
        .into_iter()
        .map(|(rect, _)| rect)
        .collect();
    assert_eq!(
        drawn,
        vec![
            Rect::from_ltwh(0.0, 0.0, 300.0, 50.0),
            Rect::from_ltwh(0.0, 25.0, 300.0, 50.0),
            Rect::from_ltwh(0.0, 75.0, 300.0, 50.0),
        ],
        "A, a2 and B are drawn, a1 is not"
    );
    assert_eq!(
        run.layer_tree().map_or_default(inspect::clip_rects),
        vec![Rect::from_ltwh(0.0, 50.0, 300.0, 25.0)],
        "one clip, the block's uncovered part"
    );
    assert_eq!(
        run.structure(),
        vec!["Offset", "Picture", "ClipRect", "Picture", "Picture"],
        "a2 alone is drawn under the clip"
    );
}

/// Rows A, a, x, y, b, B, each 50 px; the block of a's children x..y half revealed inside the
/// half-revealed block a..b. The inner block hides 50 and uncovers 25..75; the outer one's
/// content is 150, so it hides 75 and uncovers 50..125. y is cut by both, to 50..75; b by the
/// outer one alone, to 50..125; x lies wholly outside the intersection. A reveal that crosses
/// another's edge is left out.
pub(super) fn harness_tree_sliver_a_nested_reveal_is_clipped_by_both_blocks() {
    let rows = vec![
        (0, 50.0),
        (1, 50.0),
        (2, 50.0),
        (2, 50.0),
        (1, 50.0),
        (0, 50.0),
    ];
    let mut run = frame(scrolled(
        0.0,
        tree_sliver(Tree::new(rows).revision(), 0.0, &[0, 1, 2, 3, 4, 5]),
    ));
    update(&mut run, |tree| {
        tree.set_reveals(&[reveal(2..4, 0.5), reveal(1..5, 0.5)])
    });
    assert_eq!(
        clip_of(&run, 3),
        Some(Rect::from_ltwh(0.0, 50.0, 300.0, 25.0))
    );
    assert_eq!(
        clip_of(&run, 4),
        Some(Rect::from_ltwh(0.0, 50.0, 300.0, 75.0))
    );
    assert!(!publishes(&run, 2), "x lies outside the intersection");
    assert_eq!(in_window(&run, "row3").dy, 25.0);
    assert_eq!(in_window(&run, "row4").dy, 75.0);
    assert_eq!(in_window(&run, "row5").dy, 125.0);
    assert_eq!(run.sliver_geometry(run.id("tree")).scroll_extent, 175.0);

    // A reveal of y..B crosses the edge of a..b without nesting in it, so it is left out and
    // its rows are laid out as the other two blocks put them.
    update(&mut run, |tree| {
        tree.set_reveals(&[reveal(2..4, 0.5), reveal(1..5, 0.5), reveal(3..6, 0.5)])
    });
    assert_eq!(in_window(&run, "row5").dy, 125.0, "B is not moved");
    assert_eq!(run.sliver_geometry(run.id("tree")).scroll_extent, 175.0);
}

/// 10,000 rows are each asked once; expanding row 10 inserts five rows after it, and the next
/// layout asks those five and nothing else: every other row keeps its stored extent.
pub(super) fn harness_tree_sliver_a_toggle_asks_only_for_the_rows_it_adds() {
    let mut tree = Tree::flat(10_000, 20.0);
    let asked = tree.asked();
    let mut run = frame(scrolled(0.0, tree_sliver(tree.revision(), 10.0, &[])));
    assert_eq!(take(&asked), (0..10_000).collect::<Vec<usize>>());
    tree.edit(11, 0, vec![(1, 30.0); 5]);
    let revision = tree.revision();
    update(&mut run, |sliver| sliver.set_rows(revision));
    assert_eq!(take(&asked), (11..16).collect::<Vec<usize>>());
    assert_eq!(
        read(&run, |sliver| sliver.row_offset(20)),
        Some(20.0 * 15.0 + 150.0)
    );
    assert_eq!(read(&run, RenderTreeSliver::row_count), 10_005);
}

/// Two edits made before one hand-over are spliced in the order they were made: an insert at 3,
/// then a removal at 1. In the other order the stored extent of the row at index 2 would be 40.
/// An edit whose removal runs past the rows is clamped to them.
pub(super) fn harness_tree_sliver_two_toggles_in_one_update_apply_in_order() {
    let mut tree = Tree::new(vec![(0, 10.0), (0, 20.0), (0, 30.0), (0, 40.0), (0, 50.0)]);
    let asked = tree.asked();
    let mut run = frame(scrolled(0.0, tree_sliver(tree.revision(), 0.0, &[])));
    let _ = take(&asked);
    tree.edit(3, 0, vec![(1, 5.0), (1, 5.0)]);
    tree.edit(1, 1, Vec::new());
    let revision = tree.revision();
    update(&mut run, |sliver| sliver.set_rows(revision));
    assert_eq!(
        take(&asked),
        vec![2, 3],
        "only the inserted rows, at their final indices"
    );
    let offsets: Vec<Option<f64>> = (0..6)
        .map(|row| read(&run, |sliver| sliver.row_offset(row)))
        .collect();
    assert_eq!(
        offsets,
        [0.0, 10.0, 40.0, 45.0, 50.0, 90.0].map(Some).to_vec()
    );

    // An edit that names more removed rows than run from its start removes every one of them,
    // as the index clamps it: the index and the anchor apply it without a reset. Scrolled to
    // 350, row 7 at the top is removed and the point lands on the tree's new end, at 300.
    for (scroll, kept) in [(0.0, 0.0), (350.0, 300.0)] {
        let mut tree = Tree::flat(10, 50.0);
        let asked = tree.asked();
        let mut run = frame(viewport(
            AxisDirection::LeftToRight,
            scroll,
            vec![
                tree_sliver(tree.revision(), 0.0, &[]),
                sliver_node(RenderSliverToBoxAdapter::new())
                    .child(box_node(RenderColoredBox::red(300.0, 1_000.0))),
            ],
        ));
        let _ = take(&asked);
        tree.remove_logged_as(6, 4, usize::MAX);
        let revision = tree.revision();
        update(&mut run, |sliver| sliver.set_rows(revision));
        assert_eq!(take(&asked), Vec::<usize>::new(), "{scroll}: no reset");
        assert_eq!(read(&run, RenderTreeSliver::row_count), 6);
        assert_eq!(run.sliver_geometry(run.id("tree")).scroll_extent, 300.0);
        assert_eq!(
            tree_scroll_offset(&run),
            kept,
            "{scroll}: where the point lands"
        );
    }
}

/// A roster that keeps its two latest edits is edited three times before a hand-over: the
/// revision cannot name the edits since the one the index applied, so the index is reset and
/// every row asked again, as it is for a revision whose edits do not add up to its rows.
pub(super) fn harness_tree_sliver_an_outrun_edit_log_resets_the_index() {
    let mut tree = Tree::flat(6, 50.0).logging(2);
    let asked = tree.asked();
    let mut run = frame(scrolled(0.0, tree_sliver(tree.revision(), 0.0, &[])));
    let _ = take(&asked);
    tree.edit(1, 0, vec![(1, 50.0)]);
    tree.edit(1, 0, vec![(1, 50.0)]);
    tree.edit(1, 0, vec![(1, 50.0)]);
    let revision = tree.revision();
    update(&mut run, |sliver| sliver.set_rows(revision));
    assert_eq!(take(&asked), (0..9).collect::<Vec<usize>>());

    // A revision whose edits do not add up to its rows resets the index in the same way.
    let mut tree = Tree::flat(6, 50.0);
    let asked = tree.asked();
    let mut run = frame(scrolled(0.0, tree_sliver(tree.revision(), 0.0, &[])));
    let _ = take(&asked);
    tree.log_without_editing(RosterEdit::new(1, 0, 1));
    let revision = tree.revision();
    update(&mut run, |sliver| sliver.set_rows(revision));
    assert_eq!(take(&asked), (0..6).collect::<Vec<usize>>());
    assert_eq!(run.sliver_geometry(run.id("tree")).scroll_extent, 300.0);
}

/// Scrolled to 1000 over 50 px rows, row 20 is at the top; four rows inserted at row 5, every
/// visible row already asked, move it down by 200, and the edit's correction moves the scroll
/// offset with it. A block inserted unrevealed moves nothing; revealed by half, it moves the
/// offset by half its extent. A removal that takes the top row, a jump in the frame of an edit,
/// an insert at the sliver's start, a pass the viewport lays out over a failed sliver,
/// and a viewport scrolled past the tree are the cases below.
pub(super) fn harness_tree_sliver_a_toggle_above_the_viewport_keeps_the_top_row_in_place() {
    let mut tree = Tree::flat(100, 50.0);
    let asked = tree.asked();
    let mut run = frame(scrolled(1_000.0, tree_sliver(tree.revision(), 0.0, &[])));
    assert_eq!(
        tree_scroll_offset(&run),
        1_000.0,
        "precondition: row 20 at the top"
    );
    let _ = take(&asked);
    tree.edit(5, 0, vec![(1, 50.0); 4]);
    let revision = tree.revision();
    update(&mut run, |sliver| sliver.set_rows(revision));
    assert_eq!(
        take(&asked),
        vec![5, 6, 7, 8],
        "precondition: only the inserted rows asked"
    );
    assert_eq!(
        tree_scroll_offset(&run),
        1_200.0,
        "row 20, now 24, is still at the top"
    );

    tree.edit(10, 0, vec![(1, 50.0); 2]);
    let revision = tree.revision();
    update(&mut run, |sliver| {
        sliver.set_rows(revision) | sliver.set_reveals(&[reveal(10..12, 0.0)])
    });
    assert_eq!(
        tree_scroll_offset(&run),
        1_200.0,
        "an unrevealed block moves nothing"
    );
    update(&mut run, |sliver| {
        sliver.set_reveals(&[reveal(10..12, 0.5)])
    });
    assert_eq!(tree_scroll_offset(&run), 1_250.0, "half the block's 100");

    // A removal that takes the top row lands the viewport's leading edge on the row now at the
    // edit, however far into the removed row it stood: rows 18 to 21 removed under a top at
    // row 20, row 22, now 18, starts at 900 and is put at the top.
    for scrolled_to in [1_000.0, 1_025.0] {
        let mut tree = Tree::flat(100, 50.0);
        let mut run = frame(scrolled(
            scrolled_to,
            tree_sliver(tree.revision(), 0.0, &[]),
        ));
        tree.edit(18, 4, Vec::new());
        let revision = tree.revision();
        update(&mut run, |sliver| sliver.set_rows(revision));
        assert_eq!(
            tree_scroll_offset(&run),
            900.0,
            "the row after the removal, from {scrolled_to}"
        );
    }

    // An offset names a row of the rows as they were last laid out. A jump to 2,000 in the frame
    // of the edit names row 40, which the four rows inserted above it moved by 200; a jump to
    // 100 names row 2, above the edit, which did not move.
    for (jump, lands) in [(2_000.0, 2_200.0), (100.0, 100.0)] {
        let mut tree = Tree::flat(100, 50.0);
        let mut run = frame(scrolled(1_000.0, tree_sliver(tree.revision(), 0.0, &[])));
        tree.edit(5, 0, vec![(1, 50.0); 4]);
        let revision = tree.revision();
        let id = run.id("tree");
        run.update::<RenderTreeSliver>(id, |sliver| {
            let _impact = sliver.set_rows(revision);
        });
        scroll_to(&mut run, jump);
        assert_eq!(
            tree_scroll_offset(&run),
            lands,
            "a jump to {jump}: the row it named is at the top"
        );
    }

    // At the sliver's start nothing is kept in place: rows inserted at the top show.
    let mut tree = Tree::flat(20, 50.0);
    let mut run = frame(scrolled(0.0, tree_sliver(tree.revision(), 0.0, &[])));
    tree.edit(0, 0, vec![(0, 50.0); 2]);
    let revision = tree.revision();
    update(&mut run, |sliver| sliver.set_rows(revision));
    assert_eq!(tree_scroll_offset(&run), 0.0, "the inserted rows show");

    // A pass the viewport lays out over a failed sliver above the tree applies the edit's
    // correction and keeps it, though it publishes no dimensions: the tree returns a correction
    // once, and the next frame finds the row where the correction put it.
    let failure = Rc::new(Cell::new(Failure::None));
    let mut tree = Tree::flat(100, 50.0);
    let mut run = frame(viewport(
        AxisDirection::LeftToRight,
        1_050.0,
        vec![
            failing_adapter(&failure),
            tree_sliver(tree.revision(), 0.0, &[]),
        ],
    ));
    fail(&mut run, &failure, Failure::Unrecoverable).expect("a stand-in fails no frame");
    // A layout after the failure serves the header the 50 px it last took.
    scroll_to(&mut run, 1_100.0);
    let stopped_at = tree_scroll_offset(&run);
    let tree_id = run.id("tree");
    for (inserted, moved) in [(4, 200.0), (2, 300.0)] {
        tree.edit(5, 0, vec![(1, 50.0); inserted]);
        let revision = tree.revision();
        update(&mut run, |sliver| sliver.set_rows(revision));
        for when in ["the pass that returned it", "the next frame"] {
            assert_eq!(
                tree_scroll_offset(&run),
                stopped_at + moved,
                "a pass over a failed sliver, {when}: the top row stays after {inserted} rows"
            );
            assert_eq!(
                run.sliver_geometry(tree_id).scroll_offset_correction,
                None,
                "a pass over a failed sliver, {when}: the correction is returned once"
            );
            update(&mut run, |_| RenderUpdateImpact::NONE);
        }
    }

    // Scrolled past the tree's 1,000 into a sliver after it, 200 below its top: four rows
    // removed from the tree shorten it by 200, and the correction keeps the sliver after it
    // where it was.
    let mut tree = Tree::flat(20, 50.0);
    let after = sliver_node(RenderSliverToBoxAdapter::new())
        .child(box_node(RenderColoredBox::red(300.0, 1_000.0)).label("after"));
    let mut run = frame(viewport(
        AxisDirection::LeftToRight,
        1_200.0,
        vec![tree_sliver(tree.revision(), 0.0, &[]), after],
    ));
    assert_eq!(
        in_window(&run, "after").dy,
        -200.0,
        "past the end: precondition"
    );
    tree.edit(0, 4, Vec::new());
    let revision = tree.revision();
    update(&mut run, |sliver| sliver.set_rows(revision));
    assert_eq!(
        in_window(&run, "after").dy,
        -200.0,
        "past the end: the sliver after the tree stays"
    );
}

/// The revision held, handed over again in another handle, and the reveals held, handed over
/// again, are no change.
pub(super) fn harness_tree_sliver_the_revision_and_reveals_it_holds_are_no_change() {
    let held = Tree::flat(5, 50.0);
    let block = reveal(1..3, 0.5);
    let mut run = frame(scrolled(0.0, tree_sliver(held.revision(), 0.0, &[])));
    update(&mut run, |sliver| {
        sliver.set_reveals(std::slice::from_ref(&block))
    });
    let id = run.id("tree");
    let mut impacts = Vec::new();
    run.update::<RenderTreeSliver>(id, |sliver| {
        impacts.push(sliver.set_rows(held.revision()));
        impacts.push(sliver.set_reveals(std::slice::from_ref(&block)));
    });
    assert_eq!(impacts, vec![RenderUpdateImpact::NONE; 2]);
}

/// Two rosters whose revisions carry the same edit number: the second handed over resets the
/// index, though its edit number is the one applied, and every one of its rows is asked; the
/// point the viewport showed among the old rows is forgotten.
pub(super) fn harness_tree_sliver_a_replaced_roster_with_the_same_edit_number_resets_the_index() {
    let first = Tree::flat(5, 50.0);
    let second = Tree::flat(5, 80.0);
    let asked = second.asked();
    let mut run = frame(scrolled(0.0, tree_sliver(first.revision(), 0.0, &[])));
    let revision = second.revision();
    assert_eq!(
        revision.revision().edit(),
        first.revision().revision().edit(),
        "precondition: the same edit number"
    );
    update(&mut run, |sliver| sliver.set_rows(revision));
    assert_eq!(take(&asked), (0..5).collect::<Vec<usize>>());
    assert_eq!(run.sliver_geometry(run.id("tree")).scroll_extent, 400.0);

    // Nothing the viewport showed among the old rows is kept: scrolled by 100 over 50 px rows,
    // a roster of 80 px rows lays out at the same offset.
    let first = Tree::flat(20, 50.0);
    let second = Tree::flat(20, 80.0);
    let mut run = frame(scrolled(100.0, tree_sliver(first.revision(), 0.0, &[])));
    let revision = second.revision();
    update(&mut run, |sliver| sliver.set_rows(revision));
    assert_eq!(tree_scroll_offset(&run), 100.0);
}

/// An item count that differs from the revision changes nothing: 999 or 2 handed to a tree of
/// eight rows, of which rows 0 and 1 are built, leaves the index its eight rows and their scroll
/// extent, and the band keeps asking for the rows not built yet. The revision is the count's one
/// source.
pub(super) fn harness_tree_sliver_ignores_an_item_count_that_differs_from_its_revision() {
    for count in [999, 2] {
        let mut run = frame(scrolled(
            0.0,
            tree_sliver(Tree::flat(8, 50.0).revision(), 0.0, &[0, 1]),
        ));
        assert_eq!(
            requested(&mut run),
            (2..8).collect::<Vec<usize>>(),
            "{count}: precondition, the rows not built are asked for"
        );
        let mut impact = None;
        update(&mut run, |sliver| {
            let set = sliver.set_item_count(count);
            impact = Some(set);
            set
        });
        run.pump();
        assert_eq!(impact, Some(RenderUpdateImpact::NONE), "{count}");
        assert_eq!(read(&run, RenderTreeSliver::row_count), 8, "{count}");
        assert_eq!(
            run.sliver_geometry(run.id("tree")).scroll_extent,
            400.0,
            "{count}"
        );
        assert_eq!(
            requested(&mut run),
            (2..8).collect::<Vec<usize>>(),
            "{count}: the rows not built are still asked for"
        );
    }
}

/// 20,000 rows above the eager limit, the first hundred 50 px and the rest 100, are estimated
/// at 50 until a walk asks them. A tree mounted at 50,000 has shown nothing, so it lays out
/// there. A tree shown at its start and then scrolled to 50,000 names the row the estimate puts
/// there; the walk asks the rows around it at 100, which moves it, and the layout's correction
/// puts it back where the scroll put it. With a block of rows 10 to 19 half revealed above it, a
/// row's place is its offset in the index less what the block hides: the correction is taken on
/// the rows as laid out, not in the index.
pub(super) fn harness_tree_sliver_keeps_the_top_row_in_place_when_rows_above_are_first_asked() {
    for (reveals, shown) in [(Vec::new(), 1.0), (vec![reveal(10..20, 0.5)], 0.5)] {
        // Where row `row`, past the block, lies in the sliver.
        let place = |run: &FrameRun, row: usize| {
            let at =
                |row| read(run, |sliver| sliver.row_offset(row)).expect("the row is in the tree");
            at(row) - (1.0 - shown) * (at(20) - at(10))
        };
        let mounted = |pixels: f64| {
            let rows: Vec<(usize, f64)> = (0..20_000_usize)
                .map(|row| (0, if row < 100 { 50.0 } else { 100.0 }))
                .collect();
            let mut sliver =
                RenderTreeSliver::new(Tree::new(rows).revision(), TreeIndentation::NONE);
            let _impact = sliver.set_reveals(&reveals);
            frame(scrolled(pixels, sliver_node(sliver).label("tree")))
        };
        assert_eq!(
            tree_scroll_offset(&mounted(50_000.0)),
            50_000.0,
            "shown {shown}: a tree mounted at an offset lays out there"
        );

        let mut run = mounted(0.0);
        let top = (20..20_000_usize)
            .find(|&row| place(&run, row + 1) > 50_000.0)
            .expect("a row lies at 50,000");
        let above = 50_000.0 - place(&run, top);
        scroll_to(&mut run, 50_000.0);
        assert!(
            place(&run, top) > 60_000.0,
            "shown {shown}: precondition, the walk's answers moved row {top}"
        );
        let drift = tree_scroll_offset(&run) - place(&run, top) - above;
        assert!(
            drift.abs() < 1e-6,
            "shown {shown}: row {top} is as far above the top as the scroll put it, off by {drift}"
        );
    }
}

/// Row 0's block of rows 1 to 20, 50 px each, is hidden whole, so rows 21 on lie from 50 on: the
/// walk builds the rows the window shows, 21 to 27, though the index puts them past it.
pub(super) fn harness_tree_sliver_builds_the_rows_a_hidden_block_brings_into_view() {
    let mut run = frame(scrolled(
        0.0,
        tree_sliver(Tree::flat(60, 50.0).revision(), 0.0, &[]),
    ));
    update(&mut run, |sliver| sliver.set_reveals(&[reveal(1..21, 0.0)]));
    let rows = requested(&mut run);
    for row in 21..=27 {
        assert!(rows.contains(&row), "row {row} is requested: {rows:?}");
    }
    assert_eq!(run.sliver_geometry(run.id("tree")).scroll_extent, 2_000.0);
}

/// Rows whose extent is a tenth of the cross-axis extent are asked again when it changes: five
/// rows take 150 in a 300 px window and 100 once it is 200 wide. Rows of a fixed extent keep
/// their answers across a resize.
pub(super) fn harness_tree_sliver_asks_every_row_again_when_the_dimensions_its_rows_read_change() {
    let tree = Tree::flat(5, 0.0).reading_the_cross_extent();
    let asked = tree.asked();
    let mut run = frame(scrolled(0.0, tree_sliver(tree.revision(), 0.0, &[])));
    assert_eq!(run.sliver_geometry(run.id("tree")).scroll_extent, 150.0);
    let _ = take(&asked);
    resize(&mut run, Size::new(200.0, 400.0));
    assert_eq!(take(&asked), (0..5).collect::<Vec<usize>>());
    assert_eq!(run.sliver_geometry(run.id("tree")).scroll_extent, 100.0);

    // Rows of a fixed extent read no dimensions: a resize keeps every answer and asks nothing.
    let tree = Tree::flat(5, 30.0);
    let asked = tree.asked();
    let mut run = frame(scrolled(0.0, tree_sliver(tree.revision(), 0.0, &[])));
    let _ = take(&asked);
    resize(&mut run, Size::new(200.0, 400.0));
    assert_eq!(
        take(&asked),
        Vec::<usize>::new(),
        "fixed rows keep their answers"
    );
    assert_eq!(run.sliver_geometry(run.id("tree")).scroll_extent, 150.0);
}

/// An answer that is NaN, infinite or negative fails the tree's layout, below the eager limit
/// and above it, and no geometry of it is published; a tree whose next revision inserts a row
/// that refuses keeps the geometry it last committed. Once the row answers, the next layout
/// asks it and lays every row out.
pub(super) fn harness_tree_sliver_refuses_a_non_finite_extent() {
    for refused in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -1.0] {
        for count in [5, EAGER_EXTENT_LIMIT + 1] {
            let tree = Tree::flat(count, 50.0);
            tree.refusing().set(Some((2, refused)));
            let (run, log) =
                reported(|| frame(scrolled(0.0, tree_sliver(tree.revision(), 0.0, &[]))));
            assert_refused_extent(&log, "RenderTreeSliver", 2, refused, "mounted");
            let tree_id = run.id("tree");
            assert!(
                run.owner().is_layout_poisoned(tree_id),
                "{refused} in {count} rows: the layout fails"
            );
            assert_eq!(
                run.try_sliver_geometry(tree_id),
                None,
                "{refused} in {count} rows: no geometry is published"
            );
        }

        let mut tree = Tree::flat(5, 50.0);
        let refusing = tree.refusing();
        let mut run = frame(scrolled(0.0, tree_sliver(tree.revision(), 0.0, &[])));
        let tree_id = run.id("tree");
        let committed = run.sliver_geometry(tree_id);
        refusing.set(Some((2, refused)));
        tree.edit(2, 0, vec![(1, 50.0)]);
        let revision = tree.revision();
        let ((), log) = reported(|| update(&mut run, |sliver| sliver.set_rows(revision)));
        assert_refused_extent(&log, "RenderTreeSliver", 2, refused, "an inserted row");
        assert!(
            run.owner().is_layout_poisoned(tree_id),
            "{refused}: the inserted row's refusal fails the layout"
        );
        assert_eq!(
            run.sliver_geometry(tree_id),
            committed,
            "{refused}: no geometry of the refused answer is published"
        );
        refusing.set(None);
        update(&mut run, |_| RenderUpdateImpact::NONE);
        assert!(
            !run.owner().is_layout_poisoned(tree_id),
            "{refused}: lifted"
        );
        assert_eq!(run.sliver_geometry(tree_id).scroll_extent, 300.0);
    }
}

/// A pinned row outside the band of a tree above the eager limit is laid out at its own extent,
/// asked once, never at the estimate: row 5,000 answers 80 among rows of 50.
pub(super) fn harness_tree_sliver_lays_a_pinned_row_out_at_its_own_extent() {
    let mut rows = vec![(0, 50.0); EAGER_EXTENT_LIMIT + 1];
    rows[5_000] = (0, 80.0);
    let tree = Tree::new(rows);
    let asked = tree.asked();
    let mut run = frame(scrolled(0.0, tree_sliver(tree.revision(), 0.0, &[5_000])));
    update(&mut run, |sliver| sliver.set_pinned(&[5_000]));
    assert_eq!(run.box_geometry(run.id("row0")), Size::new(300.0, 80.0));
    let times = |asked: Vec<usize>| asked.into_iter().filter(|row| *row == 5_000).count();
    assert_eq!(
        times(take(&asked)),
        1,
        "asked once by the layout that pinned it"
    );
    update(&mut run, |sliver| {
        sliver.set_indentation(TreeIndentation::try_new(4.0).expect("a valid indentation"))
    });
    assert_eq!(
        times(take(&asked)),
        0,
        "held, and not asked by the next layout"
    );
    assert_eq!(run.box_geometry(run.id("row0")).height, 80.0);
}

/// A layout that fails part-way keeps the point it took before it changed anything, and the
/// next layout returns what the stored answers moved it. 20,000 rows of 50 px jump to 300,000,
/// row 6,000 on top by the estimate; rows 5,995 to 5,999 answer 100 (250 above row 6,000) and
/// rows 6,001 to 6,010 answer 25, so the band's mean stays 50. The layout fails in its walk,
/// where row 6,011 refuses or its extent panics, or after it, where row 15,000, pinned outside
/// the band, refuses. Laid out again once the row answers, row 6,000 is on top.
pub(super) fn harness_tree_sliver_a_walk_that_fails_owes_what_its_answers_moved() {
    for failure in [
        "a refusal in the walk",
        "a panic in the walk",
        "a refusal after it",
    ] {
        let rows: Vec<(usize, f64)> = (0..20_000_usize)
            .map(|row| match row {
                5_995..=5_999 => (0, 100.0),
                6_001..=6_010 => (0, 25.0),
                _ => (0, 50.0),
            })
            .collect();
        let tree = Tree::new(rows);
        let refusing = tree.refusing();
        let panicking = tree.panicking();
        let mut run = frame(scrolled(0.0, tree_sliver(tree.revision(), 0.0, &[15_000])));
        let tree_id = run.id("tree");
        match failure {
            "a refusal in the walk" => refusing.set(Some((6_011, f64::NAN))),
            "a panic in the walk" => panicking.set(Some(6_011)),
            _ => {
                refusing.set(Some((15_000, f64::NAN)));
                run.update::<RenderTreeSliver>(tree_id, |sliver| {
                    let _impact = sliver.set_pinned(&[15_000]);
                });
            }
        }
        scroll_to(&mut run, 300_000.0);
        assert!(
            run.owner().is_layout_poisoned(tree_id),
            "{failure}: precondition, the layout fails"
        );
        assert_eq!(
            read(&run, |sliver| sliver.row_offset(6_000)),
            Some(300_250.0),
            "{failure}: precondition, the walk stored the answers above row 6,000"
        );
        refusing.set(None);
        panicking.set(None);
        update(&mut run, |_| RenderUpdateImpact::NONE);
        assert!(
            !run.owner().is_layout_poisoned(tree_id),
            "{failure}: precondition, laid out"
        );
        // The correction leaves a fraction, and the viewport stands on the nearest whole pixel.
        let row = read(&run, |sliver| sliver.row_offset(6_000)).expect("a stored offset");
        let from_the_top = row - tree_scroll_offset(&run);
        assert!(
            from_the_top.abs() <= 0.5,
            "{failure}: row 6,000 stays on top, {from_the_top} from it"
        );
    }
}

/// A correction the tree returned is kept whatever becomes of the pass that asked for it. Four
/// rows inserted above row 20, on top at 1,000, return 200 in the pass's first attempt, which
/// the viewport applies; the second attempt, at 1,200, reaches a sliver after the tree whose box
/// fails. A box that serves its stand-in leaves the pass without dimensions, and one that hands
/// its error back fails the frame: the next frame lays the tree out at 1,200 either way, and so
/// does the frame after the box recovers.
pub(super) fn harness_tree_sliver_a_correction_outlives_the_pass_that_asked_for_it() {
    for how in [Failure::Unrecoverable, Failure::Recoverable] {
        let failure = Rc::new(Cell::new(Failure::None));
        let mut tree = Tree::flat(100, 50.0);
        let mut run = frame(viewport(
            AxisDirection::LeftToRight,
            1_000.0,
            vec![
                tree_sliver(tree.revision(), 0.0, &[]),
                failing_adapter(&failure),
            ],
        ));
        tree.edit(5, 0, vec![(1, 50.0); 4]);
        let revision = tree.revision();
        let tree_id = run.id("tree");
        run.update::<RenderTreeSliver>(tree_id, |sliver| {
            let _impact = sliver.set_rows(revision);
        });
        let frame = fail(&mut run, &failure, how);
        assert_eq!(
            frame.is_err(),
            how == Failure::Recoverable,
            "{how:?}: precondition, the frame fails only on an error handed back"
        );
        if how == Failure::Unrecoverable {
            assert!(
                run.owner().is_layout_poisoned(run.id("failing")),
                "{how:?}: precondition, the pass read a stand-in"
            );
            update(&mut run, |_| RenderUpdateImpact::NONE);
            assert_eq!(
                tree_scroll_offset(&run),
                1_200.0,
                "{how:?}: the next frame finds row 24 on top"
            );
        }
        fail(&mut run, &failure, Failure::None).expect("the frame after the box recovers");
        assert_eq!(
            tree_scroll_offset(&run),
            1_200.0,
            "{how:?}: and so does the frame after the box recovers"
        );
        assert_eq!(
            run.sliver_geometry(tree_id).scroll_offset_correction,
            None,
            "{how:?}: nothing is returned twice"
        );
    }
}

/// A change is measured from the row the layout's own offset names, so a frame that also moves
/// the offset keeps that row. Over 50 px rows scrolled to 1,000: four rows inserted at row 5 in
/// a frame that scrolls to 1,030 leave row 20, 30 px in, at 1,230; a block of rows 5 to 14
/// revealed whole, then by half in a frame that scrolls to 1,030, at 780; and four rows inserted
/// while a sliver above the tree grows from 50 to 80, which moves the tree's offset from 1,000
/// to 970 with no scroll, leave row 19 at 1,170.
pub(super) fn harness_tree_sliver_a_change_in_a_frame_that_moves_the_offset_keeps_the_top_row() {
    let mut tree = Tree::flat(100, 50.0);
    let mut run = frame(scrolled(1_000.0, tree_sliver(tree.revision(), 0.0, &[])));
    tree.edit(5, 0, vec![(1, 50.0); 4]);
    let revision = tree.revision();
    let tree_id = run.id("tree");
    run.update::<RenderTreeSliver>(tree_id, |sliver| {
        let _impact = sliver.set_rows(revision);
    });
    scroll_to(&mut run, 1_030.0);
    assert_eq!(tree_scroll_offset(&run), 1_230.0, "an edit and a scroll");

    let tree = Tree::flat(100, 50.0);
    let mut run = frame(scrolled(1_000.0, tree_sliver(tree.revision(), 0.0, &[])));
    update(&mut run, |sliver| sliver.set_reveals(&[reveal(5..15, 1.0)]));
    assert_eq!(
        tree_scroll_offset(&run),
        1_000.0,
        "a reveal tick and a scroll: precondition, a block shown whole moves nothing"
    );
    let tree_id = run.id("tree");
    run.update::<RenderTreeSliver>(tree_id, |sliver| {
        let _impact = sliver.set_reveals(&[reveal(5..15, 0.5)]);
    });
    scroll_to(&mut run, 1_030.0);
    assert_eq!(
        tree_scroll_offset(&run),
        780.0,
        "a reveal tick and a scroll"
    );

    let failure = Rc::new(Cell::new(Failure::None));
    let mut tree = Tree::flat(100, 50.0);
    let mut run = frame(viewport(
        AxisDirection::LeftToRight,
        1_050.0,
        vec![
            failing_adapter(&failure),
            tree_sliver(tree.revision(), 0.0, &[]),
        ],
    ));
    assert_eq!(
        tree_scroll_offset(&run),
        1_000.0,
        "a sliver above that grows: precondition"
    );
    tree.edit(5, 0, vec![(1, 50.0); 4]);
    let revision = tree.revision();
    let tree_id = run.id("tree");
    run.update::<RenderTreeSliver>(tree_id, |sliver| {
        let _impact = sliver.set_rows(revision);
    });
    let above = run.id("failing");
    run.update::<FailingBox>(above, |above| above.size = Size::new(300.0, 80.0));
    run.pump();
    assert_eq!(
        tree_scroll_offset(&run),
        1_170.0,
        "a sliver above that grows"
    );
}

/// A roster that replaces another, or whose edits outran its log, says where the row on top
/// went, and the tree keeps it there. Over 50 px rows scrolled to 1,000, row 20 on top: a
/// roster that holds it as row 24 lays out at 1,200; one whose rows are 60 px, row 20 still row
/// 20, at 1,200; one whose log kept two of three inserts above it, row 23, at 1,150; and one
/// that holds it nowhere shows what 1,000 holds.
pub(super) fn harness_tree_sliver_a_replaced_roster_keeps_the_top_row_it_still_holds() {
    let after_four_at_five = |row: usize| Some(if row < 5 { row } else { row + 4 });
    for (case, second, lands) in [
        (
            "four rows more",
            Tree::flat(104, 50.0).following(after_four_at_five),
            1_200.0,
        ),
        ("rows of 60", Tree::flat(100, 60.0).following(Some), 1_200.0),
        (
            "a row it does not hold",
            Tree::flat(104, 50.0).following(|_| None),
            1_000.0,
        ),
    ] {
        let first = Tree::flat(100, 50.0);
        let mut run = frame(scrolled(1_000.0, tree_sliver(first.revision(), 0.0, &[])));
        let revision = second.revision();
        update(&mut run, |sliver| sliver.set_rows(revision));
        assert_eq!(tree_scroll_offset(&run), lands, "{case}");
    }

    let mut tree = Tree::flat(100, 50.0)
        .logging(2)
        .following(|row| Some(if row < 5 { row } else { row + 3 }));
    let asked = tree.asked();
    let mut run = frame(scrolled(1_000.0, tree_sliver(tree.revision(), 0.0, &[])));
    let _ = take(&asked);
    for _ in 0..3 {
        tree.edit(5, 0, vec![(1, 50.0)]);
    }
    let revision = tree.revision();
    update(&mut run, |sliver| sliver.set_rows(revision));
    assert_eq!(
        take(&asked).len(),
        103,
        "an outrun log: precondition, the index is reset and every row asked"
    );
    assert_eq!(tree_scroll_offset(&run), 1_150.0, "an outrun log");
}

/// A roster that replaces another without saying where its rows went owes nothing of the old
/// rows, also when a layout of the old rows failed and left its point. Row 5 of four rows
/// inserted above the top refuses, so the layout fails with row 20 recorded at 1,000; a roster of
/// 80 px rows then replaces it, and lays out at 1,000 with no correction.
pub(super) fn harness_tree_sliver_a_replaced_roster_owes_nothing_of_the_rows_it_replaced() {
    let mut first = Tree::flat(100, 50.0);
    let refusing = first.refusing();
    let mut run = frame(scrolled(1_000.0, tree_sliver(first.revision(), 0.0, &[])));
    let tree_id = run.id("tree");
    first.edit(5, 0, vec![(1, 50.0); 4]);
    refusing.set(Some((5, f64::NAN)));
    let revision = first.revision();
    update(&mut run, |sliver| sliver.set_rows(revision));
    assert!(
        run.owner().is_layout_poisoned(tree_id),
        "precondition: the layout of the edit fails"
    );
    let second = Tree::flat(100, 80.0).revision();
    update(&mut run, |sliver| sliver.set_rows(second));
    assert!(
        !run.owner().is_layout_poisoned(tree_id),
        "precondition: the new roster lays out"
    );
    assert_eq!(tree_scroll_offset(&run), 1_000.0);
    assert_eq!(run.sliver_geometry(tree_id).scroll_offset_correction, None);

    // A point on the rows' end names no row for the new roster to follow. Twenty rows at 600,
    // row 12 on top: rows 10 to 19 removed and a row inserted at the start that refuses fail
    // the layout with the point on the end of the 11 rows left. The roster that replaces
    // them is asked where no row went, and lays out at 600.
    let mut first = Tree::flat(20, 50.0);
    let refusing = first.refusing();
    let mut run = frame(scrolled(600.0, tree_sliver(first.revision(), 0.0, &[])));
    let tree_id = run.id("tree");
    first.edit(10, 10, Vec::new());
    first.edit(0, 0, vec![(0, 50.0)]);
    refusing.set(Some((0, f64::NAN)));
    let revision = first.revision();
    update(&mut run, |sliver| sliver.set_rows(revision));
    assert!(
        run.owner().is_layout_poisoned(tree_id),
        "the rows' end: precondition, the layout of the edits fails"
    );
    let followed = Asked::default();
    let asked_for = Rc::clone(&followed);
    let second = Tree::flat(40, 50.0)
        .following(move |row| {
            asked_for.borrow_mut().push(row);
            Some(row)
        })
        .revision();
    update(&mut run, |sliver| sliver.set_rows(second));
    assert!(
        !run.owner().is_layout_poisoned(tree_id),
        "the rows' end: precondition, the new roster lays out"
    );
    assert_eq!(take(&followed), Vec::<usize>::new(), "the rows' end");
    assert_eq!(tree_scroll_offset(&run), 600.0, "the rows' end");
}

/// A layout that fails keeps the row it took, and the next layout measures from it while its
/// offset names that row. Four rows inserted at row 5 under a top at 1,000, the first of them
/// refusing, fail the layout with row 20 kept as it lay, from 1,000 to 1,050. Laid out at
/// 1,030 once the row answers, row 20, moved by 200, is 30 px in at 1,230. Laid out at 2,000,
/// which names a row whose place before the edit is not known, the tree shows what 2,000 holds.
pub(super) fn harness_tree_sliver_a_failed_layout_keeps_its_row_while_the_offset_names_it() {
    for (case, scrolled_to, lands) in [
        ("inside the kept row", 1_030.0, 1_230.0),
        ("another row", 2_000.0, 2_000.0),
    ] {
        let mut tree = Tree::flat(100, 50.0);
        let refusing = tree.refusing();
        let mut run = frame(scrolled(1_000.0, tree_sliver(tree.revision(), 0.0, &[])));
        let tree_id = run.id("tree");
        tree.edit(5, 0, vec![(1, 50.0); 4]);
        refusing.set(Some((5, f64::NAN)));
        let revision = tree.revision();
        update(&mut run, |sliver| sliver.set_rows(revision));
        assert!(
            run.owner().is_layout_poisoned(tree_id),
            "{case}: precondition, the layout of the edit fails"
        );
        refusing.set(None);
        scroll_to(&mut run, scrolled_to);
        assert!(
            !run.owner().is_layout_poisoned(tree_id),
            "{case}: precondition, laid out"
        );
        assert_eq!(tree_scroll_offset(&run), lands, "{case}");
        assert_eq!(
            run.sliver_geometry(tree_id).scroll_offset_correction,
            None,
            "{case}: nothing is left owed"
        );
    }

    // The offsets that name a row are those that show it first, which a reveal moves away from
    // where the row starts. Row 2, a block revealed by half, starts at 75 under row 1 and shows
    // from 100 to 125; row 1 shows from 50 to 100. A layout at 110 that fails keeps row 2: once
    // the block is revealed whole, which moves row 2 down by 25, a layout at 110 or at 120 is
    // as far into row 2 as it stood, and one at 90, where row 1 showed first, shows what 90
    // holds.
    for (case, retried_at, lands) in [
        ("the offset the point was taken at", 110.0, 135.0),
        ("inside the part the row showed", 120.0, 145.0),
        ("under the row before it", 90.0, 90.0),
    ] {
        let (mut tree, mut run) = half_revealed_row(110.0);
        fail_an_edit_below(&mut tree, &mut run);
        let tree_id = run.id("tree");
        run.update::<RenderTreeSliver>(tree_id, |sliver| {
            let _impact = sliver.set_reveals(&[reveal(2..3, 1.0)]);
        });
        scroll_to(&mut run, retried_at);
        assert!(
            !run.owner().is_layout_poisoned(tree_id),
            "{case}: precondition, laid out"
        );
        assert_eq!(tree_scroll_offset(&run), lands, "{case}");
    }

    // A layout at 60 that fails keeps row 1, which showed first up to 100, past where row 2
    // starts. A row inserted at the start moves row 1 down by 50, and a layout at 80 is as far
    // into it as it stood.
    let (mut tree, mut run) = half_revealed_row(60.0);
    fail_an_edit_below(&mut tree, &mut run);
    tree.edit(0, 0, vec![(0, 50.0)]);
    let revision = tree.revision();
    let tree_id = run.id("tree");
    run.update::<RenderTreeSliver>(tree_id, |sliver| {
        let _impact = sliver.set_rows(revision) | sliver.set_reveals(&[reveal(3..4, 0.5)]);
    });
    scroll_to(&mut run, 80.0);
    assert!(
        !run.owner().is_layout_poisoned(tree_id),
        "past the next row's start: precondition, laid out"
    );
    assert_eq!(
        tree_scroll_offset(&run),
        130.0,
        "past the next row's start: row 1 is kept"
    );
}

/// Forty 50 px rows whose row 2 is a block revealed by half, laid out at `scrolled_to`.
fn half_revealed_row(scrolled_to: f64) -> (Tree, FrameRun) {
    let tree = Tree::flat(40, 50.0);
    let mut run = frame(scrolled(0.0, tree_sliver(tree.revision(), 0.0, &[])));
    update(&mut run, |sliver| sliver.set_reveals(&[reveal(2..3, 0.5)]));
    scroll_to(&mut run, scrolled_to);
    assert_eq!(tree_scroll_offset(&run), scrolled_to, "precondition");
    (tree, run)
}

/// Inserts a row at row 20 of `tree` that refuses its extent once, so the layout of the edit
/// fails with the point it took kept, and lets the row answer from then on.
fn fail_an_edit_below(tree: &mut Tree, run: &mut FrameRun) {
    let refusing = tree.refusing();
    tree.edit(20, 0, vec![(0, 50.0)]);
    refusing.set(Some((20, f64::NAN)));
    let revision = tree.revision();
    update(run, |sliver| sliver.set_rows(revision));
    assert!(
        run.owner().is_layout_poisoned(run.id("tree")),
        "precondition: the layout of the edit fails"
    );
    refusing.set(None);
}

/// A removal that takes the tail of the rows with the row on top lands the viewport on the
/// rows' new end, however far into that row it stood. Twenty 50 px rows scrolled to 900 or to
/// 925, row 18 on top and a sliver after the tree below it: rows 10 to 19 removed leave 500 of
/// rows, the tree lays out at 500, and the sliver after it starts at the viewport's top.
pub(super) fn harness_tree_sliver_a_removal_of_the_tail_with_the_top_row_lands_on_the_new_end() {
    for scrolled_to in [900.0, 925.0] {
        let mut tree = Tree::flat(20, 50.0);
        let after = sliver_node(RenderSliverToBoxAdapter::new())
            .child(box_node(RenderColoredBox::red(300.0, 1_000.0)).label("after"));
        let mut run = frame(viewport(
            AxisDirection::LeftToRight,
            scrolled_to,
            vec![tree_sliver(tree.revision(), 0.0, &[]), after],
        ));
        assert_eq!(
            in_window(&run, "after").dy,
            1_000.0 - scrolled_to,
            "from {scrolled_to}: precondition"
        );
        tree.edit(10, 10, Vec::new());
        let revision = tree.revision();
        update(&mut run, |sliver| sliver.set_rows(revision));
        assert_eq!(tree_scroll_offset(&run), 500.0, "from {scrolled_to}");
        assert_eq!(in_window(&run, "after").dy, 0.0, "from {scrolled_to}");
    }
}

/// The answer held for a pinned row outside the band is held by index and for the dimensions it
/// was asked under, so it is forgotten when the rows under the indices change or the dimensions
/// do. Row 5,000 of 10,001, pinned, answers 80: after two rows inserted at the start the row at
/// 5,000 is another, of 50; a roster that replaces this one has a row of 30 there; and a row
/// that is a tenth of the cross-axis extent is 30 in a 300 px window and 20 in one of 200.
pub(super) fn harness_tree_sliver_forgets_a_pinned_rows_answer_with_the_rows_or_dimensions_it_was_for()
 {
    let pinned = |rows: Rc<dyn TreeRowDelegate>| {
        let mut run = frame(scrolled(0.0, tree_sliver(rows, 0.0, &[5_000])));
        update(&mut run, |sliver| sliver.set_pinned(&[5_000]));
        run
    };
    let mut rows = vec![(0, 50.0); EAGER_EXTENT_LIMIT + 1];
    rows[5_000] = (0, 80.0);

    let mut tree = Tree::new(rows.clone());
    let mut run = pinned(tree.revision());
    assert_eq!(
        run.box_geometry(run.id("row0")).height,
        80.0,
        "precondition"
    );
    tree.edit(0, 0, vec![(0, 50.0); 2]);
    let revision = tree.revision();
    update(&mut run, |sliver| sliver.set_rows(revision));
    assert_eq!(run.box_geometry(run.id("row0")).height, 50.0, "an edit");

    let mut run = pinned(Tree::new(rows).revision());
    let second = Tree::flat(EAGER_EXTENT_LIMIT + 1, 30.0).revision();
    update(&mut run, |sliver| sliver.set_rows(second));
    assert_eq!(
        run.box_geometry(run.id("row0")).height,
        30.0,
        "a replaced roster"
    );

    let tree = Tree::flat(EAGER_EXTENT_LIMIT + 1, 0.0).reading_the_cross_extent();
    let mut run = pinned(tree.revision());
    assert_eq!(
        run.box_geometry(run.id("row0")).height,
        30.0,
        "other dimensions: precondition"
    );
    resize(&mut run, Size::new(200.0, 400.0));
    assert_eq!(
        run.box_geometry(run.id("row0")).height,
        20.0,
        "other dimensions"
    );
}

/// Thirty-three blocks of one 10 px row, each hidden whole: the first 32 are animated and hide
/// their rows, and the 33rd, past `MAX_TREE_REVEALS`, is shown whole.
pub(super) fn harness_tree_sliver_animates_at_most_its_limit_of_blocks() {
    let rows: Vec<(usize, f64)> = (0..66).map(|row| (row % 2, 10.0)).collect();
    let mut run = frame(scrolled(
        0.0,
        tree_sliver(Tree::new(rows).revision(), 0.0, &[1, 65]),
    ));
    let blocks: Vec<TreeReveal> = (0..33).map(|k| reveal(2 * k + 1..2 * k + 2, 0.0)).collect();
    assert_eq!(blocks.len(), MAX_TREE_REVEALS + 1, "precondition");
    update(&mut run, |sliver| sliver.set_reveals(&blocks));
    assert!(!publishes(&run, 0), "the first block hides its row");
    assert!(publishes(&run, 1), "the 33rd block is shown whole");
    assert_eq!(run.sliver_geometry(run.id("tree")).scroll_extent, 340.0);
}

/// A revealing block of 1,500 equal rows (past `AUTHORED_BAND_LIMIT = 1,000`)
/// neither requests its hidden rows nor cuts off the visible rows at the end of
/// the block or the rows after it.
#[test]
fn harness_tree_sliver_skips_hidden_rows_of_a_large_revealing_block() {
    let mut rows = Vec::with_capacity(1_505);
    rows.push((0, 20.0));
    for _ in 0..1_500 {
        rows.push((1, 20.0));
    }
    for _ in 0..4 {
        rows.push((0, 20.0));
    }

    // 1. Progress 0.0: all 1,500 rows of 1..1501 are hidden; row 0 and rows
    //    1501..1505 lie in the 200 px viewport and must be requested, with none
    //    of the hidden rows requested.
    let mut sliver = RenderTreeSliver::new(
        Tree::new(rows.clone()).revision(),
        TreeIndentation::try_new(0.0).expect("zero indentation"),
    );
    let _ = sliver.set_reveals(&[reveal(1..1_501, 0.0)]);
    let mut run = frame(scrolled(0.0, sliver_node(sliver).label("tree")));
    let built_zero = requested(&mut run);
    assert!(built_zero.contains(&0), "row 0 is visible: {built_zero:?}");
    for after in 1_501..1_505 {
        assert!(
            built_zero.contains(&after),
            "row {after} after a 1,500-row collapsed reveal must be requested: {built_zero:?}"
        );
    }
    let hidden_requested: Vec<usize> = built_zero
        .iter()
        .copied()
        .filter(|i| (1..1_501).contains(i))
        .collect();
    assert!(
        hidden_requested.is_empty(),
        "rows hidden whole by a reveal must not be requested: {hidden_requested:?}"
    );

    // 2. Progress 0.002: 60 px of the 30,000 px block are uncovered (rows
    //    1498..=1500), rows 1..1498 are hidden, and rows 1501..1505 follow.
    let mut sliver = RenderTreeSliver::new(
        Tree::new(rows).revision(),
        TreeIndentation::try_new(0.0).expect("zero indentation"),
    );
    let _ = sliver.set_reveals(&[reveal(1..1_501, 0.002)]);
    let mut run = frame(scrolled(0.0, sliver_node(sliver).label("tree")));
    let built_partial = requested(&mut run);
    assert!(
        built_partial.contains(&0),
        "row 0 is visible: {built_partial:?}"
    );
    for visible in 1_498..1_505 {
        assert!(
            built_partial.contains(&visible),
            "visible row {visible} must be requested across a 1,500-row reveal: {built_partial:?}"
        );
    }
    let hidden_requested: Vec<usize> = built_partial
        .iter()
        .copied()
        .filter(|i| (1..1_498).contains(i))
        .collect();
    assert!(
        hidden_requested.is_empty(),
        "hidden prefix 1..1498 must not be requested: {hidden_requested:?}"
    );
}
