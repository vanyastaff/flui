//! What containers keep painted over the edge a node scrolls to: read by a reveal, which stops short
//! of it, and by the audit of target sizes, which leaves it out of what a viewport can show.

use flui_foundation::RenderId;

use super::PipelineOwner;
use crate::traits::PinnedBefore;

impl PipelineOwner {
    /// How much of the viewport around `id`, in its logical pixels, `id`'s parent keeps covered
    /// before it once it is scrolled to the leading edge: the pinned headers laid out before it,
    /// or the sticky row of its section.
    ///
    /// The parent alone: a caller adds up the answers for a target and each node above it, as far
    /// as the viewport it scrolls. `0.0` where `id` has no parent or was not laid out.
    #[must_use]
    pub fn pinned_before(&self, id: RenderId) -> f64 {
        self.pinned_before_child(id).unwrap_or(0.0)
    }

    fn pinned_before_child(&self, id: RenderId) -> Option<f64> {
        let tree = self.render_tree();
        let parent = tree.get(tree.parent(id)?)?;
        let slot = parent.children().iter().position(|&child| child == id)?;
        let answer = parent.pinned_before_child(slot, tree.get(id)?.parent_data());
        Some(match answer {
            // An answer of another crate, so held to what a covered length can be.
            PinnedBefore::Extent(extent) if extent.is_finite() => extent.max(0.0),
            PinnedBefore::Children(slots) => parent
                .children()
                .get(slots)?
                .iter()
                .filter_map(|&sliver| self.sliver_layout(sliver))
                .map(|(_, geometry)| geometry.pinned_extent)
                .sum(),
            PinnedBefore::Extent(_) | PinnedBefore::Nothing => 0.0,
        })
    }
}
