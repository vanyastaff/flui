//! Opaque pictures side by side under a matrix that turns and scales them, as the tiles of a map
//! are drawn (ADR-0613 §4): no pixel between two of them shows what lies under.

use flui_foundation::geometry::{Matrix4, Offset, Rect};
use flui_layer::{Layer, LayerTree, PictureLayer, Scene, TransformLayer};
use flui_painting::{
    Canvas,
    paint::{FilterQuality, Image, Paint},
    styling::Color,
};

/// The surface, in pixels, with the corner four pictures share near its middle.
const SIDE: u32 = 96;
/// A picture, in points.
const TILE: f64 = 512.0;
/// How far a picture reaches over the two drawn after it, in points: what `flui-map` lets it.
const REACH: f64 = 1.0 / 64.0;

const GREEN: [u8; 4] = [0, 255, 0, 255];

/// Four green pictures round `corner` over red, under `turned`.
fn scene(turned: TransformLayer, corner: (f64, f64), reach: f64) -> Scene {
    let mut ground = Canvas::new();
    let all = f64::from(SIDE);
    ground.draw_rect(
        Rect::from_xywh(0.0, 0.0, all, all),
        &Paint::fill(Color::RED),
    );
    let mut tree = LayerTree::new(Layer::from(PictureLayer::new(ground.finish())));

    let image = Image::from_rgba8(4, 4, GREEN.repeat(16));
    let paint = Paint::fill(Color::WHITE)
        .with_anti_alias(false)
        .with_filter_quality(FilterQuality::Low);
    let mut tiles = Canvas::new();
    for (column, row) in [(-1.0, -1.0), (0.0, -1.0), (-1.0, 0.0), (0.0, 0.0)] {
        let (left, top) = (corner.0 + column * TILE, corner.1 + row * TILE);
        tiles.draw_image_region(
            image.clone(),
            Rect::from_xywh(0.0, 0.0, 4.0, 4.0),
            Rect::from_ltrb(left, top, left + TILE + reach, top + TILE + reach),
            Some(&paint),
        );
    }
    let layer = tree.push_child(tree.root(), Layer::from(turned));
    tree.push_child(layer, Layer::from(PictureLayer::new(tiles.finish())));
    Scene::new(tree)
}

/// At 64 sizes from 2.8 to 5.7 pixels a point, each turned 16 ways, at rest and on the move, no
/// pixel is red. A picture begins thousands of pixels before the edge it shares, so what is lost of
/// its far side in `f32` is as much as it gets on a dense display.
///
/// Red-check: without the reach there are pixels between them.
///
/// ```diff
/// src/tests/tile_seam_readback.rs
/// -const REACH: f64 = 1.0 / 64.0;
/// +const REACH: f64 = 0.0;
/// ```
#[test]
fn no_pixel_between_two_opaque_tiles_shows_the_ground() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    // The numbers of a list count from a tile 64 at most away.
    let corner = (40.0 * TILE, 13.0 * TILE);
    let mut holes = [0; 2];
    for size in 0..64 {
        let scale = (f64::from(size) / 64.0 + 1.5).exp2();
        for turn in 0..16 {
            let turned = Matrix4::rotation_z((f64::from(turn) * 22.7).to_radians())
                * Matrix4::scaling(scale, scale, 1.0);
            let (x, y) = turned.transform_point(corner.0, corner.1);
            // The corner lies at a place of its own among the pixels each time.
            let middle = f64::from(SIDE) / 2.0;
            let shift = Offset::new(
                middle + f64::from(size) / 64.0 - x,
                middle + f64::from(turn) / 16.0 - y,
            );
            let matrix = Matrix4::translation(shift.dx, shift.dy, 0.0) * turned;
            for layer in [TransformLayer::at_rest, TransformLayer::moving] {
                for (reach, holes) in [0.0, REACH].into_iter().zip(&mut holes) {
                    let pixels = renderer
                        .render_scene(&scene(layer(matrix), corner, reach), (SIDE, SIDE))
                        .expect("the scene renders");
                    *holes += pixels
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .filter(|pixel| **pixel != GREEN)
                        .count();
                }
            }
        }
    }
    let [without, with] = holes;
    assert_eq!(with, 0, "without the reach there are {without}");
    // Where a card rounds is its own affair: Apple's leaves no hole here without the reach (issue 5398).
    if renderer.adapter_info().device_type == wgpu::DeviceType::Cpu {
        assert!(without > 0, "the pictures tell nothing of a hole");
    }
}
