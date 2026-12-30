//! A text filled with gradients through the painter (ADR-0509 §5): the segments it is recorded
//! into, and what the replay keeps for it from one frame to the next.

use super::{clip_frames::Stage, *};
use crate::{
    record::{
        batches::GRADIENT_STOPS_PER_SEGMENT, budget::RecordingBudget, command_ir::DrawItem,
        effects::GradientStop,
    },
    resources::memory::{MemoryClass, MemoryHolder},
    tests::support::shaped_paragraph,
};
use flui_foundation::{
    geometry::{Point, RRect},
    memory::MemoryPressureLevel,
};
use flui_painting::{
    FontCollection, ShapedParagraph,
    paint::Clip,
    styling::{Color, LinearGradient},
    typography::{TextSpan, TextStyle},
};

const SIZE: (u32, u32) = (200, 56);

/// The stops one gradient of [`words`] takes of its segment's table: its two, and its header.
const STOPS_OF_ONE: usize = 4;

/// A word in the paragraph's colour and two in a gradient each.
fn words() -> Arc<ShapedParagraph> {
    let word = |word: &str, colors: [Color; 2]| {
        let gradient = LinearGradient::horizontal(colors);
        TextSpan::styled(word.to_owned(), TextStyle::new().with_gradient(gradient))
    };
    shaped_paragraph(
        &FontCollection::new(),
        TextSpan::styled("one ", TextStyle::new().with_font_size(28.0))
            .with_child(word("two ", [Color::RED, Color::BLUE]))
            .with_child(word("three", [Color::GREEN, Color::WHITE])),
    )
}

/// Draws `text` under a rounded clip that cuts its first and last letters.
fn draw(painter: &mut FramePainter, text: &Arc<ShapedParagraph>) {
    painter.save();
    let card = Rect::from_ltrb(8.0, 6.0, 150.0, 50.0);
    painter.clip_rrect(
        RRect::from_rect_elliptical(card, 20.0, 20.0),
        Clip::AntiAlias,
    );
    painter.draw_paragraph(text, Point::new(6.0, 8.0), Color::WHITE);
    painter.restore();
}

/// A paragraph whose segment has no room for a gradient goes on in the next one, clipped as it
/// was and with its gradients in that segment's own table, and shows what it shows in one.
#[test]
fn a_paragraph_goes_on_in_the_next_segment_where_its_stops_find_no_room() {
    let text = words();
    let shown = |room: Option<usize>| {
        let mut sealed = 0;
        let mut stage = Stage::new(SIZE);
        let frame = stage.next_frame(|painter| {
            if let Some(room) = room {
                let segment = &mut *painter.current_segment;
                segment.budget = RecordingBudget::new(usize::MAX, usize::MAX);
                let taken = GRADIENT_STOPS_PER_SEGMENT - room;
                let stops = vec![bytemuck::Zeroable::zeroed(); taken];
                let stops: &[GradientStop] = &stops;
                segment
                    .current_gradient_stops
                    .extend_from_slice(&mut segment.budget, stops);
            }
            draw(painter, &text);
            let segments = painter.draw_order.iter();
            sealed = segments
                .filter(|item| matches!(item, DrawItem::Segment(_)))
                .count();
        });
        (sealed, frame.expect("the frame draws").pixels)
    };
    let (sealed, whole) = shown(None);
    assert_eq!(sealed, 0, "an empty table has room for the paragraph");
    assert!(
        whole
            .as_chunks::<4>()
            .0
            .iter()
            .any(|[red, green, blue, _]| { *red > 200 && *green < 60 && *blue < 60 }),
        "the first gradient shows"
    );
    for (room, segments) in [
        (2 * STOPS_OF_ONE, 0),
        (2 * STOPS_OF_ONE - 1, 1),
        (STOPS_OF_ONE, 1),
        (STOPS_OF_ONE - 1, 1),
    ] {
        let (sealed, pixels) = shown(Some(room));
        assert_eq!(sealed, segments, "room for {room} stops");
        assert!(pixels == whole, "room for {room} stops: other pixels");
    }
}

/// The group a gradient text reads the atlas and the stops through is held for the next frame,
/// and goes with the pages of the atlas: it would keep them alive in the device.
///
/// Red-check: let go of the group before the smaller pages have their textures.
///
/// ```diff
/// src/painter/memory.rs
///      fn fit_glyph_pages(&mut self) {
/// +        self.replay
/// +            .gradient_stops
/// +            .release_glyph_pages_but(self.glyph_atlas.bindings());
///          if self.glyph_atlas.is_resized() {
/// @@
///          }
/// -        self.replay
/// -            .gradient_stops
/// -            .release_glyph_pages_but(self.glyph_atlas.bindings());
/// ```
#[test]
fn the_group_over_the_glyph_pages_goes_when_they_do() {
    let text = words();
    let mut stage = Stage::new(SIZE);
    let drawn = |stage: &mut Stage| {
        stage
            .next_frame(|painter| draw(painter, &text))
            .expect("the frame draws");
        assert!(
            stage.painter().replay.gradient_stops.holds_glyph_pages(),
            "the next frame reads the group this one made"
        );
    };
    drawn(&mut stage);
    // The stops stay: only the pages get smaller, as where the budget takes
    // the atlas's, and the textures follow in the memory pass.
    let painter = stage.painter();
    let after = painter.memory_mut().tick().next();
    let went = painter
        .glyph_atlas
        .evict_oldest(MemoryClass::Cache, after, u64::MAX);
    assert!(went.bytes > 0, "precondition");
    painter.memory_pass();
    let stops = &painter.replay.gradient_stops;
    assert!(stops.held_bytes() > 0, "the stops are held");
    assert!(!stops.holds_glyph_pages(), "over pages that are gone");

    drawn(&mut stage);
    let painter = stage.painter();
    painter.reclaim(MemoryPressureLevel::Critical);
    assert!(!painter.replay.gradient_stops.holds_glyph_pages());
}
