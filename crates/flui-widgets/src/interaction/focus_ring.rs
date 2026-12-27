//! [`FocusRing`] — the keyboard focus indicator — and the inherited
//! [`DefaultFocusRingStyle`] that themes it.
//!
//! The ring shows only while the enclosing [`Focus`]
//! has *visible* focus
//! ([`FocusNode::has_visible_focus`](flui_interaction::focus::FocusNode::has_visible_focus)): focus a key,
//! traversal or assistive technology moved or used. Focus a pointer press set
//! is not marked, so a click does not leave a ring behind it.

use std::fmt;
use std::rc::Rc;

use flui_foundation::CreationSite;
use flui_painting::styling::BoxDecoration;
use flui_view::impl_inherited_view;
use flui_view::prelude::*;

use super::focus::Focus;
use crate::DecoratedBox;

use flui_objects::FocusRingStyle;

/// Draws the keyboard focus indicator over `child` while the nearest
/// enclosing [`Focus`] has visible focus.
///
/// The ring is painted in front of the child and inside its bounds, so a
/// neighbour drawn later (the next row of a list with no gap) cannot cover
/// it. Its style is `style` when set, else the nearest
/// [`DefaultFocusRingStyle`], else [`FocusRingStyle::BUILT_IN`].
///
/// Place it below the `Focus` it marks:
///
/// ```no_run
/// # use flui_view::{BoxedView, IntoView, ViewExt};
/// # use flui_widgets::prelude::*;
/// # use flui_widgets::{Focus, FocusRing};
/// # let label = Text::new("Name");
/// # let _ = {
/// Focus::new(FocusRing::new(label))
/// # };
/// ```
///
/// Showing or hiding the ring changes only its paint: the child keeps its
/// elements and state.
#[derive(Clone, StatelessView)]
pub struct FocusRing {
    /// The subtree the ring outlines.
    pub child: BoxedView,
    /// The ring's style; `None` takes the inherited one.
    pub style: Option<FocusRingStyle>,
    #[view(site)]
    site: CreationSite,
}

impl FocusRing {
    /// A ring around `child` in the inherited style.
    #[must_use]
    #[track_caller]
    pub fn new(child: impl IntoView) -> Self {
        Self {
            child: child.into_view().boxed(),
            style: None,
            site: CreationSite::here(),
        }
    }

    /// Draw the ring in `style` rather than the inherited one.
    #[must_use]
    pub fn style(mut self, style: FocusRingStyle) -> Self {
        self.style = Some(style);
        self
    }
}

impl fmt::Debug for FocusRing {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FocusRing")
            .field("style", &self.style)
            .finish_non_exhaustive()
    }
}

impl StatelessView for FocusRing {
    /// The enclosing `Focus` rebuilds its dependents on every change of its
    /// node, a change of input modality included, so this reads the current
    /// visibility each time.
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let visible = Focus::maybe_of(ctx).is_some_and(|node| node.has_visible_focus());
        let style = self.style.unwrap_or_else(|| DefaultFocusRingStyle::of(ctx));
        let (outer, inner) = if visible {
            style.bands_inside()
        } else {
            (BoxDecoration::new(), BoxDecoration::new())
        };
        // The outer decoration paints after its child, so the outer band lies
        // over the inner band's outer part.
        DecoratedBox::new(outer).foreground().child(
            DecoratedBox::new(inner)
                .foreground()
                .child(self.child.clone()),
        )
    }
}

/// Gives every [`FocusRing`] below it, and every control that draws one, the
/// same ring style — what a design system's theme installs.
#[derive(Clone)]
pub struct DefaultFocusRingStyle {
    /// Shared with every control below that draws a ring, so each holds a
    /// pointer to the style instead of a copy.
    style: Rc<FocusRingStyle>,
    child: BoxedView,
    site: CreationSite,
}

impl DefaultFocusRingStyle {
    /// Provide `style` to the rings in `child`.
    #[must_use]
    #[track_caller]
    pub fn new(style: FocusRingStyle, child: impl IntoView) -> Self {
        Self {
            style: Rc::new(style),
            child: child.into_view().boxed(),
            site: CreationSite::here(),
        }
    }

    /// The style rings at `ctx` use: the nearest provided one, else
    /// [`FocusRingStyle::BUILT_IN`]. Registers a dependency, so a ring
    /// rebuilds when the provided style changes.
    #[must_use]
    pub fn of(ctx: &dyn BuildContext) -> FocusRingStyle {
        Self::shared(ctx).map_or(FocusRingStyle::BUILT_IN, |style| *style)
    }

    /// The nearest provided style, shared with its provider; `None` under
    /// no provider, where a ring uses [`FocusRingStyle::BUILT_IN`].
    /// Registers the dependency [`of`](Self::of) does.
    pub(crate) fn shared(ctx: &dyn BuildContext) -> Option<Rc<FocusRingStyle>> {
        ctx.depend_on::<Self, _>(|provider| Rc::clone(&provider.style))
    }
}

impl fmt::Debug for DefaultFocusRingStyle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DefaultFocusRingStyle")
            .field("style", &self.style)
            .finish_non_exhaustive()
    }
}

impl InheritedView for DefaultFocusRingStyle {
    type Data = FocusRingStyle;

    fn data(&self) -> &Self::Data {
        &self.style
    }

    fn child(&self) -> &BoxedView {
        &self.child
    }

    fn update_should_notify(&self, old: &Self) -> bool {
        self.style != old.style
    }
}

impl_inherited_view!(DefaultFocusRingStyle, site = site);
