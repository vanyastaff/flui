//! The reports of render objects whose paint panicked, which a paint pass commits and
//! [`PipelineOwner::take_paint_panics`] hands over (ADR-0478 §5).

use flui_foundation::panic::PanicLocation;
use flui_foundation::{RenderId, TreeContext};

use super::PipelineOwner;

/// The most reports [`PipelineOwner::take_paint_panics`] returns: those committed past it since
/// the last take are counted in [`TakenPaintPanics::unreported`].
pub const PAINT_PANIC_REPORT_BOUND: usize = 16;

/// A render object's paint that panicked: the walk filled its box with
/// [`error_fill`](crate::error::error_fill) and left its subtree out of the frame.
///
/// One is made when a node enters the paint-poison table, so a node that panics on every paint
/// is reported once per failure streak: a paint that succeeds ends the streak, and its next
/// panic is reported again.
#[derive(Debug)]
#[non_exhaustive]
pub struct PaintPanic {
    /// The render object that panicked.
    pub render_id: RenderId,
    /// `Inspect::kind` of the render object.
    pub render_object: &'static str,
    /// Which paint of the render object panicked.
    pub site: PaintPanicSite,
    /// The payload's text, when it has any, before the runtime's failure-detail policy applies.
    pub payload_text: Option<Box<str>>,
    /// Whether the payload asserts a framework invariant (the `BUG:` convention).
    pub internal_invariant: bool,
    /// Where the panic was raised, when the catch could tell; always `None` without
    /// `debug_assertions` (ADR-0537).
    pub panic_location: Option<PanicLocation>,
    /// The node and its ancestors ([`PipelineOwner::tree_context`]).
    pub context: TreeContext,
}

/// Which paint of a render object panicked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum PaintPanicSite {
    /// `paint_raw`, `paint_effects` or the clip resolution of a paint.
    Paint,
    /// `paint_effects` rebuilt for a composited-layer update.
    LayerUpdate,
}

impl std::fmt::Display for PaintPanicSite {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Paint => "paint",
            Self::LayerUpdate => "layer_update",
        })
    }
}

/// The reports committed since the last take, oldest first.
#[derive(Debug, Default)]
#[non_exhaustive]
pub struct TakenPaintPanics {
    /// At most [`PAINT_PANIC_REPORT_BOUND`].
    pub panics: Vec<PaintPanic>,
    /// Those committed past the bound, kept by count only.
    pub unreported: u32,
}

/// The reports the owner keeps until they are taken: at most [`PAINT_PANIC_REPORT_BOUND`] and a
/// count of the rest, so a frame in which thousands of nodes panic keeps sixteen texts.
#[derive(Debug, Default)]
pub(super) struct PaintPanicQueue {
    kept: Vec<PaintPanic>,
    unreported: u32,
}

impl PaintPanicQueue {
    /// Keeps `panic`, or counts it past the bound.
    pub(super) fn push(&mut self, panic: PaintPanic) {
        if self.kept.len() < PAINT_PANIC_REPORT_BOUND {
            self.kept.push(panic);
        } else {
            self.unreported = self.unreported.saturating_add(1);
        }
    }

    /// Counts `count` reports a pass did not build past its own bound.
    pub(super) fn count_unreported(&mut self, count: u32) {
        self.unreported = self.unreported.saturating_add(count);
    }

    /// The reports kept since the last take, and the count of those past the bound.
    pub(super) fn take(&mut self) -> TakenPaintPanics {
        TakenPaintPanics {
            panics: std::mem::take(&mut self.kept),
            unreported: std::mem::take(&mut self.unreported),
        }
    }
}

impl PipelineOwner {
    /// The paint panics committed since the last call, oldest first: at most
    /// [`PAINT_PANIC_REPORT_BOUND`], with a count of the rest (ADR-0478 §5).
    ///
    /// The UI runtime takes them after each frame attempt and reports each as a contained
    /// frame failure; a host that drives an owner by hand takes them itself.
    #[must_use]
    pub fn take_paint_panics(&mut self) -> TakenPaintPanics {
        self.paint_panics.take()
    }
}
