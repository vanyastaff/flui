//! A display list or an effect's entry that faults is taken back whole
//! (ADR-0463 §1): the painter after its scope is the painter before it, its
//! siblings record and charge, and nothing of it is drawn.

use flui_foundation::LayerFault;
use flui_foundation::geometry::{Offset, Rect};
use flui_painting::{paint::Paint, styling::Color};

use super::{FramePainter, pixel_at, render_to_rgba, test_device_and_queue};
use crate::error::{ExternalTextureError, GeometryError};
use crate::record::command_ir::RecordError;

const SIZE: u32 = 64;
const GREEN: [u8; 4] = [0, 255, 0, 255];
const BLACK: [u8; 4] = [0, 0, 0, 255];

fn fill(painter: &mut FramePainter, rect: Rect<f64>, color: Color) {
    painter.draw_rect(rect, &Paint::fill(color).with_anti_alias(false));
}

/// A green box over the frame's bottom-right quarter, in a list of its own.
fn sibling(painter: &mut FramePainter) {
    let scope = painter.begin_list();
    fill(
        painter,
        Rect::from_xywh(32.0, 32.0, 32.0, 32.0),
        Color::GREEN,
    );
    assert_eq!(scope.finish(painter, None), None, "the sibling records");
}

/// What a scope must give back: the depths of every stack it can grow.
fn depths(painter: &FramePainter) -> [usize; 5] {
    [
        painter.state.depth(),
        painter.compositor.depth(),
        painter.suppressed_layer_depth,
        painter.draw_order.len(),
        painter.walk_scope_depth(),
    ]
}

/// The scope's fault never reaches the budget's latch, whose first failure
/// refuses every later charge; the charges of what the rewind truncated go
/// back, and the next sibling records and charges.
///
/// Red-check: let `RecordingBudget::record_error` latch a layer-local error
/// while the slot is open, and the sibling records nothing.
#[test]
fn a_chunk_left_out_does_not_latch_the_budget_so_the_next_sibling_charges() {
    let (device, queue) = test_device_and_queue();
    let rgba = render_to_rgba(&device, &queue, SIZE, wgpu::Color::BLACK, |painter| {
        let before = painter.current_segment.budget.used_elements();
        let entry = depths(painter);
        let scope = painter.begin_list();
        fill(painter, Rect::from_xywh(0.0, 0.0, 32.0, 32.0), Color::RED);
        assert!(
            painter.current_segment.budget.used_elements() > before,
            "precondition: the list charged"
        );
        painter
            .current_segment
            .budget
            .record_error(RecordError::Geometry(GeometryError::InvalidExtent));
        assert!(painter.scope_faulted(), "the fault is the scope's");
        assert_eq!(scope.finish(painter, None), Some(LayerFault::Geometry));
        assert!(
            painter.current_segment.budget.error().is_none(),
            "the latch never held the fault"
        );
        assert_eq!(
            painter.current_segment.budget.used_elements(),
            before,
            "the truncated arenas gave their charges back"
        );
        assert_eq!(
            depths(painter),
            entry,
            "the painter is where the list began"
        );
        sibling(painter);
        assert!(
            painter.current_segment.budget.used_elements() > before,
            "the next sibling charged"
        );
    });
    assert_eq!(
        pixel_at(&rgba, SIZE, 16, 16),
        BLACK,
        "the faulted list is left out"
    );
    assert_eq!(pixel_at(&rgba, SIZE, 48, 48), GREEN, "its sibling draws");
}

/// A fault after the list opened a save, a transform and a compositor
/// layer closes the layer without compositing it and restores the save, so
/// the sibling draws untransformed into its parent's target.
///
/// Red-check: skip `abandon_top` in the rewind and the frame ends with a
/// layer open; skip the state's rewind and the sibling draws translated.
#[test]
fn a_fault_after_a_save_layer_takes_the_layer_back() {
    let (device, queue) = test_device_and_queue();
    let rgba = render_to_rgba(&device, &queue, SIZE, wgpu::Color::BLACK, |painter| {
        let entry = depths(painter);
        let scope = painter.begin_list();
        painter.save();
        painter.translate(Offset::new(8.0, 8.0));
        painter.save_layer(None, &Paint::fill(Color::WHITE));
        fill(painter, Rect::from_xywh(0.0, 0.0, 24.0, 24.0), Color::RED);
        assert_eq!(
            painter.compositor.depth(),
            1,
            "precondition: the layer is open"
        );
        painter
            .current_segment
            .budget
            .record_error(RecordError::External(ExternalTextureError::Unknown {
                id: 7,
            }));
        assert_eq!(scope.finish(painter, None), Some(LayerFault::External));
        assert_eq!(depths(painter), entry, "the layer and the save are closed");
        sibling(painter);
    });
    assert_eq!(pixel_at(&rgba, SIZE, 16, 16), BLACK);
    assert_eq!(pixel_at(&rgba, SIZE, 33, 33), GREEN, "untranslated");
    assert_eq!(pixel_at(&rgba, SIZE, 48, 48), GREEN);
}

