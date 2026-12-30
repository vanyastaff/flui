//! Multi-instance [`NavigationBlocker`] supporting N concurrent blockers across
//! router navigation operations (`push`, `replace`, `go`, `pop`, System Back,
//! `PageHandle` pops/dismissals, and back gestures) with automatic cleanup on
//! unmount and HMR (`TanStack#701`, `TanStack#834`, `TanStack#6393`,
//! `react-router#10073`, `react-router#12182`).

use std::cell::{Cell, RefCell};
use std::fmt;
use std::marker::PhantomData;
use std::num::NonZeroU64;
use std::rc::Rc;

use flui_foundation::CreationSite;
use flui_view::element::ElementKind;
use flui_view::handler::Handler;
use flui_view::navigation::RoutePath;
use flui_view::prelude::*;
use flui_view::{BoxedView, EventContext, EventOutcome, WriterSource};

use crate::interaction::hidden_scope::HiddenScope;
use crate::navigator::PageHandle;
use crate::navigator::lifecycle::Terminal;

use super::routable::Routable;
use super::router::RouterScope;
use super::stack_core::StackCore;

/// Process-local identity of one mounted [`NavigationBlocker`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct BlockerId(NonZeroU64);

impl BlockerId {
    pub(super) const fn new(raw: NonZeroU64) -> Self {
        Self(raw)
    }
}

/// Which navigation edit a [`NavigationBlocker`] is evaluating.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockerCause {
    /// `RouterHandle::push` or `push_for_result`.
    Push,
    /// `RouterHandle::replace`.
    Replace,
    /// `RouterHandle::go` or an inbound `Go` URL intent.
    Go,
    /// `RouterHandle::pop`, `PageHandle` pop/dismiss, System Back, or a back
    /// gesture.
    Pop,
}

/// What a [`NavigationBlocker`] decides for a candidate navigation edit.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockerDecision {
    /// Allow the navigation edit to proceed.
    Allow,
    /// Block the navigation edit, leaving the stack unchanged.
    Block,
}

/// Details of an attempted navigation edit passed to a [`NavigationBlocker`]
/// predicate and `on_blocked` callback before the edit commits.
#[derive(Debug, Clone, Copy)]
pub struct BlockedNavigation<'a> {
    from: Option<&'a RoutePath>,
    to: Option<&'a RoutePath>,
    cause: BlockerCause,
}

impl<'a> BlockedNavigation<'a> {
    pub(super) const fn new(
        from: Option<&'a RoutePath>,
        to: Option<&'a RoutePath>,
        cause: BlockerCause,
    ) -> Self {
        Self { from, to, cause }
    }

    /// The location the edit leaves, if any: the one on top, or that of the
    /// covered page [`PageHandle::dismiss`] takes off.
    #[must_use]
    pub const fn from(&self) -> Option<&'a RoutePath> {
        self.from
    }

    /// Target location of the navigation edit, if known (`None` for a `Pop`).
    #[must_use]
    pub const fn to(&self) -> Option<&'a RoutePath> {
        self.to
    }

    /// Which navigation edit is being attempted.
    #[must_use]
    pub const fn cause(&self) -> BlockerCause {
        self.cause
    }
}

