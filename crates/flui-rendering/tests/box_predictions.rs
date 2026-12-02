//! The kit's check of what a box predicts about itself against its layout (ADR-0406 §4):
//! `flui_rendering::testing::check_predictions`, through `BoxQueryRun::check_predictions`.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use flui_foundation::Leaf;
use flui_foundation::geometry::Size;
use flui_foundation::inspect::{Fields, Inspect};
use flui_objects::RenderIntrinsicWidth;
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::context::{
    BoxDryBaselineContext, BoxDryLayoutContext, BoxIntrinsicsContext, BoxLayoutContext,
};
use flui_rendering::parent_data::BoxParentData;
use flui_rendering::storage::IntrinsicDimension;
use flui_rendering::testing::{BoxQueryRun, Misprediction, Probe, RenderTester, box_node};
use flui_rendering::traits::{RenderBox, TextBaseline};

/// The side of a [`Leaf40`] square, in logical pixels.
const SIDE: f64 = 40.0;

/// The distance from a [`Leaf40`]'s top to its baseline, in logical pixels.
const BASELINE: f64 = 30.0;

/// Which prediction a [`Leaf40`] gets wrong.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lie {
    /// None: every prediction agrees with the layout.
    Honest,
    /// Its minimum intrinsic width is above its maximum.
    MinimumWidth,
    /// Its dry layout is smaller than its layout.
    DryLayout,
    /// Its dry baseline is above the one its layout gives.
    DryBaseline,
    /// None, at a side of zero: every intrinsic is 0, which is not negative.
    Empty,
    /// Its minimum intrinsic height is above its maximum.
    MinimumHeight,
    /// Its maximum intrinsic height is infinite.
    InfiniteMaxHeight,
    /// Its minimum intrinsic height is negative.
    NegativeMinHeight,
    /// Its minimum intrinsic width fails.
    IntrinsicFails,
    /// Its dry layout fails.
    DryLayoutFails,
    /// Its dry baseline fails.
    DryBaselineFails,
    /// The baseline its layout gives fails to be read.
    ActualBaselineFails,
}

/// The error a [`Leaf40`] fails a question with.
fn refusal() -> flui_rendering::RenderError {
    flui_rendering::RenderError::invalid_geometry("Leaf40", "the question is refused")
}

/// The misprediction of a question a [`Leaf40`] failed.
fn failed(query: &'static str) -> Misprediction {
    Misprediction::Failed {
        query,
        error: refusal().to_string(),
    }
}

/// A leaf laid out [`SIDE`] square, as its constraints allow, with its baseline at [`BASELINE`]:
/// each prediction agrees with that except the one its [`Lie`] names. It counts the predictions
/// it computes.
#[derive(Debug)]
struct Leaf40 {
    lie: Lie,
    computed: Arc<AtomicUsize>,
}

impl Leaf40 {
    fn new(lie: Lie) -> Self {
        Self {
            lie,
            computed: Arc::new(AtomicUsize::new(0)),
        }
    }

    fn counting(computed: &Arc<AtomicUsize>) -> Self {
        Self {
            lie: Lie::Honest,
            computed: Arc::clone(computed),
        }
    }

    /// `value`, counted as a computed prediction.
    fn intrinsic(&self, value: f64) -> f64 {
        self.computed.fetch_add(1, Ordering::Relaxed);
        value
    }

    /// The side it is laid out at, as its constraints allow.
    fn side(&self) -> f64 {
        if self.lie == Lie::Empty { 0.0 } else { SIDE }
    }
}

impl Inspect for Leaf40 {
    fn kind(&self) -> &'static str {
        "Leaf40"
    }

    fn inspect(&self, _fields: &mut Fields<'_>) {}
}

