//! The scope a display list or an effect layer's entry records in
//! (ADR-0463 §1): a fault of its own is caught in the scope's slot, and the
//! painter goes back to where the scope began, so the rest of the scene
//! draws as if it were not there.
//!
//! The entry a scope takes is every arena a recording grows: the open
//! segment's [`SegmentMark`], the draw order's length, the compositor's depth
//! and the layers it suppressed, the state stack's [`StateMark`] and the walk's
//! scopes. A list's scope also closes what the list left open, so a list its
//! producer left unbalanced cannot move or swallow its siblings.

use flui_foundation::LayerFault;
use flui_foundation::geometry::{Point, Rect};

use super::{FramePainter, RecordTarget};
use crate::pixel_space::RootRect;
use crate::record::budget::{Charges, ScopeFault};
use crate::record::cache::{ChunkOrigin, RecordingKey, SegmentMark};
use crate::record::command_ir::{DrawItem, DrawSegment};
use crate::record::compositor::{LayerCompositor, LayerFloor};
use crate::record::pixel_shift::PixelOrigin;
use crate::record::{clip_slot::ClipSlot, state_stack::StateMark};

/// What [`FramePainter::begin_chunk`] did with a chunk.
#[expect(
    clippy::large_enum_variant,
    reason = "a short-lived per-frame value dominated by one variant; boxing it would add an allocation on the frame path"
)]
pub(crate) enum ChunkStart {
    /// Its kept recording was spliced into the segment: nothing to record.
    Replayed,
    /// Its commands are to be recorded inside the scope.
    Record(ChunkScope),
}

/// What a scope records: a display list, whose scope closes what it left
/// open, or an effect layer's entry, whose scope keeps what it opened for the
/// subtree under it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ScopeEnd {
    /// A list: the state after it is the state before it.
    Closed,
    /// An effect's entry: what it opened stays open until the walk's exit.
    Entered,
}

/// Where a scope began.
struct ScopeEntry {
    mark: SegmentMark,
    /// The segment open at the entry, compared by address only: a seal moves
    /// it into the draw order, and a rewind takes it back from there.
    segment: *const DrawSegment,
    items: usize,
    layers: LayerFloor,
    /// The floor the scope replaced, given back when it ends.
    floor: LayerFloor,
    state: StateMark,
    walk_scopes: usize,
    /// The budget's charges at the entry, which a rewind gives back to.
    charges: Charges,
    /// The capacity bytes the open segment's arenas had charged at the
    /// entry: a rewind charges what they keep then in its place.
    capacity: usize,
    /// The draws that had read an image's levels in place of its tiles by then.
    stand_ins: u64,
}

/// What a chunk kept for the recording cache records under.
struct Capture {
    key: RecordingKey,
    clip: ClipSlot,
    origin: PixelOrigin,
}

/// A display list or an effect's entry being recorded. Its only exit is
/// [`Self::finish`]; a scope a panic dropped is cleared when the next frame
/// begins.
#[must_use = "a scope ends only through `finish`, which rewinds a fault"]
pub(crate) struct ChunkScope {
    entry: ScopeEntry,
    end: ScopeEnd,
    capture: Option<Capture>,
    /// A fault the recording answered rather than recorded: an effect's
    /// entry that returned its error.
    refused: Option<ScopeFault>,
}

impl ChunkScope {
    /// Notes a fault of the layer's own that the entry returned.
    pub(crate) fn refuse(&mut self, kind: LayerFault) {
        self.refused.get_or_insert(ScopeFault {
            kind,
            missing_texture: None,
        });
    }

