//! The one stack of scopes the layer walk opens on the painter (ADR-0463 §5):
//! a clip, a transform or offset, a follower's resolved transform. Each pop
//! of the walk takes no argument, so this stack is what says what it closes.

use super::{FramePainter, TransformScope};

/// What one push of the layer walk opened, and so what its pop closes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WalkScope {
    /// A clip layer.
    Clip(ClipFrame),
    /// An offset or transform layer, or an effect's own offset.
    Transform(TransformScope),
    /// A follower at `at`, drawn at the transform that lands it on its leader.
    Follower {
        at: flui_layer::EntryAddress,
        transform: TransformScope,
    },
}

/// What one clip push did to the painter, and so what its pop undoes. The
/// variants name painter operations rather than clip modes: the pop needs to
/// know what is open, not which `Clip` was asked for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum ClipFrame {
    /// `painter.save()`, balanced by `painter.restore()`.
    Save,
    /// `painter.save()` then `painter.save_layer_clipped(..)`, balanced by
    /// `painter.restore_layer()` and then `painter.restore()`, in that order.
    SaveLayer,
}

impl FramePainter {
    /// Records that the walk opened `scope`.
    pub(crate) fn open_walk_scope(&mut self, scope: WalkScope) {
        self.walk_scopes.push(scope);
    }

    /// Takes the innermost scope off when `closes` accepts it. A pop the
    /// stack does not hold is an engine bug: a debug build panics, and a
    /// release build leaves the painter as it is, never restoring a save
    /// another scope made.
    pub(crate) fn close_walk_scope(
        &mut self,
        closes: impl FnOnce(&WalkScope) -> bool,
    ) -> Option<WalkScope> {
        match self.walk_scopes.last() {
            Some(top) if closes(top) => self.walk_scopes.pop(),
            top => {
                let top = top.copied();
                debug_assert!(
                    false,
                    "BUG: the layer walk closed a scope it did not open; innermost {top:?}"
                );
                tracing::warn!(
                    ?top,
                    "the layer walk closed a scope it did not open; the painter is left as it is"
                );
                None
            }
        }
    }

    /// How many scopes the walk holds open.
    pub(crate) fn walk_scope_depth(&self) -> usize {
        self.walk_scopes.len()
    }

    /// Closes the scopes above `depth` without undoing what they opened: the
    /// painter state an effect's refused entry rewinds is restored apart.
    pub(super) fn truncate_walk_scopes(&mut self, depth: usize) {
        self.walk_scopes.truncate(depth);
    }
}
