//! [`PageHandle`]: the route a widget is on, reached from its build context
//! (ADR-0330 §3).
//!
//! Flutter's counterpart is `ModalRoute.of(context)` with the
//! `Navigator.pop(context)` family and `showDialog(context:)` on it. Every
//! modal route (a `PageRoute` or a `PopupRoute`) places a [`PageScope`] above
//! its page when it builds; [`PageHandle::of`] reads the nearest one.
//!
//! The handle is bound to its route, not to "the top of the stack": a
//! callback that runs after another route covered this one does not pop the
//! cover. That is the identity a Flutter context gives for free, and the
//! reason the handle carries the route's id.

use flui_view::element::ElementKind;
use flui_view::prelude::*;

use super::inherited_theme::CapturedThemes;

use super::lifecycle::Terminal;
use super::maybe_pop::{MaybePopped, PopRequest};
use super::navigator::{NavigatorHandle, WeakNavigatorHandle};
use super::page_route::PopupRoute;
use super::page_stack::stack_of;
use super::result::{ResultType, RouteResult};
use super::route::{AnyResult, Route, RouteId};

/// The route a widget is on: a page of its `Router`, or a popup over one.
///
/// Acquired with [`PageHandle::of`] in `build` or a lifecycle hook, and moved
/// into the callbacks that navigate. Owner-affine (`!Send`), like the
/// navigator it names. Every method is a no-op answer once the route has
/// left its navigator.
///
/// # Example
///
/// ```
/// use flui_widgets::prelude::*;
/// use flui_widgets::{PageHandle, RawButton, Text};
///
/// #[derive(Clone, StatelessView)]
/// struct Close;
///
/// impl StatelessView for Close {
///     fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
///         let page = PageHandle::of(ctx);
///         RawButton::new(Text::new("Close")).on_pressed(move |_ctx| {
///             if let Some(page) = &page {
///                 let _ = page.pop();
///             }
///         })
///     }
/// }
/// # let _ = Close;
/// ```
#[derive(Clone)]
pub struct PageHandle {
    /// Weak: a popup's builder that captures the handle of the page under it
    /// is held by the navigator's history, so a strong navigator here would
    /// keep the navigator alive past its unmount.
    navigator: WeakNavigatorHandle,
    route: RouteId,
    /// Ambient [`InheritedTheme`](crate::InheritedTheme) overrides captured at
    /// the context where [`PageHandle::of`] was called, replayed around popups
    /// pushed through this handle.
    captured_themes: CapturedThemes,
}

impl PageHandle {
    /// The handle of `route` on `navigator`.
    pub(crate) fn new(navigator: &NavigatorHandle, route: RouteId) -> Self {
        Self {
            navigator: navigator.downgrade(),
            route,
            captured_themes: CapturedThemes::default(),
        }
    }

    fn with_themes(
        navigator: &NavigatorHandle,
        route: RouteId,
        captured_themes: CapturedThemes,
    ) -> Self {
        Self {
            navigator: navigator.downgrade(),
            route,
            captured_themes,
        }
    }

    /// The route `ctx` is on, or `None` outside every route.
    ///
    /// Registers a dependency on the route's scope and ambient
    /// [`CapturedThemes`], so a widget that keeps the handle in its state
    /// reads it again in `did_change_dependencies` and popups pushed through
    /// the handle inherit local theme overrides active at `ctx`.
    #[must_use]
    pub fn of(ctx: &dyn BuildContext) -> Option<Self> {
        let mut handle = ctx.depend_on::<PageScope, _>(|scope| scope.offered.clone())??;
        handle.captured_themes = CapturedThemes::capture(ctx);
        Some(handle)
    }

    /// The type of the value the route [`of`](Self::of) names returns, read
    /// without recording a rebuild dependency.
    pub(super) fn result_type_at(ctx: &dyn BuildContext) -> Option<ResultType> {
        let page = ctx.get::<PageScope, _>(|scope| scope.offered.clone())??;
        page.result_type()
    }

