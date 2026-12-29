//! GPU readbacks of the maps of a 3D material against analytic expectations: the light it gives
//! off, how much of its surroundings it sees, and how far its normals tilt (ADR-0435 §3).

use flui_foundation::geometry::Matrix4;
use flui_painting::{
    paint::Image,
    scene3d::{
        DirectionalLight3d, EnvironmentLight3d, Mesh3d, MeshInstance3d, PbrMaterial, Scene3d,
    },
    styling::Color,
};

use super::scene3d_readback::{
    front_orthographic, pixel_at, render_160x100, shaded_channel, unlit,
};
use crate::replay::scene3d::sample_dfg;

/// A pixel in the middle of each half of [`halves`], which lies between two texels alike.
const COLUMNS: [u32; 2] = [40, 120];

/// A map of two texels of `left` beside two of `right`.
fn halves(left: [u8; 3], right: [u8; 3]) -> Image {
    let texels = [left, left, right, right].map(|[red, green, blue]| [red, green, blue, 255]);
    Image::from_rgba8(4, 1, texels.concat())
}

/// `scene` with a wall of `material` over the whole of its view.
fn wall(scene: Scene3d, material: PbrMaterial) -> Scene3d {
    let quad = Mesh3d::quad(3.2, 2.0);
    scene.with_instance(MeshInstance3d::new(quad, material, Matrix4::IDENTITY))
}

/// A white wall with an even environment of `radiance` and no lamp.
fn surrounded(radiance: f32) -> Scene3d {
    unlit(front_orthographic()).with_environment(EnvironmentLight3d::new(
        [radiance; 3],
        [radiance; 3],
        1.0,
    ))
}

fn assert_near(got: u8, radiance: f32, what: &str) {
    let want = shaded_channel(radiance);
    assert!(
        (f32::from(got) - want).abs() <= 2.0,
        "{what}: {got} against {want}"
    );
}

/// A surface gives off its emissive colour times its emissive map, whose texels are sRGB.
///
/// Red-check: the map read as linear
/// ```diff
/// src/shaders/scene3d/pbr.wgsl
/// -    var radiance = in.emissive.xyz * srgbToLinear(glow_sample.rgb);
/// +    var radiance = in.emissive.xyz * glow_sample.rgb;
/// ```
#[test]
fn a_surface_gives_off_the_light_of_its_emissive_map() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    // 188 is half of the light of 255.
    let material = PbrMaterial::from_color(Color::BLACK, 1.0)
        .emissive([0.8, 0.4, 0.2])
        .emissive_map(halves([188, 255, 0], [0, 188, 255]));
    let pixels = render_160x100(&renderer, wall(unlit(front_orthographic()), material));
    let shown = COLUMNS.map(|x| pixel_at(&pixels, 160, x, 50));
    for (texel, radiance) in shown.iter().zip([[0.4, 0.4, 0.0], [0.0, 0.2, 0.2]]) {
        for (&channel, radiance) in texel.iter().zip(radiance) {
            assert_near(channel, radiance, "emissive");
        }
    }
}