    /// Ends the scope. Without a fault, a list's scope closes the layers and
    /// saves its list left open and a chunk kept for the cache is captured,
    /// filed under `origin`. With one, the painter goes back to the entry:
    /// the compositor layers the scope opened close without compositing,
    /// the draw order and the open segment's arenas are truncated (a segment
    /// a seal moved into the draw order taken back), the state, the walk's
    /// scopes and the suppressed layers are as they were, and the budget has
    /// its charges for what was truncated back. Answers the fault.
    pub(crate) fn finish(
        self,
        painter: &mut FramePainter,
        origin: Option<ChunkOrigin<'_>>,
    ) -> Option<ScopeFault> {
        let Self {
            entry,
            end,
            capture,
            refused,
        } = self;
        if end == ScopeEnd::Closed
            && refused.is_none()
            && !painter.current_segment.budget.has_fault()
        {
            painter.close_list(&entry);
        }
        // A fault raised while the list's layers closed is still the list's.
        let fault = painter.current_segment.budget.close_faults().or(refused);
        for saved in painter.compositor.saved_segments_above(entry.layers.depth) {
            let _ = saved.budget.close_faults();
        }
        if let Some(fault) = fault {
            painter.rewind_to(&entry);
            return Some(fault);
        }
        if end == ScopeEnd::Closed {
            let _ = painter.compositor.replace_floor(entry.floor);
        }
        painter.glyph_atlas.commit_scope();
        match capture {
            Some(capture) => painter.keep_recording(&entry, &capture, origin),
            None => painter.capture_window = None,
        }
        None
    }
}

impl FramePainter {
    /// Opens `chunk` at the current state: splices its kept recording when
    /// one matches, `policy` allows it and every glyph and image it names is
    /// still placed at the generation it drew (ADR-0461 §3), and otherwise
    /// answers the scope its commands record in, which captures the recording
    /// for the cache when the chunk can be kept at all: no external texture, no native view, a
    /// finite planar transform in range, a live resource epoch, and a key drawn
    /// on enough frames to be admitted ([`Admission`]), outside a mesh surface,
    /// whose subtree records anew each time it is walked, and a layer that moves a mesh, whose
    /// subtree shows otherwise at each tick with the same commands. The scissor and SDF
    /// clip it is entered under are not in the key: a recording takes the
    /// entry's at the splice (ADR-0306 §2). One that left out text past its
    /// window is made again where such text can show (ADR-0562), and one with a
    /// stroke that asked how its clip cuts pixels under a clip that cuts them
    /// otherwise.
    ///
    /// [`Admission`]: crate::record::cache::Admission
    pub(crate) fn begin_chunk(
        &mut self,
        chunk: &flui_layer::Chunk,
        policy: crate::record::cache::CachePolicy,
    ) -> ChunkStart {
        use crate::record::cache::{
            Admission, AmbientKey, CachePolicy, CachedRecording, CaptureWindow, RasterKey,
        };
        self.capture_window = None;
        if policy == CachePolicy::Bypass
            || !chunk.textures().is_empty()
            || chunk.draws_a_native_view()
            || self.suppressed_layer_depth != 0
            || self.mesh_surfaces.is_recording()
            || self.moving_mesh().is_some()
        {
            return self.record_settled(None);
        }
        let ctm = self.state.ctm();
        let (Some(epoch), Some((raster, origin))) =
            (self.recording_cache.epoch(), RasterKey::from_ctm(&ctm))
        else {
            return self.record_settled(None);
        };
        let key = RecordingKey {
            content: chunk.version(),
            raster,
            ambient: AmbientKey::new(self.size, self.stripes.is_some()),
            epoch,
        };
        let shown = self.shown_pixels();
        // Whether the chunk is captured now, whatever its admission says.
        let mut again = false;
        let kept = match self.recording_cache.kept(&key, shown, origin) {
            CachedRecording::Here(recording) => Some(recording),
            CachedRecording::Nothing => None,
            // It stands at two places of this frame further apart than a window:
            // the recording stays the first one's.
            CachedRecording::Elsewhere { drawn: true } => return self.record_settled(None),
            // It scrolled out of its window, and is drawn frame after frame.
            CachedRecording::Elsewhere { drawn: false } => {
                self.recording_cache.remove(&key);
                again = true;
                None
            }
        };
        if let Some(recording) = kept {
            // Its glyphs, images and resident path meshes stay placed for the
            // rest of the frame, as drawing them would keep them; one evicted
            // or placed again since means a miss, and the recording is made
            // again (ADR-0461 §3, ADR-0466 §2). So is one with a stroke that
            // took its depth step, or none, by how the clip cut pixels, where
            // the clip here cuts them otherwise (ADR-0481 §1).
            if recording.stands_under(self.state.clip_chain_ref())
                && self.glyph_atlas.retain(recording.glyph_placements())
                && self
                    .resources
                    .texture_cache_mut()
                    .retain(recording.image_placements())
                && self.batcher.path_cache.retain(recording.path_placements())
                && self.batcher.line_cache.retain(recording.line_placements())
            {
                let active_clip = self.state.active_clip();
                let clip_full =
                    !active_clip.is_none() && !self.current_segment.clip_table.has_room_for(1);
                let stops_full = recording.gradient_stop_count() > 0
                    && self
                        .current_segment
                        .current_gradient_stops
                        .len()
                        .saturating_add(recording.gradient_stop_count())
                        > crate::record::batches::GRADIENT_STOPS_PER_SEGMENT;
                if clip_full || stops_full {
                    // `recording` borrows the cache, so the target is built
                    // from the fields it names rather than by `Self::recording`.
                    RecordTarget {
                        segment: &mut self.current_segment,
                        order: &mut self.draw_order,
                        pool: &mut self.segment_pool,
                        ramps: &mut self.ramps,
                        blends: self.blends,
                    }
                    .seal();
                }
                let chain = self.state.clip_chain();
                self.current_segment.splice(
                    recording,
                    &crate::record::cache::SpliceAmbient {
                        scissor: self.state.current_scissor(),
                        shown,
                        clip: active_clip,
                        chain: &chain,
                        origin,
                    },
                    &mut self.splice_glyph_counts,
                );
                return ChunkStart::Replayed;
            }
            self.recording_cache.remove(&key);
        }
        if !again && self.recording_cache.admission(key) == Admission::RecordOnly {
            return self.record_settled(None);
        }
        self.capture_window = Some(CaptureWindow::around(self.size, shown));
        let capture = Capture {
            key,
            clip: self.state.active_clip(),
            origin,
        };
        self.record_settled(Some(capture))
    }

