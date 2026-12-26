//! What a scene records of the pictures its cards and materials hold
//! (ADR-0543 §4).

use std::sync::Arc;

use flui_foundation::geometry::Matrix4;
use flui_painting::{
    Canvas, SpatialPlacement,
    scene3d::{Camera3d, Card3d, CardScene3d, Mesh3d, MeshInstance3d, PbrMaterial, Scene3d},
    styling::Color,
};

use super::*;

/// Records `placement` in a box of 64 × 64, and answers the x axis of the map
/// each picture was recorded under.
fn recorded(placement: &SpatialPlacement) -> Vec<f64> {
    let (device, queue) = crate::tests::support::noop_device_and_queue();
    let mut painter =
        FramePainter::with_shared_device(device, queue, wgpu::TextureFormat::Rgba8Unorm, (64, 64));
    let mut scales = Vec::new();
    crate::painter::scene3d::record_spatial_draw(
        &mut painter,
        Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
        placement,
        |painter, _| scales.push(painter.current_transform_matrix().m[0]),
    );
    scales
}

/// Five cards of one list, one of them outside the view: the list is recorded
/// once, at the density of the nearest card. A card of its own size, and a card
/// outside alone, tell a shared recording from a lost one.
#[test]
fn cards_of_one_list_record_it_once() {
    let list = Arc::new(Canvas::new().finish());
    let card = |width: f64, transform: Matrix4| {
        Card3d::try_from_picture(Arc::clone(&list), width, 32.0, transform)
            .expect("a shallow picture")
    };
    let record = |cards: Vec<Card3d>| {
        let group = cards
            .into_iter()
            .fold(CardScene3d::new(), CardScene3d::with_card);
        recorded(&SpatialPlacement::CardScene3d(Arc::new(group)))
    };
    let at = |x: f64, z: f64| Matrix4::translation(x, 0.0, z);
    let shared = vec![
        card(32.0, at(0.0, 0.0)),
        card(32.0, at(8.0, 300.0)),
        card(32.0, at(-8.0, 0.0) * Matrix4::rotation_y(0.5)),
        card(32.0, at(0.0, -90.0)),
        card(32.0, at(400.0, 0.0)),
    ];
    assert_eq!(record(shared.clone()), [2.0]);
    let mut two_sizes = shared;
    two_sizes.push(card(16.0, at(0.0, 0.0)));
    assert_eq!(record(two_sizes), [2.0, 1.0]);
    assert!(record(vec![card(32.0, at(400.0, 0.0))]).is_empty());
}

/// A material's live picture wider than a texture may be is recorded under the
/// scale that fits it, so none of it is cut off.
#[test]
fn a_live_picture_past_the_limit_is_recorded_whole() {
    let scale = |width: u32| {
        let material = PbrMaterial::from_color(Color::WHITE, 0.5)
            .try_live_2d_surface(
                Arc::new(Canvas::new().finish()),
                width,
                16,
                Color::TRANSPARENT,
            )
            .expect("a shallow picture");
        let scene = Scene3d::new(Camera3d::ui_perspective(64.0, 600.0)).with_instance(
            MeshInstance3d::new(Mesh3d::quad(1.0, 1.0), material, Matrix4::IDENTITY),
        );
        recorded(&SpatialPlacement::Scene3d(Arc::new(scene)))
    };
    assert_eq!(scale(2048), [1.0]);
    assert_eq!(scale(8192), [0.5]);
}
