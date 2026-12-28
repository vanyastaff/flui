//! [`InheritedTheme`], [`CapturedThemes`], and [`InheritedThemeCapture`].
//!
//! When a widget inside a local theme override opens a popup (a dialog, menu,
//! or sheet), the popup mounts on the navigator's `Overlay` outside the
//! opening widget's subtree. Any [`InheritedTheme`] wrapped in
//! [`InheritedThemeCapture`] records itself into the ambient
//! [`CapturedThemes`] chain, which [`PageHandle::of`](crate::PageHandle::of)
//! captures and replays around popups pushed through that handle.

use std::any::{Any, TypeId};
use std::fmt;
use std::rc::Rc;

use flui_foundation::CreationSite;
use flui_view::prelude::*;
use flui_view::{BoxedView, BuildContext, InheritedView, impl_inherited_view};

/// Wraps a subtree in one captured [`InheritedTheme`].
type WrapTheme = Rc<dyn Fn(&dyn BuildContext, BoxedView) -> BoxedView>;

/// An [`InheritedView`] that defines visual properties (colors, text
/// styles, etc.) which the subtree it wraps depends on, and that knows how to
/// re-wrap an arbitrary child in a fresh copy of itself.
pub trait InheritedTheme: InheritedView {
    /// Return a widget that wraps `child` in a fresh copy of this theme.
    fn wrap(&self, ctx: &dyn BuildContext, child: BoxedView) -> BoxedView;
}

#[derive(Clone)]
struct ThemeEntry {
    type_id: TypeId,
    data: Rc<dyn Any>,
    same_data: fn(&dyn Any, &dyn Any) -> bool,
    wrap: WrapTheme,
}

impl ThemeEntry {
    fn same(&self, other: &Self) -> bool {
        self.type_id == other.type_id
            && (Rc::ptr_eq(&self.data, &other.data) || (self.same_data)(&*self.data, &*other.data))
    }
}

/// The set of active [`InheritedTheme`] overrides captured from a
/// [`BuildContext`], deduplicated by theme type with inner overrides winning.
#[derive(Clone, Default)]
pub struct CapturedThemes {
    entries: Rc<Vec<ThemeEntry>>,
}

impl fmt::Debug for CapturedThemes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CapturedThemes")
            .field("count", &self.entries.len())
            .finish()
    }
}

impl CapturedThemes {
    /// Capture all [`InheritedTheme`] overrides active at `ctx`, registering a
    /// dependency so the caller updates when an ambient theme value changes.
    #[must_use]
    pub fn capture(ctx: &dyn BuildContext) -> Self {
        ctx.depend_on::<CapturedThemesScope, _>(|scope| scope.themes.clone())
            .unwrap_or_default()
    }

    /// Capture all [`InheritedTheme`] overrides active at `ctx` without
    /// registering a rebuild dependency.
    #[must_use]
    pub fn peek(ctx: &dyn BuildContext) -> Self {
        ctx.get::<CapturedThemesScope, _>(|scope| scope.themes.clone())
            .unwrap_or_default()
    }

    /// Whether no theme overrides were captured.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Wrap `child` in every captured theme override, outermost to innermost,
    /// and re-install the captured chain inside the wrapped subtree so nested
    /// popups opened from inside `child` inherit every captured theme without
    /// requiring each [`InheritedTheme::wrap`] implementation to re-wrap
    /// [`InheritedThemeCapture`] manually.
    #[must_use]
    #[track_caller]
    pub fn wrap(&self, ctx: &dyn BuildContext, child: BoxedView) -> BoxedView {
        if self.entries.is_empty() {
            return child;
        }
        let merged = self.entries.iter().fold(Self::capture(ctx), |acc, entry| {
            acc.with_entry(entry.clone())
        });
        let seeded = CapturedThemesScope {
            themes: merged,
            child,
            site: CreationSite::here(),
        }
        .boxed();
        // `entries` is ordered outermost -> innermost; folding from the back
        // places the innermost override closest to `child`.
        self.entries
            .iter()
            .rev()
            .fold(seeded, |acc, entry| (entry.wrap)(ctx, acc))
    }

    fn with_entry(&self, entry: ThemeEntry) -> Self {
        let mut next: Vec<ThemeEntry> = self
            .entries
            .iter()
            .filter(|existing| existing.type_id != entry.type_id)
            .cloned()
            .collect();
        next.push(entry);
        Self {
            entries: Rc::new(next),
        }
    }

    fn same(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.entries, &other.entries)
            || (self.entries.len() == other.entries.len()
                && self
                    .entries
                    .iter()
                    .zip(other.entries.iter())
                    .all(|(a, b)| a.same(b)))
    }

    /// Reset the ambient [`CapturedThemes`] chain at a [`Navigator`](super::Navigator)'s
    /// overlay boundary so themes mounted *above* the navigator remain live
    /// through inheritance rather than being frozen onto open popups.
    #[must_use]
    #[track_caller]
    pub(crate) fn boundary(child: impl IntoView) -> BoxedView {
        CapturedThemesScope {
            themes: Self::default(),
            child: child.into_view().boxed(),
            site: CreationSite::here(),
        }
        .boxed()
    }
}

impl PartialEq for CapturedThemes {
    fn eq(&self, other: &Self) -> bool {
        self.same(other)
    }
}

impl Eq for CapturedThemes {}

/// Publishes one [`InheritedTheme`] into the ambient [`CapturedThemes`] chain
/// so popups opened from descendants inherit it across overlay boundaries.
#[derive(Clone, StatelessView)]
pub struct InheritedThemeCapture {
    entry: ThemeEntry,
    child: BoxedView,
    #[view(site)]
    site: CreationSite,
}

impl fmt::Debug for InheritedThemeCapture {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("InheritedThemeCapture")
            .finish_non_exhaustive()
    }
}

impl InheritedThemeCapture {
    /// Record `T`'s current `data` into the ambient [`CapturedThemes`] chain
    /// for `child`.
    #[must_use]
    #[track_caller]
    pub fn new<T, D>(
        data: Rc<D>,
        wrap: impl Fn(&Rc<D>, &dyn BuildContext, BoxedView) -> BoxedView + 'static,
        child: impl IntoView,
    ) -> Self
    where
        T: InheritedTheme + 'static,
        D: PartialEq + 'static,
    {
        let data_for_wrap = Rc::clone(&data);
        let entry = ThemeEntry {
            type_id: TypeId::of::<T>(),
            data,
            same_data: |a, b| {
                a.downcast_ref::<D>()
                    .zip(b.downcast_ref::<D>())
                    .is_some_and(|(a, b)| a == b)
            },
            wrap: Rc::new(move |ctx, child| wrap(&data_for_wrap, ctx, child)),
        };
        Self {
            entry,
            child: child.into_view().boxed(),
            site: CreationSite::here(),
        }
    }
}

impl StatelessView for InheritedThemeCapture {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let parent = CapturedThemes::capture(ctx);
        let themes = parent.with_entry(self.entry.clone());
        CapturedThemesScope {
            themes,
            child: self.child.clone(),
            site: self.site,
        }
    }
}

#[derive(Clone)]
struct CapturedThemesScope {
    themes: CapturedThemes,
    child: BoxedView,
    site: CreationSite,
}

impl InheritedView for CapturedThemesScope {
    type Data = CapturedThemes;

    fn data(&self) -> &Self::Data {
        &self.themes
    }

    fn child(&self) -> &BoxedView {
        &self.child
    }

    fn update_should_notify(&self, old: &Self) -> bool {
        !self.themes.same(&old.themes)
    }
}

impl_inherited_view!(CapturedThemesScope, site = site);
