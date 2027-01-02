//! The areas of a mesh against their definition: a pixel whose centre is in one has all of the colour,
//! and one outside has what its distance to the edge leaves; and what a mesh costs the frames after
//! the first.

use flui_foundation::{MemoryHolderKind, geometry::Matrix4};
use flui_painting::{AreaMesh, styling::Color};

use super::{
    line_mesh_readback::{distance, first_difference},
    path_tiles_readback::{Bench, SIZE},
};
use crate::resources::memory::{DrawTick, MemoryClass, MemoryHolder as _};

type Ring = Vec<[f32; 2]>;

fn mesh(areas: &[Vec<Ring>]) -> AreaMesh {
    let mut builder = AreaMesh::builder();
    for rings in areas {
        builder.area(rings).expect("an area that is cut");
    }
    builder.finish()
}

/// A ring of `corners` around `(x, y)`, whose distance from it goes from `near` to `far` and back.
fn star([x, y]: [f32; 2], [near, far]: [f32; 2], corners: u16) -> Ring {
    (0..corners)
        .map(|at| {
            let turn = 0.3 + f32::from(at) / f32::from(corners) * std::f32::consts::TAU;
            let radius = if at % 2 == 0 { near } else { far };
            [x + radius * turn.cos(), y + radius * turn.sin()]
        })
        .collect()
}

/// Whether `(x, y)` is in what `rings` go around an odd number of times, under `map`.
fn is_inside(rings: &[Ring], map: &Matrix4, x: f64, y: f64) -> bool {
    let place = |[x, y]: [f32; 2]| {
        glam::DMat4::from_cols_array(&map.m) * glam::dvec4(f64::from(x), f64::from(y), 0.0, 1.0)
    };
    let crossed = rings.iter().flat_map(|ring| {
        let ends = ring.iter().zip(ring.iter().cycle().skip(1));
        ends.map(|(&a, &b)| (place(a), place(b)))
    });
    let to_the_right = crossed
        .filter(|(a, b)| (a.y > y) != (b.y > y) && x < a.x + (y - a.y) * (b.x - a.x) / (b.y - a.y));
    to_the_right.count() % 2 == 1
}

/// Holes, bays and points of a star, turned, mirrored and stretched.
///
/// Red-check: smooth the edge to both sides, and an area is half a pixel larger than it is.
/// ```diff
/// src/record/command_ir/shader_fills.rs
/// -            half_width: 0.0,
/// +            half_width: 0.5,
/// ```
///
/// Red-check: leave the edge as the triangles have it.
/// ```diff
/// src/record/batches/line_meshes.rs
///              ShaderFillGeometry::Area(place),
/// -            ShaderFillGeometry::Lines(place),
/// ```
#[test]
fn an_area_is_full_inside_and_smooth_past_its_edge() {
    let Some(mut bench) = Bench::new("area mesh") else {
        return;
    };
    let areas = [
        vec![vec![
            [12.3, 20.8],
            [110.7, 31.2],
            [96.0, 99.4],
            [30.1, 77.7],
        ]],
        vec![
            star([64.0, 64.0], [30.0, 58.0], 18),
            star([50.0, 64.0], [4.0, 9.0], 8),
            star([78.0, 60.0], [8.0, 8.0], 6),
        ],
    ];
    let around = |by: Matrix4| {
        Matrix4::translation(64.0, 64.0, 0.0) * by * Matrix4::translation(-64.0, -64.0, 0.0)
    };
    let maps = [
        Matrix4::IDENTITY,
        around(Matrix4::rotation_z(0.6) * Matrix4::scaling(0.8, 0.8, 1.0)),
        around(Matrix4::scaling(-0.9, 0.5, 1.0)),
    ];
    for rings in &areas {
        let drawn = mesh(std::slice::from_ref(rings));
        for map in &maps {
            let (_, pixels) = bench.frame(|painter| {
                painter.save();
                painter.transform(map);
                painter.draw_area_mesh(&drawn, Color::WHITE);
                painter.restore();
            });
            let mut full = 0;
            for (at, pixel) in pixels.iter().enumerate() {
                let (x, y) = (at % SIZE as usize, at / SIZE as usize);
                let (x, y) = (x as f64 + 0.5, y as f64 + 0.5);
                let away = rings
                    .iter()
                    .map(|ring| distance(&[&ring[..], &ring[..1]].concat(), map, x, y))
                    .fold(f64::MAX, f64::min);
                let alpha = f64::from(pixel[3]);
                if away < 0.01 {
                    // Which side the centre is on is the rasterizer's to say.
                    assert!(alpha >= 125.0, "{alpha} on the edge at {x}, {y}");
                } else if is_inside(rings, map, x, y) {
                    full += 1;
                    assert_eq!(pixel[3], 255, "inside at {x}, {y}");
                } else {
                    let expected = 255.0 * (0.5 - away).max(0.0);
                    // Two edges that meet at a point both reach the pixels near it.
                    let off = (alpha - expected).abs();
                    assert!(off <= 1.3, "{alpha} for {expected} at {x}, {y}");
                }
            }
            assert!(full > 1000, "{full} pixels inside");
        }
    }
}

/// The points and the triangles are sent once, whatever the frames after ask for, and are sent again
/// after an eviction.
///
/// Red-check: a mesh that goes leaves its triangles behind.
/// ```diff
/// src/record/line_cache.rs
/// -        if let Some(triangles) = mesh_upload.triangles {
/// +        if let Some(triangles) = mesh_upload.triangles.filter(|_| false) {
/// ```
#[test]
fn an_area_goes_to_the_gpu_once() {
    let Some(mut bench) = Bench::new("resident area mesh") else {
        return;
    };
    let houses: Vec<_> = (0..1500_u16)
        .map(|house| {
            let (x, y) = (f32::from(house % 40) * 3.0, f32::from(house / 40) * 3.0);
            vec![vec![[x, y], [x + 2.0, y], [x + 2.0, y + 2.0], [x, y + 2.0]]]
        })
        .collect();
    let houses = mesh(&houses);
    let mut frame = |color: Color, scale: f32| {
        let (work, pixels) = bench.frame(|painter| {
            painter.save();
            painter.scale(scale, scale);
            painter.draw_area_mesh(&houses, color);
            painter.restore();
        });
        let memory = bench.painter.memory_snapshot();
        let held = memory.holder(MemoryHolderKind::LineMeshes);
        (work.uploaded_bytes, held, pixels)
    };
    let bytes = houses.size_bytes() as u64;
    let (first, held, drawn) = frame(Color::WHITE, 1.0);
    assert!(
        first >= bytes && first < bytes + 4096,
        "{first} of {bytes} bytes"
    );
    assert!(held >= bytes);
    let (later, still_held, _) = frame(Color::RED, 1.7);
    assert!(later < 4096, "{later} bytes for another colour and scale");
    assert_eq!(still_held, held);

    let cache = &mut bench.painter.batcher.line_cache;
    let _ = cache.evict_oldest(MemoryClass::Cache, DrawTick::from_count(u64::MAX), u64::MAX);
    let left = bench
        .painter
        .memory_snapshot()
        .holder(MemoryHolderKind::LineMeshes);
    assert_eq!(left, 0, "nothing stays of a mesh that went");
    let (_, pixels) = bench.frame(|painter| painter.draw_area_mesh(&houses, Color::WHITE));
    assert_eq!(first_difference(&pixels, &drawn), None);
}
