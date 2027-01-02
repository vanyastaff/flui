//! What a frame takes out of the trees is freed once the frame is out (ADR-0541 §2 to §5).

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use flui_foundation::ViewKey;
use flui_foundation::geometry::Size;
use flui_foundation::observe::{ElementUnmounted, TreeObserver};
use flui_rendering::delegates::{CustomPaintContext, CustomPainter};
use flui_runtime::frame_failure::{FailureDisposition, FrameFailureHandler, FrameFailureKind};
use flui_runtime::sink::SubmitVerdict;
use flui_runtime::testing::ScriptedSink;
use flui_runtime::ui_runtime::{FreeBudget, FreeingProgress, UiRuntime};
use flui_view::{
    BoxedView, BuildContext, GlobalKey, IntoView, KeyLookup, LifecycleContext, RebuildHandle,
    RebuildReason, StatefulView, StatelessView, UnmountHook, View, ViewExt, ViewState,
};
use flui_widgets::{Column, CustomPaint, SizedBox};

type Log = Rc<RefCell<Vec<&'static str>>>;

/// Runs a closure when it drops.
struct OnDrop(Box<dyn Fn()>);

impl Drop for OnDrop {
    fn drop(&mut self) {
        (self.0)();
    }
}

fn logging(log: &Log, entry: &'static str) -> OnDrop {
    let log = Rc::clone(log);
    OnDrop(Box::new(move || log.borrow_mut().push(entry)))
}

/// What the root shows and its handle to build again.
#[derive(Clone)]
struct RootContents {
    rows: Rc<RefCell<Vec<BoxedView>>>,
    handle: Rc<RefCell<Option<RebuildHandle>>>,
    key: GlobalKey<Root>,
    builds: Rc<Cell<u32>>,
}

impl RootContents {
    fn new(rows: Vec<BoxedView>) -> Self {
        Self {
            rows: Rc::new(RefCell::new(rows)),
            handle: Rc::default(),
            key: GlobalKey::new(),
            builds: Rc::default(),
        }
    }

    /// Takes every row away in the next frame.
    fn clear(&self) {
        self.rows.borrow_mut().clear();
        self.build_again();
    }

    fn build_again(&self) {
        let handle = self.handle.borrow();
        let handle = handle.as_ref().expect("the root is mounted");
        handle.schedule(RebuildReason::StateChange);
    }
}

#[derive(Clone)]
struct Root(RootContents);

struct RootState;

impl View for Root {
    fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateful(self)
    }

    fn key(&self) -> Option<&dyn ViewKey> {
        Some(&self.0.key)
    }
}

impl StatefulView for Root {
    type State = RootState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> RootState {
        *self.0.handle.borrow_mut() = Some(ctx.rebuild_handle());
        RootState
    }
}

impl ViewState<Root> for RootState {
    fn build(&self, view: &Root, _ctx: &dyn BuildContext) -> impl IntoView {
        view.0.builds.set(view.0.builds.get() + 1);
        Column::new(view.0.rows.borrow().clone())
    }
}

/// A row that tells of each step of its way out.
#[derive(Clone, StatefulView)]
struct Row {
    log: Log,
    _late: Rc<OnDrop>,
}

struct RowState {
    log: Log,
    // Registers the hook for as long as the state is there.
    _hook: UnmountHook,
    _drop: OnDrop,
}

impl StatefulView for Row {
    type State = RowState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> RowState {
        let log = Rc::clone(&self.log);
        RowState {
            log: Rc::clone(&self.log),
            _hook: ctx.on_unmount(Box::new(move || log.borrow_mut().push("hook"))),
            _drop: logging(&self.log, "state"),
        }
    }
}

impl ViewState<Row> for RowState {
    fn build(&self, _view: &Row, _ctx: &dyn BuildContext) -> impl IntoView {
        SizedBox::new(10.0, 10.0)
    }

    fn dispose(&mut self) {
        self.log.borrow_mut().push("dispose");
    }
}

/// A row whose view runs `late` when it is destroyed.
fn row(log: &Log, late: OnDrop) -> BoxedView {
    Row {
        log: Rc::clone(log),
        _late: Rc::new(late),
    }
    .boxed()
}

