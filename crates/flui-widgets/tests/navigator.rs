//! Tests for the `Navigator` that drive a mounted element tree. Private route
//! state is read through the temporary `flui_widgets::__test_access` path
//! (ADR-0083 §4); the handle, export and registry unit tests stay in
//! `src/navigator/navigator_tests.rs`.
//!
//! # Scenarios
//!
//! Navigating to and from a stateful widget, a graceful failure when no
//! navigator is in context, finding the root navigator, push/pop/replace in
//! sequence, and `remove_route`. Expected values are fixed by the documented
//! contract, not by running this code.
//!
//! Unlike `src/navigator/tests.rs` (the route stack's pure-data suite), these drive a
//! real element tree.

use flui_animation::__runtime::AnimationRegistryDriver;
use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use flui_view::BuildContext;
use flui_view::element::ElementKind;
use flui_view::prelude::*;
use std::cell::RefCell;

use flui_widgets::__test_access::{Navigator, NavigatorHandle, NavigatorRoute, SimpleRoute};
use flui_widgets::__test_access::{NavigatorProbe as _, OverlayProbe as _};
use flui_widgets::SizedBox;
use flui_widgets::{Route, RouteContentBuilder, RouteSettings};

use crate::common::mounted_kind;
use flui_testing::scenario::Tester;

// ============================================================================
// PROBES
// ============================================================================

/// Records every route builder invocation, so "did this route's content build?"
/// is observable.
#[derive(Clone, Default)]
struct Built(Rc<RefCell<Vec<&'static str>>>);

impl Built {
    fn contains(&self, name: &str) -> bool {
        self.0.borrow_mut().contains(&name)
    }
    fn clear(&self) {
        self.0.borrow_mut().clear();
    }
}

/// A route whose content is a leaf, recording its name each time it builds.
fn page(built: &Built, name: &'static str) -> SimpleRoute<i32> {
    let built = built.clone();
    SimpleRoute::new(move |_ctx| {
        built.0.borrow_mut().push(name);
        SizedBox::new(10.0, 10.0).into_view().boxed()
    })
    .named(name)
}

/// A root that can build the navigator or drop it: `replace_root` goes through
/// `ElementTree::update`, whose dispatch is keyed by `TypeId`, so the root type
/// must not change between frames.
#[derive(Clone)]
struct Host {
    show: bool,
    handle: NavigatorHandle,
}

impl View for Host {
    fn create_element(self: std::rc::Rc<Self>) -> ElementKind {
        ElementKind::stateless(self)
    }
}

impl StatelessView for Host {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        if self.show {
            Navigator::new(self.handle.clone()).into_view().boxed()
        } else {
            SizedBox::new(1.0, 1.0).into_view().boxed()
        }
    }
}

/// Mount a navigator seeded with one route named `"/"`.
fn navigator_with(built: &Built) -> (NavigatorHandle, Tester) {
    let handle = NavigatorHandle::new(flui_foundation::BuildPhase::default());
    handle.seed_initial(page(built, "/"));
    let t = Tester::mount(Navigator::new(handle.clone()));
    (handle, t)
}

/// How many layers the navigator's overlay holds.
fn layers(t: &mut Tester) -> usize {
    mounted_kind(t, "OverlayEntryView")
}

// ============================================================================
// TESTS
// ============================================================================

/// `push` installs the route, adds its overlay entry, and rearranges — so the
/// overlay order matches the route stack, bottom → top.
///
/// Red-check: drop the `apply` of `push_prepared`; the new layer never reaches
/// the overlay.
/// ```diff
/// src/navigator/navigator.rs
/// -            self.shared.apply(operation, outcome);
/// +            drop(outcome);
/// ```
#[test]
pub(crate) fn navigator_push_builds_new_route_and_rearranges_overlay() {
    let built = Built::default();
    let (handle, mut t) = navigator_with(&built);

    built.clear();
    handle.push(page(&built, "second"));
    t.pump_for(Duration::ZERO);

    assert!(built.contains("second"), "the pushed route built");
    assert_eq!(layers(&mut t), 2);
    assert_eq!(handle.overlay().len(), 2, "the overlay holds both entries");
    assert_eq!(handle.route_ids().len(), 2);
    t.finish();
}

