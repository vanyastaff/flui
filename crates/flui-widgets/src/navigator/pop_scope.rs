//! [`PopScope`] — veto back-navigation and observe pop attempts.
//!
//! A `can_pop = false` scope blocks **`maybe_pop` / back-navigation only**: a
//! programmatic `pop()` still pops — `can_pop` guards
//! the routes the *user* can leave, not the ones code can. Either way, every
//! registered scope hears the outcome through
//! [`on_pop_invoked`](PopScope::on_pop_invoked), with the value the pop carries
//! lent to a scope of its type (ADR-0443 §6).
//!
//! # Scope of the surface
//!
//! * There is no navigation-notification re-dispatch on registration.
//! * Registration happens once, in `init_state` — routes cannot change
//!   over a widget's lifetime (no `GlobalKey` reparenting across routes), so
//!   there is no re-registration on route change.

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::{Rc, Weak};

use flui_foundation::CreationSite;
use flui_foundation::panic::FirstPanic;
use flui_view::element::ElementKind;
use flui_view::handler::Handler;
use flui_view::impl_inherited_view;
use flui_view::prelude::*;

use super::page_handle::{PageError, PageHandle};
use super::result::ResultType;

/// How a pop attempt ended, as a [`PopScope`] hears it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum PopOutcome {
    /// The route is leaving.
    Popped,
    /// The route stays: this scope or another of the page vetoed the pop.
    Refused,
}

/// A pop attempt a [`PopScope`] hears of.
///
/// The value is lent: whoever awaits the page's result receives it after every
/// scope heard it.
pub struct PopInvoked<'a, T> {
    outcome: PopOutcome,
    result: Option<&'a T>,
}

impl<'a, T> PopInvoked<'a, T> {
    /// Whether the route left.
    #[must_use]
    pub fn outcome(&self) -> PopOutcome {
        self.outcome
    }

    /// The value the route left with, or, when the pop was refused, the one it
    /// would have ([`PageHandle::maybe_pop_with`] hands that one back). `None`
    /// on a system Back and a back button, which carry none, and in a scope of
    /// another type than the page returns.
    #[must_use]
    pub fn result(&self) -> Option<&'a T> {
        self.result
    }
}

impl<T> Clone for PopInvoked<'_, T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for PopInvoked<'_, T> {}

impl<T> std::fmt::Debug for PopInvoked<'_, T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PopInvoked")
            .field("outcome", &self.outcome)
            .field("has_result", &self.result.is_some())
            .finish()
    }
}

type PopCallback<T> = Rc<dyn Fn(&mut EventContext<'_>, PopInvoked<'_, T>)>;

type BoundPopCallback = Rc<dyn Fn(PopOutcome, Option<&dyn Any>)>;

// ============================================================================
// The registry (route side)
// ============================================================================

/// One mounted [`PopScope`]'s live state.
struct PopEntry {
    can_pop: Cell<bool>,
    on_pop_invoked: RefCell<Option<BoundPopCallback>>,
}

/// Every [`PopScope`] mounted inside one route. The route's `ModalInner` owns
/// one, and the
/// route's `vetoes_pop` / `on_pop_invoked` consult it.
#[derive(Clone, Default)]
pub(crate) struct PopEntryRegistry {
    entries: Rc<super::lifecycle::TerminalVec<Rc<PopEntry>>>,
    /// The parts of the page that are mounted beside one another.
    parts: Rc<RefCell<Vec<Weak<PartScopes>>>>,
    hearing: Rc<Hearing>,
}

/// The scopes in one part of a page that shows one of several and keeps the
/// others mounted: a shell in a Router's `Branches`. They are asked and told
/// with the page's while their part is shown.
pub(crate) struct PartScopes {
    registry: PopEntryRegistry,
    shown: Cell<bool>,
}

impl PartScopes {
    /// The registry the scopes in the part find.
    pub(crate) fn registry(&self) -> &PopEntryRegistry {
        &self.registry
    }

    pub(crate) fn set_shown(&self, shown: bool) {
        self.shown.set(shown);
    }
}

/// Whether the scopes of a route are hearing of a pop, and what they hear once
/// they have: a scope is not called from inside its own callback, or from
/// inside another's of its page.
#[derive(Default)]
struct Hearing {
    now: Cell<bool>,
    owed: RefCell<VecDeque<OwedPop>>,
}

/// A pop to tell after the one the scopes are hearing.
type OwedPop = Box<dyn FnOnce(&mut FirstPanic)>;

/// While it lives, the scopes of a route are hearing of a pop.
pub(super) struct HearingMark(Rc<Hearing>);

impl Drop for HearingMark {
    fn drop(&mut self) {
        self.0.now.set(false);
    }
}