impl RenderBox for Leaf40 {
    type Arity = Leaf;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Leaf, BoxParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        Ok(ctx
            .constraints()
            .constrain(Size::new(self.side(), self.side())))
    }

    fn compute_min_intrinsic_width(
        &self,
        _height: f64,
        _ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        match self.lie {
            Lie::MinimumWidth => Ok(self.intrinsic(SIDE + 1.0)),
            Lie::IntrinsicFails => Err(refusal()),
            _ => Ok(self.intrinsic(self.side())),
        }
    }

    fn compute_max_intrinsic_width(
        &self,
        _height: f64,
        _ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        Ok(self.intrinsic(self.side()))
    }

    fn compute_min_intrinsic_height(
        &self,
        width: f64,
        _ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        Ok(self.intrinsic(match self.lie {
            Lie::MinimumHeight => SIDE + 1.0,
            Lie::NegativeMinHeight if width.is_finite() => -width,
            Lie::NegativeMinHeight => -1.0,
            _ => self.side(),
        }))
    }

    fn compute_max_intrinsic_height(
        &self,
        _width: f64,
        _ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        Ok(self.intrinsic(if self.lie == Lie::InfiniteMaxHeight {
            f64::INFINITY
        } else {
            self.side()
        }))
    }

    fn compute_dry_layout(
        &self,
        constraints: BoxConstraints,
        _ctx: &mut BoxDryLayoutContext<'_>,
    ) -> flui_rendering::RenderResult<Size> {
        self.computed.fetch_add(1, Ordering::Relaxed);
        let side = match self.lie {
            Lie::DryLayout => SIDE / 2.0,
            Lie::DryLayoutFails => return Err(refusal()),
            _ => self.side(),
        };
        Ok(constraints.constrain(Size::new(side, side)))
    }

    fn compute_distance_to_actual_baseline(
        &self,
        _baseline: TextBaseline,
    ) -> flui_rendering::RenderResult<Option<f64>> {
        if self.lie == Lie::ActualBaselineFails {
            return Err(refusal());
        }
        Ok(Some(BASELINE))
    }

    fn compute_dry_baseline(
        &self,
        _constraints: BoxConstraints,
        _baseline: TextBaseline,
        _ctx: &mut BoxDryBaselineContext<'_>,
    ) -> flui_rendering::RenderResult<Option<f64>> {
        self.computed.fetch_add(1, Ordering::Relaxed);
        match self.lie {
            Lie::DryBaseline => Ok(Some(BASELINE - 1.0)),
            Lie::DryBaselineFails => Err(refusal()),
            _ => Ok(Some(BASELINE)),
        }
    }
}

/// The loose constraints every tree below is laid out under.
fn loose() -> BoxConstraints {
    BoxConstraints::loose(Size::new(200.0, 100.0))
}

/// Loose constraints whose height is unbounded, so no intrinsic is asked at a bounded height.
fn tall() -> BoxConstraints {
    BoxConstraints::new(0.0, 200.0, 0.0, f64::INFINITY)
}

/// The mispredictions of `extents` built by `each`.
fn at(extents: &[f64], each: impl Fn(f64) -> Misprediction) -> Vec<Misprediction> {
    extents.iter().copied().map(each).collect()
}

/// The two baselines the check asks, each built by `each`.
fn baselines(each: impl Fn(TextBaseline) -> Misprediction) -> Vec<Misprediction> {
    [TextBaseline::Alphabetic, TextBaseline::Ideographic]
        .into_iter()
        .map(each)
        .collect()
}

