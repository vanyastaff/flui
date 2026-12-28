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
    // What shows no picture emits no scene, whose passes would draw nothing.
    assert_eq!(painter.draw_order.is_empty(), scales.is_empty());
    scales
}

/// Five cards of one list, one of them outside the view: the list is recorded
/// once, at the density of the nearest card. One that rests on the device's grid,
/// one of its own size and one outside alone tell a shared recording from a lost
/// one.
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
        card(32.0, at(0.0, -30.0)),
        card(32.0, at(0.0, 300.0)),
        card(32.0, at(-8.0, 0.0) * Matrix4::rotation_y(0.5)),
        card(32.0, at(0.0, -90.0)),
        card(32.0, at(400.0, 0.0)),
    ];
    assert_eq!(record(shared.clone()), [2.0]);
    let mut resting = shared.clone();
    resting.push(card(32.0, at(0.0, 0.0)));
    assert_eq!(record(resting), [2.0, 1.0]);
    let mut two_sizes = shared;
    two_sizes.push(card(16.0, at(0.0, 0.0)));
    assert_eq!(record(two_sizes), [2.0, 1.0]);
    assert_eq!(record(vec![card(32.0, at(400.0, 0.0))]), [0.0; 0]);
}

/// A card far off shows all of a picture and one at the camera a small part of
/// it: under one bound the near one would lose its density to the far one, so
/// each has a recording. A picture that holds a scene is recorded once all the
/// same, or a picture nested in itself would double at each depth.
#[test]
fn a_far_card_takes_nothing_from_a_near_one() {
    let leaf = Arc::new(Canvas::new().finish());
    let scene = {
        let card = Card3d::try_from_picture(Arc::clone(&leaf), 8.0, 8.0, Matrix4::IDENTITY)
            .expect("a shallow picture");
        let mut canvas = Canvas::new();
        canvas.draw_card_scene3d(
            Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
            CardScene3d::new().with_card(card),
        );
        Arc::new(canvas.finish())
    };
    let record = |list: &Arc<flui_painting::DisplayList>, distances: &[f64]| {
        let group = distances.iter().fold(CardScene3d::new(), |group, &z| {
            let at = Matrix4::translation(0.0, 0.0, z);
            group.with_card(
                Card3d::try_from_picture(Arc::clone(list), 160.0, 128.0, at)
                    .expect("a shallow picture"),
            )
        });
        recorded(&SpatialPlacement::CardScene3d(Arc::new(group)))
    };
    // 600 / (600 - z): shown at 6 times and at a third.
    for (distances, near) in [([500.0, -1200.0], 0), ([-1200.0, 500.0], 1)] {
        let scales = record(&leaf, &distances);
        assert_eq!(scales.len(), 2, "{scales:?}");
        let (near, far) = (scales[near], scales[1 - near]);
        assert!((6.0..7.2).contains(&near), "{near}");
        assert!((0.33..0.4).contains(&far), "{far}");
    }
    // However they alternate, two windows serve them all.
    let alternating = [500.0, -1200.0, 500.0, -1200.0, 500.0];
    assert_eq!(record(&leaf, &alternating).len(), 2);
    assert_eq!(record(&scene, &[500.0, -1200.0]), [1.0]);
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
