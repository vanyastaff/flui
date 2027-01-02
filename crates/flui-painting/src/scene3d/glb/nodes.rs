//! The nodes of a `.glb`: which stand at the root of its scene, what each holds, and where.

use flui_foundation::geometry::{Matrix4, UnitQuaternion};

use super::super::{
    camera::Camera3d,
    mesh::MAX_MESH_INDICES,
    model::{InstanceAnchor, InstanceMotion, Node, NodeLight, Place, Pose},
    morph::MorphWeights3d,
    scene::{MeshInstance3d, Scene3d},
};
use super::{
    GlbError, MAX_GLB_TOTAL_VERTICES,
    json::{JsonObject, JsonValue, whole_number},
    lights::Lights,
    meshes::Parts,
    targets::MAX_MORPH_OFFSETS,
};

const MAX_NODE_DEPTH: usize = 64;
const MAX_SCENE_INSTANCES: usize = 16_384;
/// Lights a file may place, far past what a scene draws: an application may choose among them.
const MAX_SCENE_LIGHTS: usize = 1_024;

/// The nodes of a file's scene and what they hold, the instances of `scene` not yet put in their place.
pub(super) struct PlacedNodes {
    pub(super) scene: Scene3d,
    /// In the order of a walk down from the roots: what a node holds follows it, up to its `end`.
    pub(super) nodes: Vec<Node>,
    /// What moves each instance of `scene`: one of `nodes`, or a skin by its index in the file.
    pub(super) instance_motions: Vec<InstanceMotion>,
    /// The nodes that hold a mesh with morph targets, ascending, and how much each shows of them at rest.
    pub(super) weights: Vec<(usize, MorphWeights3d)>,
    pub(super) lights: Vec<(usize, NodeLight)>,
    /// Which of `nodes` each node of the file is, `None` for one outside its scene.
    pub(super) of_file: Vec<Option<usize>>,
}

/// What the scene of `root` holds: what its nodes name, or every one of `meshes` as it stands where the
/// file has no node.
pub(super) fn place(root: &JsonObject, meshes: &[Parts]) -> Result<PlacedNodes, GlbError> {
    let nodes = root.get("nodes").and_then(JsonValue::as_arr).unwrap_or(&[]);
    let mut walk = Walk {
        nodes,
        meshes,
        lights: Lights::read(root),
        bent: [0; 3],
        placed_nodes: PlacedNodes {
            scene: Scene3d::new(Camera3d::default()),
            nodes: Vec::new(),
            instance_motions: Vec::new(),
            weights: Vec::new(),
            lights: Vec::new(),
            of_file: vec![None; nodes.len()],
        },
    };
    if nodes.is_empty() {
        walk.placed_nodes.nodes.push(Node {
            name: None,
            parent: None,
            end: 1,
            place: Place::Fixed(Matrix4::IDENTITY),
        });
        for mesh in meshes {
            walk.hold(mesh, 0, None, &JsonObject::default())?;
        }
    }
    for at in roots(root, nodes)? {
        walk.visit(at, None, 0)?;
    }
    Ok(walk.placed_nodes)
}

/// The nodes the file's scene starts from, and in a file without a scene those that are no node's
/// child.
fn roots(root: &JsonObject, nodes: &[JsonValue]) -> Result<Vec<usize>, GlbError> {
    let scene = whole_number(root, "scene")?.unwrap_or(0);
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
        return Ok(listed.filter(|&at| at < nodes.len()).collect());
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
    Ok((0..nodes.len()).filter(|&at| !is_child[at]).collect())
}

/// A walk of the nodes of a file from its roots down.
struct Walk<'a> {
    nodes: &'a [JsonValue],
    meshes: &'a [Parts],
    lights: Lights,
    /// The vertices, the indices and the offsets of the instances that bend, each of which is bent and looked
    /// through on its own.
    bent: [usize; 3],
    placed_nodes: PlacedNodes,
}

