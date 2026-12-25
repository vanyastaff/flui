//! Canvas state stack: save/restore and the save_layer family.
//!
//! A saved state is the transform, the box its clips leave open and
//! whether the save opened a layer (so `restore` emits the matching
//! `RestoreLayer`). `restore()` on an empty save stack is a silent no-op
//! in release builds.

use crate::{paint::BlendMode, styling::Color};
use flui_foundation::geometry::{Matrix4, Rect};

use super::Canvas;
use crate::display_list::{ClipBox, DrawOp, Paint, TransformRefusal};

/// Saved canvas state (for save/restore).
#[derive(Debug)]
pub(crate) struct CanvasState {
    /// Saved transform matrix.
    pub(crate) transform: Matrix4,
    /// Saved refusal `transform` imposes, restored with it.
    pub(crate) transform_refusal: Option<TransformRefusal>,
    /// Saved clip box, restored with it.
    pub(crate) clip: ClipBox,
    /// Whether this save created a layer (for save_layer).
    pub(crate) is_layer: bool,
}

impl Canvas {
    // ===== Save/Restore =====

    /// Saves the current canvas state (transform, clip).
    ///
    /// Must be balanced with `restore()`. Unbalanced saves at
    /// `finish()` time fire `debug_assert!` (caught during tests) and
    /// `tracing::warn!` (release observability).
    #[inline]
    pub fn save(&mut self) {
        self.save_stack.push(CanvasState {
            transform: self.transform,
            transform_refusal: self.transform_refusal,
            clip: self.clip,
            is_layer: false,
        });
        // The backend needs the scope marker too, not just this stack: a clip
        // recorded after this point narrows the backend's state, and only a
        // matching `Restore` tells it when to stop.
        self.record(DrawOp::Save);
    }

    /// Restores the most recently saved state.
    ///
    /// If the saved state was created by `save_layer()`, this also
    /// composites the layer back using the paint specified when the
    /// layer was created.
    ///
    /// If there is no saved state, or none made in the drawing under way
    /// ([`Self::draw_within`]), this is a silent no-op.
    #[inline]
    pub fn restore(&mut self) {
        if self.save_stack.len() <= self.saves_kept() {
            return;
        }
        if let Some(state) = self.save_stack.pop() {
            // Exactly one closing command per opening one: `save_layer`
            // recorded a `SaveLayer` and is closed by `RestoreLayer`, which
            // composites the offscreen target and unwinds its own state; a
            // plain `save` recorded a `Save` and is closed by `Restore`.
            if state.is_layer {
                self.record(DrawOp::RestoreLayer);
            } else {
                self.record(DrawOp::Restore);
            }

            self.transform = state.transform;
            self.transform_refusal = state.transform_refusal;
            self.clip = state.clip;
        }
    }

    /// The number of saved states plus one for the initial state, so an
    /// unmodified canvas answers 1.
    pub fn save_count(&self) -> usize {
        self.save_stack.len() + 1
    }

    /// Restores the canvas state to a specific save count.
    ///
    /// This pops states from the save stack until the stack reaches
    /// the specified count.
    ///
    /// # Arguments
    ///
    /// * `count` - Target save count (must be >= 1 and <= current save
    ///   count). As [`Self::restore`], it reaches no save made before the
    ///   drawing under way ([`Self::draw_within`]).
    pub fn restore_to_count(&mut self, count: usize) {
        let kept = count.saturating_sub(1).max(self.saves_kept());
        while self.save_stack.len() > kept {
            self.restore();
        }
    }

    // ===== Layer Operations =====

