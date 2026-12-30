//! GPU readbacks of a `Scene3d`'s point and spot lights and its image-based
//! environment against analytic expectations (ADR-0435).

use flui_foundation::geometry::Matrix4;
use flui_painting::{
    paint::Image,
    scene3d::{
        AlphaMode, Camera3d, EnvironmentLight3d, EnvironmentMap, Mesh3d, MeshInstance3d,
        PbrMaterial, PointLight3d, RadianceSh9, Scene3d, SpotLight3d,
    },
    styling::Color,
};

use flui_painting::pixels::compare_rgba8;

use super::scene3d_readback::{
    front_orthographic, pixel_at, render_160x100, shaded_channel, unlit,
};
use crate::replay::scene3d::sample_dfg;

/// The camera of `front_orthographic`, from which every view vector starts.
const EYE: [f32; 3] = [0.0, 0.0, 2.0];

/// The world point on the `z = 0` plane at the centre of pixel `(x, y)` of
/// `front_orthographic`'s 160 by 100 viewport, 50 pixels per unit.
fn world_at(x: u32, y: u32) -> [f32; 3] {
    #[expect(clippy::cast_precision_loss, reason = "pixel indices below 160")]
    let (x, y) = (x as f32, y as f32);
    [(x + 0.5) / 50.0 - 1.6, 1.0 - (y + 0.5) / 50.0, 0.0]
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn normalize(a: [f32; 3]) -> [f32; 3] {
    let length = dot(a, a).sqrt();
    [a[0] / length, a[1] / length, a[2] / length]
}

/// The shader's `directBrdf` for a white dielectric (`F0 = 0.04`, diffuse
/// one) of perceptual roughness one, facing `+Z`.
fn white_rough_brdf(view: [f32; 3], light: [f32; 3]) -> f32 {
    let alpha: f32 = 1.0;
    let half = normalize([view[0] + light[0], view[1] + light[1], view[2] + light[2]]);
    let (n_dot_v, n_dot_l, n_dot_h) = (view[2], light[2], half[2]);
    let v_dot_h = dot(view, half).clamp(0.0, 1.0);
    let a2 = alpha * alpha;
    let denominator = n_dot_h * n_dot_h * (a2 - 1.0) + 1.0;
    let distribution = a2 / (std::f32::consts::PI * denominator * denominator);
    let gv = n_dot_l * (n_dot_v * n_dot_v * (1.0 - a2) + a2).sqrt();
    let gl = n_dot_v * (n_dot_l * n_dot_l * (1.0 - a2) + a2).sqrt();
    let visibility = 0.5 / (gv + gl);
    let fresnel = 0.04 + 0.96 * (1.0 - v_dot_h).powi(5);
    distribution * visibility * fresnel + (1.0 - fresnel) / std::f32::consts::PI
}

/// The radiance a light at `position` of `intensity` leaves at pixel
/// `(x, y)` of the plane, times `attenuation` of the light direction and
/// squared distance: the shader's punctual loop, written on the CPU.
fn punctual_radiance(
    x: u32,
    y: u32,
    position: [f32; 3],
    intensity: f32,
    attenuation: impl Fn([f32; 3], f32) -> f32,
) -> f32 {
    let point = world_at(x, y);
    let to_light = sub(position, point);
    let distance_sq = dot(to_light, to_light);
    let light = normalize(to_light);
    let view = normalize(sub(EYE, point));
    white_rough_brdf(view, light) * intensity * light[2] / distance_sq
        * attenuation(light, distance_sq)
}

/// A white rough plane filling the view of `front_orthographic`.
fn white_plane(scene: Scene3d) -> Scene3d {
    scene.with_instance(MeshInstance3d::new(
        Mesh3d::quad(3.4, 2.2),
        PbrMaterial::from_color(Color::WHITE, 1.0),
        Matrix4::IDENTITY,
    ))
}

/// Asserts every fourth pixel of rows 20, 50 and 80 against `expected`
/// radiance, within two 8-bit levels.
fn assert_rows(pixels: &[u8], what: &str, expected: impl Fn(u32, u32) -> f32) {
    for y in [20, 50, 80] {
        for x in (2..160).step_by(4) {
            let want = shaded_channel(expected(x, y));
            let got = pixel_at(pixels, 160, x, y);
            assert!(
                (f32::from(got[0]) - want).abs() <= 2.0 && got[0] == got[2],
                "{what} at ({x}, {y}): {got:?} against {want}"
            );
        }
    }
}

/// A point light half a unit above a white rough plane lights each pixel
/// by `I·cosθ / d²` times the BRDF, and a ranged one by that times
/// `(1 - (d/range)⁴)²`, black past its range; a spot light a unit above,
/// pointing down with a 20° to 30° cone, lights the disc inside 20° as the
/// point light would, nothing past 30°, and the square of the ramp in the
/// cosine between.
///
/// Red-check: drop the square from `falloff` in `pbr.wgsl` (divide by the
/// distance) and the point rows miss by tens of levels away from the
/// centre.
/// ```diff
/// src/shaders/scene3d/pbr.wgsl
/// -        let falloff = window * window / max(distance_sq, 1e-4);
/// +        let falloff = window * window / max(sqrt(distance_sq), 1e-4);
/// ```
/// Drop the square from `ramp * ramp` and the spot's edge brightens.
/// ```diff
/// src/shaders/scene3d/pbr.wgsl
/// -        let strength = nDotL * falloff * ramp * ramp;
/// +        let strength = nDotL * falloff * ramp;
/// ```
#[test]
fn point_and_spot_lights_fall_off_by_the_inverse_square_and_the_cone() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let above = [0.0, 0.0, 0.5];
    let point = render_160x100(
        &renderer,
        white_plane(unlit(front_orthographic()))
            .punctual_light(PointLight3d::new(above, [1.0; 3], 0.5)),
    );
    assert_rows(&point, "point light", |x, y| {
        punctual_radiance(x, y, above, 0.5, |_, _| 1.0)
    });

    let ranged = render_160x100(
        &renderer,
        white_plane(unlit(front_orthographic()))
            .punctual_light(PointLight3d::new(above, [1.0; 3], 0.5).range(0.9)),
    );
    assert_rows(&ranged, "ranged point light", |x, y| {
        punctual_radiance(x, y, above, 0.5, |_, distance_sq| {
            let reach = distance_sq / (0.9 * 0.9);
            (1.0 - reach * reach).clamp(0.0, 1.0).powi(2)
        })
    });
    assert_eq!(
        pixel_at(&ranged, 160, 2, 50),
        [0, 0, 0, 255],
        "past the range"
    );

    let high = [0.0, 0.0, 1.0];
    let (inner, outer) = (20.0_f32.to_radians(), 30.0_f32.to_radians());
    let spot = render_160x100(
        &renderer,
        white_plane(unlit(front_orthographic())).punctual_light(
            SpotLight3d::new(high, [0.0, 0.0, -1.0], [1.0; 3], 1.5).cone(inner, outer),
        ),
    );
    assert_rows(&spot, "spot light", |x, y| {
        punctual_radiance(x, y, high, 1.5, |light, _| {
            let ramp = ((light[2] - outer.cos()) / (inner.cos() - outer.cos())).clamp(0.0, 1.0);
            ramp * ramp
        })
    });
    assert_eq!(
        pixel_at(&spot, 160, 2, 50),
        [0, 0, 0, 255],
        "outside the cone"
    );
    assert!(pixel_at(&spot, 160, 80, 50)[0] > 100, "inside the cone");
}

