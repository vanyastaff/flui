//! Prints what a device draws of a far cut-out. For issue 5178, not to be merged.

use super::*;

fn sums(renderer: &crate::headless::HeadlessRenderer, image: Image, samples: u32) -> [f32; 3] {
    let material = PbrMaterial::from_color(Color::WHITE, 1.0)
        .base_color_image(image)
        .alpha_mode(AlphaMode::Cutout { cutoff: 0.5 });
    let sky = EnvironmentLight3d::new([0.6; 3], [0.6; 3], 1.0);
    let scene = unlit(front_orthographic())
        .with_environment(sky)
        .with_msaa_samples(samples)
        .with_instance(wall(material));
    let pixels = render_160x100(renderer, scene);
    let mut sums = [0.0; 3];
    for (x, y) in (0..100).flat_map(|y| (0..160).map(move |x| (x, y))) {
        let [red, green, blue, _] = pixel_at(&pixels, 160, x, y);
        for (sum, channel) in sums.iter_mut().zip([red, green, blue]) {
            *sum += f32::from(channel) / 16_000.0;
        }
    }
    sums
}

/// `quarters` of each square of two texels are there, so every level after the first is flat.
fn flat(quarters: u32, times: u32, [leaf, gap]: [[u8; 4]; 2]) -> (u32, u32, Vec<u8>) {
    let [width, height] = [FRAME.0 * times, FRAME.1 * times];
    let texels = (0..height).flat_map(|y| (0..width).map(move |x| (x, y)));
    let texels = texels.flat_map(|(x, y)| {
        if (x % 2) + 2 * (y % 2) < quarters {
            leaf
        } else {
            gap
        }
    });
    (width, height, texels.collect())
}

#[test]
fn zz_probe() {
    let renderer = crate::tests::support::renderer_or_skip().expect("a device");
    println!("area of leaves: share cutoff times | 4 samples, 1 sample");
    for (cutoff, alphas) in [(0.5, [200, 100]), (0.9, [255, 200])] {
        for share in [0.1, 0.3, 0.7] {
            for times in [1.0, 2.0, 3.0, 4.0, 6.0, 8.0, 16.0] {
                let image = dark_leaves(share, times, alphas);
                let [four, one] = [4, 1].map(|samples| {
                    area(&renderer, cutout(image.clone(), cutoff, [GLOW; 3]), samples)
                });
                println!("{share} {cutoff} {times} | {four:.4} {one:.4}");
            }
        }
    }
    println!("turned leaves: share cutoff | 4 samples, 1 sample");
    for (cutoff, alphas) in [(0.5, [200, 100]), (0.9, [255, 200])] {
        for share in [0.1, 0.3, 0.7] {
            let image = dark_leaves(share, 1.0, alphas);
            let mut turned = wall(cutout(image, cutoff, [GLOW; 3]));
            turned.transform = Matrix4::rotation_x(75.5_f64.to_radians());
            let [four, one] = [4, 1].map(|samples| {
                let scene = unlit(front_orthographic())
                    .with_msaa_samples(samples)
                    .with_instance(turned.clone());
                let pixels = render_160x100(&renderer, scene);
                let rows = (42..58).map(|y| shares(&pixels, y)[8..152].iter().sum::<f32>());
                rows.sum::<f32>() / (16.0 * 144.0)
            });
            println!("{share} {cutoff} | {four:.4} {one:.4}");
        }
    }
    println!("flat levels: quarters times | area at 4, at 1 | a square of 4x4 pixels at 4 samples");
    for quarters in 1..4 {
        for times in [4, 8] {
            let (width, height, texels) = flat(quarters, times, [[0, 0, 0, 200], [0, 0, 0, 100]]);
            let image = Image::from_rgba8(width, height, texels);
            let material = cutout(image, 0.5, [GLOW; 3]);
            let [four, one] = [4, 1].map(|samples| area(&renderer, material.clone(), samples));
            let scene = unlit(front_orthographic())
                .with_msaa_samples(4)
                .with_instance(wall(material));
            let pixels = render_160x100(&renderer, scene);
            let square: Vec<_> = (40..44)
                .map(|y| shares(&pixels, y)[40..44].to_vec())
                .collect();
            println!("{quarters} {times} | {four:.4} {one:.4} | {square:.2?}");
        }
    }
    println!("colour: image times format | red green blue at 4 | at 1");
    let texels = [[255, 0, 0, 200], [0, 255, 0, 100]];
    for times in [1_u32, 2, 3, 4, 6, 8] {
        for (what, (width, height, bytes)) in [
            ("leaves", leaves(0.5, f64::from(times), texels)),
            ("flat", flat(2, times, texels)),
        ] {
            for image in [
                Image::from_rgba8(width, height, bytes.clone()),
                half_float_image(width, height, &bytes),
            ] {
                let pixels = image.pixels();
                let [four, one] = [4, 1].map(|samples| sums(&renderer, image.clone(), samples));
                println!("{what} {times} {pixels:?} | {four:.1?} | {one:.1?}");
            }
        }
    }
}

/// Variants of how the shader learns the size of the texture: 0 as it is, 1 of a named level, 2 through
/// signed numbers, 3 a constant, 4 from the vertex stage, 5 shows the size over 1000 and half of `past`,
/// 6 shows the steps of the coordinates.
#[test]
fn zz_variants() {
    let texels = [[255, 0, 0, 200], [0, 255, 0, 100]];
    for variant in 0..7 {
        crate::device::shader::PROBE.store(variant, std::sync::atomic::Ordering::SeqCst);
        let renderer = crate::tests::support::renderer_or_skip().expect("a device");
        for quarters in 1..4 {
            let (width, height, dark) = flat(quarters, 4, [[0, 0, 0, 200], [0, 0, 0, 100]]);
            let material = cutout(Image::from_rgba8(width, height, dark), 0.5, [GLOW; 3]);
            let [four, one] = [4, 1].map(|samples| area(&renderer, material.clone(), samples));
            println!("variant {variant} quarters {quarters} | {four:.4} {one:.4}");
        }
        let (width, height, bytes) = flat(2, 4, texels);
        let (wide, high, round) = leaves(0.5, 4.0, texels);
        for (what, image) in [
            ("flat 8", Image::from_rgba8(width, height, bytes.clone())),
            ("flat 16", half_float_image(width, height, &bytes)),
            ("leaves 8", Image::from_rgba8(wide, high, round)),
        ] {
            let [four, one] = [4, 1].map(|samples| sums(&renderer, image.clone(), samples));
            println!("variant {variant} {what} | {four:.1?} | {one:.1?}");
        }
    }
    crate::device::shader::PROBE.store(0, std::sync::atomic::Ordering::SeqCst);
}
