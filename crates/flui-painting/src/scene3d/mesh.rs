//! Immutable 3D triangle mesh (`Mesh3d`), PBR vertex format (`Vertex3d`), and
//! procedural primitive generators (`quad`, `cube`, `uv_sphere`).

use std::{
    hash::{Hash, Hasher},
    num::NonZeroU64,
    sync::Arc,
};

use flui_foundation::AtomicIdMint;
use rustc_hash::FxHasher;

use super::{
    bvh::{MeshBvh, MeshHit, Ray3d, Sides},
    mesh_joints::MeshJoints,
    morph::{MorphTarget3d, MorphTargets},
    second_uvs::SecondUvs,
    skin::MeshSkin,
    vertex_color::{VertexColor3d, VertexColors},
};

static MESH_3D_MINT: AtomicIdMint<NonZeroU64> = AtomicIdMint::new();

/// Maximum vertices admitted per [`Mesh3d`] (`1_048_576`).
pub const MAX_MESH_VERTICES: usize = 1_048_576;
/// Maximum triangle indices admitted per [`Mesh3d`] (`3_145_728`).
pub const MAX_MESH_INDICES: usize = 3_145_728;

/// Validation error when constructing a [`Mesh3d`].
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum MeshError {
    /// Vertex or index buffer is empty, not divisible by 3, or exceeds bounds.
    #[error("mesh geometry counts ({vertices} vertices, {indices} indices) are invalid")]
    InvalidCounts {
        /// Supplied vertex count.
        vertices: usize,
        /// Supplied index count.
        indices: usize,
    },
    /// At least one triangle index exceeds `vertices.len()`.
    #[error("triangle index {index} out of bounds for {vertex_count} vertices")]
    IndexOutOfBounds {
        /// Offending index value.
        index: u32,
        /// Available vertex count.
        vertex_count: usize,
    },
    /// At least one vertex position, normal, tangent, or UV contains NaN/Infinity.
    #[error("mesh contains non-finite vertex attributes")]
    NonFiniteAttribute,
    /// The joints given are not one entry for each vertex.
    #[error("{joints} entries of joints for {vertices} vertices")]
    JointCount {
        /// Entries given.
        joints: usize,
        /// The vertices of the mesh.
        vertices: usize,
    },
    /// The colours given are not one for each vertex.
    #[error("{colors} colours for {vertices} vertices")]
    ColorCount {
        /// Colours given.
        colors: usize,
        /// The vertices of the mesh.
        vertices: usize,
    },
    /// A mesh is given another number of second texture coordinates than it has vertices.
    #[error("{uvs} pairs of texture coordinates for a mesh of {vertices} vertices")]
    UvCount {
        /// Pairs given.
        uvs: usize,
        /// The vertices of the mesh.
        vertices: usize,
    },
    /// A vertex follows a joint by a share that is negative or no number.
    #[error("a joint weight is negative or not finite")]
    InvalidWeight,
    /// A morph target moves a vertex the mesh does not have.
    #[error("a morph target moves vertex {vertex} of a mesh of {vertex_count}")]
    OffsetOutOfBounds {
        /// The vertex.
        vertex: u32,
        /// The vertices of the mesh.
        vertex_count: usize,
    },
    /// Mesh identity counter exhausted.
    #[error("mesh 3D identity space exhausted")]
    IdExhausted,
}

/// 48-byte interleaved 3D PBR vertex (`position`, `normal`, `tangent`, `uv`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
#[expect(
    clippy::exhaustive_structs,
    reason = "the engine takes a vertex apart to upload it, and has to upload a new attribute"
)]
pub struct Vertex3d {
    /// Object-space `[x, y, z]` position.
    pub position: [f32; 3],
    /// Unit object-space `[nx, ny, nz]` surface normal.
    pub normal: [f32; 3],
    /// Object-space `[tx, ty, tz, handedness]` tangent (`w` is `+1.0` or `-1.0`).
    pub tangent: [f32; 4],
    /// Texture coordinates `[u, v]` (`(0, 0)` top-left).
    pub uv: [f32; 2],
}

