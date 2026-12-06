//! `Scene3d` (`3D-in-2D` PBR viewport) and `SpatialScene2d` (`2D-in-3D`
//! perspective `Mat4` cards with shared `Depth32Float` Z-testing and `WBOIT`).

use std::{num::NonZeroU64, sync::Arc};

use flui_foundation::{
    AtomicIdMint,
    geometry::{Matrix4, Point, Rect},
};

use crate::{
    DisplayList,
    paint::{FragmentShader, Image},
    styling::Color,
};

use super::{
    bvh::{RaycastHit3d, SpatialHit2d, moller_trumbore},
    camera::Camera3d,
    mesh::Mesh3d,
};

static SPATIAL_ID_MINT: AtomicIdMint<NonZeroU64> = AtomicIdMint::new();

fn mint_spatial_id() -> NonZeroU64 {
    #[expect(
        clippy::expect_used,
        reason = "2^64-1 spatial scene descriptors exceed process lifetime"
    )]
    SPATIAL_ID_MINT
        .next()
        .expect("BUG: 64-bit spatial scene identity space exhausted")
}

/// Source for a 3D PBR material's `base_color` texture: either a static/compressed
/// [`Image`] or a live 2D [`DisplayList`] rasterized inside the same `RenderGraph` frame.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum Surface2dSource {
    /// Decoded RGBA8, mipmapped, or `KTX2` GPU-compressed [`Image`].
    Image(Image),
    /// Live 2D [`DisplayList`] rendered into a transient offscreen attachment
    /// (`width x height` texels) before the 3D PBR pass samples it.
    DisplayList {
        /// Recorded 2D commands.
        list: Arc<DisplayList>,
        /// Target width in texels (`>= 1`).
        width: u32,
        /// Target height in texels (`>= 1`).
        height: u32,
        /// Clear color applied before replaying `list`.
        background: Color,
    },
}

impl PartialEq for Surface2dSource {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Image(a), Self::Image(b)) => a == b,
            (
                Self::DisplayList {
                    list: a,
                    width: aw,
                    height: ah,
                    background: ab,
                },
                Self::DisplayList {
                    list: b,
                    width: bw,
                    height: bh,
                    background: bb,
                },
            ) => {
                aw == bw
                    && ah == bh
                    && ab == bb
                    && (Arc::ptr_eq(a, b) || a.fingerprint() == b.fingerprint())
            }
            _ => false,
        }
    }
}

impl Surface2dSource {
    /// Creates a live 2D [`DisplayList`] texture attachment of `(width, height)` texels.
    #[must_use]
    pub fn display_list(
        list: Arc<DisplayList>,
        width: u32,
        height: u32,
        background: Color,
    ) -> Self {
        Self::DisplayList {
            list,
            width: width.max(1),
            height: height.max(1),
            background,
        }
    }

    /// Logical `(width, height)` when backed by a live 2D [`DisplayList`].
    #[must_use]
    pub const fn live_2d_size(&self) -> Option<(u32, u32)> {
        match self {
            Self::Image(_) => None,
            Self::DisplayList { width, height, .. } => Some((*width, *height)),
        }
    }
}

/// Physically-based metallic-roughness material (`Cook-Torrance` GGX microfacet BRDF).
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct PbrMaterial {
    /// Linear-sRGB or sRGB `[r, g, b, a]` base color factor (`0.0..=1.0`).
    pub base_color: [f32; 4],
    /// Metallic factor (`0.0` dielectric .. `1.0` conductor).
    pub metallic: f32,
    /// Perceptual roughness (`0.04..=1.0`).
    pub roughness: f32,
    /// Linear emissive radiance `[r, g, b]`.
    pub emissive: [f32; 3],
    /// Optional albedo / live 2D UI texture multiplied by `base_color`.
    pub base_color_texture: Option<Surface2dSource>,
    /// Optional glTF metallic (`B`) + roughness (`G`) map.
    pub metallic_roughness_texture: Option<Image>,
    /// Optional tangent-space normal map (`RGB`).
    pub normal_texture: Option<Image>,
    /// Whether this material blends translucently over background geometry.
    pub alpha_blend: bool,
    /// Whether back-facing triangles are rendered (`true`) or culled (`false`).
    pub double_sided: bool,
}

