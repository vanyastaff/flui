//! Tightly-packed `bytemuck::Pod` GPU vertex, instance and uniform layouts for
//! 3D PBR, shadow maps, and projective 2D-in-3D cards.

use bytemuck::{Pod, Zeroable};
use flui_painting::scene3d::{Mesh3d, Vertex3d, VertexColor3d};

/// A vertex of a mesh. A normal of two shorts and a tangent of four leave room for the colour (ADR-0607) and the
/// second set of texture coordinates (ADR-0611).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub(super) struct GpuVertex3d {
    pub(super) position: [f32; 3],
    /// Shares of 32 767 of the sides of an octahedron laid flat.
    pub(super) normal: [i16; 2],
    /// Shares of 32 767, the largest of the first three all of it; the last is the side of the bitangent.
    pub(super) tangent: [i16; 4],
    /// The first set and the second.
    pub(super) uvs: [[f32; 2]; 2],
    /// Linear shares of 65 535.
    pub(super) color: [u16; 4],
}

const _: () = assert!(std::mem::size_of::<GpuVertex3d>() == 48);

/// The whole of a short that counts in shares.
const WHOLE: f32 = 32_767.0;

/// The direction of `normal` as the place it has on an octahedron whose lower half is folded out over the corners of
/// a square. One of no length, or not finite, goes along `z`.
fn on_octahedron(normal: [f32; 3]) -> [i16; 2] {
    let [x, y, z] = normal;
    let sum = x.abs() + y.abs() + z.abs();
    if !(sum > 0.0 && sum.is_finite()) {
        return [0; 2];
    }
    let (x, y) = (x / sum, y / sum);
    let folded = |part: f32, other: f32| (1.0 - other.abs()).copysign(part);
    let place = if z < 0.0 {
        [folded(x, y), folded(y, x)]
    } else {
        [x, y]
    };
    place.map(|part| (part * WHOLE).round() as i16)
}

impl GpuVertex3d {
    pub(super) fn new(vertex: Vertex3d, second_uv: [f32; 2], color: VertexColor3d) -> Self {
        let Vertex3d {
            position,
            normal,
            tangent: [x, y, z, side],
            uv,
        } = vertex;
        // Only its direction counts, so it is as long as the shorts hold it best.
        let longest = x.abs().max(y.abs()).max(z.abs());
        let share = |part: f32, whole: f32| (part / whole * WHOLE).round() as i16;
        Self {
            position,
            normal: on_octahedron(normal),
            tangent: [
                share(x, longest),
                share(y, longest),
                share(z, longest),
                share(side.clamp(-1.0, 1.0), 1.0),
            ],
            uvs: [uv, second_uv],
            color: color.shares(),
        }
    }

    /// `vertices`, those of `mesh` where it was made or bent, with its colours and its second set of coordinates,
    /// which is the first where it has none.
    pub(super) fn all(
        mesh: &Mesh3d,
        vertices: impl ExactSizeIterator<Item = Vertex3d>,
    ) -> impl ExactSizeIterator<Item = Self> {
        let (second, colors) = (mesh.second_uvs(), mesh.colors());
        vertices.enumerate().map(move |(at, vertex)| {
            Self::new(
                vertex,
                second.map_or(vertex.uv, |second| second[at]),
                colors.map_or(VertexColor3d::WHITE, |colors| colors[at]),
            )
        })
    }
}

/// A scene's camera, lights, their shadows and its environment (ADR-0435).
/// Every member is a `vec4` or an array of them, so the
/// layout is the same under WGSL's uniform rules and GLSL's std140 on WebGL2.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(super) struct Scene3dUniforms {
    pub(super) view_proj: [f32; 16],
    /// `xyz` the camera's world position, `w` the output encoding.
    pub(super) camera_pos: [f32; 4],
    /// `x` the directional lights drawn, `y` the punctual lights drawn, `z` the
    /// last level of the environment map (`0` where the light has none).
    pub(super) counts: [u32; 4],
    /// The environment's radiance coefficients times its intensity, `xyz`
    /// per coefficient in `RadianceSh9`'s order.
    pub(super) radiance_sh: [[f32; 4]; 9],
    pub(super) light_dirs: [[f32; 4]; 4],
    pub(super) light_colors: [[f32; 4]; 4],
    pub(super) punctual: [GpuPunctualLight; flui_painting::scene3d::MAX_PUNCTUAL_LIGHTS],
    /// Of the directional lights, then of the punctual ones.
    pub(super) shadows: [GpuLightShadow; MAX_SHADOW_LIGHTS],
    /// `x` the window's headroom over SDR white (`1.0` with no presentation blit),
    /// read by `image_sample` (ADR-0477 §2), `y` the environment's intensity.
    pub(super) headroom: [f32; 4],
}

