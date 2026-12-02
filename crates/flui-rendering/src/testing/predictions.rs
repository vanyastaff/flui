//! What a box predicts about itself, held to what it lays out (ADR-0406 §4).
//!
//! A box answers three questions without laying out: its intrinsic sizes, its dry layout and its
//! dry baseline. A parent that sizes or aligns a child by them trusts that the layout agrees, so
//! a box whose prediction drifts from its `perform_layout` lays its parent out wrong while its own
//! layout looks right. [`check_predictions`] asks every box of a subtree whose layout is current
//! each question again at the constraints of its committed layout and compares:
//!
//! - each intrinsic is finite and not negative, and each minimum is at most its maximum, at an
//!   unbounded extent and, where the committed constraints bound the other axis, at that bound;
//! - the dry layout at the committed constraints is the committed size;
//! - the dry baseline at the committed constraints is the baseline the layout gives a parent, for
//!   each [`TextBaseline`], a box with none of either kind agreeing with itself.
//!
//! The answers are compared exactly, as Flutter 3.50.1's `debugCheckIntrinsicSizes` compares them
//! (`rendering/box.dart:2657`, the dry layout at `:2755`, `_debugVerifyDryBaselines` at `:2780`).
//! Flutter tests a width at the height bound when the constraints bound the width
//! (`:2717`), so a box laid out under a bounded height and an unbounded width is never asked its
//! width at that height; here each extent is the bound of its own axis.
//!
//! Every question is computed again at each node it reaches and reads and writes no layout cache,
//! as Flutter's check bypasses its own (`shouldCache = !RenderObject.debugCheckingIntrinsics`,
//! `:1600`), and a query that fails records no layout poison: turning the check on changes
//! neither what a later query finds cached, nor which marks a later invalidation escalates, nor
//! what a scenario counts. A box that answers a question by its default (a dry layout of
//! [`Size::ZERO`]) is held to it like any other answer: a parent that asks gets that default.
//!
//! A box whose own layout or a layout below it is not current is not asked: one that needs
//! layout, one that is poisoned and stands in with its last committed size, and every box above
//! either. Its answers would be computed from a subtree its committed layout did not see.
//!
//! The check is not on for every mount. The catalog of render objects
//! (`render_object_harness`) calls it on every row; a render object's own tests may call it on
//! their trees.

use std::fmt;

use flui_foundation::RenderId;
use flui_foundation::geometry::Size;

use crate::constraints::BoxConstraints;
use crate::pipeline::PipelineOwner;
use crate::storage::{IntrinsicDimension, RenderNode};
use crate::traits::TextBaseline;

/// What one prediction of a box said against its layout.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Misprediction {
    /// An intrinsic that is negative or not finite.
    Intrinsic {
        /// The intrinsic asked.
        dimension: IntrinsicDimension,
        /// The extent of the other axis it was asked at, in logical pixels.
        extent: f64,
        /// The answer.
        value: f64,
    },
    /// A minimum intrinsic above its maximum at the same extent.
    MinimumAboveMaximum {
        /// The minimum asked: [`IntrinsicDimension::MinWidth`] or
        /// [`IntrinsicDimension::MinHeight`].
        minimum: IntrinsicDimension,
        /// The extent of the other axis both were asked at, in logical pixels.
        extent: f64,
        /// The minimum's answer.
        min: f64,
        /// The maximum's answer.
        max: f64,
    },
    /// A dry layout at the committed constraints that is not the committed size.
    DryLayout {
        /// The constraints of the committed layout.
        constraints: BoxConstraints,
        /// The size the dry layout predicted.
        predicted: Size,
        /// The size the layout committed.
        laid_out: Size,
    },
    /// A dry baseline at the committed constraints that is not the baseline the layout gives.
    DryBaseline {
        /// The constraints of the committed layout.
        constraints: BoxConstraints,
        /// The kind of baseline asked.
        baseline: TextBaseline,
        /// The distance from the top the dry baseline predicted, or `None` for no baseline.
        predicted: Option<f64>,
        /// The distance from the top after the layout, or `None` for no baseline.
        laid_out: Option<f64>,
    },
    /// A question the box failed to answer, so its prediction could not be compared.
    Failed {
        /// The question.
        question: Question,
        /// The error it failed with, as it displays: a `RenderError` travels through `?` and
        /// is not `Clone`, and a report is a value a test compares.
        error: String,
    },
}

