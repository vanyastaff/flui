//! The lights a file states in `KHR_lights_punctual`: the `lights` its
//! extension lists, each placed in the scene by the nodes that name it.

use std::f32::consts::{FRAC_PI_2, FRAC_PI_4};

use flui_foundation::geometry::Matrix4;

use super::super::{
    light::{PointLight3d, SpotLight3d},
    scene::{DirectionalLight3d, Scene3d},
};
use super::{GlbError, JsonObject, JsonValue};

const EXTENSION: &str = "KHR_lights_punctual";

/// Where a light shines, before a node gives it a place.
#[derive(Clone, Copy)]
enum Shape {
    Directional,
    Point { range: f32 },
    Spot { range: f32, inner: f32, outer: f32 },
}

#[derive(Clone, Copy)]
struct Light {
    shape: Shape,
    color: [f32; 3],
    intensity: f32,
}

impl Light {
    /// The light `item` describes, `None` for a type the extension does not have.
    fn read(item: &JsonValue) -> Option<Self> {
        let light = item.as_obj()?;
        // The specification calls an absent range infinite, and exporters write `0` for the same.
        let range = light
            .get("range")
            .and_then(JsonValue::as_f32)
            .filter(|range| *range != 0.0)
            .unwrap_or(f32::INFINITY);
        let shape = match light.get("type")?.as_str()? {
            "directional" => Shape::Directional,
            "point" => Shape::Point { range },
            "spot" => {
                let cone = light.get("spot").and_then(JsonValue::as_obj);
                let angle = |name| cone.and_then(|cone| cone.get(name).and_then(JsonValue::as_f32));
                let outer = match angle("outerConeAngle") {
                    None => FRAC_PI_4,
                    // Half a circle a file rounds up is half a circle.
                    Some(outer) if (outer - FRAC_PI_2).abs() < 1e-3 => FRAC_PI_2,
                    Some(outer) => outer,
                };
                // Two equal angles are a hard edge.
                let inner = match angle("innerConeAngle") {
                    None => 0.0,
                    Some(inner) if inner == outer => outer.next_down(),
                    Some(inner) => inner,
                };
                Shape::Spot {
                    range,
                    inner,
                    outer,
                }
            }
            _ => return None,
        };
        Some(Self {
            shape,
            color: light
                .get("color")
                .and_then(JsonValue::as_f32_n::<3>)
                .unwrap_or([1.0; 3]),
            intensity: light
                .get("intensity")
                .and_then(JsonValue::as_f32)
                .unwrap_or(1.0),
        })
    }
}

/// The lights a file lists, by the index its nodes name them with.
pub(super) struct Lights(Vec<Option<Light>>);

impl Lights {
    pub(super) fn read(root: &JsonObject) -> Self {
        let listed = extension(root)
            .and_then(|lights| lights.get("lights"))
            .and_then(JsonValue::as_arr)
            .unwrap_or_default();
        Self(listed.iter().map(Light::read).collect::<Vec<_>>())
    }

    /// The light `node` names, standing where `world` puts the node. An index the file does not
    /// list names none, as a node's mesh index does.
    ///
    /// # Errors
    /// [`GlbError::MalformedChunk`] for values the light's type refuses.
    pub(super) fn of_node(
        &self,
        node: &JsonObject,
        world: &Matrix4,
    ) -> Result<Option<PlacedLight>, GlbError> {
        let light = extension(node)
            .and_then(|named| named.get("light"))
            .and_then(JsonValue::as_usize)
            .and_then(|index| *self.0.get(index)?);
        let Some(light) = light else {
            return Ok(None);
        };
        let position = [world.m[12], world.m[13], world.m[14]].map(|v| v as f32);
        let placed = match light.shape {
            Shape::Point { range } => {
                let point = PointLight3d::new(position, light.color, light.intensity).range(range);
                PlacedLight::Point(point)
            }
            Shape::Directional => {
                let Some(direction) = backward(world) else {
                    return Ok(None);
                };
                PlacedLight::Directional(DirectionalLight3d::new(
                    direction,
                    light.color,
                    light.intensity,
                ))
            }
            Shape::Spot {
                range,
                inner,
                outer,
            } => {
                let Some(direction) = backward(world) else {
                    return Ok(None);
                };
                let spot = SpotLight3d::new(position, direction, light.color, light.intensity);
                PlacedLight::Spot(spot.range(range).cone(inner, outer))
            }
        };
        if placed.is_finite() {
            Ok(Some(placed))
        } else {
            Err(GlbError::MalformedChunk)
        }
    }
}

/// A light of a file in the scene's space.
pub(super) enum PlacedLight {
    Directional(DirectionalLight3d),
    Point(PointLight3d),
    Spot(SpotLight3d),
}

impl PlacedLight {
    fn is_finite(&self) -> bool {
        match self {
            Self::Directional(light) => light.is_finite(),
            Self::Point(light) => light.is_finite(),
            Self::Spot(light) => light.is_finite(),
        }
    }
}

/// `scene` lit by `lights` alone, or by its own light where the file places none.
pub(super) fn light_scene(mut scene: Scene3d, lights: Vec<PlacedLight>) -> Scene3d {
    if lights.is_empty() {
        return scene;
    }
    let mut directional = Vec::new();
    for light in lights {
        match light {
            PlacedLight::Directional(light) => directional.push(light),
            PlacedLight::Point(light) => scene = scene.punctual_light(light),
            PlacedLight::Spot(light) => scene = scene.punctual_light(light),
        }
    }
    scene.with_lights(directional)
}

fn extension(of: &JsonObject) -> Option<&JsonObject> {
    of.get("extensions")?.as_obj()?.get(EXTENSION)?.as_obj()
}

/// The unit direction `world` turns `-z` to, which a glTF light shines along; `None` where the
/// node's scale leaves no direction.
fn backward(world: &Matrix4) -> Option<[f32; 3]> {
    let [x, y, z] = [-world.m[8], -world.m[9], -world.m[10]];
    let length = x.hypot(y).hypot(z);
    (length > 0.0 && length.is_finite())
        .then(|| [x / length, y / length, z / length].map(|v| v as f32))
}
