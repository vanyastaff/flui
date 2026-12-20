//! Opacity/layer save-state machine: the book-keeping half of `FramePainter`.
//!
//! `LayerCompositor` owns the group-opacity layer state between `save_layer`
//! and `restore_layer`:
//!
//! `layer_stack` holds the save-state of each open layer. A layer's children
//! draw at full opacity and its own opacity applies once, when it composites.
//!
//! All GPU emission stays in `GpuReplay::submit` / `GpuReplay::flush_opacity_layer`;
//! draw-record mutation (`draw_order`, `current_segment`) stays on `FramePainter`.
//! The compositor only performs the book-keeping half: snapshot on push,
//! restore + branch decision on pop.
//!
//! # Balance assertion
//!
//! `FramePainter::reset_frame_state` calls `debug_assert_balanced()` BEFORE
//! `reset()`, mirroring `GpuStateStack`'s frame-boundary pattern exactly.
//! No `Drop` impl: a `Drop`-based assertion would false-positive-panic during
//! unwind and abort the process.

use flui_foundation::geometry::Rect;
use flui_painting::paint::BlendMode;

use crate::record::command_ir::{
    DrawItem, DrawSegment, ImageFilterSpec, LayerFilterChain, SavedLayer,
};

/// Outcome returned by [`LayerCompositor::pop_layer`].
///
/// The painter matches on this value to decide which draw-record mutation and
/// GPU-emission path to follow.  All payloads are owned values so the painter
/// can mutate its own fields after the compositor call returns — no aliasing.
// `DrawSegment` / `Vec<DrawItem>` contain `wgpu::TextureView` which is not `Debug`.
pub(crate) enum RestoreOutcome {
    /// The layer needs a premultiplied offscreen composite (opacity ≠ 1.0, a
    /// blend mode other than `SrcOver`, a filter or a
    /// composite clip) and either has content or a mode that replaces the
    /// destination under its empty, transparent offscreen.  The painter
    /// should finalize the parent segment, then queue a `DrawItem::OpacityLayer`.
    Composite {
        /// Whether the opener asked for an isolated offscreen explicitly.
        force_isolation: bool,
        /// Offscreen draw items accumulated inside the layer.
        offscreen_items: Vec<DrawItem>,
        /// Final offscreen segment accumulated after the last draw item.
        offscreen_final_segment: Box<DrawSegment>,
        /// Effective layer opacity in `[0, 1]`.
        layer_opacity: f32,
        /// Compositing bounds (provided or viewport-derived, pre-resolved by the painter).
        composite_bounds: Rect<f64>,
        /// Blend mode to apply when compositing this layer onto its parent.
        ///
        /// `SrcOver` for plain opacity layers; the paint's mode, Porter-Duff
        /// or advanced, for layers opened with one via `save_layer`.
        layer_blend: BlendMode,
        /// Color-filter chain to apply before compositing.
        ///
        /// Forwarded from [`SavedLayer::filters`] so the painter can pass it into
        /// [`crate::record::command_ir::PendingOpacityLayer`] without coupling the flush path.
        layer_filter: LayerFilterChain,
        /// The clip to apply to the COMPOSITE, when a
        /// `Clip::AntiAliasWithSaveLayer` layer opened this one.
        ///
        /// Forwarded from [`SavedLayer::composite_clip`]; see that field for
        /// why explicit composite isolation is meaningful.
        composite_clip: Option<crate::record::command_ir::GroupClip>,
        /// Parent segment saved before `save_layer` — splice back into `current_segment`.
        saved_segment: Box<DrawSegment>,
        /// Parent draw order saved before `save_layer` — splice back into `draw_order`.
        saved_draw_order: Vec<DrawItem>,
    },
    /// The layer opened an image filter: the painter queues its content as a
    /// `DrawItem::Filter`, which draws it through the filter's passes and
    /// composites the result, instead of a `DrawItem::OpacityLayer`.
    ImageFiltered {
        /// The filter, from [`SavedLayer::image_filter`].
        spec: ImageFilterSpec,
        /// Offscreen draw items accumulated inside the layer.
        offscreen_items: Vec<DrawItem>,
        /// Final offscreen segment accumulated after the last draw item.
        offscreen_final_segment: Box<DrawSegment>,
        /// The clip to apply to the filtered composite.
        composite_clip: Option<crate::record::command_ir::GroupClip>,
        /// Parent segment saved before `save_layer`: spliced back into `current_segment`.
        saved_segment: Box<DrawSegment>,
        /// Parent draw order saved before `save_layer`: spliced back into `draw_order`.
        saved_draw_order: Vec<DrawItem>,
    },
    /// The layer had content and composites nothing of its own: no offscreen
    /// composite needed; the painter should re-integrate the offscreen items.
    Reintegrate {
        /// Offscreen draw items to merge back into the parent draw order.
        offscreen_items: Vec<DrawItem>,
        /// Final offscreen segment to merge back into the parent draw order.
        offscreen_final_segment: Box<DrawSegment>,
        /// Parent segment saved before `save_layer` — splice back into `current_segment`.
        saved_segment: Box<DrawSegment>,
        /// Parent draw order saved before `save_layer` — splice back into `draw_order`.
        saved_draw_order: Vec<DrawItem>,
    },
    /// The layer was empty (both `offscreen_items` and `offscreen_final_segment`
    /// had no content) and its mode keeps the destination under a transparent
    /// source.  The painter restores draw-record state but emits nothing.
    Empty {
        /// Parent segment saved before `save_layer` — splice back into `current_segment`.
        saved_segment: Box<DrawSegment>,
        /// Parent draw order saved before `save_layer` — splice back into `draw_order`.
        saved_draw_order: Vec<DrawItem>,
    },
    /// `layer_stack` was empty when `pop_layer` was called.
    ///
    /// The draw records passed to `pop_layer` are returned unchanged so the
    /// painter can restore `current_segment`/`draw_order` to their pre-call
    /// state.
    Underflow {
        /// `offscreen_final_segment` parameter handed back unchanged.
        current_segment: Box<DrawSegment>,
        /// `offscreen_items` parameter handed back unchanged.
        draw_order: Vec<DrawItem>,
    },
}