/// A question the check asks a box.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum Question {
    /// An intrinsic, at an extent of the other axis.
    Intrinsic {
        /// The intrinsic asked.
        dimension: IntrinsicDimension,
        /// The extent of the other axis, in logical pixels.
        extent: f64,
    },
    /// The dry layout at the committed constraints.
    DryLayout,
    /// The dry baseline of a kind at the committed constraints.
    DryBaseline(TextBaseline),
    /// The baseline of a kind the committed layout gives a parent.
    ActualBaseline(TextBaseline),
}

impl fmt::Display for Question {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Intrinsic { dimension, extent } => write!(f, "{dimension:?} at {extent}"),
            Self::DryLayout => f.write_str("the dry layout"),
            Self::DryBaseline(baseline) => write!(f, "the dry {baseline:?} baseline"),
            Self::ActualBaseline(baseline) => write!(f, "the laid-out {baseline:?} baseline"),
        }
    }
}

impl fmt::Display for Misprediction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Intrinsic {
                dimension,
                extent,
                value,
            } => write!(f, "{dimension:?} at {extent} is {value}"),
            Self::MinimumAboveMaximum {
                minimum,
                extent,
                min,
                max,
            } => write!(
                f,
                "{minimum:?} at {extent} is {min}, above its maximum {max}"
            ),
            Self::DryLayout {
                constraints,
                predicted,
                laid_out,
            } => write!(
                f,
                "the dry layout at {constraints:?} is {predicted:?}, the layout {laid_out:?}"
            ),
            Self::DryBaseline {
                constraints,
                baseline,
                predicted,
                laid_out,
            } => write!(
                f,
                "the dry {baseline:?} baseline at {constraints:?} is {predicted:?}, the layout's \
                 {laid_out:?}"
            ),
            Self::Failed { question, error } => write!(f, "{question} failed: {error}"),
        }
    }
}

/// A [`Misprediction`] of one box.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct BoxMisprediction {
    /// The box.
    pub node: RenderId,
    /// The box's kind, as its description names it.
    pub kind: &'static str,
    /// What its prediction said.
    pub misprediction: Misprediction,
}

/// Every [`BoxMisprediction`] of a subtree, in the order of a depth-first walk from its root.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Mispredictions(Vec<BoxMisprediction>);

impl Mispredictions {
    /// The mispredictions, in the order of a depth-first walk.
    #[must_use]
    pub fn as_slice(&self) -> &[BoxMisprediction] {
        &self.0
    }
}

impl fmt::Display for Mispredictions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} prediction(s) disagree with the layout:",
            self.0.len()
        )?;
        for each in &self.0 {
            write!(
                f,
                "\n- {} {:?}: {}",
                each.kind, each.node, each.misprediction
            )?;
        }
        Ok(())
    }
}

impl std::error::Error for Mispredictions {}

/// Hold the predictions of every box of the subtree at `root` whose layout is current to its
/// layout: see the [module](self). A box that has never been laid out, needs layout or is
/// poisoned is not asked, nor is a box above one.
///
/// # Errors
///
/// [`Mispredictions`] listing each prediction that disagrees, or that the box failed to give.
pub fn check_predictions(owner: &mut PipelineOwner, root: RenderId) -> Result<(), Mispredictions> {
    let mut found = Vec::new();
    for (node, kind, constraints, size) in laid_out_boxes(owner, root) {
        let mut push = |misprediction| {
            found.push(BoxMisprediction {
                node,
                kind,
                misprediction,
            });
        };
        for misprediction in intrinsics(owner, node, constraints) {
            push(misprediction);
        }
        match owner.box_dry_layout_uncached(node, constraints) {
            Ok(predicted) if predicted == size => {}
            Ok(predicted) => push(Misprediction::DryLayout {
                constraints,
                predicted,
                laid_out: size,
            }),
            Err(error) => push(failed(Question::DryLayout, &error)),
        }
        for baseline in [TextBaseline::Alphabetic, TextBaseline::Ideographic] {
            let predicted = match owner.box_dry_baseline_uncached(node, constraints, baseline) {
                Ok(predicted) => predicted,
                Err(error) => {
                    push(failed(Question::DryBaseline(baseline), &error));
                    continue;
                }
            };
            let laid_out = match owner.box_actual_baseline(node, baseline) {
                Ok(laid_out) => laid_out,
                Err(error) => {
                    push(failed(Question::ActualBaseline(baseline), &error));
                    continue;
                }
            };
            if predicted != laid_out {
                push(Misprediction::DryBaseline {
                    constraints,
                    baseline,
                    predicted,
                    laid_out,
                });
            }
        }
    }
    if found.is_empty() {
        Ok(())
    } else {
        Err(Mispredictions(found))
    }
}

