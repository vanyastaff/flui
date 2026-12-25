//! [`PopScope`] — veto back-navigation and observe pop attempts.
//!
//! A `can_pop = false` scope blocks **`maybe_pop` / back-navigation only**: a
//! programmatic `pop()` still pops — `can_pop` guards
//! the routes the *user* can leave, not the ones code can. Either way, every
//! registered scope hears the outcome through
//! [`on_pop_invoked`](PopScope::on_pop_invoked) with `did_pop` saying whether
//! the route actually left.
//!
//! # Scope of the surface
//!
//! * `on_pop_invoked` carries no `result` — `Route::on_pop_invoked` is
//!   result-less today; a result-carrying variant joins when a consumer needs
//!   the popped value.
//! * There is no navigation-notification re-dispatch on registration.
//! * Registration happens once, in `init_state` — routes cannot change
//!   over a widget's lifetime (no `GlobalKey` reparenting across routes), so
//!   there is no re-registration on route change.

use std::cell::Cell;
use std::rc::Rc;

use flui_foundation::CreationSite;
use flui_view::element::ElementKind;
use flui_view::handler::value_callback;
use flui_view::impl_inherited_view;
use flui_view::prelude::*;
use std::cell::RefCell;

/// Reports a pop attempt's outcome: `true` — the route is leaving; `false` —
/// the pop was refused (a veto, this scope's or a sibling's).
pub type PopInvokedCallback = Rc<dyn Fn(&mut EventContext<'_>, bool)>;

type BoundPopCallback = Rc<dyn Fn(bool)>;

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
}

impl PopEntryRegistry {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    fn register(&self, entry: Rc<PopEntry>) {
        self.entries.borrow_mut().push(entry);
    }

    fn deregister(&self, entry: &Rc<PopEntry>) {
        let mut entries = std::mem::take(&mut *self.entries.borrow_mut());
        entries.retain(|held| !Rc::ptr_eq(held, entry));
        let _prev = std::mem::replace(&mut *self.entries.borrow_mut(), entries);
    }

    /// The veto half of a pop: any entry with `can_pop = false`.
    pub(crate) fn any_vetoes(&self) -> bool {
        self.entries
            .borrow_mut()
            .iter()
            .any(|entry| !entry.can_pop.get())
    }

    /// Fan a pop attempt's outcome out to every registered scope.
    pub(crate) fn notify_pop_invoked(&self, did_pop: bool) {
        // Clone out so a callback may mount/unmount scopes without a second borrow.
        let entries = self.entries.borrow().clone();
        for entry in &entries {
            let callback = entry.on_pop_invoked.borrow().clone();
            if let Some(callback) = callback {
                callback(did_pop);
            }
        }
    }
}

impl std::fmt::Debug for PopEntryRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PopEntryRegistry")
            .field("entries", &self.entries.borrow().len())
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
/// While [`can_pop`](Self::can_pop) is `false`, `NavigatorHandle::maybe_pop`
/// (and anything routed through it) refuses and reports `handled`; the
/// enclosing route stays. A programmatic `pop()` is not blocked. In both
/// cases [`on_pop_invoked`](Self::on_pop_invoked) hears the outcome.
///
/// Outside any route, a `PopScope` is inert — there is nothing to veto.
///
/// # Examples
///
/// ```rust
/// # use flui_widgets::prelude::*;
/// let _ = PopScope::new(Text::new("unsaved changes"))
///     .can_pop(false)
///     .on_pop_invoked(|_ctx, did_pop| {
///         if !did_pop {
///             // show the "discard changes?" dialog
///         }
///     });
/// ```
pub struct PopScope {
    child: crate::navigator::lifecycle::Terminal<BoxedView>,
    can_pop: bool,
    on_pop_invoked: Option<PopInvokedCallback>,
    site: CreationSite,
}

impl Clone for PopScope {
    fn clone(&self) -> Self {
        Self {
            child: crate::navigator::lifecycle::Terminal::new(self.child.clone()),
            can_pop: self.can_pop,
            on_pop_invoked: self.on_pop_invoked.clone(),
            site: self.site,
        }
    }
}

impl Drop for PopScope {
    fn drop(&mut self) {
        let child = self.child.withdraw();
        let callback = crate::navigator::lifecycle::Terminal::new(self.on_pop_invoked.take());
        drop((child, callback));
    }
}

impl PopScope {
    /// A scope that allows popping — `can_pop` defaults to `true`, so a bare
    /// `PopScope` only observes.
    #[track_caller]
    pub fn new(child: impl IntoView) -> Self {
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

    /// Called after every pop attempt on the enclosing route: `true` when it
    /// actually popped, `false` when a veto refused it. Carries no popped value.
    #[must_use]
    #[track_caller]
    pub fn on_pop_invoked<R: EventOutcome>(
        mut self,
        callback: impl Fn(&mut EventContext<'_>, bool) -> R + 'static,
    ) -> Self {
        self.on_pop_invoked = Some(value_callback(callback));
        self
    }
}

impl std::fmt::Debug for PopScope {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PopScope")
            .field("can_pop", &self.can_pop)
            .finish_non_exhaustive()
    }
}

impl View for PopScope {
    fn create_element(self: std::rc::Rc<Self>) -> ElementKind {
        ElementKind::stateful(self)
    }

    fn creation_site(&self) -> CreationSite {
        self.site
    }
}

impl StatefulView for PopScope {
    type State = PopScopeState;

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
pub struct PopScopeState {
    callback: Option<PopInvokedCallback>,
    writer: crate::navigator::lifecycle::Terminal<WriterSource>,
    entry: crate::navigator::lifecycle::Terminal<Rc<PopEntry>>,
    registry: Option<PopEntryRegistry>,
}

impl Drop for PopScopeState {
    fn drop(&mut self) {
        let callback = crate::navigator::lifecycle::Terminal::new(self.callback.take());
        let writer = self.writer.withdraw();
        let entry = self.entry.withdraw();
        let registry = crate::navigator::lifecycle::Terminal::new(self.registry.take());
        drop((callback, writer, entry, registry));
    }
}

impl std::fmt::Debug for PopScopeState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PopScopeState")
            .field("can_pop", &self.entry.can_pop.get())
            .finish_non_exhaustive()
    }
}

impl ViewState<PopScope> for PopScopeState {
    /// Registers with the route's ambient registry. A `PopScope` outside any route finds none and stays
    /// inert.
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        self.install_callback();
        if let Some(registry) = ctx.get::<PopEntryScope, _>(|scope| scope.registry.clone()) {
            registry.register(Rc::clone(&self.entry));
            self.registry = Some(registry);
        }
    }

    /// Keep the live entry current with the new `can_pop` and callback.
    fn did_update_view(&mut self, _old: &PopScope, new_view: &PopScope) {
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

    fn build(&self, view: &PopScope, _ctx: &dyn BuildContext) -> impl IntoView {
        view.child.clone()
    }
}

impl PopScopeState {
    fn install_callback(&self) {
        let writer = WriterSource::clone(&self.writer);
        let callback = self.callback.clone().map(|callback| {
            let callback = crate::navigator::lifecycle::Terminal::new(callback);
            let writer = crate::navigator::lifecycle::Terminal::new(writer);
            Rc::new(move |did_pop| writer.write(|ctx| callback(ctx, did_pop))) as Rc<dyn Fn(bool)>
        });
        let previous = std::mem::replace(&mut *self.entry.on_pop_invoked.borrow_mut(), callback);
        drop(previous);
    }
}
