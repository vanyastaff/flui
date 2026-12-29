//! GPU readbacks of what the alpha of a 3D material means: where a cut-out ends, what is seen
//! through its holes, the shape of its shadow, and an alpha that is ignored (ADR-0583).

use flui_foundation::geometry::Matrix4;
use flui_painting::{
    paint::Image,
    scene3d::{
        AlphaMode, DirectionalLight3d, EnvironmentLight3d, Mesh3d, MeshInstance3d, PbrMaterial,
        Scene3d, Vertex3d,
    },
    styling::Color,
};

use super::scene3d_readback::{
    front_orthographic, pixel_at, render_160x100, shaded_channel, unlit,
};

/// The size of the frame, and of an image [`wall`] shows texel for pixel.
const FRAME: (u32, u32) = (160, 100);
const GLOW: f32 = 0.4;

/// An image of the frame's size: black, with the alpha of each texel.
fn alphas(of: impl Fn(u32, u32) -> u8) -> Image {
    let texels = (0..FRAME.1).flat_map(|y| (0..FRAME.0).map(move |x| (x, y)));
    let texels = texels.flat_map(|(x, y)| [0, 0, 0, of(x, y)]);
    Image::from_rgba8(FRAME.0, FRAME.1, texels.collect())
}

/// A surface that gives off `colour` and is there where `image` reaches `cutoff`.
fn cutout(image: Image, cutoff: f32, colour: [f32; 3]) -> PbrMaterial {
    PbrMaterial::from_color(Color::WHITE, 1.0)
        .emissive(colour)
        .base_color_image(image)
        .alpha_mode(AlphaMode::Cutout { cutoff })
}

/// `material` over the whole of the view.
fn wall(material: PbrMaterial) -> MeshInstance3d {
    MeshInstance3d::new(Mesh3d::quad(3.2, 2.0), material, Matrix4::IDENTITY)
}

/// How much of each pixel of row `y` shows [`GLOW`].
fn shares(pixels: &[u8], y: u32) -> Vec<f32> {
    let whole = shaded_channel(GLOW);
    (0..FRAME.0)
        .map(|x| f32::from(pixel_at(pixels, FRAME.0, x, y)[0]) / whole)
        .collect()
}

/// The edge of a cut-out lies where its alpha is the cutoff: at four samples a pixel it crosses is
/// covered by its share, and at one a pixel is covered or not.
///
/// Red-check: the ramp not about the cutoff
/// ```diff
/// src/shaders/scene3d/pbr.wgsl
/// -    return select(there, clamp((alpha - cutoff) / ramp + 0.5, 0.0, 1.0), ramp > 1e-4);
/// +    return select(there, clamp((alpha - cutoff) / ramp, 0.0, 1.0), ramp > 1e-4);
/// ```
///
/// Red-check: the alpha of the depth is not turned into samples
/// ```diff
/// src/replay/scene3d/cutouts.rs
/// -                        alpha_to_coverage: entry_point == COVERAGE,
/// +                        alpha_to_coverage: false,
/// ```
#[test]
fn a_cut_out_ends_where_its_alpha_meets_the_cutoff() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    // Eight levels of alpha a pixel, and the edge a pixel further every four rows.
    // No texel has the level of a cutoff.
    let ramp = |x: u32, y: u32| (8 * x + 2 * y + 1).saturating_sub(480).min(255);
    let image = alphas(|x, y| u8::try_from(ramp(x, y)).expect("a level is at most 255"));
    for level in [64_u32, 128, 192] {
        let cutoff = f32::from(u8::try_from(level).expect("a level")) / 255.0;
        for samples in [4, 1] {
            let scene = unlit(front_orthographic())
                .with_msaa_samples(samples)
                .with_instance(wall(cutout(image.clone(), cutoff, [GLOW; 3])));
            let pixels = render_160x100(&renderer, scene);
            let mut parts = 0;
            for y in 10..90 {
                let shares = shares(&pixels, y);
                parts += shares
                    .iter()
                    .filter(|share| (0.1..0.9).contains(*share))
                    .count();
                let covered: f32 = shares.iter().sum();
                // The alpha of the texel at `x` is that of the middle of its pixel.
                let edge = f64::from(level + 479 - 2 * y) / 8.0 + 0.5;
                let off = (f64::from(FRAME.0) - edge - f64::from(covered)).abs();
                let most = if samples == 4 { 0.3 } else { 0.55 };
                assert!(
                    off <= most,
                    "row {y} at cutoff {level} and {samples} samples: {covered} pixels, edge {edge}"
                );
            }
            assert_eq!(parts > 40, samples == 4, "{parts} pixels covered in part");
        }
    }
}

