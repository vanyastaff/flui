//! A display list or an effect's entry that faults is taken back whole
//! (ADR-0463 §1): the painter after its scope is the painter before it, its
//! siblings record and charge, and nothing of it is drawn.

use flui_foundation::LayerFault;
use flui_foundation::geometry::{Matrix4, Offset, Point, Rect};
use flui_painting::{
    paint::{BlendMode, Image, ImageRepeat, Paint},
    styling::Color,
};

use super::{FramePainter, pixel_at, render_to_rgba, test_device_and_queue};
use crate::error::{ExternalTextureError, GeometryError};
use crate::layers::dispatcher::LayerDispatcher;
use crate::painter::{TransformScope, WalkScope};
use crate::record::budget::Charges;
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
/// too while the slot is open, and the latch holds the fault.
/// ```diff
/// src/record/budget.rs
///  missing_texture,
///  });
/// -return;
/// ```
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
        assert_eq!(
            scope.finish(painter, None).map(|fault| fault.kind),
            Some(LayerFault::Geometry)
        );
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
/// Red-check: skip `abandon_top` in the rewind and a layer stays open; skip the
/// state's rewind and the save stays.
/// ```diff
/// src/painter/chunk_scope.rs
/// -while self.compositor.depth() > entry.layers.depth {
/// +while false && self.compositor.depth() > entry.layers.depth {
/// ```
/// ```diff
/// src/painter/chunk_scope.rs
///  let _ = self.current_segment.budget.close_faults();
/// -self.state.rewind(&entry.state);
/// ```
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
        assert_eq!(
            scope.finish(painter, None).map(|fault| fault.kind),
            Some(LayerFault::External)
        );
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
/// Red-check: skip the search of the draw order in the rewind, and the segment
/// the scope began in is not open again after it.
/// ```diff
/// src/painter/chunk_scope.rs
/// -if let Some(at) = marked {
/// +if let Some(at) = marked.filter(|_| false) {
/// ```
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
        assert_eq!(
            scope.finish(painter, None).map(|fault| fault.kind),
            Some(LayerFault::Geometry)
        );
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

/// An effect's entry that records without a fault keeps what it opened for
/// its subtree, and the fault slot it opened on the segment its layer set
/// aside is closed, so a list in the subtree and one after the effect each
/// open their own.
///
/// Red-check: leave the saved segments' slots open in `finish` and the list
/// after the layer's restore opens a scope inside an open slot.
/// ```diff
/// src/painter/chunk_scope.rs
/// -let _ = saved.budget.close_faults();
/// +let _ = saved;
/// ```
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
/// Red-check: skip `close_list` in `finish` and the layer and the save stay
/// open.
/// ```diff
/// src/painter/chunk_scope.rs
/// -painter.close_list(&entry);
/// +if false { painter.close_list(&entry); }
/// ```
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

/// A pop without a push is an engine bug, which every build warns of and
/// ignores: never a restore of another scope's save (ADR-0463 §5).
///
/// Red-check: let `pop_transform` restore when the walk's stack holds no
/// transform, and the enclosing save goes.
/// ```diff
/// src/layers/dispatcher/state_stack.rs
///  self.painter.close_transform_layer(scope);
/// -}
/// +} else {
/// +self.painter.restore();
/// +}
/// ```
#[test]
fn a_pop_without_a_push_leaves_the_save_depth_unchanged() {
    let (device, queue) = test_device_and_queue();
    let _ = render_to_rgba(&device, &queue, SIZE, wgpu::Color::BLACK, |painter| {
        painter.save();
        painter.translate(Offset::new(8.0, 8.0));
        LayerDispatcher::new(painter).pop_transform();
        assert_eq!(painter.state.depth(), 1, "the enclosing save stays");
        assert_eq!(painter.close_walk_scope(|_| true), None);
        painter.restore();
    });
}

