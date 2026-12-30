//! GPU readbacks of the colours of the vertices of a mesh, against materials of those colours (ADR-0607).

use flui_foundation::geometry::Matrix4;
use flui_painting::{
    paint::Image,
    scene3d::{
        AlphaMode, Camera3d, DirectionalLight3d, EnvironmentLight3d, Mesh3d, MeshInstance3d,
        PbrMaterial, Scene3d, SkinPose3d, VertexColor3d, VertexJoints,
    },
    styling::Color,
};

use super::scene3d_readback::{front_orthographic, pixel_at, render_160x100, unlit};

/// A quad over the whole of the view with the colours of its left and its right side.
fn wall([left, right]: [VertexColor3d; 2]) -> Mesh3d {
    let mesh = Mesh3d::quad(3.2, 2.0).with_colors(vec![left, right, right, left]);
    mesh.expect("a colour for each corner")
}

/// The frame of `mesh` in `material` under an even light, moved `right`.
fn shown_at(
    right: f64,
    renderer: &crate::headless::HeadlessRenderer,
    mesh: Mesh3d,
    material: PbrMaterial,
) -> Vec<u8> {
    let light = EnvironmentLight3d::new([0.6; 3], [0.6; 3], 1.0);
    let scene = unlit(front_orthographic()).with_environment(light);
    let instance = MeshInstance3d::new(mesh, material, Matrix4::translation(right, 0.0, 0.0));
    render_160x100(renderer, scene.with_instance(instance))
}

/// The frame of `mesh` in `material` under an even light.
fn shown(
    renderer: &crate::headless::HeadlessRenderer,
    mesh: Mesh3d,
    material: PbrMaterial,
) -> Vec<u8> {
    shown_at(0.0, renderer, mesh, material)
}

fn assert_alike(one: [u8; 4], other: [u8; 4], what: &str) {
    let apart = one.iter().zip(other).map(|(a, b)| a.abs_diff(b)).max();
    assert!(apart <= Some(1), "{what}: {one:?} against {other:?}");
}

/// A white surface whose vertices have a colour is one of that colour, opaque or blended, and between two
/// vertices it shows the light between theirs.
///
/// Red-check: a colour does not reach the surface
/// ```diff
/// src/shaders/scene3d/pbr.wgsl
/// -    let base_linear = srgbToLinear(in.base_color.rgb) * vertex_color * tex_linear;
/// +    let base_linear = srgbToLinear(in.base_color.rgb) * tex_linear;
/// ```
///
/// Red-check: the vertices let all of the alpha through
/// ```diff
/// src/shaders/scene3d/pbr.wgsl
/// -    let alpha = select(clamp(in.base_color.a * in.color.a * raw_tex.a, 0.0, 1.0), 1.0, in.factors.y > 0.5);
/// +    let alpha = select(clamp(in.base_color.a * raw_tex.a, 0.0, 1.0), 1.0, in.factors.y > 0.5);
/// ```
#[test]
fn a_colour_of_vertices_is_that_of_their_surface() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    for (mode, alpha) in [(AlphaMode::Opaque, 255), (AlphaMode::Blend, 128)] {
        let of = |color| PbrMaterial::from_color(color, 0.8).alpha_mode(mode);
        let color = Color::rgba(220, 90, 30, alpha);
        let mesh = wall([VertexColor3d::from(color); 2]);
        let is = shown(&renderer, mesh, of(Color::WHITE));
        let expected = shown(&renderer, Mesh3d::quad(3.2, 2.0), of(color));
        assert_alike(
            pixel_at(&is, 160, 80, 50),
            pixel_at(&expected, 160, 80, 50),
            "a colour",
        );
    }

    let rough = || PbrMaterial::from_color(Color::WHITE, 0.8);
    let share = |share: f32| VertexColor3d::linear([share, share, share, 1.0]);
    let is = shown(&renderer, wall([share(0.0), share(1.0)]), rough());
    for (x, there) in [(16, 0.103_125), (80, 0.503_125), (120, 0.753_125)] {
        let expected = shown(&renderer, wall([share(there); 2]), rough());
        let expected = pixel_at(&expected, 160, x, 50);
        assert_alike(pixel_at(&is, 160, x, 50), expected, "between two vertices");
    }
}

