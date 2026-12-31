//! `Scene3d` (`3D-in-2D` PBR viewport) and `CardScene3d` (`2D-in-3D`
//! perspective `Mat4` cards with shared `Depth32Float` Z-testing and order-independent transparency).

use flui_foundation::ShortSort as _;
use std::{
    hash::{Hash, Hasher},
    num::NonZeroU64,
    ops::Deref,
    sync::{Arc, OnceLock},
};

use flui_foundation::{
    AtomicIdMint,
    geometry::{Matrix4, Point, Rect, Size},
};
use rustc_hash::FxHasher;

use crate::{
    DisplayList,
    paint::{FragmentShader, Image},
    styling::Color,
};

use super::{
    alpha::AlphaMode,
    bvh::{CardHit, MeshHit, SceneHit, Sides, moller_trumbore},
    camera::{Camera3d, Projection3d},
    environment_map::EnvironmentMap,
    light::PunctualLight3d,
    mesh::Mesh3d,
    morph::MorphWeights3d,
    radiance::RadianceSh9,
    second_uvs::SecondMaps,
    skin::SkinPose3d,
    surface::LayerSurface,
    texture_wrap::{TextureWrap, Tile},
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

/// Maximum nesting depth of 2D [`DisplayList`] surfaces embedded inside 3D
/// [`Scene3d`] materials or [`CardScene3d`] cards (`8`).
pub const MAX_SURFACE_DEPTH: u8 = 8;

/// Error returned when attaching a [`DisplayList`] whose transitive nested
/// surface depth would exceed [`MAX_SURFACE_DEPTH`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("nested 2D surface depth {depth} exceeds MAX_SURFACE_DEPTH ({MAX_SURFACE_DEPTH})")]
#[non_exhaustive]
pub struct SurfaceDepthError {
    /// Resulting nesting depth (`> MAX_SURFACE_DEPTH`).
    pub depth: u8,
}

/// Depth-validated [`Arc<DisplayList>`] carried by [`SurfaceContent::Picture`].
///
/// Guarantees at construction that transitive 2D-in-3D nesting never exceeds
/// [`MAX_SURFACE_DEPTH`], so layer scene inspection and GPU replay agree on
/// every reachable surface without silent truncation.
#[derive(Clone, Debug)]
pub struct SurfacePicture(Arc<DisplayList>);

impl SurfacePicture {
    /// Wraps `list` if `list.surface_depth() + 1 <= MAX_SURFACE_DEPTH`.
    ///
    /// # Errors
    /// Returns [`SurfaceDepthError`] when nesting would exceed [`MAX_SURFACE_DEPTH`].
    pub fn try_new(list: Arc<DisplayList>) -> Result<Self, SurfaceDepthError> {
        let depth = list.surface_depth().saturating_add(1);
        if depth > MAX_SURFACE_DEPTH {
            return Err(SurfaceDepthError { depth });
        }
        Ok(Self(list))
    }

    /// Borrows the underlying shared [`Arc<DisplayList>`].
    #[inline]
    #[must_use]
    pub const fn as_arc(&self) -> &Arc<DisplayList> {
        &self.0
    }
}

impl Deref for SurfacePicture {
    type Target = DisplayList;

    #[inline]
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl PartialEq for SurfacePicture {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0) || self.0.fingerprint() == other.0.fingerprint()
    }
}

/// 2D visual content carried by a [`PbrMaterial`] texture slot or a [`Card3d`]:
/// a pre-decoded [`Image`], a captured [`DisplayList`] with a clear color, or a
/// layer subtree of the scene's view.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum SurfaceContent {
    /// Decoded RGBA8 or `KTX2` GPU-compressed [`Image`], sampled through a mip chain.
    Image(Image),
    /// A captured 2D [`DisplayList`] rendered into an offscreen attachment before 3D sampling.
    Picture {
        /// Validated 2D command list (`surface_depth <= MAX_SURFACE_DEPTH`).
        list: SurfacePicture,
        /// Clear color applied before replaying `list`.
        background: Color,
    },
    /// The layer subtree a `MeshSurfaceLayer` with the same id holds, recorded into an
    /// offscreen attachment in the frame that draws the scene (ADR-0438). A [`Card3d`] draws
    /// nothing for it: live content on a card tilts through a perspective transform
    /// (ADR-0436 §1).
    Layer(LayerSurface),
}

impl SurfaceContent {
    /// Wraps a static or compressed [`Image`].
    #[inline]
    #[must_use]
    pub const fn image(image: Image) -> Self {
        Self::Image(image)
    }

    /// Validates `list` against [`MAX_SURFACE_DEPTH`] and wraps it with `background`.
    ///
    /// # Errors
    /// Returns [`SurfaceDepthError`] when nesting exceeds [`MAX_SURFACE_DEPTH`].
    pub fn try_picture(
        list: Arc<DisplayList>,
        background: Color,
    ) -> Result<Self, SurfaceDepthError> {
        Ok(Self::Picture {
            list: SurfacePicture::try_new(list)?,
            background,
        })
    }
}