struct Unmounts(Log);

impl TreeObserver for Unmounts {
    fn element_unmounted(&self, _: &ElementUnmounted) {
        self.0.borrow_mut().push("unmounted");
    }
}

/// A runtime that shows `root_contents` after its first frame.
fn runtime(root_contents: &RootContents) -> UiRuntime {
    show(
        crate::owner_publication::runtime_with_wake(Arc::new(|| {})),
        root_contents,
    )
}

/// `runtime` after its first frame, which shows `root_contents`. Each of its operations destroys
/// all that waits, however slow the machine; a test of the portions sets its own budget.
fn show(mut runtime: UiRuntime, root_contents: &RootContents) -> UiRuntime {
    runtime.set_free_budget(FreeBudget::EVERYTHING);
    runtime
        .attach_root_widget(&Root(root_contents.clone()))
        .expect("mount the root");
    assert!(pump(&mut runtime, &mut ScriptedSink::always_presents()));
    runtime
}

/// Runs the next frame and answers whether it was shown.
fn pump(runtime: &mut UiRuntime, sink: &mut ScriptedSink) -> bool {
    let now = web_time::Instant::now();
    runtime
        .pump(&mut flui_runtime::pump::SampledClock(now), sink)
        .presented()
}

/// A sink that logs each scene it is handed and answers `verdict`.
fn sink(log: &Log, verdict: SubmitVerdict) -> ScriptedSink {
    let log = Rc::clone(log);
    ScriptedSink::new(move |_, _| {
        log.borrow_mut().push("scene");
        verdict
    })
}

/// Everything an application can time its code by comes in the build, the destructor of the view
/// once the sink has the scene, whatever the sink makes of it.
#[test]
fn a_removed_view_is_destroyed_after_the_scene_is_handed_over() {
    for verdict in [
        SubmitVerdict::Presented,
        SubmitVerdict::Retry,
        SubmitVerdict::Failed,
    ] {
        let log = Log::default();
        let root_contents = RootContents::new(vec![row(&log, logging(&log, "view"))]);
        let mut runtime = runtime(&root_contents);
        runtime
            .widgets()
            .install_tree_observer(Rc::new(Unmounts(Rc::clone(&log))));

        root_contents.clear();
        let _ = pump(&mut runtime, &mut sink(&log, verdict));
        assert_eq!(
            *log.borrow(),
            [
                "unmounted",
                "dispose",
                "hook",
                "unmounted",
                "state",
                "scene",
                "view"
            ],
            "{verdict:?}"
        );
    }
}

/// A destructor that panics leaves the others to run, is told of once with the view it came from,
/// and fails neither the frame it follows nor the next one.
#[test]
fn a_late_destructor_that_panics_fails_no_frame() {
    // So the report can name the line, whichever test of the binary runs first (ADR-0537).
    flui_foundation::panic::location::install_hook();
    let log = Log::default();
    let failing = || {
        let log = Rc::clone(&log);
        OnDrop(Box::new(move || {
            log.borrow_mut().push("failing");
            panic!("the view's destructor fails");
        }))
    };
    let root_contents = RootContents::new(vec![
        row(&Log::default(), logging(&log, "first")),
        row(&Log::default(), failing()),
        row(&Log::default(), failing()),
        row(&Log::default(), logging(&log, "last")),
    ]);
    let mut runtime = runtime(&root_contents);
    let reports: Rc<RefCell<Vec<(&str, String)>>> = Rc::default();
    let seen = Rc::clone(&reports);
    runtime.set_frame_failure_detail(flui_runtime::frame_failure::FrameFailureDetail::Verbatim);
    runtime.set_frame_failure_handler(Some(FrameFailureHandler::new(move |report| {
        assert_eq!(report.disposition, FailureDisposition::Contained);
        let FrameFailureKind::DestructorPanic {
            destroyed,
            message,
            panic_location,
            ..
        } = &report.kind
        else {
            panic!("not a destructor's: {report:?}");
        };
        assert_eq!(panic_location.is_some(), cfg!(debug_assertions));
        seen.borrow_mut().push((*destroyed, message.to_string()));
    })));

    root_contents.clear();
    let mut sink = ScriptedSink::always_presents();
    let (shown_frame, traced) =
        flui_testing::log_capture::capture(|| pump(&mut runtime, &mut sink));
    assert!(shown_frame, "the frame is shown");
    let others: Vec<_> = traced
        .records()
        .iter()
        .filter(|record| record.message.starts_with("another destructor"))
        .map(|record| (record.field("destroyed"), record.field("panic_message")))
        .collect();
    let row = Some(std::any::type_name::<Row>());
    assert_eq!(
        others,
        [(row, Some("the view's destructor fails"))],
        "{traced}"
    );
    assert_eq!(*log.borrow(), ["last", "failing", "failing", "first"]);
    assert_eq!(
        *reports.borrow(),
        [(
            std::any::type_name::<Row>(),
            "the view's destructor fails".to_owned()
        )]
    );

    root_contents
        .rows
        .borrow_mut()
        .push(SizedBox::new(10.0, 10.0).boxed());
    root_contents.build_again();
    assert!(pump(&mut runtime, &mut sink), "and so is the next");
}