/// Under a uniform environment of radiance `c`, a white metal reflects
/// `c·(A + B)`, the split-sum DFG terms at its `n·v` and roughness: a
/// smooth one nearly all of it, a rough one less.
///
/// Red-check: scale the specular by `f0` alone in `pbr.wgsl`
/// (`let fr = f0;`) and both halves show `c`.
/// ```diff
/// src/shaders/scene3d/pbr.wgsl
/// -    let fr = f0 * dfg.x + vec3<f32>(dfg.y);
/// +    let fr = f0;
/// ```
/// Swap the table's coordinates and the smooth half reads the terms of a
/// rough one.
/// ```diff
/// src/shaders/scene3d/pbr.wgsl
/// -    let dfg = textureSampleLevel(dfg_table, clamped_sampler, vec2<f32>(nDotV, perceptual_roughness), 0.0).rg;
/// +    let dfg = textureSampleLevel(dfg_table, clamped_sampler, vec2<f32>(perceptual_roughness, nDotV), 0.0).rg;
/// ```
#[test]
fn a_uniform_environment_reflects_its_radiance_scaled_by_the_dfg_table() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let radiance = 0.6;
    let metal = |roughness: f32| PbrMaterial::from_color(Color::WHITE, roughness).metallic(1.0);
    let scene = unlit(front_orthographic())
        .with_environment(EnvironmentLight3d::new([radiance; 3], [radiance; 3], 1.0))
        .with_instance(MeshInstance3d::new(
            Mesh3d::quad(1.7, 2.2),
            metal(0.3),
            Matrix4::translation(-0.85, 0.0, 0.0),
        ))
        .with_instance(MeshInstance3d::new(
            Mesh3d::quad(1.7, 2.2),
            metal(0.9),
            Matrix4::translation(0.85, 0.0, 0.0),
        ));
    let pixels = render_160x100(&renderer, scene);
    for (x, roughness) in [(22, 0.3), (42, 0.3), (118, 0.9), (138, 0.9)] {
        for y in [30, 50, 70] {
            let view = normalize(sub(EYE, world_at(x, y)));
            let [scale, bias] = sample_dfg(view[2], roughness);
            let want = shaded_channel(radiance * (scale + bias));
            let got = pixel_at(&pixels, 160, x, y);
            assert!(
                (f32::from(got[0]) - want).abs() <= 2.0,
                "roughness {roughness} at ({x}, {y}): {got:?} against {want}"
            );
        }
    }
    let rough = pixel_at(&pixels, 160, 118, 50)[0];
    let smooth = pixel_at(&pixels, 160, 42, 50)[0];
    assert!(
        rough + 8 < smooth,
        "the rough metal reflects less: {rough} against {smooth}"
    );
}

