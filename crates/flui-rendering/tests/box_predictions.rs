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
        Ok(ctx.constraints().constrain(Size::new(SIDE, SIDE)))
    }

    fn compute_min_intrinsic_width(
        &self,
        _height: f64,
        _ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        Ok(self.intrinsic(if self.lie == Lie::MinimumWidth {
            SIDE + 1.0
        } else {
            SIDE
        }))
    }

    fn compute_max_intrinsic_width(
        &self,
        _height: f64,
        _ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        Ok(self.intrinsic(SIDE))
    }

    fn compute_min_intrinsic_height(
        &self,
        _width: f64,
        _ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        Ok(self.intrinsic(SIDE))
    }

    fn compute_max_intrinsic_height(
        &self,
        _width: f64,
        _ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        Ok(self.intrinsic(SIDE))
    }

    fn compute_dry_layout(
        &self,
        constraints: BoxConstraints,
        _ctx: &mut BoxDryLayoutContext<'_>,
    ) -> flui_rendering::RenderResult<Size> {
        self.computed.fetch_add(1, Ordering::Relaxed);
        let side = if self.lie == Lie::DryLayout {
            SIDE / 2.0
        } else {
            SIDE
        };
        Ok(constraints.constrain(Size::new(side, side)))
    }

    fn compute_distance_to_actual_baseline(
        &self,
        _baseline: TextBaseline,
    ) -> flui_rendering::RenderResult<Option<f64>> {
        Ok(Some(BASELINE))
    }

    fn compute_dry_baseline(
        &self,
        _constraints: BoxConstraints,
        _baseline: TextBaseline,
        _ctx: &mut BoxDryBaselineContext<'_>,
    ) -> flui_rendering::RenderResult<Option<f64>> {
        self.computed.fetch_add(1, Ordering::Relaxed);
        Ok(Some(if self.lie == Lie::DryBaseline {
            BASELINE - 1.0
        } else {
            BASELINE
        }))
    }
}

/// The loose constraints every tree below is laid out under.
fn loose() -> BoxConstraints {
    BoxConstraints::loose(Size::new(200.0, 100.0))
}

/// Each planted box gets one prediction wrong and is refused for that one alone, by name; an
/// honest box passes. The wrong minimum width is asked at an unbounded height and at the
/// height the constraints bound.
///
/// Fails if a wrong prediction passes, if an honest one is refused, or if a box is refused for
/// a prediction it got right.
#[test]
fn each_wrong_prediction_is_refused_alone() {
    let cases = [
        (Lie::Honest, Vec::new()),
        (
            Lie::MinimumWidth,
            [f64::INFINITY, 100.0]
                .into_iter()
                .map(|extent| Misprediction::MinimumAboveMaximum {
                    minimum: IntrinsicDimension::MinWidth,
                    extent,
                    min: SIDE + 1.0,
                    max: SIDE,
                })
                .collect(),
        ),
        (
            Lie::DryLayout,
            vec![Misprediction::DryLayout {
                constraints: loose(),
                predicted: Size::new(SIDE / 2.0, SIDE / 2.0),
                laid_out: Size::new(SIDE, SIDE),
            }],
        ),
        (
            Lie::DryBaseline,
            [TextBaseline::Alphabetic, TextBaseline::Ideographic]
                .into_iter()
                .map(|baseline| Misprediction::DryBaseline {
                    constraints: loose(),
                    baseline,
                    predicted: Some(BASELINE - 1.0),
                    laid_out: Some(BASELINE),
                })
                .collect(),
        ),
    ];
    for (lie, expected) in cases {
        let mut run = RenderTester::mount(box_node(Leaf40::new(lie)).label("leaf"))
            .with_constraints(loose())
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
        assert_eq!(found, expected, "{lie:?}");
    }
}

/// A box that forwards its baseline to its only child is held to the baseline its parent's
/// layout reads, its child's, and the child to its own: both are refused for the child's wrong
/// dry baseline, each against the baseline the layout gives at [`BASELINE`].
///
/// Fails if a forwarding box's actual baseline is read as its own `None`, or a child is not
/// reached.
#[test]
fn a_parent_is_held_to_the_baseline_it_forwards() {
    let mut run = RenderTester::mount(
        box_node(RenderIntrinsicWidth::new(None, None))
            .label("parent")
            .child(box_node(Leaf40::new(Lie::DryBaseline)).label("leaf")),
    )
    .with_constraints(loose())
    .run_layout();
    let (parent, leaf) = (run.id("parent"), run.id("leaf"));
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
}