impl PopEntryRegistry {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// The scopes of a new part of the page, shown until told otherwise. The
    /// page holds them while the caller does, and hears one pop at a time with
    /// them.
    pub(crate) fn part(&self) -> Rc<PartScopes> {
        let part = Rc::new(PartScopes {
            registry: Self {
                hearing: Rc::clone(&self.hearing),
                ..Self::default()
            },
            shown: Cell::new(true),
        });
        let mut parts = self.parts.borrow_mut();
        parts.retain(|part| part.strong_count() > 0);
        parts.push(Rc::downgrade(&part));
        part
    }

    /// The parts shown now.
    fn shown_parts(&self) -> Vec<Rc<PartScopes>> {
        let parts = self.parts.borrow();
        let parts = parts.iter().filter_map(Weak::upgrade);
        parts.filter(|part| part.shown.get()).collect()
    }

    fn register(&self, entry: Rc<PopEntry>) {
        self.entries.borrow_mut().push(entry);
    }

    fn deregister(&self, entry: &Rc<PopEntry>) {
        let mut entries = std::mem::take(&mut *self.entries.borrow_mut());
        entries.retain(|held| !Rc::ptr_eq(held, entry));
        let _prev = std::mem::replace(&mut *self.entries.borrow_mut(), entries);
    }

    /// Mark the scopes as hearing of a pop until the mark drops.
    pub(super) fn hear(&self) -> HearingMark {
        let nested = self.hearing.now.replace(true);
        debug_assert!(!nested, "BUG: a page's scopes hear one pop at a time");
        HearingMark(Rc::clone(&self.hearing))
    }

    /// Whether the scopes are hearing of a pop.
    pub(crate) fn is_hearing(&self) -> bool {
        self.hearing.now.get()
    }

    /// Run `owed` once the scopes have heard of the pop they are hearing of.
    pub(super) fn owe(&self, owed: OwedPop) {
        self.hearing.owed.borrow_mut().push_back(owed);
    }

    /// The first of what is owed.
    pub(super) fn take_owed(&self) -> Option<OwedPop> {
        self.hearing.owed.borrow_mut().pop_front()
    }

    /// The veto half of a pop: any entry with `can_pop = false`, in the page or
    /// in a part of it that is shown.
    pub(crate) fn any_vetoes(&self) -> bool {
        self.entries
            .borrow_mut()
            .iter()
            .any(|entry| !entry.can_pop.get())
            || self
                .shown_parts()
                .iter()
                .any(|part| part.registry.any_vetoes())
    }

    /// This page's scopes and those of the parts it shows now, inner ones first:
    /// who hears a pop of it, whatever a callback that hears it shows then.
    pub(crate) fn hearers(&self) -> Vec<Self> {
        let parts = self.shown_parts();
        let mut hearers: Vec<Self> = parts
            .iter()
            .flat_map(|part| part.registry.hearers())
            .collect();
        hearers.push(self.clone());
        hearers
    }

    /// Tell a pop attempt's outcome to every scope registered here, and to none
    /// of the parts. Each runs though an earlier one panicked: `failure` holds
    /// the first panic.
    pub(crate) fn notify_pop_invoked(
        &self,
        outcome: PopOutcome,
        result: Option<&dyn Any>,
        failure: &mut FirstPanic,
    ) {
        // Clone out so a callback may mount/unmount scopes without a second borrow.
        let entries = self.entries.borrow().clone();
        for entry in &entries {
            let callback = entry.on_pop_invoked.borrow().clone();
            if let Some(callback) = callback {
                failure.contain(|| callback(outcome, result));
                failure.retire(callback);
            }
        }
        failure.retire(entries);
    }
}

impl std::fmt::Debug for PopEntryRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PopEntryRegistry")
            .field("entries", &self.entries.borrow().len())
            .field("parts", &self.parts.borrow().len())
            .field("hearing", &self.is_hearing())
            .finish()
    }
}

/// Provides the enclosing route's [`PopEntryRegistry`] to the page subtree —
/// the `HeroScope` pattern. Never notifies: the registry handle is fixed for
/// the route's lifetime.
pub(crate) struct PopEntryScope {
    registry: crate::navigator::lifecycle::Terminal<PopEntryRegistry>,
    child: crate::navigator::lifecycle::Terminal<BoxedView>,
}

impl Clone for PopEntryScope {
    fn clone(&self) -> Self {
        Self {
            registry: crate::navigator::lifecycle::Terminal::new(self.registry.clone()),
            child: crate::navigator::lifecycle::Terminal::new(self.child.clone()),
        }
    }
}

impl Drop for PopEntryScope {
    fn drop(&mut self) {
        let registry = self.registry.withdraw();
        let child = self.child.withdraw();
        drop((registry, child));
    }
}