/// An environment brighter toward `+X` (`L(0,0)` and the `x` coefficient
/// `L(1,1)` only) lights a rough white metal facing `+X` with
/// `L(0,0)·Y(0,0) + 2/3·L(1,1)·Y(1,1)` and one facing `-X` with the
/// difference, times the DFG terms seen head on.
///
/// Red-check: read the `x` coefficient with `d.z` in `evalRadianceSh` and
/// both faces show `L(0,0)·Y(0,0)`.
/// ```diff
/// src/shaders/scene3d/pbr.wgsl
/// -    let l1 = sh[1].xyz * (0.488603 * d.y) + sh[2].xyz * (0.488603 * d.z) + sh[3].xyz * (0.488603 * d.x);
/// +    let l1 = sh[1].xyz * (0.488603 * d.y) + sh[2].xyz * (0.488603 * d.z) + sh[3].xyz * (0.488603 * d.z);
/// ```
#[test]
fn spherical_harmonic_radiance_lights_each_face_by_its_normal() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let (l00, l11) = (1.0_f32, 0.8_f32);
    let mut coefficients = [[0.0_f32; 3]; 9];
    coefficients[0] = [l00; 3];
    coefficients[3] = [l11; 3];
    let face = |side: f64| {
        let camera = Camera3d::orthographic([2.0 * side, 0.0, 0.0], [0.0, 0.0, 0.0], 1.0)
            .with_clip_planes(0.1, 10.0);
        let scene = unlit(camera)
            .with_environment(EnvironmentLight3d::from_radiance(
                RadianceSh9::new(coefficients),
                1.0,
            ))
            .with_instance(MeshInstance3d::new(
                Mesh3d::quad(3.4, 2.2),
                PbrMaterial::from_color(Color::WHITE, 1.0).metallic(1.0),
                Matrix4::rotation_y(side * std::f64::consts::FRAC_PI_2),
            ));
        pixel_at(&render_160x100(&renderer, scene), 160, 80, 50)
    };
    let [scale, bias] = sample_dfg(1.0, 1.0);
    for (side, sign) in [(1.0, 1.0_f32), (-1.0, -1.0)] {
        let irradiance = l00 * 0.282_095 + sign * (2.0 / 3.0) * l11 * 0.488_603;
        let want = shaded_channel(irradiance * (scale + bias));
        let got = face(side);
        assert!(
            (f32::from(got[0]) - want).abs() <= 2.0,
            "the face toward {sign}X: {got:?} against {want}"
        );
    }
}

