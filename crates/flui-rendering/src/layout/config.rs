//! What a render object is configured with, and what a change of it marks.

use super::Watches;
use crate::RenderUpdateImpact;

/// Derive [`RenderConfig`] for a struct: each field says what a change of it marks.
pub use flui_macros::RenderConfig;

/// A configuration that takes over the fields of the next one and says what the change marks.
///
/// It is implemented by `#[derive(RenderConfig)]`. Each field states with
/// `#[affects(..)]` what the frame does again when its value changes:
///
/// | Attribute | A changed field marks |
/// |---|---|
/// | `#[affects(none)]` | nothing |
/// | `#[affects(layout)]` | a layout, which paints too: [`RenderUpdateImpact::LAYOUT`] |
/// | `#[affects(paint)]` | a paint: [`RenderUpdateImpact::PAINT`] |
/// | `#[affects(layer)]` | the layer the node pushes: [`RenderUpdateImpact::COMPOSITED_LAYER_UPDATE`] |
/// | `#[affects(semantics)]` | its semantics: [`RenderUpdateImpact::SEMANTICS`] |
/// | `#[affects(by = path)]` | what `path`, a `fn(&Old, &New) -> RenderUpdateImpact`, answers for the shown and the next value |
///
/// A field without the attribute does not compile, nor does one whose type names a cell or a
/// lock: a write through it would change the configuration with nothing marked. Fields are
/// compared by `PartialEq`, except by `by`, which is asked at every update and compares for
/// itself. Two fields that decide together are one value with a `by`.
///
/// A field of [`Watched`](super::Watched) sources, or one of a [`Tracked`](super::Tracked) value, marks
/// what it names at each change it hears of too. Neither takes `none`, a watched one takes no `by`,
/// and a tracked one no `layout` yet. The derive reads the written type: under an alias such a
/// field does not compile, for want of a `PartialEq`.
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not a render configuration",
    note = "add `#[derive(RenderConfig)]` to it and `#[affects(..)]` to each of its fields"
)]
pub trait RenderConfig {
    /// Swaps in each field of `next` that differs, and answers what the changes mark. What was
    /// replaced is left in `next`, for the caller to drop where user code may run.
    #[doc(hidden)]
    fn update(&mut self, next: &mut Self) -> RenderUpdateImpact;

    /// Calls `visit` with each field of [`Watched`](super::Watched) sources and each of a
    /// [`Tracked`](super::Tracked) value.
    #[doc(hidden)]
    fn visit_watched(&mut self, _visit: &mut dyn FnMut(&mut dyn Watches)) {}
}