/// A late destructor finds neither tree borrowed: it reads the element tree through a key and
/// schedules a build, which the next frame runs.
#[test]
fn a_late_destructor_may_come_back_to_the_tree() {
    let root_contents = RootContents::new(Vec::new());
    let found: Rc<Cell<Option<KeyLookup>>> = Rc::default();
    let late = {
        let (root_contents, found) = (root_contents.clone(), Rc::clone(&found));
        OnDrop(Box::new(move || {
            found.set(Some(root_contents.key.current_element()));
            root_contents.build_again();
        }))
    };
    root_contents
        .rows
        .borrow_mut()
        .push(row(&Log::default(), late));
    let mut runtime = runtime(&root_contents);

    root_contents.clear();
    let mut sink = ScriptedSink::always_presents();
    let _ = pump(&mut runtime, &mut sink);
    assert!(
        matches!(found.get(), Some(KeyLookup::Mounted(_))),
        "the root is found by its key: {:?}",
        found.get()
    );
    let builds = root_contents.builds.get();
    let _ = pump(&mut runtime, &mut sink);
    assert_eq!(
        root_contents.builds.get(),
        builds + 1,
        "the build it asked for ran"
    );
}

/// A close destroys the views it removes before the presentation's owners are gone.
#[test]
fn a_close_destroys_what_it_removes_while_its_trees_stand() {
    let log = Log::default();
    let root_contents = RootContents::new(Vec::new());
    let late = {
        let (log, root_contents) = (Rc::clone(&log), root_contents.clone());
        OnDrop(Box::new(move || {
            // Its owner is there to take the request; there is no element left to build.
            root_contents.build_again();
            log.borrow_mut().push("view");
        }))
    };
    root_contents.rows.borrow_mut().push(row(&log, late));
    let mut runtime = runtime(&root_contents);
    // The view the test built holds nothing the elements share.
    root_contents.rows.borrow_mut().clear();

    assert!(runtime.close_presentation_entered(runtime.presentation_id()));
    assert_eq!(*log.borrow(), ["dispose", "hook", "state", "view"]);
}

/// How deep the destructors of [`Nested`] views run inside one another.
#[derive(Default)]
struct Depth {
    now: Cell<u32>,
    most: Cell<u32>,
    destroyed: Cell<u32>,
}

/// Wraps a view it was given inline. Its fields drop in order, so what destroying the child
/// destroys comes between the first and the last.
#[derive(Clone)]
struct Nested {
    _start: Rc<OnDrop>,
    child: BoxedView,
    _end: Rc<OnDrop>,
    key: Option<GlobalKey<Nested>>,
}

impl Nested {
    fn new(depth: &Rc<Depth>, child: BoxedView, key: Option<GlobalKey<Self>>) -> Self {
        let (start, end) = (Rc::clone(depth), Rc::clone(depth));
        Self {
            _start: Rc::new(OnDrop(Box::new(move || {
                start.now.set(start.now.get() + 1);
                start.most.set(start.most.get().max(start.now.get()));
                start.destroyed.set(start.destroyed.get() + 1);
            }))),
            child,
            _end: Rc::new(OnDrop(Box::new(move || end.now.set(end.now.get() - 1)))),
            key,
        }
    }
}

