use super::*;
use crate::paint::Image;

/// An `RGBA8` panorama of `width` by half of it, each pixel `color` of the direction it shows.
fn panorama(width: u32, color: impl Fn([f32; 3]) -> [u8; 3]) -> Image {
    let height = width / 2;
    let mut pixels = Vec::with_capacity((width * height * 4) as usize);
    for row in 0..height {
        for column in 0..width {
            let theta = (row as f32 + 0.5) / height as f32 * std::f32::consts::PI;
            let phi = (column as f32 + 0.5) / width as f32 * TAU - std::f32::consts::PI;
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

fn decode_rgb9e5(texel: u32) -> [f32; 3] {
    let step = 2.0_f32.powi((texel >> 27) as i32 - 24);
    [texel & 511, texel >> 9 & 511, texel >> 18 & 511].map(|bits| bits as f32 * step)
}

/// The texels of `level` of `map` with the directions they look in.
fn level_of(map: &EnvironmentMap, level: u32) -> Vec<([f32; 3], [f32; 3])> {
    let start = texels_of(map.face_size(), level);
    let side = map.face_size() >> level;
    let count = FACES * (side * side) as usize;
    map.texels()[start..start + count]
        .iter()
        .enumerate()
        .map(|(index, &texel)| (texel_direction(side, index), decode_rgb9e5(texel)))
        .collect()
}

/// A tenth of the sky, white: a hard-edged light that no level may smear past its lobe.
fn window(direction: [f32; 3]) -> f32 {
    f32::from(u8::from(dot(direction, [0.48, 0.6, -0.64]) > 0.8))
}

#[test]
fn measure() {
    for width in [512, 1024, 4096] {
        let image = panorama(width, |d| [(window(d) * 255.0) as u8; 3]);
        let start = std::time::Instant::now();
        let map = EnvironmentMap::try_from_equirect(&image).expect("a map");
        println!(
            "{width}: {:?} {map:?} {} bytes",
            start.elapsed(),
            map.texels().len() * 4
        );
        for level in 1..map.level_count() {
            let roughness = level as f32 / (map.level_count() - 1) as f32;
            let source =
                CubeLevel::from_directions(if level == 1 { 256 } else { 64 }, |d| [window(d); 3]);
            let texels = level_of(&map, level);
            let stride = (texels.len() / 100).max(1);
            let side = map.face_size() >> level;
            let _ = side;
            let (mut worst, mut sum, mut n) = (0.0_f32, 0.0_f32, 0);
            for (normal, got) in texels.iter().step_by(stride) {
                let want = one_integrated(&source, *normal, roughness * roughness);
                let off = (got[0] - want).abs();
                worst = worst.max(off);
                sum += off;
                n += 1;
            }
            println!("  level {level} worst {worst} mean {}", sum / n as f32);
        }
    }
}

fn one_integrated(source: &CubeLevel, normal: [f32; 3], alpha: f32) -> f32 {
    let (mut sum, mut total) = (0.0, 0.0);
    for (index, radiance) in source.texels().iter().enumerate() {
        let n_dot_l = dot(normal, texel_direction(source.face(), index));
        if n_dot_l > 0.0 {
            let weight = ggx(f32::midpoint(1.0, n_dot_l), alpha * alpha)
                * n_dot_l
                * texel_solid_angle(source.face(), index);
            sum += radiance[0] * weight;
            total += weight;
        }
    }
    sum / total
}
