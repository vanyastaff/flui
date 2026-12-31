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
use super::support::half_float_image;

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
/// -    let share = select(there, clamp((alpha - cutoff) / ramp + 0.5, 0.0, 1.0), ramp > 1e-4 * whole);
/// +    let share = select(there, clamp((alpha - cutoff) / ramp, 0.0, 1.0), ramp > 1e-4 * whole);
/// ```
///
/// Red-check: a sample is covered only well inside
/// ```diff
/// src/shaders/scene3d/pbr.wgsl
/// -    let edge = vec4<f32>(0.5) - along;
/// +    let edge = vec4<f32>(0.75) - along;
/// ```
///
/// Red-check: a pixel an edge crosses has its depth at every sample
/// ```diff
/// src/shaders/scene3d/pbr.wgsl
/// -    return u32(dot(samples, vec4<f32>(1.0, 2.0, 4.0, 8.0)));
/// +    return 0xfu;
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
            let mut short = 0.0;
            for y in 10..90 {
                let shares = shares(&pixels, y);
                parts += shares
                    .iter()
                    .filter(|share| (0.1..0.9).contains(*share))
                    .count();
                let covered: f32 = shares.iter().sum();
                // The alpha of the texel at `x` is that of the middle of its pixel.
                let edge = f64::from(level + 479 - 2 * y) / 8.0 + 0.5;
                let off = f64::from(FRAME.0) - edge - f64::from(covered);
                short += off / 80.0;
                let most = if samples == 4 { 0.3 } else { 0.55 };
                assert!(
                    off.abs() <= most,
                    "row {y} at cutoff {level} and {samples} samples: {covered} pixels, edge {edge}"
                );
            }
            assert_eq!(parts > 30, samples == 4, "{parts} pixels covered in part");
            // A whole pixel reads as 0.999 of one, and a hundred of them are in a row.
            assert!(
                short < 0.15,
                "{samples} samples: {short} of a pixel is lost"
            );
        }
    }
}

/// An image of `texels` texels a pixel whose alpha grows by `slope` a pixel across and down, and is half
/// way where `slope[0] * x + slope[1] * y` is 727.5 from the middle of the first pixel.
fn leaning(slope: [f64; 2], texels: u32, is_other: bool) -> Image {
    let [width, height] = <[u32; 2]>::from(FRAME).map(|side| side * texels);
    let middle = |at: u32| (f64::from(at) + 0.5) / f64::from(texels) - 0.5;
    let rows = (0..height).flat_map(|y| (0..width).map(move |x| [x, y]));
    let texels = rows.flat_map(|[x, y]| {
        let level = slope[0] * middle(x) + slope[1] * middle(y) - 600.0;
        let level = if is_other { 255.0 - level } else { level };
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a level, clamped"
        )]
        [0, 0, 0, level.round().clamp(0.0, 255.0) as u8]
    });
    Image::from_rgba8(width, height, texels.collect())
}

/// The lines two surfaces part a wall along, by how much an alpha grows across and down.
const LEANS: [[f64; 2]; 4] = [[8.0, 3.0], [5.0, 7.0], [2.0, 9.0], [8.0, -3.0]];