impl Vertex3d {
    /// Creates a [`Vertex3d`] with explicit position, normal, tangent, and UV.
    #[must_use]
    pub const fn new(
        position: [f32; 3],
        normal: [f32; 3],
        tangent: [f32; 4],
        uv: [f32; 2],
    ) -> Self {
        Self {
            position,
            normal,
            tangent,
            uv,
        }
    }

    /// Whether all 12 scalar components of this vertex are finite.
    #[must_use]
    pub fn is_finite(&self) -> bool {
        self.position.iter().all(|v| v.is_finite())
            && self.normal.iter().all(|v| v.is_finite())
            && self.tangent.iter().all(|v| v.is_finite())
            && self.uv.iter().all(|v| v.is_finite())
    }
}

/// Immutable, `Arc`-shared 3D triangle mesh with precomputed AABB and [`MeshBvh`].
#[derive(Clone, Debug)]
pub struct Mesh3d {
    id: NonZeroU64,
    /// Of the vertices and the triangles alone.
    geometry_hash: u64,
    content_hash: u64,
    vertices: Arc<[Vertex3d]>,
    indices: Arc<[u32]>,
    aabb_min: [f32; 3],
    aabb_max: [f32; 3],
    bvh: Arc<MeshBvh>,
    skin: Option<Arc<MeshSkin>>,
    morph: Option<Arc<MorphTargets>>,
    colors: Option<VertexColors>,
    second_uvs: Option<SecondUvs>,
}

impl PartialEq for Mesh3d {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
            || (self.content_hash == other.content_hash
                && self.indices == other.indices
                && self.vertices == other.vertices
                && self.joints() == other.joints()
                && self.morph_targets() == other.morph_targets()
                && self.colors() == other.colors()
                && self.second_uvs() == other.second_uvs())
    }
}

impl Eq for Mesh3d {}

impl Mesh3d {
    /// Validates and constructs an immutable [`Mesh3d`], building its SAH BVH once.
    ///
    /// # Errors
    /// Returns [`MeshError`] if counts are empty/excessive, any index is out of
    /// range, or any attribute is non-finite.
    pub fn try_new(vertices: Vec<Vertex3d>, indices: Vec<u32>) -> Result<Self, MeshError> {
        if vertices.is_empty()
            || vertices.len() > MAX_MESH_VERTICES
            || indices.is_empty()
            || !indices.len().is_multiple_of(3)
            || indices.len() > MAX_MESH_INDICES
        {
            return Err(MeshError::InvalidCounts {
                vertices: vertices.len(),
                indices: indices.len(),
            });
        }
        let v_len = vertices.len();
        for &idx in &indices {
            if (idx as usize) >= v_len {
                return Err(MeshError::IndexOutOfBounds {
                    index: idx,
                    vertex_count: v_len,
                });
            }
        }
        let mut aabb_min = [f32::INFINITY; 3];
        let mut aabb_max = [f32::NEG_INFINITY; 3];
        for v in &vertices {
            if !v.is_finite() {
                return Err(MeshError::NonFiniteAttribute);
            }
            for k in 0..3 {
                aabb_min[k] = aabb_min[k].min(v.position[k]);
                aabb_max[k] = aabb_max[k].max(v.position[k]);
            }
        }
        let id = MESH_3D_MINT.next().map_err(|_| MeshError::IdExhausted)?;
        let geometry_hash = hash_mesh_geometry(&vertices, &indices);
        let bvh = Arc::new(MeshBvh::build(&vertices, &indices));
        Ok(Self {
            id,
            geometry_hash,
            content_hash: geometry_hash,
            vertices: Arc::from(vertices),
            indices: Arc::from(indices),
            aabb_min,
            aabb_max,
            bvh,
            skin: None,
            morph: None,
            colors: None,
            second_uvs: None,
        })
    }

    /// This mesh with the joints each of its vertices follows, one list for each: one that bends where an
    /// instance [poses](super::MeshInstance3d::posed) it, and is drawn as it is where none does. The
    /// weights of a vertex are taken to a sum of one, and a vertex of no weight follows its first joint.
    ///
    /// # Errors
    /// [`MeshError::JointCount`] for another number of entries than vertices,
    /// [`MeshError::InvalidWeight`] for a weight below zero or one that is not finite.
    pub fn with_joints(self, joints: MeshJoints) -> Result<Self, MeshError> {
        let skin = Arc::new(MeshSkin::try_new(&self.vertices, joints)?);
        Self {
            skin: Some(skin),
            ..self
        }
        .renewed()
    }

