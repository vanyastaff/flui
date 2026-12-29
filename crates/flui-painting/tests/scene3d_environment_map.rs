//! An [`EnvironmentMap`] holds at each level what a surface of that roughness reflects: the
//! panorama weighed by the GGX lobe about each direction (ADR-0569).

use std::f32::consts::{PI, TAU};

use flui_painting::{
    paint::{Image, ImagePixels},
    scene3d::{EnvironmentMap, EnvironmentMapError, RadianceSh9},
};

/// The panorama `width` pixels wide whose every pixel is `color` of the direction it shows: the
/// top row looks along `+Y`, the centre column along `-Z`, a quarter to its right along `+X`.
fn panorama(width: u32, color: impl Fn([f32; 3]) -> [u8; 3]) -> Image {
    let height = width / 2;
    let mut pixels = Vec::with_capacity((width * height * 4) as usize);
    for row in 0..height {
        for column in 0..width {
            let theta = (row as f32 + 0.5) / height as f32 * PI;
            let phi = (column as f32 + 0.5) / width as f32 * TAU - PI;
            let direction = [
                theta.sin() * phi.sin(),
                theta.cos(),
                -theta.sin() * phi.cos(),
            ];
            pixels.extend(color(direction));
            pixels.push(255);
        }
    }
    Image::from_rgba8(width, height, pixels)
}

fn linear(encoded: u8) -> f32 {
    let value = f32::from(encoded) / 255.0;
    if value <= 0.040_45 {
        value / 12.92
    } else {
        ((value + 0.055) / 1.055).powf(2.4)
    }
}

/// `RGB9E5`: nine bits of each channel, red lowest, times two to the exponent less 24.
fn decoded(texel: u32) -> [f32; 3] {
    let step = 2.0_f32.powi((texel >> 27) as i32 - 24);
    [texel & 511, texel >> 9 & 511, texel >> 18 & 511].map(|bits| bits as f32 * step)
}

/// Where the texels of a cube with faces of `side` texels look, in the order a cube texture stores
/// them, and the solid angle of each.
fn directions(side: u32) -> Vec<([f32; 3], f32)> {
    let at = |texel: u32| (texel as f32 + 0.5) / side as f32 * 2.0 - 1.0;
    let mut found = Vec::new();
    for face in 0..6 {
        for row in 0..side {
            for column in 0..side {
                let (right, down) = (at(column), at(row));
                let [x, y, z] = match face {
                    0 => [1.0, -down, -right],
                    1 => [-1.0, -down, right],
                    2 => [right, 1.0, down],
                    3 => [right, -1.0, -down],
                    4 => [right, -down, 1.0],
                    _ => [-right, -down, -1.0],
                };
                let length = (x * x + y * y + z * z).sqrt();
                let solid_angle = 4.0 / (side * side) as f32 / length.powi(3);
                found.push(([x / length, y / length, z / length], solid_angle));
            }
        }
    }
    found
}