impl Default for PbrMaterial {
    fn default() -> Self {
        Self {
            base_color: [1.0, 1.0, 1.0, 1.0],
            metallic: 0.0,
            roughness: 0.5,
            emissive: [0.0, 0.0, 0.0],
            base_color_texture: None,
            metallic_roughness_texture: None,
            normal_texture: None,
            alpha_blend: false,
            double_sided: false,
        }
    }
}

impl PbrMaterial {
    /// Creates a dielectric PBR material from an sRGB [`Color`] and perceptual `roughness`.
    #[must_use]
    pub fn from_color(color: Color, roughness: f32) -> Self {
        Self {
            base_color: color.to_rgba_f32_array(),
            roughness: roughness.clamp(0.04, 1.0),
            ..Self::default()
        }
    }

    /// Sets the `metallic` factor (`0.0..=1.0`).
    #[must_use]
    pub const fn metallic(mut self, metallic: f32) -> Self {
        self.metallic = metallic.clamp(0.0, 1.0);
        self
    }

    /// Sets the perceptual `roughness` (`0.04..=1.0`).
    #[must_use]
    pub const fn roughness(mut self, roughness: f32) -> Self {
        self.roughness = roughness.clamp(0.04, 1.0);
        self
    }

    /// Sets linear `[r, g, b]` emissive radiance.
    #[must_use]
    pub const fn emissive(mut self, emissive: [f32; 3]) -> Self {
        self.emissive = emissive;
        self
    }

    /// Attaches an [`Image`] as `base_color_texture`.
    #[must_use]
    pub fn base_color_image(mut self, image: Image) -> Self {
        self.base_color_texture = Some(Surface2dSource::Image(image));
        self
    }

    /// Attaches a live 2D [`DisplayList`] rendered each frame as `base_color_texture`.
    #[must_use]
    pub fn live_2d_surface(
        mut self,
        list: Arc<DisplayList>,
        width: u32,
        height: u32,
        background: Color,
    ) -> Self {
        self.base_color_texture = Some(Surface2dSource::display_list(
            list, width, height, background,
        ));
        self
    }

    /// Attaches a tangent-space normal map [`Image`].
    #[must_use]
    pub fn normal_map(mut self, image: Image) -> Self {
        self.normal_texture = Some(image);
        self
    }

    /// Attaches a glTF metallic-roughness [`Image`].
    #[must_use]
    pub fn metallic_roughness_map(mut self, image: Image) -> Self {
        self.metallic_roughness_texture = Some(image);
        self
    }

    /// Enables or disables translucent alpha blending.
    #[must_use]
    pub const fn alpha_blend(mut self, enabled: bool) -> Self {
        self.alpha_blend = enabled;
        self
    }

    /// Enables or disables two-sided triangle rendering.
    #[must_use]
    pub const fn double_sided(mut self, double_sided: bool) -> Self {
        self.double_sided = double_sided;
        self
    }

    /// Whether all numeric material factors and nested display lists are finite.
    #[must_use]
    pub fn is_finite(&self) -> bool {
        let surface_ok = match &self.base_color_texture {
            Some(Surface2dSource::DisplayList { list, .. }) => list.non_finite().is_empty(),
            _ => true,
        };
        surface_ok
            && self.base_color.iter().all(|v| v.is_finite())
            && self.metallic.is_finite()
            && self.roughness.is_finite()
            && self.emissive.iter().all(|v| v.is_finite())
    }
}

/// Directional sun/key light in a [`Scene3d`].
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct DirectionalLight3d {
    /// World-space light propagation vector (from light toward scene).
    pub direction: [f32; 3],
    /// Linear RGB light color (`0.0..=1.0`).
    pub color: [f32; 3],
    /// Luminous intensity multiplier (`>= 0.0`).
    pub intensity: f32,
    /// Whether this light renders a `Depth32Float` PCF shadow map.
    pub casts_shadows: bool,
}