const _: () = assert!(std::mem::size_of::<Scene3dUniforms>() == 2048);

/// One point or spot light: a point light is a spot whose cone passes
/// everything (`cone = [0, 1]`), so the shader has one path for both.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(super) struct GpuPunctualLight {
    /// `xyz` world position, `w` `1 / range²` (`0` for no range).
    pub(super) position: [f32; 4],
    /// `xyz` linear colour times intensity.
    pub(super) color: [f32; 4],
    /// `xyz` the unit axis from the light toward the scene.
    pub(super) direction: [f32; 4],
    /// `x` scale and `y` offset of the cone's ramp in `cos(angle)`.
    pub(super) cone: [f32; 4],
}

const _: () = assert!(std::mem::size_of::<GpuPunctualLight>() == 64);

/// The lights that may cast a shadow: every one the shader reads.
pub(super) const MAX_SHADOW_LIGHTS: usize =
    super::lighting::MAX_DIRECTIONAL_LIGHTS + flui_painting::scene3d::MAX_PUNCTUAL_LIGHTS;

/// Where the shadow of a light is in the atlas (ADR-0573); all zero for a
/// light that casts none.
#[repr(C)]
#[derive(Clone, Copy, Default, Pod, Zeroable)]
pub(super) struct GpuLightShadow {
    /// Of a [`Self::FLAT`] shadow its view-projection by columns; of a
    /// [`Self::CUBE`] one the origins of its six tiles, two to a column.
    pub(super) view: [f32; 16],
    /// `xy` where the tile starts, `zw` its extent, as shares of the atlas. The
    /// tiles of a cube share the extent.
    pub(super) tile: [f32; 4],
    /// `x` the kind, `y` the side of a texel at a distance of one from the light
    /// (`0` for a directional light), `z` and `w` the depth of a cube's face at a
    /// distance `d` along it: `z - w / d`.
    pub(super) params: [f32; 4],
}

impl GpuLightShadow {
    /// A light seen through one matrix.
    pub(super) const FLAT: f32 = 1.0;
    /// A light seen through the six faces of a cube around it.
    pub(super) const CUBE: f32 = 2.0;
}

const _: () = assert!(std::mem::size_of::<GpuLightShadow>() == 96);

/// The bytes a scene's uniforms take at the start of its region of the frame
/// buffer: [`Scene3dUniforms`] rounded up to the 256-byte uniform offset
/// alignment every backend accepts, so the instances after it start on a
/// boundary too.
pub(super) const SCENE_UNIFORMS_STRIDE: u64 = 2048;

const _: () = assert!(std::mem::size_of::<Scene3dUniforms>() as u64 <= SCENE_UNIFORMS_STRIDE);
const _: () = assert!(SCENE_UNIFORMS_STRIDE.is_multiple_of(256));

/// The bytes of a view of the shadow pass, its view-projection.
pub(super) const SHADOW_VIEW_SIZE: u64 = 64;

/// From one view to the next in a region: they follow the uniforms, each at a
/// dynamic offset every backend accepts.
pub(super) const SHADOW_VIEW_STRIDE: u64 = 256;

/// One mesh instance's per-instance vertex data, read with
/// `VertexStepMode::Instance` at locations 4 to 13 (ADR-0434). The shadow
/// pass reads `model` alone, at locations 4 to 7.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(super) struct MeshInstance {
    pub(super) model: [f32; 16],
    /// `w` how much of the occlusion map is applied.
    pub(super) normal_col0: [f32; 4],
    /// `w` how the alpha of the base colour is read (`alpha_reading`).
    pub(super) normal_col1: [f32; 4],
    /// `w` the cutoff of a cut-out.
    pub(super) normal_col2: [f32; 4],
    pub(super) base_color: [f32; 4],
    pub(super) pbr_params: [f32; 4],
    /// `w` where the finish is found, and the maps read at the second coordinates (`map_reading`).
    pub(super) emissive: [f32; 4],
}