/// A bent mesh keeps the colours of its vertices, each where it goes.
///
/// Red-check: every bent vertex has the colour of the first
/// ```diff
/// src/replay/scene3d/uniforms.rs
/// -                colors.map_or(VertexColor3d::WHITE, |colors| colors[at]),
/// +                colors.map_or(VertexColor3d::WHITE, |colors| colors[at * 0]),
/// ```
#[test]
fn a_bent_mesh_keeps_its_colours() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let ends = [Color::rgb(255, 0, 0), Color::rgb(0, 0, 255)].map(VertexColor3d::from);
    // The quad, turned over by its joint: what was at the left is at the right.
    let over = SkinPose3d::new([Matrix4::rotation_z(std::f64::consts::PI)]);
    let mesh = wall(ends).with_joints(std::iter::repeat_n(VertexJoints::whole(0), 4).collect());
    let material = PbrMaterial::from_color(Color::WHITE, 0.8);
    let light = EnvironmentLight3d::new([0.6; 3], [0.6; 3], 1.0);
    let scene = unlit(front_orthographic()).with_environment(light);
    let mesh = mesh.expect("a joint for each corner");
    let bent = MeshInstance3d::new(mesh, material.clone(), Matrix4::IDENTITY).posed(over);
    let bent = render_160x100(&renderer, scene.with_instance(bent));
    let made = shown(&renderer, wall([ends[1], ends[0]]), material);
    for x in [10, 60, 150] {
        assert_alike(
            pixel_at(&bent, 160, x, 50),
            pixel_at(&made, 160, x, 50),
            "a bent wall",
        );
    }
    let [blue, red] = [10, 150].map(|x| pixel_at(&bent, 160, x, 50));
    assert!(
        blue[2] > 2 * blue[0] && red[0] > 2 * red[2],
        "{blue:?} and {red:?}"
    );
}

/// A cut-out ends where its vertices let through less than its cutoff, and so does its shadow: it is drawn as a
/// mesh that ends there, at four samples and at one.
///
/// Red-check: the shadow knows nothing of the vertices
/// ```diff
/// src/shaders/scene3d/shadow_cutout.wgsl
/// -    let alpha = textureSampleLevel(base_color_tex, mat_sampler, in.uv, 0.0).a * in.alpha.x * in.vertex_alpha;
/// +    let alpha = textureSampleLevel(base_color_tex, mat_sampler, in.uv, 0.0).a * in.alpha.x;
/// ```
///
/// Red-check: a surface is there to its last vertex
/// ```diff
/// src/shaders/scene3d/pbr.wgsl
/// -    let whole = in.base_color.a * in.color.a;
/// +    let whole = in.base_color.a;
/// ```
#[test]
fn a_cut_out_ends_where_its_vertices_say() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let camera = Camera3d::orthographic([0.0, 0.0, 3.0], [0.0; 3], 1.0).with_clip_planes(0.1, 10.0);
    let sun = DirectionalLight3d::new([-0.5, -0.6, -1.0], [1.0; 3], 2.0).shadows(true);
    let material = |color| PbrMaterial::from_color(color, 1.0);
    let behind = Matrix4::translation(0.0, 0.0, -0.5);
    let behind = MeshInstance3d::new(Mesh3d::quad(3.4, 2.2), material(Color::WHITE), behind);
    let scene = unlit(camera).with_lights(vec![sun]).with_instance(behind);
    let red = material(Color::rgb(220, 40, 40));
    // 0.4 to the right of its middle the vertices let through 0.7.
    let alpha = |alpha| VertexColor3d::linear([1.0, 1.0, 1.0, alpha]);
    let colors = vec![alpha(0.0), alpha(1.0), alpha(1.0), alpha(0.0)];
    let mesh = Mesh3d::quad(2.0, 1.0).with_colors(colors);
    let mesh = mesh.expect("a colour for each corner");
    let cutout = red.clone().alpha_mode(AlphaMode::Cutout { cutoff: 0.7 });
    let is = MeshInstance3d::new(mesh, cutout, Matrix4::IDENTITY);
    let ends = Matrix4::translation(0.7, 0.0, 0.0);
    let expected = MeshInstance3d::new(Mesh3d::quad(0.6, 1.0), red, ends);
    for samples in [4, 1] {
        let frame = |instance: &MeshInstance3d| {
            let scene: Scene3d = scene.clone().with_msaa_samples(samples);
            render_160x100(&renderer, scene.with_instance(instance.clone()))
        };
        let (is, expected) = (frame(&is), frame(&expected));
        let bytes = is.iter().zip(&expected);
        let apart = bytes.filter(|(a, b)| a.abs_diff(**b) > 2).count();
        assert!(apart <= 40, "{apart} bytes at {samples} samples");
    }
}

