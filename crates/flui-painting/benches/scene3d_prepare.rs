//! What a 3D scene's parts cost to prepare, once each, before a frame shows them: an environment
//! map filtered from a panorama 256 to 4096 pixels wide (ADR-0569 §1), and a sphere of 4,096
//! and of 65,536 triangles with the tree its rays are met by. An application that prepares them with
//! a page pays this in the frame that opens it. Run with
//! `cargo bench -p flui-painting --bench scene3d_prepare`.

use std::hint::black_box;

use criterion::{BenchmarkId, Criterion, criterion_group, criterion_main};
use flui_painting::paint::Image;
use flui_painting::scene3d::{EnvironmentMap, Mesh3d};

/// A dim room with a bright window, in which no two pixels of a row are alike.
fn panorama(width: u32) -> Image {
    let height = width / 2;
    let mut pixels = Vec::with_capacity((width * height * 4) as usize);
    for row in 0..height {
        for column in 0..width {
            let window = column > width / 2 && (height / 4..height / 2).contains(&row);
            let shade = if window {
                250
            } else {
                (row * 90 / height) as u8
            };
            pixels.extend([shade, shade / 2 + (column % 7) as u8, shade / 3, 255]);
        }
    }
    Image::from_rgba8(width, height, pixels)
}

fn environment_map(criterion: &mut Criterion) {
    let mut group = criterion.benchmark_group("environment_map");
    group.sample_size(10);
    for width in [256_u32, 512, 1024, 4096] {
        let image = panorama(width);
        group.bench_function(BenchmarkId::from_parameter(width), |bencher| {
            bencher.iter(|| EnvironmentMap::try_from_equirect(black_box(&image)));
        });
    }
    group.finish();
}

fn sphere(criterion: &mut Criterion) {
    let mut group = criterion.benchmark_group("sphere");
    group.sample_size(20);
    for (across, down) in [(64, 32), (256, 128)] {
        group.bench_function(BenchmarkId::from_parameter(2 * across * down), |bencher| {
            bencher.iter(|| Mesh3d::uv_sphere(black_box(0.6), across, down));
        });
    }
    group.finish();
}

criterion_group!(benches, environment_map, sphere);
criterion_main!(benches);