impl PopEntryScope {
    pub(crate) fn new(registry: PopEntryRegistry, child: impl IntoView) -> Self {
        Self {
            registry: crate::navigator::lifecycle::Terminal::new(registry),
            child: crate::navigator::lifecycle::Terminal::new(BoxedView::new(child.into_view())),
        }
    }

    /// The registry of the enclosing page, or of the part of it.
    pub(crate) fn registry(&self) -> PopEntryRegistry {
        self.registry.clone()
    }
}

impl std::fmt::Debug for PopEntryScope {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PopEntryScope")
            .field("registry", &self.registry)
            .finish_non_exhaustive()
    }
}

impl InheritedView for PopEntryScope {
    type Data = PopEntryRegistry;

    fn data(&self) -> &Self::Data {
        &self.registry
    }

    fn child(&self) -> &BoxedView {
        &self.child
    }

    fn update_should_notify(&self, _old: &Self) -> bool {
        false
    }
}

impl_inherited_view!(PopEntryScope);

// ============================================================================
// The widget
// ============================================================================

/// Vetoes attempts by the **user** to dismiss the enclosing route, and reports
/// every pop attempt's outcome.
///
/// While [`can_pop`](Self::can_pop) is `false`, a system Back, a back button
/// and [`PageHandle`]'s askers are refused and the enclosing route stays. A
/// programmatic `pop()` is not blocked. In both cases
/// [`on_pop_invoked`](Self::on_pop_invoked) hears the outcome.
///
/// `T` is the type the page returns. [`PopScope::new`] reads no value;
/// [`PopScope::returning`] hears the one a pop carries.
///
/// Outside any route, a `PopScope` is inert — there is nothing to veto.
///
/// # Examples
///
/// ```rust
/// # use flui_widgets::prelude::*;
/// # use flui_widgets::PopOutcome;
/// let _ = PopScope::new(Text::new("unsaved changes"))
///     .can_pop(false)
///     .on_pop_invoked(|_ctx, pop| {
///         if pop.outcome() == PopOutcome::Refused {
///             // show the "discard changes?" dialog
///         }
///     });
///
/// // On a page declared `#[route("/colour", returns = u32)]`:
/// let _ = PopScope::<u32>::returning(Text::new("pick a colour"))
///     .on_pop_invoked(|_ctx, pop| {
///         if let Some(colour) = pop.result() {
///             // remember `colour` as the last one picked
///             let _: &u32 = colour;
///         }
///     });
/// ```
pub struct PopScope<T: 'static = ()> {
    child: crate::navigator::lifecycle::Terminal<BoxedView>,
    can_pop: bool,
    on_pop_invoked: Option<PopCallback<T>>,
    site: CreationSite,
}

impl<T: 'static> Clone for PopScope<T> {
    fn clone(&self) -> Self {
        Self {
            child: crate::navigator::lifecycle::Terminal::new(self.child.clone()),
            can_pop: self.can_pop,
            on_pop_invoked: self.on_pop_invoked.clone(),
            site: self.site,
        }
    }
}

impl<T: 'static> Drop for PopScope<T> {
    fn drop(&mut self) {
        let child = self.child.withdraw();
        let callback = crate::navigator::lifecycle::Terminal::new(self.on_pop_invoked.take());
        drop((child, callback));
    }
}

impl PopScope {
    /// A scope that reads no value of the page it is on. It allows popping:
    /// `can_pop` defaults to `true`, so a bare `PopScope` only observes.
    #[track_caller]
    pub fn new(child: impl IntoView) -> Self {
        Self::returning(child)
    }
}

impl<T: 'static> PopScope<T> {
    /// A scope on a page that returns a `T`: its callback hears the value a pop
    /// carries. It allows popping, as [`new`](PopScope::new) does.
    ///
    /// On a page that returns another type the scope still vetoes and still
    /// hears each outcome, with no value; that is logged as an error when it
    /// mounts.
    #[track_caller]
    pub fn returning(child: impl IntoView) -> Self {
        Self {
            child: crate::navigator::lifecycle::Terminal::new(BoxedView::new(child.into_view())),
            can_pop: true,
            on_pop_invoked: None,
            site: CreationSite::here(),
        }
    }

    /// Whether the user may dismiss the enclosing route.
    #[must_use]
    pub fn can_pop(mut self, can_pop: bool) -> Self {
        self.can_pop = can_pop;
        self
    }

    /// Called after every pop attempt on the enclosing route, before the
    /// page's result reaches whoever awaits it. The callback may navigate.
    #[must_use]
    #[track_caller]
    pub fn on_pop_invoked<O: EventOutcome>(
        mut self,
        callback: impl Fn(&mut EventContext<'_>, PopInvoked<'_, T>) -> O + 'static,
    ) -> Self {
        let handler = Handler::new(callback);
        self.on_pop_invoked = Some(Rc::new(
            move |ctx: &mut EventContext<'_>, pop: PopInvoked<'_, T>| {
                handler.enter(ctx)(ctx, pop).report();
            },
        ));
        self
    }
}

