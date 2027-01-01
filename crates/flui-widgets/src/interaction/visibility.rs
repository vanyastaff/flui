//! [`Visibility`] — show or hide a child, with optional state preservation.

use std::fmt;

use flui_foundation::CreationSite;
use flui_view::prelude::StatelessView;
use flui_view::{BoxedView, BuildContext, IntoView, ViewExt};

use crate::IgnorePointer;
use crate::animated::TickerMode;
use crate::interaction::hidden_scope::HiddenScope;
use crate::interaction::{ExcludeFocus, Offstage, VisibilityGate};
use crate::layout::SizedBox;

/// Controls whether its child is shown, hidden, or hidden while keeping its
/// state alive in the element tree.
///
/// The three operating modes, in ascending cost:
///
/// 1. **Default (`maintain_state = false`):** when `visible` is `true` the
///    child is present in the tree; when `false` the child is replaced by
///    `replacement` (default [`SizedBox::shrink`]), which takes the child's
///    place in the element tree: the child's state survives only where the
///    two reconcile (a view of the same type at the same place, with no key
///    or an equal one) and is discarded everywhere else.
///
/// 2. **State-preserving (`maintain_state = true`):** the child is always in
///    the tree, wrapped in an [`Offstage`] widget whose `offstage` flag is the
///    inverse of `visible`. By default, an inner [`TickerMode`] also mutes
///    descendant animations while hidden. This keeps the child's state alive
///    and allows it to snap back to its last state when made visible again.
///    Paint and hit-testing are suppressed by `Offstage` when hidden.
///    Hidden focus behavior is configured by [`ExcludeFocus`].
///
/// 3. **Size-preserving (`maintain_size = true`, requires
///    `maintain_animation = true`):** the child keeps its full layout size
///    while hidden. Paint, semantics, pointer events and focus are suppressed
///    independently; `maintain_semantics`, `maintain_interactivity` and
///    `maintain_focusability` opt into their respective retained behavior.
///
/// **Current limits:**
/// - `maintainAnimation` controls descendants registered through an ambient
///   `AnimationRegistryScope`, as a production `UiRuntime` root provides (it auto-wraps the
///   attached root view in one — see `flui_app`'s UI runtime attach path). Without
///   an ambient scope, FLUI's `TickerMode` intentionally passes its child
///   through so an undriven nested registry cannot swallow wall-clock
///   fallback animations.
/// - There is no visibility scope widget for descendants to query (no
///   equivalent query API yet).
#[derive(Clone, StatelessView)]
pub struct Visibility {
    visible: bool,
    maintain_state: bool,
    maintain_animation: bool,
    maintain_size: bool,
    maintain_semantics: bool,
    maintain_focusability: bool,
    maintain_interactivity: bool,
    replacement: BoxedView,
    child: BoxedView,
    #[view(site)]
    site: CreationSite,
}

impl Visibility {
    /// A `Visibility` that shows `child` by default.
    ///
    /// Toggle visibility with [`.visible()`](Self::visible).
    #[track_caller]
    pub fn new(child: impl IntoView) -> Self {
        Self {
            visible: true,
            maintain_state: false,
            maintain_animation: false,
            maintain_size: false,
            maintain_semantics: false,
            maintain_focusability: false,
            maintain_interactivity: false,
            replacement: SizedBox::shrink().boxed(),
            child: child.into_view().boxed(),
            site: CreationSite::here(),
        }
    }

    /// Whether the child is currently visible (default `true`).
    #[must_use]
    pub fn visible(mut self, visible: bool) -> Self {
        self.visible = visible;
        self
    }

    /// Keep the child in the element tree when it is not visible, using
    /// [`Offstage`] to suppress paint and hit-testing (default `false`).
    ///
    /// When `false` (the default), the child is replaced by `replacement`
    /// while not visible, which discards its state wherever the two do not
    /// reconcile (see [`Visibility`]).
    #[must_use]
    pub fn maintain_state(mut self, maintain_state: bool) -> Self {
        self.maintain_state = maintain_state;
        self
    }

    /// Keep descendant animations running while the child is hidden (default
    /// `false`).
    ///
    /// Requires `maintain_state = true`. Debug builds check this invariant when
    /// the completed widget builds, so either builder method may be called
    /// first. Dynamically changing this flag can change the wrapper shape,
    /// remount the child, and lose its state.
    ///
    /// Animation muting applies to descendants registered through an ambient
    /// `AnimationRegistryScope`; a production `UiRuntime` root provides that scope
    /// automatically (there is no `AppBinding` — that type was retired).
    #[must_use]
    pub fn maintain_animation(mut self, maintain_animation: bool) -> Self {
        self.maintain_animation = maintain_animation;
        self
    }