impl View for Nested {
    fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateless(self)
    }

    fn key(&self) -> Option<&dyn ViewKey> {
        self.key.as_ref().map(|key| key as &dyn ViewKey)
    }
}

impl StatelessView for Nested {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        self.child.clone()
    }
}

/// A view that owns all the views under it lets go of each while the element of that one still
/// holds it, one under a global key included, which the frame unmounts after the rest: no
/// destructor runs inside another's.
#[test]
fn a_nested_view_is_destroyed_one_level_at_a_time() {
    const LEVELS: u32 = 100;
    let depth = Rc::new(Depth::default());
    let root_contents = RootContents::new(Vec::new());
    let mut nested = SizedBox::new(10.0, 10.0).boxed();
    for level in 0..LEVELS {
        let key = (level == LEVELS / 2).then(GlobalKey::new);
        nested = Nested::new(&depth, nested, key).boxed();
    }
    root_contents.rows.borrow_mut().push(nested);
    let mut runtime = runtime(&root_contents);
    assert_eq!(depth.destroyed.get(), 0);

    root_contents.clear();
    let _ = pump(&mut runtime, &mut ScriptedSink::always_presents());
    assert_eq!(depth.destroyed.get(), LEVELS);
    assert_eq!(depth.most.get(), 1);
}

/// Runs a closure when the last render object that paints with it is destroyed.
struct Paints(#[expect(dead_code, reason = "held for its destructor")] OnDrop);

impl std::fmt::Debug for Paints {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Paints").finish_non_exhaustive()
    }
}

