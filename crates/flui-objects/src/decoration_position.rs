//! [`DecorationPosition`]: whether a decoration paints behind its child or in front of it.
//!
//! A module of its own below `proxy` and `sliver`, since `RenderDecoratedBox`,
//! `RenderAnimatedDecoratedBox` and `RenderDecoratedSliver` all take it, and `proxy` imports
//! `sliver` (ADR-0081 §5).

/// Where the decoration paints relative to the child.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, flui_foundation::inspect::Inspect)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a decoration paints behind its child or in front of it"
)]
pub enum DecorationPosition {
    /// Behind the child (the common case).
    #[default]
    Background,
    /// In front of the child (e.g. a vignette or focus ring).
    Foreground,
}