/// The edge the vertices of a cut-out make is as smooth as that of a texture: at four samples the pixels it
/// crosses are covered in part.
///
/// Red-check: the ramp is as wide as the texture alone allows
/// ```diff
/// src/shaders/scene3d/pbr.wgsl
/// -    let narrow = 2.0 * min(cutoff, max(whole - cutoff, 0.0)) + vertex_change;
/// +    let narrow = 2.0 * min(cutoff, max(whole - cutoff, 0.0));
/// ```
#[test]
fn the_edge_vertices_make_is_smooth() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    // The edge goes from the upper left to the lower right.
    let colors = [0.0, 0.9, 1.0, 0.1].map(|alpha| VertexColor3d::linear([1.0, 1.0, 1.0, alpha]));
    let mesh = Mesh3d::quad(3.2, 2.0).with_colors(colors.to_vec());
    let material = PbrMaterial::from_color(Color::WHITE, 0.8);
    let cutout = material.alpha_mode(AlphaMode::Cutout { cutoff: 0.5 });
    let frame = shown(&renderer, mesh.expect("four of them"), cutout);
    let [none, all] = [2, 157].map(|x| pixel_at(&frame, 160, x, 50));
    let partly = (0..100).flat_map(|y| (0..160).map(move |x| (x, y)));
    let partly = partly.map(|(x, y)| pixel_at(&frame, 160, x, y));
    let partly = partly
        .filter(|pixel| *pixel != none && *pixel != all)
        .count();
    assert!((50..200).contains(&partly), "{partly} pixels in part");
}

/// A plant of a texture seen from far away, where its levels hold how much of it is there, is not there where its
/// vertices let through less than the cutoff.
///
/// Red-check: the levels of the texture alone say what is there
/// ```diff
/// src/shaders/scene3d/pbr.wgsl
/// -    let shown = select(share * mix(1.0, let_through, texel.past), 1.0, in.factors.z <= 0.0);
/// +    let shown = select(share, 1.0, in.factors.z <= 0.0);
/// ```
#[test]
fn the_vertices_of_a_far_cut_out_count() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    // Four texels a pixel, all of them there.
    let image = flui_painting::paint::Image::from_rgba8(640, 400, [255; 4].repeat(640 * 400));
    let alpha = |alpha| VertexColor3d::linear([1.0, 1.0, 1.0, alpha]);
    let material = PbrMaterial::from_color(Color::WHITE, 0.8).base_color_image(image);
    let cutout = material.alpha_mode(AlphaMode::Cutout { cutoff: 0.5 });
    let frame = shown(&renderer, wall([alpha(0.3), alpha(0.7)]), cutout);
    let empty = pixel_at(&frame, 160, 2, 50);
    for x in [2, 40, 77] {
        assert_eq!(pixel_at(&frame, 160, x, 50), empty, "{x}");
    }
    for x in [83, 120, 157] {
        assert_ne!(pixel_at(&frame, 160, x, 50), empty, "{x}");
    }
}