/// A point that sees a part of its surroundings shows that part of their light, and as much of a
/// lamp's as an open one. A polished one, seen head-on, loses less of what it mirrors.
///
/// Red-check: the map darkens a lamp's light too
/// ```diff
/// src/shaders/scene3d/pbr.wgsl
/// -    let env_diff = env_irradiance * diffuse_color * (vec3<f32>(1.0) - fr);
/// +    let env_diff = env_irradiance * diffuse_color * (vec3<f32>(1.0) - fr);
/// +    radiance = radiance * open_sample.r;
/// ```
///
/// Red-check: a mirror loses what a rough surface does
/// ```diff
/// src/shaders/scene3d/pbr.wgsl
/// -    radiance = radiance + env_diff * open + env_spec * openToReflection(nDotV, open, alpha_roughness);
/// +    radiance = radiance + (env_diff + env_spec) * open;
/// ```
///
/// Red-check: a strength past one
/// ```diff
/// src/replay/scene3d/materials.rs
/// -    normal_cols[0][3] = inst.material.occlusion_strength.clamp(0.0, 1.0);
/// +    normal_cols[0][3] = inst.material.occlusion_strength;
/// ```
#[test]
fn an_occlusion_map_darkens_the_environment_and_no_lamp() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let creased = |material: PbrMaterial| material.occlusion_map(halves([51; 3], [255; 3]));
    let rough = || PbrMaterial::from_color(Color::WHITE, 1.0);
    let radiance = 0.6;
    for strength in [1.0_f32, 0.5] {
        let material = creased(rough()).occlusion_strength(strength);
        let pixels = render_160x100(&renderer, wall(surrounded(radiance), material));
        let [creased, open] = COLUMNS.map(|x| pixel_at(&pixels, 160, x, 50)[0]);
        // A white dielectric gives back all the light of even surroundings.
        assert_near(creased, radiance * (1.0 - 0.8 * strength), "a crease");
        assert_near(open, radiance, "the open");
    }

    // The field takes any number, and more than all of the map is all of it.
    let darkest = creased(rough().metallic(1.0).roughness(0.2));
    let mut past = darkest.clone();
    past.occlusion_strength = 40.0;
    assert!(
        render_160x100(&renderer, wall(surrounded(radiance), past))
            == render_160x100(&renderer, wall(surrounded(radiance), darkest)),
        "a strength past one"
    );

    let mirror = rough().metallic(1.0).roughness(0.2);
    let pixels = render_160x100(&renderer, wall(surrounded(radiance), creased(mirror)));
    let [scale, bias] = sample_dfg(1.0, 0.2);
    let kept = 1.2_f32.powf((-16.0_f32 * 0.04 - 1.0).exp2()) - 0.8;
    // Seen from two units away, this far from the axis.
    let shown = pixel_at(&pixels, 160, COLUMNS[0], 50)[0];
    let head_on = shaded_channel(radiance * (scale + bias) * kept);
    let as_rough = shaded_channel(radiance * (scale + bias) * 0.2);
    assert!(
        f32::from(shown) > as_rough + 8.0 && f32::from(shown) <= head_on + 2.0,
        "a mirror's crease: {shown} against {head_on} head-on and {as_rough} of a rough surface"
    );

    let lamp = || {
        let light = DirectionalLight3d::new([0.0, 0.0, -1.0], [1.0; 3], 1.0);
        unlit(front_orthographic()).with_lights(vec![light])
    };
    assert!(
        render_160x100(&renderer, wall(lamp(), creased(rough())))
            == render_160x100(&renderer, wall(lamp(), rough())),
        "a lamp's light passes the map"
    );
}

/// The scale of a normal map is a factor of how far it tilts the normals: a map at a scale of
/// three draws what a map that tilts three times as far does at one.
///
/// Red-check: the scale not applied
/// ```diff
/// src/shaders/scene3d/pbr.wgsl
/// -        let tilt = tsn.xy * in.pbr_params.z;
/// +        let tilt = tsn.xy;
/// ```
#[test]
fn a_normal_map_tilts_as_far_as_its_scale_says() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let draw = |tilt: [u8; 2], scale: f32| {
        let light = DirectionalLight3d::new([-1.0, 0.0, -1.0], [1.0; 3], 1.0);
        let map = halves([tilt[0], tilt[1], 255], [128, 128, 255]);
        let material = PbrMaterial::from_color(Color::WHITE, 1.0)
            .normal_map(map)
            .normal_scale(scale);
        let scene = unlit(front_orthographic()).with_lights(vec![light]);
        let pixels = render_160x100(&renderer, wall(scene, material));
        pixel_at(&pixels, 160, COLUMNS[0], 50)[0]
    };
    // A texel `b` tilts by `2b / 255 - 1`, so three times `140` is `165`, and of `128`, `129`.
    let (tripled, thrice) = (draw([140, 128], 3.0), draw([165, 129], 1.0));
    assert!(tripled.abs_diff(thrice) <= 1, "{tripled} against {thrice}");
    let once = draw([140, 128], 1.0);
    assert!(tripled > once + 8, "{tripled} at three, {once} at one");
}
