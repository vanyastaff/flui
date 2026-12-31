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
use flui_layer::GroupComposite;
use flui_painting::paint::BlendMode;

use crate::pixel_space::RootRect;
use crate::record::command_ir::{
    DrawItem, DrawSegment, GroupClip, ImageFilterSpec, LayerFilter, LayerFilterChain, ScissorRect,
};

/// One of the two recordings of a layer that holds a native view, in the order they are composited
/// (ADR-0577 §2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GroupHalf {
    /// How much the layer hides of what is under it, the view included: the view is an opaque box,
    /// and the composite takes that much of the target away, alpha too.
    Covered,
    /// What the interface draws in the layer: the view is a hole. The composite adds it to what the
    /// other half left, which has room for it: the sum never clamps, at any coverage, but under a
    /// shape of `SrcOut` or `Xor` right over the view, which covers less than it draws.
    Drawn,
}

impl GroupHalf {
    /// The mode the half of a layer composites with that is itself composited over what is there.
    pub(crate) const fn blend(self) -> BlendMode {
        match self {
            Self::Covered => BlendMode::DstOut,
            Self::Drawn => BlendMode::Plus,
        }
    }
}

/// The recording a layer interrupted, which goes on once the layer closes.
pub(crate) struct ParentRecording {
    pub(crate) draw_order: Vec<DrawItem>,
    pub(crate) segment: Box<DrawSegment>,
}

/// An open layer: what `save_layer` was asked for, and the recording it interrupted.
///
/// All drawing after it goes into a segment and a draw order of the layer's own, until
/// `restore_layer` composites them onto the parent.
pub(crate) struct SavedLayer {
    pub(crate) parent: ParentRecording,
    /// How the offscreen composites onto the parent.
    pub(crate) composite: GroupComposite,
    /// The layer's region in device space `[x, y, w, h]`: its bounds mapped
    /// through the transform and already cut by the clip, which a composite
    /// changes in full (`ARCHITECTURE.md`, "Layers, effects and compositing"). `None` falls back
    /// to the full
    /// viewport, which only filter layers ask for.
    pub(crate) bounds: Option<[f32; 4]>,
    /// Color-filter chain applied to the rendered layer before compositing.
    ///
    /// Empty chain = a plain premultiplied composite (the common fast path).
    /// A non-empty chain is folded left-to-right in `flush_opacity_layer`:
    /// each filter reads the previous output and writes into a fresh pooled
    /// texture (ping-pong, ≤2 live textures regardless of chain length N).
    /// `LayerFilter::ColorMatrix(_)` routes through the color-matrix GPU pass.
    pub(crate) filters: LayerFilterChain,
    /// Image filter (bounds-GROWING) to apply via `DrawItem::Filter` instead of
    /// the normal `DrawItem::OpacityLayer` path.
    ///
    /// When `Some`, `restore_layer` emits a `DrawItem::Filter` carrying the
    /// layer's content and the pass chain derived from this spec: such a layer
    /// is never [`ClosedLayer::Spliced`].
    pub(crate) image_filter: Option<ImageFilterSpec>,
    /// The clip a layer applies to its COMPOSITE rather than to the draws
    /// inside it: a `Clip::AntiAliasWithSaveLayer` layer's own clip, or, for a
    /// layer whose mode replaces the destination, the ambient rounded clip or
    /// its rotated bounds as a hard clip, without which the composite would
    /// change pixels outside its region.
    ///
    /// `Some` marks the layer as one that must composite: for a clip-opened layer the
    /// whole point of the mode is that the offscreen exists, so its content is never
    /// spliced into the parent draw order.
    ///
    /// A chain that clips nothing is a real value, not an empty one: a rectangular clip is
    /// the hardware scissor, which already applied to every draw inside the offscreen and is
    /// binary. `None` means the composite needs no clip beyond its region.
    pub(crate) composite_clip: Option<GroupClip>,
    /// Which half of a layer with a native view in it this is, if one.
    pub(crate) half: Option<GroupHalf>,
    /// Whether it only gathers a picture shown in parts, which no caller nested.
    pub(crate) gathers_a_picture: bool,
    /// The pixels of its content that can come to the target, whatever the clips and the damage
    /// leave of them: the target's, taken through the image filters around it and its own. `None`
    /// where a filter goes by all the content there is ([`ImageFilterSpec::reads`]).
    pub(crate) reads: ScissorRect,
}

/// How a closed layer's content is drawn onto its parent.
pub(crate) struct LayerComposite {
    pub(crate) group: GroupComposite,
    /// The colour filters its picture goes through first ([`SavedLayer::filters`]).
    pub(crate) filters: LayerFilterChain,
    /// The clip of the composite ([`SavedLayer::composite_clip`]).
    pub(crate) clip: Option<GroupClip>,
    /// [`SavedLayer::half`].
    pub(crate) half: Option<GroupHalf>,
}

/// What becomes of the content of a closed layer ([`LayerCompositor::pop_layer`]).
pub(crate) enum ClosedLayer {
    /// It is composited as one premultiplied picture: the composite is not the identity, or
    /// has a filter or a clip. It has content, or a mode or a filter that changes the destination
    /// under an empty, transparent picture.
    Composited(LayerComposite),
    /// It is drawn through the passes of an image filter, whose result is composited, as a
    /// `DrawItem::Filter`.
    Filtered {
        spec: ImageFilterSpec,
        /// The clip of the filtered composite.
        clip: Option<GroupClip>,
    },
    /// It composites nothing of its own and goes on in the parent's draw order.
    Spliced,
    /// It has no content, its mode keeps the destination under a transparent source, and its
    /// filters keep transparent black.
    Dropped,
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
            .map(|layer| &mut *layer.parent.segment)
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

