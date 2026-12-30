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

    /// The parts inside this one, each before those it holds.
    pub fn parts(&self) -> impl ExactSizeIterator<Item = Self> + use<'a> {
        let model = self.model;
        (self.root + 1..self.root().end).map(move |root| Self { model, root })
    }

    /// The first part called `name` inside this one: the hand of this arm, where each arm has a `Hand`.
    #[must_use]
    pub fn part(&self, name: &str) -> Option<Self> {
        self.parts().find(|part| part.name() == Some(name))
    }

    pub(super) fn nodes(&self) -> Range<usize> {
        self.root..self.root().end
    }

    fn root(&self) -> &'a Node {
        &self.model.nodes[self.root]
    }
}

impl Model3d {
    /// The parts of the model, one for each node of the file's scene, a part before those it holds. A file
    /// without nodes is one part without a name.
    pub fn parts(&self) -> impl ExactSizeIterator<Item = ModelPart3d<'_>> {
        let model = &self.parts;
        (0..model.nodes.len()).map(move |root| ModelPart3d { model, root })
    }

    /// The first of [`parts`](Self::parts) called `name`. Where several parts have the name, ask the part
    /// that holds the one meant: [`ModelPart3d::part`].
    #[must_use]
    pub fn part(&self, name: &str) -> Option<ModelPart3d<'_>> {
        self.parts().find(|part| part.name() == Some(name))
    }
}
