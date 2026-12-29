//! Which lights of a scene cast a shadow, and where each draws its depths
//! (ADR-0573).
//!
//! Every light that casts one draws into tiles of one depth atlas, in one
//! pass: a directional light and a spot light into one tile, a point light into
//! six, one for each face of the cube around it. A tile is a square of whole
//! cells, a large one two cells a side, and the cells are taken in Morton order
//! with the large tiles first, so every tile is aligned and none is refused:
//! the most lights a scene shades with fill the atlas exactly.

use flui_foundation::geometry::Matrix4;
use flui_painting::scene3d::{
    DirectionalLight3d, MAX_PUNCTUAL_LIGHTS, MeshInstance3d, PunctualLight3d, Scene3d, SpotLight3d,
};

use rustc_hash::FxHashMap;

use super::{
    bent::DrawnMesh,
    lighting::MAX_DIRECTIONAL_LIGHTS,
    uniforms::{GpuLightShadow, MAX_SHADOW_LIGHTS},
};

/// The side of the atlas's cells where the scene leaves room for it.
const LARGE_CELL: u32 = 512;
/// The side of its cells in a scene whose shadows need more than sixteen.
const SMALL_CELL: u32 = 256;
/// The cells of a tile of a directional or a spot light.
const LARGE_TILE_CELLS: u32 = 4;
/// The faces of a cube, each a tile of one cell.
const FACES: u32 = 6;

const _: () = assert!(
    (MAX_DIRECTIONAL_LIGHTS as u32) * LARGE_TILE_CELLS + (MAX_PUNCTUAL_LIGHTS as u32) * FACES == 64
);

/// The most views a scene's shadows are drawn from.
pub(super) const MAX_SHADOW_VIEWS: usize =
    MAX_DIRECTIONAL_LIGHTS + MAX_PUNCTUAL_LIGHTS * FACES as usize;

/// Texels of a tile past what a light shines on, on each side, which the
/// filter reads at the edge of the light.
const GUARD: f64 = 2.0;

/// The widest half-angle a spot light draws into one tile. A wider one spreads
/// the texels of a flat tile thin at its rim, so it draws into the six faces of
/// a point light.
const WIDEST_FLAT_CONE: f32 = std::f32::consts::FRAC_PI_3;

/// The share of its reach a light at a point starts to cast at. A depth is an `f32` below one, so at
/// the reach it tells two surfaces apart by 6e-8 of it over this share, a sixth of the texel the
/// shader lifts a surface by; a smaller share would speckle what lies far away.
const NEAR_SHARE: f64 = 1e-4;

/// The share of the way to the farthest corner of the scene it starts to cast at, where its range is
/// short. Nearer than that, the `f32` positions of a triangle as wide as the scene no longer say on
/// which side of the light it is cut, and it darkens a face of the cube or leaves one empty.
const NEAR_SHARE_OF_SCENE: f64 = 2e-6;

/// The least a light at a point casts as far as, and the tangent of the narrowest cone it casts in:
/// `Matrix4::perspective_rh` has no lens for less than a millionth of either.
const SHORTEST_REACH: f64 = 0.02;
const NARROWEST_CONE: f64 = 1e-4;

