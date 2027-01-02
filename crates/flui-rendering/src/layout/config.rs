//! What a render object is configured with, and what a change of it marks.

use super::{Leaves, Recall, Watches};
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
/// | `#[affects(part)]` | what the part, a configuration of its own, says of the change |
/// | `#[affects(part = effect)]` | the same for a part in an `Option`, and `effect`, one of the first five, where it arrives or leaves |
///
/// A field without the attribute does not compile, nor does one whose type names a cell or a
/// lock: a write through it would change the configuration with nothing marked. Fields are
/// compared by `PartialEq`, except by `by`, which is asked at every update and compares for
/// itself. Two fields that decide together are one value with a `by`.
///
/// A field of [`Watched`](super::Watched) sources, or one of a [`Tracked`](super::Tracked) value, marks
/// what it names at each change it hears of too, and one of a [`Stated`](super::Stated) value as its
/// track settles. None of them takes `none`, and a watched one takes no `by`. The derive reads the
/// written type: under an alias such a field does not compile, for want of a `PartialEq`.
///
/// `#[remembers(M)]` on the struct names the [`Memory`](super::Memory) its node keeps from frame to frame,
/// which a layout reads and answers through its [`LayoutContext`](super::LayoutContext). That of a
/// part is not kept.
///
/// `#[keeps(G)]` on the struct names what a layout leaves for the hooks beside where the children lie:
/// the edges of rows it draws lines along. The body gives it to
/// [`LayoutContext::keep`](super::LayoutContext::keep), and a hook reads it by
/// [`LaidOutNode::kept`](super::LaidOutNode::kept). That of a part is not kept
/// either.
///
/// A part listens and reads its animations as a whole does, and its [`Render`](super::Render), if it
/// has one, is not asked: the hooks of the whole say what of the part they use.
///
/// ```
/// use flui_rendering::RenderUpdateImpact;
/// use flui_rendering::layout::RenderConfig;
///
/// #[derive(RenderConfig)]
/// struct Label {
///     #[affects(semantics)]
///     text: &'static str,
/// }
///
/// #[derive(RenderConfig)]
/// struct Control {
///     #[affects(part = semantics)]
///     label: Option<Label>,
/// }
///
/// let mut control = Control { label: None };
/// let mut next = Control { label: Some(Label { text: "Save" }) };
/// assert_eq!(control.update(&mut next), RenderUpdateImpact::SEMANTICS);
/// ```
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not a render configuration",
    note = "add `#[derive(RenderConfig)]` to it and `#[affects(..)]` to each of its fields"
)]
pub trait RenderConfig {
    /// What a node keeps for the memory `#[remembers(..)]` names, or `()`.
    #[doc(hidden)]
    type Recall: Recall;

    /// What the last layout left for the hooks: an `Option` of what `#[keeps(..)]` names, or `()`.
    #[doc(hidden)]
    type Left: Leaves;

    /// Swaps in each field of `next` that differs, and answers what the changes mark. What was
    /// replaced is left in `next`, for the caller to drop where user code may run.
    #[doc(hidden)]
    fn update(&mut self, next: &mut Self) -> RenderUpdateImpact;

    /// Calls `visit` with each field of [`Watched`](super::Watched) sources and each of a
    /// [`Tracked`](super::Tracked) or a [`Stated`](super::Stated) value.
    #[doc(hidden)]
    fn visit_watched(&mut self, _visit: &mut dyn FnMut(&mut dyn Watches)) {}
}

impl<T: RenderConfig> RenderConfig for Box<T> {
    type Recall = T::Recall;
    type Left = T::Left;

    fn update(&mut self, next: &mut Self) -> RenderUpdateImpact {
        T::update(self, next)
    }

    fn visit_watched(&mut self, visit: &mut dyn FnMut(&mut dyn Watches)) {
        T::visit_watched(self, visit);
    }
}

/// A part of a configuration that may be absent, as `#[derive(RenderConfig)]` writes it.
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not a part that may be absent",
    note = "`#[affects(part = ..)]` is for an `Option` of a configuration; one that is always there takes `#[affects(part)]`"
)]
#[doc(hidden)]
pub trait OptionalPart {
    /// Updates a part that stays, and swaps in one that arrives or leaves, which marks `presence`.
    fn update_part(&mut self, next: &mut Self, presence: RenderUpdateImpact) -> RenderUpdateImpact;

    fn visit_part(&mut self, visit: &mut dyn FnMut(&mut dyn Watches));
}

impl<T: RenderConfig> OptionalPart for Option<T> {
    fn update_part(&mut self, next: &mut Self, presence: RenderUpdateImpact) -> RenderUpdateImpact {
        match (&mut *self, &mut *next) {
            (Some(shown), Some(next)) => shown.update(next),
            (None, None) => RenderUpdateImpact::NONE,
            _ => {
                std::mem::swap(self, next);
                presence
            }
        }
    }

    fn visit_part(&mut self, visit: &mut dyn FnMut(&mut dyn Watches)) {
        if let Some(part) = self {
            part.visit_watched(visit);
        }
    }
}