/// Each planted box gets one prediction wrong, or fails one question, and is refused for that
/// one alone, by name; an honest box passes, at its side of 40 and at a side of 0. A width is
/// asked at an unbounded height and at the height the constraints bound, a height at an
/// unbounded width and at the width they bound, and a failed baseline does not stop the next
/// baseline from being asked.
///
/// Fails if a wrong or failed prediction passes, if an honest one is refused, if a box is refused
/// for a prediction it got right, or if a question is asked at an extent the constraints do not
/// bound.
#[test]
fn each_wrong_prediction_is_refused_alone() {
    let loose = loose();
    let intrinsic = |dimension, value| {
        move |extent| Misprediction::Intrinsic {
            dimension,
            extent,
            value,
        }
    };
    let above = |minimum| {
        move |extent| Misprediction::MinimumAboveMaximum {
            minimum,
            extent,
            min: SIDE + 1.0,
            max: SIDE,
        }
    };
    let cases = [
        (Lie::Honest, loose, Vec::new()),
        (Lie::Empty, loose, Vec::new()),
        (
            Lie::MinimumWidth,
            loose,
            at(&[f64::INFINITY, 100.0], above(IntrinsicDimension::MinWidth)),
        ),
        (
            Lie::MinimumWidth,
            tall(),
            at(&[f64::INFINITY], above(IntrinsicDimension::MinWidth)),
        ),
        (
            Lie::MinimumHeight,
            loose,
            at(
                &[f64::INFINITY, 200.0],
                above(IntrinsicDimension::MinHeight),
            ),
        ),
        (
            Lie::InfiniteMaxHeight,
            loose,
            at(
                &[f64::INFINITY, 200.0],
                intrinsic(IntrinsicDimension::MaxHeight, f64::INFINITY),
            ),
        ),
        (
            Lie::NegativeMinHeight,
            loose,
            vec![
                intrinsic(IntrinsicDimension::MinHeight, -1.0)(f64::INFINITY),
                intrinsic(IntrinsicDimension::MinHeight, -200.0)(200.0),
            ],
        ),
        (
            Lie::IntrinsicFails,
            loose,
            at(&[f64::INFINITY, 100.0], |_| failed("intrinsic")),
        ),
        (
            Lie::DryLayout,
            loose,
            vec![Misprediction::DryLayout {
                constraints: loose,
                predicted: Size::new(SIDE / 2.0, SIDE / 2.0),
                laid_out: Size::new(SIDE, SIDE),
            }],
        ),
        (Lie::DryLayoutFails, loose, vec![failed("dry layout")]),
        (
            Lie::DryBaseline,
            loose,
            baselines(|baseline| Misprediction::DryBaseline {
                constraints: loose,
                baseline,
                predicted: Some(BASELINE - 1.0),
                laid_out: Some(BASELINE),
            }),
        ),
        (
            Lie::DryBaselineFails,
            loose,
            baselines(|_| failed("dry baseline")),
        ),
        (
            Lie::ActualBaselineFails,
            loose,
            baselines(|_| failed("actual baseline")),
        ),
    ];
    for (lie, constraints, expected) in cases {
        let mut run = RenderTester::mount(box_node(Leaf40::new(lie)).label("leaf"))
            .with_constraints(constraints)
            .run_layout();
        let leaf = run.id("leaf");
        let found = match run.check_predictions() {
            Ok(()) => Vec::new(),
            Err(mispredictions) => mispredictions
                .as_slice()
                .iter()
                .map(|each| {
                    assert_eq!((each.node, each.kind), (leaf, "Leaf40"), "{lie:?}");
                    each.misprediction.clone()
                })
                .collect(),
        };
        assert_eq!(found, expected, "{lie:?} under {constraints:?}");
    }
}

/// A refusal names its count, then each box by kind and id with what its prediction said, one
/// line a misprediction.
///
/// Fails if the report leaves out the count, a box or what it predicted.
#[test]
fn a_refusal_names_each_box_and_its_misprediction() {
    let mut run = RenderTester::mount(box_node(Leaf40::new(Lie::DryBaselineFails)).label("leaf"))
        .with_constraints(loose())
        .run_layout();
    let leaf = run.id("leaf");
    let mispredictions = run
        .check_predictions()
        .expect_err("the leaf fails its dry baseline");
    let error = refusal();
    assert_eq!(
        mispredictions.to_string(),
        format!(
            "2 prediction(s) disagree with the layout:\n\
             - Leaf40 {leaf:?}: the dry baseline query failed: {error}\n\
             - Leaf40 {leaf:?}: the dry baseline query failed: {error}"
        )
    );
}