    /// Opens the scope a chunk's commands record in, under its transform settled on the lattice
    /// its key holds ([`Ctm::settled`]): a chunk no recording is kept of draws as the replay of
    /// one that is. The scope's end gives back the transform it was entered with.
    ///
    /// The memory budget is held here, before the chunk makes an entry of its own: a chunk replayed
    /// makes none, and what the last one recorded made is held by the draw's own pass.
    ///
    /// [`Ctm::settled`]: crate::record::ctm::Ctm::settled
    fn record_settled(&mut self, capture: Option<Capture>) -> ChunkStart {
        self.hold_budget();
        if capture.is_some() {
            let _ = self.state.take_clip_opened();
            let _ = self.state.take_cut_asked();
            self.glyph_atlas.log_slots();
        }
        let scope = self.open_scope(ScopeEnd::Closed, capture);
        self.state.set_ctm(self.state.ctm().settled());
        ChunkStart::Record(scope)
    }

    /// Opens the scope a picture layer's list records in: never kept.
    pub(crate) fn begin_list(&mut self) -> ChunkScope {
        self.capture_window = None;
        self.hold_budget();
        self.open_scope(ScopeEnd::Closed, None)
    }

    /// Opens the scope an effect layer's entry records in: refused, it opens
    /// nothing and the walk skips its subtree (ADR-0463 §2).
    pub(crate) fn begin_effect_entry(&mut self) -> ChunkScope {
        self.open_scope(ScopeEnd::Entered, None)
    }

    /// Whether the open scope has faulted, so its list records nothing more.
    pub(crate) fn scope_faulted(&self) -> bool {
        self.current_segment.budget.has_fault()
    }

    fn open_scope(&mut self, end: ScopeEnd, capture: Option<Capture>) -> ChunkScope {
        let state = self.state.mark();
        let layers = LayerFloor {
            depth: self.compositor.depth(),
            suppressed: self.suppressed_layer_depth,
        };
        let floor = match end {
            // A list may close nothing that was open where it began.
            ScopeEnd::Closed => {
                self.state.hold_floor(&state);
                self.compositor.replace_floor(layers)
            }
            ScopeEnd::Entered => self.compositor.floor(),
        };
        self.current_segment.budget.open_faults();
        self.glyph_atlas.begin_scope();
        ChunkScope {
            entry: ScopeEntry {
                mark: self.current_segment.mark(),
                segment: std::ptr::from_ref::<DrawSegment>(&*self.current_segment),
                items: self.draw_order.len(),
                layers,
                floor,
                state,
                walk_scopes: self.walk_scope_depth(),
                charges: self.current_segment.budget.charges(),
                capacity: self.current_segment.charged_footprint().0,
                stand_ins: self.resources.texture_cache().stand_ins(),
            },
            end,
            capture,
            refused: None,
        }
    }