/// Physically-based metallic-roughness material (`Cook-Torrance` GGX microfacet BRDF).
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct PbrMaterial {
    /// sRGB-encoded `[r, g, b]` and alpha base color factor (`0.0..=1.0`), as
    /// [`Color::to_rgba_f32_array`] gives it. Loading a `.glb` encodes the file's linear factor.
    pub base_color: [f32; 4],
    /// Metallic factor (`0.0` dielectric .. `1.0` conductor).
    pub metallic: f32,
    /// Perceptual roughness (`0.04..=1.0`).
    pub roughness: f32,
    /// Linear emissive radiance `[r, g, b]`, which [`Self::emissive_texture`] multiplies.
    pub emissive: [f32; 3],
    /// Optional albedo / live 2D UI surface multiplied by `base_color`.
    pub base_color_texture: Option<SurfaceContent>,
    /// Offscreen target dimensions `(width, height)` in texels when `base_color_texture`
    /// is [`SurfaceContent::Picture`] (`(256, 256)` by default).
    pub surface_size: (u32, u32),
    /// Optional glTF metallic (`B`) + roughness (`G`) map.
    pub metallic_roughness_texture: Option<Image>,
    /// Optional tangent-space normal map (`RGB`).
    pub normal_texture: Option<Image>,
    /// How far the normal map tilts a normal: a factor of its `x` and `y` (`1.0` by default).
    pub normal_scale: f32,
    /// Optional sRGB map (`RGB`) of the light the surface gives off, a factor of `emissive`.
    pub emissive_texture: Option<Image>,
    /// Optional map (`R`) of how much of its surroundings each point of the surface sees: `0` for
    /// the bottom of a crease, `1` for the open. It darkens the light of the environment alone,
    /// not that of a lamp.
    pub occlusion_texture: Option<Image>,
    /// How much of `occlusion_texture` is applied (`0.0..=1.0`, `1.0` by default).
    pub occlusion_strength: f32,
    /// What the alpha of the base colour means.
    pub alpha_mode: AlphaMode,
    /// What the maps show past their sides, along `u` and along `v`, but for those of [`Self::second_maps`], which say it
    /// themselves. Along an axis that is `None` an image repeats and a live surface ends in the texels of its side, so
    /// that one side of an interface does not mix with the other.
    pub wrap: [Option<TextureWrap>; 2],
    /// Whether the texels of the same maps stay squares with hard sides from near, for pixel art. They are mixed from
    /// one to the next otherwise, always as they go away, and always under a live surface, which is drawn as large as
    /// it is shown.
    pub pixelated: bool,
    /// The maps read at the [second set](Mesh3d::with_second_uvs) of texture coordinates of a mesh that has one.
    pub second_maps: SecondMaps,
    /// Whether no light reaches the surface: it shows its base colour as it is, as a picture in the plane would,
    /// and [`Self::metallic`], [`Self::roughness`], [`Self::emissive`] and their maps, the normals and the
    /// occlusion count for nothing. It still casts a shadow.
    pub unlit: bool,
    /// Whether back-facing triangles are rendered (`true`) or culled (`false`). Those of a
    /// translucent material ([`Self::is_translucent`]) are always rendered.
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
            surface_size: (256, 256),
            metallic_roughness_texture: None,
            normal_texture: None,
            normal_scale: 1.0,
            emissive_texture: None,
            occlusion_texture: None,
            occlusion_strength: 1.0,
            alpha_mode: AlphaMode::Painted,
            wrap: [None; 2],
            pixelated: false,
            second_maps: SecondMaps::default(),
            unlit: false,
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
        self.base_color_texture = Some(SurfaceContent::Image(image));
        self
    }

    /// Attaches a live 2D [`DisplayList`] rendered each frame at `(width, height)` texels.
    ///
    /// # Errors
    /// Returns [`SurfaceDepthError`] if `list` exceeds [`MAX_SURFACE_DEPTH`].
    pub fn try_live_2d_surface(
        mut self,
        list: Arc<DisplayList>,
        width: u32,
        height: u32,
        background: Color,
    ) -> Result<Self, SurfaceDepthError> {
        self.surface_size = (width.max(1), height.max(1));
        self.base_color_texture = Some(SurfaceContent::try_picture(list, background)?);
        Ok(self)
    }

    /// Attaches a tangent-space normal map [`Image`].
    #[must_use]
    pub fn normal_map(mut self, image: Image) -> Self {
        self.normal_texture = Some(image);
        self
    }

    /// Sets how far the normal map tilts a normal: `0.0` for not at all, `1.0` for as it is.
    /// Any finite scale is taken: more than one tilts farther than the map says, and a negative one the
    /// other way.
    #[must_use]
    pub const fn normal_scale(mut self, scale: f32) -> Self {
        self.normal_scale = scale;
        self
    }

    /// Attaches an sRGB map of the light the surface gives off. It multiplies
    /// [`emissive`](Self::emissive), which is black until it is set.
    #[must_use]
    pub fn emissive_map(mut self, image: Image) -> Self {
        self.emissive_texture = Some(image);
        self
    }

    /// Attaches a map, in its red channel, of how much of its surroundings each point sees.
    #[must_use]
    pub fn occlusion_map(mut self, image: Image) -> Self {
        self.occlusion_texture = Some(image);
        self
    }

    /// Sets how much of the occlusion map is applied (`0.0..=1.0`).
    #[must_use]
    pub const fn occlusion_strength(mut self, strength: f32) -> Self {
        self.occlusion_strength = strength.clamp(0.0, 1.0);
        self
    }

    /// Attaches a glTF metallic-roughness [`Image`].
    #[must_use]
    pub fn metallic_roughness_map(mut self, image: Image) -> Self {
        self.metallic_roughness_texture = Some(image);
        self
    }

    /// Says what the alpha of the base colour means.
    #[must_use]
    pub const fn alpha_mode(mut self, mode: AlphaMode) -> Self {
        self.alpha_mode = mode;
        self
    }

    /// Sets what the maps show past their sides, along `u` and along `v`, but for those of [`Self::second_maps`].
    ///
    /// ```
    /// use flui_painting::scene3d::{PbrMaterial, TextureWrap};
    ///
    /// // A road goes on along its length and ends at its sides.
    /// let road = PbrMaterial::default().wrap(TextureWrap::Clamp, TextureWrap::Repeat);
    /// assert_eq!(road.wrap, [TextureWrap::Clamp, TextureWrap::Repeat].map(Some));
    /// ```
    #[must_use]
    pub const fn wrap(mut self, along_u: TextureWrap, along_v: TextureWrap) -> Self {
        self.wrap = [Some(along_u), Some(along_v)];
        self
    }

    /// What the maps show past their sides, but for those of [`Self::second_maps`]: [`Self::wrap`], and what fits the base
    /// colour where that says nothing.
    #[must_use]
    pub fn effective_wrap(&self) -> [TextureWrap; 2] {
        if self.has_live_surface() {
            return self.surface_wrap();
        }
        self.wrap.map(|wrap| wrap.unwrap_or(TextureWrap::Repeat))
    }

    /// What an interface on the material shows past its sides.
    fn surface_wrap(&self) -> [TextureWrap; 2] {
        self.wrap.map(|wrap| wrap.unwrap_or(TextureWrap::Clamp))
    }

    /// Whether the texels of the same maps are shown as squares from near: [`Self::pixelated`], and not under a live
    /// surface.
    #[must_use]
    pub const fn shows_pixels(&self) -> bool {
        self.pixelated && !self.has_live_surface()
    }

    const fn has_live_surface(&self) -> bool {
        matches!(
            self.base_color_texture,
            Some(SurfaceContent::Picture { .. } | SurfaceContent::Layer(_))
        )
    }

    /// The point of an interface of `size` on this material that shows at the coordinates `uv` of the mesh: `uv`
    /// times `size`, and past a side what [`Self::wrap`] says is there. A tap at `uv` lands on it.
    ///
    /// ```
    /// use flui_foundation::geometry::{Point, Size};
    /// use flui_painting::scene3d::{PbrMaterial, TextureWrap};
    ///
    /// let (size, uv) = (Size::new(200.0, 100.0), [1.25, 0.5]);
    /// let once = PbrMaterial::default();
    /// assert_eq!(once.surface_point(uv, size), Point::new(200.0, 50.0));
    /// let tiles = once.wrap(TextureWrap::Repeat, TextureWrap::Repeat);
    /// assert_eq!(tiles.surface_point(uv, size), Point::new(50.0, 50.0));
    /// ```
    #[must_use]
    pub fn surface_point(&self, uv: [f32; 2], size: Size) -> Point<f64> {
        let [along_u, along_v] = self.surface_wrap();
        Point::new(
            along_u.part_at(f64::from(uv[0])) * size.width,
            along_v.part_at(f64::from(uv[1])) * size.height,
        )
    }

    /// The map of a point of an interface of `size` to `uv * size`, in the copy of it that shows at `uv`.
    pub(super) fn tile_of_surface(&self, uv: [f32; 2], size: Size) -> Matrix4 {
        let [along_u, along_v] = self.surface_wrap();
        let (u, v) = (
            along_u.tile_at(f64::from(uv[0])),
            along_v.tile_at(f64::from(uv[1])),
        );
        let way = |tile: Tile| if tile.is_turned { -1.0 } else { 1.0 };
        Matrix4::translation(u.start * size.width, v.start * size.height, 0.0)
            * Matrix4::scaling(way(u), way(v), 1.0)
    }

    /// Sets the maps read at the [second set](Mesh3d::with_second_uvs) of texture coordinates of a mesh.
    ///
    /// ```
    /// use flui_painting::scene3d::{MaterialMap, PbrMaterial};
    ///
    /// // The shade a tool has baked for the whole of a room, over bricks that repeat.
    /// let wall = PbrMaterial::default().at_second_uvs([MaterialMap::Occlusion]);
    /// assert!(wall.second_maps.maps.contains(MaterialMap::Occlusion));
    /// ```
    #[must_use]
    pub fn at_second_uvs(mut self, maps: impl Into<SecondMaps>) -> Self {
        self.second_maps = maps.into();
        self
    }

    /// Sets whether the texels of the maps stay squares with hard sides from near, but for those of
    /// [`Self::second_maps`].
    #[must_use]
    pub const fn pixelated(mut self, pixelated: bool) -> Self {
        self.pixelated = pixelated;
        self
    }

    /// Sets whether the surface shows its base colour as it is, whatever the light: a screen, a label, a model whose
    /// light is painted into its texture.
    ///
    /// ```
    /// use flui_painting::{scene3d::PbrMaterial, styling::Color};
    ///
    /// let sign = PbrMaterial::from_color(Color::rgb(0, 122, 255), 0.5).unlit(true);
    /// assert!(sign.unlit);
    /// ```
    #[must_use]
    pub const fn unlit(mut self, unlit: bool) -> Self {
        self.unlit = unlit;
        self
    }

    /// Enables or disables two-sided triangle rendering.
    #[must_use]
    pub const fn double_sided(mut self, double_sided: bool) -> Self {
        self.double_sided = double_sided;
        self
    }

    /// Whether the instances of the material composite over the opaque geometry through weighted
    /// blended order-independent transparency, so that their order in the scene does not change the
    /// frame: those of [`AlphaMode::Blend`], and of [`AlphaMode::Painted`] with a base colour that
    /// is not opaque.
    #[must_use]
    pub const fn is_translucent(&self) -> bool {
        match self.alpha_mode {
            AlphaMode::Blend => true,
            AlphaMode::Painted => self.base_color[3] < 0.999,
            AlphaMode::Opaque | AlphaMode::Cutout { .. } => false,
        }
    }

    /// Whether the back of a triangle is neither drawn nor hit. A translucent one is drawn from
    /// both sides.
    pub(super) const fn culls_backs(&self) -> bool {
        !self.double_sided && !self.is_translucent()
    }

    /// Whether all numeric material factors and nested display lists are finite.
    #[must_use]
    pub fn is_finite(&self) -> bool {
        let surface_ok = match &self.base_color_texture {
            Some(SurfaceContent::Picture { list, .. }) => {
                self.surface_size.0 > 0
                    && self.surface_size.1 > 0
                    && list.refused().non_finite() == 0
            }
            Some(SurfaceContent::Layer(surface)) => surface.is_finite(),
            _ => true,
        };
        surface_ok
            && self.base_color.iter().all(|v| v.is_finite())
            && self.metallic.is_finite()
            && self.roughness.is_finite()
            && self.emissive.iter().all(|v| v.is_finite())
            && self.normal_scale.is_finite()
            && self.occlusion_strength.is_finite()
            && !matches!(self.alpha_mode, AlphaMode::Cutout { cutoff } if !cutoff.is_finite())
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
    /// Whether surfaces this light would reach through another lie in its shadow.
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

    /// Sets whether the light casts shadows.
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

/// Image-based ambient lighting: the radiance arriving from every direction,
/// scaled by `intensity`. The engine shades diffuse light from the irradiance
/// of nine spherical-harmonic coefficients, and specular light from the
/// [`EnvironmentMap`] where the light has one and from the coefficients
/// otherwise, scaled by the split-sum DFG table (ADR-0435 §3, ADR-0569).
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct EnvironmentLight3d {
    /// Linear RGB radiance from every direction.
    pub radiance: RadianceSh9,
    /// What surfaces reflect, each at its roughness. `None` reflects
    /// `radiance`, which holds no edge a smooth metal could show.
    pub reflection: Option<EnvironmentMap>,
    /// Ambient intensity multiplier (`>= 0.0`).
    pub intensity: f32,
}

impl Default for EnvironmentLight3d {
    fn default() -> Self {
        Self::new([0.38, 0.44, 0.55], [0.14, 0.13, 0.12], 0.75)
    }
}

impl EnvironmentLight3d {
    /// A two-colour hemisphere: diffuse light blends from `ground_color` on a
    /// surface facing down (`-Y`) to `sky_color` on one facing up
    /// ([`RadianceSh9::from_hemisphere`]).
    #[must_use]
    pub fn new(sky_color: [f32; 3], ground_color: [f32; 3], intensity: f32) -> Self {
        Self {
            radiance: RadianceSh9::from_hemisphere(sky_color, ground_color),
            reflection: None,
            intensity,
        }
    }

    /// Lighting from `radiance`, scaled by `intensity`.
    #[must_use]
    pub const fn from_radiance(radiance: RadianceSh9, intensity: f32) -> Self {
        Self {
            radiance,
            reflection: None,
            intensity,
        }
    }

    /// Lighting from the surroundings `map` holds, scaled by `intensity`:
    /// a smooth metal mirrors them, a rougher one blurs them.
    #[must_use]
    pub fn from_map(map: EnvironmentMap, intensity: f32) -> Self {
        Self {
            radiance: *map.radiance(),
            reflection: Some(map),
            intensity,
        }
    }

    /// Whether the radiance and intensity are finite and the intensity is
    /// not negative.
    #[must_use]
    pub fn is_finite(&self) -> bool {
        self.radiance.is_finite() && self.intensity.is_finite() && self.intensity >= 0.0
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
    /// Where the joints of the mesh stand, before `transform`. Of a mesh without joints it says nothing.
    pub pose: Option<SkinPose3d>,
    /// How much of each morph target of the mesh is shown, before `pose`. Of a mesh without targets it says
    /// nothing.
    pub weights: Option<MorphWeights3d>,
}

impl MeshInstance3d {
    /// Places `mesh` with `material` at `transform`.
    #[must_use]
    pub const fn new(mesh: Mesh3d, material: PbrMaterial, transform: Matrix4) -> Self {
        Self {
            mesh,
            material,
            transform,
            pose: None,
            weights: None,
        }
    }

    /// The instance with the joints of its mesh at `pose`.
    #[must_use]
    pub fn posed(mut self, pose: SkinPose3d) -> Self {
        self.pose = Some(pose);
        self
    }

    /// The instance showing as much of each morph target of its mesh as `weights` say.
    #[must_use]
    pub fn morphed(mut self, weights: MorphWeights3d) -> Self {
        self.weights = Some(weights);
        self
    }
}

/// Where an instance stands and how its mesh is moved before that.
#[derive(Clone, Debug)]
pub(super) struct InstancePlace {
    pub(super) transform: Matrix4,
    pub(super) pose: Option<SkinPose3d>,
    pub(super) weights: Option<MorphWeights3d>,
}

/// Complete `3D-in-2D` PBR scene, drawn with a depth buffer at one or four
/// samples into an image that is composited into the 2D layer tree.
#[derive(Clone, Debug)]
pub struct Scene3d {
    id: NonZeroU64,
    camera: Camera3d,
    instances: Vec<MeshInstance3d>,
    lights: Vec<DirectionalLight3d>,
    punctual_lights: Vec<PunctualLight3d>,
    environment: EnvironmentLight3d,
    msaa_samples: u32,
    clear_color: Color,
    /// [`Self::content_hash`], computed once per value; a builder that changes the
    /// content empties it.
    content_hash: OnceLock<u64>,
}

impl PartialEq for Scene3d {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
            || (self.camera == other.camera
                && self.msaa_samples == other.msaa_samples
                && self.clear_color == other.clear_color
                && self.environment == other.environment
                && self.lights == other.lights
                && self.punctual_lights == other.punctual_lights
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
            punctual_lights: Vec::new(),
            environment: EnvironmentLight3d::default(),
            msaa_samples: 4,
            clear_color: Color::TRANSPARENT,
            content_hash: OnceLock::new(),
        }
    }

    /// A hash of everything [`PartialEq`] compares: the camera, the MSAA count, the clear
    /// colour, the environment, the lights and the instances (each mesh by its content
    /// hash, each image by its identity, as `PartialEq` compares them). Two equal scenes
    /// hash alike, a rebuilt one with a new [`Self::id`] included; two that hash alike may
    /// still differ, so a reader that keys by it compares the scenes on a match. Computed
    /// once per value and kept in it.
    #[must_use]
    pub fn content_hash(&self) -> u64 {
        *self.content_hash.get_or_init(|| {
            let mut hasher = ContentHasher(FxHasher::default());
            hasher.scene(self);
            hasher.0.finish()
        })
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
        self.changed();
        self
    }

    pub(crate) fn push_instance(&mut self, instance: MeshInstance3d) {
        self.instances.push(instance);
        self.content_hash = OnceLock::new();
    }

    /// This scene with its instances at `places`, one for each in their order.
    pub(super) fn with_places(&self, places: impl Iterator<Item = InstancePlace>) -> Self {
        let mut moved = self.clone();
        for (instance, place) in moved.instances.iter_mut().zip(places) {
            instance.transform = place.transform;
            instance.pose = place.pose;
            instance.weights = place.weights;
        }
        moved.changed();
        moved
    }

    /// The instance at `instance` shows as much of each morph target of its mesh as `weights` say, in place
    /// of the weights it had: a face of a model speaks by what the application hears. An index past the
    /// instances changes nothing but the scene's identity.
    #[must_use]
    pub fn with_morph_weights(mut self, instance: usize, weights: MorphWeights3d) -> Self {
        if let Some(target) = self.instances.get_mut(instance) {
            target.weights = Some(weights);
        }
        self.changed();
        self
    }

    /// The scene's content changed: it takes a new identity, and its content hash is
    /// computed again when next asked.
    fn changed(&mut self) {
        self.id = mint_spatial_id();
        self.content_hash = OnceLock::new();
    }

    /// The instance at `instance` shows `surface` as its base colour texture, in place of the
    /// texture its material had; its material's other factors stay. An index past the
    /// instances changes nothing but the scene's identity.
    #[must_use]
    pub fn with_layer_surface(mut self, instance: usize, surface: LayerSurface) -> Self {
        if let Some(target) = self.instances.get_mut(instance) {
            target.material.base_color_texture = Some(SurfaceContent::Layer(surface));
        }
        self.changed();
        self
    }

    /// Replaces the directional lights list (`max 4` evaluated in shader).
    #[must_use]
    pub fn with_lights(mut self, lights: Vec<DirectionalLight3d>) -> Self {
        self.lights = lights;
        self.changed();
        self
    }

    /// Sets the image-based [`EnvironmentLight3d`].
    #[must_use]
    pub fn with_environment(mut self, environment: EnvironmentLight3d) -> Self {
        self.environment = environment;
        self.changed();
        self
    }

    /// Adds a point or spot light. The first [`MAX_PUNCTUAL_LIGHTS`](super::MAX_PUNCTUAL_LIGHTS) in the
    /// order they were added are drawn (ADR-0435 §1).
    #[must_use]
    pub fn punctual_light(mut self, light: impl Into<PunctualLight3d>) -> Self {
        self.punctual_lights.push(light.into());
        self.changed();
        self
    }

    /// Sets MSAA sample count (`1` or `4`).
    #[must_use]
    pub fn with_msaa_samples(mut self, samples: u32) -> Self {
        self.msaa_samples = if samples >= 4 { 4 } else { 1 };
        self.changed();
        self
    }

    /// Sets the offscreen viewport clear color (`Color::TRANSPARENT` by default).
    #[must_use]
    pub fn with_clear_color(mut self, color: Color) -> Self {
        self.clear_color = color;
        self.changed();
        self
    }

    /// Overrides the camera on an existing scene (e.g., loaded from `.glb`).
    #[must_use]
    pub fn with_camera(mut self, camera: Camera3d) -> Self {
        self.camera = camera;
        self.changed();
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

    /// Point and spot lights, in the order they were added; the first
    /// [`MAX_PUNCTUAL_LIGHTS`](super::MAX_PUNCTUAL_LIGHTS) are drawn.
    #[inline]
    #[must_use]
    pub fn punctual_lights(&self) -> &[PunctualLight3d] {
        &self.punctual_lights
    }

    /// Image-based environment light.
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

    /// Maximum nested 2D surface depth across all materials in this scene (`0` if none).
    #[must_use]
    pub fn max_surface_depth(&self) -> u8 {
        self.instances
            .iter()
            .filter_map(|inst| match &inst.material.base_color_texture {
                Some(SurfaceContent::Picture { list, .. }) => {
                    Some(list.surface_depth().saturating_add(1))
                }
                _ => None,
            })
            .max()
            .unwrap_or(0)
    }

    /// Whether camera, lights, environment, and instance transforms, poses, morph weights and materials are
    /// finite and representable in `f32` GPU world coordinates.
    #[must_use]
    pub fn is_finite(&self) -> bool {
        self.camera.is_finite()
            && self.environment.is_finite()
            && self.lights.iter().all(DirectionalLight3d::is_finite)
            && self.punctual_lights.iter().all(PunctualLight3d::is_finite)
            && self.instances.iter().all(|inst| {
                inst.material.is_finite()
                    && inst.has_finite_vertices()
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
                Some(SurfaceContent::Picture { list, .. }) if list.volatile_extent().is_some()
            )
        })
    }

    /// Casts a ray from logical `viewport_pt` inside `viewport` through every [`MeshInstance3d`],
    /// by the tree of its mesh, whose boxes go where a pose takes them. Returns the nearest
    /// [`SceneHit`] and mapped 2D surface coordinate (when the hit mesh displays a live 2D
    /// [`DisplayList`]).
    ///
    /// It goes through the holes of a cut-out ([`AlphaMode::Cutout`]), as the eye does.
    #[must_use]
    pub fn raycast(&self, viewport_pt: Point<f64>, viewport: Rect<f64>) -> Option<SceneHit> {
        self.hits(viewport_pt, viewport)
            .min_by(|a, b| a.distance.total_cmp(&b.distance))
    }

    /// Every instance the ray of [`Self::raycast`] meets, each at its nearest point, the
    /// nearest first: for a pointer that a nearer mesh lets through.
    #[must_use]
    pub fn raycast_all(&self, viewport_pt: Point<f64>, viewport: Rect<f64>) -> Vec<SceneHit> {
        let mut hits: Vec<SceneHit> = self.hits(viewport_pt, viewport).collect();
        hits.sort_short_by(|a, b| a.distance.total_cmp(&b.distance));
        hits
    }

    /// The nearest hit of each instance the ray meets, in the instances' order.
    fn hits(
        &self,
        viewport_pt: Point<f64>,
        viewport: Rect<f64>,
    ) -> impl Iterator<Item = SceneHit> + '_ {
        let ray = self.camera.screen_to_ray(viewport_pt, viewport);
        ray.into_iter().flat_map(|ray| {
            self.instances
                .iter()
                .enumerate()
                .filter_map(move |(index, instance)| instance.hit(index, ray))
        })
    }
}

