//! A ray goes through the holes of a cut-out: what shows through a leaf is what a tap on it takes.

use std::sync::Arc;

use flui_foundation::geometry::{Matrix4, Point, Rect};
use flui_painting::{
    Canvas,
    paint::{Image, ImagePixels, Ktx2Format, Ktx2Image},
    scene3d::{
        AlphaMode, Camera3d, Mesh3d, MeshInstance3d, PbrMaterial, Scene3d, TextureWrap, Vertex3d,
    },
    styling::Color,
};

const VIEWPORT: Rect<f64> = Rect {
    min: Point { x: 0.0, y: 0.0 },
    max: Point { x: 100.0, y: 100.0 },
};

/// The range of `u` or `v` that shows an image once.
const WHOLE: [f32; 2] = [0.0, 1.0];

/// The bytes of `count` texels, the alpha of each `alpha` of its place.
fn texels(count: u8, alpha: impl Fn(u8) -> u8) -> Vec<u8> {
    let texel = |at| [40, 160, 40, alpha(at)];
    (0..count).flat_map(texel).collect()
}

/// An image of 8 by 8 texels, whose alpha is `alpha` of the column.
fn columns(alpha: impl Fn(u8) -> u8) -> Image {
    Image::from_rgba8(8, 8, texels(64, |at| alpha(at % 8)))
}

fn half_floats(image: &Image) -> Image {
    let bytes = image.content().pixel_bytes().expect("decoded pixels");
    let half = |byte: &u8| match byte {
        0 => 0_u16,
        byte => (((f32::from(*byte) / 255.0).to_bits() >> 13) - (112 << 10)) as u16,
    };
    let bits = bytes.iter().flat_map(|byte| half(byte).to_le_bytes());
    Image::try_from_pixels(8, 8, bits.collect(), ImagePixels::Rgba16Float).expect("finite")
}

/// Quads of the size of the view, one before the other in one mesh, each at its `z`, whose `u` goes over
/// the second range across the view and whose `v` over the third down it.
fn leaves(quads: &[(f32, [f32; 2], [f32; 2])]) -> Mesh3d {
    let corners = |&(z, [left, right], [top, bottom]): &(f32, [f32; 2], [f32; 2])| {
        [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)].map(|(x, y)| {
            let u = if x < 0.0 { left } else { right };
            let v = if y > 0.0 { top } else { bottom };
            Vertex3d::new([x, y, z], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0, 1.0], [u, v])
        })
    };
    let quad = |at: usize| [0, 1, 2, 0, 2, 3].map(|corner| at as u32 * 4 + corner);
    Mesh3d::try_new(
        quads.iter().flat_map(corners).collect(),
        (0..quads.len()).flat_map(quad).collect(),
    )
    .expect("quads")
}

fn scene(mesh: &Mesh3d, materials: impl IntoIterator<Item = PbrMaterial>) -> Scene3d {
    let camera = Camera3d::orthographic([0.0, 0.0, 4.0], [0.0, 0.0, 0.0], 1.0);
    let instances = materials.into_iter().enumerate().map(|(at, material)| {
        let behind = Matrix4::translation(0.0, 0.0, -(at as f64));
        MeshInstance3d::new(mesh.clone(), material, behind)
    });
    instances.fold(Scene3d::new(camera), Scene3d::with_instance)
}

/// The instance and the quad of its mesh the ray through `x`, a share of the view, meets first.
fn met(scene: &Scene3d, x: f64) -> Option<(usize, u32)> {
    let hit = scene.raycast(Point::new(x * 100.0, 30.0), VIEWPORT)?;
    Some((hit.instance_index, hit.triangle_index / 2))
}

