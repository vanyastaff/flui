//! Native 3D-in-UI scene types, binary glTF 2.0 (`.glb`) loader, SAH BVH
//! raycaster, and 3D-projected 2D card definitions.
//!
//! Covers both directions of FLUI's unified 2D/3D pipeline:
//! - **3D-in-2D** ([`Scene3d`]): PBR microfacet meshes, directional lights with
//!   shadow maps, `.glb` assets, and live 2D [`DisplayList`](crate::DisplayList)
//!   surfaces rendered into MSAA offscreen attachments inside `RenderGraph`.
//! - **2D-in-3D** ([`SpatialScene2d`], [`ProjectedCard2d`]): 2D `DisplayList`
//!   and `Image` layers projected in 3D space under full `4x4` [`Matrix4`](flui_foundation::geometry::Matrix4)
//!   transforms with hardware `Depth32Float` Z-testing, Weighted Blended OIT
//!   (`WBOIT`), and optional custom [`FragmentShader`](crate::paint::FragmentShader)s.

mod bvh;
mod camera;
mod glb;
mod mesh;
mod scene;

pub use bvh::{LocalMeshHit, MeshBvh, Ray3d, RaycastHit3d, SpatialHit2d};
pub use camera::{Camera3d, Projection3d};
pub use glb::GlbError;
pub use mesh::{Mesh3d, MeshError, Vertex3d};
pub use scene::{
    Card2dContent, DirectionalLight3d, EnvironmentLight3d, MeshInstance3d, PbrMaterial,
    ProjectedCard2d, Scene3d, SpatialScene2d, Surface2dSource,
};
