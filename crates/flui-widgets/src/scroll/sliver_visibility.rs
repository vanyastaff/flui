//! [`SliverVisibility`] — show, hide or replace a sliver, with the switches
//! [`Visibility`](crate::Visibility) has.

use std::fmt;

use flui_foundation::CreationSite;
use flui_view::prelude::StatelessView;
use flui_view::{BoxedView, BuildContext, IntoView, ViewExt};

use crate::animated::TickerMode;
use crate::interaction::ExcludeFocus;
use crate::interaction::hidden_scope::HiddenScope;
use crate::scroll::{SliverIgnorePointer, SliverOffstage, SliverOpacity, SliverToBoxAdapter};

/// Shows, hides or replaces a **sliver** inside a [`Viewport`](crate::Viewport).
///
/// The sliver counterpart of [`Visibility`](crate::Visibility), composed of
/// the sliver proxies, in ascending cost:
///
/// 1. **Default:** a hidden sliver is replaced by
///    [`replacement`](Self::replacement), an empty [`SliverToBoxAdapter`]
///    unless set. The replacement takes the sliver's place in the element
///    tree, so the sliver's state survives only where the two reconcile (a
///    view of the same type at the same place, with no key or an equal one)
///    and is discarded everywhere else.
/// 2. **[`maintain_state`](Self::maintain_state):** the sliver stays in the
///    tree under a [`SliverOffstage`]: while hidden it is laid out but takes
///    no extent, paints nothing, takes no hits and publishes no semantics.
///    Its animations are muted by a [`TickerMode`] unless
///    [`maintain_animation`](Self::maintain_animation) keeps them running.
/// 3. **[`maintain_size`](Self::maintain_size):** the hidden sliver keeps
///    its extent under a [`SliverOpacity`] of `0.0` and a
///    [`SliverIgnorePointer`]. It is not painted, and
///    [`maintain_semantics`](Self::maintain_semantics) and
///    [`maintain_interactivity`](Self::maintain_interactivity) keep its
///    semantics and its hits.
///
/// In both retained modes the hidden sliver gives up focus through an
/// [`ExcludeFocus`]: a focused descendant loses the primary focus and
/// traversal skips the subtree, unless
/// [`maintain_focusability`](Self::maintain_focusability) keeps it focusable.
///
/// As on `Visibility`, `maintain_animation` and `maintain_focusability`
/// require `maintain_state`, `maintain_size` requires `maintain_animation`,
/// and `maintain_semantics` and `maintain_interactivity` each require
/// `maintain_size`; debug builds check the completed widget when it builds.
/// A change of `maintain_state`, `maintain_animation` or `maintain_size`
/// changes the wrapper's shape and remounts the sliver, losing its state.
#[derive(Clone, StatelessView)]
pub struct SliverVisibility {
    visible: bool,
    maintain_state: bool,
    maintain_animation: bool,
    maintain_size: bool,
    maintain_semantics: bool,
    maintain_focusability: bool,
    maintain_interactivity: bool,
    replacement: BoxedView,
    sliver: BoxedView,
    #[view(site)]
    site: CreationSite,
}

impl SliverVisibility {
    /// A `SliverVisibility` that shows `sliver`; hide it with
    /// [`visible`](Self::visible).
    #[track_caller]
    pub fn new(sliver: impl IntoView) -> Self {
        Self {
            visible: true,
            maintain_state: false,
            maintain_animation: false,
            maintain_size: false,
            maintain_semantics: false,
            maintain_focusability: false,
            maintain_interactivity: false,
            replacement: SliverToBoxAdapter::new().boxed(),
            sliver: sliver.into_view().boxed(),
            site: CreationSite::here(),
        }
    }

    /// Whether the sliver is shown (default `true`).
    #[must_use]
    pub fn visible(mut self, visible: bool) -> Self {
        self.visible = visible;
        self
    }

    /// Keep the hidden sliver in the tree, offstage, instead of replacing it
    /// (default `false`).
    #[must_use]
    pub fn maintain_state(mut self, maintain_state: bool) -> Self {
        self.maintain_state = maintain_state;
        self
    }

