//! What the last semantics pass did, read by tests that hold a pass's cost.

use super::{AssembledSemantics, PipelineOwner, SemanticsChild, regions::AssemblyRegions};

/// What one semantics pass that assembled a tree did for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct SemanticsAssembly {
    /// The render nodes the walk described: the marked ones, all above them, and the subtrees
    /// whose semantics it could not keep.
    pub described: usize,
    /// The semantics nodes it built of them.
    pub built: usize,
    /// The subtrees the walk took from the last pass on its way, their nodes neither described nor
    /// built. One beside nodes it described only to come below them is not counted: it is not
    /// looked at.
    pub kept: usize,
    /// How many of those it took together with the ones beside them.
    pub kept_in_runs: usize,
    /// Part of the tree is the last pass's.
    pub(super) passed_over: bool,
}

impl SemanticsAssembly {
    pub(super) fn of(
        assembled_semantics: &AssembledSemantics<'_>,
        regions: &AssemblyRegions<'_>,
    ) -> Self {
        // A built tree is as deep as the render tree that formed it, so the walk has a stack of
        // its own.
        let mut built = 0;
        let mut pending = Vec::new_in(regions.arena);
        pending.extend(assembled_semantics.roots());
        while let Some(node) = pending.pop() {
            built += 1;
            pending.extend(node.children.iter().filter_map(|child| match child {
                SemanticsChild::Built(child) => Some(&**child),
                SemanticsChild::Kept(_) | SemanticsChild::Run(_) => None,
            }));
        }
        Self {
            described: regions.described,
            built,
            kept: regions.kept_subtrees,
            kept_in_runs: regions.kept_in_runs,
            passed_over: regions.kept_subtrees > 0 || !regions.standing.nodes.is_empty(),
        }
    }
}

impl PipelineOwner {
    /// What the last semantics pass that ran did; `None` when it found nothing to assemble, only
    /// re-published, or failed.
    #[must_use]
    pub fn last_semantics_assembly(&self) -> Option<SemanticsAssembly> {
        self.last_semantics_assembly
    }
}
