//! A gradient over a grid of points through the painter (ADR-0571): the segments it is recorded into,
//! and what the most of it costs.

use super::clip_frames::Stage;
use crate::record::{
    batches::GRADIENT_STOPS_PER_SEGMENT,
    budget::RecordingBudget,
    command_ir::{DrawItem, ShaderFillPaint},
    effects::GradientStop,
};
use flui_foundation::geometry::{Point, Rect};
use flui_painting::{
    paint::Paint,
    styling::{Color, MeshGradient},
};

fn mesh() -> MeshGradient {
    let row = [Color::RED, Color::GREEN, Color::BLUE];
    MeshGradient::try_even(3, [row; 3].as_flattened().to_vec())
        .expect("three rows of three colours")
        .with_point_at(1, 1, Point::new(0.3, 0.6))
}

/// A gradient whose points find no room among the stops of a segment seals it, and shows in the next
/// one what it shows in the first.
#[test]
fn a_mesh_goes_on_in_the_next_segment_where_its_points_find_no_room() {
    const STOPS: usize = 9 * 3;
    let shown = |room: usize| {
        let mut sealed = 0;
        let mut stage = Stage::new((64, 64));
        let frame = stage.next_frame(|painter| {
            let corner = Rect::from_ltrb(60.0, 60.0, 64.0, 64.0);
            painter.draw_rect(corner, &Paint::fill(Color::GREEN));
            let segment = &mut *painter.current_segment;
            segment.budget = RecordingBudget::new(usize::MAX, usize::MAX);
            let taken = GRADIENT_STOPS_PER_SEGMENT - room;
            let stops: Vec<GradientStop> = vec![bytemuck::Zeroable::zeroed(); taken];
            segment
                .current_gradient_stops
                .extend_from_slice(&mut segment.budget, &stops);
            let over = Rect::from_ltrb(4.0, 4.0, 56.0, 56.0);
            painter.draw_mesh_gradient(&mesh(), over, &Paint::fill(Color::WHITE));
            let segments = painter.draw_order.iter();
            sealed = segments
                .filter(|item| matches!(item, DrawItem::Segment(_)))
                .count();
        });
        (sealed, frame.expect("the frame draws").pixels)
    };
    let (sealed, whole) = shown(GRADIENT_STOPS_PER_SEGMENT);
    assert_eq!(sealed, 0, "an empty table has room for the points");
    assert!(whole.as_chunks::<4>().0.iter().any(|pixel| pixel[0] > 200));
    for (room, segments) in [(STOPS, 0), (STOPS - 1, 1), (0, 1)] {
        let (sealed, pixels) = shown(room);
        assert_eq!(sealed, segments, "room for {room} stops");
        assert!(pixels == whole, "room for {room} stops: other pixels");
    }
}

/// The steps along a side of each patch of `mesh` over a box of `size`, and the vertices of its draw.
fn steps_and_vertices(mesh: &MeshGradient, size: (f64, f64)) -> (u32, u32) {
    let mut taken = (0, 0);
    let mut stage = Stage::new((64, 64));
    let frame = stage.next_frame(|painter| {
        let over = Rect::from_xywh(0.0, 0.0, size.0, size.1);
        painter.draw_mesh_gradient(mesh, over, &Paint::fill(Color::WHITE));
        let fill = &painter.current_segment.shader_fills[0];
        let ShaderFillPaint::Patches(patches) = &fill.paint else {
            panic!("not the fill of a mesh: {:?}", fill.paint);
        };
        taken = (patches.steps, patches.vertices() * patches.count());
    });
    frame.expect("the frame draws");
    taken
}

/// The vertices of a draw are bounded, however many patches it has and however far one of them
/// bends; a small mesh takes the steps it wants.
#[test]
fn a_mesh_of_many_patches_takes_fewer_steps() {
    let vertices = |mesh: &MeshGradient, over: f64| steps_and_vertices(mesh, (over, over)).1;
    let striped = (0..64 * 64).map(|at| [Color::BLACK, Color::WHITE][(at + at / 64) % 2]);
    let many = MeshGradient::try_even(64, striped)
        .expect("64 rows of 64 colours")
        .with_point_at(1, 1, Point::new(0.9, 0.9));
    let taken = vertices(&many, 4000.0);
    assert!((1 << 19..=1 << 20).contains(&taken), "{taken} vertices");
    let few = vertices(&mesh(), 64.0);
    assert!((100..10_000).contains(&few), "{few} vertices");
}

/// A mesh whose points no `f32` holds is an error of the frame, and not a picture of something else.
#[test]
fn a_mesh_at_no_place_is_refused() {
    let mut stage = Stage::new((64, 64));
    let _ = stage.next_frame(|painter| {
        let over = Rect::from_ltrb(0.0, 0.0, 1e39, 1e39);
        painter.draw_mesh_gradient(&mesh(), over, &Paint::fill(Color::WHITE));
        assert!(painter.current_segment.recording_result().is_err());
        assert!(painter.current_segment.shader_fills.is_empty());
    });
}

/// A mesh over a box without area takes no room among the stops.
#[test]
fn a_mesh_over_nothing_records_nothing() {
    let mut stage = Stage::new((64, 64));
    let frame = stage.next_frame(|painter| {
        for over in [(0.0, 20.0), (20.0, 0.0), (0.0, 0.0)] {
            let over = Rect::from_xywh(4.0, 4.0, over.0, over.1);
            painter.draw_mesh_gradient(&mesh(), over, &Paint::fill(Color::WHITE));
        }
        assert_eq!(painter.current_segment.current_gradient_stops.len(), 0);
        assert!(painter.current_segment.shader_fills.is_empty());
    });
    frame.expect("the frame draws");
}

/// Over a whole page the colours decide how finely a mesh is cut: its inner points are placed as well
/// as the colour can show, and an outer side takes more steps only where it bends.
#[test]
fn a_page_of_a_mesh_is_cut_as_finely_as_its_colors_show() {
    let page = (1920.0, 1080.0);
    let colors = [
        Color::rgb(48, 25, 120),
        Color::rgb(240, 110, 150),
        Color::rgb(90, 180, 250),
        Color::rgb(250, 220, 120),
    ];
    let even = MeshGradient::try_even(4, (0..16).map(|n| colors[(n * 7 + n / 4) % 4]))
        .expect("four rows of four colours");
    let steps = |mesh: &MeshGradient| steps_and_vertices(mesh, page).0;
    // The places of an even grid ask for nothing.
    let by_colors = steps(&even);
    assert!((24..=36).contains(&by_colors), "{by_colors} steps");

    let moved = (even.with_point_at(1, 1, Point::new(0.43, 0.23))).with_point_at(
        2,
        2,
        Point::new(0.56, 0.76),
    );
    assert!(steps(&moved) <= by_colors + 4, "{} steps", steps(&moved));
    let bent = moved.with_point_at(1, 0, Point::new(0.33, 0.45));
    assert!(steps(&bent) > by_colors + 8, "{} steps", steps(&bent));

    // The encoding is steepest beside black, so a dark mesh is cut by what it shows, not by its light.
    let dark = [Color::BLACK, Color::rgb(48, 48, 48)];
    let dark = MeshGradient::try_even(4, (0..16).map(|n| dark[(n + n / 4) % 2])).expect("a grid");
    assert!((12..=24).contains(&steps(&dark)), "{} steps", steps(&dark));
}
