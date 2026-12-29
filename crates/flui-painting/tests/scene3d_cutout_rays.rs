//! A ray goes through the holes of a cut-out: what shows through a leaf is what a tap on it takes.

use std::sync::Arc;

use flui_foundation::geometry::{Matrix4, Point, Rect};
use flui_painting::{
    Canvas,
    paint::{Image, ImagePixels, Ktx2Format, Ktx2Image},
    scene3d::{AlphaMode, Camera3d, Mesh3d, MeshInstance3d, PbrMaterial, Scene3d, Vertex3d},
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
/// Red-check: a hole is refused after it has hidden what is behind it
/// ```diff
/// src/scene3d/bvh.rs
/// -                        if !is_there(uv) {
/// +                        closest_t = hit_t;
/// +                        if !is_there(uv) {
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
/// -    let between = |from: f64, to: f64, part: f64| (to - from).mul_add(part, from);
/// +    let between = |from: f64, to: f64, part: f64| if part < 0.5 { from } else { to };
/// ```
///
/// Red-check: a row is not mixed with the one below it
/// ```diff
/// src/scene3d/alpha.rs
/// -    Some(between(row(top)?, row(bottom)?, down))
/// +    Some(between(row(top)?, row(bottom)?, down.floor()))
/// ```
///
/// Red-check: the image ends at its sides
/// ```diff
/// src/scene3d/alpha.rs
/// -        let texel = |step: f64| (at.floor() + step).rem_euclid(side) as u32;
/// +        let texel = |step: f64| (at.floor() + step).clamp(0.0, side - 1.0) as u32;
/// ```
///
/// Red-check: the alpha of the base colour left out
/// ```diff
/// src/scene3d/alpha.rs
/// -        f64::from(self.base_color[3]) * texel >= f64::from(cutoff)
/// +        texel >= f64::from(cutoff)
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

/// A cutoff no texel reaches leaves nothing to meet. An image in blocks and a live surface, whose texels the processor
/// does not have, is met whole.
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
}