/// The boxes of the subtree at `root` whose layout is current, depth first: each with its kind,
/// the constraints it was laid out under and the size it committed. A node is not current when it
/// needs layout, when it is poisoned and stands in with its last committed size, or when a node
/// below it is not current.
fn laid_out_boxes(
    owner: &PipelineOwner,
    root: RenderId,
) -> Vec<(RenderId, &'static str, BoxConstraints, Size)> {
    let tree = owner.render_tree();
    // Depth first, each node with the index of its parent in `order`, so a child comes after
    // its parent.
    let mut order: Vec<(RenderId, Option<usize>)> = Vec::new();
    let mut pending = vec![(root, None)];
    while let Some((id, parent)) = pending.pop() {
        let Some(node) = tree.get(id) else {
            continue;
        };
        let index = order.len();
        order.push((id, parent));
        pending.extend(
            node.children()
                .iter()
                .rev()
                .map(|&child| (child, Some(index))),
        );
    }
    let mut stale: Vec<bool> = order
        .iter()
        .map(|&(id, _)| {
            tree.get(id).is_some_and(RenderNode::needs_layout) || owner.is_layout_poisoned(id)
        })
        .collect();
    // Backwards, so a child's staleness reaches its parent before the parent passes it on.
    for index in (0..order.len()).rev() {
        if stale[index]
            && let Some(parent) = order[index].1
        {
            stale[parent] = true;
        }
    }
    order
        .iter()
        .zip(stale)
        .filter(|&(_, stale)| !stale)
        .filter_map(|(&(id, _), _)| {
            let node = tree.get(id)?;
            let state = node.as_box()?.state();
            Some((id, node.kind(), *state.constraints()?, state.geometry()?))
        })
        .collect()
}

/// The intrinsics of `node` that are not finite, negative, or a minimum above its maximum.
fn intrinsics(
    owner: &mut PipelineOwner,
    node: RenderId,
    constraints: BoxConstraints,
) -> Vec<Misprediction> {
    let widths = (IntrinsicDimension::MinWidth, IntrinsicDimension::MaxWidth);
    let heights = (IntrinsicDimension::MinHeight, IntrinsicDimension::MaxHeight);
    let mut asked = vec![(widths, f64::INFINITY), (heights, f64::INFINITY)];
    if constraints.has_bounded_height() {
        asked.push((widths, constraints.max_height));
    }
    if constraints.has_bounded_width() {
        asked.push((heights, constraints.max_width));
    }
    let mut found = Vec::new();
    for ((minimum, maximum), extent) in asked {
        let mut answer =
            |dimension| match owner.box_intrinsic_dimension_uncached(node, dimension, extent) {
                Ok(value) if value.is_finite() && value >= 0.0 => Some(value),
                Ok(value) => {
                    found.push(Misprediction::Intrinsic {
                        dimension,
                        extent,
                        value,
                    });
                    None
                }
                Err(error) => {
                    found.push(failed(Question::Intrinsic { dimension, extent }, &error));
                    None
                }
            };
        let (min, max) = (answer(minimum), answer(maximum));
        if let (Some(min), Some(max)) = (min, max)
            && min > max
        {
            found.push(Misprediction::MinimumAboveMaximum {
                minimum,
                extent,
                min,
                max,
            });
        }
    }
    found
}

