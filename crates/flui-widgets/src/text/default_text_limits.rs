//! [`DefaultTextLimits`]: how many lines the texts below keep, and what they do with the rest.

use flui_foundation::CreationSite;
use flui_painting::typography::TextOverflow;
use flui_view::impl_inherited_view;
use flui_view::prelude::*;

/// The line limit and the [`TextOverflow`] of the [`Text`](crate::Text)s below that name none.
///
/// They reach every text of the subtree, through whatever components stand between: a `Card`, a list
/// row or a button sets the style of its texts with a [`DefaultTextStyle`](crate::DefaultTextStyle),
/// which says nothing of their limits. A `DefaultTextLimits` inside this one takes its place, and
/// [`merge`](Self::merge) makes one that changes a single limit. A text's own
/// [`max_lines`](crate::Text::max_lines) or [`overflow`](crate::Text::overflow) wins over it.
///
/// ```rust
/// # use flui_widgets::prelude::*;
/// # use flui_painting::typography::TextOverflow;
/// // Every label of the toolbar stays on one line and ends in an ellipsis.
/// let _ = DefaultTextLimits::new(
///     1,
///     TextOverflow::Ellipsis,
///     Row::new((Text::new("Cut"), Text::new("Copy as Markdown"))),
/// );
/// ```
#[derive(Clone)]
pub struct DefaultTextLimits {
    limits: TextLimits,
    child: BoxedView,
    site: CreationSite,
}

/// What a text that sets neither falls back to.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct TextLimits {
    pub(crate) max_lines: Option<u32>,
    pub(crate) overflow: Option<TextOverflow>,
}

impl DefaultTextLimits {
    /// The texts below keep `max_lines` lines, all of them where that is zero, and do `overflow` with
    /// what their box cannot show.
    #[track_caller]
    pub fn new(max_lines: u32, overflow: TextOverflow, child: impl IntoView) -> Self {
        Self {
            limits: TextLimits {
                max_lines: Some(max_lines),
                overflow: Some(overflow),
            },
            child: BoxedView::new(child.into_view()),
            site: CreationSite::here(),
        }
    }

    /// The limits around `ctx`, for `child`: name with [`max_lines`](Self::max_lines) or
    /// [`overflow`](Self::overflow) the one that differs.
    ///
    /// It reads them in the build it is called in, which runs again when they change.
    #[track_caller]
    pub fn merge(ctx: &dyn BuildContext, child: impl IntoView) -> Self {
        Self {
            limits: ctx.depend_on::<Self, _>(Self::limits).unwrap_or_default(),
            child: BoxedView::new(child.into_view()),
            site: CreationSite::here(),
        }
    }

    /// The most lines a text below keeps. Zero is no limit.
    #[must_use]
    pub fn max_lines(mut self, max_lines: u32) -> Self {
        self.limits.max_lines = Some(max_lines);
        self
    }

    /// What a text below does with what its box cannot show.
    #[must_use]
    pub fn overflow(mut self, overflow: TextOverflow) -> Self {
        self.limits.overflow = Some(overflow);
        self
    }

    /// What a descendant `Text`, and a table that measures some, reads.
    pub(crate) fn limits(&self) -> TextLimits {
        self.limits
    }
}

impl std::fmt::Debug for DefaultTextLimits {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DefaultTextLimits")
            .field("limits", &self.limits)
            .finish_non_exhaustive()
    }
}

impl InheritedView for DefaultTextLimits {
    type Data = Self;

    fn data(&self) -> &Self::Data {
        self
    }

    fn child(&self) -> &BoxedView {
        &self.child
    }

    fn update_should_notify(&self, old: &Self) -> bool {
        self.limits != old.limits
    }
}

impl_inherited_view!(DefaultTextLimits, site = site);