/// Opacity/layer save-state machine.
///
/// Owns `layer_stack`. Performs pure
/// book-keeping: snapshot into `SavedLayer` on push, restore + branch decision
/// on pop. Never touches GPU, `draw_order`, or `current_segment` directly.
pub(crate) struct LayerCompositor {
    /// Stack of saved render state for each open opacity layer.
    ///
    /// Each entry captures draw state at `save_layer` time so the subtree can
    /// be rendered to an offscreen texture and composited with group opacity.
    layer_stack: Vec<SavedLayer>,
    /// What a `restore_layer` may not close: the layers open where a chunk
    /// was entered (ADR-0463 §1).
    floor: LayerFloor,
}

/// The layers a `restore_layer` may not close while a chunk records: the
/// compositor's depth and the painter's suppressed count where it began.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct LayerFloor {
    pub(crate) depth: usize,
    pub(crate) suppressed: usize,
}

impl LayerCompositor {
    /// Create a compositor with no open layer.
    pub(crate) fn new() -> Self {
        Self {
            layer_stack: Vec::new(),
            floor: LayerFloor::default(),
        }
    }

    /// Reset to identity state.
    ///
    /// Called by `FramePainter::reset_frame_state` AFTER `debug_assert_balanced`.
    /// Clears `layer_stack`.
    pub(crate) fn reset(&mut self) {
        self.layer_stack.clear();
        self.floor = LayerFloor::default();
    }

    /// The layers a `restore_layer` may not close.
    pub(crate) fn floor(&self) -> LayerFloor {
        self.floor
    }

