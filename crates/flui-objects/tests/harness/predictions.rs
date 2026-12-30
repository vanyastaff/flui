//! Rows of what a box predicts about itself against what it lays out (ADR-0406 §4): its
//! intrinsic sizes, its dry layout and its dry baseline, held by
//! `flui_rendering::testing::check_predictions` at the constraints of the layout, with queries
//! that read and write no layout cache.
//!
//! Each row of the configuration table mounts the tree that holds its type and lays it out
//! under each of that table's two constraints, a loose window and a small tight one, and every
//! laid-out box of the tree is asked, its type's and the boxes around it. A box its parent never
//! lays out (an offstage entry, a child past a lazy list's window) is not asked; after a whole
//! layout no box is stale, and a row whose type is a box has that box asked.

use std::fmt::Write as _;

use flui_foundation::geometry::Size;
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::testing::strategy::bounded_constraints;
use flui_rendering::testing::{
    BoxMisprediction, BoxQueryRun, Coverage, Misprediction, RenderTester,
};

use super::any_constraints::each_row;
use super::configuration::{BuildTree, ROWS, constraints};

/// The types that cannot predict their dry layout, each with the reason. Each answers
/// `Size::ZERO`, which a parent that asks takes for a size, since a box has no way to say it has
/// no dry layout (Flutter 3.50.1 asserts `debugCannotComputeDryLayout` in a debug build):
/// `RenderLayoutBuilder` logs an error, the divergence ADR-0017 accepts (row 5 of its table), and
/// `RenderShrinkWrappingViewport` answers by the trait's default. The check holds every other
/// prediction of theirs.
const NO_DRY_LAYOUT: &[(&str, &str)] = &[
    (
        "RenderLayoutBuilder",
        "its child is built for the constraints of its layout, so a dry layout would run the \
         builder for constraints the element was never laid out with",
    ),
    (
        "RenderShrinkWrappingViewport",
        "its main-axis size is its slivers' extent, which only their layout computes",
    ),
];

/// Whether `each` is the dry layout of a type [`NO_DRY_LAYOUT`] lists.
fn cannot_predict(each: &BoxMisprediction) -> bool {
    matches!(each.misprediction, Misprediction::DryLayout { .. })
        && NO_DRY_LAYOUT.iter().any(|(kind, _)| *kind == each.kind)
}

/// What one row's tree predicted under one pair of constraints.
struct Checked {
    /// Each type of the tree that predicted another dry layout and is listed as unable to.
    unable: Vec<&'static str>,
    /// Every other prediction that disagrees with the layout, as text.
    disagreeing: Option<String>,
    /// The boxes the check could not ask, where one of them is the row's or stale.
    unasked: Option<String>,
}

/// Lays the tree of row `name` out under `constraints` and asks its boxes.
fn check(name: &str, tree: BuildTree, constraints: BoxConstraints) -> Checked {
    let mut run = RenderTester::mount(tree())
        .with_constraints(constraints)
        .run_layout();
    let checked = run.check_predictions();
    let coverage: &Coverage = match &checked {
        Ok(coverage) => coverage,
        Err(mispredictions) => mispredictions.coverage(),
    };
    let named =
        |list: &[(flui_foundation::RenderId, &str)]| list.iter().any(|&(_, kind)| kind == name);
    let unasked = (!coverage.stale.is_empty()
        || (!named(&coverage.asked)
            && (named(&coverage.never_laid_out) || named(&coverage.stale))))
    .then(|| format!("{name} under {constraints:?}: {coverage:?}"));
    let Err(mispredictions) = checked else {
        return Checked {
            unable: Vec::new(),
            disagreeing: None,
            unasked,
        };
    };
    let (excused, held): (Vec<&BoxMisprediction>, Vec<&BoxMisprediction>) = mispredictions
        .as_slice()
        .iter()
        .partition(|each| cannot_predict(each));
    let disagreeing = (!held.is_empty()).then(|| {
        held.iter()
            .fold(format!("{name} under {constraints:?}:"), |mut out, each| {
                let _ = write!(
                    out,
                    "\n- {} {:?}: {}",
                    each.kind, each.node, each.misprediction
                );
                out
            })
    });
    Checked {
        unable: excused.iter().map(|each| each.kind).collect(),
        disagreeing,
        unasked,
    }
}

/// Every box of every row predicts the layout it commits: finite intrinsics that are not
/// negative, each minimum at most its maximum, a dry layout of its size and a dry baseline at its
/// baseline. A type that cannot predict its dry layout is held to the rest, and to being unable:
/// a listed type whose dry layout agrees has its entry removed.
///
/// Fails if a type's prediction disagrees with its layout under either constraints, naming the
/// type, the constraints and each prediction that disagrees; if a row leaves a box stale or does
/// not ask its own box; or if a type listed as unable to predict its dry layout predicts it under
/// both.
#[test]
fn every_box_predicts_its_own_layout() {
    let (mut unable, mut disagreeing, mut unasked) = (Vec::new(), Vec::new(), Vec::new());
    for (name, tree) in ROWS {
        for constraints in constraints() {
            let checked = check(name, *tree, constraints);
            unable.extend(checked.unable);
            disagreeing.extend(checked.disagreeing);
            unasked.extend(checked.unasked);
        }
    }
    assert!(
        disagreeing.is_empty(),
        "{} row(s) predict another layout than they commit:\n{}",
        disagreeing.len(),
        disagreeing.join("\n")
    );
    assert!(
        unasked.is_empty(),
        "{} row(s) leave a box stale or their own box unasked:\n{}",
        unasked.len(),
        unasked.join("\n")
    );
    for (kind, reason) in NO_DRY_LAYOUT {
        assert!(
            unable.contains(kind),
            "{kind} predicts its dry layout now, so it leaves the list ({reason})"
        );
    }
}

/// The same under constraints drawn at random, where a rounding, a zero or a range shows what the
/// two of the table do not.
///
/// Fails if a type's prediction disagrees with its layout under constraints within a window of 400
/// by 300 logical pixels, printing the smallest ones found.
#[test]
fn every_box_predicts_its_own_layout_under_any_constraints() {
    let window = bounded_constraints(Size::new(400.0, 300.0));
    each_row(&window, |name, tree, constraints| {
        match check(name, tree, constraints) {
            Checked {
                disagreeing: Some(what),
                ..
            }
            | Checked {
                unasked: Some(what),
                ..
            } => Err(what),
            Checked { .. } => Ok(()),
        }
    });
}