impl MeshInstance3d {
    /// Where `world_ray` first meets this instance, the scene's one at `index`.
    fn hit(&self, index: usize, world_ray: super::bvh::Ray3d) -> Option<SceneHit> {
        let det = self.transform.determinant();
        if !det.is_finite() || det.abs() <= 1e-12 {
            return None;
        }
        let inv_model = self.transform.try_inverse()?;
        let local_origin = inv_model.transform_point3(world_ray.origin);
        let local_tip = inv_model.transform_point3(world_ray.at(1.0));
        let local_ray = super::bvh::Ray3d::from_segment(local_origin, local_tip)?;
        let sides = match (self.material.culls_backs(), self.is_mirrored_by_pose()) {
            (false, _) => Sides::Both,
            (true, false) => Sides::Front,
            (true, true) => Sides::MirroredFront,
        };
        let is_there = |hit: &MeshHit| self.material.is_there(hit.uv, self.mesh.alpha_at(hit));
        let local_hit = self.meet(local_ray, sides, is_there)?;
        let world_point = self
            .transform
            .transform_point3(local_ray.at(local_hit.distance));
        let dx = world_point[0] - world_ray.origin[0];
        let dy = world_point[1] - world_ray.origin[1];
        let dz = world_point[2] - world_ray.origin[2];

        let it = inv_model.transpose();
        let [nx, ny, nz] = local_hit.normal.map(f64::from);
        let wnx = it.m[0] * nx + it.m[4] * ny + it.m[8] * nz;
        let wny = it.m[1] * nx + it.m[5] * ny + it.m[9] * nz;
        let wnz = it.m[2] * nx + it.m[6] * ny + it.m[10] * nz;
        let wn_len = (wnx * wnx + wny * wny + wnz * wnz).sqrt().max(1e-12);

        let surface_size = match &self.material.base_color_texture {
            Some(SurfaceContent::Picture { .. }) => {
                let (w, h) = self.material.surface_size;
                Some(Size::new(f64::from(w.max(1)), f64::from(h.max(1))))
            }
            Some(SurfaceContent::Layer(surface)) => Some(surface.size),
            _ => None,
        };
        let surface_2d_point =
            surface_size.map(|size| self.material.surface_point(local_hit.uv, size));
        Some(SceneHit {
            distance: (dx * dx + dy * dy + dz * dz).sqrt(),
            instance_index: index,
            triangle_index: local_hit.triangle_index,
            world_point,
            world_normal: [wnx / wn_len, wny / wn_len, wnz / wn_len],
            uv: local_hit.uv,
            surface_2d_point,
        })
    }
}

