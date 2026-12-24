//! A path in a gradient through the painter (ADR-0521 §1): the segments it is recorded into.

use super::clip_frames::Stage;
use crate::record::{
    batches::GRADIENT_STOPS_PER_SEGMENT, budget::RecordingBudget, command_ir::DrawItem,
    effects::GradientStop,
};
use flui_foundation::geometry::{Offset, Point, Rect};
use flui_painting::{
    paint::{Paint, Path, Shader, TileMode},
    styling::Color,
};

/// The stops the path takes of its segment's table: its two, and its header.
const STOPS_OF_ONE: usize = 4;

/// A path whose segment has no room for its stops seals it, and shows in the next one what it
/// shows in the first, as tiles still.
#[test]
fn a_path_goes_on_in_the_next_segment_where_its_stops_find_no_room() {
    let mut wedge = Path::new();
    wedge.move_to(Point::new(4.0, 4.0));
    wedge.line_to(Point::new(58.0, 12.0));
    wedge.line_to(Point::new(20.0, 59.0));
    wedge.close();
    let paint = Paint::fill(Color::WHITE).with_shader(Shader::linear_gradient(
        Offset::new(4.0, 4.0),
        Offset::new(58.0, 59.0),
        [Color::RED, Color::BLUE],
        TileMode::Clamp,
    ));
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
            painter.draw_path(&wedge, &paint);
            let segments = painter.draw_order.iter();
            sealed = segments
                .filter(|item| matches!(item, DrawItem::Segment(_)))
                .count();
        });
        let frame = frame.expect("the frame draws");
        assert_eq!(frame.work.multisample_passes, 0, "room for {room} stops");
        (sealed, frame.pixels)
    };
    let (sealed, whole) = shown(GRADIENT_STOPS_PER_SEGMENT);
    assert_eq!(sealed, 0, "an empty table has room for the path");
    assert!(whole.as_chunks::<4>().0.iter().any(|pixel| pixel[0] > 200));
    for (room, segments) in [(STOPS_OF_ONE, 0), (STOPS_OF_ONE - 1, 1), (0, 1)] {
        let (sealed, pixels) = shown(room);
        assert_eq!(sealed, segments, "room for {room} stops");
        assert!(pixels == whole, "room for {room} stops: other pixels");
    }
}
