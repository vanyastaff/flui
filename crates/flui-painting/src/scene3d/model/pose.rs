//! How a model stands at one moment, before it is a scene (ADR-0601).

use std::sync::Arc;

use super::{ModelParts, Place, Scene3d, animation::mix};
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
            weights: model.weights.clone(),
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
        if !t.is_finite() || !Arc::ptr_eq(&a.model, &b.model) {
            return None;
        }
        let places = a.places.iter().zip(&b.places);
        let weights = a.weights.iter().zip(&b.weights);
        Some(Self {
            model: Arc::clone(&a.model),
            places: places.map(|(a, b)| Place::lerp(a, b, t)).collect(),
            weights: weights
                .map(|(a, b)| {
                    let shown = a.weights().iter().zip(b.weights());
                    MorphWeights3d::new(shown.map(|(a, b)| {
                        let [weight] = mix([f64::from(*a)], [f64::from(*b)], t);
                        weight as f32
                    }))
                })
                .collect(),
        })
    }
}