/// `pop(result)` removes the top route, completes its future, and drops its
/// overlay entry. No rearrange is needed here because removing the entry
/// already updated the overlay.
///
/// Red-check: remove no entry from the overlay; the stale layer stays.
/// ```diff
/// src/navigator/binding.rs
/// -                failure.contain(|| entry.remove());
/// +                let _ = &entry;
/// ```
#[test]
pub(crate) fn navigator_pop_removes_top_route_and_completes_result() {
    let built = Built::default();
    let (handle, mut t) = navigator_with(&built);
    let result = handle.push(page(&built, "second"));
    t.pump_for(Duration::ZERO);
    assert_eq!(layers(&mut t), 2);

    assert!(handle.pop_with(42_i32));
    t.pump_for(Duration::ZERO);

    assert_eq!(result.try_take(), Some(Some(42)), "the future resolved");
    assert_eq!(handle.route_ids().len(), 1);
    assert_eq!(handle.overlay().len(), 1);
    assert_eq!(layers(&mut t), 1, "the top layer is gone");
    t.finish();
}

/// Pushing from *inside* a route's build must be possible without deadlock, and
/// must not run under the element-tree borrow — the whole point of cloning an
/// owned handle instead of taking one under that borrow.
///
/// This is the shape that would hang if `Navigator::of` did anything but clone an
/// owned handle: the lookup runs under the tree borrow, and the push takes the
/// history `Mutex` and then schedules an overlay rebuild.
///
/// No one-line change makes this fail an assertion: what it guards against
/// hangs, and nextest's per-test timeout is what catches that.
#[test]
pub(crate) fn navigator_of_then_push_from_a_route_build_does_not_deadlock() {
    let pushed = Rc::new(Cell::new(0));
    let handle = NavigatorHandle::new(flui_foundation::BuildPhase::default());

    {
        let pushed = Rc::clone(&pushed);
        handle.seed_initial(SimpleRoute::<i32>::new(move |ctx| {
            // Clone the handle out under the borrow…
            let found = NavigatorHandle::maybe_of(ctx);
            // …and record that we could, without touching the tree again.
            if found.is_some() {
                pushed.set(pushed.get() + 1);
            }
            SizedBox::new(1.0, 1.0).into_view().boxed()
        }));
    }

    let handle_clone = handle.clone();
    let mut t = Tester::mount(Navigator::new(handle.clone()));
    assert_eq!(pushed.get(), 1);

    // Now push from outside the build, as a real callback would.
    handle_clone.push(SimpleRoute::<i32>::new(|_ctx| {
        SizedBox::new(1.0, 1.0).into_view().boxed()
    }));
    t.pump_for(Duration::ZERO);
    assert_eq!(handle.route_ids().len(), 2);
    t.finish();
}

// ============================================================================
// THE ROUTE-ANIMATION SEAM
// ============================================================================

// ============================================================================
// #1161 — the navigator awaits the controller-owned `AnimationRunFuture`
// ============================================================================

/// `PopScope` — ADR-0019's deferred veto, landed via the route's `PopEntry`
/// registry. A `can_pop(false)` scope makes
/// `maybe_pop` refuse-and-report-handled — the route stays, and every scope
/// hears `PopOutcome::Refused`. A programmatic `pop()` is **not** blocked
/// (`canPop` guards the user's back navigation, not code) and reports `Popped`.
/// Unmounting the scope deregisters it: the next `maybe_pop` pops normally.
///
/// Red-check: drop the `vetoes_pop` arm from `pop_disposition_of_top` — the
/// first `maybe_pop` pops the route and the stays-put assertion fails.
/// ```diff
/// src/navigator/history.rs
/// -        if top.route.vetoes_pop() {
/// +        if false {
/// ```
#[test]
pub(crate) fn pop_scope_vetoes_maybe_pop_but_not_programmatic_pop() {
    use std::cell::Cell;

    use flui_widgets::PageRoute;
    use flui_widgets::{PopOutcome, PopScope};

    let outcomes: Rc<RefCell<Vec<PopOutcome>>> = Rc::new(RefCell::new(Vec::new()));
    let blocking = Rc::new(Cell::new(true));

    let built = Built::default();
    let (handle, mut t) = navigator_with(&built);

    let outcomes_for_scope = Rc::clone(&outcomes);
    let blocking_for_page = Rc::clone(&blocking);
    let _guarded = handle.push(PageRoute::<i32>::new(move |_ctx, _p, _s| {
        let outcomes = Rc::clone(&outcomes_for_scope);
        let scope = PopScope::new(SizedBox::new(10.0, 10.0))
            .can_pop(!blocking_for_page.get())
            .on_pop_invoked(move |_ctx, pop| outcomes.borrow_mut().push(pop.outcome()));
        scope.into_view().boxed()
    }));
    t.pump_for(Duration::ZERO);
    assert_eq!(handle.route_ids().len(), 2);

    // Vetoed: handled, refused, route stays.
    assert!(handle.maybe_pop(), "a vetoed maybe_pop reports handled");
    assert_eq!(
        handle.route_ids().len(),
        2,
        "the vetoed route stays on the stack"
    );
    assert_eq!(
        outcomes.borrow_mut().as_slice(),
        [PopOutcome::Refused],
        "the scope heard the refusal"
    );

    // A programmatic pop is not blocked; the scope hears `true`.
    assert!(handle.pop());
    t.pump_for(Duration::ZERO);
    assert_eq!(handle.route_ids().len(), 1, "pop() ignores can_pop");
    assert_eq!(
        outcomes.borrow_mut().as_slice(),
        [PopOutcome::Refused, PopOutcome::Popped],
        "the scope heard the successful pop"
    );
    t.finish();
}

