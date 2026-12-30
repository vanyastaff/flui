//! What a rounded clip layer keeps of its shape, and what keeping it asks of the heap.

use flui_foundation::geometry::{Offset, RRect, RSuperellipse, Radius, Rect};
use flui_foundation::testing::heap::HeapCounts;
use flui_layer::{ClipRRectLayer, ClipSuperellipseLayer, Effect, LayerClip};
use flui_painting::paint::Clip;

fn card() -> Rect {
    Rect::from_xywh(4.0, 6.0, 120.0, 40.0)
}

/// Shapes that are not four round corners of one radius: an oval corner, one corner of each that
/// differs, and only the last axis read differing.
fn cornered() -> [RRect; 6] {
    let r = Radius::circular(8.0);
    let other = Radius::circular(3.0);
    let of = |tl, tr, br, bl| RRect::from_rect_and_corners(card(), tl, tr, br, bl);
    [
        RRect::from_rect_elliptical(card(), 8.0, 5.0),
        of(other, r, r, r),
        of(r, other, r, r),
        of(r, r, other, r),
        of(r, r, r, other),
        of(r, r, r, Radius::elliptical(8.0, 5.0)),
    ]
}

#[test]
fn the_clip_of_a_card_asks_the_heap_for_nothing() {
    let shape = RRect::from_rect_circular(card(), 8.0);
    let (heap, effects) = HeapCounts::during(|| {
        let clip = Effect::from(ClipRRectLayer::new(shape, Clip::AntiAlias));
        let squircle = Effect::from(ClipSuperellipseLayer::new(
            RSuperellipse::from_rect_circular(card(), 8.0),
            Clip::AntiAlias,
        ));
        (clip.clone(), clip, squircle)
    });
    assert_eq!(heap, HeapCounts::default());
    drop(effects);
}

#[test]
fn a_clip_gives_back_the_shape_it_was_made_of() {
    let round = [0.0, 8.0].map(|radius| RRect::from_rect_circular(card(), radius));
    let by = Offset::new(-3.0, 9.5);
    for shape in round.into_iter().chain(cornered()) {
        let clip = LayerClip::from(shape);
        assert_eq!(clip.at_rest(), shape);
        assert_eq!(clip.bounds(), card());
        assert_eq!(
            clip.translate_offset(by).at_rest(),
            shape.translate_offset(by)
        );

        let squircle = RSuperellipse::from_rect_and_corners(
            shape.rect,
            shape.top_left,
            shape.top_right,
            shape.bottom_right,
            shape.bottom_left,
        );
        let clip = LayerClip::from(squircle);
        assert_eq!(clip.at_rest(), squircle);
        assert_eq!(
            clip.translate_offset(by).at_rest(),
            squircle.translate_offset(by)
        );
    }
}