    /// This mesh with other shapes of it: one that an instance shows as much of as its
    /// [weights](super::MeshInstance3d::morphed) say, and that is drawn as it is where one has none. The
    /// targets come before the joints of the mesh, which may be stated before them or after.
    ///
    /// ```
    /// use flui_painting::scene3d::{Mesh3d, MorphTarget3d, VertexOffset3d};
    ///
    /// // The upper edge of a page, lifted off the table.
    /// let lifted = [2, 3].map(|vertex| VertexOffset3d {
    ///     vertex,
    ///     position: [0.0, 0.0, 0.5],
    ///     ..VertexOffset3d::default()
    /// });
    /// let page = Mesh3d::quad(1.0, 1.0)
    ///     .with_morph_targets(vec![MorphTarget3d::new(lifted).named("lifted")])?;
    /// assert_eq!(page.morph_targets()[0].name(), Some("lifted"));
    /// # Ok::<(), flui_painting::scene3d::MeshError>(())
    /// ```
    ///
    /// # Errors
    /// [`MeshError::OffsetOutOfBounds`] for a vertex the mesh does not have,
    /// [`MeshError::NonFiniteAttribute`] for an offset that is not finite.
    pub fn with_morph_targets(self, targets: Vec<MorphTarget3d>) -> Result<Self, MeshError> {
        let morph = if targets.is_empty() {
            None
        } else {
            Some(Arc::new(MorphTargets::try_new(&self.vertices, targets)?))
        };
        Self { morph, ..self }.renewed()
    }

    /// This mesh with a colour for each of its vertices, which the base colour of its material is multiplied by.
    /// They stay with the vertices where targets and joints move those.
    ///
    /// The alpha is a part of that of the base colour, and means what the
    /// [`AlphaMode`](super::AlphaMode) of the material says of it.
    ///
    /// ```
    /// use flui_painting::{scene3d::{Mesh3d, VertexColor3d}, styling::Color};
    ///
    /// // A wall that is blue at its foot and white at its top.
    /// let foot = VertexColor3d::from(Color::rgb(30, 60, 200));
    /// let top = VertexColor3d::WHITE;
    /// let wall = Mesh3d::quad(4.0, 2.0).with_colors(vec![foot, foot, top, top])?;
    /// assert_eq!(wall.colors().map(<[_]>::len), Some(4));
    /// # Ok::<(), flui_painting::scene3d::MeshError>(())
    /// ```
    ///
    /// # Errors
    /// [`MeshError::ColorCount`] for another number of colours than vertices.
    pub fn with_colors(self, colors: Vec<VertexColor3d>) -> Result<Self, MeshError> {
        let colors = Some(VertexColors::try_new(colors, self.vertices.len())?);
        Self { colors, ..self }.renewed()
    }

    /// This mesh with a second set of texture coordinates, one pair for each of its vertices, for the maps its
    /// material [reads there](super::PbrMaterial::at_second_uvs): the bricks of a wall repeat along the first, and
    /// the shade in its corners lies once over the second. They stay with the vertices where targets and joints
    /// move those.
    ///
    /// ```
    /// use flui_painting::scene3d::Mesh3d;
    ///
    /// let wall = Mesh3d::quad(4.0, 2.0);
    /// let once = wall.vertices().iter().map(|vertex| vertex.uv).collect();
    /// let wall = wall.with_second_uvs(once)?;
    /// assert_eq!(wall.second_uvs().map(<[_]>::len), Some(4));
    /// # Ok::<(), flui_painting::scene3d::MeshError>(())
    /// ```
    ///
    /// # Errors
    /// [`MeshError::UvCount`] for another number of pairs than vertices, [`MeshError::NonFiniteAttribute`] for one
    /// that is not finite.
    pub fn with_second_uvs(self, uvs: Vec<[f32; 2]>) -> Result<Self, MeshError> {
        let second_uvs = Some(SecondUvs::try_new(uvs, self.vertices.len())?);
        Self { second_uvs, ..self }.renewed()
    }