/// Two cut-outs that part a wall along a slanted edge leave nothing of what is behind it in between, near
/// and far: each covers the samples on its side.
///
/// Red-check: both sides of an edge take the same samples first
/// ```diff
/// src/shaders/scene3d/pbr.wgsl
/// -    let reached = vec4<f32>(share) >= select(threshold, 1.0 - threshold, is_other);
/// +    let reached = vec4<f32>(share) >= threshold;
/// ```
///
/// Red-check: one row and one column answer for four pixels, as the plain derivatives of an Adreno do
/// (Mesa's software device answers `dpdxCoarse` for each pixel)
/// ```diff
/// src/shaders/scene3d/pbr.wgsl
/// -    let toward = vec2<f32>(dpdxFine(alpha), dpdyFine(alpha));
/// +    let is_second = fract(floor(in.clip_pos.xy) * 0.5) > vec2<f32>(0.25);
/// +    let of_row = select(alpha, alpha - dpdyFine(alpha), is_second.y);
/// +    let of_column = select(alpha, alpha - dpdxFine(alpha), is_second.x);
/// +    let toward = vec2<f32>(dpdxFine(of_row), dpdyFine(of_column));
/// ```
///
/// Red-check: a share read far away is rounded down, as a GeForce does to some, and nothing makes up for it
/// ```diff
/// src/shaders/scene3d/pbr.wgsl
/// -    let share = there.share + max(CUTOUT_REACH * (1.0 - texel.past), CUTOUT_FAR_REACH);
/// +    let share = there.share + CUTOUT_REACH * (1.0 - texel.past) - 0.001 * texel.past;
/// ```
#[test]
fn cut_outs_that_meet_at_an_edge_leave_no_gap() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    if !crate::replay::scene3d::cutouts::names_samples(renderer.adapter_info()) {
        // Its device picks the samples.
        return;
    }
    for slope in LEANS {
        for texels in [1, 2, 3, 4] {
            let [near, far] = [true, false]
                .map(|is_other| cutout(leaning(slope, texels, is_other), 0.5, [GLOW; 3]));
            let mut near = wall(near);
            near.transform = Matrix4::translation(0.0, 0.0, 0.1);
            let scene = unlit(front_orthographic())
                .with_msaa_samples(4)
                .with_instance(wall(far))
                .with_instance(near);
            assert_no_gap(
                &renderer,
                scene,
                &format!("{slope:?}, {texels} texels a pixel"),
            );
        }
    }
}

/// A cut-out whose alpha and cutoff are both 2^17 times lower covers the same samples. A power of two rounds
/// nothing away.
///
/// Red-check: the way of a low alpha is shorter than one
/// ```diff
/// src/shaders/scene3d/pbr.wgsl
/// -    return CutoutShare(shown, select(vec2<f32>(0.0), toward / change, change > 1e-6 * whole));
/// +    return CutoutShare(shown, toward / max(change, 1e-6));
/// ```
#[test]
fn an_edge_of_a_low_alpha_lies_where_that_of_a_whole_one_does() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    for slope in LEANS {
        let [whole, low] = [1.0_f32, 0.5_f32.powi(17)].map(|scale| {
            let mut material = cutout(leaning(slope, 1, false), 0.4 * scale, [GLOW; 3]);
            material.base_color[3] = scale;
            let scene = unlit(front_orthographic())
                .with_msaa_samples(4)
                .with_instance(wall(material));
            render_160x100(&renderer, scene)
        });
        let shown: Vec<f32> = (5..95).flat_map(|y| shares(&whole, y)).collect();
        assert!(
            shown.iter().any(|share| (0.1..0.9).contains(share)),
            "no pixel is parted"
        );
        let apart = whole.iter().zip(&low).filter(|(whole, low)| whole != low);
        assert_eq!(apart.count(), 0, "channels apart, {slope:?}");
    }
}

