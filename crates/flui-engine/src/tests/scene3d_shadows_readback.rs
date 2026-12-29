//! GPU readbacks of the shadows a `Scene3d`'s lights cast, against where geometry says each falls
//! (ADR-0571).

use flui_foundation::geometry::Matrix4;
use flui_painting::{
    scene3d::{
        Camera3d, DirectionalLight3d, MAX_PUNCTUAL_LIGHTS, Mesh3d, MeshInstance3d, PbrMaterial,
        PointLight3d, PunctualLight3d, Scene3d, SpotLight3d,
    },
    styling::Color,
};

use super::scene3d_readback::{pixel_at, render_160x100, unlit};

/// Where the light of every scene here is.
const LIGHT: [f64; 3] = [0.8, 0.0, 1.2];
/// Where the light's rays through the middle of the blocker end.
const AIM: [f32; 3] = [-1.0, 0.0, -1.0];
/// How far above the wall the blocker hangs, and half its side.
const BLOCKER: (f64, f64) = (0.4, 0.1);
/// The levels a lit pixel and a shadowed one lie on either side of.
const LIT: u8 = 40;

/// The world point on the wall at the centre of pixel `(x, y)`, 50 pixels to a unit.
fn wall_at(x: u32, y: u32) -> [f64; 2] {
    [
        (f64::from(x) + 0.5) / 50.0 - 1.6,
        1.0 - (f64::from(y) + 0.5) / 50.0,
    ]
}

/// The shadow the blocker casts on the wall: its image from [`LIGHT`], larger as the light is nearer
/// the blocker than the wall.
fn shadow() -> Square {
    let grown = LIGHT[2] / (LIGHT[2] - BLOCKER.0);
    let middle = [0, 1].map(|axis| LIGHT[axis] * (1.0 - grown));
    (middle, BLOCKER.1 * grown)
}

/// A white wall that fills the view, with a small square hung over the middle of it, both turned
/// by `turn` along with the camera, so that the picture is the same whichever way it faces.
fn blocked_wall(turn: Matrix4) -> Scene3d {
    let white = || PbrMaterial::from_color(Color::WHITE, 1.0);
    let side = 2.0 * BLOCKER.1;
    #[expect(clippy::cast_possible_truncation, reason = "a fifth of a unit")]
    let side = side as f32;
    let mut camera = Camera3d::orthographic(turned(turn, [0.0, 0.0, 2.0]), [0.0; 3], 1.0)
        .with_clip_planes(0.1, 10.0);
    camera.up = turned(turn, [0.0, 1.0, 0.0]);
    unlit(camera)
        .with_instance(MeshInstance3d::new(Mesh3d::quad(3.4, 2.2), white(), turn))
        .with_instance(MeshInstance3d::new(
            Mesh3d::quad(side, side),
            white(),
            turn * Matrix4::translation(0.0, 0.0, BLOCKER.0),
        ))
}

fn turned(turn: Matrix4, point: [f64; 3]) -> [f64; 3] {
    turn.transform_point3(point)
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "a position a few units away"
)]
fn narrowed(point: [f64; 3]) -> [f32; 3] {
    point.map(|axis| axis as f32)
}

/// A light at [`LIGHT`] turned by `turn`, bright enough to light the wall past [`LIT`].
fn point(turn: Matrix4) -> PointLight3d {
    PointLight3d::new(narrowed(turned(turn, LIGHT)), [1.0; 3], 4.0).shadows(true)
}

/// A light at [`LIGHT`] with a cone of `outer` radians towards the shadow.
fn spot(outer: f32) -> SpotLight3d {
    SpotLight3d::new(narrowed(LIGHT), AIM, [1.0; 3], 4.0)
        .cone(outer * 0.9, outer)
        .shadows(true)
}

/// The square of the wall in shadow: its middle and half its side.
type Square = ([f64; 2], f64);

/// Asserts that every pixel of `pixels` farther than a pixel and a half from the edge of `shadow`
/// is on its side of [`LIT`], of those `shone` says the light reaches; the blocker's own are left
/// out.
fn assert_shadow(
    pixels: &[u8],
    what: &str,
    (middle, half): Square,
    shone: impl Fn([f64; 2]) -> bool,
) {
    const MARGIN: f64 = 0.03;
    let (mut shadowed, mut lit) = (0, 0);
    for (x, y) in (0..100).flat_map(|y| (0..160).map(move |x| (x, y))) {
        let at = wall_at(x, y);
        let blocker = at[0].abs().max(at[1].abs()) - BLOCKER.1;
        let edge = (at[0] - middle[0]).abs().max((at[1] - middle[1]).abs()) - half;
        if blocker < MARGIN || edge.abs() < MARGIN || !shone(at) {
            continue;
        }
        let got = pixel_at(pixels, 160, x, y)[0];
        if edge < 0.0 {
            shadowed += 1;
            assert_eq!(got, 0, "{what}: ({x}, {y}) at {at:?} is in the shadow");
        } else {
            lit += 1;
            assert!(got > LIT, "{what}: ({x}, {y}) at {at:?} is lit, {got}");
        }
    }
    assert!(shadowed > 40 && lit > 1000, "{what}: {shadowed} and {lit}");
}