/// The boxes are asked in the order of a depth-first walk, a parent before its children and the
/// children in their order, and a box that needs layout is not asked, since it has no current
/// layout to be held to.
///
/// Fails if the children are reported in reverse, or if a box marked for layout is held to the
/// layout it had before the mark.
#[test]
fn the_boxes_are_asked_in_tree_order_and_a_marked_one_is_not() {
    let mut run = RenderTester::mount(
        box_node(flui_objects::RenderFlex::row())
            .label("row")
            .children([
                box_node(Leaf40::new(Lie::DryLayout)).label("first"),
                box_node(Leaf40::new(Lie::DryLayout)).label("second"),
            ]),
    )
    .with_constraints(loose())
    .run_layout();
    let (first, second) = (run.id("first"), run.id("second"));
    let leaves = |run: &mut flui_rendering::testing::LayoutRun| -> Vec<flui_foundation::RenderId> {
        run.check_predictions()
            .expect_err("both leaves predict a smaller dry layout")
            .as_slice()
            .iter()
            .filter(|each| each.kind == "Leaf40")
            .map(|each| each.node)
            .collect()
    };
    assert_eq!(leaves(&mut run), [first, second]);
    run.owner_mut().mark_needs_layout(first);
    assert_eq!(leaves(&mut run), [second], "the marked leaf is not asked");
}

/// The distance from a [`Padding`]'s top to its child, in logical pixels.
const TOP: f64 = 10.0;

/// A box that forwards its baseline to its only child is held to the baseline its parent's
/// layout reads, its child's, measured from its own top: under a padding of [`TOP`], which
/// forwards too, the padding's baseline is [`BASELINE`] + [`TOP`], and the box it pads, offset
/// by [`TOP`], still has its baseline at [`BASELINE`]. All three are refused for the leaf's
/// wrong dry baseline, each against the baseline its layout gives.
///
/// Fails if a forwarding box's actual baseline is read as its own `None`, a child is not
/// reached, a child's offset is left out of its parent's baseline, or a box's own offset is
/// counted in its baseline.
///
/// [`Padding`]: flui_objects::RenderPadding
#[test]
fn a_parent_is_held_to_the_baseline_it_forwards() {
    let mut run = RenderTester::mount(
        box_node(flui_objects::RenderPadding::new(
            flui_foundation::geometry::EdgeInsets::new(TOP, 0.0, 0.0, 0.0),
        ))
        .label("padding")
        .child(
            box_node(RenderIntrinsicWidth::new(None, None))
                .label("parent")
                .child(box_node(Leaf40::new(Lie::DryBaseline)).label("leaf")),
        ),
    )
    .with_constraints(loose())
    .run_layout();
    let (padding, parent, leaf) = (run.id("padding"), run.id("parent"), run.id("leaf"));
    let mispredictions = run
        .check_predictions()
        .expect_err("the leaf's dry baseline is wrong");
    let refused: Vec<(flui_foundation::RenderId, TextBaseline, Option<f64>)> = mispredictions
        .as_slice()
        .iter()
        .map(|each| match &each.misprediction {
            Misprediction::DryBaseline {
                baseline, laid_out, ..
            } => (each.node, *baseline, *laid_out),
            other => panic!("only the dry baselines are wrong: {other}"),
        })
        .collect();
    assert_eq!(
        refused,
        [
            (padding, TextBaseline::Alphabetic, Some(BASELINE + TOP)),
            (padding, TextBaseline::Ideographic, Some(BASELINE + TOP)),
            (parent, TextBaseline::Alphabetic, Some(BASELINE)),
            (parent, TextBaseline::Ideographic, Some(BASELINE)),
            (leaf, TextBaseline::Alphabetic, Some(BASELINE)),
            (leaf, TextBaseline::Ideographic, Some(BASELINE)),
        ],
        "{mispredictions}"
    );
}