/// The edge of a cut-out and that of a solid mesh along the same line part the samples as two meshes do:
/// each sample is asked for where the device has it. So they do where the two lie 1/64 of a pixel apart,
/// about as far as a device may round one line two ways.
///
/// Red-check: a cut-out ends right at its edge
/// ```diff
/// src/shaders/scene3d/pbr.wgsl
/// -    let share = there.share + max(CUTOUT_REACH * (1.0 - texel.past), CUTOUT_FAR_REACH);
/// +    let share = there.share;
/// ```
///
/// Red-check: the samples are the other way up
/// ```diff
/// src/shaders/scene3d/pbr.wgsl
/// -    let way = select(there.inward, -there.inward, is_other);
/// +    let way = select(there.inward, -there.inward, is_other) * vec2<f32>(1.0, -1.0);
/// ```
///
/// Red-check: the bits of the mask are in another order
/// ```diff
/// src/shaders/scene3d/pbr.wgsl
/// -    return u32(dot(samples, vec4<f32>(1.0, 2.0, 4.0, 8.0)));
/// +    return u32(dot(samples, vec4<f32>(2.0, 1.0, 4.0, 8.0)));
/// ```
#[test]
fn a_cut_out_and_a_solid_edge_leave_no_gap() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    if !crate::replay::scene3d::cutouts::names_samples(renderer.adapter_info()) {
        return;
    }
    for slope in LEANS {
        let [across, down] = slope;
        // Where the alpha is half way in the middle row, in pixels from the left.
        let start = (727.5 + f64::midpoint(across, down) - 50.0 * down) / across;
        let [right, up] = [across, -down].map(|part| part / across.hypot(down));
        for apart in [0.0, 1.0 / 64.0] {
            // Four units wide, its right side on the line.
            let mut solid = MeshInstance3d::new(
                Mesh3d::quad(4.0, 8.0),
                PbrMaterial::from_color(Color::BLACK, 1.0).emissive([GLOW; 3]),
                Matrix4::IDENTITY,
            );
            let back = 2.0 + apart / 50.0;
            solid.transform =
                Matrix4::translation(start / 50.0 - 1.6 - back * right, -back * up, 0.0)
                    * Matrix4::rotation_z(up.atan2(right));
            let cut = cutout(leaning(slope, 1, false), 0.5, [GLOW; 3]);
            let scene = unlit(front_orthographic())
                .with_msaa_samples(4)
                .with_instance(solid)
                .with_instance(wall(cut));
            assert_no_gap(
                &renderer,
                scene,
                &format!("{slope:?}, {apart} of a pixel apart"),
            );
        }
    }
}

/// Every pixel of `scene` but those by the sides of the view is covered whole by what gives off [`GLOW`].
fn assert_no_gap(renderer: &crate::headless::HeadlessRenderer, scene: Scene3d, what: &str) {
    let pixels = render_160x100(renderer, scene);
    for y in 5..95 {
        let shares = &shares(&pixels, y)[5..155];
        let least = shares.iter().copied().fold(1.0, f32::min);
        assert!(least > 0.98, "{what}, row {y}: {least} of a pixel");
    }
}