/// An alpha that is the cutoff everywhere is there, one level less is not, and squares a pixel wide
/// are drawn whole with nothing between them, at either sample count.
///
/// Red-check: a flat alpha takes the middle of the ramp
/// ```diff
/// src/shaders/scene3d/pbr.wgsl
/// -    return select(there, clamp((alpha - cutoff) / ramp + 0.5, 0.0, 1.0), ramp > 1e-4);
/// +    return clamp((alpha - cutoff) / max(ramp, 1e-4) + 0.5, 0.0, 1.0);
/// ```
#[test]
fn a_texel_is_there_or_not() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let level = |level: u8| f32::from(level) / 255.0;
    let squares = alphas(|x, y| if (x + y) % 2 == 0 { 255 } else { 0 });
    let cases: [(&str, Image, f32, [f32; 2]); 5] = [
        ("the cutoff", alphas(|_, _| 128), level(128), [1.0, 1.0]),
        ("a level less", alphas(|_, _| 127), level(128), [0.0, 0.0]),
        ("all of it", alphas(|_, _| 255), 1.0, [1.0, 1.0]),
        ("a cutoff of nothing", alphas(|_, _| 0), 0.0, [1.0, 1.0]),
        ("squares", squares, 0.5, [1.0, 0.0]),
    ];
    for (what, image, cutoff, [even, odd]) in cases {
        for samples in [4, 1] {
            let scene = unlit(front_orthographic())
                .with_msaa_samples(samples)
                .with_instance(wall(cutout(image.clone(), cutoff, [GLOW; 3])));
            let shares = shares(&render_160x100(&renderer, scene), 50);
            for (x, &share) in shares.iter().enumerate() {
                let want = if x % 2 == 0 { even } else { odd };
                assert!(
                    (share - want).abs() < 0.01,
                    "{what} at {samples} samples, pixel {x}: {share}"
                );
            }
        }
    }
}

/// A pixel in the middle of a full texel is covered, and one in the middle of an empty texel is
/// not, also where the alpha jumps between the two and the cutoff is near to one of them. A full
/// texel has the alpha of the base colour.
///
/// Red-check: the ramp reaches past an empty texel and a full one
/// ```diff
/// src/shaders/scene3d/pbr.wgsl
/// -    let ramp = min(change, 2.0 * min(cutoff, whole - cutoff));
/// +    let ramp = change;
/// ```
///
/// Red-check: a full texel taken for one whatever the base colour
/// ```diff
/// src/shaders/scene3d/pbr.wgsl
/// -    let ramp = min(change, 2.0 * min(cutoff, whole - cutoff));
/// +    let ramp = min(change, 2.0 * min(cutoff, 1.0 - cutoff));
/// ```
#[test]
fn the_ramp_of_an_edge_ends_at_an_empty_texel_and_a_full_one() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    // The jump lies between two pixels that take their derivative together.
    // An anisotropic sampler takes some of the neighbour, which is a sample of the four at most.
    let image = alphas(|x, _| if x < 81 { 0 } else { 255 });
    for (cutoff, whole) in [(0.2, 1.0), (0.8, 1.0), (0.4, 0.5)] {
        let mut material = cutout(image.clone(), cutoff, [GLOW; 3]);
        material.base_color[3] = whole;
        let scene = unlit(front_orthographic())
            .with_msaa_samples(4)
            .with_instance(wall(material));
        let shares = shares(&render_160x100(&renderer, scene), 50);
        for (x, share) in shares.iter().enumerate() {
            let want = if x < 81 { 0.0 } else { 1.0 };
            assert!(
                (share - want).abs() < 0.3,
                "cutoff {cutoff} of {whole}, pixel {x}: {share}"
            );
        }
    }
}