impl CustomPainter for Paints {
    fn paint(&self, _: &mut CustomPaintContext<'_>) {}

    fn should_repaint(&self, _: &dyn CustomPainter) -> bool {
        false
    }
}

/// A row whose render object, freed after its view, runs `late` when it is destroyed.
fn painted(late: OnDrop) -> BoxedView {
    CustomPaint::new()
        .painter(Paints(late))
        .size(Size::new(10.0, 10.0))
        .boxed()
}

/// Every turn that can take something out of a tree frees it, whatever the turn does then: one
/// that runs no frame, and a pump that panics, whose panic goes on.
#[test]
fn every_turn_frees_what_left_the_trees() {
    let log = Log::default();
    let rows = || {
        vec![
            row(&Log::default(), logging(&log, "view")),
            painted(logging(&log, "render object")),
        ]
    };

    let root_contents = RootContents::new(rows());
    let mut detached = runtime(&root_contents);
    root_contents.rows.borrow_mut().clear();
    detached.enter(|runtime| runtime.widgets().detach_root_widget());
    assert!(log.borrow().is_empty(), "nothing is destroyed yet");
    detached.pump_background();
    assert_eq!(*log.borrow(), ["view", "render object"]);
    log.borrow_mut().clear();

    let root_contents = RootContents::new(rows());
    let mut unwinding = runtime(&root_contents);
    unwinding
        .owner_frame()
        .post_frame_handle()
        .schedule(|_| panic!("the callback fails"))
        .expect("the owner takes it");
    root_contents.clear();
    let unwound = flui_foundation::panic::catch(|| {
        pump(&mut unwinding, &mut ScriptedSink::always_presents())
    })
    .expect_err("the panic goes on");
    assert_eq!(unwound.text(), Some("the callback fails"));
    assert_eq!(*log.borrow(), ["view", "render object"]);
}

/// A close whose detach fails still destroys the views and the render objects with their owners
/// there and neither tree borrowed, and ends with the first failure.
#[test]
fn a_close_that_fails_still_destroys_what_left_while_its_trees_stand() {
    #[derive(Clone, StatefulView)]
    struct Fails;
    struct FailsState(#[expect(dead_code, reason = "held for its destructor")] OnDrop);
    impl StatefulView for Fails {
        type State = FailsState;

        fn create_state(&self, _: &dyn LifecycleContext) -> FailsState {
            FailsState(OnDrop(Box::new(|| panic!("the state's destructor fails"))))
        }
    }
    impl ViewState<Fails> for FailsState {
        fn build(&self, _: &Fails, _: &dyn BuildContext) -> impl IntoView {
            SizedBox::new(10.0, 10.0)
        }
    }

    let root_contents = RootContents::new(Vec::new());
    let found: Rc<RefCell<Vec<KeyLookup>>> = Rc::default();
    let late = || {
        let (key, found) = (root_contents.key.clone(), Rc::clone(&found));
        OnDrop(Box::new(move || {
            found.borrow_mut().push(key.current_element());
        }))
    };
    root_contents.rows.borrow_mut().extend([
        row(&Log::default(), late()),
        Fails.boxed(),
        painted(late()),
    ]);
    let mut runtime = runtime(&root_contents);
    root_contents.rows.borrow_mut().clear();

    let closing = runtime.presentation_id();
    let unwound = flui_foundation::panic::catch(|| runtime.close_presentation_entered(closing))
        .expect_err("the failure goes on");
    assert_eq!(unwound.text(), Some("the state's destructor fails"));
    assert_eq!(*found.borrow(), [KeyLookup::NotMounted; 2]);
}

/// The panic of a view destroyed at a close goes on once the others are destroyed.
#[test]
fn a_close_ends_with_the_panic_of_a_late_destructor() {
    let log = Log::default();
    let panics = OnDrop(Box::new(|| panic!("the view's destructor fails")));
    let root_contents = RootContents::new(vec![
        row(&Log::default(), logging(&log, "other")),
        row(&Log::default(), panics),
    ]);
    let mut runtime = runtime(&root_contents);
    root_contents.rows.borrow_mut().clear();

    let closing = runtime.presentation_id();
    let unwound = flui_foundation::panic::catch(|| runtime.close_presentation_entered(closing))
        .expect_err("the failure goes on");
    assert_eq!(unwound.text(), Some("the view's destructor fails"));
    assert_eq!(*log.borrow(), ["other"]);
}

/// A close whose `dispose` fails ends with that failure, the first, and not with one of a view it
/// destroys after.
#[test]
fn a_close_ends_with_the_dispose_that_failed_before_its_late_destructors() {
    #[derive(Clone, StatefulView)]
    struct Fails;
    struct FailsState;
    impl StatefulView for Fails {
        type State = FailsState;

        fn create_state(&self, _: &dyn LifecycleContext) -> FailsState {
            FailsState
        }
    }
    impl ViewState<Fails> for FailsState {
        fn build(&self, _: &Fails, _: &dyn BuildContext) -> impl IntoView {
            SizedBox::new(10.0, 10.0)
        }

        fn dispose(&mut self) {
            panic!("the dispose fails");
        }
    }

    let log = Log::default();
    let late = {
        let log = Rc::clone(&log);
        OnDrop(Box::new(move || {
            log.borrow_mut().push("view");
            panic!("the view's destructor fails");
        }))
    };
    let root_contents = RootContents::new(vec![Fails.boxed(), row(&Log::default(), late)]);
    let mut runtime = runtime(&root_contents);
    root_contents.rows.borrow_mut().clear();

    let closing = runtime.presentation_id();
    let unwound = flui_foundation::panic::catch(|| runtime.close_presentation_entered(closing))
        .expect_err("the failure goes on");
    assert_eq!(unwound.text(), Some("the dispose fails"));
    assert_eq!(*log.borrow(), ["view"]);
}

/// `count` rows, each of which counts itself in the cell as its view is destroyed.
fn counted(count: usize) -> (RootContents, Rc<Cell<usize>>) {
    let destroyed = Rc::new(Cell::new(0));
    let rows = (0..count).map(|_| {
        let destroyed = Rc::clone(&destroyed);
        painted(OnDrop(Box::new(move || destroyed.set(destroyed.get() + 1))))
    });
    (RootContents::new(rows.collect()), destroyed)
}

fn values(count: usize) -> FreeBudget {
    FreeBudget::Values(std::num::NonZeroUsize::new(count).expect("at least one"))
}

/// A removal of several takes several portions, the pump's own the first, and no portion asks
/// for a frame.
///
/// A row is an element and a render object: the painter of the last row goes with the last
/// of the two that hold it.
#[test]
fn what_a_portion_leaves_the_next_ones_free() {
    let (root_contents, destroyed) = counted(3);
    let mut runtime = runtime(&root_contents);
    runtime.set_free_budget(values(1));
    root_contents.clear();
    assert!(pump(&mut runtime, &mut ScriptedSink::always_presents()));
    assert!(runtime.has_retired());
    let frame_asked = runtime.needs_redraw();

    let mut portions = 1;
    while runtime.has_retired() {
        let before = destroyed.get();
        let freeing_progress = runtime.free_retired();
        assert_eq!(
            freeing_progress == FreeingProgress::Waiting,
            runtime.has_retired()
        );
        assert!(destroyed.get() - before <= 1, "one value a portion");
        portions += 1;
    }
    assert_eq!((portions, destroyed.get()), (6, 3));
    assert_eq!(runtime.needs_redraw(), frame_asked, "no frame for it");
    assert_eq!(runtime.free_retired(), FreeingProgress::All);
}

/// A portion whose time is over at once frees the 64 values it reads the clock after, and no
/// more.
#[test]
fn a_portion_of_time_reads_its_clock_every_64_values() {
    let (root_contents, destroyed) = counted(100);
    let mut runtime = runtime(&root_contents);
    runtime.set_free_budget(FreeBudget::Time(std::time::Duration::ZERO));
    root_contents.clear();
    assert!(pump(&mut runtime, &mut ScriptedSink::always_presents()));
    assert_eq!(destroyed.get(), 0, "64 of the 100 elements");
    let portions: Vec<_> =
        std::iter::from_fn(|| runtime.has_retired().then(|| runtime.free_retired())).collect();
    assert_eq!(
        portions,
        [
            FreeingProgress::Waiting,
            FreeingProgress::Waiting,
            FreeingProgress::All
        ],
        "36 and 64 more of the render objects"
    );
    assert_eq!(destroyed.get(), 100);
}

/// An operation leaves at most 65 536 values of a tree waiting, whatever the budget.
#[test]
fn no_operation_leaves_more_than_the_bound_waiting() {
    let root_contents = RootContents::new(vec![SizedBox::new(1.0, 1.0).boxed(); 65_600]);
    let mut runtime = runtime(&root_contents);
    runtime.set_free_budget(values(1));
    root_contents.clear();
    assert!(pump(&mut runtime, &mut ScriptedSink::always_presents()));
    runtime.enter(|runtime| {
        assert_eq!(runtime.widgets().retired_count(), Some(65_535));
    });
}

/// A notice that memory is short destroys all that waits, whatever the budget.
#[test]
fn a_notice_that_memory_is_short_frees_everything() {
    let (root_contents, destroyed) = counted(3);
    let mut runtime = runtime(&root_contents);
    runtime.set_free_budget(values(1));
    root_contents.clear();
    assert!(pump(&mut runtime, &mut ScriptedSink::always_presents()));
    assert_eq!(destroyed.get(), 0);
    let notice = flui_platform::HostNotice::MemoryPressure(
        flui_foundation::memory::MemoryPressureLevel::Moderate,
    );
    runtime.enter(|runtime| runtime.deliver_host_notice(&notice));
    assert_eq!(destroyed.get(), 3);
    assert!(!runtime.has_retired());
}

/// A pump that leaves values waiting asks its host for a turn without a frame, and one that
/// leaves none asks for nothing.
#[test]
fn a_pump_that_leaves_values_waiting_asks_for_a_turn() {
    for (budget, asked) in [(values(1), 1), (FreeBudget::EVERYTHING, 0)] {
        let turns = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted_turns = Arc::clone(&turns);
        let empty = crate::owner_publication::runtime_with(
            Arc::new(|| {}),
            flui_scheduler::ClockSource::Platform,
            |host| {
                host.with_owner_turn(Arc::new(move || {
                    counted_turns.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                }))
            },
        );
        let (root_contents, _) = counted(3);
        let mut runtime = show(empty, &root_contents);
        runtime.set_free_budget(budget);
        root_contents.clear();
        turns.store(0, std::sync::atomic::Ordering::Relaxed);
        assert!(pump(&mut runtime, &mut ScriptedSink::always_presents()));
        let count = turns.load(std::sync::atomic::Ordering::Relaxed);
        assert_eq!(count, asked, "{budget:?}");
    }
}

/// A portion outside a pump reports a destructor that panics, frees the values behind it, and
/// leaves a build another one asks for to the next frame.
#[test]
fn a_portion_of_its_own_contains_a_panic_and_wakes_for_a_build() {
    let root_contents = RootContents::new(Vec::new());
    let log = Log::default();
    let (first, last) = (logging(&log, "first"), logging(&log, "last"));
    let asks = {
        let root_contents = root_contents.clone();
        OnDrop(Box::new(move || {
            let _last = &last;
            root_contents.build_again();
        }))
    };
    root_contents.rows.borrow_mut().extend([
        painted(first),
        painted(asks),
        painted(OnDrop(Box::new(|| {
            panic!("the painter's destructor fails")
        }))),
    ]);
    let wakes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let host_wakes = Arc::clone(&wakes);
    let mut runtime = show(
        crate::owner_publication::runtime_with_wake(Arc::new(move || {
            host_wakes.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        })),
        &root_contents,
    );
    runtime.set_free_budget(values(1));
    let reports: Rc<Cell<u32>> = Rc::default();
    let seen = Rc::clone(&reports);
    runtime.set_frame_failure_handler(Some(FrameFailureHandler::new(move |report| {
        assert!(matches!(
            report.kind,
            FrameFailureKind::DestructorPanic { .. }
        ));
        seen.set(seen.get() + 1);
    })));
    root_contents.clear();
    let mut sink = ScriptedSink::always_presents();
    assert!(pump(&mut runtime, &mut sink));
    assert_eq!((reports.get(), log.borrow().len()), (0, 0));
    let builds = root_contents.builds.get();

    runtime.set_free_budget(FreeBudget::EVERYTHING);
    wakes.store(0, std::sync::atomic::Ordering::Relaxed);
    assert_eq!(runtime.free_retired(), FreeingProgress::All);
    assert_eq!(reports.get(), 1);
    assert_eq!(*log.borrow(), ["last", "first"]);
    assert!(
        wakes.load(std::sync::atomic::Ordering::Relaxed) > 0,
        "the host is woken for the build a destructor asked for"
    );
    let _ = pump(&mut runtime, &mut sink);
    assert_eq!(root_contents.builds.get(), builds + 1);
}

/// A close destroys what an earlier portion left waiting too.
#[test]
fn a_close_destroys_what_earlier_portions_left() {
    let (root_contents, destroyed) = counted(3);
    let mut runtime = runtime(&root_contents);
    runtime.set_free_budget(values(1));
    root_contents.clear();
    assert!(pump(&mut runtime, &mut ScriptedSink::always_presents()));
    assert_eq!(destroyed.get(), 0);
    assert!(runtime.close_presentation_entered(runtime.presentation_id()));
    assert_eq!(destroyed.get(), 3);
}

/// The owner names the runtimes whose trees left something, and no other.
#[test]
fn the_owner_names_the_runtimes_that_have_something_to_free() {
    use flui_runtime::owner::OwnerHost;

    let owner = OwnerHost::new();
    let install = |runtime: UiRuntime| {
        let prepared = owner.prepare_runtime(runtime);
        let address = owner.publication(prepared).expect("publish it").commit();
        address.ui_runtime_id
    };
    let (kept, _) = counted(1);
    install(runtime(&kept));
    assert_eq!(owner.runtimes_to_free(), Ok(Vec::new()));

    let (root_contents, _) = counted(1);
    let mut leaves = runtime(&root_contents);
    leaves.set_free_budget(values(1));
    root_contents.clear();
    assert!(pump(&mut leaves, &mut ScriptedSink::always_presents()));
    let leaves = install(leaves);
    assert_eq!(owner.runtimes_to_free(), Ok(vec![leaves]));
}