    /// Closes what a list left open, innermost layer first, and returns the
    /// state to the one it was entered with, as Skia restores to its save
    /// count around a picture's playback.
    fn close_list(&mut self, entry: &ScopeEntry) {
        let open_layers = |painter: &Self| {
            painter
                .suppressed_layer_depth
                .saturating_sub(entry.layers.suppressed)
                + painter
                    .compositor
                    .depth()
                    .saturating_sub(entry.layers.depth)
        };
        let mut open = open_layers(self);
        let unbalanced = open != 0 || self.state.depth() != entry.state.depth();
        // Each `restore_layer` above the floor closes one suppressed layer or
        // one compositor layer, so the count falls on every turn.
        while open != 0 {
            self.restore_layer();
            let left = open_layers(self);
            debug_assert!(left < open, "BUG: a restore above the floor closed nothing");
            if left >= open {
                break;
            }
            open = left;
        }
        self.state.rewind(&entry.state);
        if unbalanced {
            tracing::warn!(
                "a display list ended with a save or a layer open; closed where it ends"
            );
        }
    }

    /// Takes the painter back to `entry`: everything recorded since goes.
    fn rewind_to(&mut self, entry: &ScopeEntry) {
        // The layers the scope opened go without compositing, each giving
        // back the parent segment and draw order it saved.
        while self.compositor.depth() > entry.layers.depth {
            let Some(layer) = self.compositor.abandon_top() else {
                break;
            };
            let content = self.return_to(layer.parent);
            self.discard(content);
        }
        self.suppressed_layer_depth = entry.layers.suppressed;
        let _ = self.compositor.replace_floor(entry.floor);
        if self.draw_order.len() > entry.items {
            // A seal moved the entry's segment into the draw order: a full
            // clip table, a draw item of the scope's own.
            let marked = self.draw_order[entry.items..].iter().position(|item| {
                matches!(item, DrawItem::Segment(sealed)
                    if std::ptr::eq::<DrawSegment>(&raw const **sealed, entry.segment))
            });
            if let Some(at) = marked {
                let DrawItem::Segment(sealed) = self.draw_order.remove(entry.items + at) else {
                    unreachable!("BUG: the position found names a segment");
                };
                let mut marked = sealed.into_boxed();
                marked.budget.adopt_error_from(&self.current_segment.budget);
                let open = std::mem::replace(&mut self.current_segment, marked);
                self.segment_pool.park_segment(open);
            }
            self.segment_pool
                .recycle_draw_items(self.draw_order.drain(entry.items..));
        }
        debug_assert!(
            std::ptr::eq::<DrawSegment>(&raw const *self.current_segment, entry.segment),
            "BUG: the segment a scope began in is open again after its rewind"
        );
        self.current_segment.rewind(&entry.mark);
        // Every charge since the entry goes back, those of the layers in it
        // included (each hands its charges to the segment around it), but for the
        // capacity the entry's segment's arenas keep, grown or trimmed.
        let kept = self.current_segment.charged_footprint().0;
        self.current_segment.budget.set_charges(Charges {
            bytes: entry
                .charges
                .bytes
                .saturating_add(kept)
                .saturating_sub(entry.capacity),
            elements: entry.charges.elements,
        });
        let _ = self.current_segment.budget.close_faults();
        self.state.rewind(&entry.state);
        self.truncate_walk_scopes(entry.walk_scopes);
        self.capture_window = None;
        self.glyph_atlas.release_scope();
        drop(self.glyph_atlas.take_slot_log());
    }

