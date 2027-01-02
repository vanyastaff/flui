//! The skins a `.glb` lists: the nodes the meshes made for them follow.

use flui_foundation::geometry::Matrix4;

use super::super::model::{InstanceAnchor, Joint, Skin};
use super::{
    GlbError,
    buffers::Buffers,
    json::{JsonObject, JsonValue, whole_number},
    nodes::PlacedNodes,
};

/// The joints of all the skins of a file: as many as a vertex can name in one.
const MAX_JOINTS: usize = 1 << 16;

/// The skins `root` lists, by their index in the file. One that no instance of `placed_nodes`
/// follows has no joints: what it says may be of another scene.
pub(super) fn read_skins(
    root: &JsonObject,
    buffers: &Buffers<'_>,
    placed_nodes: &PlacedNodes,
) -> Result<Vec<Skin>, GlbError> {
    let listed = root.get("skins").and_then(JsonValue::as_arr).unwrap_or(&[]);
    let mut needed = vec![0; listed.len()];
    for (held, instance) in placed_nodes
        .instance_motions
        .iter()
        .zip(placed_nodes.scene.instances())
    {
        if let (InstanceAnchor::Skin(skin), Some(mesh)) = (held.by, instance.mesh.skin()) {
            let needed = needed.get_mut(skin).ok_or(GlbError::MalformedChunk)?;
            *needed = mesh.joint_count().max(*needed);
        }
    }
    let mut left = MAX_JOINTS;
    let read = |(skin, needed): (&JsonValue, usize)| {
        if needed == 0 {
            return Ok(Skin { joints: Vec::new() });
        }
        let skin = skin.as_obj().ok_or(GlbError::MalformedChunk)?;
        let skin = read_skin(skin, buffers, placed_nodes, &mut left)?;
        if skin.joints.len() < needed {
            return Err(GlbError::InvalidAccessor);
        }
        Ok(skin)
    };
    listed.iter().zip(needed).map(read).collect()
}

/// The skin `skin` states, its joints taken from the `left` ones.
fn read_skin(
    skin: &JsonObject,
    buffers: &Buffers<'_>,
    placed_nodes: &PlacedNodes,
    left: &mut usize,
) -> Result<Skin, GlbError> {
    let joints = skin.get("joints").and_then(JsonValue::as_arr);
    let joints = joints.ok_or(GlbError::MalformedChunk)?;
    let after = left.checked_sub(joints.len());
    *left = after.ok_or(GlbError::MalformedChunk)?;
    let inverse_binds = match whole_number(skin, "inverseBindMatrices")? {
        Some(at) => buffers.matrices(at, joints.len())?,
        None => vec![Matrix4::IDENTITY; joints.len()],
    };
    let joint = |(joint, inverse_bind): (&JsonValue, Matrix4)| {
        let of_file = joint.as_usize().ok_or(GlbError::MalformedChunk)?;
        let node = placed_nodes.of_file.get(of_file).copied().flatten();
        let node = node.ok_or(GlbError::MalformedChunk)?;
        Ok(Joint { node, inverse_bind })
    };
    let joints = joints.iter().zip(inverse_binds).map(joint);
    let joints = joints.collect::<Result<_, _>>()?;
    Ok(Skin { joints })
}