impl Default for DirectionalLight3d {
    fn default() -> Self {
        Self {
            direction: [-0.45, -0.75, -0.48],
            color: [1.0, 0.98, 0.95],
            intensity: 3.2,
            casts_shadows: true,
        }
    }
}

impl DirectionalLight3d {
    /// Creates a directional light pointing along `direction` with `intensity`.
    #[must_use]
    pub const fn new(direction: [f32; 3], color: [f32; 3], intensity: f32) -> Self {
        Self {
            direction,
            color,
            intensity,
            casts_shadows: false,
        }
    }

    /// Enables or disables directional shadow mapping.
    #[must_use]
    pub const fn shadows(mut self, casts_shadows: bool) -> Self {
        self.casts_shadows = casts_shadows;
        self
    }

    /// Whether direction, color, and intensity are finite and `direction` is non-zero.
    #[must_use]
    pub fn is_finite(&self) -> bool {
        if !self.direction.iter().all(|v| v.is_finite())
            || !self.color.iter().all(|v| v.is_finite())
            || !self.intensity.is_finite()
            || self.intensity < 0.0
        {
            return false;
        }
        let dx = f64::from(self.direction[0]);
        let dy = f64::from(self.direction[1]);
        let dz = f64::from(self.direction[2]);
        (dx * dx + dy * dy + dz * dz) > 1e-12
    }
}

/// Hemisphere ambient / diffuse environment lighting (`IBL` irradiance approximation).
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct EnvironmentLight3d {
    /// Zenith (`+Y`) linear RGB sky color.
    pub sky_color: [f32; 3],
    /// Nadir (`-Y`) linear RGB ground bounce color.
    pub ground_color: [f32; 3],
    /// Ambient intensity multiplier (`>= 0.0`).
    pub intensity: f32,
}

impl Default for EnvironmentLight3d {
    fn default() -> Self {
        Self {
            sky_color: [0.38, 0.44, 0.55],
            ground_color: [0.14, 0.13, 0.12],
            intensity: 0.75,
        }
    }
}

impl EnvironmentLight3d {
    /// Creates an [`EnvironmentLight3d`] from zenith sky, nadir ground, and intensity.
    #[must_use]
    pub const fn new(sky_color: [f32; 3], ground_color: [f32; 3], intensity: f32) -> Self {
        Self {
            sky_color,
            ground_color,
            intensity,
        }
    }

    /// Whether sky, ground, and intensity values are finite.
    #[must_use]
    pub fn is_finite(&self) -> bool {
        self.sky_color.iter().all(|v| v.is_finite())
            && self.ground_color.iter().all(|v| v.is_finite())
            && self.intensity.is_finite()
            && self.intensity >= 0.0
    }
}

/// One placed [`Mesh3d`] + [`PbrMaterial`] + world [`Matrix4`] inside a [`Scene3d`].
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct MeshInstance3d {
    /// Shared mesh geometry and SAH BVH.
    pub mesh: Mesh3d,
    /// PBR material parameters and textures.
    pub material: PbrMaterial,
    /// Local-to-world `4x4` model transform.
    pub transform: Matrix4,
}

impl MeshInstance3d {
    /// Places `mesh` with `material` at `transform`.
    #[must_use]
    pub const fn new(mesh: Mesh3d, material: PbrMaterial, transform: Matrix4) -> Self {
        Self {
            mesh,
            material,
            transform,
        }
    }
}

/// Complete `3D-in-2D` PBR scene rendered into an offscreen `RenderGraph` pass
/// (`MSAA 4x` + `Depth32Float`) and composited into the 2D layer tree.
#[derive(Clone, Debug)]
pub struct Scene3d {
    id: NonZeroU64,
    camera: Camera3d,
    instances: Vec<MeshInstance3d>,
    lights: Vec<DirectionalLight3d>,
    environment: EnvironmentLight3d,
    msaa_samples: u32,
    clear_color: Color,
}

impl PartialEq for Scene3d {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
            || (self.camera == other.camera
                && self.msaa_samples == other.msaa_samples
                && self.clear_color == other.clear_color
                && self.environment == other.environment
                && self.lights == other.lights
                && self.instances == other.instances)
    }
}

