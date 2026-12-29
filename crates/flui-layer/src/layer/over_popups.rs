//! `OverPopupsLayer`: its subtree is drawn in its window's picture, and over the popups it
//! crosses (ADR-0536 §5).

/// Shows its subtree over the pages of the window's popups too.
///
/// The surface of a popup lies over its window, so what the window draws under one is hidden.
/// This subtree is drawn in the window as any other is, and again on each popup it crosses, over
/// the page and cut to it, at the place it has in the window. A clip, a fade or a filter above the
/// layer governs what the window shows of it, not what a popup does.
///
/// ```rust
/// use flui_layer::{Layer, OverPopupsLayer};
///
/// assert_eq!(Layer::from(OverPopupsLayer).kind_name(), "OverPopups");
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_structs,
    reason = "the layer marks its subtree and says nothing more of it"
)]
pub struct OverPopupsLayer;