/// Feeds the values [`Scene3d`]'s `PartialEq` compares to a hasher. A float is fed by its
/// bits, with `-0.0` as `0.0`, which it equals.
struct ContentHasher(FxHasher);

impl ContentHasher {
    fn f32(&mut self, value: f32) {
        self.0
            .write_u32(if value == 0.0 { 0 } else { value.to_bits() });
    }

    fn f64(&mut self, value: f64) {
        self.0
            .write_u64(if value == 0.0 { 0 } else { value.to_bits() });
    }

    fn f32s(&mut self, values: &[f32]) {
        for &value in values {
            self.f32(value);
        }
    }

    /// An image by its identity: its size and the allocation of its pixels, which
    /// `Image`'s `PartialEq` compares.
    fn image(&mut self, image: &Image) {
        self.0.write_u32(image.width());
        self.0.write_u32(image.height());
        self.0.write_usize(image.data_ptr());
    }

    fn camera(&mut self, camera: &Camera3d) {
        for value in camera.eye.into_iter().chain(camera.target).chain(camera.up) {
            self.f64(value);
        }
        match camera.projection {
            Projection3d::Perspective {
                fov_y_radians,
                z_near,
                z_far,
            } => {
                self.0.write_u8(0);
                self.f64(fov_y_radians);
                self.f64(z_near);
                self.f64(z_far);
            }
            Projection3d::Orthographic {
                half_height,
                z_near,
                z_far,
            } => {
                self.0.write_u8(1);
                self.f64(half_height);
                self.f64(z_near);
                self.f64(z_far);
            }
        }
    }