/// An alpha that is the cutoff everywhere is there, one level less is not, and squares a pixel wide
/// are drawn whole with nothing between them, at either sample count.
///
/// Red-check: a flat alpha takes the middle of the ramp
/// ```diff
/// src/shaders/scene3d/pbr.wgsl
/// -    let share = select(there, clamp((alpha - cutoff) / ramp + 0.5, 0.0, 1.0), ramp > 1e-4 * whole);
/// +    let share = clamp((alpha - cutoff) / max(ramp, 1e-4) + 0.5, 0.0, 1.0);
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
/// -    let ramp = mix(min(change, narrow), whole, texel.past);
/// +    let ramp = mix(change, whole, texel.past);
/// ```
///
/// Red-check: a full texel taken for one whatever the base colour
/// ```diff
/// src/shaders/scene3d/pbr.wgsl
/// -    let narrow = 2.0 * min(cutoff, max(whole - cutoff, 0.0)) + vertex_change;
/// +    let narrow = 2.0 * min(cutoff, max(1.0 - cutoff, 0.0)) + vertex_change;
/// ```
#[test]
fn the_ramp_of_an_edge_ends_at_an_empty_texel_and_a_full_one() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    // The jump lies between two pixels that take their derivative together.
    // An anisotropic sampler takes some of the neighbour, which is a sample of the four at most.
    let image = alphas(|x, _| if x < 81 { 0 } else { 255 });
    for (cutoff, whole) in [(0.2, 1.0), (0.8, 1.0), (0.45, 0.5)] {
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
/// -    let shaded = shadePremultiplied(in, is_front, texel.base);
/// -    if (!any(samples > vec4<f32>(0.0))) {
/// +    let shaded = shadePremultiplied(in, is_front, texel.base);
/// +    if (!any(samples >= vec4<f32>(0.0))) {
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

/// So it is from afar, where a pixel holds a whole leaf: leaves that cover a tenth leave more than
/// half of the pixels without a sample.
///
/// Red-check: the light drawn wherever a leaf has a share
/// ```diff
/// src/shaders/scene3d/pbr.wgsl
/// -    let samples = cutoutSamples(in, texel);
/// +    let samples = vec4<f32>(1.0);
/// ```
#[test]
fn a_far_cut_out_shows_a_surface_at_the_same_depth() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let blue = PbrMaterial::from_color(Color::BLACK, 1.0).emissive([0.0, 0.0, GLOW]);
    let leaves = dark_leaves(0.1, 16.0, [255, 0]);
    let scene = unlit(front_orthographic())
        .with_msaa_samples(4)
        .with_instance(wall(blue))
        .with_instance(wall(cutout(leaves, 0.5, [GLOW, 0.0, 0.0])));
    let pixels = render_160x100(&renderer, scene);
    let inside = (10..90).flat_map(|y| (10..150).map(move |x| (x, y)));
    let bare = inside.filter(|&(x, y)| {
        let [red, _, blue, _] = pixel_at(&pixels, 160, x, y);
        red == 0 && blue > 100
    });
    let bare = bare.count();
    assert!(bare > 80 * 140 / 2, "{bare} pixels show the surface");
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
/// -    let alpha = textureSampleLevel(base_color_tex, mat_sampler, in.uv, 0.0).a * in.alpha.x * in.vertex_alpha;
/// +    let alpha = textureSample(base_color_tex, mat_sampler, in.uv).a * in.alpha.x * in.vertex_alpha;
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
/// -        AlphaMode::Opaque => TextureKey::as_given(image, true),
/// +        AlphaMode::Opaque => TextureKey::standalone(image, true),
/// ```
///
/// Red-check: the alpha read
/// ```diff
/// src/shaders/scene3d/pbr.wgsl
/// -    let raw = vec4<f32>(texel.rgb, select(texel.a, 1.0, in.factors.y > 2.5));
/// +    let raw = texel;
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
/// -            None => TextureKey::as_given(image, true),
/// +            None => TextureKey::standalone(image, true),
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

/// How much of the middle of the view `material` covers, which gives off [`GLOW`].
fn area(renderer: &crate::headless::HeadlessRenderer, material: PbrMaterial, samples: u32) -> f32 {
    let scene = unlit(front_orthographic())
        .with_msaa_samples(samples)
        .with_instance(wall(material));
    let pixels = render_160x100(renderer, scene);
    let rows = (10..90).map(|y| shares(&pixels, y)[10..150].iter().sum::<f32>());
    rows.sum::<f32>() / (80.0 * 140.0)
}

/// The texels of an image `times` as many a side as the view has pixels, a round leaf in each square
/// of sixteen, whose texels are `leaf` and those between the leaves `gap`. The leaves cover `share`.
fn leaves(share: f64, times: f64, [leaf, gap]: [[u8; 4]; 2]) -> (u32, u32, Vec<u8>) {
    let radius = (share / std::f64::consts::PI).sqrt() * 16.0;
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a few thousand texels"
    )]
    let [width, height] = <[u32; 2]>::from(FRAME).map(|side| (f64::from(side) * times) as u32);
    let texels = (0..height).flat_map(|y| (0..width).map(move |x| [x, y]));
    let texels = texels.flat_map(|at| {
        let [across, down] = at.map(|at| f64::from(at % 16) - 7.5);
        if across.hypot(down) < radius {
            leaf
        } else {
            gap
        }
    });
    (width, height, texels.collect())
}

/// [`leaves`] of no colour, by the alpha of a leaf and of a gap.
fn dark_leaves(share: f64, times: f64, alphas: [u8; 2]) -> Image {
    let (width, height, texels) = leaves(share, times, alphas.map(|alpha| [0, 0, 0, alpha]));
    Image::from_rgba8(width, height, texels)
}

