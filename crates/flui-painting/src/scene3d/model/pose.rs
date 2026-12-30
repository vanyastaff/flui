//! How a model stands at one moment, before it is a scene (ADR-0601).

use std::{ops::Range, sync::Arc};

use super::{ModelPart3d, ModelParts, Place, Scene3d, animation::mix};
use crate::scene3d::morph::MorphWeights3d;

/// How a [`Model3d`](super::Model3d) stands: where each of its nodes is in the one that holds it, and how
/// much of each morph target shows. [`scene`](Self::scene) draws it.
///
/// Two poses of one model mix, which is how an animation fades into another. A pose holds what it needs
/// of its model, so an application may keep the one it showed last, and a fade that is cut short by the
/// next one goes on from there:
///
/// ```
/// use std::time::Duration;
/// use flui_painting::scene3d::{Animation3d, ModelPose3d};
///
/// struct Figure {
///     /// What the last frame showed.
///     shown: ModelPose3d,
///     /// What it showed when the present animation started.
///     left: ModelPose3d,
/// }
///
/// impl Figure {
///     /// Another animation starts, also in the middle of a fade.
///     fn change(&mut self) {
///         self.left = self.shown.clone();
///     }
///
///     /// `next` at `time` since it started. It has taken over after a fifth of a second.
///     fn play(&mut self, next: Animation3d<'_>, time: Duration) {
///         let share = (time.as_secs_f64() / 0.2).min(1.0);
///         let pose = ModelPose3d::lerp(&self.left, &next.pose_at(time), share);
///         self.shown = pose.expect("two poses of one model");
///     }
/// }
/// ```
#[derive(Clone, Debug)]
pub struct ModelPose3d {
    model: Arc<ModelParts>,
    /// Where each node of the model stands in the one that holds it.
    pub(super) places: Vec<Place>,
    pub(super) weights: Vec<MorphWeights3d>,
}

impl ModelPose3d {
    pub(super) fn at_rest(model: &Arc<ModelParts>) -> Self {
        Self {
            model: Arc::clone(model),
            places: model.places_at_rest(),
            weights: (model.weights.iter())
                .map(|(_, weights)| weights.clone())
                .collect(),
        }
    }

    /// The model as it stands in this pose. Its instances keep their numbers in every pose.
    #[must_use]
    pub fn scene(&self) -> Scene3d {
        self.model.shown(&self.places, &self.weights)
    }

    /// The pose between `a` (`t = 0`) and `b` (`t = 1`), or `None` where they are poses of two models or `t`
    /// is not finite. A clone of a [`Model3d`](super::Model3d) is the same model. The same file read again is
    /// another, so an application that keeps a pose keeps its model too.
    ///
    /// Each node goes straight in its place and its size and turns along the shorter arc, in the space of
    /// the node that holds it, and each weight goes straight. A `t` outside `0.0..=1.0` goes on the same way.
    /// A part of the model one of the two leaves at rest goes to its rest, or from it.
    #[must_use]
    pub fn lerp(a: &Self, b: &Self, t: f64) -> Option<Self> {
        let every_node = 0..a.places.len();
        Self::lerp_nodes(a, b, every_node, t)
    }

    /// The pose of [`lerp`](Self::lerp) in `part`, and that of `a` in the rest of the model. `None` where
    /// `part` is one of another model, too. At `t = 1` the part goes by `b` alone: an arm waves over a walk.
    ///
    /// The nodes of the part stand in the one that holds them, so the arm goes with the walk. What a figure
    /// does in several parts is several mixes, the later over the earlier:
    ///
    /// ```
    /// use flui_painting::scene3d::{Model3d, ModelPose3d};
    ///
    /// /// The figure walks, waves with its whole trunk, and keeps its head as it walks.
    /// fn waving(figure: &Model3d, walk: &ModelPose3d, wave: &ModelPose3d) -> Option<ModelPose3d> {
    ///     let trunk = ModelPose3d::lerp_part(walk, wave, figure.part("Spine")?, 1.0)?;
    ///     ModelPose3d::lerp_part(&trunk, walk, figure.part("Head")?, 1.0)
    /// }
    /// ```
    ///
    /// Of a part inside another that was mixed before it, `t` is the way on from there: the trunk at a
    /// quarter and then the chest at a half is a chest at five eighths. For a chest at a half,
    /// mix it at 1 with the [`lerp`](Self::lerp) of the two at a half.
    ///
    /// A mesh with a skin stands where its joints do, and its morph weights go with the node that holds the
    /// mesh. Many files hold the mesh beside the joints, so the part of the head turns the head, and the
    /// part of the mesh's own node gives it the smile.
    #[must_use]
    pub fn lerp_part(a: &Self, b: &Self, part: ModelPart3d<'_>, t: f64) -> Option<Self> {
        if !Arc::ptr_eq(&a.model, part.model) {
            return None;
        }
        Self::lerp_nodes(a, b, part.nodes(), t)
    }

    /// The pose between `a` and `b` in `nodes`, and `a` in the others.
    fn lerp_nodes(a: &Self, b: &Self, nodes: Range<usize>, t: f64) -> Option<Self> {
        if !t.is_finite() || !Arc::ptr_eq(&a.model, &b.model) {
            return None;
        }
        let mut pose = a.clone();
        let places = pose.places.iter_mut().zip(&b.places);
        for (place, b) in places.take(nodes.end).skip(nodes.start) {
            *place = Place::lerp(place, b, t);
        }
        let weights = pose.weights.iter_mut().zip(&b.weights);
        for ((node, _), (shown, b)) in a.model.weights.iter().zip(weights) {
            if nodes.contains(node) {
                let mixed = shown.weights().iter().zip(b.weights());
                *shown = MorphWeights3d::new(mixed.map(|(a, b)| {
                    let [weight] = mix([f64::from(*a)], [f64::from(*b)], t);
                    weight as f32
                }));
            }
        }
        Some(pose)
    }
}