    fn punctual_light(&mut self, light: &PunctualLight3d) {
        match light {
            PunctualLight3d::Point(point) => {
                self.0.write_u8(0);
                self.f32s(&point.position);
                self.f32s(&point.color);
                self.f32(point.intensity);
                self.f32(point.range);
                self.0.write_u8(u8::from(point.casts_shadows));
            }
            PunctualLight3d::Spot(spot) => {
                self.0.write_u8(1);
                self.f32s(&spot.position);
                self.f32s(&spot.direction);
                self.f32s(&spot.color);
                self.f32(spot.intensity);
                self.f32(spot.range);
                self.f32(spot.inner_cone_angle);
                self.f32(spot.outer_cone_angle);
                self.0.write_u8(u8::from(spot.casts_shadows));
            }
        }
    }

    fn surface(&mut self, surface: Option<&SurfaceContent>) {
        match surface {
            None => self.0.write_u8(0),
            Some(SurfaceContent::Image(image)) => {
                self.0.write_u8(1);
                self.image(image);
            }
            // `SurfacePicture` compares by its list's fingerprint.
            Some(SurfaceContent::Picture { list, background }) => {
                self.0.write_u8(2);
                self.0.write_u64(list.fingerprint());
                background.hash(&mut self.0);
            }
            Some(SurfaceContent::Layer(surface)) => {
                self.0.write_u8(3);
                surface.id.hash(&mut self.0);
                self.f64(surface.size.width);
                self.f64(surface.size.height);
            }
        }
    }