const _: () = assert!(std::mem::size_of::<MeshInstance>() == 160);

/// The stride of one [`MeshInstance`] in the instance buffer.
pub(super) const MESH_INSTANCE_SIZE: u64 = std::mem::size_of::<MeshInstance>() as u64;

/// One card of a `CardScene3d`, a per-instance vertex of `scene3d/projective_card.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(super) struct CardInstance {
    /// From the card, centred on its origin, to clip space.
    pub(super) mvp: [f32; 16],
    /// `xy` half the card's size, `z` its opacity, `w` `1` where its texture is premultiplied.
    pub(super) params: [f32; 4],
    /// The scale, then the offset, from the card's `uv` to its texture's (ADR-0543 §4).
    pub(super) texture_uv: [f32; 4],
    /// The window's headroom over SDR white (`1.0` with no presentation blit), read by
    /// `image_sample` (ADR-0477 §2).
    pub(super) headroom: f32,
}

const _: () = assert!(std::mem::size_of::<CardInstance>() == 100);

/// Bytes between two cards in the vertex buffer.
pub(super) const CARD_INSTANCE_SIZE: u64 = std::mem::size_of::<CardInstance>() as u64;

#[cfg(test)]
mod tests {
    use super::*;

    /// A tangent of any length keeps its direction and its side.
    ///
    /// Red-check: a tangent is cut off at one
    /// ```diff
    /// src/replay/scene3d/uniforms.rs
    /// -        let longest = x.abs().max(y.abs()).max(z.abs());
    /// +        let longest = 1.0_f32;
    /// ```
    #[test]
    fn a_tangent_keeps_its_direction() {
        for (tangent, expected) in [
            ([1.0, 0.0, 0.0, 1.0], [32_767, 0, 0, 32_767]),
            ([0.0, -0.6, 0.8, -1.0], [0, -24_575, 32_767, -32_767]),
            ([3.0, 0.0, -1.5, 1.0], [32_767, 0, -16_384, 32_767]),
            ([0.0, 1e-6, 0.0, 1.0], [0, 32_767, 0, 32_767]),
            ([0.0; 4], [0; 4]),
        ] {
            let vertex = Vertex3d::new([0.0; 3], [0.0, 0.0, 1.0], tangent, [0.0; 2]);
            assert_eq!(
                GpuVertex3d::new(vertex, [0.0; 2], VertexColor3d::WHITE).tangent,
                expected
            );
        }
    }

    /// A normal of any length keeps its direction to a two hundredth of a degree, on both halves of the octahedron and
    /// at its edges.
    ///
    /// Red-check: the lower half is not folded out
    /// ```diff
    /// src/replay/scene3d/uniforms.rs
    /// -    let place = if z < 0.0 {
    /// +    let place = if false {
    /// ```
    #[test]
    fn a_normal_keeps_its_direction() {
        // What `offOctahedron` of `pbr.wgsl` does.
        let read = |place: [i16; 2]| {
            let [x, y] = place.map(|part| f32::from(part) / WHOLE);
            let height = 1.0 - x.abs() - y.abs();
            let back = (-height).max(0.0);
            let unfolded = |part: f32| part - if part >= 0.0 { back } else { -back };
            glam::Vec3::new(unfolded(x), unfolded(y), height).normalize()
        };
        for step in 0..4096_u16 {
            // Around the sphere from one pole to the other.
            let z = 1.0 - f32::from(step) / 2047.5;
            let turn = f32::from(step) * 2.4;
            let across = (1.0 - z * z).max(0.0).sqrt();
            let normal = glam::Vec3::new(across * turn.cos(), across * turn.sin(), z);
            let kept = read(on_octahedron((normal * 3.0).to_array()));
            assert!(
                kept.distance(normal) < 0.005_f32.to_radians(),
                "{normal} is {kept}"
            );
        }
        for axis in 0..6 {
            let mut normal = [0.0; 3];
            normal[axis / 2] = if axis % 2 == 0 { 1.0 } else { -1.0 };
            assert_eq!(read(on_octahedron(normal)).to_array(), normal);
        }
        assert_eq!(on_octahedron([0.0; 3]), [0; 2]);
    }
}
