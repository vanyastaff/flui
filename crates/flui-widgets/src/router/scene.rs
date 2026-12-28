//! Adaptive [`SceneStrategy`] projection over a [`Router`]'s single flat stack
//! `Vec<R>` (Compose Navigation 3-inspired Single-Pane to List-Detail layout).

use std::fmt;
use std::rc::Rc;

use flui_foundation::CreationSite;
use flui_view::BoxedView;
use flui_view::element::ElementKind;
use flui_view::prelude::*;

use crate::navigator::lifecycle::Terminal;
use crate::{Expanded, LayoutBuilder, Row, SizedBox};

use super::routable::Routable;
use super::router::Router;

/// One visual scene projected from the top of a router's flat stack `Vec<R>`.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Scene<R> {
    /// A single full-width page.
    Single(R),
    /// Two side-by-side panes (for example, a list pane beside its detail pane).
    TwoPane {
        /// The leading/primary route (typically the entry below the top).
        primary: R,
        /// The trailing/secondary route (typically the top entry).
        secondary: R,
    },
}

/// Projects a router's flat stack `Vec<R>` into a [`Scene<R>`] for the current
/// `available_width` in logical pixels.
pub trait SceneStrategy<R: Routable>: 'static {
    /// Resolve which route(s) of `stack` (bottom to top) should be shown at
    /// `available_width`, or `None` when `stack` is empty.
    fn resolve(&self, stack: &[R], available_width: f64) -> Option<Scene<R>>;
}

/// Always shows only the top route on the stack as [`Scene::Single`].
#[derive(Debug, Clone, Copy, Default)]
pub struct SinglePaneStrategy;

impl<R: Routable> SceneStrategy<R> for SinglePaneStrategy {
    fn resolve(&self, stack: &[R], _available_width: f64) -> Option<Scene<R>> {
        stack.last().cloned().map(Scene::Single)
    }
}

/// Projects the top two stack entries side by side as [`Scene::TwoPane`] when
/// `available_width >= breakpoint` and `is_pair(primary, secondary)` returns
/// `true`; otherwise falls back to [`Scene::Single`] of the top entry.
#[derive(Clone)]
pub struct ListDetailStrategy<F> {
    breakpoint: f64,
    is_pair: F,
}

impl<F> fmt::Debug for ListDetailStrategy<F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ListDetailStrategy")
            .field("breakpoint", &self.breakpoint)
            .finish_non_exhaustive()
    }
}

impl<F> ListDetailStrategy<F> {
    /// Create a list-detail strategy active at widths `>= breakpoint` (in
    /// logical pixels) whenever `is_pair(below_top, top)` holds.
    #[must_use]
    pub const fn new(breakpoint: f64, is_pair: F) -> Self {
        Self {
            breakpoint,
            is_pair,
        }
    }
}

impl<R, F> SceneStrategy<R> for ListDetailStrategy<F>
where
    R: Routable,
    F: Fn(&R, &R) -> bool + 'static,
{
    fn resolve(&self, stack: &[R], available_width: f64) -> Option<Scene<R>> {
        let top = stack.last()?;
        if available_width >= self.breakpoint
            && stack.len() >= 2
            && let Some(below) = stack.get(stack.len() - 2)
            && (self.is_pair)(below, top)
        {
            return Some(Scene::TwoPane {
                primary: below.clone(),
                secondary: top.clone(),
            });
        }
        Some(Scene::Single(top.clone()))
    }
}

type ScenePageBuilder<R> = Rc<dyn Fn(&R, &dyn BuildContext) -> BoxedView>;

/// Renders the enclosing [`Router<R>`]'s flat stack through a
/// [`SceneStrategy<R>`], automatically adapting between [`Scene::Single`] and
/// [`Scene::TwoPane`] as layout width or stack state changes.
pub struct AdaptiveRouterScene<R: Routable> {
    strategy: Terminal<Rc<dyn SceneStrategy<R>>>,
    page: Terminal<ScenePageBuilder<R>>,
    primary_flex: i32,
    secondary_flex: i32,
    site: CreationSite,
}

impl<R: Routable> Drop for AdaptiveRouterScene<R> {
    fn drop(&mut self) {
        let strategy = self.strategy.withdraw();
        let page = self.page.withdraw();
        drop((strategy, page));
    }
}

impl<R: Routable> Clone for AdaptiveRouterScene<R> {
    fn clone(&self) -> Self {
        Self {
            strategy: Terminal::new(Rc::clone(&self.strategy)),
            page: Terminal::new(Rc::clone(&self.page)),
            primary_flex: self.primary_flex,
            secondary_flex: self.secondary_flex,
            site: self.site,
        }
    }
}

impl<R: Routable> fmt::Debug for AdaptiveRouterScene<R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AdaptiveRouterScene")
            .field("route_type", &std::any::type_name::<R>())
            .field("primary_flex", &self.primary_flex)
            .field("secondary_flex", &self.secondary_flex)
            .finish_non_exhaustive()
    }
}

impl<R: Routable> AdaptiveRouterScene<R> {
    /// Build an adaptive scene driven by `strategy` and `page`.
    #[must_use]
    #[track_caller]
    pub fn new(
        strategy: impl SceneStrategy<R>,
        page: impl Fn(&R, &dyn BuildContext) -> BoxedView + 'static,
    ) -> Self {
        Self {
            strategy: Terminal::new(Rc::new(strategy)),
            page: Terminal::new(Rc::new(page)),
            primary_flex: 1,
            secondary_flex: 2,
            site: CreationSite::here(),
        }
    }

    /// Set the flex weights of the primary and secondary panes in
    /// [`Scene::TwoPane`] layout (defaults to `1` and `2`).
    #[must_use]
    pub const fn pane_flex(mut self, primary: i32, secondary: i32) -> Self {
        self.primary_flex = primary;
        self.secondary_flex = secondary;
        self
    }
}

impl<R: Routable> View for AdaptiveRouterScene<R> {
    flui_view::__adopt_element!(flui_view::element::StatelessElement<Self>);

    fn create_element(self: Rc<Self>) -> ElementKind {
        ElementKind::stateless(self)
    }

    fn creation_site(&self) -> CreationSite {
        self.site
    }
}

impl<R: Routable> StatelessView for AdaptiveRouterScene<R> {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let Ok(router) = Router::<R>::of(ctx) else {
            return SizedBox::shrink().boxed();
        };
        router.watch(ctx);
        if crate::PageHandle::of(ctx).is_some_and(|page| !page.is_active_page()) {
            return SizedBox::shrink().boxed();
        }
        let stack = router.stack();
        let strategy = Rc::clone(&self.strategy);
        let page = Rc::clone(&self.page);
        let primary_flex = self.primary_flex;
        let secondary_flex = self.secondary_flex;

        LayoutBuilder::new(move |ctx, constraints| {
            let width = constraints.max_width;
            match strategy.resolve(&stack, width) {
                None => SizedBox::shrink().boxed(),
                Some(Scene::Single(route)) => page(&route, ctx),
                Some(Scene::TwoPane { primary, secondary }) => Row::new((
                    Expanded::new(page(&primary, ctx)).flex(primary_flex),
                    Expanded::new(page(&secondary, ctx)).flex(secondary_flex),
                ))
                .boxed(),
            }
        })
        .boxed()
    }
}