    fn instance(&mut self, instance: &MeshInstance3d) {
        self.0.write_u64(instance.mesh.content_hash());
        self.0.write_u8(u8::from(instance.pose.is_some()));
        if let Some(pose) = &instance.pose {
            self.0.write_u64(pose.content_hash());
        }
        self.0.write_u8(u8::from(instance.weights.is_some()));
        if let Some(weights) = &instance.weights {
            self.0.write_u64(weights.content_hash());
        }
        for &value in &instance.transform.m {
            self.f64(value);
        }
        // Every field by name, so that a new one does not compile until it is hashed.
        let PbrMaterial {
            base_color,
            metallic,
            roughness,
            emissive,
            base_color_texture,
            surface_size,
            metallic_roughness_texture,
            normal_texture,
            normal_scale,
            emissive_texture,
            occlusion_texture,
            occlusion_strength,
            alpha_mode,
            wrap,
            pixelated,
            second_maps,
            unlit,
            double_sided,
        } = &instance.material;
        self.f32s(base_color);
        self.f32(*metallic);
        self.f32(*roughness);
        self.f32s(emissive);
        self.surface(base_color_texture.as_ref());
        self.0.write_u32(surface_size.0);
        self.0.write_u32(surface_size.1);
        for image in [
            metallic_roughness_texture,
            normal_texture,
            emissive_texture,
            occlusion_texture,
        ] {
            self.0.write_u8(u8::from(image.is_some()));
            if let Some(image) = image {
                self.image(image);
            }
        }
        self.f32(*normal_scale);
        self.f32(*occlusion_strength);
        self.alpha_mode(*alpha_mode);
        wrap.hash(&mut self.0);
        self.0.write_u8(u8::from(*pixelated));
        second_maps.hash(&mut self.0);
        self.0.write_u8(u8::from(*unlit));
        self.0.write_u8(u8::from(*double_sided));
    }