/// Leaves cover as much of the view from afar, where a pixel holds many of them, as from near, and
/// at every distance between, be they sparse or dense and the cutoff low or high. At one sample that
/// is the share of the pixels they cover.
///
/// Red-check: the levels hold the mean of the alpha
/// ```diff
/// src/resources/mipmap.rs
/// -            let cutoff = cutoff.filter(|_| dst_mip == 1).map_or(0, NonZeroU8::get);
/// +            let cutoff = cutoff.filter(|_| dst_mip == 0).map_or(0, NonZeroU8::get);
/// ```
///
/// Red-check: a share is compared with the cutoff until it is read alone
/// ```diff
/// src/shaders/scene3d/pbr.wgsl
/// -        return CutoutTexel(mix(near, far, past), past);
/// +        return CutoutTexel(mix(near, far, past), floor(past));
/// ```
///
/// Red-check: a pixel at one sample is covered from half of it on
/// ```diff
/// src/shaders/scene3d/pbr.wgsl
/// -    if (share < mix(0.5, orderedShare(in.clip_pos.xy), texel.past)) {
/// +    if (share < 0.5) {
/// ```
#[test]
fn a_cut_out_keeps_its_area_as_it_goes_away() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    for (cutoff, alphas) in [(0.5, [200, 100]), (0.9, [255, 200])] {
        for share in [0.1, 0.3, 0.7] {
            for times in [1.0, 1.25, 1.5, 2.0, 3.0, 6.0, 16.0] {
                let image = dark_leaves(share, times, alphas);
                for samples in [4, 1] {
                    let material = cutout(image.clone(), cutoff, [GLOW; 3]);
                    let shown = area(&renderer, material, samples);
                    assert!(
                        (f64::from(shown) - share).abs() <= 0.04,
                        "{share} by {cutoff}, {times} times the view at {samples} samples: {shown}"
                    );
                }
            }
        }
    }
}

/// A surface that turns from the camera keeps its area too: a pixel is long on its texture, and the
/// level it reads is the one its alpha is taken to be of, whatever the sampler would read.
///
/// Red-check: the level is left to the sampler
/// ```diff
/// src/shaders/scene3d/pbr.wgsl
/// -        return CutoutTexel(mix(near, far, past), past);
/// +        return CutoutTexel(sampled, past);
/// ```
#[test]
fn a_cut_out_that_turns_away_keeps_its_area() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    for (cutoff, alphas, share) in [(0.5, [200, 100]), (0.9, [255, 200])]
        .into_iter()
        .flat_map(|(cutoff, alphas)| [0.1, 0.3, 0.7].map(|share| (cutoff, alphas, share)))
    {
        let image = dark_leaves(share, 1.0, alphas);
        // It is a quarter as high as from the front.
        let mut turned = wall(cutout(image, cutoff, [GLOW; 3]));
        turned.transform = Matrix4::rotation_x(75.5_f64.to_radians());
        for samples in [4, 1] {
            let scene = unlit(front_orthographic())
                .with_msaa_samples(samples)
                .with_instance(turned.clone());
            let pixels = render_160x100(&renderer, scene);
            let rows = (42..58).map(|y| shares(&pixels, y)[8..152].iter().sum::<f32>());
            let shown = f64::from(rows.sum::<f32>()) / f64::from(16 * 144);
            assert!(
                (shown - share).abs() <= 0.06,
                "{share} by {cutoff} at {samples} samples: {shown}"
            );
        }
    }
}

