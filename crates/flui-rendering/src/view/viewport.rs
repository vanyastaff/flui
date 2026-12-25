//! The vocabulary of a viewport: how far it caches past its edges and which sliver paints on top.

/// The unit of measurement for a viewport's cache extent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, flui_foundation::inspect::Inspect)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a cache extent is in pixels or in viewports, and the viewport computes each"
)]
pub enum CacheExtentStyle {
    /// Treat the cache extent as logical pixels.
    #[default]
    Pixel,
    /// Treat the cache extent as a multiplier of the main axis extent.
    Viewport,
}

/// Specifies an order in which to paint the slivers of a viewport.
///
/// The slivers are painted in the specified order and hit-tested in the
/// opposite order.
///
/// This can also be thought of as an ordering in the z-direction:
/// whichever sliver is painted last (and hit-tested first) is on top.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, flui_foundation::inspect::Inspect)]
#[expect(
    clippy::exhaustive_enums,
    reason = "the first sliver or the last one is on top"
)]
pub enum SliverPaintOrder {
    /// The first sliver paints on top, and the last sliver on bottom.
    ///
    /// Slivers are painted in reverse order and hit-tested in forward order.
    /// This is the default.
    #[default]
    FirstIsTop,
    /// The last sliver paints on top, and the first sliver on bottom.
    ///
    /// Slivers are painted in forward order and hit-tested in reverse order.
    LastIsTop,
}
