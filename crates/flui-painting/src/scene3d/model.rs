//! A 3D model as its file describes it: nodes that hold each other, what each of them places, and the
//! animations that move them (ADR-0588).

use std::{sync::Arc, time::Duration};

use flui_foundation::geometry::{Matrix4, UnitQuaternion};

use super::{
    morph::MorphWeights3d,
    scene::{InstancePlace, Scene3d},
    skin::SkinPose3d,
};

mod animation;
mod light;
mod part;
mod pose;

use animation::mix;
pub(super) use animation::{Channel, Interpolation, Keys, Motion, Track};
pub(super) use light::{NodeLight, Shape};
pub use part::ModelPart3d;
pub use pose::ModelPose3d;

/// A model with the nodes it is made of, for one that moves: [`Scene3d`] is what it shows at one moment.
///
/// A clone shares everything, so an application reads a file once and asks for a scene in each frame:
///
/// ```
/// use std::time::Duration;
/// use flui_painting::scene3d::{Model3d, Scene3d};
///
/// fn shown(model: &Model3d, since_start: Duration) -> Scene3d {
///     match model.animation("Walk") {
///         Some(walk) => walk.scene_at(since_start),
///         None => model.scene(),
///     }
/// }
/// ```
#[derive(Clone, Debug)]
pub struct Model3d {
    parts: Arc<ModelParts>,
}

/// What a [`Model3d`] is made of.
#[derive(Debug)]
pub(super) struct ModelParts {
    /// The scene without the lights of the model, its instances not yet put in their place.
    pub(super) scene: Scene3d,
    /// In the order of a walk down from the roots: what a node holds follows it, up to its `end`.
    pub(super) nodes: Vec<Node>,
    /// What moves each instance of `scene`.
    pub(super) instance_motions: Vec<InstanceMotion>,
    pub(super) skins: Vec<Skin>,
    /// The nodes that hold a mesh with morph targets, ascending, and how much each shows of them at rest.
    pub(super) weights: Vec<(usize, MorphWeights3d)>,
    pub(super) lights: Vec<(usize, NodeLight)>,
    pub(super) motions: Vec<Motion>,
}

/// What moves an instance of a model.
#[derive(Clone, Copy, Debug)]
pub(super) struct InstanceMotion {
    pub(super) by: InstanceAnchor,
    /// Which of the weights of the model shape its mesh.
    pub(super) weights: Option<usize>,
}

/// What puts an instance of a model in its place.
#[derive(Clone, Copy, Debug)]
pub(super) enum InstanceAnchor {
    /// The node that holds it.
    Node(usize),
    /// The joints of a skin, whatever node holds it.
    Skin(usize),
}

/// The nodes the vertices of a mesh follow.
#[derive(Debug)]
pub(super) struct Skin {
    pub(super) joints: Vec<Joint>,
}

/// A node, and the map to its space from that of the meshes made for it.
#[derive(Clone, Copy, Debug)]
pub(super) struct Joint {
    pub(super) node: usize,
    pub(super) inverse_bind: Matrix4,
}

impl Skin {
    /// The pose where the nodes stand at `transforms`, `None` where an `f32` cannot say it.
    fn pose(&self, transforms: &[Matrix4]) -> Option<SkinPose3d> {
        let maps = || {
            let joints = self.joints.iter();
            joints.map(|joint| transforms[joint.node] * joint.inverse_bind)
        };
        maps()
            .all(|map| is_drawable(&map))
            .then(|| SkinPose3d::new(maps()))
    }
}

/// A node of a model.
#[derive(Clone, Debug)]
pub(super) struct Node {
    /// The name the file gives it.
    pub(super) name: Option<Box<str>>,
    /// The node that holds this one, which stands before it in the model.
    pub(super) parent: Option<usize>,
    /// The one after the last that this node holds, by itself or through another: they follow it.
    pub(super) end: usize,
    pub(super) place: Place,
}

/// Where a node stands in the space of the one that holds it.
#[derive(Clone, Copy, Debug)]
pub(super) enum Place {
    /// As a matrix puts it, which no animation moves.
    Fixed(Matrix4),
    Posed(Pose),
}

/// A scale, then a rotation, then a translation.
#[derive(Clone, Copy, Debug)]
pub(super) struct Pose {
    pub(super) translation: [f64; 3],
    pub(super) rotation: UnitQuaternion,
    pub(super) scale: [f64; 3],
}

impl Place {
    /// The place between `a` (`t = 0`) and `b` (`t = 1`), two of the same node.
    fn lerp(a: &Self, b: &Self, t: f64) -> Self {
        match (a, b) {
            (Self::Posed(a), Self::Posed(b)) => Self::Posed(Pose {
                translation: mix(a.translation, b.translation, t),
                rotation: a.rotation.slerp(b.rotation, t),
                scale: mix(a.scale, b.scale, t),
            }),
            // No animation moves what a matrix placed, so the two are one.
            _ => *a,
        }
    }

    fn matrix(&self) -> Matrix4 {
        match *self {
            Self::Fixed(matrix) => matrix,
            Self::Posed(pose) => {
                let [x, y, z] = pose.translation;
                let [width, height, depth] = pose.scale;
                let turned = Matrix4::translation(x, y, z) * Matrix4::from(pose.rotation);
                turned * Matrix4::scaling(width, height, depth)
            }
        }
    }
}

impl ModelParts {
    /// Where each node stands in the one that holds it, at rest.
    fn places_at_rest(&self) -> Vec<Place> {
        self.nodes.iter().map(|node| node.place).collect()
    }