fn everywhere(_: [f64; 2]) -> bool {
    true
}

/// The shadow of a blocker falls where the light's rays past its edges meet the wall, and nothing
/// else darkens, whichever kind of light casts it: a point light, a spot light drawn into one
/// tile, one too wide for a tile, and a directional light that is not the scene's first.
///
/// Red-check: compare the surface where it lies, which speckles the wall, or let only the first sun
/// cast.
/// ```diff
/// src/shaders/scene3d/pbr.wgsl
/// -    let position = world_pos + lift;
/// +    let position = world_pos;
/// ```
/// ```diff
/// src/replay/scene3d/shadows.rs
/// -        let directional = scene.lights().iter().take(MAX_DIRECTIONAL_LIGHTS);
/// +        let directional = scene.lights().iter().take(1);
/// ```
#[test]
fn a_shadow_falls_where_the_rays_past_the_blocker_end() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let wall = |light: PunctualLight3d| {
        let scene = blocked_wall(Matrix4::IDENTITY).punctual_light(light);
        render_160x100(&renderer, scene)
    };
    let pixels = wall(point(Matrix4::IDENTITY).into());
    assert_shadow(&pixels, "point", shadow(), everywhere);
    let pixels = wall(spot(1.4).into());
    let inside_rim = |at: [f64; 2]| at[0] < 1.2;
    assert_shadow(&pixels, "wide spot", shadow(), inside_rim);
    let pixels = wall(spot(0.7).into());
    let in_cone = |at: [f64; 2]| (at[0] + 0.4).hypot(at[1]) < 0.45;
    assert_shadow(&pixels, "spot", shadow(), in_cone);

    // Its rays run along `AIM`, so the shadow lies as far aside as the blocker hangs high.
    let faint = DirectionalLight3d::new([0.0, 0.0, -1.0], [1.0; 3], 1e-6).shadows(true);
    let sun = DirectionalLight3d::new(AIM, [1.0; 3], 2.0).shadows(true);
    let scene = blocked_wall(Matrix4::IDENTITY).with_lights(vec![faint, sun]);
    let pixels = render_160x100(&renderer, scene);
    let beside = ([-BLOCKER.0, 0.0], BLOCKER.1);
    assert_shadow(&pixels, "second sun", beside, everywhere);
}

/// The middle of the shadow lies on the edge between two faces of the cube around a point light,
/// and the shadow is whole there, whichever way the scene is turned: every face draws and is read
/// with its own right and up.
///
/// Red-check: read the tile of the other face of a pair, or draw a face upside down.
/// ```diff
/// src/shaders/scene3d/pbr.wgsl
/// -        origin = select(origins.xy, origins.zw, (face.index & 1u) == 1u);
/// +        origin = select(origins.xy, origins.zw, (face.index & 1u) == 0u);
/// ```
/// ```diff
/// src/replay/scene3d/shadows.rs
/// -    ([0.0, -1.0, 0.0], [0.0, 0.0, 1.0]),
/// +    ([0.0, -1.0, 0.0], [0.0, 0.0, -1.0]),
/// ```
#[test]
fn a_point_light_casts_through_every_face_and_across_their_edges() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let quarter = std::f64::consts::FRAC_PI_2;
    let turns = [
        ("forward", Matrix4::IDENTITY),
        ("right", Matrix4::rotation_y(quarter)),
        ("back", Matrix4::rotation_y(2.0 * quarter)),
        ("left", Matrix4::rotation_y(-quarter)),
        ("up", Matrix4::rotation_x(quarter)),
        ("down", Matrix4::rotation_x(-quarter)),
        ("on its side", Matrix4::rotation_z(quarter)),
    ];
    for (way, turn) in turns {
        let scene = blocked_wall(turn).punctual_light(point(turn));
        assert_shadow(&render_160x100(&renderer, scene), way, shadow(), everywhere);
    }
}

/// With every light a scene shades with casting, the last of them still casts its own: the
/// others, too faint to see, take the rest of the atlas.
///
/// Red-check: keep the large cells, and the last tiles lie past the atlas.
/// ```diff
/// src/replay/scene3d/shadows.rs
/// -            _ => (SMALL_CELL, (2048, 2048)),
/// +            _ => (LARGE_CELL, (2048, 2048)),
/// ```
#[test]
fn the_last_of_twelve_casting_lights_casts_its_shadow() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let sun = DirectionalLight3d::new([0.0, 0.0, -1.0], [1.0; 3], 1e-6).shadows(true);
    let mut scene = blocked_wall(Matrix4::IDENTITY).with_lights(vec![sun; 4]);
    for _ in 1..MAX_PUNCTUAL_LIGHTS {
        let faint = PointLight3d::new([0.0, 0.0, 1.5], [1.0; 3], 1e-6).shadows(true);
        scene = scene.punctual_light(faint);
    }
    let scene = scene.punctual_light(point(Matrix4::IDENTITY));
    let pixels = render_160x100(&renderer, scene);
    assert_shadow(&pixels, "the last", shadow(), everywhere);
}