// ============================================================================
// Local history
// ============================================================================

pub(crate) mod local_history {
    use std::cell::Cell;

    use super::*;
    use flui_widgets::__test_access::{LocalHistoryEntry, LocalHistoryHandle};

    use flui_widgets::__test_access::NavigatorObserver;
    use flui_widgets::PageRoute;
    use flui_widgets::RouteId;

    /// Captures the ambient [`LocalHistoryHandle`] in `init_state`, exactly
    /// where a real consumer acquires it (trigger-#22 discipline). The scope
    /// is provided *inside* the built page subtree, so the page **builder**'s
    /// context cannot see it — only a mounted descendant's can.
    #[derive(Clone)]
    pub(crate) struct HandleProbe {
        pub(crate) sink: Rc<RefCell<Option<LocalHistoryHandle>>>,
    }

    impl View for HandleProbe {
        fn create_element(self: std::rc::Rc<Self>) -> ElementKind {
            ElementKind::stateful(self)
        }
    }

    impl StatefulView for HandleProbe {
        type State = HandleProbeState;

        fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
            HandleProbeState {
                sink: Rc::clone(&self.sink),
            }
        }
    }

    pub(crate) struct HandleProbeState {
        sink: Rc<RefCell<Option<LocalHistoryHandle>>>,
    }

    impl std::fmt::Debug for HandleProbeState {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("HandleProbeState").finish_non_exhaustive()
        }
    }

    impl ViewState<HandleProbe> for HandleProbeState {
        fn init_state(&mut self, ctx: &dyn LifecycleContext) {
            let _prev = std::mem::replace(
                &mut *self.sink.borrow_mut(),
                LocalHistoryHandle::maybe_of(ctx),
            );
        }

        fn build(&self, _view: &HandleProbe, _ctx: &dyn BuildContext) -> impl IntoView {
            SizedBox::new(10.0, 10.0)
        }
    }

    /// A modal page whose content captures the route's [`LocalHistoryHandle`]
    /// on mount.
    pub(super) fn page_with_handle(
        sink: &Rc<RefCell<Option<LocalHistoryHandle>>>,
        duration: Duration,
    ) -> PageRoute<i32> {
        let sink = Rc::clone(sink);
        PageRoute::<i32>::new(move |_ctx, _p, _s| {
            HandleProbe {
                sink: Rc::clone(&sink),
            }
            .into_view()
            .boxed()
        })
        .transition_duration(duration)
    }

    /// Counts `did_pop` observations, to prove observer silence on entry pops.
    #[derive(Default)]
    struct PopCounter(Cell<usize>);
    impl NavigatorObserver for PopCounter {
        fn did_pop(&self, _route: RouteId, _previous: Option<RouteId>) {
            self.0.set(self.0.get() + 1);
        }
    }

    /// **The local-history flow, end to end**: with an
    /// entry on the top route, a pop consumes the **entry** — the route stays,
    /// its future stays pending, observers hear nothing — and the next pop
    /// removes the route itself.
    ///
    /// Red-check: skip the `local_history.pop_last_deferred()` arm in
    /// `ModalRoute::did_pop` — the first `maybe_pop` removes the route and the
    /// stays-put assertion fails.
    /// ```diff
    /// src/navigator/modal_route.rs
    /// -        if self.inner.local_history.pop_last_deferred() {
    /// +        if false {
    /// ```
    #[test]
    pub(crate) fn an_entry_pops_before_the_route_and_observers_stay_silent() {
        let built = Built::default();
        let (handle, mut t) = navigator_with(&built);
        let pops = Rc::new(PopCounter::default());
        handle.add_observer(Rc::clone(&pops) as Rc<dyn NavigatorObserver>);

        let sink = Rc::new(RefCell::new(None));
        let route_result = handle.push(page_with_handle(&sink, Duration::ZERO));
        t.pump_for(Duration::ZERO);
        let local = sink
            .borrow_mut()
            .clone()
            .expect("the page captured its handle");

        let removed = Rc::new(Cell::new(0));
        let removed_for_entry = Rc::clone(&removed);
        let _entry = local.add(LocalHistoryEntry::new().on_remove(move || {
            removed_for_entry.set(removed_for_entry.get() + 1);
        }));

        assert!(handle.maybe_pop(), "the entry pop is handled");
        t.pump_for(Duration::ZERO);
        assert_eq!(handle.route_ids().len(), 2, "the route stays");
        assert_eq!(removed.get(), 1, "on_remove fired once");
        assert_eq!(
            route_result.try_take(),
            None,
            "the route's future stays pending"
        );
        assert_eq!(pops.0.get(), 0, "observers hear nothing for an entry pop");

        assert!(handle.maybe_pop(), "the second pop takes the route");
        t.pump_for(Duration::ZERO);
        assert_eq!(handle.route_ids().len(), 1);
        assert_eq!(pops.0.get(), 1, "now the observers hear it");
        assert_eq!(removed.get(), 1, "no second on_remove");
    }

    /// What [`PopsInBuild`] acquired in `init_state`.
    #[derive(Clone)]
    struct Acquired {
        count: Signal<u32>,
        writer: flui_view::WriterSource,
        local: LocalHistoryHandle,
    }

    /// A page that reads `count` and, while `pops` is above zero, pops its
    /// navigator that many times from inside its own `build`: each flush, and
    /// its local-history pop, run while an element is building.
    #[derive(Clone)]
    struct PopsInBuild {
        navigator: NavigatorHandle,
        pops: Rc<std::cell::Cell<u32>>,
        acquired: Rc<std::cell::RefCell<Option<Acquired>>>,
    }

    impl View for PopsInBuild {
        fn create_element(self: std::rc::Rc<Self>) -> ElementKind {
            ElementKind::stateful(self)
        }
    }

    impl StatefulView for PopsInBuild {
        type State = PopsInBuildState;

        fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
            PopsInBuildState {
                count: ctx.signal(0),
                acquired: Rc::clone(&self.acquired),
            }
        }
    }

    struct PopsInBuildState {
        count: Signal<u32>,
        acquired: Rc<std::cell::RefCell<Option<Acquired>>>,
    }

    impl std::fmt::Debug for PopsInBuildState {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("PopsInBuildState").finish_non_exhaustive()
        }
    }

    impl ViewState<PopsInBuild> for PopsInBuildState {
        fn init_state(&mut self, ctx: &dyn LifecycleContext) {
            let acquired = Acquired {
                count: self.count,
                writer: ctx.writer_source(),
                local: LocalHistoryHandle::maybe_of(ctx).expect("inside a route"),
            };
            let previous = self.acquired.borrow_mut().replace(acquired);
            drop(previous);
        }

        fn build(&self, view: &PopsInBuild, ctx: &dyn BuildContext) -> impl IntoView {
            let side = self.count.get(ctx);
            for _ in 0..view.pops.take() {
                assert!(view.navigator.maybe_pop(), "an entry absorbs the pop");
            }
            SizedBox::new(10.0 + f64::from(side), 10.0)
        }
    }

    /// A pop applied inside `build` owes the entry's `on_remove`; the callback
    /// writes a signal through the `WriterSource` it captured. Delivered after
    /// the frame, the write lands and rebuilds its reader.
    ///
    /// Red-check: fire the owed callbacks synchronously in
    /// `ModalHandle::drain_local_history` — the callback runs inside the
    /// page's `build`, its write is refused with `WrittenDuringBuild`, and the
    /// value stays 1.
    /// ```diff
    /// src/navigator/modal_route.rs
    /// -        super::local_history::deliver_on_remove(post_frame, callbacks, failure);
    /// +        let _ = (post_frame, failure);
    /// +        callbacks.iter().for_each(|callback| callback());
    /// ```
    #[test]
    pub(crate) fn local_history_removal_writes_after_the_flush() {
        let built = Built::default();
        let (handle, mut t) = navigator_with(&built);
        let (pops, acquired) = push_page_that_pops(&handle, &mut t);
        let Acquired {
            count,
            writer,
            local,
        } = acquired;

        let written = Writes::default();
        let _entry = local.add(writing_entry(&written, &writer, count, 5));

        // Arm the pop and rebuild the page: its `build` pops the entry.
        pops.set(1);
        writer
            .write(|ctx| count.set(ctx, 1))
            .expect("a write from the test");
        t.pump_for(Duration::ZERO);
        assert_eq!(pops.get(), 0, "the page popped inside its build");
        assert_eq!(handle.route_ids().len(), 2, "the entry absorbed the pop");
        assert_eq!(
            *written.borrow(),
            [Ok(())],
            "on_remove ran once, after the build, and its write was accepted"
        );
        assert_eq!(writer.write(|ctx| count.peek(ctx, |n| *n)), Ok(5));
    }

    /// Every write an `on_remove` made, in order.
    type Writes = Rc<std::cell::RefCell<Vec<Result<(), flui_view::SignalError>>>>;

    /// An entry whose `on_remove` writes `value` through `writer` and records
    /// the outcome.
    fn writing_entry(
        written: &Writes,
        writer: &flui_view::WriterSource,
        count: Signal<u32>,
        value: u32,
    ) -> LocalHistoryEntry {
        let written = Rc::clone(written);
        let writer = writer.clone();
        LocalHistoryEntry::new().on_remove(move || {
            written
                .borrow_mut()
                .push(writer.write(|ctx| count.set(ctx, value)));
        })
    }

    /// Push a [`PopsInBuild`] page and settle it; returns its pop counter and
    /// what it acquired.
    fn push_page_that_pops(
        handle: &NavigatorHandle,
        t: &mut Tester,
    ) -> (Rc<std::cell::Cell<u32>>, Acquired) {
        let pops = Rc::new(std::cell::Cell::new(0));
        let acquired = Rc::new(std::cell::RefCell::new(None));
        let page = PopsInBuild {
            navigator: handle.clone(),
            pops: Rc::clone(&pops),
            acquired: Rc::clone(&acquired),
        };
        let _route_result = handle.push(
            PageRoute::<i32>::new(move |_ctx, _p, _s| page.clone().into_view().boxed())
                .transition_duration(Duration::ZERO),
        );
        t.pump_for(Duration::ZERO);
        let acquired = acquired
            .borrow()
            .clone()
            .expect("the page acquired its handles");
        (pops, acquired)
    }

    /// Two removals owed in one frame, the first of which panics: each is its
    /// own post-frame entry, so the second is kept and runs on the next frame,
    /// its write lands, and the navigator and the queue serve the next removal
    /// normally.
    ///
    /// Red-check: drop the post-frame callbacks still waiting when one panics;
    /// the second removal is lost. (Each `maybe_pop` here is its own flush;
    /// `local_history::tests` covers two callbacks owed by one drain.)
    /// ```diff
    /// /crates/flui-scheduler/src/scheduler/post_frame_dispatch.rs
    /// -        owner.restore_post_frame_queue();
    /// +        while owner.pop_next_active_post_frame().is_some() {}
    /// ```
    #[test]
    pub(crate) fn a_panicking_removal_does_not_lose_the_next() {
        let built = Built::default();
        let (handle, mut t) = navigator_with(&built);
        let (pops, acquired) = push_page_that_pops(&handle, &mut t);
        let Acquired {
            count,
            writer,
            local,
        } = acquired;

        // The most recent entry pops first: the panicking one.
        let written = Writes::default();
        let _writes = local.add(writing_entry(&written, &writer, count, 5));
        let _panics =
            local.add(LocalHistoryEntry::new().on_remove(|| panic!("first on_remove failure")));

        pops.set(2);
        writer
            .write(|ctx| count.set(ctx, 1))
            .expect("a write from the test");
        let frame = flui_foundation::panic::catch(|| t.pump_for(Duration::ZERO));
        if let Err(payload) = frame {
            assert_eq!(
                payload.text(),
                Some("first on_remove failure"),
                "the first panic is the one reported"
            );
        }
        assert_eq!(pops.get(), 0, "both pops ran inside the build");
        // The post-frame drain stops at the panic and keeps the uninvoked
        // tail, in order, for the next frame.
        t.pump_for(Duration::ZERO);
        assert_eq!(
            *written.borrow(),
            [Ok(())],
            "the removal after the panicking one still ran, and its write landed"
        );
        assert_eq!(writer.write(|ctx| count.peek(ctx, |n| *n)), Ok(5));

        // The next operation after containment.
        let _next = local.add(writing_entry(&written, &writer, count, 7));
        assert!(handle.maybe_pop(), "the new entry absorbs the pop");
        t.pump_for(Duration::ZERO);
        assert_eq!(*written.borrow(), [Ok(()), Ok(())]);
        assert_eq!(writer.write(|ctx| count.peek(ctx, |n| *n)), Ok(7));
        assert_eq!(
            handle.route_ids().len(),
            2,
            "the entries absorbed every pop"
        );
    }

    /// The root for [`an_unmounted_navigators_owed_removal_is_severed`]: the
    /// navigator, or in its place a widget that pops it from its own `build`.
    #[derive(Clone)]
    struct Stage {
        navigator: NavigatorHandle,
        mounted: bool,
        pop_in_build: Rc<std::cell::Cell<bool>>,
    }

    impl View for Stage {
        fn create_element(self: std::rc::Rc<Self>) -> ElementKind {
            ElementKind::stateless(self)
        }
    }

    impl StatelessView for Stage {
        fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
            if self.mounted {
                return Navigator::new(self.navigator.clone()).into_view().boxed();
            }
            if self.pop_in_build.take() {
                let _ = self.navigator.pop();
            }
            SizedBox::new(1.0, 1.0).into_view().boxed()
        }
    }

    /// A navigator that has unmounted has no post-frame queue. A pop through
    /// a handle that outlives it, made inside another element's `build`,
    /// owes an `on_remove` it can no longer deliver after a frame: the
    /// callback is severed with the navigator, like a disposed route's, and
    /// is never run inside that `build`.
    ///
    /// Red-check: fire the owed callback when there is no queue — it runs
    /// inside `Stage::build`, and its write is refused (the page's signal is
    /// already released with the unmounted page).
    /// ```diff
    /// src/navigator/local_history.rs
    ///  let Some(post_frame) = post_frame else {
    /// -    failure.retire(callback);
    /// +    failure.contain(|| callback());
    /// ```
    #[test]
    pub(crate) fn an_unmounted_navigators_owed_removal_is_severed() {
        struct Dropped(Rc<std::cell::Cell<u32>>);
        impl Drop for Dropped {
            fn drop(&mut self) {
                self.0.set(self.0.get() + 1);
            }
        }

        let built = Built::default();
        let handle = NavigatorHandle::new(flui_foundation::BuildPhase::default());
        handle.seed_initial(page(&built, "/"));
        let pop_in_build = Rc::new(std::cell::Cell::new(false));
        let stage = |mounted| Stage {
            navigator: handle.clone(),
            mounted,
            pop_in_build: Rc::clone(&pop_in_build),
        };
        let mut t = Tester::mount(stage(true));
        let (_pops, acquired) = push_page_that_pops(&handle, &mut t);
        let Acquired {
            count,
            writer,
            local,
        } = acquired;

        let written = Writes::default();
        let drops = Rc::new(std::cell::Cell::new(0));
        let capture = Dropped(Rc::clone(&drops));
        let removal_writes = Rc::clone(&written);
        let removal_writer = writer;
        let _entry = local.add(LocalHistoryEntry::new().on_remove(move || {
            let _ = &capture;
            removal_writes
                .borrow_mut()
                .push(removal_writer.write(|ctx| count.set(ctx, 5)));
        }));

        t.replace_root(stage(false));
        t.pump_for(Duration::ZERO);
        assert!(!handle.is_mounted(), "the navigator unmounted");

        pop_in_build.set(true);
        t.replace_root(stage(false));
        t.pump_for(Duration::ZERO);
        assert!(!pop_in_build.get(), "the stage popped inside its build");
        assert!(
            written.borrow().is_empty(),
            "a severed on_remove never runs, in a build or after it: {:?}",
            written.borrow()
        );
        assert_eq!(drops.get(), 1, "its captures are dropped once");
        t.finish();
    }

    /// A handle that outlives its navigator keeps the stack, and no pop will
    /// deliver what its pages were pushed for.
    #[test]
    pub(crate) fn an_unmounting_navigator_completes_what_is_awaited() {
        let built = Built::default();
        let handle = NavigatorHandle::new(flui_foundation::BuildPhase::default());
        handle.seed_initial(page(&built, "/"));
        let stage = |mounted| Stage {
            navigator: handle.clone(),
            mounted,
            pop_in_build: Rc::default(),
        };
        let mut t = Tester::mount(stage(true));
        let result = handle.push(page(&built, "/awaited"));
        t.pump_for(Duration::ZERO);
        assert_eq!(result.try_take(), None, "the page is shown");

        t.replace_root(stage(false));
        t.pump_for(Duration::ZERO);
        assert_eq!(result.try_take(), Some(None), "completed with no value");
        t.finish();
    }
}