/// A metal mirrors its surroundings at its roughness: each pixel shows what the map holds toward
/// its reflected ray at the level of the roughness, between two levels where it falls between
/// them, times the light's intensity and the DFG terms. In a room that is red toward `+X`, green
/// toward `+Y` and blue behind the camera, the smoothest metal shows an edge and the roughest none.
///
/// Red-check: read `n` in place of `r_dir` in `pbr.wgsl`.
/// ```diff
/// src/shaders/scene3d/pbr.wgsl
/// -        env_reflected = textureSampleLevel(environment_map, clamped_sampler, r_dir, level).rgb
/// +        env_reflected = textureSampleLevel(environment_map, clamped_sampler, n, level).rgb
/// ```
/// Leave the intensity out.
/// ```diff
/// src/shaders/scene3d/pbr.wgsl
/// -            * scene_u.headroom.y;
/// +            * 1.0;
/// ```
/// Drop the `mipmap_filter` of the clamped sampler, which moves every
/// roughness between two levels.
/// ```diff
/// src/replay/scene3d/bindings.rs
///  label: Some("FLUI Scene3d Trilinear Clamp Sampler"),
///  mag_filter: wgpu::FilterMode::Linear,
///  min_filter: wgpu::FilterMode::Linear,
/// -mipmap_filter: wgpu::MipmapFilterMode::Linear,
/// ```
#[test]
fn a_metal_mirrors_the_environment_map_at_its_roughness() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let intensity = 0.5;
    let map = three_sided_room();
    let light = EnvironmentLight3d::from_map(map.clone(), intensity);
    let red_step = |roughness: f32| {
        let scene = unlit(front_orthographic())
            .with_environment(light.clone())
            .with_instance(MeshInstance3d::new(
                Mesh3d::quad(3.4, 2.2),
                PbrMaterial::from_color(Color::WHITE, roughness).metallic(1.0),
                Matrix4::IDENTITY,
            ));
        let pixels = render_160x100(&renderer, scene);
        for x in [10, 40, 60, 74, 85, 100, 120, 150] {
            for y in [10, 44, 55, 90] {
                let view = normalize(sub(EYE, world_at(x, y)));
                let [scale, bias] = sample_dfg(view[2], roughness);
                // The quad faces the camera, so the ray leaves it as the view came, mirrored.
                let ray = [-view[0], -view[1], view[2]];
                let reflected = in_front(&map, ray, roughness);
                let got = pixel_at(&pixels, 160, x, y);
                for channel in 0..3 {
                    let want = shaded_channel(reflected[channel] * intensity * (scale + bias));
                    assert!(
                        (f32::from(got[channel]) - want).abs() <= 3.0,
                        "roughness {roughness}, channel {channel} at ({x}, {y}): \
                         {got:?} against {want}"
                    );
                }
            }
        }
        let red = |x: u32| i32::from(pixel_at(&pixels, 160, x, 50)[0]);
        red(85) - red(74)
    };
    // The levels of this map stand for the roughnesses 0, 1/3, 2/3 and 1.
    let steps = [0.04, 0.15, 0.2, 0.5, 1.0].map(red_step);
    assert!(
        steps[0] > 100 && steps.is_sorted_by(|sharper, softer| sharper >= softer) && steps[4] < 12,
        "the edge softens as the metal roughens: {steps:?}"
    );
}

