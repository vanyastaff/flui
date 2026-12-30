//! Native 3D-in-UI scene types, binary glTF 2.0 (`.glb`) loader, SAH BVH
//! raycaster, and 3D-projected 2D card definitions.
//!
//! Covers both directions of FLUI's unified 2D/3D pipeline:
//! - **3D-in-2D** ([`Scene3d`]): PBR microfacet meshes, directional, point
//!   and spot lights that cast shadows, image-based light,
//!   `.glb` assets and their animations ([`Model3d`]), and live 2D [`DisplayList`](crate::DisplayList)
//!   surfaces, drawn into an image of the scene's own at one or four samples.
//! - **2D-in-3D** ([`CardScene3d`], [`Card3d`]): 2D `DisplayList` and `Image`
//!   cards placed in 3D space under `4x4` [`Matrix4`](flui_foundation::geometry::Matrix4)
//!   transforms with hardware `Depth32Float` Z-testing, order-independent
//!   transparency, and optional [`FragmentShader`](crate::paint::FragmentShader)s.

mod alpha;
mod bent;
mod bent_rays;
mod bvh;
mod camera;
mod environment_map;
mod glb;
mod light;
mod mesh;
mod mesh_joints;
mod model;
mod morph;
mod placement;
mod radiance;
mod scene;
mod second_uvs;
mod shown;
mod skin;
mod surface;
mod texture_wrap;
mod vertex_color;

pub use alpha::AlphaMode;
pub use bvh::{CardHit, MeshBvh, MeshHit, Ray3d, SceneHit};
pub use camera::{Camera3d, Projection3d};
pub use environment_map::EnvironmentMap;
pub use glb::{GlbError, MAX_GLB_PRIMITIVES, MAX_GLB_TOTAL_VERTICES, ModelFile3d, NeededFile3d};
pub use light::{MAX_PUNCTUAL_LIGHTS, PointLight3d, PunctualLight3d, SpotLight3d};
pub use mesh::{Mesh3d, MeshError, Vertex3d};
pub use mesh_joints::{MAX_VERTEX_JOINTS, MeshJoints, VertexJoints};
pub use model::{Animation3d, Model3d, ModelPart3d, ModelPose3d};
pub use morph::{MorphTarget3d, MorphWeights3d, VertexOffset3d};
pub use radiance::{EnvironmentMapError, RadianceSh9};
pub use scene::{
    Card3d, CardScene3d, DirectionalLight3d, EnvironmentLight3d, MAX_SURFACE_DEPTH, MeshInstance3d,
    PbrMaterial, Scene3d, SurfaceContent, SurfaceDepthError, SurfacePicture,
};
pub use second_uvs::{MaterialMap, MaterialMaps, SecondMaps};
pub use shown::ShownPart;
pub use skin::SkinPose3d;
pub use surface::{LayerSurface, MeshSurfaceId};
pub use texture_wrap::TextureWrap;
pub use vertex_color::VertexColor3d;