    /// Opens `layer`.
    ///
    /// Children inside the layer draw at full opacity, and the layer's
    /// opacity is applied when it composites.
    pub(crate) fn push_layer(&mut self, layer: SavedLayer) {
        self.layer_stack.push(layer);
    }

    pub(crate) fn depth(&self) -> usize {
        self.layer_stack.len()
    }

    /// How many of the open layers a caller nested.
    pub(crate) fn nested(&self) -> usize {
        let nested = |layer: &&SavedLayer| !layer.gathers_a_picture;
        self.layer_stack.iter().filter(nested).count()
    }

    /// Says of the innermost layer that it only gathers a picture.
    pub(crate) fn gather_a_picture(&mut self) {
        if let Some(layer) = self.layer_stack.last_mut() {
            layer.gathers_a_picture = true;
        }
    }

    /// The pixels of what is drawn now that can come to the target, whatever the clips and the
    /// damage leave of them: all of the target's outside of layers, [`SavedLayer::reads`] inside.
    pub(crate) fn reads(&self, size: (u32, u32)) -> ScissorRect {
        match self.layer_stack.last() {
            Some(layer) => layer.reads,
            None => Some(RootRect::new(0, 0, size.0, size.1)),
        }
    }

    /// Open layers from outermost to innermost.
    pub(crate) fn layers(&self) -> &[SavedLayer] {
        &self.layer_stack
    }

    /// The whole device pixels, inside the current scope, that the clips the enclosing layers apply
    /// to their composites can show in `viewport`.
    ///
    /// A layer's children draw into it unclipped and the clip cuts its composite once, so what lies
    /// past that bound is never shown, and the scene's cull skips a node there. An image filter
    /// between a clip and the scope draws what shows of it from the input it requires, so the bound
    /// grows by that input on the way in; a pass that tiles its input shows all of what `viewport`
    /// holds of it. Under a filter alone the bound is measured from `viewport`: the attachment it
    /// reads is up to a pixel or two larger than what it asks for, and a partial frame, whose damage
    /// is a clip, reads no more of it than a full one.
    /// Each layer's clip is rounded out before the next meets it: two layers whose exact clips do
    /// not meet can both show, in part, the pixel their edges share. `None` when no such clip or
    /// filter encloses the scope.
    pub(crate) fn composite_clip_bounds(
        &self,
        viewport: Rect<f64>,
    ) -> crate::Result<Option<Rect<f64>>> {
        let mut shown = viewport;
        let mut is_cut = false;
        for layer in &self.layer_stack {
            if let Some(clip) = &layer.composite_clip
                && let Some(rect) = clip.chain.root_bounds()?
            {
                is_cut = true;
                let rect = flui_foundation::geometry::cover(rect);
                shown = shown.intersect(&rect).unwrap_or(Rect::ZERO);
            }
            if let Some(filter) = &layer.image_filter
                && !shown.is_empty()
            {
                is_cut = true;
                let asked = filter.required_input(shown, viewport)?;
                shown = flui_foundation::geometry::cover(asked);
            }
        }
        Ok(is_cut.then_some(shown))
    }

    /// Return the `bounds` field of the top-of-stack `SavedLayer` without popping.
    ///
    /// Used by the painter to resolve the region of the layer (applying the viewport
    /// fallback) before calling `pop_layer`, since the painter owns `size`.
    /// `None` where the layer has no bounds of its own, or none is open.
    pub(crate) fn peek_layer_bounds(&self) -> Option<[f32; 4]> {
        self.layer_stack.last().and_then(|saved| saved.bounds)
    }

    /// Closes the innermost layer, and answers the recording it interrupted and what
    /// becomes of its content: `None` where no layer is open.
    ///
    /// `has_content` is whether the layer recorded anything. Glyphs are a batch of its
    /// segment like any other, so a layer of text alone has content.
    pub(crate) fn pop_layer(
        &mut self,
        has_content: bool,
    ) -> Option<(ParentRecording, ClosedLayer)> {
        let SavedLayer {
            parent,
            composite,
            bounds: _,
            filters,
            image_filter,
            composite_clip,
            half,
            gathers_a_picture: _,
            reads: _,
        } = self.layer_stack.pop()?;
        // An empty layer composites nothing only when its mode leaves the
        // destination alone under a transparent source. A destination-
        // replacing one (`Clear`, `Src`, …) still changes its whole region:
        // its offscreen is cleared transparent, and compositing that is the
        // result the mode asks for.
        let reaches_past_its_content = composite.reaches_past_its_content()
            || filters.iter().any(LayerFilter::modifies_transparent_black)
            || (image_filter.as_ref()).is_some_and(ImageFilterSpec::modifies_transparent_black);
        let closed = if !has_content && !reaches_past_its_content {
            ClosedLayer::Dropped
        } else if let Some(spec) = image_filter {
            ClosedLayer::Filtered {
                spec,
                clip: composite_clip,
            }
        } else if composites(composite, &filters, false, composite_clip.is_some()) {
            ClosedLayer::Composited(LayerComposite {
                group: composite,
                filters,
                clip: composite_clip,
                half,
            })
        } else {
            ClosedLayer::Spliced
        };
        Some((parent, closed))
    }
}

/// Whether a layer with these composite parameters renders its children to an
/// offscreen and composites it, rather than splicing them into the parent.
///
/// The splice draws the children source-over into the parent's target, so only
/// an identity composite may take it: not an alpha below 1, not another mode, and
/// not an isolated group, inside which a blend reads the group alone. A color-filter chain or an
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
    composite: GroupComposite,
    filters: &LayerFilterChain,
    image_filtered: bool,
    clipped: bool,
) -> bool {
    !composite.is_identity() || !filters.is_empty() || image_filtered || clipped
}