/// The near leaf of a mesh fills the left half of the view and the far one the right, so each half
/// answers the leaf seen in it. A mode that has no holes answers the near one everywhere.
///
/// Red-check: a hole is met as a leaf is
/// ```diff
/// src/scene3d/bvh.rs
/// -    is_there(&hit).then_some(hit)
/// +    (is_there(&hit) || true).then_some(hit)
/// ```
#[test]
fn a_ray_goes_through_a_hole_to_the_leaf_of_the_mesh_behind_it() {
    let mesh = leaves(&[(0.5, WHOLE, WHOLE), (-0.5, [1.0, 0.0], WHOLE)]);
    let half = columns(|x| if x < 4 { 255 } else { 0 });
    for image in [half_floats(&half), half] {
        let answers = |mode| {
            let material = PbrMaterial::default().base_color_image(image.clone());
            let scene = scene(&mesh, [material.alpha_mode(mode)]);
            [0.25, 0.75].map(|x| met(&scene, x))
        };
        let near = Some((0, 0));
        assert_eq!(
            answers(AlphaMode::Cutout { cutoff: 0.5 }),
            [near, Some((0, 1))],
            "{:?}",
            image.pixels()
        );
        for mode in [
            AlphaMode::Painted,
            AlphaMode::Opaque,
            AlphaMode::Blend,
            AlphaMode::Cutout { cutoff: 0.0 },
        ] {
            assert_eq!(answers(mode), [near, near], "{mode:?}");
        }
    }
}

/// Behind the hole of one instance stands the next, and behind that of the last nothing.
#[test]
fn a_ray_goes_through_a_hole_to_the_instance_behind_it() {
    let mesh = leaves(&[(0.0, WHOLE, WHOLE)]);
    let leaf = |from| {
        let image = columns(|x| if x < from { 255 } else { 0 });
        let material = PbrMaterial::default().base_color_image(image);
        material.alpha_mode(AlphaMode::Cutout { cutoff: 0.5 })
    };
    let scene = scene(&mesh, [leaf(2), leaf(5)]);
    let met = [0.15, 0.45, 0.8].map(|x| met(&scene, x));
    assert_eq!(met, [Some((0, 0)), Some((1, 0)), None]);

    let all = scene.raycast_all(Point::new(45.0, 30.0), VIEWPORT);
    assert_eq!(all.len(), 1, "a hole is not among what a ray meets");
}

/// The edge a ray finds is where the shader draws it from near: between texels, under the alpha the
/// material gives them, on an image that repeats.
///
/// Red-check: the alpha of the texel the point is in
/// ```diff
/// src/scene3d/alpha.rs
/// -    (to - from).mul_add(part, from)
/// +    if part < 0.5 { from } else { to }
/// ```
///
/// Red-check: a row is not mixed with the one below it
/// ```diff
/// src/scene3d/alpha.rs
/// -        Some(between(row(top)?, row(top + 1.0)?, down))
/// +        Some(between(row(top)?, row(top + 1.0)?, down.floor()))
/// ```
///
/// Red-check: the image ends at its sides
/// ```diff
/// src/scene3d/texture_wrap.rs
/// -            Self::Repeat => at.rem_euclid(count),
/// +            Self::Repeat => at.clamp(0.0, count - 1.0),
/// ```
///
/// Red-check: the alpha of the base colour left out
/// ```diff
/// src/scene3d/alpha.rs
/// -        f64::from(self.base_color[3]) * f64::from(share) * texel >= f64::from(cutoff)
/// +        f64::from(share) * texel >= f64::from(cutoff)
/// ```
#[test]
fn a_ray_finds_the_edge_where_the_picture_has_it() {
    // The alpha of texel `n` along the axis is `0.098 * (n + 1)`, and its middle is at `n + 0.5`.
    let across = Image::from_rgba8(8, 4, texels(32, |at| 25 + 25 * (at % 8)));
    let down = Image::from_rgba8(4, 8, texels(32, |at| 25 + 25 * (at / 4)));
    let edge = (0.43 / 0.098_04 - 0.5) / 8.0;
    for (range, whole, cutoff) in [
        (WHOLE, 1.0, 0.43),
        (WHOLE, 0.5, 0.215),
        ([1.0, 2.0], 1.0, 0.43),
        ([-1.0, 0.0], 1.0, 0.43),
    ] {
        for (image, is_down) in [(&across, false), (&down, true)] {
            let material = PbrMaterial::default().base_color_image(image.clone());
            let mut material = material.alpha_mode(AlphaMode::Cutout { cutoff });
            material.base_color[3] = whole;
            let quad = if is_down {
                (0.0, WHOLE, range)
            } else {
                (0.0, range, WHOLE)
            };
            let scene = scene(&leaves(&[quad]), [material]);
            let is_met = |along: f64| {
                let (x, y) = if is_down { (0.3, along) } else { (along, 0.3) };
                let hit = scene.raycast(Point::new(x * 100.0, y * 100.0), VIEWPORT);
                hit.is_some()
            };
            let case = format!("{range:?} of {whole}, down: {is_down}");
            assert!(!is_met(edge - 0.01), "{case}");
            assert!(is_met(edge + 0.01), "{case}");
        }
    }
}