/// A list with more restores than saves restores nothing the walk opened
/// around it: its extra `restore` stops at the save depth and its extra
/// `restore_layer` at the layer depth where it began, so the walk's save and
/// layer stay for the sibling after it (ADR-0463 §1).
///
/// Red-check: drop `hold_floor` or `replace_floor` from `open_scope`, or the
/// floor check of `GpuStateStack::restore` or of `restore_layer`, and the walk's
/// save or layer closes inside the list.
/// ```diff
/// src/painter/chunk_scope.rs
/// -self.state.hold_floor(&state);
/// ```
/// ```diff
/// src/painter/chunk_scope.rs
/// -self.compositor.replace_floor(layers)
/// +self.compositor.floor()
/// ```
/// ```diff
/// src/record/state_stack.rs
/// -if self.saved.len() <= self.floor {
/// +if self.saved.is_empty() {
/// ```
/// ```diff
/// src/painter/layer/restore.rs
/// -if self.suppressed_layer_depth != 0 || self.compositor.depth() <= floor.depth {
/// +if self.suppressed_layer_depth != 0 || self.compositor.depth() == 0 {
/// ```
#[test]
fn a_list_with_extra_restores_keeps_the_walks_save_and_layer() {
    let (device, queue) = test_device_and_queue();
    let rgba = render_to_rgba(&device, &queue, SIZE, wgpu::Color::BLACK, |painter| {
        // The walk's own save, transform and layer around the list.
        painter.save();
        painter.translate(Offset::new(8.0, 8.0));
        painter.save_layer(None, &Paint::fill(Color::WHITE));
        let entry = depths(painter);
        let scope = painter.begin_list();
        painter.restore_layer();
        painter.restore();
        painter.restore();
        assert_eq!(depths(painter), entry, "the walk's save and layer stay");
        assert_eq!(scope.finish(painter, None), None);
        assert_eq!(depths(painter), entry);
        // Drawn inside the walk's transform: from (40, 40), and the blue box
        // at (8, 8) to (16, 16).
        sibling(painter);
        fill(painter, Rect::from_xywh(0.0, 0.0, 8.0, 8.0), Color::BLUE);
        painter.restore_layer();
        painter.restore();
    });
    assert_eq!(
        pixel_at(&rgba, SIZE, 10, 10),
        [0, 0, 255, 255],
        "translated"
    );
    assert_eq!(pixel_at(&rgba, SIZE, 60, 60), GREEN, "translated sibling");
    assert_eq!(pixel_at(&rgba, SIZE, 4, 4), BLACK);
}

/// A frame begun after a walk unwound with a scope open starts with none:
/// no walk scope is left on the stack and the fault slot is closed, so the
/// first list of the frame opens its own.
///
/// Red-check: drop `walk_scopes.clear()` from `reset_frame_state` and a walk
/// scope survives; drop its `close_faults` and the next list's scope opens
/// inside the old one.
/// ```diff
/// src/painter.rs
/// -self.walk_scopes.clear();
/// ```
/// ```diff
/// src/painter.rs
/// -let _ = self.current_segment.budget.close_faults();
/// ```
#[test]
fn a_frame_begun_after_an_unwound_scope_starts_with_none_open() {
    let (device, queue) = test_device_and_queue();
    let rgba = render_to_rgba(&device, &queue, SIZE, wgpu::Color::BLACK, |painter| {
        let scope = painter.begin_list();
        painter.open_walk_scope(WalkScope::Transform(TransformScope::Saved));
        // The walk unwound here: the scope ends without `finish`.
        drop(scope);
        painter.begin_frame_in_scope();
        assert_eq!(painter.walk_scope_depth(), 0, "no walk scope survives");
        // Opening a scope inside an open slot is a debug assertion's panic.
        sibling(painter);
    });
    assert_eq!(pixel_at(&rgba, SIZE, 48, 48), GREEN);
}

/// A list that faults after its layer's `restore_layer` sealed the segment
/// the list began in keeps what was drawn in that segment before the list:
/// the rewind takes the marked segment back from the draw order and
/// truncates it to the list's mark, not to nothing.
///
/// Red-check: drain the draw order from the entry without taking the marked
/// segment back, and the segment the list began in goes with it.
/// ```diff
/// src/painter/chunk_scope.rs
/// -if let Some(at) = marked {
/// +if let Some(at) = marked.filter(|_| false) {
/// ```
#[test]
fn content_before_a_list_survives_the_rewind_of_a_seal_its_layer_made() {
    let (device, queue) = test_device_and_queue();
    let rgba = render_to_rgba(&device, &queue, SIZE, wgpu::Color::BLACK, |painter| {
        fill(
            painter,
            Rect::from_xywh(0.0, 32.0, 16.0, 16.0),
            Color::GREEN,
        );
        let entry = depths(painter);
        let scope = painter.begin_list();
        painter.save_layer(
            None,
            &Paint::fill(Color::WHITE).with_blend_mode(BlendMode::Multiply),
        );
        fill(painter, Rect::from_xywh(0.0, 0.0, 24.0, 24.0), Color::RED);
        painter.restore_layer();
        assert!(
            painter.draw_order.len() > entry[3],
            "precondition: the layer's composite sealed the entry's segment"
        );
        painter
            .current_segment
            .budget
            .record_error(RecordError::Geometry(GeometryError::InvalidExtent));
        assert_eq!(
            scope.finish(painter, None).map(|fault| fault.kind),
            Some(LayerFault::Geometry)
        );
        assert_eq!(depths(painter), entry);
    });
    assert_eq!(pixel_at(&rgba, SIZE, 8, 40), GREEN, "drawn before the list");
    assert_eq!(pixel_at(&rgba, SIZE, 12, 12), BLACK, "the list is left out");
}