pub(super) type BlockerPredicate = Rc<dyn Fn(&BlockedNavigation<'_>) -> BlockerDecision>;
/// Unbound `on_blocked` hook recorded through [`Handler`] (ADR-0496 §1).
type UnboundBlockerCallback = Rc<dyn Fn(&mut EventContext<'_>, &BlockedNavigation<'_>)>;
/// Bound `on_blocked` callback invoked through its widget's [`WriterSource`].
pub(super) type BlockerCallback = Rc<dyn Fn(&BlockedNavigation<'_>)>;

/// Live blocker entry stored on `RouterShared::blockers`.
#[derive(Clone)]
pub(super) struct RegisteredBlocker {
    pub(super) id: BlockerId,
    pub(super) predicate: Rc<RefCell<BlockerPredicate>>,
    pub(super) on_blocked: Rc<RefCell<Option<BlockerCallback>>>,
    /// Enclosing page or popup, if any: one another page covers is skipped
    /// (unless targeted by `PageHandle::dismiss`), and one under a popup is not.
    pub(super) page: Rc<RefCell<Option<PageHandle>>>,
    /// Whether this blocker sits inside a [`HiddenScope`] (e.g. a parked branch).
    pub(super) hidden: Rc<Cell<bool>>,
}

/// Blocks navigation edits on the enclosing [`Router<R>`](super::Router) while active.
///
/// Unlike single-blocker designs, any number of `NavigationBlocker<R>` widgets
/// may be mounted concurrently anywhere under a `Router<R>`. Every blocker on
/// the active page (outside hidden/parked subtrees, and regardless of open
/// pageless popups) is consulted synchronously before the router mutates its
/// stack; if any returns [`BlockerDecision::Block`], the edit returns
/// [`RouterError::Blocked`](super::RouterError::Blocked) (or refuses the pop)
/// and each blocking widget's `on_blocked` callback runs outside all borrows.
///
/// It is for work a user would lose by an edit, one made under an open dialog
/// included; a popup of a plain navigator around the `Router` covers it, as a
/// page does. [`RouterHandle::recheck`](super::RouterHandle::recheck) does not
/// ask it: an entry the guard no longer admits leaves, and the router goes where
/// the guard sends it. A page that only asks
/// before a Back takes a [`PopScope`](crate::PopScope), which is asked first
/// and holds no edit of a [`RouterHandle`](super::RouterHandle); who may enter
/// an entry is [`Router::guard`](super::Router::guard)'s to say, asked last.
///
/// Each blocker unregisters automatically in `dispose`, leaving zero stale
/// state across unmounts or hot reloads.
pub struct NavigationBlocker<R: Routable> {
    child: BoxedView,
    predicate: Terminal<BlockerPredicate>,
    on_blocked: Option<UnboundBlockerCallback>,
    site: CreationSite,
    _route: PhantomData<fn() -> R>,
}

impl<R: Routable> Drop for NavigationBlocker<R> {
    fn drop(&mut self) {
        let predicate = self.predicate.withdraw();
        let on_blocked = Terminal::new(self.on_blocked.take());
        drop((predicate, on_blocked));
    }
}

impl<R: Routable> Clone for NavigationBlocker<R> {
    fn clone(&self) -> Self {
        Self {
            child: self.child.clone(),
            predicate: Terminal::new(Rc::clone(&self.predicate)),
            on_blocked: self.on_blocked.clone(),
            site: self.site,
            _route: PhantomData,
        }
    }
}

impl<R: Routable> fmt::Debug for NavigationBlocker<R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NavigationBlocker")
            .field("route_type", &std::any::type_name::<R>())
            .finish_non_exhaustive()
    }
}

impl<R: Routable> NavigationBlocker<R> {
    /// Wrap `child` with a blocker that defaults to allowing all navigation
    /// until [`when`](Self::when) or [`when_fn`](Self::when_fn) enables it.
    #[must_use]
    #[track_caller]
    pub fn new(child: impl IntoView) -> Self {
        Self {
            child: child.into_view().boxed(),
            predicate: Terminal::new(Rc::new(|_| BlockerDecision::Allow)),
            on_blocked: None,
            site: CreationSite::here(),
            _route: PhantomData,
        }
    }

    /// Block all navigation edits whenever `blocked` is `true`.
    #[must_use]
    pub fn when(mut self, blocked: bool) -> Self {
        let decision = if blocked {
            BlockerDecision::Block
        } else {
            BlockerDecision::Allow
        };
        let prev = self.predicate.withdraw();
        drop(prev);
        self.predicate = Terminal::new(Rc::new(move |_| decision));
        self
    }

    /// Block navigation edits dynamically based on the attempted
    /// [`BlockedNavigation`].
    #[must_use]
    pub fn when_fn(
        mut self,
        predicate: impl Fn(&BlockedNavigation<'_>) -> BlockerDecision + 'static,
    ) -> Self {
        let prev = self.predicate.withdraw();
        drop(prev);
        self.predicate = Terminal::new(Rc::new(predicate));
        self
    }

    /// Callback invoked outside all router borrows whenever this blocker
    /// blocks a navigation edit. Receives `&mut EventContext<'_>` so the
    /// handler may mutate signals (for example, opening a confirmation state).
    #[must_use]
    #[track_caller]
    pub fn on_blocked<O: EventOutcome>(
        mut self,
        callback: impl for<'a> Fn(&mut EventContext<'_>, &BlockedNavigation<'a>) -> O + 'static,
    ) -> Self {
        let handler = Handler::new(callback);
        self.on_blocked = Some(Rc::new(
            move |ctx: &mut EventContext<'_>, blocked: &BlockedNavigation<'_>| {
                handler.enter(ctx)(ctx, blocked).report();
            },
        ));
        self
    }
}

impl<R: Routable> View for NavigationBlocker<R> {
    flui_view::__adopt_element!(flui_view::element::StatefulElement<Self>);

    fn create_element(self: Rc<Self>) -> ElementKind {
        ElementKind::stateful(self)
    }

    fn creation_site(&self) -> CreationSite {
        self.site
    }
}

fn bind_on_blocked(
    writer: &WriterSource,
    callback: Option<&UnboundBlockerCallback>,
) -> Option<BlockerCallback> {
    callback.map(|cb| {
        let cb = Terminal::new(Rc::clone(cb));
        let writer = Terminal::new(WriterSource::clone(writer));
        Rc::new(move |blocked: &BlockedNavigation<'_>| {
            writer.write(|ctx| cb(ctx, blocked));
        }) as BlockerCallback
    })
}