    /// The route whose page `ctx` is built in, read without recording a
    /// rebuild dependency: that of the nearest navigator, also where
    /// [`of`](Self::of) names the one around it.
    #[must_use]
    pub(crate) fn get_of(ctx: &dyn BuildContext) -> Option<Self> {
        let mut handle = ctx.get::<PageScope, _>(|scope| scope.page.clone())?;
        handle.captured_themes = CapturedThemes::peek(ctx);
        Some(handle)
    }

    /// The route this handle names.
    #[must_use]
    pub(crate) fn route(&self) -> RouteId {
        self.route
    }

    /// The type of the value this route returns when it leaves; `None` once it
    /// is gone.
    pub(super) fn result_type(&self) -> Option<ResultType> {
        let navigator = self.mounted()?;
        match stack_of(&navigator, self.route) {
            Some(stack) => stack.result_type(self.route),
            None => navigator.result_type(self.route),
        }
    }

    /// The mounted navigator owning this route, if it is still alive.
    #[must_use]
    pub(super) fn navigator_handle(&self) -> Option<NavigatorHandle> {
        self.mounted()
    }

    /// How many navigators the route's own is built in.
    pub(crate) fn depth(&self) -> usize {
        let above = |navigator: &NavigatorHandle| super::back_root::host_page(navigator);
        std::iter::successors(self.mounted(), |navigator| Some(above(navigator)?.0)).count()
    }

    /// Whether this route is on top of its navigator and, for a navigator
    /// built in another route's page (an `Outlet`'s, for one), whether that
    /// page is on top of its own, up to the outermost navigator.
    #[must_use]
    pub fn is_current(&self) -> bool {
        self.mounted()
            .is_some_and(|navigator| super::back_root::is_shown_on_top(&navigator, self.route))
    }

    /// Whether this route is the active page of its navigator (ignoring
    /// pageless `PopupRoute`s pushed above it) and every enclosing host page
    /// up to the outermost navigator is likewise the active page of its own.
    #[must_use]
    pub(crate) fn is_active_page(&self) -> bool {
        self.mounted().is_some_and(|navigator| {
            super::back_root::is_shown_as_active_page(&navigator, self.route)
        })
    }

    /// Whether this route is `target` itself or an active page inside a nested
    /// navigator hosted by `target`.
    #[must_use]
    pub(crate) fn is_active_within_route(&self, target: RouteId) -> bool {
        self.mounted().is_some_and(|navigator| {
            super::back_root::is_active_within_route(&navigator, self.route, target)
        })
    }

    /// [`is_current`](Self::is_current), the popups over the page aside: it is
    /// the page an edit of its Router takes off or covers.
    pub(crate) fn is_current_under_popups(&self) -> bool {
        self.mounted().is_some_and(|navigator| {
            super::back_root::is_shown_under_popups(&navigator, self.route)
        })
    }

    /// Whether a route sits below this one for a pop to return to: Flutter's
    /// `ModalRoute.impliesAppBarDismissal`, what decides an app bar's back
    /// button. `false` for a Router's last page, and once the route is gone.
    ///
    /// A page of a Router's run answers for the Router's one stack: the
    /// bottom page of the run is `true` while a page lies below the shell,
    /// and the shell answers for the run's top page. Flutter's `ShellRoute`
    /// shows no back button there, though a system Back pops the shell
    /// (flutter/flutter#144687).
    #[must_use]
    pub fn can_pop(&self) -> bool {
        self.mounted().is_some_and(|navigator| {
            stack_of(&navigator, self.route).map_or_else(
                || navigator.route_can_pop(self.route),
                |stack| stack.can_pop(self.route),
            )
        })
    }