/// A list that faults after its layer sealed the segment it began in leaves
/// the runs before it as they were, those the segment draws together
/// included: two boxes with a picture between them, no two of which share a
/// pixel, and in the second row a box of the list's own that shares none
/// either.
///
/// Red-check: join the runs where a segment is sealed, and the rewind cuts runs
/// that are not the ones its mark counted.
/// ```diff
/// src/record/batches.rs
/// -let successor = self.pool.successor(self.segment.budget.clone());
/// +crate::record::run_order::RunOrder::default().join(self.segment);
/// +let successor = self.pool.successor(self.segment.budget.clone());
/// ```
#[test]
fn runs_drawn_together_come_back_apart_from_a_rewind() {
    let (device, queue) = test_device_and_queue();
    let picture = Image::from_rgba8(4, 4, [0, 0, 255, 255].repeat(16));
    for (row, inside) in [("nothing", None), ("a box", Some(Color::RED))] {
        let rgba = render_to_rgba(&device, &queue, SIZE, wgpu::Color::BLACK, |painter| {
            let at = |x: f64| Rect::from_xywh(x, 0.0, 8.0, 8.0);
            fill(painter, at(0.0), Color::GREEN);
            painter.draw_image(&picture, at(16.0), BlendMode::SrcOver);
            if inside.is_none() {
                fill(painter, at(32.0), Color::GREEN);
            }
            let scope = painter.begin_list();
            if let Some(color) = inside {
                fill(painter, at(32.0), color);
            }
            painter.save_layer(
                None,
                &Paint::fill(Color::WHITE).with_blend_mode(BlendMode::Multiply),
            );
            fill(painter, at(48.0), Color::RED);
            painter.restore_layer();
            painter
                .current_segment
                .budget
                .record_error(RecordError::Geometry(GeometryError::InvalidExtent));
            assert_eq!(
                scope.finish(painter, None).map(|fault| fault.kind),
                Some(LayerFault::Geometry)
            );
            sibling(painter);
        });
        let read = |x| pixel_at(&rgba, SIZE, x, 4);
        assert_eq!(read(4), GREEN, "{row} in the list: the first box");
        assert_eq!(read(20), [0, 0, 255, 255], "{row} in the list: the picture");
        let last = if inside.is_none() { GREEN } else { BLACK };
        assert_eq!(read(36), last, "{row} in the list: the last box");
        assert_eq!(read(52), BLACK, "{row} in the list: its layer");
        assert_eq!(pixel_at(&rgba, SIZE, 48, 48), GREEN, "{row}: its sibling");
    }
}

/// A fault raised inside a list's own layer reaches the list's scope through
/// the layer's `restore_layer`, and the whole list, the layer's composite
/// and what it drew after included, is left out.
///
/// Red-check: let `adopt_error_from` drop the child's held fault, and the
/// list closes as if it recorded and draws.
/// ```diff
/// src/record/budget.rs
/// -if let (FaultSlot::Open, FaultSlot::Held(fault)) = (&self.faults, &child.faults) {
/// +if let (FaultSlot::Open, FaultSlot::Held(fault)) = (&self.faults, &child.faults)
/// +&& false
/// +{
/// ```
#[test]
fn a_fault_inside_a_lists_layer_reaches_the_list_through_its_restore() {
    let (device, queue) = test_device_and_queue();
    let rgba = render_to_rgba(&device, &queue, SIZE, wgpu::Color::BLACK, |painter| {
        let entry = depths(painter);
        let scope = painter.begin_list();
        painter.save_layer(None, &Paint::fill(Color::WHITE));
        fill(painter, Rect::from_xywh(0.0, 0.0, 24.0, 24.0), Color::RED);
        painter
            .current_segment
            .budget
            .record_error(RecordError::External(ExternalTextureError::Unknown {
                id: 7,
            }));
        painter.restore_layer();
        fill(painter, Rect::from_xywh(0.0, 24.0, 24.0, 8.0), Color::RED);
        assert_eq!(
            scope.finish(painter, None).map(|fault| fault.kind),
            Some(LayerFault::External)
        );
        assert_eq!(depths(painter), entry);
        sibling(painter);
    });
    assert_eq!(pixel_at(&rgba, SIZE, 12, 12), BLACK);
    assert_eq!(pixel_at(&rgba, SIZE, 12, 28), BLACK);
    assert_eq!(pixel_at(&rgba, SIZE, 48, 48), GREEN);
}