/// A painted surface whose vertices are not opaque shows what is behind it, whichever of the two is named first.
///
/// Red-check: the texture alone says what is painted
/// ```diff
/// src/replay/scene3d/instances.rs
/// -            let is_painted = material.may_be_translucent() || inst.mesh.has_translucent_colors();
/// +            let is_painted = material.may_be_translucent();
/// ```
#[test]
fn what_is_behind_translucent_vertices_shows() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let light = EnvironmentLight3d::new([0.6; 3], [0.6; 3], 1.0);
    let glass = wall([VertexColor3d::linear([1.0, 1.0, 1.0, 0.5]); 2]);
    let white = || PbrMaterial::from_color(Color::WHITE, 0.8);
    let glass = MeshInstance3d::new(glass, white(), Matrix4::IDENTITY);
    let behind = |color| {
        let back = Matrix4::translation(0.0, 0.0, -0.5);
        let material = PbrMaterial::from_color(color, 0.8);
        MeshInstance3d::new(Mesh3d::quad(3.2, 2.0), material, back)
    };
    for glass_first in [true, false] {
        let [red, blue] = [Color::rgb(220, 0, 0), Color::rgb(0, 0, 220)].map(|color| {
            let mut both = [glass.clone(), behind(color)];
            if !glass_first {
                both.reverse();
            }
            let scene = unlit(front_orthographic()).with_environment(light.clone());
            let scene = both.into_iter().fold(scene, Scene3d::with_instance);
            pixel_at(&render_160x100(&renderer, scene), 160, 80, 50)
        });
        let shows = red[0] > red[2] + 20 && blue[2] > blue[0] + 20;
        assert!(
            shows,
            "{red:?} and {blue:?}, the glass first: {glass_first}"
        );
    }
}

/// A triangle that covers a pixel beside its middle has there no more and no less than its vertices give: at four
/// samples a line thinner than a pixel is not brighter than white, nor darker than black.
///
/// Red-check: the colours go on past the vertices
/// ```diff
/// src/shaders/scene3d/pbr.wgsl
/// -    let vertex_color = clamp(in.color.rgb, vec3<f32>(0.0), vec3<f32>(1.0));
/// +    let vertex_color = in.color.rgb;
/// ```
#[test]
fn a_colour_ends_at_its_vertices() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    // From 81.0 to 81.4, so that the middle of the pixel is past its right side.
    let line = |colors: [VertexColor3d; 2]| {
        let [left, right] = colors;
        let mesh = Mesh3d::quad(0.008, 2.0).with_colors(vec![left, right, right, left]);
        let place = Matrix4::translation(0.024, 0.0, 0.0);
        let material = PbrMaterial::from_color(Color::WHITE, 0.8);
        let instance = MeshInstance3d::new(mesh.expect("four of them"), material, place);
        let light = EnvironmentLight3d::new([0.3; 3], [0.3; 3], 1.0);
        let scene = unlit(front_orthographic()).with_environment(light);
        pixel_at(
            &render_160x100(&renderer, scene.with_instance(instance)),
            160,
            81,
            50,
        )
    };
    let [black, white] = [0.0, 1.0].map(|share| VertexColor3d::linear([share, share, share, 1.0]));
    assert_ne!(line([white; 2]), line([black; 2]), "the line is seen");
    assert_alike(line([black, white]), line([white; 2]), "past white");
    assert_alike(line([white, black]), line([black; 2]), "past black");
}

/// A cut-out whose cutoff is nothing is there everywhere, also where its vertices let nothing through.
///
/// Red-check: the ramp of an edge reaches a surface that has none
/// ```diff
/// src/shaders/scene3d/pbr.wgsl
/// -    let shown = select(share * mix(1.0, let_through, texel.past), 1.0, in.factors.z <= 0.0);
/// +    let shown = share * mix(1.0, let_through, texel.past);
/// ```
#[test]
fn a_cutoff_of_nothing_leaves_nothing_out() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let alpha = |alpha| VertexColor3d::linear([1.0, 1.0, 1.0, alpha]);
    let white = PbrMaterial::from_color(Color::WHITE, 0.8);
    // Pixel 80 reads nothing of the texels that are there and 81 some, which are of one square of four.
    let texels = (0..16_000).flat_map(|at| [255, 255, 255, if at % 160 < 71 { 0 } else { 255 }]);
    let cutout = (white.clone())
        .base_color_image(Image::from_rgba8(160, 100, texels.collect()))
        .alpha_mode(AlphaMode::Cutout { cutoff: 0.0 });
    // Its left side is at 10.4, near before the middle of a pixel.
    let is = shown_at(0.208, &renderer, wall([alpha(0.0), alpha(1.0)]), cutout);
    let whole = shown_at(0.208, &renderer, Mesh3d::quad(3.2, 2.0), white);
    for x in [10, 11, 80, 159] {
        assert_alike(
            pixel_at(&is, 160, x, 50),
            pixel_at(&whole, 160, x, 50),
            "whole",
        );
    }
}