/// The texels of `level` of `map`, with the directions they look in.
fn level_of(map: &EnvironmentMap, level: u32) -> Vec<([f32; 3], [f32; 3])> {
    let texels_of = |level: u32| 6 * ((map.face_size() >> level) as usize).pow(2);
    let start: usize = (0..level).map(texels_of).sum();
    let texels = &map.texels()[start..start + texels_of(level)];
    directions(map.face_size() >> level)
        .into_iter()
        .zip(texels)
        .map(|((direction, _), &texel)| (direction, decoded(texel)))
        .collect()
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// A round window of white in a black room, its edge sharp.
fn window(direction: [f32; 3]) -> f32 {
    f32::from(u8::from(dot(direction, [0.48, 0.6, -0.64]) > 0.8))
}

/// What a surface of `roughness` facing `normal` and seen head on reflects of the window: every
/// direction weighed by the GGX distribution at its half vector and its cosine.
fn reflected(room: &[([f32; 3], f32)], normal: [f32; 3], roughness: f32) -> f32 {
    let a2 = roughness.powi(4);
    let (mut sum, mut total) = (0.0, 0.0);
    for &(light, solid_angle) in room {
        let n_dot_l = dot(normal, light);
        if n_dot_l > 0.0 {
            let denominator = f32::midpoint(1.0, n_dot_l) * (a2 - 1.0) + 1.0;
            let weight = a2 / (denominator * denominator) * n_dot_l * solid_angle;
            sum += window(light) * weight;
            total += weight;
        }
    }
    sum / total
}

/// Each blurred level of a hard-edged window is the lobe's integral over it: within 1.5% of the
/// window's radiance on the levels summed whole, and on the sharper ones within 3% on average and
/// 12% at the edge, where 32 samples meet a step.
///
/// Red-check: give the lobe the roughness of a level in place of its square, and the level is twice
/// too wide.
/// ```diff
/// src/scene3d/environment_map.rs
/// -            let alpha = roughness * roughness;
/// +            let alpha = roughness;
/// ```
#[test]
fn each_level_is_what_a_surface_of_its_roughness_reflects() {
    let map = EnvironmentMap::try_from_equirect(&panorama(1024, |direction| {
        [if window(direction) > 0.0 { 255 } else { 0 }; 3]
    }))
    .expect("a panorama filters");
    assert_eq!((map.face_size(), map.level_count()), (256, 6));
    let (fine, coarse) = (directions(128), directions(64));
    for level in 1..map.level_count() {
        let roughness = level as f32 / (map.level_count() - 1) as f32;
        let room = if level == 1 { &fine } else { &coarse };
        let texels = level_of(&map, level);
        let (mut sum, mut worst, mut count) = (0.0, 0.0_f32, 0.0);
        for (normal, got) in texels.iter().step_by((texels.len() / 128).max(1)) {
            let off = (got[0] - reflected(room, *normal, roughness)).abs();
            sum += off;
            worst = worst.max(off);
            count += 1.0;
        }
        let (mean_bar, worst_bar) = if roughness < 0.5 {
            (0.03, 0.12)
        } else {
            (0.005, 0.015)
        };
        assert!(
            sum / count <= mean_bar && worst <= worst_bar,
            "level {level}: {} on average, {worst} at worst",
            sum / count
        );
    }
}

/// The sharpest level is the panorama itself, each texel the colour of the direction it looks in,
/// on every face and across every edge.
///
/// Red-check: swap two faces, or read the panorama from its other side.
/// ```diff
/// src/scene3d/environment_map/cube.rs
/// -        0 => [1.0, -v, -u],
/// -        1 => [-1.0, -v, u],
/// +        1 => [1.0, -v, -u],
/// +        0 => [-1.0, -v, u],
/// ```
/// ```diff
/// src/scene3d/environment_map/cube.rs
/// -        let column = (x.atan2(-z) + PI) / TAU * self.width as f32 - 0.5;
/// +        let column = (x.atan2(z) + PI) / TAU * self.width as f32 - 0.5;
/// ```
#[test]
fn the_sharpest_level_mirrors_the_panorama() {
    let encoded = |direction: [f32; 3]| direction.map(|axis| (127.5 + 127.5 * axis).round() as u8);
    let map = EnvironmentMap::try_from_equirect(&panorama(1024, encoded)).expect("it filters");
    for (direction, got) in level_of(&map, 0) {
        let want = encoded(direction).map(linear);
        for (got, want) in got.into_iter().zip(want) {
            assert!(
                (got - want).abs() <= 0.02,
                "toward {direction:?}: {got} against {want}"
            );
        }
    }
}

/// An even sky is itself at every level, whatever the size of its image, so no level gains or loses
/// light; and it lights matt surfaces as its nine coefficients do.
#[test]
fn an_even_sky_is_even_at_every_level() {
    for (width, face, levels) in [(2, 64, 4), (300, 64, 4), (512, 128, 5), (2048, 256, 6)] {
        let image = panorama(width, |_| [188, 92, 20]);
        let map = EnvironmentMap::try_from_equirect(&image).expect("it filters");
        assert_eq!((map.face_size(), map.level_count()), (face, levels));
        let want = [188, 92, 20].map(linear);
        for &texel in map.texels() {
            for (got, want) in decoded(texel).into_iter().zip(want) {
                assert!((got - want).abs() <= 0.002, "{got} against {want}");
            }
        }
        assert_eq!(
            *map.radiance(),
            RadianceSh9::try_from_equirect(&image).expect("it projects")
        );
    }
}

/// Maps of one image are equal and hash alike though each has its id, a map of another image is
/// not, and an image without pixels is refused.
#[test]
fn a_map_is_its_texels() {
    let build = |blue: u8| {
        EnvironmentMap::try_from_equirect(&panorama(16, |_| [10, 20, blue])).expect("it filters")
    };
    let (first, second, other) = (build(30), build(30), build(31));
    assert_ne!(first.id(), second.id());
    assert_eq!(first, second);
    let clone = second.clone();
    assert_eq!(clone.id(), second.id());
    assert_eq!(first.content_hash(), second.content_hash());
    assert_ne!(first, other);
    assert_ne!(first.content_hash(), other.content_hash());
    assert_eq!(
        EnvironmentMap::try_from_equirect(&Image::from_rgba8(0, 0, Vec::new())),
        Err(EnvironmentMapError::Empty)
    );
}

/// A panorama of half floats keeps what is brighter than white, and radiance below zero, which a
/// colour outside sRGB has, takes nothing from its neighbours: the last level of a room half at
/// four and half below zero holds what one half at four and half black does.
///
/// Red-check: let radiance below zero into the mean.
/// ```diff
/// src/scene3d/environment_map/cube.rs
/// -                            *sum += value.max(0.0);
/// +                            *sum += value;
/// ```
#[test]
fn radiance_past_white_is_kept_and_below_zero_is_none() {
    let room = |dark: f32| {
        // The encoded value whose radiance is four.
        let bright = 1.055 * 4.0_f32.powf(1.0 / 2.4) - 0.055;
        let mut bytes = Vec::new();
        for pixel in 0..64 * 32 {
            let value = if pixel % 64 < 32 { bright } else { dark };
            for channel in [value, value, value, 1.0] {
                bytes.extend(flui_foundation::half_float::encode(channel).to_le_bytes());
            }
        }
        let image = Image::try_from_pixels(64, 32, bytes, ImagePixels::Rgba16Float)
            .expect("finite half floats");
        EnvironmentMap::try_from_equirect(&image).expect("it filters")
    };
    let (below, black) = (room(-1.0), room(0.0));
    assert_eq!(below.texels(), black.texels());
    let brightest = |level: u32| {
        let texels = level_of(&below, level);
        texels.iter().map(|(_, rgb)| rgb[0]).fold(0.0, f32::max)
    };
    assert!((brightest(0) - 4.0).abs() < 0.02, "{}", brightest(0));
    assert!(
        brightest(3) > 3.0 && brightest(3) < 4.02,
        "{}",
        brightest(3)
    );
}