struct MountedBlocker<R: Routable> {
    core: Rc<dyn StackCore<R>>,
    id: BlockerId,
}

impl<R: Routable> Drop for MountedBlocker<R> {
    fn drop(&mut self) {
        self.core.unregister_blocker(self.id);
    }
}

/// Persistent state for [`NavigationBlocker`]. Opaque: public only because
/// [`StatefulView::State`] names it.
pub struct NavigationBlockerState<R: Routable> {
    writer: Terminal<WriterSource>,
    predicate: Rc<RefCell<BlockerPredicate>>,
    on_blocked: Rc<RefCell<Option<BlockerCallback>>>,
    page: Rc<RefCell<Option<PageHandle>>>,
    hidden: Rc<Cell<bool>>,
    mounted: Option<MountedBlocker<R>>,
}

impl<R: Routable> Drop for NavigationBlockerState<R> {
    fn drop(&mut self) {
        let writer = self.writer.withdraw();
        let mounted = self.mounted.take();
        drop((writer, mounted));
    }
}

impl<R: Routable> fmt::Debug for NavigationBlockerState<R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NavigationBlockerState")
            .field("mounted", &self.mounted.is_some())
            .finish_non_exhaustive()
    }
}

impl<R: Routable> NavigationBlockerState<R> {
    fn sync_scope(&mut self, ctx: &dyn LifecycleContext) {
        let next_page = PageHandle::of(ctx);
        let next_hidden = HiddenScope::is_hidden(ctx);
        let next_core = ctx.depend_on::<RouterScope<R>, _>(RouterScope::core);

        // Commit `page`, `hidden`, and `mounted` BEFORE dropping `prev_mounted`
        // or `prev_page` (whose `CapturedThemes` data may run user `Drop`, ADR-0287).
        let prev_page = self.page.replace(next_page);
        self.hidden.set(next_hidden);

        let same_core = match (&self.mounted, &next_core) {
            (Some(mounted), Some(core)) => Rc::ptr_eq(&mounted.core, core),
            (None, None) => true,
            _ => false,
        };
        let prev_mounted = if same_core {
            None
        } else {
            let old = self.mounted.take();
            if let Some(core) = next_core {
                let id = core.register_blocker(
                    Rc::clone(&self.predicate),
                    Rc::clone(&self.on_blocked),
                    Rc::clone(&self.page),
                    Rc::clone(&self.hidden),
                );
                self.mounted = Some(MountedBlocker { core, id });
            }
            old
        };
        drop(prev_mounted);
        drop(prev_page);
    }
}

impl<R: Routable> StatefulView for NavigationBlocker<R> {
    type State = NavigationBlockerState<R>;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        let writer = ctx.writer_source();
        let predicate = Rc::new(RefCell::new(Rc::clone(&self.predicate)));
        let on_blocked = Rc::new(RefCell::new(bind_on_blocked(
            &writer,
            self.on_blocked.as_ref(),
        )));
        let page = Rc::new(RefCell::new(PageHandle::of(ctx)));
        let hidden = Rc::new(Cell::new(HiddenScope::is_hidden(ctx)));
        let mounted = ctx
            .depend_on::<RouterScope<R>, _>(RouterScope::core)
            .map(|core| {
                let id = core.register_blocker(
                    Rc::clone(&predicate),
                    Rc::clone(&on_blocked),
                    Rc::clone(&page),
                    Rc::clone(&hidden),
                );
                MountedBlocker { core, id }
            });
        NavigationBlockerState {
            writer: Terminal::new(writer),
            predicate,
            on_blocked,
            page,
            hidden,
            mounted,
        }
    }
}

impl<R: Routable> ViewState<NavigationBlocker<R>> for NavigationBlockerState<R> {
    fn build(&self, view: &NavigationBlocker<R>, _ctx: &dyn BuildContext) -> impl IntoView {
        view.child.clone()
    }

    fn did_change_dependencies(&mut self, ctx: &dyn LifecycleContext) {
        self.sync_scope(ctx);
    }

    fn did_update_view(&mut self, _old: &NavigationBlocker<R>, new: &NavigationBlocker<R>) {
        let prev_pred = self.predicate.replace(Rc::clone(&new.predicate));
        let next_cb = bind_on_blocked(&self.writer, new.on_blocked.as_ref());
        let prev_cb = self.on_blocked.replace(next_cb);
        drop((prev_pred, prev_cb));
    }

    fn dispose(&mut self) {
        drop(self.mounted.take());
    }
}