/// What `map` holds toward `ray`, which leaves toward the camera and so meets the `+Z` face away
/// from its edges, at the level of `roughness`: between texels and between levels, as a trilinear
/// sampler reads it.
fn in_front(map: &EnvironmentMap, [x, y, z]: [f32; 3], roughness: f32) -> [f32; 3] {
    let texels_of = |level: u32| 6 * ((map.face_size() >> level) as usize).pow(2);
    let decoded = |texel: u32| {
        let step = ((texel >> 27) as f32 - 24.0).exp2();
        [texel & 511, texel >> 9 & 511, texel >> 18 & 511].map(|bits| bits as f32 * step)
    };
    let lerp = |from: [f32; 3], to: [f32; 3], share: f32| -> [f32; 3] {
        std::array::from_fn(|channel| from[channel] + (to[channel] - from[channel]) * share)
    };
    let on_level = |level: u32| {
        let side = (map.face_size() >> level) as usize;
        let face = (0..level).map(texels_of).sum::<usize>() + 4 * side * side;
        let place = |at: f32| f32::midpoint(at, 1.0) * side as f32 - 0.5;
        let (column, row) = (place(x / z), place(-y / z));
        let texel = |across: usize, down: usize| {
            let at = (row as usize + down) * side + column as usize + across;
            decoded(map.texels()[face + at])
        };
        lerp(
            lerp(texel(0, 0), texel(1, 0), column.fract()),
            lerp(texel(0, 1), texel(1, 1), column.fract()),
            row.fract(),
        )
    };
    let level = roughness * (map.level_count() - 1) as f32;
    let last = map.level_count() - 1;
    let sharper = (level as u32).min(last);
    lerp(
        on_level(sharper),
        on_level((sharper + 1).min(last)),
        level.fract(),
    )
}

/// The map whose radiance is one in red toward `+X`, in green toward `+Y` and in blue toward `+Z`.
fn three_sided_room() -> EnvironmentMap {
    let (width, height) = (256_u32, 128_u32);
    let mut pixels = Vec::new();
    for row in 0..height {
        for column in 0..width {
            // The centre column looks along `-Z` and the ones to its right toward `+X`.
            let right = column >= width / 2;
            let behind = !(width / 4..width * 3 / 4).contains(&column);
            pixels.extend([right, row < height / 2, behind].map(|lit| u8::from(lit) * 255));
            pixels.push(255);
        }
    }
    EnvironmentMap::try_from_equirect(&Image::from_rgba8(width, height, pixels))
        .expect("a panorama filters")
}

/// A thousand instances of one quad on a 40 by 25 grid, alternate cells
/// translucent at half alpha through WBOIT, lit by a point light and a spot
/// light: drawn from one shared mesh they draw what a thousand meshes draw,
/// byte for byte, and every cell's centre shows its analytic radiance, at
/// half strength where it is translucent.
///
/// Red-check: skip the punctual loop in `pbr.wgsl` (`counts.y` read as 0)
/// and every cell is black.
/// ```diff
/// src/shaders/scene3d/pbr.wgsl
/// -        if (i >= scene_u.counts.y) {
/// +        if (i >= 0u) {
/// ```
#[test]
fn a_thousand_instances_lit_by_point_and_spot_lights_draw_their_analytic_radiance() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let point = [-0.8, 0.3, 0.6];
    let spot_at = [0.7, -0.2, 0.9];
    let (inner, outer) = (15.0_f32.to_radians(), 35.0_f32.to_radians());
    let lit = |scene: Scene3d| {
        scene
            .punctual_light(PointLight3d::new(point, [1.0; 3], 0.4))
            .punctual_light(
                SpotLight3d::new(spot_at, [0.0, 0.0, -1.0], [1.0; 3], 1.2).cone(inner, outer),
            )
    };
    let grid = |shared: Option<&Mesh3d>| {
        let mut scene = lit(unlit(front_orthographic()));
        for row in 0..25_u16 {
            for column in 0..40_u16 {
                let mesh = shared.cloned().unwrap_or_else(|| Mesh3d::quad(0.05, 0.05));
                let mut material = PbrMaterial::from_color(Color::WHITE, 1.0);
                if (row + column) % 2 == 1 {
                    material.base_color[3] = 0.5;
                    material = material.alpha_mode(AlphaMode::Blend);
                }
                scene = scene.with_instance(MeshInstance3d::new(
                    mesh,
                    material,
                    Matrix4::translation(
                        -1.6 + 0.08 * (f64::from(column) + 0.5),
                        1.0 - 0.08 * (f64::from(row) + 0.5),
                        0.0,
                    ),
                ));
            }
        }
        scene
    };
    let shared_mesh = Mesh3d::quad(0.05, 0.05);
    let instanced = render_160x100(&renderer, grid(Some(&shared_mesh)));
    let separate = render_160x100(&renderer, grid(None));
    let diff = compare_rgba8(&instanced, &separate, 160, 100, 0);
    assert_eq!(
        diff.mismatched_pixels(),
        0,
        "one instanced mesh draws what a thousand meshes draw"
    );
    for row in 0..25_u32 {
        for column in 0..40_u32 {
            let (x, y) = (column * 4 + 2, row * 4 + 2);
            let radiance = punctual_radiance(x, y, point, 0.4, |_, _| 1.0)
                + punctual_radiance(x, y, spot_at, 1.2, |light, _| {
                    let ramp =
                        ((light[2] - outer.cos()) / (inner.cos() - outer.cos())).clamp(0.0, 1.0);
                    ramp * ramp
                });
            let translucent = (row + column) % 2 == 1;
            let want = shaded_channel(radiance) * if translucent { 0.5 } else { 1.0 };
            let got = pixel_at(&instanced, 160, x, y);
            assert!(
                (f32::from(got[0]) - want).abs() <= 3.0,
                "cell ({column}, {row}), translucent {translucent}: {got:?} against {want}"
            );
        }
    }
}