/// Past the sides of an image a ray finds what the material shows there, and of a pixelated one the texel it is in.
///
/// Red-check: a turned image begins with the texel after its last
/// ```diff
/// src/scene3d/texture_wrap.rs
/// -                there_and_back.min(2.0 * count - 1.0 - there_and_back)
/// +                there_and_back.min(2.0 * count - there_and_back)
/// ```
///
/// Red-check: an image that ends goes on with its first texel
/// ```diff
/// src/scene3d/texture_wrap.rs
/// -            Self::Clamp => at.clamp(0.0, count - 1.0),
/// +            Self::Clamp => at.clamp(0.0, count) % count,
/// ```
///
/// Red-check: a ray mixes the texels of a pixelated surface
/// ```diff
/// src/scene3d/alpha.rs
/// -        if self.shows_pixels() {
/// +        if false {
/// ```
#[test]
fn a_ray_finds_what_is_past_the_sides_of_a_picture() {
    let image = Image::from_rgba8(8, 4, texels(32, |at| 25 + 25 * (at % 8)));
    let texel = |at: f64| 25.0 * (at + 1.0) / 255.0;
    let edge = (0.43 / texel(0.0) - 0.5) / 8.0;
    let plain = PbrMaterial::default()
        .base_color_image(image)
        .alpha_mode(AlphaMode::Cutout { cutoff: 0.43 });
    let wrapped = |wrap| plain.clone().wrap(wrap, TextureWrap::Repeat);
    let pixelated = plain.clone().pixelated(true);
    let mirrored = wrapped(TextureWrap::Mirror);
    let ending = wrapped(TextureWrap::Clamp);
    for (what, material, range, met, missed) in [
        ("turned", &mirrored, [1.0, 2.0], 0.99 - edge, 1.01 - edge),
        (
            "turned twice",
            &mirrored,
            [-2.0, -1.0],
            edge + 0.01,
            edge - 0.01,
        ),
        ("as it is", &mirrored, WHOLE, edge + 0.01, edge - 0.01),
        ("its last texel", &ending, [0.0, 2.0], 0.9, 0.1),
        ("its first texel", &ending, [-1.0, 1.0], 0.9, 0.49),
        ("squares", &pixelated, WHOLE, 0.51, 0.49),
    ] {
        let scene = scene(&leaves(&[(0.0, range, WHOLE)]), [material.clone()]);
        assert!(self::met(&scene, met).is_some(), "{what}");
        assert!(self::met(&scene, missed).is_none(), "{what}");
    }
}