    /// Keep the hidden sliver's animations running (default `false`).
    ///
    /// Requires `maintain_state`.
    #[must_use]
    pub fn maintain_animation(mut self, maintain_animation: bool) -> Self {
        self.maintain_animation = maintain_animation;
        self
    }

    /// Keep the hidden sliver's extent in the scroll view (default `false`).
    ///
    /// Requires `maintain_animation`.
    #[must_use]
    pub fn maintain_size(mut self, maintain_size: bool) -> Self {
        self.maintain_size = maintain_size;
        self
    }

    /// Keep the hidden sliver's semantics published (default `false`).
    ///
    /// Requires `maintain_size`, so the published nodes keep the sliver's
    /// geometry. This lets no pointer reach the sliver.
    #[must_use]
    pub fn maintain_semantics(mut self, maintain_semantics: bool) -> Self {
        self.maintain_semantics = maintain_semantics;
        self
    }

    /// Keep the hidden sliver's descendants focusable (default `false`).
    ///
    /// Requires `maintain_state`. Without it, hiding a retained sliver
    /// clears a primary focus inside it to `None`, as [`ExcludeFocus`] does.
    #[must_use]
    pub fn maintain_focusability(mut self, maintain_focusability: bool) -> Self {
        self.maintain_focusability = maintain_focusability;
        self
    }

    /// Let pointers reach the hidden sliver (default `false`).
    ///
    /// Requires `maintain_size`: a sliver that takes no extent has nothing
    /// to hit.
    #[must_use]
    pub fn maintain_interactivity(mut self, maintain_interactivity: bool) -> Self {
        self.maintain_interactivity = maintain_interactivity;
        self
    }

    /// The sliver shown while hidden when `maintain_state` is `false`
    /// (default an empty [`SliverToBoxAdapter`]).
    #[must_use]
    pub fn replacement(mut self, replacement: impl IntoView) -> Self {
        self.replacement = replacement.into_view().boxed();
        self
    }
}

impl fmt::Debug for SliverVisibility {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SliverVisibility")
            .field("visible", &self.visible)
            .field("maintain_state", &self.maintain_state)
            .field("maintain_animation", &self.maintain_animation)
            .field("maintain_size", &self.maintain_size)
            .field("maintain_semantics", &self.maintain_semantics)
            .field("maintain_focusability", &self.maintain_focusability)
            .field("maintain_interactivity", &self.maintain_interactivity)
            .finish_non_exhaustive()
    }
}

impl StatelessView for SliverVisibility {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        debug_assert!(
            self.maintain_state || !self.maintain_animation,
            "maintain_animation requires maintain_state"
        );
        debug_assert!(
            self.maintain_animation || !self.maintain_size,
            "maintain_size requires maintain_animation"
        );
        debug_assert!(
            self.maintain_size || !self.maintain_interactivity,
            "maintain_interactivity requires maintain_size"
        );
        debug_assert!(
            self.maintain_size || !self.maintain_semantics,
            "maintain_semantics requires maintain_size"
        );
        debug_assert!(
            self.maintain_state || !self.maintain_focusability,
            "maintain_focusability requires maintain_state"
        );

        let hidden = !self.visible;
        // A retained sliver stays in the focus tree; the wrapper keeps its
        // place across a change of `visible`, so a toggle keeps the state.
        let focusable_sliver = || {
            ExcludeFocus::new(self.sliver.clone())
                .sliver()
                .excluding(hidden && !self.maintain_focusability)
                .boxed()
        };
        let result: BoxedView = if self.maintain_size {
            let opacity = if hidden { 0.0 } else { 1.0 };
            SliverOpacity::new(opacity)
                .always_include_semantics(self.maintain_semantics)
                .child(HiddenScope::new(
                    hidden,
                    SliverIgnorePointer::new(hidden && !self.maintain_interactivity)
                        .child(focusable_sliver())
                        .boxed(),
                ))
                .boxed()
        } else if self.maintain_state {
            let sliver = if self.maintain_animation {
                focusable_sliver()
            } else {
                TickerMode::new(focusable_sliver())
                    .enabled(self.visible)
                    .boxed()
            };
            SliverOffstage::new(hidden).child(sliver).boxed()
        } else if self.visible {
            self.sliver.clone()
        } else {
            self.replacement.clone()
        };
        result
    }
}