fn failed(question: Question, error: &crate::error::RenderError) -> Misprediction {
    Misprediction::Failed {
        question,
        error: error.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use std::fmt::{self, Write as _};

    use flui_foundation::RenderId;
    use flui_foundation::geometry::Size;

    use super::{BoxMisprediction, Misprediction, Mispredictions, Question};
    use crate::constraints::BoxConstraints;
    use crate::storage::IntrinsicDimension;
    use crate::traits::TextBaseline;

    /// Each misprediction says what was asked, at what, and both answers.
    ///
    /// Fails if a line leaves out or swaps a field of its misprediction.
    #[test]
    fn each_misprediction_says_what_it_compared() {
        let constraints = BoxConstraints::tight(Size::new(4.0, 3.0));
        let lines = [
            (
                Misprediction::Intrinsic {
                    dimension: IntrinsicDimension::MaxHeight,
                    extent: 2.0,
                    value: f64::INFINITY,
                },
                "MaxHeight at 2 is inf".to_owned(),
            ),
            (
                Misprediction::MinimumAboveMaximum {
                    minimum: IntrinsicDimension::MinWidth,
                    extent: 2.0,
                    min: 5.0,
                    max: 4.0,
                },
                "MinWidth at 2 is 5, above its maximum 4".to_owned(),
            ),
            (
                Misprediction::DryLayout {
                    constraints,
                    predicted: Size::new(1.0, 2.0),
                    laid_out: Size::new(4.0, 3.0),
                },
                format!(
                    "the dry layout at {constraints:?} is {:?}, the layout {:?}",
                    Size::new(1.0, 2.0),
                    Size::new(4.0, 3.0)
                ),
            ),
            (
                Misprediction::DryBaseline {
                    constraints,
                    baseline: TextBaseline::Ideographic,
                    predicted: None,
                    laid_out: Some(2.0),
                },
                format!(
                    "the dry Ideographic baseline at {constraints:?} is None, the layout's Some(2.0)"
                ),
            ),
            (
                Misprediction::Failed {
                    question: Question::Intrinsic {
                        dimension: IntrinsicDimension::MinHeight,
                        extent: 4.0,
                    },
                    error: "refused".to_owned(),
                },
                "MinHeight at 4 failed: refused".to_owned(),
            ),
            (
                Misprediction::Failed {
                    question: Question::DryLayout,
                    error: "refused".to_owned(),
                },
                "the dry layout failed: refused".to_owned(),
            ),
            (
                Misprediction::Failed {
                    question: Question::ActualBaseline(TextBaseline::Alphabetic),
                    error: "refused".to_owned(),
                },
                "the laid-out Alphabetic baseline failed: refused".to_owned(),
            ),
        ];
        for (misprediction, line) in lines {
            assert_eq!(misprediction.to_string(), line);
        }
    }

    /// A writer that accepts `left` writes and refuses the rest.
    struct RefusingAfter {
        left: usize,
    }

    impl fmt::Write for RefusingAfter {
        fn write_str(&mut self, _text: &str) -> fmt::Result {
            self.left = self.left.checked_sub(1).ok_or(fmt::Error)?;
            Ok(())
        }
    }

    /// A report written to a writer that fails at any write returns the failure.
    ///
    /// Fails if a write's failure is dropped or panics, the header's or a line's.
    #[test]
    fn a_failed_write_is_the_report_error() {
        let report = Mispredictions(vec![BoxMisprediction {
            node: RenderId::new(1),
            kind: "Leaf",
            misprediction: Misprediction::Failed {
                question: Question::DryLayout,
                error: "refused".to_owned(),
            },
        }]);
        let all = {
            let mut count = 0_usize;
            /// A writer that counts its writes.
            struct Counting<'a>(&'a mut usize);
            impl fmt::Write for Counting<'_> {
                fn write_str(&mut self, _text: &str) -> fmt::Result {
                    *self.0 += 1;
                    Ok(())
                }
            }
            write!(Counting(&mut count), "{report}")
                .expect("a counting writer accepts every write");
            count
        };
        for left in 0..all {
            assert!(
                write!(RefusingAfter { left }, "{report}").is_err(),
                "a writer that fails after {left} of {all} writes"
            );
        }
    }
}