    /// Where each node stands in the scene, with the nodes at `places` in the ones that hold them.
    fn transforms(&self, places: &[Place]) -> Vec<Matrix4> {
        let mut transforms = Vec::with_capacity(places.len());
        for (node, place) in self.nodes.iter().zip(places) {
            let local = place.matrix();
            transforms.push(match node.parent {
                Some(parent) => transforms[parent] * local,
                None => local,
            });
        }
        transforms
    }

    /// The model with its nodes at `places` and its meshes shaped by `weights`.
    fn shown(&self, places: &[Place], weights: &[MorphWeights3d]) -> Scene3d {
        let transforms = self.transforms(places);
        let poses = self.skins.iter().map(|skin| skin.pose(&transforms));
        let poses: Vec<Option<SkinPose3d>> = poses.collect();
        let places = self.instance_motions.iter().map(|instance_motion| {
            let place = match instance_motion.by {
                InstanceAnchor::Node(node) => {
                    is_drawable(&transforms[node]).then_some((transforms[node], None))
                }
                InstanceAnchor::Skin(skin) => {
                    let pose = poses[skin].clone();
                    pose.map(|pose| (Matrix4::IDENTITY, Some(pose)))
                }
            };
            // It keeps its number among the instances, and nothing of it is drawn or met.
            let (transform, pose) = place.unwrap_or((Matrix4::scaling(0.0, 0.0, 0.0), None));
            InstancePlace {
                transform,
                pose,
                weights: instance_motion.weights.map(|at| weights[at].clone()),
            }
        });
        let scene = self.scene.with_places(places);
        let placed = |(node, light): &(usize, NodeLight)| {
            let world = &transforms[*node];
            is_drawable(world).then(|| light.placed(world)).flatten()
        };
        light::lit(scene, self.lights.iter().filter_map(placed))
    }
}

/// Whether every number of `transform` is finite in the `f32` the shaders read.
fn is_drawable(transform: &Matrix4) -> bool {
    transform.m.iter().all(|part| (*part as f32).is_finite())
}

impl Model3d {
    /// The model of `parts`. `None` where a light has a value none can have, or a node stands, at rest, where
    /// the `f32` the shaders read cannot say.
    pub(super) fn try_new(mut parts: ModelParts) -> Option<Self> {
        let at_rest = parts.transforms(&parts.places_at_rest());
        // A light is judged where it has a direction, which an animation may give its node only later.
        let is_sound = |(_, light): &(usize, NodeLight)| {
            let placed = light.placed(&Matrix4::IDENTITY);
            placed.is_some_and(|light| light.is_finite())
        };
        let is_posed = |skin: &Skin| skin.pose(&at_rest).is_some();
        if !at_rest.iter().all(is_drawable)
            || !parts.skins.iter().all(is_posed)
            || !parts.lights.iter().all(is_sound)
        {
            return None;
        }
        let shines = |(node, light): &(usize, NodeLight)| light.placed(&at_rest[*node]).is_some();
        if parts.lights.iter().any(shines) {
            // A moment that leaves them no direction is dark, and not lit by the scene's own light.
            parts.scene = parts.scene.with_lights(Vec::new());
        }
        Some(Self {
            parts: Arc::new(parts),
        })
    }

    /// The model at rest, as [`Scene3d::from_glb_bytes`] reads it.
    #[must_use]
    pub fn scene(&self) -> Scene3d {
        self.pose().scene()
    }

    /// The pose of the model at rest, for an animation to fade in from or out to.
    #[must_use]
    pub fn pose(&self) -> ModelPose3d {
        ModelPose3d::at_rest(&self.parts)
    }

    /// The animations of the model, in the order of its file.
    pub fn animations(&self) -> impl ExactSizeIterator<Item = Animation3d<'_>> {
        let model = &self.parts;
        let motions = model.motions.iter();
        motions.map(move |motion| Animation3d { model, motion })
    }

    /// The first animation called `name`.
    #[must_use]
    pub fn animation(&self, name: &str) -> Option<Animation3d<'_>> {
        self.animations().find(|one| one.name() == Some(name))
    }
}

/// An animation of a [`Model3d`]: the scene it shows at each moment.
#[derive(Clone, Copy, Debug)]
pub struct Animation3d<'a> {
    model: &'a Arc<ModelParts>,
    motion: &'a Motion,
}

impl<'a> Animation3d<'a> {
    /// The name the file gives it.
    #[must_use]
    pub fn name(&self) -> Option<&'a str> {
        self.motion.name.as_deref()
    }

    /// The time of its last key, counted from its start, and at it the scene is that of the last key.
    #[must_use]
    pub fn duration(&self) -> Duration {
        self.motion.duration
    }

    /// The model `time` after the animation starts. A part of the model that the animation does not move
    /// is at rest, and one it moves stays at its last key once it is over: whether it starts again is
    /// the caller's to say, by the time it asks for.
    ///
    /// The instances keep their numbers from one scene to the next. One an animation carries past the
    /// numbers a shader has is not drawn while it is there, and a light so placed does not shine.
    #[must_use]
    pub fn scene_at(&self, time: Duration) -> Scene3d {
        self.pose_at(time).scene()
    }

    /// How the model stands `time` after the animation starts, to mix with another pose of it
    /// ([`ModelPose3d::lerp`]). [`scene_at`](Self::scene_at) is the scene of this pose.
    #[must_use]
    pub fn pose_at(&self, time: Duration) -> ModelPose3d {
        let mut pose = ModelPose3d::at_rest(self.model);
        let time = time.as_secs_f64();
        for channel in &self.motion.channels {
            match channel {
                Channel::Node { node, track } => {
                    if let Place::Posed(place) = &mut pose.places[*node] {
                        track.pose(place, time);
                    }
                }
                Channel::Weights { weights, keys } => {
                    pose.weights[*weights] =
                        MorphWeights3d::new(keys.row(time).map(|weight| weight as f32));
                }
            }
        }
        pose
    }
}