impl Scene3d {
    /// Creates an empty [`Scene3d`] with `camera`, default environment light,
    /// `MSAA 4x`, and transparent background (`Color::TRANSPARENT`) so 3D meshes
    /// alpha-composite cleanly over 2D UI.
    #[must_use]
    pub fn new(camera: Camera3d) -> Self {
        Self {
            id: mint_spatial_id(),
            camera,
            instances: Vec::new(),
            lights: vec![DirectionalLight3d::default()],
            environment: EnvironmentLight3d::default(),
            msaa_samples: 4,
            clear_color: Color::TRANSPARENT,
        }
    }

    /// Unique fingerprint key for this immutable scene configuration.
    #[inline]
    #[must_use]
    pub const fn id(&self) -> NonZeroU64 {
        self.id
    }

    /// Appends a [`MeshInstance3d`].
    #[must_use]
    pub fn with_instance(mut self, instance: MeshInstance3d) -> Self {
        self.instances.push(instance);
        self.id = mint_spatial_id();
        self
    }

    pub(crate) fn push_instance(&mut self, instance: MeshInstance3d) {
        self.instances.push(instance);
    }

    /// Replaces the directional lights list (`max 4` evaluated in shader).
    #[must_use]
    pub fn with_lights(mut self, lights: Vec<DirectionalLight3d>) -> Self {
        self.lights = lights;
        self.id = mint_spatial_id();
        self
    }

    /// Sets the hemisphere [`EnvironmentLight3d`].
    #[must_use]
    pub fn with_environment(mut self, environment: EnvironmentLight3d) -> Self {
        self.environment = environment;
        self.id = mint_spatial_id();
        self
    }

    /// Sets MSAA sample count (`1` or `4`).
    #[must_use]
    pub fn with_msaa_samples(mut self, samples: u32) -> Self {
        self.msaa_samples = if samples >= 4 { 4 } else { 1 };
        self.id = mint_spatial_id();
        self
    }

    /// Sets the offscreen viewport clear color (`Color::TRANSPARENT` by default).
    #[must_use]
    pub fn with_clear_color(mut self, color: Color) -> Self {
        self.clear_color = color;
        self.id = mint_spatial_id();
        self
    }

    /// Overrides the camera on an existing scene (e.g., loaded from `.glb`).
    #[must_use]
    pub fn with_camera(mut self, camera: Camera3d) -> Self {
        self.camera = camera;
        self.id = mint_spatial_id();
        self
    }

    /// Active [`Camera3d`].
    #[inline]
    #[must_use]
    pub const fn camera(&self) -> &Camera3d {
        &self.camera
    }

    /// Placed mesh instances.
    #[inline]
    #[must_use]
    pub fn instances(&self) -> &[MeshInstance3d] {
        &self.instances
    }

    /// Directional lights.
    #[inline]
    #[must_use]
    pub fn lights(&self) -> &[DirectionalLight3d] {
        &self.lights
    }

    /// Ambient hemisphere environment light.
    #[inline]
    #[must_use]
    pub const fn environment(&self) -> &EnvironmentLight3d {
        &self.environment
    }

    /// Requested MSAA sample count (`1` or `4`).
    #[inline]
    #[must_use]
    pub const fn msaa_samples(&self) -> u32 {
        self.msaa_samples
    }

    /// Offscreen clear color.
    #[inline]
    #[must_use]
    pub const fn clear_color(&self) -> Color {
        self.clear_color
    }

    /// Whether camera, lights, environment, and instance transforms/materials are finite
    /// and representable in `f32` GPU world coordinates.
    #[must_use]
    pub fn is_finite(&self) -> bool {
        self.camera.is_finite()
            && self.environment.is_finite()
            && self.lights.iter().all(DirectionalLight3d::is_finite)
            && self.instances.iter().all(|inst| {
                inst.material.is_finite()
                    && inst
                        .transform
                        .m
                        .iter()
                        .all(|v| v.is_finite() && (*v as f32).is_finite())
            })
    }

