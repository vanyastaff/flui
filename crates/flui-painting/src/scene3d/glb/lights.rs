//! The lights a file states in `KHR_lights_punctual`: the `lights` its
//! extension lists, for the nodes that name them.

use std::f32::consts::{FRAC_PI_2, FRAC_PI_4};

use super::super::model::{NodeLight, Shape};
use super::{
    GlbError,
    json::{JsonObject, JsonValue, extension, whole_number},
};

const EXTENSION: &str = "KHR_lights_punctual";

/// The light `item` describes, `None` for a type the extension does not have.
fn read(item: &JsonValue) -> Option<NodeLight> {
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
    Some(NodeLight {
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

/// The lights a file lists, by the index its nodes name them with.
pub(super) struct Lights(Vec<Option<NodeLight>>);

impl Lights {
    pub(super) fn read(root: &JsonObject) -> Self {
        let listed = extension(root, EXTENSION)
            .and_then(|lights| lights.get("lights"))
            .and_then(JsonValue::as_arr)
            .unwrap_or_default();
        Self(listed.iter().map(read).collect::<Vec<_>>())
    }

    /// The light `node` names. An index the file does not list names none, as a node's mesh index does.
    pub(super) fn of_node(&self, node: &JsonObject) -> Result<Option<NodeLight>, GlbError> {
        let Some(named) = extension(node, EXTENSION) else {
            return Ok(None);
        };
        let light = whole_number(named, "light")?;
        Ok(light.and_then(|at| *self.0.get(at)?))
    }
}