/// The rewind gives back every charge the list made, those of a layer in it
/// included, here of an image under a mode the blender mixes with none: the
/// budget is where it was, but for the capacity the entry's segment grew,
/// which its arenas keep.
///
/// Red-check: give back only what truncating the entry's segment releases,
/// and the elements of the layer stay charged.
/// ```diff
/// src/record/budget.rs
/// -self.used_bytes = to.bytes;
/// -self.used_elements = to.elements;
/// +let _ = to;
/// ```
#[test]
fn a_rewind_gives_back_what_a_layer_in_the_list_charged() {
    let (device, queue) = test_device_and_queue();
    let _ = render_to_rgba(&device, &queue, SIZE, wgpu::Color::BLACK, |painter| {
        let before = painter.current_segment.budget.charges();
        let capacity = painter.current_segment.charged_footprint().0;
        let scope = painter.begin_list();
        let image = Image::from_rgba8(4, 4, vec![255; 64]);
        let overlay = Paint::fill(Color::WHITE).with_blend_mode(BlendMode::Overlay);
        painter.draw_image_region(
            &image,
            Rect::from_xywh(0.0, 0.0, 4.0, 4.0),
            Rect::from_xywh(0.0, 0.0, 16.0, 16.0),
            None,
            ImageRepeat::NoRepeat,
            None,
            Some(&overlay),
        );
        assert!(
            painter.current_segment.budget.used_elements() > before.elements,
            "precondition: the image charged"
        );
        painter
            .current_segment
            .budget
            .record_error(RecordError::External(ExternalTextureError::Unknown {
                id: 7,
            }));
        assert_eq!(
            scope.finish(painter, None).map(|fault| fault.kind),
            Some(LayerFault::External)
        );
        let kept = painter.current_segment.charged_footprint().0;
        assert_eq!(
            painter.current_segment.budget.charges(),
            Charges {
                bytes: before.bytes + kept - capacity,
                elements: before.elements,
            }
        );
    });
}