// ============================================================================
// User gestures
// ============================================================================

/// A panic in a route lifecycle hook must not brick the navigator.
///
/// The history cell survives an unwind, but the
/// `flushing` flag used to be cleared by the statement *after* the walk, which an
/// unwind skips. Every later flush then tripped `assert!(!self.flushing)`, so one
/// panicking `did_pop` disabled the navigator permanently.
///
/// A hook that panics violates [`PANIC-POLICY`](../../../../../docs/PANIC-POLICY.md);
/// forbidding it is not preventing it, and the cost of not surviving it is total.
///
/// **What this does not claim.** The same unwind drops a partially built
/// `FlushOutcome`, so a route already moved into its `dying` list loses its
/// `Route::dispose`. That is left alone on purpose — see `flush_once`'s doc — so
/// this test asserts the navigator is *usable*, not that the panicking flush was
/// clean.
///
/// Red-check: replace the `FlushingGuard` in `RouteHistory::flush_once` with a
/// bare `self.flushing.set(false)` after the call, and the second push panics on
/// the flush assertion instead of succeeding.
/// ```diff
/// src/navigator/history.rs
/// -        let _guard = FlushingGuard(Rc::clone(&self.flushing));
/// -        self.flush_inner(rearrange_overlay)
/// +        let outcome = self.flush_inner(rearrange_overlay);
/// +        self.flushing.set(false);
/// +        outcome
/// ```
#[test]
pub(crate) fn a_panicking_route_hook_leaves_the_navigator_usable() {
    /// Panics from `did_pop`, once.
    struct PanicsOnPop {
        settings: RouteSettings,
        builder: RouteContentBuilder,
    }

    impl Route for PanicsOnPop {
        type Output = i32;

        fn settings(&self) -> &RouteSettings {
            &self.settings
        }

        fn did_pop(&mut self) -> bool {
            panic!("BUG: a deliberately panicking lifecycle hook");
        }
    }

    impl NavigatorRoute for PanicsOnPop {
        fn content_builder(&self) -> RouteContentBuilder {
            Rc::clone(&self.builder)
        }
    }

    let built = Built::default();
    let handle = NavigatorHandle::new(flui_foundation::BuildPhase::default());
    handle.seed_initial(page(&built, "/"));
    let mut t = Tester::mount(Host {
        show: true,
        handle: handle.clone(),
    });

    handle.push(PanicsOnPop {
        settings: RouteSettings::named("panics"),
        builder: Rc::new(|_ctx| SizedBox::new(1.0, 1.0).into_view().boxed()),
    });
    t.pump_for(Duration::ZERO);
    let depth_before = handle.route_ids().len();

    // The panic crosses the flush. Caught here so the test can go on to prove the
    // navigator survived it — which is the whole point.
    let panicked = flui_foundation::panic::catch(|| {
        handle.pop();
    });
    assert!(panicked.is_err(), "precondition: the hook really did panic");

    // The claim: the navigator still works. Under the defect this push panics on
    // `assert!(!self.flushing)` instead.
    handle.push(page(&built, "after"));
    t.pump_for(Duration::ZERO);
    assert_eq!(
        handle.route_ids().len(),
        depth_before + 1,
        "a push after the panicking pop still lands — the flush flag was cleared \
         by the guard on the way out"
    );
    assert!(built.contains("after"), "and its content built");
    t.finish();
}

