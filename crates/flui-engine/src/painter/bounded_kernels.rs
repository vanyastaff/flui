//! The filter layers drawn by a kernel that bounds the stated one, each said
//! once (ADR-0447 §5).
//!
//! A blur or a morphology that a map turns or shears off the device axes is
//! drawn by the kernel whose box bounds it, which between the axes looks
//! narrower or wider than the one stated. A developer is told of the layer
//! when it is first drawn so, and again only after it was drawn as stated or
//! left the scene.

use flui_layer::{EntryAddress, Layer, Lineage, SceneVersion};
use rustc_hash::FxHashSet;

use super::FramePainter;
use crate::record::filter_chain::DrawnKernels;

/// The layers said, by their address: at most the filter layers of the scenes
/// this painter draws.
#[derive(Debug, Default)]
pub(crate) struct BoundedKernels {
    said: FxHashSet<EntryAddress>,
}

impl BoundedKernels {
    /// Notes that the filter layer at `at` is drawn with `kernels`; whether
    /// that is to be said.
    fn note(&mut self, at: EntryAddress, kernels: DrawnKernels) -> bool {
        match kernels {
            DrawnKernels::Stated => {
                self.said.remove(&at);
                false
            }
            DrawnKernels::Bounding { .. } => self.said.insert(at),
        }
    }

    /// Forgets the layers of `scene`'s lineage it holds no filter at. Costs
    /// one lookup for each layer said.
    fn forget_gone(&mut self, scene: &SceneVersion) {
        let lineage = scene.id().lineage();
        self.said.retain(|at| {
            at.node.lineage() != lineage
                || scene
                    .node(at.node)
                    .and_then(|node| node.content().effect_layer(at.entry))
                    .is_some_and(|layer| {
                        matches!(layer, Layer::ImageFilter(_) | Layer::BackdropFilter(_))
                    })
        });
    }

    /// Forgets the layers of `lineage`, which no target draws any more.
    fn drop_lineage(&mut self, lineage: Lineage) {
        self.said.retain(|at| at.node.lineage() != lineage);
    }
}

impl FramePainter {
    /// Notes how the kernels of the filter layer at `at` were drawn, and says
    /// so the first time one of them is drawn by the kernel that bounds it.
    pub(crate) fn note_kernels(&mut self, at: EntryAddress, kernels: DrawnKernels) {
        // Noted before the event: a subscriber is the application's code.
        if self.bounded_kernels.note(at, kernels)
            && let DrawnKernels::Bounding { stated, drawn } = kernels
        {
            tracing::debug!(
                event = "filter_kernel_bounded",
                node = ?at.node,
                entry = at.entry.get(),
                ?stated,
                ?drawn,
                "a filter's kernel is turned off the device axes: it is drawn by the one whose \
                 box bounds it"
            );
        }
    }

    /// Forgets the bounded kernels of filter layers `scene` no longer holds.
    pub(crate) fn forget_gone_filters(&mut self, scene: &SceneVersion) {
        self.bounded_kernels.forget_gone(scene);
    }

    /// Forgets the bounded kernels of `lineage`'s filter layers.
    pub(super) fn forget_filters_of(&mut self, lineage: Lineage) {
        self.bounded_kernels.drop_lineage(lineage);
    }
}