    /// The second texture coordinates of the vertices, where the mesh has any. A map read there on a mesh without
    /// them is read at the first.
    #[must_use]
    pub fn second_uvs(&self) -> Option<&[[f32; 2]]> {
        self.second_uvs.as_ref().map(SecondUvs::uvs)
    }

    /// The mesh under an id of its own, with the hash of what it now has.
    fn renewed(self) -> Result<Self, MeshError> {
        let id = MESH_3D_MINT.next().map_err(|_| MeshError::IdExhausted)?;
        let beside = (
            self.skin.as_deref().map(MeshSkin::content_hash),
            self.morph.as_deref().map(MorphTargets::content_hash),
            self.colors.as_ref().map(VertexColors::content_hash),
            self.second_uvs.as_ref().map(SecondUvs::content_hash),
        );
        let content_hash = if beside == (None, None, None, None) {
            self.geometry_hash
        } else {
            let mut hasher = FxHasher::default();
            (self.geometry_hash, beside).hash(&mut hasher);
            hasher.finish()
        };
        Ok(Self {
            id,
            content_hash,
            ..self
        })
    }

    /// The colours of the vertices, where the mesh has any.
    #[must_use]
    pub fn colors(&self) -> Option<&[VertexColor3d]> {
        self.colors.as_ref().map(VertexColors::colors)
    }

    /// Whether the [colours](Self::colors) of the vertices let through less than all of the alpha somewhere. A surface
    /// of [`AlphaMode::Painted`](super::AlphaMode::Painted) then blends over what is behind it.
    #[must_use]
    pub fn has_translucent_colors(&self) -> bool {
        self.colors
            .as_ref()
            .is_some_and(VertexColors::are_translucent)
    }

    /// The share of alpha the colours of the vertices give the point `hit`, one where the mesh has none.
    pub(super) fn alpha_at(&self, hit: &MeshHit) -> f32 {
        let Some(colors) = self.colors() else {
            return 1.0;
        };
        let first = hit.triangle_index as usize * 3;
        let [a, b, c] =
            [0, 1, 2].map(|corner| colors[self.indices[first + corner] as usize].alpha());
        let [along_b, along_c] = hit.barycentric;
        a + (b - a) * along_b + (c - a) * along_c
    }

    /// The joints each vertex follows, where the mesh has any.
    #[must_use]
    pub fn joints(&self) -> Option<&MeshJoints> {
        self.skin.as_deref().map(MeshSkin::joints)
    }

    /// The other shapes of the mesh, in the order the weights of an instance go by.
    #[must_use]
    pub fn morph_targets(&self) -> &[MorphTarget3d] {
        self.morph.as_deref().map_or(&[], MorphTargets::targets)
    }

    pub(super) fn skin(&self) -> Option<&MeshSkin> {
        self.skin.as_deref()
    }

    pub(super) fn morph(&self) -> Option<&MorphTargets> {
        self.morph.as_deref()
    }

    /// Unique process-scoped cache key for GPU vertex/index buffer caching.
    #[inline]
    #[must_use]
    pub const fn id(&self) -> NonZeroU64 {
        self.id
    }

    /// Deterministic hash of the vertices, the indices, the joints, the morph targets and the colours.
    #[inline]
    #[must_use]
    pub const fn content_hash(&self) -> u64 {
        self.content_hash
    }

    /// Interleaved PBR vertices.
    #[inline]
    #[must_use]
    pub fn vertices(&self) -> &[Vertex3d] {
        &self.vertices
    }

    /// Triangle index list (`len() % 3 == 0`).
    #[inline]
    #[must_use]
    pub fn indices(&self) -> &[u32] {
        &self.indices
    }

    /// Object-space axis-aligned bounding box `(min, max)`.
    #[inline]
    #[must_use]
    pub const fn bounds(&self) -> ([f32; 3], [f32; 3]) {
        (self.aabb_min, self.aabb_max)
    }

    /// Acceleration structure for object-space ray queries.
    #[inline]
    #[must_use]
    pub fn bvh(&self) -> &MeshBvh {
        &self.bvh
    }

    /// Intersects `local_ray` against this mesh's SAH BVH.
    #[must_use]
    pub fn raycast(&self, local_ray: Ray3d, cull_backfaces: bool) -> Option<MeshHit> {
        self.bvh.intersect_shape(
            &*self.vertices,
            &self.indices,
            local_ray,
            Sides::unmirrored(cull_backfaces),
            |_| true,
        )
    }

