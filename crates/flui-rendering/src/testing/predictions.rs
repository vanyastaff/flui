//! What a box predicts about itself, held to what it lays out (ADR-0406 §4).
//!
//! A box answers three questions without laying out: its intrinsic sizes, its dry layout and its
//! dry baseline. A parent that sizes or aligns a child by them trusts that the layout agrees, so
//! a box whose prediction drifts from its `perform_layout` lays its parent out wrong while its own
//! layout looks right. [`check_predictions`] asks every laid-out box of a subtree each question
//! again at the constraints of its committed layout and compares:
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
//! The check is not on for every mount. The catalog of render objects
//! (`render_object_harness`) and the tables of a render object's own tests call it.

use std::fmt;

use flui_foundation::RenderId;
use flui_foundation::geometry::Size;

use crate::constraints::BoxConstraints;
use crate::pipeline::PipelineOwner;
use crate::storage::IntrinsicDimension;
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
        /// The question: `intrinsic`, `dry layout`, `dry baseline` or `actual baseline`.
        query: &'static str,
        /// The error it failed with.
        error: String,
    },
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
            Self::Failed { query, error } => write!(f, "the {query} query failed: {error}"),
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

/// Hold the predictions of every laid-out box of the subtree at `root` to its layout: see the
/// [module](self). A box that still needs layout, or has never been laid out, is not asked.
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
            Err(error) => push(failed("dry layout", &error)),
        }
        for baseline in [TextBaseline::Alphabetic, TextBaseline::Ideographic] {
            let predicted = match owner.box_dry_baseline_uncached(node, constraints, baseline) {
                Ok(predicted) => predicted,
                Err(error) => {
                    push(failed("dry baseline", &error));
                    continue;
                }
            };
            let laid_out = match owner.box_actual_baseline(node, baseline) {
                Ok(laid_out) => laid_out,
                Err(error) => {
                    push(failed("actual baseline", &error));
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

/// The boxes of the subtree at `root` with a committed layout that is current, depth first: each
/// with its kind, the constraints it was laid out under and the size it committed.
fn laid_out_boxes(
    owner: &PipelineOwner,
    root: RenderId,
) -> Vec<(RenderId, &'static str, BoxConstraints, Size)> {
    let tree = owner.render_tree();
    let mut boxes = Vec::new();
    let mut pending = vec![root];
    while let Some(id) = pending.pop() {
        let Some(node) = tree.get(id) else {
            continue;
        };
        pending.extend(node.children().iter().rev());
        if node.needs_layout() {
            continue;
        }
        let Some(entry) = node.as_box() else {
            continue;
        };
        if let (Some(&constraints), Some(size)) =
            (entry.state().constraints(), entry.state().geometry())
        {
            boxes.push((id, node.kind(), constraints, size));
        }
    }
    boxes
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
                    found.push(failed("intrinsic", &error));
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

fn failed(query: &'static str, error: &crate::error::RenderError) -> Misprediction {
    Misprediction::Failed {
        query,
        error: error.to_string(),
    }
}