    /// Keeps the recording `entry` began when it completed and stayed one
    /// fragment of the segment: no clip of its own, no draw item or layer, no
    /// refusal, every glyph and tile it asked for placed, and the painter's resources
    /// the same as a whole since it began. The recording holds the generation
    /// of each glyph and image it placed. `origin` is where the chunk was
    /// drawn, which files the recording under its slot and node.
    fn keep_recording(
        &mut self,
        entry: &ScopeEntry,
        capture: &Capture,
        origin: Option<ChunkOrigin<'_>>,
    ) {
        let window = self.capture_window.take();
        let glyph_placements = self.glyph_atlas.take_slot_log();
        let clip_opened = self.state.take_clip_opened();
        let cut_asked = self.state.take_cut_asked();
        let (Some(glyph_placements), Some(window)) = (glyph_placements, window) else {
            return;
        };
        if clip_opened
            || self.draw_order.len() != entry.items
            || self.compositor.depth() != entry.layers.depth
            || self.current_segment.recording_result().is_err()
            || self.resources.texture_cache().stand_ins() != entry.stand_ins
        {
            return;
        }
        if self.recording_cache.epoch() != Some(capture.key.epoch) {
            return;
        }
        let cut = cut_asked.then(|| self.state.clip_chain_ref().has_antialias());
        if let Some(recording) = self.current_segment.capture_since(
            &entry.mark,
            capture.clip,
            cut,
            capture.origin,
            &window,
            glyph_placements,
        ) {
            self.recording_cache
                .insert_at(capture.key, origin, recording);
        }
    }

    /// The whole device pixels of the frame a region of `local` bounds covers
    /// where it is drawn now, cut by the clip in force and the frame. The
    /// clip alone where the region's extent is not known or not mapped
    /// affinely onto the frame: `local` is `None` or not finite, the
    /// transform is projective, the region records inside a projective
    /// group (warped onto the frame only when the group composites) or
    /// inside a mesh surface (in the surface's own pixels), where the clip is
    /// the one in force where the outermost of them opened.
    pub(crate) fn left_out_bounds(&self, local: Option<Rect<f64>>) -> Rect<i32> {
        match self.mesh_surfaces.frame_outside() {
            Some((state, compositor, size)) => frame_bounds(state, compositor, size, None),
            None => frame_bounds(&self.state, &self.compositor, self.size, local),
        }
    }
}

/// [`FramePainter::left_out_bounds`] over the frame's `state`, `compositor`
/// and `size`.
fn frame_bounds(
    state: &crate::record::state_stack::GpuStateStack,
    compositor: &LayerCompositor,
    size: (u32, u32),
    local: Option<Rect<f64>>,
) -> Rect<i32> {
    // The groups a projective layer opened stand in its pixels before the
    // warp: the clip is the one its group was opened under.
    let projective = compositor.first_projective_layer();
    let groups = projective.map_or(usize::MAX, |depth| depth.saturating_add(1));
    let surface = RootRect::new(0, 0, size.0, size.1);
    let clip = state
        .scissor_through(groups)
        .map_or(surface, |scissor| scissor.intersection(surface));
    let (mut left, mut top, mut right, mut bottom) = (clip.x, clip.y, clip.right(), clip.bottom());
    let ctm = state.current_transform_matrix();
    let drawn = local
        .filter(|_| projective.is_none() && !super::layer::is_projective(&ctm))
        .map(|bounds| ctm.transform_rect(&bounds))
        .filter(|rect| {
            [rect.left(), rect.top(), rect.right(), rect.bottom()]
                .iter()
                .all(|edge| edge.is_finite())
        });
    if let Some(drawn) = drawn {
        let covered = flui_foundation::geometry::cover(drawn);
        // `as` saturates a finite value at the `i64` range.
        left = left.max(covered.left() as i64);
        top = top.max(covered.top() as i64);
        right = right.min(covered.right() as i64);
        bottom = bottom.min(covered.bottom() as i64);
    }
    let pixel =
        |edge: i64| i32::try_from(edge).unwrap_or(if edge < 0 { i32::MIN } else { i32::MAX });
    // A region the clip does not reach is empty at its clipped corner.
    Rect::from_min_max(
        Point::new(pixel(left), pixel(top)),
        Point::new(pixel(right.max(left)), pixel(bottom.max(top))),
    )
}
