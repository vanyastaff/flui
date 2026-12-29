//! A target that several layers draw their contents into, and what each of them shows of it.

use flui_foundation::geometry::Rect;

use super::{BlendMode, GroupClip, PendingOpacityLayer};
use crate::record::image_source::ImageColoring;

/// The target of layers that share one ([`crate::record::layer_share`]).
#[derive(Debug, Clone)]
pub(crate) struct SharedTarget {
    /// The region it holds, in device coordinates: every layer's.
    pub(crate) bounds: Rect<f64>,
    /// The layers that joined the first.
    pub(crate) others: Vec<OwnedQuad>,
}

/// A layer that draws in the target of another.
#[derive(Debug, Clone)]
pub(crate) struct OwnedQuad {
    pub(crate) bounds: Rect<f64>,
    pub(crate) opacity: f32,
    /// How it is mixed with what is under it.
    pub(crate) blend: BlendMode,
    /// Whether the sum with what is under it stays below one at every coverage, as that of the second half of a
    /// layer with a native view does ([`GroupHalf`](crate::record::compositor::GroupHalf)): the blender may add it then.
    pub(crate) never_clamps: bool,
    /// What becomes of its texels before that.
    pub(crate) coloring: Option<Box<ImageColoring>>,
    pub(crate) clip: Option<GroupClip>,
}

/// The part of its target one layer shows, and how.
#[derive(Debug, Clone, Copy)]
pub(crate) struct LayerQuad<'a> {
    pub(crate) bounds: Rect<f64>,
    pub(crate) opacity: f32,
    /// How it is mixed with what is under it.
    pub(crate) blend: BlendMode,
    /// Whether the sum with what is under it stays below one at every coverage, as that of the second half of a
    /// layer with a native view does ([`GroupHalf`](crate::record::compositor::GroupHalf)): the blender may add it then.
    pub(crate) never_clamps: bool,
    /// What becomes of its texels before that.
    pub(crate) coloring: Option<&'a ImageColoring>,
    pub(crate) clip: Option<&'a GroupClip>,
}

impl PendingOpacityLayer {
    /// The region its target holds: its own, or that of every layer that shares it.
    pub(crate) fn target(&self) -> Rect<f64> {
        self.shared
            .as_ref()
            .map_or(self.bounds, |shared| shared.bounds)
    }

    /// What is composited from its target: its own part, and that of each layer that shares it.
    pub(crate) fn quads(&self) -> impl Iterator<Item = LayerQuad<'_>> {
        let own = LayerQuad {
            bounds: self.bounds,
            opacity: self.opacity,
            blend: self.blend,
            never_clamps: self.half.is_some(),
            coloring: self.coloring.as_deref(),
            clip: self.composite_clip.as_ref(),
        };
        let others = self.shared.iter().flat_map(|shared| &shared.others);
        std::iter::once(own).chain(others.map(|other| LayerQuad {
            bounds: other.bounds,
            opacity: other.opacity,
            blend: other.blend,
            never_clamps: other.never_clamps,
            coloring: other.coloring.as_deref(),
            clip: other.clip.as_ref(),
        }))
    }
}