    /// Ask this route to pop, honouring its `PopScope`s and local history:
    /// what a back button and the system back key do. On a page of a run and
    /// on the run's shell it takes the run's top page and, with the last one,
    /// the shell, each asked in turn.
    ///
    /// Returns whether the request was handled. `false` when this route is
    /// not current (a popup covers it or its host page, or it is gone), when
    /// it is a Router's last page, while the UI runtime builds (ADR-0330 §3),
    /// and from a callback of the page's own [`PopScope`](super::PopScope)s,
    /// which are hearing of a pop already.
    pub fn maybe_pop(&self) -> bool {
        let Ok(Some(navigator)) = self.current() else {
            return false;
        };
        PopRequest::ask(|request| match stack_of(&navigator, self.route) {
            Some(stack) => stack
                .ask_to_pop(self.route, request)
                .expect("BUG: a request with no value fits every page"),
            None => navigator.ask_to_pop(request),
        })
        .is_handled()
    }

    /// Ask this route to pop with `value`, as [`maybe_pop`](Self::maybe_pop)
    /// asks. When a [`PopScope`](super::PopScope) refuses, the value comes
    /// back: the caller can ask the user and pop with it again.
    ///
    /// The scopes of the page hear a refusal with the value lent, before it is
    /// handed back. A callback that panics then does not unwind through here,
    /// which would drop the value; the first panic comes back beside it
    /// ([`RefusedPop::into_parts`](super::RefusedPop::into_parts)). A panic of
    /// other code, such as the build of a page or the route's own
    /// `result_type`, unwinds and drops the value.
    ///
    /// # Errors
    ///
    /// As [`pop_with`](Self::pop_with), whose `Ok(false)` is
    /// [`MaybePopped::NotAsked`] here.
    ///
    /// # Examples
    ///
    /// ```rust
    /// # use flui_widgets::{MaybePopped, PageError, PageHandle};
    /// /// Leave with `note`; the note again when the page did not take it.
    /// fn save(page: &PageHandle, note: String) -> Result<Option<String>, PageError> {
    ///     let refused = match page.maybe_pop_with(note)? {
    ///         MaybePopped::Popped => return Ok(None),
    ///         MaybePopped::NotAsked(note) | MaybePopped::Busy(note) => return Ok(Some(note)),
    ///         MaybePopped::Refused(refused) | MaybePopped::PoppedByScope(refused) => refused,
    ///         _ => return Ok(None),
    ///     };
    ///     let (note, panic) = refused.into_parts();
    ///     if let Some(panic) = panic {
    ///         eprintln!("a scope panicked: {:?}", panic.text());
    ///     }
    ///     Ok(Some(note))
    /// }
    /// ```
    pub fn maybe_pop_with<T: 'static>(&self, value: T) -> Result<MaybePopped<T>, PageError> {
        let Some(navigator) = self.current()? else {
            return Ok(MaybePopped::NotAsked(value));
        };
        let asked = ResultType::of::<T>();
        let mut request = PopRequest::with(value);
        let answer = match stack_of(&navigator, self.route) {
            Some(stack) => stack.ask_to_pop(self.route, &mut request),
            None => match navigator.result_type(self.route) {
                Some(declared) if declared != asked => Err(declared),
                _ => Ok(navigator.ask_to_pop(&mut request)),
            },
        };
        match answer {
            Ok(answer) => Ok(request.into_answer(answer)),
            Err(declared) => Err(PageError::ResultType { declared, asked }),
        }
    }

    /// Pop this route with no value: its [`RouteResult`] resolves to `None`.
    /// On a page of a run and on the run's shell it takes the run's top page
    /// and, with the last one, the shell.
    ///
    /// # Errors
    ///
    /// [`PageError::DuringBuild`] while the UI runtime builds, and
    /// [`PageError::Gone`] once the route has left its navigator.
    ///
    /// `Ok(false)` when the route is present but not current, or is a Router's
    /// last page, or the Router's guard is deciding an edit; nothing is popped.
    pub fn pop(&self) -> Result<bool, PageError> {
        self.current()?
            .map_or(Ok(false), |navigator| self.pop_on(&navigator, &mut None))
    }

    /// Pop this route, delivering `value` to whoever awaits its
    /// [`RouteResult`].
    ///
    /// `T` is the type the route returns: a popup's own, or the one a page's
    /// variant declares ([`Routable::result_type`](crate::Routable::result_type)).
    ///
    /// # Errors
    ///
    /// As [`pop`](Self::pop), and [`PageError::ResultType`] when the route is
    /// current and returns another type than `T`. A refused or unpopped `value`
    /// is dropped after every navigator borrow is released: also under
    /// `Ok(false)`, which a route whose own `result_type` navigates gets too.
    pub fn pop_with<T: 'static>(&self, value: T) -> Result<bool, PageError> {
        self.current()?.map_or(Ok(false), |navigator| {
            self.pop_on(&navigator, &mut Some(AnyResult::new(value)))
        })
    }

    /// Pop this route, current on `navigator`, with the value taken out of
    /// `result`: through the stack it is a page of, else on `navigator` alone.
    /// Refuses a value of another type than what would leave returns.
    fn pop_on(
        &self,
        navigator: &NavigatorHandle,
        result: &mut Option<AnyResult>,
    ) -> Result<bool, PageError> {
        let asked = result.as_ref().map(AnyResult::result_type);
        let refused = |declared| match asked {
            Some(asked) if asked != declared => Err(PageError::ResultType { declared, asked }),
            _ => Ok(()),
        };
        let Some(stack) = stack_of(navigator, self.route) else {
            navigator.result_type(self.route).map_or(Ok(()), refused)?;
            return Ok(navigator.pop_erased(result.take()));
        };
        // An entry of the page's own history goes before the page.
        let pops_internally =
            || stack.is_top_page(self.route) && navigator.pops_internally(self.route);
        if pops_internally() {
            if result.is_some() {
                let declared = stack.result_type(self.route);
                // The route's own code ran: what this would take is covered or
                // gone.
                if self.current()?.is_none() || !pops_internally() {
                    return Ok(false);
                }
                declared.map_or(Ok(()), refused)?;
            }
            return Ok(navigator.pop_erased(result.take()));
        }
        stack
            .pop(self.route, result)
            .or_else(|declared| refused(declared).map(|()| false))
    }

    /// Push `popup` over this route: a dialog, a menu or a sheet,
    /// as Flutter's `showDialog(context:)` pushes a `DialogRoute`. The popup
    /// has no path, so it never enters a Router's stack or URL, and inherits
    /// any [`InheritedTheme`](crate::InheritedTheme) overrides captured at the
    /// context where this handle was acquired.
    ///
    /// The popup goes on this route's navigator. From a page inside an `Outlet`
    /// it goes on the outer navigator of the Router, above the shell, so its
    /// barrier covers the shell's own bars too, as `showDialog` does by default
    /// (`useRootNavigator`). Because the popup sits above the shell, a child
    /// route handle `Router::<C>::of(ctx)` is not in scope inside the popup
    /// (capture the handle before opening it if needed).
    ///
    /// # Errors
    ///
    /// [`PageError::DuringBuild`] while the UI runtime builds, and
    /// [`PageError::Gone`] once this route has left its navigator, or its run
    /// the Router's stack. The popup
    /// is disposed unpushed.
    pub fn push_popup<T: 'static>(
        &self,
        popup: PopupRoute<T>,
    ) -> Result<RouteResult<T>, PageError> {
        self.push_popup_with_handle(popup).map(|(_, result)| result)
    }

    /// Push `popup` as [`push_popup`](Self::push_popup) does, and also return
    /// a [`PageHandle`] bound to the pushed popup so the caller can target it
    /// with [`dismiss`](Self::dismiss) or [`dismiss_with`](Self::dismiss_with)
    /// even if another popup opens above it.
    ///
    /// # Errors
    ///
    /// As [`push_popup`](Self::push_popup).
    pub fn push_popup_with_handle<T: 'static>(
        &self,
        popup: PopupRoute<T>,
    ) -> Result<(Self, RouteResult<T>), PageError> {
        let host = self
            .editable()
            .and_then(|navigator| navigator.popup_host().ok_or(PageError::Gone));
        match host {
            Ok(host) => {
                let popup = if self.captured_themes.is_empty() {
                    popup
                } else {
                    popup.with_captured_themes(self.captured_themes.clone())
                };
                let (id, result) = host.push_popup_reporting_id(popup);
                let handle = Self::with_themes(&host, id, self.captured_themes.clone());
                Ok((handle, result))
            }
            Err(refusal) => {
                let mut popup = popup;
                Route::dispose(&mut popup);
                drop(popup);
                Err(refusal)
            }
        }
    }

    /// Remove this route from its navigator even when another popup or route
    /// covers it, completing its [`RouteResult`] with `None`.
    /// The popups that belong to it leave with it.
    ///
    /// Returns `Ok(false)` when removing this route would take a Router's last
    /// page, when the Router's guard is deciding an edit, or when blocked by an
    /// active [`NavigationBlocker`](crate::NavigationBlocker).
    ///
    /// # Errors
    ///
    /// [`PageError::DuringBuild`] while the UI runtime builds, and
    /// [`PageError::Gone`] once this route has left its navigator.
    pub fn dismiss(&self) -> Result<bool, PageError> {
        let navigator = self.editable()?;
        if let Some(stack) = stack_of(&navigator, self.route) {
            return Ok(stack
                .dismiss(&navigator, self.route, &mut None)
                .unwrap_or(false));
        }
        Ok(navigator.remove_route(self.route))
    }

    /// Remove this route from its navigator even when another popup or route
    /// covers it, delivering `value` to whoever awaits its [`RouteResult`].
    ///
    /// Checked against the route's declared [`ResultType`] before removal.
    ///
    /// # Errors
    ///
    /// As [`pop_with`](Self::pop_with).
    pub fn dismiss_with<T: 'static>(&self, value: T) -> Result<bool, PageError> {
        let navigator = self.editable()?;
        let asked = ResultType::of::<T>();
        let mut result = Some(AnyResult::new(value));
        if let Some(stack) = stack_of(&navigator, self.route) {
            return match stack.dismiss(&navigator, self.route, &mut result) {
                Ok(removed) => {
                    drop(result);
                    Ok(removed)
                }
                Err(declared) => {
                    drop(result);
                    Err(PageError::ResultType { declared, asked })
                }
            };
        }
        if let Some(declared) = navigator.result_type(self.route)
            && declared != asked
        {
            drop(result);
            return Err(PageError::ResultType { declared, asked });
        }
        Ok(navigator.remove_route_erased(self.route, result))
    }

    /// Take the route away at once, with no value and no exit transition, from
    /// wherever it is in the stack: what showed its page is gone. Nothing for
    /// a route that left already.
    pub(super) fn remove(&self) {
        if let Some(navigator) = self.mounted() {
            navigator.remove_route(self.route);
        }
    }

    /// The navigator while it is mounted.
    fn mounted(&self) -> Option<NavigatorHandle> {
        self.navigator.upgrade().filter(NavigatorHandle::is_mounted)
    }

    /// The navigator to change this route through: a mutation is refused
    /// while building, then once the route has left (its navigator dropped,
    /// unmounted or past it).
    fn editable(&self) -> Result<NavigatorHandle, PageError> {
        let Some(navigator) = self.navigator.upgrade() else {
            return Err(PageError::Gone);
        };
        flui_foundation::MutatedDuringBuild::check(navigator.is_building(), "PageHandle")
            .map_err(|_| PageError::DuringBuild)?;
        if navigator.is_mounted() && navigator.route_is_active(self.route) {
            Ok(navigator)
        } else {
            Err(PageError::Gone)
        }
    }

    /// [`editable`](Self::editable), and the navigator only while this route
    /// is current ([`is_current`](Self::is_current)): a page under a covered
    /// host page does not act (ADR-0330 §3).
    fn current(&self) -> Result<Option<NavigatorHandle>, PageError> {
        let navigator = self.editable()?;
        Ok(super::back_root::is_shown_on_top(&navigator, self.route).then_some(navigator))
    }
}

