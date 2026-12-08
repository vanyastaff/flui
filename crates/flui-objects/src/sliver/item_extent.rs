//! The extent a varied-extent list gives each item: the delegate that answers it, the
//! dimensions it may read, and how many answers one layout may ask for.
//!
//! [`RenderSliverVariedExtentList`](super::RenderSliverVariedExtentList) asks its
//! [`ItemExtentDelegate`] for the main-axis extent of an item, stores the answer in its offset
//! index and lays the item out at exactly that extent. An answer is asked once per item
//! between two invalidations (a change of delegate, or of dimensions the delegate reads), so a
//! delegate may be as costly as a text layout.

use std::any::Any;
use std::fmt;

use flui_rendering::constraints::SliverConstraints;

/// The most delegate calls one layout of a varied-extent list makes to learn every extent.
///
/// A list whose count is at most this asks every item not yet answered in one layout, so its
/// scroll extent is exact from that layout on. A list above it, or one whose count is endless
/// (`usize::MAX`, what a lazy element hands over for a builder its probe finds endless), asks
/// only the items its window reaches and estimates the rest, so its scroll extent is provisional
/// until every item is asked.
///
/// The limit bounds what one layout costs after an invalidation too, a resize included: a
/// delegate whose answers depend on the dimensions is asked again for every item on each
/// change of them. The perf scenario `varied_extent_list_eager_layout` of `flui-widgets` holds
/// the work of a layout at the limit. It is a budget of this list, not the bound on a window
/// whose end is unbounded.
pub const EAGER_EXTENT_LIMIT: usize = 10_000;

/// What an item's extent may depend on: the viewport's main-axis extent and the sliver's
/// cross-axis extent, in logical pixels.
///
/// The scroll offset and the extent of the slivers before this one are deliberately not here:
/// an answer that read them would change on every scroll and could not be kept, so the list
/// would ask its delegate again on each frame.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct ItemExtentDimensions {
    /// The viewport's extent along the scroll axis. Infinite in a shrink-wrapping viewport
    /// whose main axis is unbounded, where a delegate that reads it still answers a finite
    /// extent: an infinite answer fails the layout.
    pub viewport_main_axis_extent: f64,
    /// The sliver's extent across the scroll axis.
    pub cross_axis_extent: f64,
}

impl ItemExtentDimensions {
    /// The dimensions a layout under `constraints` hands the delegate.
    #[must_use]
    pub(crate) fn of(constraints: &SliverConstraints) -> Self {
        Self {
            viewport_main_axis_extent: constraints.viewport_main_axis_extent,
            cross_axis_extent: constraints.cross_axis_extent,
        }
    }
}

/// The main-axis extent of each item of a varied-extent list.
///
/// The list asks [`extent`](Self::extent) for an index below its item count only, and at most
/// once per item between two invalidations: a new delegate for which
/// [`should_relayout`](Self::should_relayout) answers true (or one of another type), or new
/// dimensions while [`depends_on_dimensions`](Self::depends_on_dimensions) answers true. An
/// item a smaller count removes is asked again when a larger count adds it back.
///
/// An answer must be finite and not negative. Any other answer fails the layout with a
/// contract violation, and the index and the answer go to a `tracing` error event.
pub trait ItemExtentDelegate: Any + fmt::Debug {
    /// The main-axis extent of the item at `index`, in logical pixels.
    fn extent(&self, index: usize, dimensions: &ItemExtentDimensions) -> f64;

    /// Whether [`extent`](Self::extent) reads its dimensions. False when it ignores them (a
    /// table of fixed heights), so a resize asks nothing again.
    fn depends_on_dimensions(&self) -> bool {
        true
    }

    /// Whether this delegate answers otherwise than `old`, which it replaces: true asks every
    /// item again. A delegate of another type replaces `old` with every answer asked again,
    /// whatever this returns.
    fn should_relayout(&self, old: &dyn ItemExtentDelegate) -> bool;
}

/// An authored source of extents, as the shared walk asks it: the answer for an index, and the
/// refusal a layout fails with when that answer is not finite or is negative.
pub(crate) trait ExtentAnswers {
    /// The main-axis extent of the item at `index`, in logical pixels.
    fn extent(&self, index: usize, dimensions: &ItemExtentDimensions) -> f64;

    /// The render object whose layout a refused answer fails, and why it fails.
    fn refusal(&self) -> (&'static str, &'static str);
}

/// A varied-extent list's delegate as an [`ExtentAnswers`].
pub(crate) struct ItemAnswers<'a>(pub(crate) &'a dyn ItemExtentDelegate);

impl ExtentAnswers for ItemAnswers<'_> {
    fn extent(&self, index: usize, dimensions: &ItemExtentDimensions) -> f64 {
        self.0.extent(index, dimensions)
    }

    fn refusal(&self) -> (&'static str, &'static str) {
        ("RenderSliverVariedExtentList", REFUSED_EXTENT)
    }
}

/// Why an answer of the delegate was refused: it was not finite, or it was negative.
pub(crate) const REFUSED_EXTENT: &str =
    "its item extent delegate answered an extent that is not finite or is negative";

/// The answer of `answers` for `index`, or the refusal of one that is not finite or is
/// negative, charged to the render object `answers` names.
pub(crate) fn asked_extent(
    answers: &dyn ExtentAnswers,
    index: usize,
    dimensions: &ItemExtentDimensions,
) -> flui_rendering::RenderResult<f64> {
    let extent = answers.extent(index, dimensions);
    if extent.is_finite() && extent >= 0.0 {
        return Ok(extent);
    }
    let (owner, refused) = answers.refusal();
    tracing::error!(
        owner,
        index,
        extent,
        "an authored extent is not finite or is negative"
    );
    Err(flui_rendering::RenderError::contract_violation(
        owner, refused,
    ))
}