/// The faces of the cube around a point light: the direction each looks along
/// and what is up in it. `shadowFace` in `pbr.wgsl` picks one and its axes.
const CUBE: [([f64; 3], [f64; 3]); FACES as usize] = [
    ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
    ([-1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
    ([0.0, 1.0, 0.0], [0.0, 0.0, 1.0]),
    ([0.0, -1.0, 0.0], [0.0, 0.0, 1.0]),
    ([0.0, 0.0, 1.0], [0.0, 1.0, 0.0]),
    ([0.0, 0.0, -1.0], [0.0, 1.0, 0.0]),
];

/// A box in the world, along its axes.
#[derive(Clone, Copy, Debug)]
pub(super) struct WorldBox {
    low: [f64; 3],
    high: [f64; 3],
}

impl WorldBox {
    /// The box that holds nothing.
    pub(super) const EMPTY: Self = Self {
        low: [f64::INFINITY; 3],
        high: [f64::NEG_INFINITY; 3],
    };

    /// What `instance`'s mesh fills.
    pub(super) fn of(instance: &MeshInstance3d) -> Self {
        let (low, high) = instance.bounds();
        let local = Self {
            low: low.map(f64::from),
            high: high.map(f64::from),
        };
        let mut world = Self::EMPTY;
        for corner in local.corners() {
            world = world.with(instance.transform.transform_point3(corner));
        }
        world
    }

    fn with(self, point: [f64; 3]) -> Self {
        Self {
            low: std::array::from_fn(|axis| self.low[axis].min(point[axis])),
            high: std::array::from_fn(|axis| self.high[axis].max(point[axis])),
        }
    }

    /// The smallest box that holds both.
    pub(super) fn union(self, other: Self) -> Self {
        self.with(other.low).with(other.high)
    }

    fn corners(self) -> impl Iterator<Item = [f64; 3]> {
        (0..8).map(move |corner| {
            std::array::from_fn(|axis| {
                if corner >> axis & 1 == 0 {
                    self.low[axis]
                } else {
                    self.high[axis]
                }
            })
        })
    }
}

/// A square of the atlas, in texels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Tile {
    pub(super) origin: (u32, u32),
    pub(super) side: u32,
}

/// What a light sees of the scene, and the tile it draws it into.
#[derive(Clone, Copy, Debug)]
pub(super) struct ShadowView {
    pub(super) view_proj: Matrix4,
    pub(super) tile: Tile,
}

impl ShadowView {
    /// Whether anything in `bounds` may be drawn into the tile. It errs
    /// towards drawn: a box is left out only when all of it lies on the far side
    /// of one plane of the view.
    pub(super) fn may_show(&self, bounds: &WorldBox) -> bool {
        let m = &self.view_proj.m;
        let mut outside = [true; 6];
        for [x, y, z] in bounds.corners() {
            let row = |at: usize| m[at] * x + m[at + 4] * y + m[at + 8] * z + m[at + 12];
            let (clip_x, clip_y, clip_z, w) = (row(0), row(1), row(2), row(3));
            for (outside, inside) in outside.iter_mut().zip([
                clip_x >= -w,
                clip_x <= w,
                clip_y >= -w,
                clip_y <= w,
                clip_z >= 0.0,
                clip_z <= w,
            ]) {
                *outside &= !inside;
            }
        }
        !outside.contains(&true)
    }
}

/// How a light that casts a shadow sees the scene.
#[derive(Clone, Copy)]
enum Caster<'s> {
    Directional(&'s DirectionalLight3d),
    Spot(&'s SpotLight3d),
    /// A light at a point, with its range: a point light or a wide spot.
    Around([f32; 3], f32),
}

impl<'s> Caster<'s> {
    /// The lights of `scene` that cast one, each with its place among those the
    /// shader reads.
    fn of(scene: &'s Scene3d) -> impl Iterator<Item = (usize, Self)> + Clone {
        let directional = scene.lights().iter().take(MAX_DIRECTIONAL_LIGHTS);
        let directional = directional.enumerate().filter_map(|(index, light)| {
            (light.casts_shadows && light.intensity > 0.0)
                .then_some((index, Self::Directional(light)))
        });
        let punctual = scene.punctual_lights().iter().take(MAX_PUNCTUAL_LIGHTS);
        let punctual = punctual.enumerate().filter_map(|(index, light)| {
            let caster = match light {
                PunctualLight3d::Point(point) if point.casts_shadows && point.intensity > 0.0 => {
                    Self::Around(point.position, point.range)
                }
                PunctualLight3d::Spot(spot) if spot.casts_shadows && spot.intensity > 0.0 => {
                    if spot.outer_cone_angle <= WIDEST_FLAT_CONE {
                        Self::Spot(spot)
                    } else {
                        Self::Around(spot.position, spot.range)
                    }
                }
                _ => return None,
            };
            Some((MAX_DIRECTIONAL_LIGHTS + index, caster))
        });
        directional.chain(punctual)
    }

    fn is_flat(self) -> bool {
        !matches!(self, Self::Around(..))
    }

    fn cells(self) -> u32 {
        if self.is_flat() {
            LARGE_TILE_CELLS
        } else {
            FACES
        }
    }
}

/// The atlas of a scene, the views drawn into it and what the shader reads of
/// each light's.
#[derive(Default)]
pub(super) struct ShadowPlan {
    /// What the instances of each mesh fill.
    meshes: FxHashMap<DrawnMesh, WorldBox>,
    size: (u32, u32),
    views: Vec<ShadowView>,
    lights: [GpuLightShadow; MAX_SHADOW_LIGHTS],
}

impl ShadowPlan {
    /// Plans the shadows the instances `drawn` of `scene` cast, in place of what it held.
    pub(super) fn plan(&mut self, scene: &Scene3d, drawn: &[MeshInstance3d]) {
        self.views.clear();
        self.lights = [GpuLightShadow::default(); MAX_SHADOW_LIGHTS];
        self.meshes.clear();
        if drawn.is_empty() || Caster::of(scene).next().is_none() {
            return;
        }
        let mut bounds = WorldBox::EMPTY;
        for (index, instance) in drawn.iter().enumerate() {
            let filled = WorldBox::of(instance);
            bounds = bounds.union(filled);
            (self.meshes.entry(DrawnMesh::of(index, instance)))
                .and_modify(|mesh| *mesh = mesh.union(filled))
                .or_insert(filled);
        }
        let bounds = &bounds;
        let casters = Caster::of(scene);
        let cells: u32 = casters.clone().map(|(_, caster)| caster.cells()).sum();
        let cell;
        (cell, self.size) = match cells {
            0..=4 => (LARGE_CELL, (1024, 1024)),
            5..=8 => (LARGE_CELL, (2048, 1024)),
            9..=16 => (LARGE_CELL, (2048, 2048)),
            _ => (SMALL_CELL, (2048, 2048)),
        };
        let mut taken = 0;
        let mut take = |cells: u32| {
            let origin = morton(taken);
            taken += cells;
            Tile {
                origin: (origin.0 * cell, origin.1 * cell),
                side: if cells == 1 { cell } else { 2 * cell },
            }
        };
        for (slot, caster) in casters.clone().filter(|(_, caster)| caster.is_flat()) {
            let tile = take(LARGE_TILE_CELLS);
            let (view_proj, texel) = match caster {
                Caster::Directional(light) => (directional_view(light, bounds), 0.0),
                Caster::Spot(light) => spot_view(light, bounds, tile.side),
                Caster::Around(..) => unreachable!("BUG: only flat casters are in this walk"),
            };
            self.views.push(ShadowView { view_proj, tile });
            self.lights[slot] = GpuLightShadow {
                view: view_proj.to_cols_array_f32(),
                tile: self.tile_uniform(tile),
                params: [GpuLightShadow::FLAT, texel, 0.0, 0.0],
            };
        }
        for (slot, caster) in casters {
            let Caster::Around(position, range) = caster else {
                continue;
            };
            let position = position.map(f64::from);
            let (near, far) = reach(position, range, bounds);
            let spread = spread(1.0, cell);
            let lens = Matrix4::perspective_rh(2.0 * spread.atan(), 1.0, near, far);
            let mut origins = [0.0; 16];
            let mut tile = None;
            for (face, (along, up)) in CUBE.into_iter().enumerate() {
                let square = take(1);
                let target = std::array::from_fn(|axis| position[axis] + along[axis]);
                self.views.push(ShadowView {
                    view_proj: lens * Matrix4::look_at_rh(position, target, up),
                    tile: square,
                });
                let [x, y, ..] = self.tile_uniform(square);
                origins[2 * face..2 * face + 2].copy_from_slice(&[x, y]);
                tile = Some(square);
            }
            let tile = tile.expect("BUG: a cube has faces");
            let steep = far / (far - near);
            self.lights[slot] = GpuLightShadow {
                view: origins,
                tile: self.tile_uniform(tile),
                params: [
                    GpuLightShadow::CUBE,
                    narrowed(2.0 * spread / f64::from(tile.side)),
                    narrowed(steep),
                    narrowed(steep * near),
                ],
            };
        }
    }

    /// Where `tile` starts in the atlas and how much of it it takes, from 0 to 1.
    fn tile_uniform(&self, tile: Tile) -> [f32; 4] {
        // Both are powers of two, so the shares are exact.
        let (width, height) = (f64::from(self.size.0), f64::from(self.size.1));
        [
            f64::from(tile.origin.0) / width,
            f64::from(tile.origin.1) / height,
            f64::from(tile.side) / width,
            f64::from(tile.side) / height,
        ]
        .map(narrowed)
    }

    /// The size of the atlas, where a light casts a shadow.
    pub(super) fn atlas(&self) -> Option<(u32, u32)> {
        (!self.views.is_empty()).then_some(self.size)
    }

    /// The views in the order they are drawn.
    pub(super) fn views(&self) -> &[ShadowView] {
        &self.views
    }

    /// What the instances of `mesh` fill, where a light casts a shadow of them.
    pub(super) fn bounds_of(&self, mesh: DrawnMesh) -> WorldBox {
        self.meshes.get(&mesh).copied().unwrap_or(WorldBox::EMPTY)
    }

    /// What the shader reads of each light: the directional ones, then the others.
    pub(super) fn lights(&self) -> &[GpuLightShadow; MAX_SHADOW_LIGHTS] {
        &self.lights
    }
}

/// The column and the row of the cell `index` cells along the Morton curve.
fn morton(index: u32) -> (u32, u32) {
    let even_bits = |bits: u32| (0..3).map(|bit| (bits >> (2 * bit) & 1) << bit).sum();
    (even_bits(index), even_bits(index >> 1))
}

/// The tangent of the half-angle a tile of `side` texels is drawn with, so that
/// a light of the half-angle whose tangent is `tangent` ends [`GUARD`] texels
/// before the tile does.
fn spread(tangent: f64, side: u32) -> f64 {
    let side = f64::from(side);
    tangent * side / (side - 2.0 * GUARD)
}

/// From where to where a light at `position` with `range` casts: as far as
/// `bounds` go, and no farther than it shines.
fn reach(position: [f64; 3], range: f32, bounds: &WorldBox) -> (f64, f64) {
    let farthest = bounds
        .corners()
        .map(|corner| {
            let [x, y, z]: [f64; 3] = std::array::from_fn(|axis| corner[axis] - position[axis]);
            (x * x + y * y + z * z).sqrt()
        })
        .fold(0.0, f64::max);
    // A little past the farthest corner, so that rounding leaves it inside.
    let far = (farthest * 1.01).min(f64::from(range));
    let far = if far.is_finite() {
        far.max(SHORTEST_REACH)
    } else {
        1e6
    };
    let near = (far * NEAR_SHARE).max(farthest * NEAR_SHARE_OF_SCENE);
    // A light that shines no farther than that casts nothing worth drawing; its view stays valid.
    (near.min(0.5 * far), far)
}

/// The view of `light` over its cone, and the side of a texel of its tile of
/// `side` texels at a distance of one along its axis.
fn spot_view(light: &SpotLight3d, bounds: &WorldBox, side: u32) -> (Matrix4, f32) {
    let position = light.position.map(f64::from);
    let along = unit(light.direction.map(f64::from));
    let (near, far) = reach(position, light.range, bounds);
    let tangent = f64::from(light.outer_cone_angle).tan().max(NARROWEST_CONE);
    let spread = spread(tangent, side);
    let target = std::array::from_fn(|axis| position[axis] + along[axis]);
    let view = Matrix4::look_at_rh(position, target, upright(along));
    let lens = Matrix4::perspective_rh(2.0 * spread.atan(), 1.0, near, far);
    (lens * view, narrowed(2.0 * spread / f64::from(side)))
}

/// What is up in a view along `along`.
fn upright(along: [f64; 3]) -> [f64; 3] {
    if along[1].abs() < 0.98 {
        [0.0, 1.0, 0.0]
    } else {
        [0.0, 0.0, 1.0]
    }
}

#[expect(clippy::cast_possible_truncation, reason = "uploaded as f32")]
fn narrowed(value: f64) -> f32 {
    value as f32
}

/// The view of `light` over the ball around `bounds`.
fn directional_view(light: &DirectionalLight3d, bounds: &WorldBox) -> Matrix4 {
    let WorldBox { low, high } = bounds;
    let center: [f64; 3] = std::array::from_fn(|axis| f64::midpoint(low[axis], high[axis]));
    let [dx, dy, dz]: [f64; 3] = std::array::from_fn(|axis| high[axis] - low[axis]);
    let radius = (0.5 * (dx * dx + dy * dy + dz * dz).sqrt()).max(1.0);
    let along = unit(light.direction.map(f64::from));
    let eye = std::array::from_fn(|axis| center[axis] - along[axis] * radius * 2.5);
    let view = Matrix4::look_at_rh(eye, center, upright(along));
    let lens =
        Matrix4::orthographic_rh(-radius, radius, -radius, radius, radius * 0.1, radius * 5.0);
    lens * view
}

fn unit([x, y, z]: [f64; 3]) -> [f64; 3] {
    let length = (x * x + y * y + z * z).sqrt().max(1e-6);
    [x / length, y / length, z / length]
}

#[cfg(test)]
mod tests {
    use flui_painting::{
        scene3d::{Camera3d, Mesh3d, PbrMaterial, PointLight3d},
        styling::Color,
    };

    use super::*;

    /// A scene of one cube lit by `suns` directional, `spots` spot and `points` point lights, all
    /// of which cast.
    fn planned(suns: usize, spots: usize, points: usize) -> ShadowPlan {
        let sun = DirectionalLight3d::new([0.0, -1.0, 0.0], [1.0; 3], 1.0).shadows(true);
        let mut scene = Scene3d::new(Camera3d::default())
            .with_lights(vec![sun; suns])
            .with_instance(MeshInstance3d::new(
                Mesh3d::cube(1.0),
                PbrMaterial::from_color(Color::WHITE, 1.0),
                Matrix4::IDENTITY,
            ));
        // The points come first, so that a large tile is placed after small ones are asked for.
        for _ in 0..points {
            let point = PointLight3d::new([0.0, 3.0, 0.0], [1.0; 3], 1.0);
            scene = scene.punctual_light(point.shadows(true));
        }
        for _ in 0..spots {
            let spot = SpotLight3d::new([0.0, 3.0, 0.0], [0.0, -1.0, 0.0], [1.0; 3], 1.0);
            scene = scene.punctual_light(spot.shadows(true));
        }
        let mut plan = ShadowPlan::default();
        plan.plan(&scene, scene.instances());
        plan
    }

    /// The tiles of every number of casting lights lie in the atlas and apart, and the atlas is the
    /// smallest that holds them: one tile takes what the single shadow map took, and the most
    /// lights a scene shades with fill the largest exactly.
    ///
    /// Red-check: walk the cells along a diagonal.
    /// ```diff
    /// src/replay/scene3d/shadows.rs
    /// -    (even_bits(index), even_bits(index >> 1))
    /// +    (even_bits(index), even_bits(index))
    /// ```
    #[test]
    fn the_tiles_of_every_mix_of_lights_lie_apart_in_the_atlas() {
        for (suns, spots) in (0..=4).flat_map(|suns| (0..=8).map(move |spots| (suns, spots))) {
            for points in 0..=8 - spots {
                let plan = planned(suns, spots, points);
                let what = format!("{suns} suns, {spots} spots, {points} points");
                let tiles: Vec<Tile> = plan.views().iter().map(|view| view.tile).collect();
                assert_eq!(tiles.len(), suns + spots + 6 * points, "{what}");
                let Some((width, height)) = plan.atlas() else {
                    assert!(tiles.is_empty(), "{what}");
                    continue;
                };
                for (at, tile) in tiles.iter().enumerate() {
                    let (x, y) = tile.origin;
                    assert!(
                        x + tile.side <= width && y + tile.side <= height,
                        "{what}: {tile:?}"
                    );
                    for other in &tiles[..at] {
                        let apart = |a: u32, b: u32| a >= b + other.side || b >= a + tile.side;
                        assert!(
                            apart(x, other.origin.0) || apart(y, other.origin.1),
                            "{what}: {tile:?} over {other:?}"
                        );
                    }
                }
            }
        }
        let shape = |(suns, spots, points)| {
            let plan = planned(suns, spots, points);
            (plan.atlas(), plan.views().last().map(|view| view.tile.side))
        };
        let expected = [
            ((0, 0, 0), None, None),
            ((1, 0, 0), Some((1024, 1024)), Some(1024)),
            ((0, 1, 0), Some((1024, 1024)), Some(1024)),
            ((1, 1, 0), Some((2048, 1024)), Some(1024)),
            ((0, 0, 1), Some((2048, 1024)), Some(512)),
            ((1, 0, 2), Some((2048, 2048)), Some(512)),
            ((4, 0, 8), Some((2048, 2048)), Some(256)),
        ];
        for (lights, atlas, last) in expected {
            assert_eq!(shape(lights), (atlas, last), "{lights:?}");
        }
    }

    /// A light draws what stands in its view and leaves out what does not: of the faces around a
    /// point light above a cube the one that looks down, and of a cube beside that face none.
    ///
    /// Red-check: draw everything everywhere.
    /// ```diff
    /// src/replay/scene3d/shadows.rs
    /// -        !outside.contains(&true)
    /// +        true
    /// ```
    #[test]
    fn a_view_leaves_out_what_stands_outside_it() {
        let plan = planned(0, 0, 1);
        let cube = plan.bounds_of(plan.meshes.keys().copied().next().expect("a mesh"));
        let seen: Vec<bool> = (plan.views().iter())
            .map(|view| view.may_show(&cube))
            .collect();
        assert_eq!(seen, [false, false, false, true, false, false]);
        let beside = WorldBox {
            low: [1.0, 2.5, -0.5],
            high: [2.0, 3.5, 0.5],
        };
        assert!(!plan.views()[3].may_show(&beside));
        assert!(plan.views()[0].may_show(&beside));
    }

    /// A tile goes [`GUARD`] texels past the edge of what it is drawn for, so the filter reads that
    /// edge from depths of the same light: what lies on the edge between two faces of a cube, and on
    /// the rim of a spot light's cone.
    ///
    /// Red-check: draw the light to the very edge of its tile.
    /// ```diff
    /// src/replay/scene3d/shadows.rs
    /// -    tangent * side / (side - 2.0 * GUARD)
    /// +    tangent
    /// ```
    #[test]
    fn a_tile_goes_two_texels_past_the_edge_of_its_light() {
        let past_edge = |view: &ShadowView, point: [f64; 3]| {
            let across = view.view_proj.transform_point3(point)[0].abs();
            f64::from(view.tile.side) * (1.0 - across) / 2.0
        };
        // The lamp is three above the origin and looks down.
        let face = past_edge(&planned(0, 0, 1).views()[3], [2.0, 1.0, 0.0]);
        assert!((face - 2.0).abs() < 1e-6, "{face}");
        let plan = planned(0, 1, 0);
        let rim = SpotLight3d::new([0.0; 3], [1.0; 3], [1.0; 3], 1.0).outer_cone_angle;
        let spot = past_edge(&plan.views()[0], [2.0 * f64::from(rim).tan(), 1.0, 0.0]);
        assert!((spot - 2.0).abs() < 1e-3, "{spot}");
    }

    /// A light that shines a hair's breadth or in a cone as thin as one still sees the scene through
    /// a lens: what lies behind it is outside its view.
    ///
    /// Red-check: take the range or the cone as it is given.
    /// ```diff
    /// src/replay/scene3d/shadows.rs
    /// -const SHORTEST_REACH: f64 = 0.02;
    /// +const SHORTEST_REACH: f64 = 0.0;
    /// ```
    /// ```diff
    /// src/replay/scene3d/shadows.rs
    /// -const NARROWEST_CONE: f64 = 1e-4;
    /// +const NARROWEST_CONE: f64 = 0.0;
    /// ```
    #[test]
    fn a_light_of_no_reach_or_width_still_has_a_lens() {
        let speck = |at: [f64; 3]| WorldBox { low: at, high: at };
        let scene = WorldBox {
            low: [-1.0; 3],
            high: [1.0; 3],
        };
        let down = [0.0, 0.0, -1.0];
        let light = SpotLight3d::new([0.0; 3], down.map(narrowed), [1.0; 3], 1.0);
        for light in [light.range(1e-5), light.cone(0.0, 1e-7)] {
            let view = ShadowView {
                view_proj: spot_view(&light, &scene, 1024).0,
                tile: Tile {
                    origin: (0, 0),
                    side: 1024,
                },
            };
            assert!(view.may_show(&speck([0.0, 0.0, -0.01])), "{light:?}");
            assert!(!view.may_show(&speck([0.0, 0.0, 0.01])), "{light:?}");
        }
    }
}