    /// Saves the canvas state and creates a new compositing layer.
    ///
    /// This is similar to `save()` but creates an offscreen buffer for
    /// subsequent drawing commands. When `restore()` is called, the
    /// layer is composited back using the specified paint settings
    /// (opacity, blend mode, color filter, etc.).
    ///
    /// # Region
    ///
    /// `bounds` are in the current transform's local space, like a draw's
    /// geometry. The layer's region is `bounds` mapped through the current
    /// transform and cut by the current clip; `None` makes the region the
    /// clip alone. On `restore()` the layer composites its whole region with
    /// the paint's blend mode, the pixels its content left transparent
    /// included: under a mode that replaces the destination where the source
    /// is transparent (`Src`, `Clear`, `SrcIn`, `DstIn`, `SrcOut`,
    /// `DstAtop`, `Modulate`) every pixel of the region changes, even when
    /// nothing was drawn into the layer. A layer never changes a pixel its
    /// clip excludes, and whatever its mode, nothing it holds shows outside
    /// its region. ADR-0102 §6 records the implemented region contract.
    ///
    /// The current `wgpu` engine combines mapped bounds and inherited clips
    /// as immutable geometry. A rotated region is its exact quad, opaque
    /// `SrcOver` content is constrained by bounds, and fractional destructive
    /// coverage mixes the full blend result with the destination. Unsupported
    /// geometry or capabilities are typed refusals, never bounding-box or
    /// folded-alpha substitutes (ADR-0102/0103).
    ///
    /// # Performance
    ///
    /// `save_layer` is relatively expensive because it:
    ///
    /// 1. Forces GPU to switch render targets.
    /// 2. Allocates an offscreen buffer.
    /// 3. Requires copying framebuffer contents.
    ///
    /// Use sparingly, especially on lower-end hardware.
    pub fn save_layer(&mut self, bounds: Option<Rect<f64>>, paint: &Paint) {
        self.save_stack.push(CanvasState {
            transform: self.transform,
            transform_refusal: self.transform_refusal,
            clip: self.clip,
            is_layer: true,
        });

        let paint = self.intern_paint(paint);
        self.record(DrawOp::SaveLayer { bounds, paint });

        tracing::trace!(layer_depth = self.save_stack.len(), "Layer created");
    }

    /// Saves the canvas state with a layer that applies alpha
    /// transparency.
    ///
    /// Equivalent to `save_layer` with a paint whose opacity is `alpha / 255`.
    pub fn save_layer_alpha(&mut self, bounds: Option<Rect<f64>>, alpha: u8) {
        let opacity = alpha as f64 / 255.0;
        self.save_layer(
            bounds,
            &Paint::fill(Color::TRANSPARENT).with_opacity(opacity),
        );
    }

    /// Saves the canvas state with a layer that applies float opacity.
    pub fn save_layer_opacity(&mut self, bounds: Option<Rect<f64>>, opacity: f64) {
        self.save_layer(
            bounds,
            &Paint::fill(Color::TRANSPARENT).with_opacity(opacity.clamp(0.0, 1.0)),
        );
    }

    /// Saves the canvas state with a layer that applies a blend mode at full opacity.
    ///
    /// A blend-mode layer with no explicit opacity is opaque
    /// (alpha = 1.0). The engine derives layer opacity from `paint.color.opacity()`, so
    /// this method sets alpha = 255 — not the zero produced by `Color::TRANSPARENT`.
    /// RGB channels are ignored for saveLayer compositing; only alpha matters.
    ///
    /// The layer composites its whole region with `blend_mode`, as
    /// [`Self::save_layer`] describes: `save_layer_blend(Some(r), BlendMode::Src)`
    /// makes the mapped `r` (within the clip) exactly the layer's content,
    /// transparent where nothing was drawn.
    pub fn save_layer_blend(&mut self, bounds: Option<Rect<f64>>, blend_mode: BlendMode) {
        // Alpha=255 (opaque) — blend-only layer.  `Color::TRANSPARENT` has alpha=0,
        // which would make the engine treat the layer as invisible (a no-op).
        let opaque_blend_paint = Paint::fill(Color::TRANSPARENT)
            .with_opacity(1.0)
            .with_blend_mode(blend_mode);
        self.save_layer(bounds, &opaque_blend_paint);
    }
}