/// Two leaves of one mesh hide each other the same whichever of them the mesh lists first: a pixel
/// the edge of the near one covers in part shows the far one through it. A painted surface shows
/// what was drawn before it.
///
/// Red-check: the light drawn over the near leaf
/// ```diff
/// src/replay/scene3d/cutouts.rs
/// -                    depth_compare: Some(wgpu::CompareFunction::Equal),
/// +                    depth_compare: Some(wgpu::CompareFunction::Always),
/// ```
#[test]
fn the_leaves_of_a_mesh_hide_each_other_in_any_order() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    // A round leaf: red on the left half of the image, green on the right.
    let leaf = |x: u32, y: u32| {
        let [across, down] = [f64::from(x % 32) - 15.5, f64::from(y) - 15.5];
        let alpha = if across.hypot(down) < 12.0 { 255 } else { 0 };
        if x < 32 {
            [255, 0, 0, alpha]
        } else {
            [0, 255, 0, alpha]
        }
    };
    let texels = (0..32).flat_map(|y| (0..64).map(move |x| (x, y)));
    let texels = texels.flat_map(|(x, y)| leaf(x, y)).collect();
    let image = Image::from_rgba8(64, 32, texels);
    // The near leaf lies half over the far one.
    let quad = |[left, z]: [f32; 2], u: f32| {
        [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]].map(|[x, y]| {
            Vertex3d::new(
                [left + 1.6 * x, 0.8 - 1.6 * y, z],
                [0.0, 0.0, 1.0],
                [1.0, 0.0, 0.0, 1.0],
                [u + 0.5 * x, y],
            )
        })
    };
    let draw = |near_first: bool, mode: AlphaMode| {
        let vertices = [quad([-1.0, 0.0], 0.0), quad([-0.4, 0.5], 0.5)].concat();
        let faces = |first: u32| [0, 2, 1, 0, 3, 2].map(|corner| first + corner);
        let indices = if near_first {
            [faces(4), faces(0)]
        } else {
            [faces(0), faces(4)]
        };
        let mesh = Mesh3d::try_new(vertices, indices.concat()).expect("two quads");
        let material = PbrMaterial::from_color(Color::WHITE, 1.0)
            .base_color_image(image.clone())
            .alpha_mode(mode);
        let sky = EnvironmentLight3d::new([0.6; 3], [0.6; 3], 1.0);
        let scene = unlit(front_orthographic())
            .with_environment(sky)
            .with_msaa_samples(4)
            .with_instance(MeshInstance3d::new(mesh, material, Matrix4::IDENTITY));
        render_160x100(&renderer, scene)
    };
    let mode = AlphaMode::Cutout { cutoff: 0.5 };
    let shown = draw(true, mode);
    assert!(shown == draw(false, mode), "the order does not show");
    let of_both = (0..100).flat_map(|y| (0..160).map(move |x| (x, y)));
    let of_both = of_both.filter(|&(x, y)| {
        let [red, green, ..] = pixel_at(&shown, 160, x, y);
        red > 20 && green > 20
    });
    assert!(of_both.count() > 20, "the near edge shows the far leaf");
    assert!(
        draw(true, AlphaMode::Painted) != draw(false, AlphaMode::Painted),
        "the order of what is painted shows"
    );
}

/// What lies at the very depth of a cut-out is seen through its holes.
///
/// Red-check: the light drawn wherever the depth is the same
/// ```diff
/// src/shaders/scene3d/pbr.wgsl
/// -    let shaded = shadePremultiplied(in, is_front);
/// -    if (coverage <= 0.0) {
/// +    let shaded = shadePremultiplied(in, is_front);
/// +    if (coverage < 0.0) {
/// ```
#[test]
fn a_hole_shows_a_surface_at_the_same_depth() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let mesh = Mesh3d::quad(3.2, 2.0);
    let blue = PbrMaterial::from_color(Color::BLACK, 1.0).emissive([0.0, 0.0, GLOW]);
    let image = alphas(|x, _| if x < 80 { 255 } else { 0 });
    for samples in [4, 1] {
        let scene = [blue.clone(), cutout(image.clone(), 0.5, [GLOW, 0.0, 0.0])]
            .into_iter()
            .map(|material| MeshInstance3d::new(mesh.clone(), material, Matrix4::IDENTITY))
            .fold(
                unlit(front_orthographic()).with_msaa_samples(samples),
                Scene3d::with_instance,
            );
        let pixels = render_160x100(&renderer, scene);
        let [covered, hole] = [40, 120].map(|x| pixel_at(&pixels, 160, x, 50));
        assert!(
            covered[0] > 100 && covered[2] == 0,
            "{samples}: {covered:?}"
        );
        assert!(hole[0] == 0 && hole[2] > 100, "{samples}: {hole:?}");
    }
}