    /// Whether any embedded 2D [`DisplayList`] surface references an external texture.
    #[must_use]
    pub fn has_texture(&self) -> bool {
        self.instances.iter().any(|inst| {
            matches!(
                &inst.material.base_color_texture,
                Some(Surface2dSource::DisplayList { list, .. }) if list.volatile_extent().is_some()
            )
        })
    }

    /// Casts a ray from logical `viewport_pt` inside `viewport` through every
    /// [`MeshInstance3d`]'s SAH BVH, returning the nearest hit and mapped 2D
    /// surface coordinate (when the hit mesh displays a live 2D [`DisplayList`]).
    #[must_use]
    pub fn raycast(&self, viewport_pt: Point<f64>, viewport: Rect<f64>) -> Option<RaycastHit3d> {
        let world_ray = self.camera.screen_to_ray(viewport_pt, viewport)?;
        let mut closest: Option<RaycastHit3d> = None;

        for (inst_idx, inst) in self.instances.iter().enumerate() {
            let det = inst.transform.determinant();
            if !det.is_finite() || det.abs() <= 1e-12 {
                continue;
            }
            let Some(inv_model) = inst.transform.try_inverse() else {
                continue;
            };
            let local_origin = inv_model.transform_point3(world_ray.origin);
            let world_tip = world_ray.at(1.0);
            let local_tip = inv_model.transform_point3(world_tip);
            let Some(local_ray) = super::bvh::Ray3d::from_segment(local_origin, local_tip) else {
                continue;
            };
            let cull_backfaces = !inst.material.double_sided;
            let winding_sign = if det >= 0.0 { 1.0 } else { -1.0 };
            if let Some(local_hit) =
                inst.mesh
                    .raycast_signed(local_ray, cull_backfaces, winding_sign)
            {
                let local_pt = local_ray.at(local_hit.distance);
                let world_pt = inst.transform.transform_point3(local_pt);
                let dx = world_pt[0] - world_ray.origin[0];
                let dy = world_pt[1] - world_ray.origin[1];
                let dz = world_pt[2] - world_ray.origin[2];
                let world_dist = (dx * dx + dy * dy + dz * dz).sqrt();
                if closest.is_none_or(|prev| world_dist < prev.distance) {
                    // Transform normal by inverse-transpose upper 3x3 of `inst.transform`.
                    let it = inv_model.transpose();
                    let [nx, ny, nz] = [
                        f64::from(local_hit.normal[0]),
                        f64::from(local_hit.normal[1]),
                        f64::from(local_hit.normal[2]),
                    ];
                    let wnx = (it.m[0] * nx + it.m[4] * ny + it.m[8] * nz) * winding_sign;
                    let wny = (it.m[1] * nx + it.m[5] * ny + it.m[9] * nz) * winding_sign;
                    let wnz = (it.m[2] * nx + it.m[6] * ny + it.m[10] * nz) * winding_sign;
                    let wn_len = (wnx * wnx + wny * wny + wnz * wnz).sqrt().max(1e-12);

                    let surface_2d_point = inst
                        .material
                        .base_color_texture
                        .as_ref()
                        .and_then(Surface2dSource::live_2d_size)
                        .map(|(w, h)| {
                            Point::new(
                                f64::from(local_hit.uv[0].clamp(0.0, 1.0)) * f64::from(w),
                                f64::from(local_hit.uv[1].clamp(0.0, 1.0)) * f64::from(h),
                            )
                        });

                    closest = Some(RaycastHit3d {
                        distance: world_dist,
                        instance_index: inst_idx,
                        triangle_index: local_hit.triangle_index,
                        world_point: world_pt,
                        world_normal: [wnx / wn_len, wny / wn_len, wnz / wn_len],
                        uv: local_hit.uv,
                        surface_2d_point,
                    });
                }
            }
        }
        closest
    }
}

// ============================================================================
// 2D-in-3D: Projected 2D UI Cards with Mat4 Perspective, Depth32Float & WBOIT
// ============================================================================