/// A cutoff no texel reaches leaves nothing to meet. An image in blocks and a live surface, whose texels the processor
/// does not have, is met whole, and so is one without a texel.
///
/// Red-check: a texel is looked for where there is none
/// ```diff
/// src/scene3d/alpha.rs
/// -        if image.width() == 0 || image.height() == 0 {
/// +        if false {
/// ```
#[test]
fn a_ray_meets_nothing_of_what_is_not_there_and_all_of_what_is_not_known() {
    let mesh = leaves(&[(0.0, WHOLE, WHOLE)]);
    let cutout = |material: PbrMaterial| material.alpha_mode(AlphaMode::Cutout { cutoff: 0.5 });
    let meets = |material| met(&scene(&mesh, [cutout(material)]), 0.5).is_some();

    assert!(!meets(PbrMaterial::from_color(
        Color::rgba(0, 0, 0, 100),
        1.0
    )));
    assert!(meets(PbrMaterial::default()));
    let drawn = Arc::new(Canvas::new().finish());
    let live = PbrMaterial::default().try_live_2d_surface(drawn, 8, 8, Color::TRANSPARENT);
    assert!(meets(live.expect("one surface")));

    let block = [0; 16];
    let blocks = Ktx2Image::encode(Ktx2Format::Bc3RgbaUnorm, 4, 4, &[&block]).expect("one block");
    let blocks = Image::from_ktx2_bytes(&blocks).expect("a container");
    assert!(meets(PbrMaterial::default().base_color_image(blocks)));

    let empty = PbrMaterial::default().base_color_image(Image::from_rgba8(0, 0, Vec::new()));
    for wrap in [TextureWrap::Repeat, TextureWrap::Mirror, TextureWrap::Clamp] {
        let empty = empty.clone().wrap(wrap, wrap);
        assert!(meets(empty.clone()), "{wrap:?}");
        assert!(meets(empty.pixelated(true)), "{wrap:?}");
    }
}

/// A tap past the side of an interface lands where the picture there is from: on its side, or, where the material
/// says that it repeats, on the part of it that shows.
///
/// Red-check: a tap lands on the side of every interface
/// ```diff
/// src/scene3d/scene.rs
/// -            along_u.part_at(f64::from(uv[0])) * size.width,
/// +            f64::from(uv[0].clamp(0.0, 1.0)) * size.width,
/// ```
///
/// Red-check: the last pixel of an interface in tiles is its first
/// ```diff
/// src/scene3d/texture_wrap.rs
/// -        let number = if at > 0.0 { at.ceil() - 1.0 } else { at.floor() };
/// +        let number = at.floor();
/// ```
#[test]
fn a_tap_past_the_side_of_an_interface_lands_on_what_shows_there() {
    let surface = PbrMaterial::default()
        .try_live_2d_surface(Arc::new(Canvas::new().finish()), 200, 100, Color::WHITE)
        .expect("one surface deep");
    let at = |material: &PbrMaterial, [u, v]: [f32; 2]| {
        let leaf = leaves(&[(0.0, [u; 2], [v; 2])]);
        let scene = scene(&leaf, [material.clone()]);
        let hit = scene.raycast(Point::new(50.0, 30.0), VIEWPORT);
        let at = hit.and_then(|hit| hit.surface_2d_point);
        at.map(|at| (at.x, at.y)).expect("a point of the interface")
    };
    let mixed = (surface.clone()).wrap(TextureWrap::Repeat, TextureWrap::Mirror);
    for (material, uv, expected) in [
        (&surface, [1.25, -0.25], (200.0, 0.0)),
        (&mixed, [1.25, 1.25], (50.0, 75.0)),
        (&mixed, [-0.25, -0.25], (150.0, 25.0)),
        (&mixed, [1.0, 1.0], (200.0, 100.0)),
        (&mixed, [2.0, 2.0], (200.0, 0.0)),
        (&mixed, [0.25, 0.75], (50.0, 75.0)),
    ] {
        let (x, y) = at(material, uv);
        assert!(
            (x - expected.0).abs() < 1e-3 && (y - expected.1).abs() < 1e-3,
            "{uv:?}: {x}, {y}"
        );
    }
}
