//! [`DefaultTextBreaks`]: inside which words the lines of the texts below end.

use flui_foundation::CreationSite;
use flui_painting::typography::{Hyphens, WordBreak};
use flui_view::impl_inherited_view;
use flui_view::prelude::*;

/// The [`Hyphens`] and the [`WordBreak`] of the [`Text`](crate::Text)s below that name none.
///
/// They belong to the languages of an application, so they are said once, around all of it. They reach
/// every text of the subtree, through whatever components stand between: a
/// [`DefaultTextStyle`](crate::DefaultTextStyle) and a [`DefaultTextLimits`](crate::DefaultTextLimits)
/// say nothing of them. A `DefaultTextBreaks` inside this one takes its place, and
/// [`merge`](Self::merge) makes one that changes one of the two. A text's own
/// [`hyphens`](crate::Text::hyphens) or [`word_break`](crate::Text::word_break) wins over it.
///
/// ```rust
/// # use flui_widgets::prelude::*;
/// # use flui_painting::typography::{Hyphens, WordBreak};
/// // Korean keeps its words whole; long words of German and English are hyphenated.
/// let _ = DefaultTextBreaks::new(Text::new("안녕하세요"))
///     .word_break(WordBreak::KeepHangul)
///     .hyphens(Hyphens::Auto);
/// ```
#[derive(Clone)]
pub struct DefaultTextBreaks {
    breaks: TextBreaks,
    child: BoxedView,
    site: CreationSite,
}

/// What a text that sets neither falls back to.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct TextBreaks {
    pub(crate) hyphens: Option<Hyphens>,
    pub(crate) word_break: Option<WordBreak>,
}

impl DefaultTextBreaks {
    /// The texts of `child` break as [`hyphens`](Self::hyphens) and [`word_break`](Self::word_break)
    /// say, and as if there were no scope where neither is named.
    #[track_caller]
    pub fn new(child: impl IntoView) -> Self {
        Self {
            breaks: TextBreaks::default(),
            child: BoxedView::new(child.into_view()),
            site: CreationSite::here(),
        }
    }

    /// The breaks around `ctx`, for `child`: name the one that differs.
    ///
    /// It reads them in the build it is called in, which runs again when they change.
    #[track_caller]
    pub fn merge(ctx: &dyn BuildContext, child: impl IntoView) -> Self {
        Self {
            breaks: ctx.depend_on::<Self, _>(Self::breaks).unwrap_or_default(),
            child: BoxedView::new(child.into_view()),
            site: CreationSite::here(),
        }
    }

    /// Which words a line below may end inside of, and whether it shows a hyphen there.
    #[must_use]
    pub fn hyphens(mut self, hyphens: Hyphens) -> Self {
        self.breaks.hyphens = Some(hyphens);
        self
    }

    /// Inside which words of East Asian scripts a line below may end.
    #[must_use]
    pub fn word_break(mut self, word_break: WordBreak) -> Self {
        self.breaks.word_break = Some(word_break);
        self
    }

    /// What a descendant `Text` reads.
    pub(crate) fn breaks(&self) -> TextBreaks {
        self.breaks
    }
}

impl std::fmt::Debug for DefaultTextBreaks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DefaultTextBreaks")
            .field("breaks", &self.breaks)
            .finish_non_exhaustive()
    }
}

impl InheritedView for DefaultTextBreaks {
    type Data = Self;

    fn data(&self) -> &Self::Data {
        self
    }

    fn child(&self) -> &BoxedView {
        &self.child
    }

    fn update_should_notify(&self, old: &Self) -> bool {
        self.breaks != old.breaks
    }
}

impl_inherited_view!(DefaultTextBreaks, site = site);