/// 2D visual content carried by a [`ProjectedCard2d`].
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum Card2dContent {
    /// Recorded 2D [`DisplayList`] rasterized at `(width, height)` texels before 3D projection.
    Picture {
        /// Recorded 2D commands (`Picture` / `Layer` content).
        list: Arc<DisplayList>,
        /// Clear color of the card's offscreen surface (`Color::TRANSPARENT` by default).
        background: Color,
    },
    /// Pre-rasterized [`Image`] (`RGBA8`, mipmapped, or `KTX2`).
    Image(Image),
}

impl PartialEq for Card2dContent {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (
                Self::Picture {
                    list: a,
                    background: ab,
                },
                Self::Picture {
                    list: b,
                    background: bb,
                },
            ) => ab == bb && (Arc::ptr_eq(a, b) || a.fingerprint() == b.fingerprint()),
            (Self::Image(a), Self::Image(b)) => a == b,
            _ => false,
        }
    }
}

/// One 2D UI layer (`Picture` or `Image`) placed in 3D space under a full `4x4`
/// projective [`Matrix4`], depth-tested against sibling cards via `Depth32Float`.
///
/// Card local coordinates span `(0..width, 0..height)` on the `z = 0` plane
/// (`+X` right, `+Y` down in UI convention, mapped into centered 3D world space
/// `[-width/2..width/2, height/2..-height/2, 0]` before applying `transform` so
/// `Matrix4::rotation_y(angle)` rotates around the card's center).
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct ProjectedCard2d {
    /// 2D content (`DisplayList` or `Image`).
    pub content: Card2dContent,
    /// Logical card width (`> 0.0`).
    pub width: f64,
    /// Logical card height (`> 0.0`).
    pub height: f64,
    /// 3D model/projective transform applied around the card's center (`z = 0`).
    pub transform: Matrix4,
    /// Card opacity (`0.0..=1.0`); values `< 1.0` participate in `WBOIT` when enabled.
    pub opacity: f32,
    /// Optional validated custom [`FragmentShader`] shading the projected 3D card.
    pub custom_shader: Option<FragmentShader>,
    /// Whether back-facing orientations remain visible (`true` by default for UI cards).
    pub double_sided: bool,
}

impl ProjectedCard2d {
    /// Creates a 3D-projected 2D [`DisplayList`] card of `(width, height)` logical pixels.
    #[must_use]
    pub fn from_picture(
        list: Arc<DisplayList>,
        width: f64,
        height: f64,
        transform: Matrix4,
    ) -> Self {
        Self {
            content: Card2dContent::Picture {
                list,
                background: Color::TRANSPARENT,
            },
            width,
            height,
            transform,
            opacity: 1.0,
            custom_shader: None,
            double_sided: true,
        }
    }

    /// Creates a 3D-projected [`Image`] card of `(width, height)` logical pixels.
    #[must_use]
    pub fn from_image(image: Image, width: f64, height: f64, transform: Matrix4) -> Self {
        Self {
            content: Card2dContent::Image(image),
            width,
            height,
            transform,
            opacity: 1.0,
            custom_shader: None,
            double_sided: true,
        }
    }

    /// Sets the card's offscreen background clear color (when backed by a `DisplayList`).
    #[must_use]
    pub fn background(mut self, background: Color) -> Self {
        if let Card2dContent::Picture {
            background: ref mut bg,
            ..
        } = self.content
        {
            *bg = background;
        }
        self
    }

    /// Sets card opacity (`0.0..=1.0`).
    #[must_use]
    pub const fn opacity(mut self, opacity: f32) -> Self {
        self.opacity = opacity.clamp(0.0, 1.0);
        self
    }

    /// Attaches a custom [`FragmentShader`] evaluated in perspective-correct card UV space.
    #[must_use]
    pub fn custom_shader(mut self, shader: FragmentShader) -> Self {
        self.custom_shader = Some(shader);
        self
    }

    /// Sets whether backfaces are rendered (`true`) or culled (`false`).
    #[must_use]
    pub const fn double_sided(mut self, double_sided: bool) -> Self {
        self.double_sided = double_sided;
        self
    }