impl PartialEq for PageHandle {
    fn eq(&self, other: &Self) -> bool {
        self.route == other.route
            && self.navigator.same_navigator(&other.navigator)
            && self.captured_themes == other.captured_themes
    }
}

impl Eq for PageHandle {}

impl std::fmt::Debug for PageHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PageHandle")
            .field("route", &self.route)
            .finish_non_exhaustive()
    }
}

/// Why a [`PageHandle`] did not act.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum PageError {
    /// The route has been popped, replaced or removed, or its navigator
    /// unmounted.
    #[error("the route this handle names has left its navigator")]
    Gone,
    /// The call was made while the UI runtime was building, and refused:
    /// `build` describes the tree and drives nothing (ADR-0330 §3). Navigate
    /// from an event callback, a lifecycle hook or a post-frame callback.
    #[error("a page was navigated during build")]
    DuringBuild,
    /// The route returns another type than the call's, so nothing moved.
    #[error("the page returns `{declared}`, not `{asked}`")]
    ResultType {
        /// The type the route returns.
        declared: ResultType,
        /// The type of the call.
        asked: ResultType,
    },
}

/// Provides a modal route's [`PageHandle`] to [`PageHandle::of`] lookups in
/// its subtree, Flutter's `_ModalScopeStatus`.
///
/// It also holds what the handle answered when the route's entry built, so a
/// dependent rebuilds when the route becomes or stops being current, or gains
/// or loses the route below it: the navigator rebuilds a route's entry each
/// time it tells the route of a new neighbour, and an entry of a navigator built in
/// another page depends on that page's scope.
pub(crate) struct PageScope {
    page: PageHandle,
    /// What [`PageHandle::of`] gives below: `page`, or for a page that shows
    /// what is on another ([`PageRoute::showing_host`]) that other one, where
    /// there is one.
    ///
    /// [`PageRoute::showing_host`]: super::PageRoute::showing_host
    offered: Option<PageHandle>,
    status: PageStatus,
    child: Terminal<BoxedView>,
}