    /// Creates a centered `XY`-plane quad facing `+Z` (`[-w/2..w/2, -h/2..h/2, 0]`).
    #[must_use]
    #[expect(
        clippy::expect_used,
        reason = "procedural quad sanitizes inputs into 4 finite vertices and 6 valid indices"
    )]
    pub fn quad(width: f32, height: f32) -> Self {
        let hw = sanitize_extent(width) * 0.5;
        let hh = sanitize_extent(height) * 0.5;
        let n = [0.0, 0.0, 1.0];
        let t = [1.0, 0.0, 0.0, 1.0];
        let vertices = vec![
            Vertex3d::new([-hw, -hh, 0.0], n, t, [0.0, 1.0]),
            Vertex3d::new([hw, -hh, 0.0], n, t, [1.0, 1.0]),
            Vertex3d::new([hw, hh, 0.0], n, t, [1.0, 0.0]),
            Vertex3d::new([-hw, hh, 0.0], n, t, [0.0, 0.0]),
        ];
        let indices = vec![0, 1, 2, 0, 2, 3];
        Self::try_new(vertices, indices)
            .expect("BUG: sanitized procedural quad must satisfy Mesh3d invariants")
    }

    /// Creates a centered 24-vertex box with sharp face normals and tangents.
    #[must_use]
    #[expect(
        clippy::expect_used,
        reason = "procedural cube sanitizes inputs into 24 finite vertices and 36 valid indices"
    )]
    pub fn cube(size: f32) -> Self {
        type CubeFace = ([f32; 3], [f32; 4], [[f32; 3]; 4]);
        let h = sanitize_extent(size) * 0.5;
        let faces: [CubeFace; 6] = [
            // +Z front
            (
                [0.0, 0.0, 1.0],
                [1.0, 0.0, 0.0, 1.0],
                [[-h, -h, h], [h, -h, h], [h, h, h], [-h, h, h]],
            ),
            // -Z back
            (
                [0.0, 0.0, -1.0],
                [-1.0, 0.0, 0.0, 1.0],
                [[h, -h, -h], [-h, -h, -h], [-h, h, -h], [h, h, -h]],
            ),
            // +X right
            (
                [1.0, 0.0, 0.0],
                [0.0, 0.0, -1.0, 1.0],
                [[h, -h, h], [h, -h, -h], [h, h, -h], [h, h, h]],
            ),
            // -X left
            (
                [-1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 1.0],
                [[-h, -h, -h], [-h, -h, h], [-h, h, h], [-h, h, -h]],
            ),
            // +Y top
            (
                [0.0, 1.0, 0.0],
                [1.0, 0.0, 0.0, 1.0],
                [[-h, h, h], [h, h, h], [h, h, -h], [-h, h, -h]],
            ),
            // -Y bottom
            (
                [0.0, -1.0, 0.0],
                [1.0, 0.0, 0.0, 1.0],
                [[-h, -h, -h], [h, -h, -h], [h, -h, h], [-h, -h, h]],
            ),
        ];
        let uvs = [[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]];
        let mut vertices = Vec::with_capacity(24);
        let mut indices = Vec::with_capacity(36);
        for (normal, tangent, corners) in faces {
            let base = vertices.len() as u32;
            for (corner, uv) in corners.into_iter().zip(uvs) {
                vertices.push(Vertex3d::new(corner, normal, tangent, uv));
            }
            indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
        }
        Self::try_new(vertices, indices)
            .expect("BUG: sanitized procedural cube must satisfy Mesh3d invariants")
    }

    /// Creates a smooth UV sphere of `radius` with `sectors >= 3` and `stacks >= 2`.
    #[must_use]
    #[expect(
        clippy::expect_used,
        reason = "procedural UV sphere sanitizes inputs into finite vertices and in-bounds indices"
    )]
    pub fn uv_sphere(radius: f32, sectors: u32, stacks: u32) -> Self {
        let rad = sanitize_extent(radius);
        let sec = sectors.clamp(3, 512);
        let stk = stacks.clamp(2, 512);
        let mut vertices = Vec::with_capacity(((stk + 1) * (sec + 1)) as usize);
        let mut indices = Vec::with_capacity((stk * sec * 6) as usize);

        for i in 0..=stk {
            let v = (i as f32) / (stk as f32);
            let phi = std::f32::consts::PI * v;
            let (sin_phi, cos_phi) = phi.sin_cos();
            for j in 0..=sec {
                let u = (j as f32) / (sec as f32);
                let theta = 2.0 * std::f32::consts::PI * u;
                let (sin_theta, cos_theta) = theta.sin_cos();
                let nx = sin_phi * cos_theta;
                let ny = cos_phi;
                // `u` runs to the right as the sphere is seen from outside, so a picture on it
                // reads the right way round and its triangles face outwards.
                let nz = -sin_phi * sin_theta;
                let tangent = [-sin_theta, 0.0, -cos_theta, 1.0];
                vertices.push(Vertex3d::new(
                    [rad * nx, rad * ny, rad * nz],
                    [nx, ny, nz],
                    tangent,
                    [u, v],
                ));
            }
        }

        let ring = sec + 1;
        for i in 0..stk {
            for j in 0..sec {
                let k1 = i * ring + j;
                let k2 = k1 + ring;
                if i != 0 {
                    indices.extend_from_slice(&[k1, k2, k1 + 1]);
                }
                if i + 1 != stk {
                    indices.extend_from_slice(&[k1 + 1, k2, k2 + 1]);
                }
            }
        }
        Self::try_new(vertices, indices)
            .expect("BUG: sanitized procedural uv_sphere must satisfy Mesh3d invariants")
    }
}

