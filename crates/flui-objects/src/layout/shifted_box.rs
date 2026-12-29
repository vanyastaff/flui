//! Where a box that aligns its child puts it.

use flui_foundation::geometry::{Offset, Size};
use flui_painting::Alignment;

/// `value` limited to the finite range: an overflowing offset or baseline
/// sum becomes `±f64::MAX` instead of publishing an infinite coordinate.
pub(crate) fn saturate(value: f64) -> f64 {
    value.clamp(-f64::MAX, f64::MAX)
}

/// The largest child offset an aligning box publishes along an axis. Offsets
/// add along the paint, semantics and hit-test walks, so `f64::MAX` itself is
/// not composable: two nested extremes would sum to infinity. This bound
/// leaves room for about a million nested levels, far beyond any tree.
const MAX_CHILD_OFFSET: f64 = f64::MAX / 1_048_576.0;

/// `offset` limited to the composable bound for a child spanning `extent`
/// along the axis; NaN stays NaN. A negative offset moves the far edge
/// (`offset + extent`) inward, so only the near edge bounds it; a positive
/// one must leave the far edge finite, so an oversized child leaves it less
/// room.
fn bound_offset(offset: f64, extent: f64) -> f64 {
    let forward = ((f64::MAX - extent.max(0.0)) / 1_048_576.0).clamp(0.0, MAX_CHILD_OFFSET);
    offset.clamp(-MAX_CHILD_OFFSET, forward)
}

/// Where `alignment` places a child of the size `child` in a box of the size `parent`.
///
/// Each component is limited to a composable bound: a finite but extreme alignment over a large
/// free space overflows the product, and offsets of nested boxes add.
pub(crate) fn aligned_offset(alignment: Alignment, parent: Size, child: Size) -> Offset {
    let offset = alignment.along_size(parent - child);
    Offset::new(
        bound_offset(offset.dx, child.width),
        bound_offset(offset.dy, child.height),
    )
}
