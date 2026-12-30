//! GPU readbacks of maps read at the second texture coordinates of a mesh (ADR-0611).

use flui_foundation::geometry::Matrix4;
use flui_painting::{
    paint::Image,
    scene3d::{
        AlphaMode, DirectionalLight3d, EnvironmentLight3d, MaterialMap, Mesh3d, MeshInstance3d,
        PbrMaterial, SecondMaps, SkinPose3d, TextureWrap, Vertex3d, VertexJoints,
    },
    styling::Color,
};

use super::scene3d_readback::{front_orthographic, pixel_at, render_160x100, unlit};

/// A wall over the whole of the view, all of which reads the left texel of an image of two at its first coordinates
/// and the place `second` along it at its second, where it has any.
fn wall(second: Option<f32>) -> Mesh3d {
    wall_from(0.25, second)
}

/// The same wall, which reads the place `first` at its first coordinates.
fn wall_from(first: f32, second: Option<f32>) -> Mesh3d {
    let quad = Mesh3d::quad(3.2, 2.0);
    let at = |x: f32| [x, 0.5];
    let moved = (quad.vertices().iter())
        .map(|vertex| Vertex3d::new(vertex.position, vertex.normal, vertex.tangent, at(first)));
    let mesh = Mesh3d::try_new(moved.collect(), quad.indices().to_vec()).expect("a quad");
    if let Some(second) = second {
        let second = mesh.with_second_uvs(vec![at(second); 4]);
        return second.expect("four pairs");
    }
    mesh
}

