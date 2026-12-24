//! The optional behaviour of a render object, as one constant table.

use std::fmt;

use flui_foundation::geometry::Size;

use crate::traits::PaintEffects;

/// What a mounted node shows, lent to the hooks that draw or measure: its configuration and what
/// its last layout committed.
#[derive(Debug)]
#[non_exhaustive]
pub struct Shown<'a, T> {
    /// The configuration.
    pub node: &'a T,
    /// The size of the box, or the absolute paint size of the sliver.
    pub size: Size,
}

impl<'a, T> Shown<'a, T> {
    pub(super) const fn new(node: &'a T, size: Size) -> Self {
        Self { node, size }
    }
}

/// The optional behaviour of a [`Render`](super::Render): a constant built from
/// [`NONE`](Self::NONE), one method for each hook.
///
/// ```
/// # use flui_foundation::inspect::Inspect;
/// # use flui_rendering::layout::{Hooks, Render, RenderConfig, Through};
/// # use flui_rendering::traits::{PaintEffects, PaintOpacity};
/// # #[derive(RenderConfig, Inspect)]
/// # struct RenderGhost { #[affects(paint)] gone: bool }
/// impl Render for RenderGhost {
///     type Children = Through;
///     const HOOKS: Hooks<Self> = Hooks::<Self>::NONE
///         .effects(|_| PaintEffects::NONE.with_opacity(PaintOpacity::new(0.5)))
///         .skip_paint(|ghost| ghost.gone);
/// }
/// ```
///
/// A hook is a function of its arguments alone: it is asked outside a paint too, and its answer
/// is kept until an update of the configuration marks what the hook feeds.
pub struct Hooks<T> {
    pub(super) effects: Option<fn(&Shown<'_, T>) -> PaintEffects>,
    pub(super) skip_paint: Option<fn(&T) -> bool>,
    pub(super) visits: Option<fn(&Shown<'_, T>, usize) -> bool>,
}

impl<T> Hooks<T> {
    /// No hook: a node that adds nothing to what its kind of children does.
    pub const NONE: Self = Self {
        effects: None,
        skip_paint: None,
        visits: None,
    };

    /// The opacity the node paints its children under. Without the hook,
    /// [`PaintEffects::NONE`]. A clip or a transform here would change the picture alone: hits
    /// and semantics do not read this hook.
    #[must_use]
    pub const fn effects(mut self, hook: fn(&Shown<'_, T>) -> PaintEffects) -> Self {
        self.effects = Some(hook);
        self
    }

    /// Whether the node paints nothing, its children included. A field that changes the answer
    /// marks a paint. Without the hook, it paints.
    #[must_use]
    pub const fn skip_paint(mut self, hook: fn(&T) -> bool) -> Self {
        self.skip_paint = Some(hook);
        self
    }

    /// Whether the child in a slot reaches the semantics tree. Without the hook, each does.
    #[must_use]
    pub const fn visits(mut self, hook: fn(&Shown<'_, T>, usize) -> bool) -> Self {
        self.visits = Some(hook);
        self
    }
}

impl<T> fmt::Debug for Hooks<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Hooks")
            .field("effects", &self.effects.is_some())
            .field("skip_paint", &self.skip_paint.is_some())
            .field("visits", &self.visits.is_some())
            .finish()
    }
}