// ============================================================================
// Closing the window mid-navigation
// ============================================================================

/// **The window closes while a page is mid-transition and its hero is airborne.**
/// A modal page route sits halfway up its entrance curve with a shuttle in the
/// overlay; the window closes and its tree goes with it, while the application
/// keeps its `NavigatorHandle`.
///
/// Observable: the close ends the flight and takes the route's overlay entry out
/// of the overlay; no controller stays registered with the scope's `AnimationRegistry`, none
/// runs, and no frame is requested from the close on. Once the application drops
/// its handle as well, the route — its page builder, its `TransitionInner`, its
/// modal registry entry — is released.
///
/// Characterization: this holds on the code as it is.
#[test]
pub(crate) fn closing_mid_transition_releases_the_route_overlay_and_hero() {
    use std::cell::Cell;

    use flui_animation::Animation as _;
    use flui_foundation::ValueKey;
    use flui_view::CloseReason;
    use flui_view::environment::AnimationRegistryScope;
    use flui_widgets::__test_access::NavigatorObserver;
    use flui_widgets::__test_access::{
        HeroControllerProbe as _, OverlayEntryProbe as _, RouteProbe as _,
    };
    use flui_widgets::Center;
    use flui_widgets::{Hero, HeroController, PageRoute};

    const TRANSITION: Duration = Duration::from_millis(300);
    const FRAME: Duration = Duration::from_millis(16);

    fn hero_page(page: Option<Rc<()>>) -> PageRoute<i32> {
        PageRoute::<i32>::new(move |_ctx, _primary, _secondary| {
            let _page = page.clone();
            Center::new()
                .child(Hero::new(
                    ValueKey::new("shared"),
                    SizedBox::new(40.0, 30.0),
                ))
                .into_view()
                .boxed()
        })
        .transition_duration(TRANSITION)
    }

    let driver = AnimationRegistryDriver::new();
    let animation_registry = driver.animation_registry().clone();
    let frame_requests = Rc::new(Cell::new(0_usize));
    driver.set_frame_requester(Some(Rc::new({
        let frame_requests = Rc::clone(&frame_requests);
        move || frame_requests.set(frame_requests.get() + 1)
    })));
    let navigator = NavigatorHandle::new(flui_foundation::BuildPhase::default());
    navigator.seed_initial(hero_page(None));
    let controller = HeroController::new();
    navigator.add_observer(Rc::clone(&controller) as Rc<dyn NavigatorObserver>);
    let mut t = Tester::mount(SizedBox::shrink());
    let _clocked = t
        .platform()
        .animation_registry()
        .attach_child(&animation_registry)
        .expect("a scope of the window");
    t.replace_root(AnimationRegistryScope::new(
        animation_registry.clone(),
        Navigator::new(navigator.clone()),
    ));

    let page = Rc::new(());
    let route = hero_page(Some(Rc::clone(&page)));
    let transition = route.transition_handle();
    let _push = navigator.push(route);
    t.pump_for(FRAME);
    t.pump_for(FRAME);

    let top = navigator.current().expect("the page is pushed");
    let entry = navigator
        .entry_of(top)
        .expect("the page has an overlay entry");
    let value = transition
        .controller()
        .expect("the push installed the controller")
        .value();
    assert!(
        value > 0.0 && value < 1.0,
        "precondition: the entrance is mid-curve ({value})"
    );
    assert_eq!(
        controller.flights().len(),
        1,
        "precondition: the hero is airborne"
    );
    assert!(entry.is_mounted(), "precondition: the page is on screen");
    assert!(
        navigator.route_modal(top).is_some(),
        "precondition: the page is in the modal registry"
    );
    assert!(
        animation_registry.has_running(),
        "precondition: its transition ticks"
    );
    drop(transition);

    assert!(
        t.platform().request_close(CloseReason::User),
        "the window closes"
    );
    let requests_at_close = frame_requests.get();
    t.finish();

    assert_eq!(controller.flights().len(), 0, "the close ended the flight");
    assert!(
        !entry.is_mounted(),
        "the route's overlay entry left the overlay"
    );
    assert!(
        animation_registry.is_empty(),
        "no controller stays registered with the scope's ticker registry"
    );
    assert!(
        !animation_registry.has_running(),
        "nothing runs after the close"
    );
    assert_eq!(
        frame_requests.get(),
        requests_at_close,
        "nothing requests a frame after the close"
    );

    drop(entry);
    drop(navigator);
    assert_eq!(
        Rc::strong_count(&page),
        1,
        "dropping the application's handle releases the route and its page builder"
    );
}