/// Each map is read at the coordinates the material names for it, whatever the others are read at, on a mesh at rest
/// and on one that bends, and at the first on a mesh that has no others. What it shows past its sides and from near is
/// what those of the second coordinates do, whatever the others do.
///
/// Red-check: every map is read at the first coordinates
/// ```diff
/// src/shaders/scene3d/pbr.wgsl
/// -    return select(in.uv, in.second_uv, (u32(in.emissive.w) & bit) != 0u);
/// +    return select(in.uv, in.uv, (u32(in.emissive.w) & bit) != 0u);
/// ```
///
/// Red-check: the maps take the place of one another
/// ```diff
/// src/replay/scene3d/materials.rs
/// -    let second = |(at, &map)| u8::from(material.second_maps.maps.contains(map)) << (at + 2);
/// +    let second = |(at, &map)| u8::from(material.second_maps.maps.contains(map)) << (5 - at);
/// ```
///
/// Red-check: a mesh without a second set reads the corner of its maps
/// ```diff
/// src/replay/scene3d/uniforms.rs
/// -                second.map_or(vertex.uv, |second| second[at]),
/// +                second.map_or([0.99, 0.0], |second| second[at]),
/// ```
///
/// Red-check: a map at the second coordinates is read as the others are
/// ```diff
/// src/replay/scene3d/materials.rs
/// -        Some(_) if has_second && material.second_maps.maps.contains(map) => second,
/// +        Some(_) if false => second,
/// ```
///
/// Red-check: a mesh without a second set reads its maps as one that has it
/// ```diff
/// src/replay/scene3d/materials.rs
/// -    let has_second = inst.mesh.second_uvs().is_some();
/// +    let has_second = true;
/// ```
///
/// Red-check: two maps take the way of reading of one another
/// ```diff
/// src/shaders/scene3d/pbr.wgsl
/// -    let glow_sample = textureSample(emissive_tex, emissive_sampler, uvOf(in, 16u));
/// +    let glow_sample = textureSample(emissive_tex, occlusion_sampler, uvOf(in, 16u));
/// ```
#[test]
fn a_map_is_read_at_the_coordinates_its_material_names() {
    use MaterialMap::{Emissive, MetallicRoughness, Normal, Occlusion};
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    // Of each map two halves that look apart, and an image that has the right one alone.
    let map = |map: MaterialMap| {
        let [left, right] = match map {
            MetallicRoughness => [[0, 255, 0, 255], [0, 60, 255, 255]],
            Normal => [[40, 128, 218, 255], [220, 128, 200, 255]],
            Emissive => [[0, 0, 0, 255], [0, 200, 0, 255]],
            Occlusion => [[255, 255, 255, 255], [0, 0, 0, 255]],
            _ => unreachable!("a map this test does not name"),
        };
        let both = Image::from_rgba8(2, 1, [left, right].concat());
        [both, Image::from_rgba8(1, 1, right.to_vec())]
    };
    let dressed = |material: PbrMaterial, of: MaterialMap, image: Image| match of {
        MetallicRoughness => material.metallic_roughness_map(image),
        Normal => material.normal_map(image),
        Emissive => material.emissive([1.0; 3]).emissive_map(image),
        _ => material.occlusion_map(image),
    };
    let shown = |mesh: Mesh3d, material: PbrMaterial, pose: Option<SkinPose3d>| {
        let light = EnvironmentLight3d::new([0.4; 3], [0.4; 3], 1.0);
        let sun = DirectionalLight3d::new([-0.5, -0.2, -1.0], [1.0; 3], 1.0);
        let wall = MeshInstance3d::new(mesh, material, Matrix4::IDENTITY);
        let wall = match pose {
            Some(pose) => wall.posed(pose),
            None => wall,
        };
        let scene = unlit(front_orthographic()).with_environment(light);
        let frame = render_160x100(&renderer, scene.with_lights(vec![sun]).with_instance(wall));
        pixel_at(&frame, 160, 80, 50)
    };
    let gold = || {
        PbrMaterial::from_color(Color::rgb(220, 160, 60), 0.9)
            .metallic(1.0)
            .alpha_mode(AlphaMode::Opaque)
    };
    let all = [MetallicRoughness, Normal, Emissive, Occlusion];
    for of in all {
        let [both, right] = map(of);
        let first = shown(wall(Some(0.75)), dressed(gold(), of, both.clone()), None);
        let at_right = shown(wall(Some(0.75)), dressed(gold(), of, right), None);
        let apart =
            |one: [u8; 4], other: [u8; 4]| one.iter().zip(other).map(|(a, b)| a.abs_diff(b)).max();
        assert!(
            apart(first, at_right) > Some(10),
            "{of:?}: {first:?} and {at_right:?}"
        );

        let second = dressed(gold(), of, both).at_second_uvs([of]);
        assert_eq!(
            shown(wall(Some(0.75)), second.clone(), None),
            at_right,
            "{of:?}"
        );
        assert_eq!(
            shown(wall(None), second.clone(), None),
            first,
            "{of:?} on one set"
        );
        let bends =
            wall(Some(0.75)).with_joints(std::iter::repeat_n(VertexJoints::whole(0), 4).collect());
        let pose = SkinPose3d::new([Matrix4::translation(0.0, 0.1, 0.0)]);
        let bent = shown(bends.expect("four"), second.clone(), Some(pose));
        assert!(
            apart(bent, at_right) <= Some(1),
            "{of:?} on a bent mesh: {bent:?}"
        );
        // Past the last texel the picture is there again, or that texel goes on.
        let past = |material| shown(wall(Some(1.25)), material, None);
        let clamped_first = (second.clone()).wrap(TextureWrap::Clamp, TextureWrap::Clamp);
        assert_eq!(past(clamped_first.clone()), first, "{of:?} repeats");
        let clamped = SecondMaps::new([of]).wrap(TextureWrap::Clamp, TextureWrap::Clamp);
        let clamped = second.clone().at_second_uvs(clamped);
        assert_eq!(past(clamped), at_right, "{of:?} ends");
        // A mesh without a second set reads it as it does the others.
        let alone = shown(wall_from(1.25, None), clamped_first, None);
        assert_eq!(alone, at_right, "{of:?} ends on one set");
        // Near the middle of the picture its texels are mixed, or stay apart.
        let between = |material| shown(wall(Some(0.45)), material, None);
        assert_ne!(between(second.clone().pixelated(true)), first, "{of:?}");
        let squares = SecondMaps::new([of]).pixelated(true);
        let squares = second.clone().at_second_uvs(squares);
        assert_eq!(between(squares), first, "{of:?} in squares");
        // The others name themselves and move nothing.
        let others = all.into_iter().filter(|&other| other != of);
        let others = second.at_second_uvs(SecondMaps::new(others));
        assert_eq!(
            shown(wall(Some(0.75)), others, None),
            first,
            "the maps beside {of:?}"
        );
    }
}