    fn alpha_mode(&mut self, mode: AlphaMode) {
        self.0.write_u8(match mode {
            AlphaMode::Painted => 0,
            AlphaMode::Opaque => 1,
            AlphaMode::Cutout { .. } => 2,
            AlphaMode::Blend => 3,
        });
        if let AlphaMode::Cutout { cutoff } = mode {
            self.f32(cutoff);
        }
    }

    fn scene(&mut self, scene: &Scene3d) {
        self.camera(&scene.camera);
        self.0.write_u32(scene.msaa_samples);
        scene.clear_color.hash(&mut self.0);
        for coefficient in scene.environment.radiance.coefficients() {
            self.f32s(coefficient);
        }
        self.0
            .write_u8(u8::from(scene.environment.reflection.is_some()));
        if let Some(map) = &scene.environment.reflection {
            self.0.write_u64(map.content_hash());
        }
        self.f32(scene.environment.intensity);
        self.0.write_usize(scene.lights.len());
        for light in &scene.lights {
            self.f32s(&light.direction);
            self.f32s(&light.color);
            self.f32(light.intensity);
            self.0.write_u8(u8::from(light.casts_shadows));
        }
        self.0.write_usize(scene.punctual_lights.len());
        for light in &scene.punctual_lights {
            self.punctual_light(light);
        }
        self.0.write_usize(scene.instances.len());
        for instance in &scene.instances {
            self.instance(instance);
        }
    }
}

// ============================================================================
// 2D-in-3D: Projected 2D UI Cards with Mat4 Perspective, Depth32Float & OIT
// ============================================================================

/// One 2D UI card (`Picture` or `Image`) placed in 3D space under a `4x4`
/// projective [`Matrix4`], depth-tested against sibling cards via `Depth32Float`.
///
/// Card local coordinates span `(0..width, 0..height)` on the `z = 0` plane
/// (`+X` right, `+Y` down in UI convention, mapped into centered 3D world space
/// `[-width/2..width/2, height/2..-height/2, 0]` before applying `transform` so
/// `Matrix4::rotation_y(angle)` rotates around the card's center).
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Card3d {
    /// 2D content (`DisplayList` or `Image`).
    pub content: SurfaceContent,
    /// Logical card width (`> 0.0`).
    pub width: f64,
    /// Logical card height (`> 0.0`).
    pub height: f64,
    /// 3D model/projective transform applied around the card's center (`z = 0`).
    pub transform: Matrix4,
    /// Card opacity (`0.0..=1.0`); values `< 1.0` participate in OIT when enabled.
    pub opacity: f32,
    /// Optional validated [`FragmentShader`] shading the projected 3D card.
    pub custom_shader: Option<FragmentShader>,
    /// Whether back-facing orientations remain visible (`true` by default for UI cards).
    pub double_sided: bool,
}