    /// Computes the 4 world-space corners `[top_left, top_right, bottom_right, bottom_left]`
    /// of this card (`+Y` up in 3D world space, so `top` is `+height * 0.5`).
    #[must_use]
    pub fn world_corners(&self) -> [[f32; 3]; 4] {
        let hw = self.width * 0.5;
        let hh = self.height * 0.5;
        let local = [
            [-hw, hh, 0.0],
            [hw, hh, 0.0],
            [hw, -hh, 0.0],
            [-hw, -hh, 0.0],
        ];
        local.map(|pt| {
            let w = self.transform.transform_point3(pt);
            #[expect(
                clippy::cast_possible_truncation,
                reason = "GPU world coordinates use f32"
            )]
            [w[0] as f32, w[1] as f32, w[2] as f32]
        })
    }

    /// Whether dimensions, transform, opacity, content, and optional custom shader are finite.
    #[must_use]
    pub fn is_finite(&self) -> bool {
        let content_ok = match &self.content {
            Card2dContent::Picture { list, .. } => list.non_finite().is_empty(),
            Card2dContent::Image(_) => true,
        };
        content_ok
            && self.width.is_finite()
            && self.width > 0.0
            && self.width <= 1e6
            && self.height.is_finite()
            && self.height > 0.0
            && self.height <= 1e6
            && self.opacity.is_finite()
            && self.transform.m.iter().all(|v| v.is_finite())
            && self.world_corners().iter().flatten().all(|v| v.is_finite())
            && self.custom_shader.as_ref().is_none_or(|s| {
                s.uniform_bytes().len().is_multiple_of(4)
                    && s.uniform_bytes()
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .all(|&b| f32::from_ne_bytes(b).is_finite())
            })
    }
}

/// Group of `2D-in-3D` [`ProjectedCard2d`] layers sharing a single perspective
/// [`Camera3d`], a `Depth32Float` Z-buffer (for exact per-pixel intersection
/// between tilted UI cards), and optional Weighted Blended OIT (`WBOIT`).
#[derive(Clone, Debug)]
pub struct SpatialScene2d {
    id: NonZeroU64,
    camera: Option<Camera3d>,
    perspective_distance: f64,
    cards: Vec<ProjectedCard2d>,
    wboit: bool,
}

impl PartialEq for SpatialScene2d {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
            || (self.camera == other.camera
                && self.perspective_distance == other.perspective_distance
                && self.wboit == other.wboit
                && self.cards == other.cards)
    }
}

impl Default for SpatialScene2d {
    fn default() -> Self {
        Self::new()
    }
}

impl SpatialScene2d {
    /// Creates a [`SpatialScene2d`] with automatic UI perspective (`distance = 600.0` px)
    /// and Weighted Blended OIT (`WBOIT`) enabled for translucent cards.
    #[must_use]
    pub fn new() -> Self {
        Self {
            id: mint_spatial_id(),
            camera: None,
            perspective_distance: 600.0,
            cards: Vec::new(),
            wboit: true,
        }
    }

    /// Unique fingerprint key for this immutable spatial group.
    #[inline]
    #[must_use]
    pub const fn id(&self) -> NonZeroU64 {
        self.id
    }

    /// Overrides the camera explicitly instead of using automatic UI perspective.
    #[must_use]
    pub fn with_camera(mut self, camera: Camera3d) -> Self {
        self.camera = Some(camera);
        self.id = mint_spatial_id();
        self
    }

    /// Sets the CSS-style camera focal distance (`d` in `perspective(d)`) used when
    /// no explicit [`Camera3d`] is set.
    #[must_use]
    pub fn with_perspective_distance(mut self, distance: f64) -> Self {
        self.perspective_distance = distance.abs().max(1.0);
        self.id = mint_spatial_id();
        self
    }

    /// Appends a [`ProjectedCard2d`] to the shared 3D depth space.
    #[must_use]
    pub fn with_card(mut self, card: ProjectedCard2d) -> Self {
        self.cards.push(card);
        self.id = mint_spatial_id();
        self
    }

    /// Enables or disables Weighted Blended Order-Independent Transparency (`WBOIT`)
    /// for cards with `opacity < 1.0`.
    #[must_use]
    pub fn with_wboit(mut self, enabled: bool) -> Self {
        self.wboit = enabled;
        self.id = mint_spatial_id();
        self
    }

