//! The nodes of a `.glb`: which stand at the root of its scene, and where each places what it names.

use flui_foundation::geometry::Matrix4;

use super::super::{
    camera::Camera3d,
    scene::{MeshInstance3d, Scene3d},
};
use super::{
    GlbError,
    json::{JsonObject, JsonValue},
    lights::{Lights, PlacedLight, light_scene},
    meshes::Parts,
};

const MAX_NODE_DEPTH: usize = 64;
const MAX_SCENE_INSTANCES: usize = 16_384;
/// Lights a file may place, far past what a scene draws: an application may choose among them.
const MAX_SCENE_LIGHTS: usize = 1_024;

/// The scene of `root`: what its nodes place, or every one of `meshes` as it stands where the file has
/// no node.
pub(super) fn place(root: &JsonObject, meshes: &[Parts]) -> Result<Scene3d, GlbError> {
    let nodes = root.get("nodes").and_then(JsonValue::as_arr).unwrap_or(&[]);
    let mut walk = Walk {
        nodes,
        meshes,
        lights: Lights::read(root),
        visited: vec![false; nodes.len()],
        scene: Scene3d::new(Camera3d::default()),
        placed_lights: Vec::new(),
    };
    if nodes.is_empty() {
        for mesh in meshes {
            walk.place_mesh(mesh, Matrix4::identity())?;
        }
    }
    for at in roots(root, nodes) {
        walk.visit(at, Matrix4::identity(), 0)?;
    }
    Ok(light_scene(walk.scene, walk.placed_lights))
}

/// The nodes the file's scene starts from, and in a file without a scene those that are no node's
/// child.
fn roots(root: &JsonObject, nodes: &[JsonValue]) -> Vec<usize> {
    let scene = root.get("scene").and_then(JsonValue::as_usize).unwrap_or(0);
    let listed = root.get("scenes").and_then(|scenes| {
        scenes
            .as_arr()?
            .get(scene)?
            .as_obj()?
            .get("nodes")?
            .as_arr()
    });
    if let Some(listed) = listed {
        let listed = listed.iter().filter_map(JsonValue::as_usize);
        return listed.filter(|&at| at < nodes.len()).collect();
    }
    let mut is_child = vec![false; nodes.len()];
    let children = nodes
        .iter()
        .filter_map(|node| node.as_obj()?.get("children")?.as_arr());
    for child in children.flatten().filter_map(JsonValue::as_usize) {
        if let Some(is_child) = is_child.get_mut(child) {
            *is_child = true;
        }
    }
    (0..nodes.len()).filter(|&at| !is_child[at]).collect()
}

/// A walk of the nodes from the roots down, and what it has placed so far.
struct Walk<'a> {
    nodes: &'a [JsonValue],
    meshes: &'a [Parts],
    lights: Lights,
    /// The nodes met. A node has one parent at most, so the second time is a cycle or a second parent.
    visited: Vec<bool>,
    scene: Scene3d,
    placed_lights: Vec<PlacedLight>,
}

impl Walk<'_> {
    /// Places what the node `at` and those below it name, under a parent that stands at `parent`.
    fn visit(&mut self, at: usize, parent: Matrix4, depth: usize) -> Result<(), GlbError> {
        let node = self.nodes.get(at).ok_or(GlbError::NodeHierarchyCycle)?;
        if depth > MAX_NODE_DEPTH || std::mem::replace(&mut self.visited[at], true) {
            return Err(GlbError::NodeHierarchyCycle);
        }
        let node = node.as_obj().ok_or(GlbError::MalformedChunk)?;
        let world = finite(parent * local_transform(node)?)?;

        let mesh = node.get("mesh").and_then(JsonValue::as_usize);
        if let Some(mesh) = mesh.and_then(|mesh| self.meshes.get(mesh)) {
            self.place_mesh(mesh, world)?;
        }
        if let Some(light) = self.lights.of_node(node, &world)? {
            if self.placed_lights.len() >= MAX_SCENE_LIGHTS {
                return Err(GlbError::MalformedChunk);
            }
            self.placed_lights.push(light);
        }
        let children = node.get("children").and_then(JsonValue::as_arr);
        for child in children.unwrap_or(&[]) {
            let child = child.as_usize().ok_or(GlbError::MalformedChunk)?;
            self.visit(child, world, depth + 1)?;
        }
        Ok(())
    }

    fn place_mesh(&mut self, parts: &Parts, world: Matrix4) -> Result<(), GlbError> {
        for (mesh, material) in parts {
            if self.scene.instances().len() >= MAX_SCENE_INSTANCES {
                return Err(GlbError::MalformedChunk);
            }
            let instance = MeshInstance3d::new(mesh.clone(), material.clone(), world);
            self.scene.push_instance(instance);
        }
        Ok(())
    }
}

/// The transform a node states: a matrix, or a scale, then a rotation, then a translation.
fn local_transform(node: &JsonObject) -> Result<Matrix4, GlbError> {
    if let Some(matrix) = node.get("matrix").and_then(JsonValue::as_f64_n::<16>) {
        return finite(Matrix4::from(matrix));
    }
    let [x, y, z] = node
        .get("translation")
        .and_then(JsonValue::as_f64_n)
        .unwrap_or([0.0; 3]);
    let rotation = node
        .get("rotation")
        .and_then(JsonValue::as_f64_n)
        .unwrap_or([0.0, 0.0, 0.0, 1.0]);
    let [width, height, depth] = node
        .get("scale")
        .and_then(JsonValue::as_f64_n)
        .unwrap_or([1.0; 3]);
    let turned = Matrix4::translation(x, y, z) * rotation_matrix(rotation)?;
    finite(turned * Matrix4::scaling(width, height, depth))
}

/// The rotation of the quaternion `x`, `y`, `z` and `w`, of any length but none.
fn rotation_matrix(quaternion: [f64; 4]) -> Result<Matrix4, GlbError> {
    let length = quaternion
        .iter()
        .map(|part| part * part)
        .sum::<f64>()
        .sqrt();
    if !length.is_finite() || length <= 1e-12 {
        return Err(GlbError::MalformedChunk);
    }
    let [x, y, z, w] = quaternion.map(|part| part / length);
    let (xx, yy, zz) = (x * x, y * y, z * z);
    let (xy, xz, yz) = (x * y, x * z, y * z);
    let (wx, wy, wz) = (w * x, w * y, w * z);
    #[rustfmt::skip]
    let columns = [
        1.0 - 2.0 * (yy + zz), 2.0 * (xy + wz), 2.0 * (xz - wy), 0.0,
        2.0 * (xy - wz), 1.0 - 2.0 * (xx + zz), 2.0 * (yz + wx), 0.0,
        2.0 * (xz + wy), 2.0 * (yz - wx), 1.0 - 2.0 * (xx + yy), 0.0,
        0.0, 0.0, 0.0, 1.0,
    ];
    Ok(Matrix4::from(columns))
}

/// `transform` where every number of it is finite, in the `f32` the shaders read too.
fn finite(transform: Matrix4) -> Result<Matrix4, GlbError> {
    if transform.m.iter().all(|part| (*part as f32).is_finite()) {
        Ok(transform)
    } else {
        Err(GlbError::MalformedChunk)
    }
}
