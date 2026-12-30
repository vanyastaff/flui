//! A light a node of a model holds, and the scene lit by such lights.

use flui_foundation::geometry::Matrix4;

use super::super::{
    light::{PointLight3d, SpotLight3d},
    scene::{DirectionalLight3d, Scene3d},
};

/// Where a light shines, before a node gives it a place.
#[derive(Clone, Copy, Debug)]
pub(in crate::scene3d) enum Shape {
    Directional,
    Point { range: f32 },
    Spot { range: f32, inner: f32, outer: f32 },
}

/// A light that shines from its node, along the `-z` of it where it has a direction.
#[derive(Clone, Copy, Debug)]
pub(in crate::scene3d) struct NodeLight {
    pub(in crate::scene3d) shape: Shape,
    pub(in crate::scene3d) color: [f32; 3],
    pub(in crate::scene3d) intensity: f32,
}

impl NodeLight {
    /// The light standing where `world` puts its node, and `None` where that leaves it no direction.
    pub(super) fn placed(&self, world: &Matrix4) -> Option<PlacedLight> {
        let position = [world.m[12], world.m[13], world.m[14]].map(|v| v as f32);
        let (color, intensity) = (self.color, self.intensity);
        Some(match self.shape {
            Shape::Point { range } => {
                PlacedLight::Point(PointLight3d::new(position, color, intensity).range(range))
            }
            Shape::Directional => PlacedLight::Directional(DirectionalLight3d::new(
                backward(world)?,
                color,
                intensity,
            )),
            Shape::Spot {
                range,
                inner,
                outer,
            } => {
                let spot = SpotLight3d::new(position, backward(world)?, color, intensity);
                PlacedLight::Spot(spot.range(range).cone(inner, outer))
            }
        })
    }
}

/// A light of a model in the scene's space.
pub(super) enum PlacedLight {
    Directional(DirectionalLight3d),
    Point(PointLight3d),
    Spot(SpotLight3d),
}

impl PlacedLight {
    pub(super) fn is_finite(&self) -> bool {
        match self {
            Self::Directional(light) => light.is_finite(),
            Self::Point(light) => light.is_finite(),
            Self::Spot(light) => light.is_finite(),
        }
    }
}

/// `scene` lit by `lights` alone, or by its own where there are none.
pub(super) fn lit(mut scene: Scene3d, lights: impl Iterator<Item = PlacedLight>) -> Scene3d {
    let mut directional = Vec::new();
    let mut has_lights = false;
    for light in lights {
        has_lights = true;
        match light {
            PlacedLight::Directional(light) => directional.push(light),
            PlacedLight::Point(light) => scene = scene.punctual_light(light),
            PlacedLight::Spot(light) => scene = scene.punctual_light(light),
        }
    }
    if has_lights {
        scene.with_lights(directional)
    } else {
        scene
    }
}

/// The unit direction `world` turns `-z` to, which a glTF light shines along; `None` where the
/// node's scale leaves no direction.
fn backward(world: &Matrix4) -> Option<[f32; 3]> {
    let [x, y, z] = [-world.m[8], -world.m[9], -world.m[10]];
    let length = x.hypot(y).hypot(z);
    (length > 0.0 && length.is_finite())
        .then(|| [x / length, y / length, z / length].map(|v| v as f32))
}
