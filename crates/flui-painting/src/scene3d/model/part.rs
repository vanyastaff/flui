//! A part of a model, for a pose that is mixed there alone (ADR-0601 §4).

use std::{ops::Range, sync::Arc};

use super::{Model3d, ModelParts, Node};

/// A node of a [`Model3d`] and all it holds, by itself or through another: an arm with its hand, or the
/// whole of a figure above its hips. [`ModelPose3d::lerp_part`](super::ModelPose3d::lerp_part) mixes two
/// poses there alone.
#[derive(Clone, Copy, Debug)]
pub struct ModelPart3d<'a> {
    pub(super) model: &'a Arc<ModelParts>,
    /// The node that holds the others.
    root: usize,
}

impl<'a> ModelPart3d<'a> {
    /// The name the file gives the node that holds the others.
    #[must_use]
    pub fn name(&self) -> Option<&'a str> {
        self.root().name.as_deref()
    }

    pub(super) fn nodes(&self) -> Range<usize> {
        self.root..self.root().end
    }

    fn root(&self) -> &'a Node {
        &self.model.nodes[self.root]
    }
}

impl Model3d {
    /// The parts of the model, one for each of its nodes, a part before those it holds.
    pub fn parts(&self) -> impl ExactSizeIterator<Item = ModelPart3d<'_>> {
        let model = &self.parts;
        (0..model.nodes.len()).map(move |root| ModelPart3d { model, root })
    }

    /// The first part called `name`.
    #[must_use]
    pub fn part(&self, name: &str) -> Option<ModelPart3d<'_>> {
        self.parts().find(|part| part.name() == Some(name))
    }
}
