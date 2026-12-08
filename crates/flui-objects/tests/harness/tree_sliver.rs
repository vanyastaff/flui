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

use std::cell::RefCell;
use std::fmt;
use std::num::NonZeroU64;
use std::ops::Range;
use std::rc::Rc;

use flui_animation::{Animation, ConstantAnimation};
use flui_foundation::geometry::{Offset, Rect, Size};
use flui_foundation::{IdMint, RenderId};
use flui_objects::{
    ItemExtentDimensions, RenderColoredBox, RenderSliverToBoxAdapter, RenderTreeSliver,
    RenderViewport, RosterEdit, RosterId, RosterRevision, TreeIndentation, TreeReveal,
    TreeRowDelegate,
};
use flui_rendering::RenderUpdateImpact;
use flui_rendering::constraints::AxisDirection;
use flui_rendering::parent_data::SliverMultiBoxAdaptorParentData;
use flui_rendering::testing::{
    FrameRun, ParentDataSeed, Probe, RenderTester, TreeNode, box_node, sliver_node,
};
use flui_rendering::traits::RenderSliver;
use flui_rendering::view::ScrollPosition;

/// The rows a roster's revisions were asked for, in order.
pub(super) type Asked = Rc<RefCell<Vec<usize>>>;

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

    /// The rows every revision of this roster records it was asked for.
    fn asked(&self) -> Asked {
        Rc::clone(&self.asked)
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
        })
    }
}

/// One revision of a [`Tree`], as a snapshot no later edit changes.
struct Snapshot {
    revision: RosterRevision,
    rows: Rc<[(usize, f64)]>,
    log: Rc<[(NonZeroU64, RosterEdit)]>,
    asked: Asked,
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

    fn extent(&self, index: usize, _dimensions: &ItemExtentDimensions) -> f64 {
        self.asked.borrow_mut().push(index);
        self.rows[index].1
    }

    fn depends_on_dimensions(&self) -> bool {
        false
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
    slivers.into_iter().fold(
        box_node(RenderViewport::with_offset(
            AxisDirection::TopToBottom,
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
/// at the trailing edge, never past it.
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
/// the block's edge at 100. The same holds when the parent is row 1.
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
/// inside the clip reaches a2, and one below it reaches B.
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
}

/// Rows A, a, x, y, b, B, each 50 px; the block of a's children x..y half revealed inside the
/// half-revealed block a..b. The inner block hides 50 and uncovers 25..75; the outer one's
/// content is 150, so it hides 75 and uncovers 50..125. y is cut by both, to 50..75; b by the
/// outer one alone, to 50..125; x lies wholly outside the intersection.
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
}

/// A roster that keeps its two latest edits is edited three times before a hand-over: the
/// revision cannot name the edits since the one the index applied, so the index is reset and
/// every row asked again.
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
}

/// Scrolled to 1000 over 50 px rows, row 20 is at the top; four rows inserted at row 5, every
/// visible row already asked, move it down by 200, and the edit's correction moves the scroll
/// offset with it. A block inserted unrevealed moves nothing; revealed by half, it moves the
/// offset by half its extent.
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
}

/// The roster is edited after a revision is handed over and before the layout: the layout reads
/// the revision it was given, five rows long, and asks none of the rows the edit added.
pub(super) fn harness_tree_sliver_answers_from_the_revision_it_was_given() {
    let mut tree = Tree::flat(5, 50.0);
    let asked = tree.asked();
    let mut run = frame(scrolled(0.0, tree_sliver(tree.revision(), 0.0, &[])));
    let _ = take(&asked);
    tree.edit(0, 0, vec![(0, 70.0); 3]);
    update(&mut run, |sliver| {
        sliver.set_indentation(TreeIndentation::try_new(4.0).expect("valid"))
    });
    assert_eq!(read(&run, RenderTreeSliver::row_count), 5);
    assert_eq!(run.sliver_geometry(run.id("tree")).scroll_extent, 250.0);
    assert_eq!(take(&asked), Vec::<usize>::new());
}

/// Two rosters whose revisions carry the same edit number: the second handed over resets the
/// index, though its edit number is the one applied, and every one of its rows is asked.
pub(super) fn harness_tree_sliver_a_replaced_roster_with_the_same_edit_number_resets_the_index() {
    let first = Tree::flat(5, 50.0);
    let second = Tree::flat(5, 80.0);
    let asked = second.asked();
    let mut run = frame(scrolled(0.0, tree_sliver(first.revision(), 0.0, &[])));
    let revision = second.revision();
    assert_eq!(
        revision.revision().edit(),
        read(&run, RenderTreeSliver::revision).edit(),
        "precondition: the same edit number"
    );
    update(&mut run, |sliver| sliver.set_rows(revision));
    assert_eq!(take(&asked), (0..5).collect::<Vec<usize>>());
    assert_eq!(run.sliver_geometry(run.id("tree")).scroll_extent, 400.0);
}

/// Rows 0 and 1 are built, row 2's build never arrives, and the element reports a count of 2,
/// as a builder that answers nothing there makes it: the index keeps its eight rows, the scroll
/// extent stays theirs, and the band keeps asking for the rows past row 2.
pub(super) fn harness_tree_sliver_a_row_that_fails_to_build_does_not_shorten_the_index() {
    let mut run = frame(scrolled(
        0.0,
        tree_sliver(Tree::flat(8, 50.0).revision(), 0.0, &[0, 1]),
    ));
    let requested = |run: &mut FrameRun| {
        let mut rows: Vec<usize> = run
            .owner_mut()
            .take_pending_child_requests()
            .into_iter()
            .map(|(_, index)| index)
            .collect();
        rows.sort_unstable();
        rows.dedup();
        rows
    };
    assert_eq!(requested(&mut run), (2..8).collect::<Vec<usize>>());
    update(&mut run, |sliver| sliver.set_item_count(2));
    run.pump();
    assert_eq!(read(&run, RenderTreeSliver::row_count), 8);
    assert_eq!(run.sliver_geometry(run.id("tree")).scroll_extent, 400.0);
    assert_eq!(requested(&mut run), (2..8).collect::<Vec<usize>>());
}

/// An item count of 999 handed to a tree of five rows changes nothing: the revision is the
/// count's one source.
pub(super) fn harness_tree_sliver_ignores_an_item_count_that_differs_from_its_revision() {
    let mut run = frame(scrolled(
        0.0,
        tree_sliver(Tree::flat(5, 50.0).revision(), 0.0, &[]),
    ));
    let id = run.id("tree");
    let mut impact = None;
    run.update::<RenderTreeSliver>(id, |tree| impact = Some(tree.set_item_count(999)));
    assert_eq!(impact, Some(RenderUpdateImpact::NONE));
    run.pump();
    assert_eq!(read(&run, RenderTreeSliver::row_count), 5);
    assert_eq!(run.sliver_geometry(run.id("tree")).scroll_extent, 250.0);
}