impl Card3d {
    /// Creates a 3D-projected 2D [`DisplayList`] card of `(width, height)` logical pixels.
    ///
    /// # Errors
    /// Returns [`SurfaceDepthError`] if `list` exceeds [`MAX_SURFACE_DEPTH`].
    pub fn try_from_picture(
        list: Arc<DisplayList>,
        width: f64,
        height: f64,
        transform: Matrix4,
    ) -> Result<Self, SurfaceDepthError> {
        Ok(Self {
            content: SurfaceContent::try_picture(list, Color::TRANSPARENT)?,
            width,
            height,
            transform,
            opacity: 1.0,
            custom_shader: None,
            double_sided: true,
        })
    }

    /// Creates a 3D-projected [`Image`] card of `(width, height)` logical pixels.
    #[must_use]
    pub fn from_image(image: Image, width: f64, height: f64, transform: Matrix4) -> Self {
        Self {
            content: SurfaceContent::Image(image),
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
        if let SurfaceContent::Picture {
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

    /// Attaches a [`FragmentShader`] evaluated in perspective-correct card UV space.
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

    /// Whether dimensions, transform, opacity, content, and optional fragment shader are finite.
    #[must_use]
    pub fn is_finite(&self) -> bool {
        let content_ok = match &self.content {
            SurfaceContent::Picture { list, .. } => list.refused().non_finite() == 0,
            SurfaceContent::Image(_) => true,
            SurfaceContent::Layer(surface) => surface.is_finite(),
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

/// 3D rendering context of [`Card3d`] layers sharing a single perspective
/// [`Camera3d`], a `Depth32Float` Z-buffer (for exact per-pixel intersection
/// between tilted UI cards), and optional Weighted Blended OIT.
#[derive(Clone, Debug)]
pub struct CardScene3d {
    id: NonZeroU64,
    camera: Option<Camera3d>,
    perspective_distance: f64,
    cards: Vec<Card3d>,
    wboit: bool,
}

impl PartialEq for CardScene3d {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
            || (self.camera == other.camera
                && self.perspective_distance == other.perspective_distance
                && self.wboit == other.wboit
                && self.cards == other.cards)
    }
}

impl Default for CardScene3d {
    fn default() -> Self {
        Self::new()
    }
}

impl CardScene3d {
    /// Creates a [`CardScene3d`] with automatic UI perspective (`distance = 600.0` px)
    /// and Weighted Blended OIT enabled for translucent cards.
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

    /// Unique fingerprint key for this immutable spatial card group.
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

    /// Appends a [`Card3d`] to the shared 3D depth space.
    #[must_use]
    pub fn with_card(mut self, card: Card3d) -> Self {
        self.cards.push(card);
        self.id = mint_spatial_id();
        self
    }

    /// Enables or disables Weighted Blended Order-Independent Transparency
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

    /// Cards in this 3D card group.
    #[inline]
    #[must_use]
    pub fn cards(&self) -> &[Card3d] {
        &self.cards
    }

    /// Whether Weighted Blended OIT is enabled for translucent cards.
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

    /// Maximum nested 2D surface depth across all cards in this group (`0` if none).
    #[must_use]
    pub fn max_surface_depth(&self) -> u8 {
        self.cards
            .iter()
            .filter_map(|card| match &card.content {
                SurfaceContent::Picture { list, .. } => {
                    Some(list.surface_depth().saturating_add(1))
                }
                SurfaceContent::Image(_) | SurfaceContent::Layer(_) => None,
            })
            .max()
            .unwrap_or(0)
    }

    /// Whether camera parameters and all cards are finite.
    #[must_use]
    pub fn is_finite(&self) -> bool {
        self.perspective_distance.is_finite()
            && self.perspective_distance > 0.0
            && self.perspective_distance <= 1e6
            && self.camera.as_ref().is_none_or(Camera3d::is_finite)
            && self.cards.iter().all(Card3d::is_finite)
    }

    /// Whether any projected card's 2D [`DisplayList`] references an external texture.
    #[must_use]
    pub fn has_texture(&self) -> bool {
        self.cards.iter().any(|card| {
            matches!(
                &card.content,
                SurfaceContent::Picture { list, .. } if list.volatile_extent().is_some()
            )
        })
    }

    /// Hit-tests `viewport_pt` (in logical coordinates inside `viewport`) against
    /// all [`Card3d`]s under perspective projection, returning the depth-nearest
    /// [`CardHit`] and the `(x, y)` point in that card's 2D space.
    #[must_use]
    pub fn raycast(&self, viewport_pt: Point<f64>, viewport: Rect<f64>) -> Option<CardHit> {
        let cam = self.effective_camera(viewport.height());
        let ray = cam.screen_to_ray(viewport_pt, viewport)?;
        let mut best: Option<CardHit> = None;

        for (idx, card) in self.cards.iter().enumerate() {
            let corners = card.world_corners();
            let sides = Sides::unmirrored(!card.double_sided);
            let tri_a = moller_trumbore(ray, corners[0], corners[3], corners[2], sides)
                .map(|(t, bu, bv)| (t, f64::from(bv), f64::from(bu + bv)));
            let tri_b = moller_trumbore(ray, corners[0], corners[2], corners[1], sides)
                .map(|(t, bu, bv)| (t, f64::from(bu + bv), f64::from(bu)));
            let hit = match (tri_a, tri_b) {
                (Some(a), Some(b)) => Some(if a.0 <= b.0 { a } else { b }),
                (Some(a), None) => Some(a),
                (None, Some(b)) => Some(b),
                (None, None) => None,
            };
            if let Some((dist, u, v)) = hit
                && best.is_none_or(|prev| dist < prev.distance)
            {
                best = Some(CardHit {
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