    /// Sets the floor and answers the one it replaces.
    pub(crate) fn replace_floor(&mut self, floor: LayerFloor) -> LayerFloor {
        std::mem::replace(&mut self.floor, floor)
    }

    /// The depth of the outermost open layer that warps its content by a
    /// projective map, whose content stands in its pixels before the warp.
    pub(crate) fn first_projective_layer(&self) -> Option<usize> {
        self.layer_stack.iter().position(|layer| {
            layer
                .image_filter
                .as_ref()
                .is_some_and(crate::record::command_ir::ImageFilterSpec::is_projective)
        })
    }

    /// Takes the top layer off without compositing it: what a chunk left out
    /// opened goes, with the parent's segment and draw order it saved.
    pub(crate) fn abandon_top(&mut self) -> Option<SavedLayer> {
        self.layer_stack.pop()
    }

    /// The parent segments the layers above `depth` saved: an effect's entry
    /// that opens a layer leaves its scope's fault slot open on the segment
    /// the layer set aside, which the scope's end closes there too.
    pub(crate) fn saved_segments_above(
        &mut self,
        depth: usize,
    ) -> impl Iterator<Item = &mut crate::record::command_ir::DrawSegment> {
        self.layer_stack
            .iter_mut()
            .skip(depth)
            .map(|layer| &mut *layer.saved_segment)
    }

    /// Assert that the layer stack is empty — every `save_layer` was balanced
    /// by a matching `restore_layer`.
    ///
    /// Called at the frame boundary BEFORE `reset()`.  Implemented as a
    /// `debug_assert!` (compiles away in release).  No `Drop` impl — a
    /// `Drop`-based assertion would false-positive-panic during unwind and abort.
    pub(crate) fn debug_assert_balanced(&self) {
        debug_assert!(
            self.layer_stack.is_empty(),
            "LayerCompositor: unbalanced save_layer/restore_layer — {} layer(s) still open at \
             frame boundary",
            self.layer_stack.len()
        );
    }