#[test]
fn partial_metallic_direct_brdf_avoids_double_attenuation_and_srgb_target_linearizes_clear() {
    use std::sync::Arc;

    use flui_foundation::geometry::Rect;
    use flui_layer::SceneBuilder;
    use flui_painting::Canvas;

    use crate::painter::FramePainter;

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };

    // 1. A white rough plane with `metallic = 0.5` has `f0 = mix(0.04, 1.0, 0.5) = 0.52`
    //    and `diffuse_color = 1.0 * (1.0 - 0.5) = 0.5`. `directBrdf` must weight diffuse
    //    by `(1.0 - f)` ONCE, not `(1.0 - f) * (1.0 - metallic)` a second time.
    let metallic = 0.5_f32;
    let f0 = 0.04 * (1.0 - metallic) + 1.0 * metallic;
    let diffuse_color = 1.0 - metallic;
    let above = [0.0, 0.0, 0.5];
    let half_metal_plane = unlit(front_orthographic())
        .with_instance(MeshInstance3d::new(
            Mesh3d::quad(3.4, 2.2),
            PbrMaterial::from_color(Color::WHITE, 1.0).metallic(metallic),
            Matrix4::IDENTITY,
        ))
        .punctual_light(PointLight3d::new(above, [1.0; 3], 0.5));
    let pixels = render_160x100(&renderer, half_metal_plane);

    assert_rows(&pixels, "metallic(0.5) point light", |x, y| {
        let point = world_at(x, y);
        let to_light = sub(above, point);
        let distance_sq = dot(to_light, to_light);
        let light = normalize(to_light);
        let view = normalize(sub(EYE, point));
        let half = normalize([view[0] + light[0], view[1] + light[1], view[2] + light[2]]);
        let (n_dot_v, n_dot_l, _n_dot_h) = (view[2], light[2], half[2]);
        let v_dot_h = dot(view, half).clamp(0.0, 1.0);
        let distribution = 1.0 / std::f32::consts::PI;
        let visibility = 0.5 / (n_dot_l + n_dot_v);
        let fresnel = f0 + (1.0 - f0) * (1.0 - v_dot_h).powi(5);
        let brdf = distribution * visibility * fresnel
            + (1.0 - fresnel) * diffuse_color / std::f32::consts::PI;
        brdf * 0.5 * light[2] / distance_sq
    });

    // Pin the directional-light `directBrdf` call site (`pbr.wgsl` directional loop) at `metallic = 0.5`.
    let dir_metal_plane = unlit(front_orthographic())
        .with_instance(MeshInstance3d::new(
            Mesh3d::quad(3.4, 2.2),
            PbrMaterial::from_color(Color::WHITE, 1.0).metallic(metallic),
            Matrix4::IDENTITY,
        ))
        .with_lights(vec![flui_painting::scene3d::DirectionalLight3d::new(
            [0.0, 0.0, -1.0],
            [1.0; 3],
            1.5,
        )]);
    let dir_pixels = render_160x100(&renderer, dir_metal_plane);
    assert_rows(&dir_pixels, "metallic(0.5) directional light", |x, y| {
        let point = world_at(x, y);
        let light = [0.0_f32, 0.0, 1.0];
        let view = normalize(sub(EYE, point));
        let half = normalize([view[0] + light[0], view[1] + light[1], view[2] + light[2]]);
        let (n_dot_v, n_dot_l) = (view[2], light[2]);
        let v_dot_h = dot(view, half).clamp(0.0, 1.0);
        let distribution = 1.0 / std::f32::consts::PI;
        let visibility = 0.5 / (n_dot_l + n_dot_v);
        let fresnel = f0 + (1.0 - f0) * (1.0 - v_dot_h).powi(5);
        let brdf = distribution * visibility * fresnel
            + (1.0 - fresnel) * diffuse_color / std::f32::consts::PI;
        brdf * 1.5 * n_dot_l
    });

    // 2. `Scene3d::with_clear_color` rendered onto an `Rgba8UnormSrgb` target must linearize
    //    the sRGB clear colour before hardware `LoadOp::Clear` applies linear -> sRGB encoding,
    //    matching `Rgba8Unorm` (`[128, 64, 192, 255]`) for opaque clear colours and matching
    //    `pbr.wgsl`'s linear-premultiplied `out_mode == 1.0` convention (`[114, 56, 172, 200]`)
    //    for translucent clear colours.
    let (device, queue) = crate::tests::support::test_device_and_queue("Scene3dSrgbClear Device");
    let mut srgb_painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        wgpu::TextureFormat::Rgba8UnormSrgb,
        (16, 16),
    );
    let (srgb_target, srgb_view) = crate::tests::support::create_sampleable_target(
        &device,
        "Scene3d Rgba8UnormSrgb target",
        16,
        16,
        wgpu::TextureFormat::Rgba8UnormSrgb,
    );
    for (clear_color, expected_srgb) in [
        (Color::rgb(128, 64, 192), [128_u8, 64, 192, 255]),
        (Color::rgba(128, 64, 192, 200), [114_u8, 56, 172, 200]),
    ] {
        let clear_scene_3d = unlit(front_orthographic()).with_clear_color(clear_color);
        let mut sb = SceneBuilder::new();
        let mut cv = Canvas::new();
        cv.draw_scene3d(Rect::from_xywh(0.0, 0.0, 16.0, 16.0), clear_scene_3d);
        sb.add_picture(cv.finish());
        let scene = sb.build();

        crate::tests::support::clear_target(&device, &queue, &srgb_view, wgpu::Color::TRANSPARENT);
        srgb_painter.begin_frame().expect("begin sRGB frame");
        {
            let mut dispatcher = crate::layers::dispatcher::LayerDispatcher::new(&mut srgb_painter);
            crate::layers::recorder::record_scene(
                scene.version(),
                None,
                crate::record::cache::CachePolicy::Enabled,
                &mut dispatcher,
            )
            .expect("record sRGB Scene3d");
        }
        let mut enc = crate::device::encoder::FrameEncoder::new(&device, None);
        srgb_painter
            .render_to_texture(&srgb_target, &mut enc)
            .expect("render Scene3d on Rgba8UnormSrgb");
        srgb_painter.submit_encoder(enc).expect("submit sRGB");
        srgb_painter.finish_frame();

        let srgb_bytes =
            crate::tests::support::readback_bytes(&device, &queue, &srgb_target, 16, 16);
        let p_srgb = pixel_at(&srgb_bytes, 16, 8, 8);
        for ch in 0..4 {
            assert!(
                p_srgb[ch].abs_diff(expected_srgb[ch]) <= 2,
                "Scene3d clear {clear_color:?} on Rgba8UnormSrgb got {p_srgb:?}, expected {expected_srgb:?}"
            );
        }
    }
}
