//! [`FramePaint`]: what a frame of a [`FrameRun`](super::FrameRun) painted,
//! read at the render-object depth (ADR-0400 §5).

use flui_layer::LayerTree;

use super::inspect;

/// The layers a frame painted, read through the layer kit's walkers
/// (`flui_layer::testing::inspect`). A frame that painted nothing reads as
/// empty: no opacity, no picture.
///
/// The counterpart of `flui_testing`'s `Frame::draw_commands` one depth
/// down: a render-object test asserts over owned values in Rust, with no
/// pattern language.
#[derive(Clone, Copy, Debug)]
pub struct FramePaint<'run> {
    tree: Option<&'run LayerTree>,
}

impl<'run> FramePaint<'run> {
    pub(super) fn of(tree: Option<&'run LayerTree>) -> Self {
        Self { tree }
    }

    /// The alpha of every opacity layer, in paint order (pre-order): empty
    /// when the frame composited no opacity.
    #[must_use]
    pub fn opacities(&self) -> Vec<f64> {
        self.tree.map_or_default(inspect::opacity_alphas)
    }

    /// How many picture layers the frame holds.
    #[must_use]
    pub fn pictures(&self) -> usize {
        self.tree.map_or(0, inspect::picture_count)
    }
}