/// From afar a leaf has the colour of its texels that are there, and not that of those between the
/// leaves, which no pixel shows from near: in an image of eight bits, whose texels are premultiplied,
/// and in one of half floats, whose are not.
///
/// Red-check: the colour is the mean of all the texels
/// ```diff
/// src/shaders/effects/mipmap_downsample.wgsl
/// -                } else if (read.a >= level.cutoff) {
/// +                } else if (read.a >= 0.0) {
/// ```
///
/// Red-check: the colour of half floats is divided by an alpha it was not multiplied by
/// ```diff
/// src/shaders/effects/mipmap_downsample.wgsl
/// -    return covered(level, true);
/// +    return covered(level, false);
/// ```
#[test]
fn a_far_cut_out_has_the_colour_of_what_is_there() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let sums = |image: Image| {
        let material = PbrMaterial::from_color(Color::WHITE, 1.0)
            .base_color_image(image)
            .alpha_mode(AlphaMode::Cutout { cutoff: 0.5 });
        let sky = EnvironmentLight3d::new([0.6; 3], [0.6; 3], 1.0);
        let scene = unlit(front_orthographic())
            .with_environment(sky)
            .with_msaa_samples(4)
            .with_instance(wall(material));
        let pixels = render_160x100(&renderer, scene);
        let seen = (0..100).flat_map(|y| (0..160).map(move |x| (x, y)));
        seen.fold([0.0, 0.0], |[reds, greens], (x, y)| {
            let [red, green, ..] = pixel_at(&pixels, 160, x, y);
            [reds + f64::from(red), greens + f64::from(green)]
        })
    };
    let texels = [[255, 0, 0, 200], [0, 255, 0, 100]];
    let (width, height, near) = leaves(0.5, 1.0, texels);
    let near = sums(Image::from_rgba8(width, height, near));
    let (width, height, far) = leaves(0.5, 6.0, texels);
    for image in [
        half_float_image(width, height, &far),
        Image::from_rgba8(width, height, far),
    ] {
        let pixels = image.pixels();
        let [reds, greens] = sums(image);
        // From near the sampler mixes a little of the gap into the edge of a leaf.
        assert!(
            (reds - near[0]).abs() < 0.03 * near[0] && greens <= near[1],
            "{pixels:?}: {reds} and {greens}, from near {near:?}"
        );
    }
}

/// What is there is asked of the alpha the material gives a texel, by each material for itself: the
/// same image has as many shapes as it has cutoffs, near and far, and a cutoff no texel reaches
/// leaves nothing.
///
/// Red-check: the cutoff is that of the image's own alpha
/// ```diff
/// src/replay/scene3d/materials.rs
/// -        AlphaMode::Cutout { cutoff } => match least_alpha(cutoff, material.base_color[3]) {
/// +        AlphaMode::Cutout { cutoff } => match least_alpha(cutoff, 1.0) {
/// ```
///
/// Red-check: one texture for all the cutoffs of an image
/// ```diff
/// src/resources/texture_cache.rs
/// -            && self.cutoff == other.cutoff
/// +            && true
/// @@
/// -        self.cutoff.hash(state);
/// ```
///
/// Red-check: a cutoff above every texel is taken for the highest alpha
/// ```diff
/// src/replay/scene3d/materials.rs
/// -        AlphaMode::Cutout { cutoff } if cutoff > material.base_color[3] => {
/// +        AlphaMode::Cutout { cutoff } if cutoff > 2.0 => {
/// ```
#[test]
fn each_material_cuts_an_image_by_its_own_cutoff() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    for times in [1.0, 6.0] {
        let image = dark_leaves(0.3, times, [255, 150]);
        // The gaps have an alpha of 150 / 255, near 0.6.
        for (cutoff, whole, want) in [
            (0.5, 1.0, 1.0),
            (0.7, 1.0, 0.3),
            (0.35, 0.5, 0.3),
            (0.25, 0.5, 1.0),
            (0.6, 0.5, 0.0),
        ] {
            let mut material = cutout(image.clone(), cutoff, [GLOW; 3]);
            material.base_color[3] = whole;
            let shown = area(&renderer, material, 4);
            assert!(
                (shown - want).abs() <= 0.04,
                "cutoff {cutoff} of {whole}, {times} times: {shown}, not {want}"
            );
        }
    }
}