    /// Resolves the effective [`Camera3d`] for a destination `viewport_height`.
    #[must_use]
    pub fn effective_camera(&self, viewport_height: f64) -> Camera3d {
        self.camera
            .unwrap_or_else(|| Camera3d::ui_perspective(viewport_height, self.perspective_distance))
    }

    /// Cards in this spatial 3D group.
    #[inline]
    #[must_use]
    pub fn cards(&self) -> &[ProjectedCard2d] {
        &self.cards
    }

    /// Whether `WBOIT` is enabled for translucent cards.
    #[inline]
    #[must_use]
    pub const fn uses_wboit(&self) -> bool {
        self.wboit
    }

    /// Explicit [`Camera3d`] when overridden, or `None` for automatic UI perspective.
    #[inline]
    #[must_use]
    pub const fn explicit_camera(&self) -> Option<&Camera3d> {
        self.camera.as_ref()
    }

    /// CSS-style camera focal distance (`d` in `perspective(d)`).
    #[inline]
    #[must_use]
    pub const fn perspective_distance(&self) -> f64 {
        self.perspective_distance
    }

    /// Whether camera parameters and all cards are finite.
    #[must_use]
    pub fn is_finite(&self) -> bool {
        self.perspective_distance.is_finite()
            && self.perspective_distance > 0.0
            && self.perspective_distance <= 1e6
            && self.camera.as_ref().is_none_or(Camera3d::is_finite)
            && self.cards.iter().all(ProjectedCard2d::is_finite)
    }

    /// Whether any projected card's 2D [`DisplayList`] references an external texture.
    #[must_use]
    pub fn has_texture(&self) -> bool {
        self.cards.iter().any(|card| {
            matches!(
                &card.content,
                Card2dContent::Picture { list, .. } if list.volatile_extent().is_some()
            )
        })
    }

    /// Hit-tests `viewport_pt` (in logical coordinates inside `viewport`) against
    /// all [`ProjectedCard2d`]s under perspective projection, returning the
    /// depth-nearest hit card and the `(x, y)` point in that card's 2D space.
    #[must_use]
    pub fn raycast(&self, viewport_pt: Point<f64>, viewport: Rect<f64>) -> Option<SpatialHit2d> {
        let cam = self.effective_camera(viewport.height());
        let ray = cam.screen_to_ray(viewport_pt, viewport)?;
        let mut best: Option<SpatialHit2d> = None;

        for (idx, card) in self.cards.iter().enumerate() {
            let corners = card.world_corners();
            let cull = !card.double_sided;
            // Quad split into two triangles: (0, 3, 2) and (0, 2, 1) with CCW front normal (+Z).
            let tri_a = moller_trumbore(ray, corners[0], corners[3], corners[2], cull).map(
                |(t, bu, bv)| {
                    // v0=(0,0), v1=(0,1), v2=(1,1) -> u = bv, v = bu + bv
                    (t, f64::from(bv), f64::from(bu + bv))
                },
            );
            let tri_b = moller_trumbore(ray, corners[0], corners[2], corners[1], cull).map(
                |(t, bu, bv)| {
                    // v0=(0,0), v1=(1,1), v2=(1,0) -> u = bu + bv, v = bu
                    (t, f64::from(bu + bv), f64::from(bu))
                },
            );
            let hit = match (tri_a, tri_b) {
                (Some(a), Some(b)) => Some(if a.0 <= b.0 { a } else { b }),
                (Some(a), None) => Some(a),
                (None, Some(b)) => Some(b),
                (None, None) => None,
            };
            if let Some((dist, u, v)) = hit
                && best.is_none_or(|prev| dist < prev.distance)
            {
                best = Some(SpatialHit2d {
                    distance: dist,
                    card_index: idx,
                    local_point: Point::new(
                        u.clamp(0.0, 1.0) * card.width,
                        v.clamp(0.0, 1.0) * card.height,
                    ),
                });
            }
        }
        best
    }
}