/// A list that sealed the segment its scope began in (a full clip table, a
/// shader fill) and then faulted takes that segment back from the draw
/// order as the open one, truncated to its mark.
///
/// Red-check: skip the search of the draw order in the rewind and the red
/// box sealed before the fault draws.
#[test]
fn a_fault_after_a_seal_takes_the_marked_segment_back() {
    let (device, queue) = test_device_and_queue();
    let rgba = render_to_rgba(&device, &queue, SIZE, wgpu::Color::BLACK, |painter| {
        let entry = depths(painter);
        let scope = painter.begin_list();
        fill(painter, Rect::from_xywh(0.0, 0.0, 24.0, 24.0), Color::RED);
        painter.finish_current_segment();
        assert!(
            painter.draw_order.len() > entry[3],
            "precondition: the list sealed its segment"
        );
        fill(painter, Rect::from_xywh(0.0, 24.0, 24.0, 8.0), Color::RED);
        painter
            .current_segment
            .budget
            .record_error(RecordError::Geometry(GeometryError::InvalidExtent));
        assert_eq!(scope.finish(painter, None), Some(LayerFault::Geometry));
        assert_eq!(depths(painter), entry, "the draw order is as it was");
        sibling(painter);
    });
    assert_eq!(
        pixel_at(&rgba, SIZE, 12, 12),
        BLACK,
        "the sealed part goes too"
    );
    assert_eq!(pixel_at(&rgba, SIZE, 12, 28), BLACK);
    assert_eq!(pixel_at(&rgba, SIZE, 48, 48), GREEN);
}

/// A `ColorFilter` variant this engine has no lowering for refuses its
/// layer as an `ImageFilter` fault inside the effect's entry scope, which
/// opens nothing (ADR-0463 §2); the dispatcher's wildcard arm is the one
/// caller of the refusal it makes here, since no variant outside the arms
/// exists to send through it.
///
/// Red-check: open a layer for the unknown variant and leave the refusal
/// out, and the scope answers no fault.
#[test]
fn an_unknown_color_filter_variant_leaves_its_layer_out_with_a_named_kind() {
    let (device, queue) = test_device_and_queue();
    let rgba = render_to_rgba(&device, &queue, SIZE, wgpu::Color::BLACK, |painter| {
        let entry = depths(painter);
        let scope = painter.begin_effect_entry();
        painter.save();
        painter.reject_image_filter(RecordError::ImageFilter("unknown color filter variant"));
        assert_eq!(scope.finish(painter, None), Some(LayerFault::ImageFilter));
        assert_eq!(depths(painter), entry, "the entry's save is taken back");
        assert!(painter.current_segment.budget.error().is_none());
        sibling(painter);
    });
    assert_eq!(pixel_at(&rgba, SIZE, 48, 48), GREEN);
}

/// An effect's entry that records without a fault keeps what it opened for
/// its subtree, and the fault slot it opened on the segment its layer set
/// aside is closed, so a list in the subtree and one after the effect each
/// open their own.
///
/// Red-check: leave the saved segments' slots open in `finish` and the list
/// after the layer's restore opens a scope inside an open slot.
#[test]
fn an_entered_effect_keeps_its_layer_and_closes_its_slot() {
    let (device, queue) = test_device_and_queue();
    let rgba = render_to_rgba(&device, &queue, SIZE, wgpu::Color::BLACK, |painter| {
        let scope = painter.begin_effect_entry();
        painter.save_layer(None, &Paint::fill(Color::WHITE));
        assert_eq!(scope.finish(painter, None), None);
        assert_eq!(
            painter.compositor.depth(),
            1,
            "the layer stays for its subtree"
        );
        sibling(painter);
        painter.restore_layer();
        assert!(!painter.scope_faulted());
        sibling(painter);
    });
    assert_eq!(pixel_at(&rgba, SIZE, 48, 48), GREEN);
}

/// A list left unbalanced by its producer closes where it ends, as Skia
/// restores to its save count around a picture: the layer and the save it
/// left open are closed, and its siblings draw untransformed into the
/// parent's target.
///
/// Red-check: skip `close_list` in `finish` and the frame ends with a layer
/// and a save open.
#[test]
fn an_unbalanced_list_is_closed_by_its_scope() {
    let (device, queue) = test_device_and_queue();
    let rgba = render_to_rgba(&device, &queue, SIZE, wgpu::Color::BLACK, |painter| {
        let entry = depths(painter);
        let scope = painter.begin_list();
        painter.save();
        painter.translate(Offset::new(8.0, 8.0));
        painter.save_layer(None, &Paint::fill(Color::WHITE));
        fill(painter, Rect::from_xywh(0.0, 0.0, 8.0, 8.0), Color::RED);
        assert_eq!(scope.finish(painter, None), None);
        let mut closed = entry;
        // The layer's composite is one item of the parent's draw order.
        closed[3] = painter.draw_order.len();
        assert_eq!(depths(painter), closed, "the save and the layer are closed");
        sibling(painter);
    });
    assert_eq!(
        pixel_at(&rgba, SIZE, 12, 12),
        [255, 0, 0, 255],
        "the list drew"
    );
    assert_eq!(pixel_at(&rgba, SIZE, 33, 33), GREEN, "untranslated");
}

/// A pop without a push is an engine bug: in a release build it is ignored,
/// never a restore of another scope's save (ADR-0463 §5). A debug build
/// panics at it first, so this runs in a build without debug assertions.
#[cfg(not(debug_assertions))]
#[test]
fn a_pop_without_a_push_leaves_the_save_depth_unchanged() {
    let (device, queue) = test_device_and_queue();
    let _ = render_to_rgba(&device, &queue, SIZE, wgpu::Color::BLACK, |painter| {
        painter.save();
        painter.translate(Offset::new(8.0, 8.0));
        {
            let mut dispatcher = crate::layers::dispatcher::LayerDispatcher::new(painter);
            dispatcher.pop_transform();
        }
        assert_eq!(painter.state.depth(), 1, "the enclosing save stays");
        assert_eq!(painter.close_walk_scope(|_| true), None);
        painter.restore();
    });
}