    /// Push a new layer.
    ///
    /// The painter takes `saved_draw_order` and `saved_segment` from its own
    /// fields via `mem::take`/`mem::replace` before calling this, then passes
    /// the owned values in so the compositor can store them in the `SavedLayer`.
    ///
    /// `layer_blend` is `SrcOver` for plain opacity layers and the paint's
    /// mode for `saveLayer` calls with an explicit one. `bounds` is the
    /// layer's device region, already mapped and clipped by the painter.
    ///
    /// Children inside the layer draw at full opacity, and the layer's
    /// opacity is applied when it composites.
    #[expect(
        clippy::too_many_arguments,
        reason = "all arguments are load-bearing: draw-order snapshot, opacity, blend, \
                  bounds, filter, and composite clip must all be stored on the SavedLayer; the \
                  alternative (a builder struct) adds complexity without a semantic boundary"
    )]
    pub(crate) fn push_layer(
        &mut self,
        saved_draw_order: Vec<DrawItem>,
        saved_segment: Box<DrawSegment>,
        layer_opacity: f32,
        layer_blend: BlendMode,
        bounds: Option<[f32; 4]>,
        filters: LayerFilterChain,
        composite_clip: Option<crate::record::command_ir::GroupClip>,
    ) {
        let saved = SavedLayer {
            force_isolation: false,
            saved_draw_order,
            saved_segment,
            layer_opacity,
            layer_blend,
            bounds,
            filters,
            image_filter: None, // set by save_layer_impl after the push
            composite_clip,
        };
        self.layer_stack.push(saved);
    }

    pub(crate) fn depth(&self) -> usize {
        self.layer_stack.len()
    }

    /// Open layers from outermost to innermost.
    pub(crate) fn layers(&self) -> &[SavedLayer] {
        &self.layer_stack
    }

    /// The whole device pixels, inside the current scope, that the clips the
    /// enclosing layers apply to their composites can show.
    ///
    /// A layer's children draw into it unclipped and the clip cuts its
    /// composite once, so what lies past that bound is never shown, and the
    /// scene's cull skips a node there. An image filter between a clip and
    /// the scope draws the clip's pixels from the input it requires, so the
    /// bound grows by that input on the way in. Each layer's clip is rounded
    /// out before the next meets it: two layers whose exact clips do not meet
    /// can both show, in part, the pixel their edges share. `None` when no such clip
    /// encloses the scope.
    pub(crate) fn composite_clip_bounds(&self) -> crate::Result<Option<Rect<f64>>> {
        let mut bounds: Option<Rect<f64>> = None;
        for layer in &self.layer_stack {
            if let Some(rect) = match &layer.composite_clip {
                Some(clip) => clip
                    .chain
                    .root_bounds()?
                    .map(flui_foundation::geometry::cover),
                None => None,
            } {
                bounds = Some(match bounds {
                    Some(outer) => outer.intersect(&rect).unwrap_or(Rect::ZERO),
                    None => rect,
                });
            }
            if let (Some(filter), Some(shown)) = (&layer.image_filter, bounds)
                && !shown.is_empty()
            {
                bounds = Some(flui_foundation::geometry::cover(
                    filter.required_input(shown)?,
                ));
            }
        }
        Ok(bounds)
    }

    pub(crate) fn force_current_layer_isolation(&mut self) {
        if let Some(layer) = self.layer_stack.last_mut() {
            layer.force_isolation = true;
        }
    }

    /// Return the `bounds` field of the top-of-stack `SavedLayer` without popping.
    ///
    /// Used by the painter to resolve `composite_bounds` (applying the viewport
    /// fallback) before calling `pop_layer`, since the painter owns `size`.
    /// Returns `None` when the stack is empty (underflow is handled by `pop_layer`).
    pub(crate) fn peek_layer_bounds(&self) -> Option<[f32; 4]> {
        self.layer_stack.last().and_then(|saved| saved.bounds)
    }

    /// Mark the top-of-stack `SavedLayer` with an image filter spec.
    ///
    /// Called by `FramePainter::save_layer_impl` immediately after it
    /// pushes the new entry.  Panics in debug mode if the stack
    /// is empty (which would indicate a caller ordering bug — `push_layer` must
    /// precede this call).
    pub(crate) fn set_top_image_filter(&mut self, spec: ImageFilterSpec) {
        debug_assert!(
            !self.layer_stack.is_empty(),
            "LayerCompositor::set_top_image_filter called on empty layer_stack"
        );
        if let Some(top) = self.layer_stack.last_mut() {
            top.image_filter = Some(spec);
        }
    }

    /// Pop the top layer and decide the compositing branch.
    ///
    /// Returns a [`RestoreOutcome`] describing which path the painter should
    /// follow.  The painter then performs all draw-record mutations
    /// (`draw_order`, `current_segment`) and GPU emission calls per the matched
    /// variant.
    ///
    /// `offscreen_final_segment` and `offscreen_items` are the draw records the
    /// painter captured from `current_segment`/`draw_order` via `mem::replace`
    /// for the offscreen subtree.
    ///
    /// `composite_bounds` is the fully-resolved compositing rect — either from
    /// `SavedLayer::bounds` or the viewport fallback — computed by the painter
    /// before calling this.
    pub(crate) fn pop_layer(
        &mut self,
        offscreen_final_segment: Box<DrawSegment>,
        offscreen_items: Vec<DrawItem>,
        composite_bounds: Rect<f64>,
    ) -> RestoreOutcome {
        let Some(saved) = self.layer_stack.pop() else {
            tracing::warn!("LayerCompositor::pop_layer: layer_stack underflow");
            // Hand the captured records straight back so the painter can restore
            // current_segment/draw_order to their pre-call state unchanged.
            return RestoreOutcome::Underflow {
                current_segment: offscreen_final_segment,
                draw_order: offscreen_items,
            };
        };

        // Glyphs are a batch of the segment like any other, so a text-only
        // layer is non-empty here and reaches the Composite/Reintegrate
        // paths, where its text is composited WITH the layer's opacity.
        let has_offscreen_content =
            !offscreen_final_segment.is_empty() || !offscreen_items.is_empty();

        // An empty layer composites nothing only when its mode leaves the
        // destination alone under a transparent source. A destination-
        // replacing one (`Clear`, `Src`, …) still changes its whole region:
        // its offscreen is cleared transparent, and compositing that is the
        // result the mode asks for.
        let filter_modifies_transparent = saved
            .filters
            .iter()
            .any(crate::record::command_ir::LayerFilter::modifies_transparent_black)
            || saved.image_filter.as_ref().is_some_and(
                crate::record::command_ir::ImageFilterSpec::modifies_transparent_black,
            );

        if !has_offscreen_content
            && !filter_modifies_transparent
            && saved
                .layer_blend
                .keeps_destination_under_transparent_source()
        {
            return RestoreOutcome::Empty {
                saved_segment: saved.saved_segment,
                saved_draw_order: saved.saved_draw_order,
            };
        }

        if let Some(spec) = saved.image_filter {
            return RestoreOutcome::ImageFiltered {
                spec,
                offscreen_items,
                offscreen_final_segment,
                composite_clip: saved.composite_clip,
                saved_segment: saved.saved_segment,
                saved_draw_order: saved.saved_draw_order,
            };
        }

        // `force_isolation` is set after the push (a shader mask, which also
        // carries a clip), so the painter's own reading of `composites` at
        // save time already sees that layer composite.
        let needs_composite = saved.force_isolation
            || composites(
                saved.layer_opacity,
                saved.layer_blend,
                &saved.filters,
                false,
                saved.composite_clip.is_some(),
            );

        if needs_composite {
            RestoreOutcome::Composite {
                force_isolation: saved.force_isolation,
                offscreen_items,
                offscreen_final_segment,
                layer_opacity: saved.layer_opacity,
                composite_bounds,
                layer_blend: saved.layer_blend,
                layer_filter: saved.filters,
                composite_clip: saved.composite_clip,
                saved_segment: saved.saved_segment,
                saved_draw_order: saved.saved_draw_order,
            }
        } else {
            RestoreOutcome::Reintegrate {
                offscreen_items,
                offscreen_final_segment,
                saved_segment: saved.saved_segment,
                saved_draw_order: saved.saved_draw_order,
            }
        }
    }
}