    /// Keep retained descendants focusable while the child is hidden (default
    /// `false`).
    ///
    /// Requires `maintain_state = true` and is only effective while hidden.
    /// With the default `false`, hiding a retained subtree clears its primary
    /// focus to `None`; FLUI does not yet fall back to the enclosing scope's
    /// previously-focused child.
    #[must_use]
    pub fn maintain_focusability(mut self, maintain_focusability: bool) -> Self {
        self.maintain_focusability = maintain_focusability;
        self
    }

    /// Keep the child occupying its space while hidden, instead of collapsing
    /// it away.
    ///
    /// Requires `maintain_animation = true` (and so `maintain_state = true`).
    /// With this set the child is
    /// laid out exactly as if visible and merely not painted, which is what
    /// makes [`maintain_interactivity`](Self::maintain_interactivity)
    /// meaningful: there is still a box in the tree for a pointer to land on.
    #[must_use]
    pub fn maintain_size(mut self, maintain_size: bool) -> Self {
        self.maintain_size = maintain_size;
        self
    }

    /// Keep hidden children in the accessibility tree (default `false`).
    ///
    /// Requires `maintain_size = true`, so retained semantics keeps the child's
    /// normal layout geometry. Debug builds check the completed configuration,
    /// allowing either builder method to be called first. This does not enable
    /// pointer events or focus while hidden.
    #[must_use]
    pub fn maintain_semantics(mut self, maintain_semantics: bool) -> Self {
        self.maintain_semantics = maintain_semantics;
        self
    }

    /// Allow pointer events to reach the child even when it is not visible.
    ///
    /// Requires `maintain_size = true` — without it the hidden child occupies
    /// no space, so there is nothing for a pointer to hit and the flag has
    /// nothing to act on. Debug builds check that invariant in `build`.
    #[must_use]
    pub fn maintain_interactivity(mut self, maintain_interactivity: bool) -> Self {
        self.maintain_interactivity = maintain_interactivity;
        self
    }

    /// The widget to show when `visible` is `false` and `maintain_state` is
    /// `false` (default [`SizedBox::shrink`]).
    #[must_use]
    pub fn replacement(mut self, replacement: impl IntoView) -> Self {
        self.replacement = replacement.into_view().boxed();
        self
    }
}

impl fmt::Debug for Visibility {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Visibility")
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

impl StatelessView for Visibility {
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

        //   result = ExcludeFocus(excluding: !visible && !maintainFocusability, child)
        //   if (maintainSize)  → _Visibility(visible, IgnorePointer(
        //                            ignoring: !visible && !maintainInteractivity, result))
        //   else if maintainState → Offstage(offstage: !visible,
        //                              TickerMode(enabled: visible, result))
        //                            (TickerMode skipped when maintainAnimation)
        //   else                  → visible ? child : replacement
        //
        // Note the last arm reads `child`, not `result`: the focus wrapper is
        // discarded there.
        let focusable_child = || {
            ExcludeFocus::new(self.child.clone())
                .excluding(!self.visible && !self.maintain_focusability)
                .into_view()
                .boxed()
        };

        let result: BoxedView = if self.maintain_size {
            // The child stays laid out at full size and merely stops being
            // painted, so `maintain_interactivity` decides whether pointers
            // still reach it.
            VisibilityGate::new()
                .visible(self.visible)
                .maintain_semantics(self.maintain_semantics)
                .child(HiddenScope::new(
                    !self.visible,
                    IgnorePointer::new()
                        .ignoring(!self.visible && !self.maintain_interactivity)
                        .child(focusable_child())
                        .boxed(),
                ))
                .boxed()
        } else if self.maintain_state {
            let child = if self.maintain_animation {
                focusable_child()
            } else {
                TickerMode::new(focusable_child())
                    .enabled(self.visible)
                    .into_view()
                    .boxed()
            };
            // `Offstage` is a fresh struct (not yet boxed), so `.boxed()` wraps
            // it once — correct.
            Offstage::new().offstage(!self.visible).child(child).boxed()
        } else if self.visible {
            // The stored child is already type-erased for this return path.
            self.child.clone()
        } else {
            // The stored replacement is already type-erased for this return path.
            self.replacement.clone()
        };
        result
    }
}
