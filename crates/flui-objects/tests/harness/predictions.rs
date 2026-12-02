//! Rows of what a box predicts about itself against what it lays out (ADR-0406 §4): its
//! intrinsic sizes, its dry layout and its dry baseline, held by
//! `flui_rendering::testing::check_predictions` at the constraints of the layout, with queries
//! that read and write no layout cache.
//!
//! Each row of the configuration table mounts the tree that holds its type and lays it out
//! under each of that table's two constraints, a loose window and a small tight one, and every
//! laid-out box of the tree is asked, its type's and the boxes around it.

use std::fmt::Write as _;

use flui_rendering::testing::{BoxMisprediction, BoxQueryRun, Misprediction, RenderTester};

use super::configuration::{ROWS, constraints};

/// The types that cannot predict their dry layout, each with the reason. A box has no way yet
/// to say so to the parent that asks, so each answers `Size::ZERO`, `RenderLayoutBuilder` with
/// an error logged and `RenderShrinkWrappingViewport` by the trait's default (its bullet is in
/// `docs/gaps.md`, under ADR-0406); the check holds every other prediction of theirs.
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

/// Every box of every row predicts the layout it commits: finite intrinsics that are not
/// negative, each minimum at most its maximum, a dry layout of its size and a dry baseline at its
/// baseline. A type that cannot predict its dry layout is held to the rest, and to being unable:
/// a listed type whose dry layout agrees has its entry removed.
///
/// Fails if a type's prediction disagrees with its layout under either constraints, naming the
/// type, the constraints and each prediction that disagrees, or if a type listed as unable to
/// predict its dry layout predicts it under both.
#[test]
fn every_box_predicts_its_own_layout() {
    let mut unable = Vec::new();
    let disagreeing = ROWS
        .iter()
        .flat_map(|(name, tree)| constraints().map(|constraints| (*name, *tree, constraints)))
        .filter_map(|(name, tree, constraints)| {
            let mut run = RenderTester::mount(tree())
                .with_constraints(constraints)
                .run_layout();
            let mispredictions = run.check_predictions().err()?;
            let (excused, held): (Vec<&BoxMisprediction>, Vec<&BoxMisprediction>) = mispredictions
                .as_slice()
                .iter()
                .partition(|each| cannot_predict(each));
            unable.extend(excused.iter().map(|each| each.kind));
            (!held.is_empty()).then(|| {
                held.iter()
                    .fold(format!("{name} under {constraints:?}:"), |mut out, each| {
                        let _ = write!(
                            out,
                            "\n- {} {:?}: {}",
                            each.kind, each.node, each.misprediction
                        );
                        out
                    })
            })
        })
        .collect::<Vec<String>>();
    assert!(
        disagreeing.is_empty(),
        "{} row(s) predict another layout than they commit:\n{}",
        disagreeing.len(),
        disagreeing.join("\n")
    );
    for (kind, reason) in NO_DRY_LAYOUT {
        assert!(
            unable.contains(kind),
            "{kind} predicts its dry layout now, so it leaves the list ({reason})"
        );
    }
}