/// Where a list is left out is reported in the frame's device pixels: its
/// bounds mapped and cut by the clip where the transform maps them affinely
/// onto the frame, and the clip in force where the list stands in other
/// pixels (a projective group's before its warp, a mesh surface's own) or
/// under a projective transform, which no corner bound holds.
///
/// Red-check: map the bounds through the transform in force under a projective
/// transform, inside a projective group or inside a mesh surface, and each
/// answers a rect of other pixels.
/// ```diff
/// src/painter/chunk_scope.rs
/// -.filter(|_| projective.is_none() && !super::layer::is_projective(&ctm))
/// +.filter(|_| projective.is_none())
/// ```
/// ```diff
/// src/painter/chunk_scope.rs
/// -.filter(|_| projective.is_none() && !super::layer::is_projective(&ctm))
/// +.filter(|_| !super::layer::is_projective(&ctm))
/// ```
/// ```diff
/// src/painter/chunk_scope.rs
/// -Some((state, compositor, size)) => frame_bounds(state, compositor, size, None),
/// +Some((state, compositor, size)) => frame_bounds(state, compositor, size, local),
/// ```
#[test]
fn left_out_bounds_are_in_the_frames_pixels_where_a_list_stands_in_others() {
    use flui_layer::{MeshSurfaceLayer, TransformLayer, TransformMotion};
    use flui_painting::scene3d::MeshSurfaceId;

    let (device, queue) = test_device_and_queue();
    let _ = render_to_rgba(&device, &queue, SIZE, wgpu::Color::BLACK, |painter| {
        let local = Some(Rect::from_xywh(0.0, 0.0, 4.0, 4.0));
        let pixels = |l, t, r, b| Rect::from_min_max(Point::new(l, t), Point::new(r, b));
        let clip = pixels(8, 8, 40, 40);
        painter.save();
        painter.clip_rect(
            Rect::from_xywh(8.0, 8.0, 32.0, 32.0),
            flui_painting::paint::Clip::HardEdge,
        );
        painter.translate(Offset::new(10.0, 10.0));
        assert_eq!(
            painter.left_out_bounds(local),
            pixels(10, 10, 14, 14),
            "affine"
        );
        assert_eq!(painter.left_out_bounds(None), clip, "extent unknown");

        let mut camera = Matrix4::identity();
        camera.m[11] = -1.0 / 100.0;
        let turn = camera * Matrix4::rotation_y(0.5);
        let group = painter.open_transform_layer(&TransformLayer::at_rest(turn));
        assert_eq!(group, TransformScope::Projected, "precondition");
        assert_eq!(painter.left_out_bounds(local), clip, "projective group");
        painter.close_transform_layer(group);

        painter.save();
        painter.state.concat(&turn, TransformMotion::AtRest);
        assert_eq!(painter.left_out_bounds(local), clip, "projective transform");
        painter.restore();

        let surface = MeshSurfaceLayer::new(
            MeshSurfaceId::mint(),
            Rect::from_xywh(0.0, 0.0, 16.0, 16.0),
            Rect::from_xywh(0.0, 0.0, 16.0, 16.0),
        );
        assert!(painter.begin_mesh_surface(&surface), "precondition");
        assert_eq!(painter.left_out_bounds(local), clip, "mesh surface");
        painter.end_mesh_surface();
        painter.restore();
    });
}

/// A rewound `ChunkScope` lets the tile of glyphs go that only its list read
/// in the frame, and holds the one an earlier sibling read (ADR-0463 §1).
///
/// Red-check: drop `self.glyph_atlas.release_scope()` in `rewind_to`, and the
/// first rewound list's tile stays the frame's.
/// ```diff
/// src/painter/chunk_scope.rs
/// -self.glyph_atlas.release_scope();
/// ```
#[test]
fn a_rewound_chunk_releases_the_tiles_it_alone_read() {
    use flui_painting::FontCollection;
    use flui_painting::testing::colrv1_gradient_font;
    use flui_painting::typography::{TextSpan, TextStyle};

    let (device, queue) = test_device_and_queue();
    let fonts = FontCollection::new();
    fonts
        .register_font(colrv1_gradient_font())
        .expect("generated test font registers");
    let style = TextStyle::new()
        .with_font_size(24.0)
        .with_font_family("ColrTest");
    let kept =
        crate::tests::support::shaped_paragraph(&fonts, TextSpan::styled("A", style.clone()));
    let faulted = crate::tests::support::shaped_paragraph(&fonts, TextSpan::styled("B", style));

    let _ = render_to_rgba(&device, &queue, SIZE, wgpu::Color::BLACK, |painter| {
        // (row, the list fails, whether its glyphs' tile is the frame's after)
        for (row, fails, held) in [
            ("a rewound list alone", true, false),
            ("a list that is drawn", false, true),
            ("a rewound list after it", true, true),
        ] {
            let scope = painter.begin_list();
            if !fails {
                painter.draw_paragraph(&kept, Point::new(0.0, 0.0), Color::WHITE);
            }
            painter.draw_paragraph(&faulted, Point::new(24.0, 0.0), Color::WHITE);
            let keys = painter.glyph_atlas.placed_keys();
            assert!(!keys.is_empty(), "{row}: precondition: a glyph placed");
            let is_held = |painter: &FramePainter| {
                keys.iter()
                    .all(|key| painter.glyph_atlas.is_pinned_this_frame(*key))
            };
            assert!(is_held(painter), "{row}: held while the scope is open");
            if fails {
                painter
                    .current_segment
                    .budget
                    .record_error(RecordError::Geometry(GeometryError::InvalidRadius));
            }
            assert_eq!(
                scope.finish(painter, None).map(|fault| fault.kind),
                fails.then_some(LayerFault::Geometry),
                "{row}"
            );
            assert_eq!(is_held(painter), held, "{row}: once it is finished");
        }
    });
}