#[inline]
fn sanitize_extent(value: f32) -> f32 {
    if value.is_finite() {
        value.abs().clamp(1e-4, 1e6)
    } else {
        1.0
    }
}

fn hash_mesh_geometry(vertices: &[Vertex3d], indices: &[u32]) -> u64 {
    const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const FNV_PRIME: u64 = 0x0100_0000_01b3;
    let mut h = FNV_OFFSET;
    let mut feed_u32 = |word: u32| {
        for b in word.to_le_bytes() {
            h ^= u64::from(b);
            h = h.wrapping_mul(FNV_PRIME);
        }
    };
    let canon = |f: f32| if f == 0.0 { 0u32 } else { f.to_bits() };
    feed_u32(vertices.len() as u32);
    feed_u32(indices.len() as u32);
    for v in vertices {
        for c in v.position {
            feed_u32(canon(c));
        }
        for c in v.normal {
            feed_u32(canon(c));
        }
        for c in v.tangent {
            feed_u32(canon(c));
        }
        for c in v.uv {
            feed_u32(canon(c));
        }
    }
    for &idx in indices {
        feed_u32(idx);
    }
    h
}

/// Computes smooth area-weighted vertex normals and orthogonal tangents when a
/// `.glb` primitive omits `NORMAL` or `TANGENT` attributes.
pub(super) fn compute_normals_and_tangents(
    vertices: &mut [Vertex3d],
    indices: &[u32],
    compute_normals: bool,
    compute_tangents: bool,
) {
    if compute_normals {
        for v in vertices.iter_mut() {
            v.normal = [0.0; 3];
        }
        for tri in indices.as_chunks::<3>().0 {
            let (i0, i1, i2) = (tri[0] as usize, tri[1] as usize, tri[2] as usize);
            let p0 = vertices[i0].position;
            let p1 = vertices[i1].position;
            let p2 = vertices[i2].position;
            let e1 = [p1[0] - p0[0], p1[1] - p0[1], p1[2] - p0[2]];
            let e2 = [p2[0] - p0[0], p2[1] - p0[1], p2[2] - p0[2]];
            let fnrm = [
                e1[1] * e2[2] - e1[2] * e2[1],
                e1[2] * e2[0] - e1[0] * e2[2],
                e1[0] * e2[1] - e1[1] * e2[0],
            ];
            for idx in [i0, i1, i2] {
                vertices[idx].normal[0] += fnrm[0];
                vertices[idx].normal[1] += fnrm[1];
                vertices[idx].normal[2] += fnrm[2];
            }
        }
        for v in vertices.iter_mut() {
            let len =
                (v.normal[0] * v.normal[0] + v.normal[1] * v.normal[1] + v.normal[2] * v.normal[2])
                    .sqrt();
            if len > 1e-8 {
                v.normal = [v.normal[0] / len, v.normal[1] / len, v.normal[2] / len];
            } else {
                v.normal = [0.0, 0.0, 1.0];
            }
        }
    }

    if compute_tangents {
        let mut tan_acc = vec![[0.0_f32; 3]; vertices.len()];
        // Towards growing `v`, down the texture.
        let mut down_acc = vec![[0.0_f32; 3]; vertices.len()];
        for tri in indices.as_chunks::<3>().0 {
            let (i0, i1, i2) = (tri[0] as usize, tri[1] as usize, tri[2] as usize);
            let p0 = vertices[i0].position;
            let p1 = vertices[i1].position;
            let p2 = vertices[i2].position;
            let uv0 = vertices[i0].uv;
            let uv1 = vertices[i1].uv;
            let uv2 = vertices[i2].uv;
            let e1 = [p1[0] - p0[0], p1[1] - p0[1], p1[2] - p0[2]];
            let e2 = [p2[0] - p0[0], p2[1] - p0[1], p2[2] - p0[2]];
            let du1 = uv1[0] - uv0[0];
            let dv1 = uv1[1] - uv0[1];
            let du2 = uv2[0] - uv0[0];
            let dv2 = uv2[1] - uv0[1];
            let (across, along) = (du1 * dv2, du2 * dv1);
            let denom = across - along;
            // Against its own terms: a mesh may stand on a small part of a texture.
            let covers_texture = denom.abs() > 1e-6 * (across.abs() + along.abs());
            if covers_texture && denom.recip().is_finite() {
                let r = 1.0 / denom;
                let tdir = [
                    (e1[0] * dv2 - e2[0] * dv1) * r,
                    (e1[1] * dv2 - e2[1] * dv1) * r,
                    (e1[2] * dv2 - e2[2] * dv1) * r,
                ];
                let down = [
                    (e2[0] * du1 - e1[0] * du2) * r,
                    (e2[1] * du1 - e1[1] * du2) * r,
                    (e2[2] * du1 - e1[2] * du2) * r,
                ];
                for idx in [i0, i1, i2] {
                    for axis in 0..3 {
                        tan_acc[idx][axis] += tdir[axis];
                        down_acc[idx][axis] += down[axis];
                    }
                }
            }
        }
        for ((v, raw_t), down) in vertices.iter_mut().zip(tan_acc).zip(down_acc) {
            let n = v.normal;
            let ndott = n[0] * raw_t[0] + n[1] * raw_t[1] + n[2] * raw_t[2];
            let ortho = [
                raw_t[0] - n[0] * ndott,
                raw_t[1] - n[1] * ndott,
                raw_t[2] - n[2] * ndott,
            ];
            // The square may be past an `f32`: the mesh may stand on next to nothing of the texture.
            let [x, y, z] = ortho.map(f64::from);
            let len = (x * x + y * y + z * z).sqrt() as f32;
            if len.is_finite() && len > 1e-6 {
                let [tx, ty, tz] = ortho.map(|axis| axis / len);
                // The bitangent, `cross(n, t) * w`, points up the texture, so a mirrored
                // mapping has `w` of -1.
                let up = [
                    n[1] * tz - n[2] * ty,
                    n[2] * tx - n[0] * tz,
                    n[0] * ty - n[1] * tx,
                ];
                let mirrored = up[0] * down[0] + up[1] * down[1] + up[2] * down[2] > 0.0;
                v.tangent = [tx, ty, tz, if mirrored { -1.0 } else { 1.0 }];
            } else {
                // Orthonormal fallback basis perpendicular to `n`.
                let up = if n[1].abs() < 0.99 {
                    [0.0, 1.0, 0.0]
                } else {
                    [1.0, 0.0, 0.0]
                };
                let tx = up[1] * n[2] - up[2] * n[1];
                let ty = up[2] * n[0] - up[0] * n[2];
                let tz = up[0] * n[1] - up[1] * n[0];
                let tlen = (tx * tx + ty * ty + tz * tz).sqrt().max(1e-6);
                v.tangent = [tx / tlen, ty / tlen, tz / tlen, 1.0];
            }
        }
    }
}
