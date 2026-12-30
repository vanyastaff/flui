//! How a model stands at one moment, before it is a scene (ADR-0601).

use std::sync::Arc;

use super::{ModelParts, Place, Scene3d, animation::mix};
use crate::scene3d::morph::MorphWeights3d;

/// How a [`Model3d`](super::Model3d) stands: where each of its nodes is in the one that holds it, and how
/// much of each morph target shows. [`scene`](Self::scene) draws it.
///
/// Two poses of one model mix, which is how an animation fades into another. A pose holds what it needs
/// of its model, so an application may keep the one it showed last and fade from there, also when a fade
/// is cut short by the next:
///
/// ```
/// use std::time::Duration;
/// use flui_painting::scene3d::{Animation3d, ModelPose3d, Scene3d};
///
/// /// `share` goes from 0 to 1 while `next` takes over from what was `shown` when it started.
/// fn fade(shown: &ModelPose3d, next: Animation3d<'_>, time: Duration, share: f64) -> Option<Scene3d> {
///     let pose = shown.toward(&next.pose_at(time), share)?;
///     Some(pose.scene())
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
            weights: model.weights.clone(),
        }
    }

    /// The model as it stands in this pose. Its instances keep their numbers in every pose.
    #[must_use]
    pub fn scene(&self) -> Scene3d {
        self.model.shown(&self.places, &self.weights)
    }

    /// The pose `share` of the way from this one to `other`: this one at 0 and below, `other` at 1 and
    /// above, and this one for a `share` that is not a number. `None` where `other` is a pose of another
    /// model, whose nodes are not these.
    ///
    /// Each node goes straight in its place and its size and turns along the shorter arc, in the space of
    /// the node that holds it, and each weight goes straight. A part of the model one of the two leaves at
    /// rest goes to its rest, or from it.
    #[must_use]
    pub fn toward(&self, other: &Self, share: f64) -> Option<Self> {
        if !Arc::ptr_eq(&self.model, &other.model) {
            return None;
        }
        let share = if share > 0.0 { share.min(1.0) } else { 0.0 };
        let places = self.places.iter().zip(&other.places);
        let weights = self.weights.iter().zip(&other.weights);
        Some(Self {
            model: Arc::clone(&self.model),
            places: places.map(|(from, to)| from.toward(to, share)).collect(),
            weights: weights
                .map(|(from, to)| {
                    let shown = from.weights().iter().zip(to.weights());
                    MorphWeights3d::new(shown.map(|(from, to)| {
                        let [weight] = mix([f64::from(*from)], [f64::from(*to)], share);
                        weight as f32
                    }))
                })
                .collect(),
        })
    }
}