/// What a [`PageHandle`] answered when its route's entry built.
#[derive(Clone, Copy, PartialEq, Eq)]
struct PageStatus {
    is_current: bool,
    can_pop: bool,
}

impl PageScope {
    pub(crate) fn new(page: PageHandle, offered: Option<PageHandle>, child: BoxedView) -> Self {
        let status = PageStatus {
            is_current: offered.as_ref().is_some_and(PageHandle::is_current),
            can_pop: offered.as_ref().is_some_and(PageHandle::can_pop),
        };
        Self {
            page,
            offered,
            status,
            child: Terminal::new(child),
        }
    }
}

impl Clone for PageScope {
    fn clone(&self) -> Self {
        Self {
            page: self.page.clone(),
            offered: self.offered.clone(),
            status: self.status,
            child: Terminal::new(self.child.clone()),
        }
    }
}

impl Drop for PageScope {
    fn drop(&mut self) {
        let child = self.child.withdraw();
        drop(child);
    }
}

impl InheritedView for PageScope {
    type Data = PageHandle;

    fn data(&self) -> &Self::Data {
        &self.page
    }

    fn child(&self) -> &BoxedView {
        &self.child
    }

    fn update_should_notify(&self, old: &Self) -> bool {
        self.page != old.page || self.offered != old.offered || self.status != old.status
    }
}

impl View for PageScope {
    fn create_element(self: std::rc::Rc<Self>) -> ElementKind {
        ElementKind::inherited(self)
    }
}