/// A cut-out casts the shape it has: light falls through its holes, and through the gaps of one too
/// fine for the texels of the atlas falls the share of it that they are.
///
/// Red-check: the whole quad casts
/// ```diff
/// src/shaders/scene3d/shadow_cutout.wgsl
/// -    if (alpha < in.alpha.y) {
/// +    if (alpha < 0.0) {
/// ```
///
/// Red-check: the level read is that of the atlas, where bars and gaps are one grey
/// ```diff
/// src/shaders/scene3d/shadow_cutout.wgsl
/// -    let alpha = textureSampleLevel(base_color_tex, mat_sampler, in.uv, 0.0).a * in.alpha.x;
/// +    let alpha = textureSample(base_color_tex, mat_sampler, in.uv).a * in.alpha.x;
/// ```
#[test]
fn a_cut_out_casts_its_shape() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let lit = |blocker: Option<Image>| {
        let sun = DirectionalLight3d::new([-1.0, 0.0, -1.0], [1.0; 3], 2.0).shadows(true);
        let ground = PbrMaterial::from_color(Color::WHITE, 1.0);
        let scene = unlit(front_orthographic())
            .with_lights(vec![sun])
            .with_instance(wall(ground));
        let hung = Matrix4::translation(0.5, 0.0, 1.0);
        let scene = blocker.into_iter().fold(scene, |scene, image| {
            let material = cutout(image, 0.5, [0.0; 3]);
            scene.with_instance(MeshInstance3d::new(Mesh3d::quad(0.6, 0.6), material, hung))
        });
        let pixels = render_160x100(&renderer, scene);
        move |[from, to]: [u32; 2]| {
            let shown = (from..to).map(|x| f32::from(pixel_at(&pixels, 160, x, 50)[0]));
            shown.sum::<f32>() / f32::from(u16::try_from(to - from).expect("a few pixels"))
        }
    };
    let strip = |width: u32, is_there: fn(u32) -> bool| {
        let texels = (0..width).flat_map(|x| [0, 0, 0, if is_there(x) { 255 } else { 0 }]);
        Some(Image::from_rgba8(width, 1, texels.collect()))
    };
    // The shadow of the quad lies a unit to the left of it, from column 40 to column 70.
    let [left, right] = [[43, 52], [58, 67]];
    let bare = lit(None)([43, 67]);
    let halved = lit(strip(4, |x| x < 2));
    assert!(
        halved(left) < 1.0,
        "the half that is there: {}",
        halved(left)
    );
    assert!(
        (halved(right) - bare).abs() < 1.0,
        "the hole: {} against {bare}",
        halved(right)
    );
    let fine = lit(strip(1024, |x| x % 4 == 0))([43, 67]) / bare;
    assert!((0.5..0.95).contains(&fine), "bars of a quarter: {fine}");
}

/// A material that ignores its alpha is drawn as if there were none: what a transparent texel hides
/// shows, and a base colour that is not opaque is not translucent.
///
/// Red-check: the colours multiplied by their alpha as they are uploaded
/// ```diff
/// src/replay/scene3d/materials.rs
/// -        AlphaMode::Opaque => false,
/// +        AlphaMode::Opaque => true,
/// ```
///
/// Red-check: the alpha read
/// ```diff
/// src/shaders/scene3d/pbr.wgsl
/// -    let raw_base = vec4<f32>(base_sample.rgb, select(base_sample.a, 1.0, in.factors.y > 1.5));
/// +    let raw_base = base_sample;
/// ```
#[test]
fn an_opaque_material_ignores_its_alpha() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let draw = |alphas: [u8; 4], base_alpha: f32| {
        let texels = alphas.map(|alpha| [200, 120, 40, alpha]);
        let mut material = PbrMaterial::from_color(Color::WHITE, 1.0)
            .base_color_image(Image::from_rgba8(4, 1, texels.concat()))
            .alpha_mode(AlphaMode::Opaque);
        material.base_color[3] = base_alpha;
        let sky = EnvironmentLight3d::new([0.6; 3], [0.6; 3], 1.0);
        let scene = unlit(front_orthographic()).with_environment(sky);
        render_160x100(&renderer, scene.with_instance(wall(material)))
    };
    let whole = draw([255; 4], 1.0);
    assert!(pixel_at(&whole, 160, 80, 50)[0] > 100);
    assert!(draw([0, 0, 128, 255], 1.0) == whole, "the texels' alpha");
    assert!(draw([255; 4], 0.3) == whole, "the base colour's alpha");
}

/// At a cutoff of nothing every texel is there, and one of no alpha shows the colour it stores.
///
/// Red-check: the colours multiplied by their alpha whatever the cutoff
/// ```diff
/// src/replay/scene3d/materials.rs
/// -        AlphaMode::Cutout { cutoff } => cutoff > 0.0,
/// +        AlphaMode::Cutout { .. } => true,
/// ```
#[test]
fn a_cutoff_of_nothing_shows_what_a_transparent_texel_stores() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let draw = |alpha: u8| {
        let texel = [200, 120, 40, alpha];
        let material = PbrMaterial::from_color(Color::WHITE, 1.0)
            .base_color_image(Image::from_rgba8(1, 1, texel.to_vec()))
            .alpha_mode(AlphaMode::Cutout { cutoff: 0.0 });
        let sky = EnvironmentLight3d::new([0.6; 3], [0.6; 3], 1.0);
        let scene = unlit(front_orthographic()).with_environment(sky);
        render_160x100(&renderer, scene.with_instance(wall(material)))
    };
    let whole = draw(255);
    assert!(pixel_at(&whole, 160, 80, 50)[0] > 100);
    assert!(draw(0) == whole, "a texel of no alpha");
}