/// Whether a layer with these composite parameters renders its children to an
/// offscreen and composites it, rather than splicing them into the parent.
///
/// Any mode but `SrcOver` composites even at opacity 1, since the splice would draw the children `SrcOver`; that holds for the
/// advanced modes and the Porter-Duff ones alike (`Src` replaces its region,
/// `DstOver` puts the layer under the backdrop). A color-filter chain or an
/// image filter runs on the rendered offscreen before its pixels reach the
/// parent. A composite clip is applied to the composite, and
/// `Clip::AntiAliasWithSaveLayer` asks for the offscreen by name: splicing
/// would drop the isolation and, for a rounded clip, the clip itself.
///
/// The painter reads it when it saves the layer, with the clip its caller
/// gave, and only a layer it finds unchanging under no inherited coverage
/// keeps the inherited scissor; every other layer folds that coverage and
/// scissor into its clip, so [`LayerCompositor::pop_layer`] composites it.
pub(crate) fn composites(
    layer_opacity: f32,
    layer_blend: BlendMode,
    filters: &LayerFilterChain,
    image_filtered: bool,
    clipped: bool,
) -> bool {
    layer_opacity.is_nan()
        || layer_opacity < 1.0
        || layer_blend != BlendMode::SrcOver
        || !filters.is_empty()
        || image_filtered
        || clipped
}