/// The check computes each prediction again and caches none of it: a second check computes as
/// much as the first, the caches answer as they did before it, and no node is marked by it.
///
/// Fails if a check reads a prediction from a cache, leaves one in a cache, or marks a node.
#[test]
fn a_prediction_check_leaves_the_layout_caches_alone() {
    let computed = Arc::new(AtomicUsize::new(0));
    let mut run = RenderTester::mount(
        box_node(RenderIntrinsicWidth::new(None, None))
            .label("parent")
            .child(box_node(Leaf40::counting(&computed)).label("leaf")),
    )
    .with_constraints(loose())
    .run_layout();
    let leaf = run.id("leaf");
    let asked = [
        (IntrinsicDimension::MinWidth, f64::INFINITY),
        (IntrinsicDimension::MaxWidth, f64::INFINITY),
        (IntrinsicDimension::MaxWidth, 100.0),
        (IntrinsicDimension::MinHeight, f64::INFINITY),
        (IntrinsicDimension::MaxHeight, 200.0),
    ];
    let caches = |run: &flui_rendering::testing::LayoutRun| {
        let tree = run.pipeline().render_tree();
        let node = tree.get(leaf).expect("the leaf is mounted");
        let cache = node.as_box().expect("a box").state().layout_cache();
        let intrinsics: Vec<Option<f64>> = asked
            .iter()
            .map(|&(dimension, extent)| cache.peek_intrinsic(dimension, extent))
            .collect();
        let marks: Vec<bool> = [run.root(), leaf]
            .into_iter()
            .map(|id| tree.get(id).expect("mounted").needs_layout())
            .collect();
        (
            intrinsics,
            cache.peek_dry_layout(loose()),
            cache.peek_dry_baseline(loose(), TextBaseline::Alphabetic),
            marks,
        )
    };
    let before = caches(&run);
    let laid_out = computed.load(Ordering::Relaxed);
    run.check_predictions().expect("every prediction agrees");
    let first = computed.load(Ordering::Relaxed) - laid_out;
    assert!(first > 0, "the check computes the leaf's predictions");
    assert_eq!(
        caches(&run),
        before,
        "the check leaves the caches and marks alone"
    );
    run.check_predictions().expect("every prediction agrees");
    assert_eq!(
        computed.load(Ordering::Relaxed) - laid_out - first,
        first,
        "a second check computes as much as the first: nothing was cached"
    );
    let cached = computed.load(Ordering::Relaxed);
    run.max_intrinsic_width(leaf, f64::INFINITY);
    run.max_intrinsic_width(leaf, f64::INFINITY);
    assert_eq!(
        computed.load(Ordering::Relaxed) - cached,
        usize::from(before.0[1].is_none()),
        "a memoized query still caches beside the check"
    );
    // Questions no layout asked: each is computed once and then answered from the cache, at the
    // constraints and extent it was asked at.
    let tight = BoxConstraints::tight(Size::new(30.0, 20.0));
    let questions: [fn(&mut flui_rendering::testing::LayoutRun, flui_foundation::RenderId); 3] = [
        |run, leaf| {
            let _height = run.min_intrinsic_height(leaf, 50.0);
        },
        |run, leaf| {
            let _size = run.dry_layout(leaf, BoxConstraints::tight(Size::new(30.0, 20.0)));
        },
        |run, leaf| {
            let _baseline = run.dry_baseline(
                leaf,
                BoxConstraints::tight(Size::new(30.0, 20.0)),
                TextBaseline::Alphabetic,
            );
        },
    ];
    for question in questions {
        let start = computed.load(Ordering::Relaxed);
        question(&mut run, leaf);
        question(&mut run, leaf);
        assert_eq!(
            computed.load(Ordering::Relaxed) - start,
            1,
            "a memoized question is computed once"
        );
    }
    let tree = run.pipeline().render_tree();
    let cache = tree
        .get(leaf)
        .expect("the leaf is mounted")
        .as_box()
        .expect("a box")
        .state()
        .layout_cache();
    assert_eq!(
        (
            cache.peek_intrinsic(IntrinsicDimension::MinHeight, 50.0),
            cache.peek_dry_layout(tight),
            cache.peek_dry_baseline(tight, TextBaseline::Alphabetic),
        ),
        (
            Some(SIDE),
            Some(Size::new(30.0, 20.0)),
            Some(Some(BASELINE))
        ),
        "each answer is cached under what it was asked at"
    );
}