impl Walk<'_> {
    /// Takes in the node `at` of the file, held by the node `parent` of the model, and those below it. A
    /// node has one parent at most, so one met again is a cycle or has two.
    fn visit(&mut self, at: usize, parent: Option<usize>, depth: usize) -> Result<(), GlbError> {
        let stated = self.nodes.get(at).ok_or(GlbError::NodeHierarchyCycle)?;
        if depth > MAX_NODE_DEPTH || self.placed_nodes.of_file[at].is_some() {
            return Err(GlbError::NodeHierarchyCycle);
        }
        let stated = stated.as_obj().ok_or(GlbError::MalformedChunk)?;
        let node = self.placed_nodes.nodes.len();
        self.placed_nodes.of_file[at] = Some(node);
        self.placed_nodes.nodes.push(Node {
            name: (stated.get("name").and_then(JsonValue::as_str)).map(Box::from),
            parent,
            end: node + 1,
            place: read_place(stated)?,
        });

        let mesh = whole_number(stated, "mesh")?;
        let skin = whole_number(stated, "skin")?;
        if let Some(mesh) = mesh.and_then(|mesh| self.meshes.get(mesh)) {
            self.hold(mesh, node, skin, stated)?;
        }
        if let Some(light) = self.lights.of_node(stated)? {
            if self.placed_nodes.lights.len() >= MAX_SCENE_LIGHTS {
                return Err(GlbError::MalformedChunk);
            }
            self.placed_nodes.lights.push((node, light));
        }
        let children = stated.get("children").and_then(JsonValue::as_arr);
        for child in children.unwrap_or(&[]) {
            let child = child.as_usize().ok_or(GlbError::MalformedChunk)?;
            self.visit(child, Some(node), depth + 1)?;
        }
        self.placed_nodes.nodes[node].end = self.placed_nodes.nodes.len();
        Ok(())
    }

    /// Gives the node `node` of the model, which the file states as `stated`, the mesh of `parts`, which
    /// follows `skin` where it has joints.
    fn hold(
        &mut self,
        parts: &Parts,
        node: usize,
        skin: Option<usize>,
        stated: &JsonObject,
    ) -> Result<(), GlbError> {
        let weights = parts.weights_in(stated)?.map(|weights| {
            self.placed_nodes.weights.push((node, weights));
            self.placed_nodes.weights.len() - 1
        });
        for (mesh, material) in &parts.primitives {
            if self.placed_nodes.instance_motions.len() >= MAX_SCENE_INSTANCES {
                return Err(GlbError::MalformedChunk);
            }
            let instance = MeshInstance3d::new(mesh.clone(), material.clone(), Matrix4::IDENTITY);
            self.placed_nodes.scene.push_instance(instance);
            let skin = skin.filter(|_| mesh.skin().is_some());
            let weights = weights.filter(|_| mesh.morph().is_some());
            if skin.is_some() || weights.is_some() {
                self.bent[0] += mesh.vertices().len();
                self.bent[1] += mesh.indices().len();
                let targets = mesh.morph_targets().iter();
                // A target that moves nothing is looked at too.
                self.bent[2] += targets.map(|one| one.offsets().len() + 1).sum::<usize>();
                if self.bent[0] > MAX_GLB_TOTAL_VERTICES
                    || self.bent[1] > MAX_MESH_INDICES
                    || self.bent[2] > MAX_MORPH_OFFSETS
                {
                    return Err(GlbError::InvalidAccessor);
                }
            }
            self.placed_nodes.instance_motions.push(InstanceMotion {
                by: skin.map_or(InstanceAnchor::Node(node), InstanceAnchor::Skin),
                weights,
            });
        }
        Ok(())
    }
}

/// Where a node says it stands: by a matrix, or by a scale, then a rotation, then a translation.
fn read_place(node: &JsonObject) -> Result<Place, GlbError> {
    if let Some(matrix) = node.get("matrix").and_then(JsonValue::as_f64_n::<16>) {
        return Ok(Place::Fixed(Matrix4::from(matrix)));
    }
    let vector = |name| node.get(name).and_then(JsonValue::as_f64_n::<3>);
    let rotation = match node.get("rotation").and_then(JsonValue::as_f64_n) {
        Some(parts) => UnitQuaternion::try_new(parts).ok_or(GlbError::MalformedChunk)?,
        None => UnitQuaternion::IDENTITY,
    };
    Ok(Place::Posed(Pose {
        translation: vector("translation").unwrap_or([0.0; 3]),
        rotation,
        scale: vector("scale").unwrap_or([1.0; 3]),
    }))
}
