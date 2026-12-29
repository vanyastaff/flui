//! `MeshMotionLayer`: the mesh gradients of its subtree show a mesh that moves.

use flui_painting::styling::MeshGradient;

use crate::track::{MeshTrack, TrackTime};

/// Shows the mesh `track` has at each time in place of the one each
/// [`DrawOp::MeshGradient`](flui_painting::display_list::DrawOp::MeshGradient) of its subtree was
/// drawn with (ADR-0439 §2).
///
/// The box, the paint and the clips of a command stay its own. What the command draws bounds what
/// the layer shows: a subtree draws a mesh that fills the box it clips to, and then no motion leaves
/// what was drawn.
///
/// ```rust
/// use flui_layer::{Layer, MeshMotionLayer, MeshTrack, TrackTime};
/// use flui_painting::styling::{Color, MeshGradient};
///
/// let mesh = MeshGradient::try_even(2, [Color::RED; 4]).expect("two rows of two");
/// let layer = MeshMotionLayer::new(MeshTrack::still(mesh.clone()));
/// assert_eq!(layer.mesh_at(TrackTime::REST), mesh);
/// assert_eq!(Layer::from(layer).kind_name(), "MeshMotion");
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct MeshMotionLayer(MeshTrack);

impl MeshMotionLayer {
    /// Moves the mesh gradients of the subtree by `track`.
    #[inline]
    #[must_use]
    pub const fn new(track: MeshTrack) -> Self {
        Self(track)
    }

    /// The motion.
    #[inline]
    #[must_use]
    pub const fn track(&self) -> &MeshTrack {
        &self.0
    }

    /// The mesh at `at`: the one read the raster side takes at each tick.
    #[must_use]
    pub fn mesh_at(&self, at: TrackTime) -> MeshGradient {
        self.0.mesh_at(at)
    }
}