impl<T: 'static> std::fmt::Debug for PopScope<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PopScope")
            .field("can_pop", &self.can_pop)
            .finish_non_exhaustive()
    }
}

impl<T: 'static> View for PopScope<T> {
    fn create_element(self: std::rc::Rc<Self>) -> ElementKind {
        ElementKind::stateful(self)
    }

    fn creation_site(&self) -> CreationSite {
        self.site
    }
}

impl<T: 'static> StatefulView for PopScope<T> {
    type State = PopScopeState<T>;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        PopScopeState {
            entry: crate::navigator::lifecycle::Terminal::new(Rc::new(PopEntry {
                can_pop: Cell::new(self.can_pop),
                on_pop_invoked: RefCell::new(None),
            })),
            registry: None,
            callback: self.on_pop_invoked.clone(),
            writer: crate::navigator::lifecycle::Terminal::new(ctx.writer_source()),
        }
    }
}

/// The state behind [`PopScope`]. `pub` only because `StatefulView::State`
/// requires it; not re-exported.
pub struct PopScopeState<T: 'static> {
    callback: Option<PopCallback<T>>,
    writer: crate::navigator::lifecycle::Terminal<WriterSource>,
    entry: crate::navigator::lifecycle::Terminal<Rc<PopEntry>>,
    registry: Option<PopEntryRegistry>,
}

impl<T: 'static> Drop for PopScopeState<T> {
    fn drop(&mut self) {
        let callback = crate::navigator::lifecycle::Terminal::new(self.callback.take());
        let writer = self.writer.withdraw();
        let entry = self.entry.withdraw();
        let registry = crate::navigator::lifecycle::Terminal::new(self.registry.take());
        drop((callback, writer, entry, registry));
    }
}

impl<T: 'static> std::fmt::Debug for PopScopeState<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PopScopeState")
            .field("can_pop", &self.entry.can_pop.get())
            .finish_non_exhaustive()
    }
}

impl<T: 'static> ViewState<PopScope<T>> for PopScopeState<T> {
    /// Registers with the route's ambient registry. A `PopScope` outside any route finds none and stays
    /// inert.
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        self.install_callback();
        if let Some(registry) = ctx.get::<PopEntryScope, _>(PopEntryScope::registry) {
            registry.register(Rc::clone(&self.entry));
            self.registry = Some(registry);
            Self::report_type(ctx);
        }
    }

    /// Keep the live entry current with the new `can_pop` and callback.
    fn did_update_view(&mut self, _old: &PopScope<T>, new_view: &PopScope<T>) {
        self.entry.can_pop.set(new_view.can_pop);
        self.callback.clone_from(&new_view.on_pop_invoked);
        self.install_callback();
    }

    /// Unregister from the route's registry.
    fn dispose(&mut self) {
        if let Some(registry) = self.registry.take() {
            registry.deregister(&self.entry);
        }
    }

    fn build(&self, view: &PopScope<T>, _ctx: &dyn BuildContext) -> impl IntoView {
        view.child.clone()
    }
}

impl<T: 'static> PopScopeState<T> {
    /// Report a scope of another type than its page returns. One that reads no
    /// value (`T = ()`) fits every page.
    fn report_type(ctx: &dyn LifecycleContext) {
        let asked = ResultType::of::<T>();
        if asked == ResultType::of::<()>() {
            return;
        }
        let declared = PageHandle::get_of(ctx).and_then(|page| page.result_type());
        if let Some(declared) = declared.filter(|declared| *declared != asked) {
            tracing::error!(
                error = %PageError::ResultType { declared, asked },
                "a PopScope hears no value of its page"
            );
        }
    }

    fn install_callback(&self) {
        let writer = WriterSource::clone(&self.writer);
        let callback = self.callback.clone().map(|callback| {
            let callback = crate::navigator::lifecycle::Terminal::new(callback);
            let writer = crate::navigator::lifecycle::Terminal::new(writer);
            Rc::new(move |outcome, result: Option<&dyn Any>| {
                // `None` on a page of another type, which `report_type` told.
                let result = result.and_then(<dyn Any>::downcast_ref::<T>);
                writer.write(|ctx| callback(ctx, PopInvoked { outcome, result }));
            }) as BoundPopCallback
        });
        let previous = std::mem::replace(&mut *self.entry.on_pop_invoked.borrow_mut(), callback);
        drop(previous);
    }
}
