use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};

use flui_foundation::geometry::Size;
use flui_rendering::constraints::BoxConstraints;
use flui_view::dev_reload::{CodeVersion, LayoutEpoch, ReloadEvent, Revision};

#[cfg(not(target_os = "ios"))]
use flui_foundation::sync::CrossThreadMutex;

use super::*;

/// What the host reported to a scripted hook's `applied`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Applied {
    Reassembled(CodeVersion),
    Restarted(CodeVersion),
    RestartFailed(CodeVersion),
}

/// What a scripted hook recorded, shared with the test that installed it.
#[derive(Default)]
struct Script {
    events: VecDeque<ReloadEvent>,
    attaches: usize,
    detaches: usize,
    polls: usize,
    applied: Vec<Applied>,
    wake: Option<ReloadWake>,
    /// Run inside the next `poll`, standing in for a hook that re-enters the
    /// host while it is lent.
    during_poll: Option<Box<dyn FnOnce()>>,
    /// The versions `image_code` was asked for.
    images_asked: Vec<CodeVersion>,
    /// How many elements the lent images were asked about.
    consulted: Arc<AtomicUsize>,
    /// The lent images refuse every element, as ones whose layout changed would.
    refuse: Arc<std::sync::atomic::AtomicBool>,
    /// The lent images find every element behind and adopt none, as an image no adopter of
    /// which names the tree's view types would.
    stale: Arc<std::sync::atomic::AtomicBool>,
    /// The next lent image to be consulted panics, once.
    panics: Arc<std::sync::atomic::AtomicBool>,
    /// Each restart's raise, in the order reported.
    raised: Vec<Option<flui_view::dev_reload::RaiseReason>>,
    /// Each reassemble's view types behind, in the order reported.
    behind: Vec<Vec<&'static str>>,
}

#[derive(Clone, Default)]
struct Scripted(Rc<RefCell<Script>>);

/// An image whose code every element runs already, counting the elements it is asked about; or,
/// when it refuses, one that every element is behind and whose adopters refuse each; when stale,
/// one that every element is behind and that adopts none; when it panics, one whose first
/// answer is a panic.
struct ConsultedImage {
    consulted: Arc<AtomicUsize>,
    refuse: Arc<std::sync::atomic::AtomicBool>,
    stale: Arc<std::sync::atomic::AtomicBool>,
    panics: Arc<std::sync::atomic::AtomicBool>,
}

impl flui_view::dev_reload::ImageCode for ConsultedImage {
    fn is_current(&self, _code: flui_view::dev_reload::CodeAddress) -> bool {
        self.consulted.fetch_add(1, Ordering::Relaxed);
        assert!(
            !self.panics.swap(false, Ordering::Relaxed),
            "the lent image panicked"
        );
        !self.refuse.load(Ordering::Relaxed) && !self.stale.load(Ordering::Relaxed)
    }

    fn adopter(&self, _view: &'static str) -> Option<flui_view::dev_reload::Adopter> {
        self.refuse
            .load(Ordering::Relaxed)
            .then_some(flui_view::dev_reload::Adopter::new(
                flui_view::reload::Adoption::Refused,
            ))
    }
}

impl Scripted {
    fn then(&self, event: ReloadEvent) {
        self.0.borrow_mut().events.push_back(event);
    }

    fn polls(&self) -> usize {
        self.0.borrow_mut().polls
    }

    fn applied(&self) -> Vec<Applied> {
        std::mem::take(&mut self.0.borrow_mut().applied)
    }
}

impl DevReloadHook for Scripted {
    fn attach(&mut self, wake: ReloadWake) {
        let mut script = self.0.borrow_mut();
        script.attaches += 1;
        script.wake = Some(wake);
    }

    fn detach(&mut self) {
        let mut script = self.0.borrow_mut();
        script.detaches += 1;
        script.wake = None;
    }

    fn poll(&mut self) -> ReloadEvent {
        let (event, during) = {
            let mut script = self.0.borrow_mut();
            script.polls += 1;
            (
                script.events.pop_front().unwrap_or(ReloadEvent::Unchanged),
                script.during_poll.take(),
            )
        };
        if let Some(during) = during {
            during();
        }
        event
    }

    fn image_code(
        &self,
        version: CodeVersion,
    ) -> Option<std::rc::Rc<dyn flui_view::dev_reload::ImageCode>> {
        let mut script = self.0.borrow_mut();
        script.images_asked.push(version);
        Some(std::rc::Rc::new(ConsultedImage {
            consulted: Arc::clone(&script.consulted),
            refuse: Arc::clone(&script.refuse),
            stale: Arc::clone(&script.stale),
            panics: Arc::clone(&script.panics),
        }))
    }

    fn applied(&mut self, outcome: &ReloadOutcome<'_>) {
        let applied = match *outcome {
            ReloadOutcome::Reassembled {
                version, behind, ..
            } => {
                self.0.borrow_mut().behind.push(behind.to_vec());
                Applied::Reassembled(version)
            }
            ReloadOutcome::Restarted {
                version, raised, ..
            } => {
                self.0.borrow_mut().raised.push(raised);
                Applied::Restarted(version)
            }
            ReloadOutcome::RestartFailed {
                version,
                ref reason,
                ..
            } => {
                assert!(
                    matches!(reason, RestartFailure::NoApplication),
                    "a host that cannot restart composes no application: {reason:?}"
                );
                Applied::RestartFailed(version)
            }
            _ => unreachable!("a test host reports no other outcome"),
        };
        self.0.borrow_mut().applied.push(applied);
    }
}

/// A hook that panics in the named call, and optionally in its `Drop` too.
#[derive(Default)]
struct Panics {
    in_attach: bool,
    in_poll: bool,
    in_applied: bool,
    in_detach: bool,
    in_drop: bool,
    calls: Arc<AtomicUsize>,
    drops: Arc<AtomicUsize>,
}

impl DevReloadHook for Panics {
    fn attach(&mut self, _wake: ReloadWake) {
        self.calls.fetch_add(1, Ordering::SeqCst);
        assert!(!self.in_attach, "attach panics");
    }

    fn detach(&mut self) {
        self.calls.fetch_add(1, Ordering::SeqCst);
        assert!(!self.in_detach, "detach panics");
    }

    fn poll(&mut self) -> ReloadEvent {
        self.calls.fetch_add(1, Ordering::SeqCst);
        assert!(!self.in_poll, "poll panics");
        ReloadEvent::Loaded(version(1, 1))
    }

    fn applied(&mut self, _outcome: &ReloadOutcome<'_>) {
        self.calls.fetch_add(1, Ordering::SeqCst);
        assert!(!self.in_applied, "applied panics");
    }
}

impl Drop for Panics {
    fn drop(&mut self) {
        self.drops.fetch_add(1, Ordering::SeqCst);
        assert!(!self.in_drop, "the hook's own Drop panics");
    }
}

fn version(layout: u64, revision: u64) -> CodeVersion {
    CodeVersion::new(
        LayoutEpoch::try_new(layout).expect("a test layout is not zero"),
        Revision::try_new(revision).expect("a test revision is not zero"),
    )
}

/// A UI runtime with a mounted root whose initial build is drained, so a pending
/// build afterwards can only come from a reassemble.
fn settled_ui_runtime() -> UiRuntime {
    settled_ui_runtime_of(&flui_widgets::SizedBox::new(10.0, 10.0))
}

/// A settled UI runtime whose root is `root`.
fn settled_ui_runtime_of<V: flui_view::View + Clone + 'static>(root: &V) -> UiRuntime {
    let ui_runtime = UiRuntime::for_test();
    ui_runtime
        .enter(|ui_runtime| ui_runtime.attach_root_widget(root))
        .expect("the root mounts");
    let _ = ui_runtime.draw_frame(BoxConstraints::tight(Size::new(50.0, 50.0)));
    assert!(
        !ui_runtime.widgets().has_pending_builds(),
        "precondition: the initial build is drained"
    );
    ui_runtime
}

/// A settled UI runtime the runner registered with `reload`, as each runner
/// does right after the root attaches.
fn registered(reload: &CodeReload) -> (UiRuntime, RuntimeReload) {
    let ui_runtime = settled_ui_runtime();
    let handle = reload.register_ui_runtime(&ui_runtime);
    (ui_runtime, handle)
}

/// A turn of the runner that draws no frame: the boundary's poll, then the outcome it owes.
fn frame_boundary(handle: &RuntimeReload, ui_runtime: &UiRuntime) {
    ui_runtime.enter(|ui_runtime| {
        handle.poll_and_apply(ui_runtime);
        handle.report_owed(ui_runtime);
    });
}

fn drain(ui_runtime: &UiRuntime) {
    let _ = ui_runtime.draw_frame(BoxConstraints::tight(Size::new(50.0, 50.0)));
    assert!(
        !ui_runtime.widgets().has_pending_builds(),
        "the reassemble drained"
    );
}

fn no_wake() -> Arc<dyn Fn() + Send + Sync> {
    Arc::new(|| {})
}

/// A configuration whose loops each get a handle on `hook`.
fn installing(hook: &Scripted) -> AppConfig {
    let hook = hook.clone();
    AppConfig::new().dev_reload(move || hook.clone())
}

fn installed(hook: &Scripted) -> CodeReload {
    CodeReload::from_config(&installing(hook))
}

fn a_version_polled_through_the_hook_reassembles_the_ui_runtime() {
    let hook = Scripted::default();
    let reload = installed(&hook);
    let (ui_runtime, handle) = registered(&reload);

    hook.then(ReloadEvent::Loaded(version(1, 1)));
    frame_boundary(&handle, &ui_runtime);

    assert_eq!(
        hook.polls(),
        1,
        "the frame boundary polled the installed hook"
    );
    assert!(
        ui_runtime.widgets().has_pending_builds(),
        "the first version is the one the application was composed from, and the ui_runtime \
         reassembles to it: every element dirty"
    );
}

/// A reassemble to a version asks the hook for the code of that version's image, which the
/// reassemble adopts elements into (ADR-0394 §2), once for each version: a boundary with no new
/// version asks for none.
fn a_reassemble_asks_the_hook_for_the_code_of_its_version() {
    let hook = Scripted::default();
    let reload = installed(&hook);
    let (ui_runtime, handle) = registered(&reload);

    hook.then(ReloadEvent::Loaded(version(1, 1)));
    frame_boundary(&handle, &ui_runtime);
    hook.then(ReloadEvent::Loaded(version(1, 2)));
    drain(&ui_runtime);
    frame_boundary(&handle, &ui_runtime);
    drain(&ui_runtime);
    frame_boundary(&handle, &ui_runtime);

    assert_eq!(
        std::mem::take(&mut hook.0.borrow_mut().images_asked),
        [version(1, 1), version(1, 2)]
    );
    assert!(
        hook.0.borrow_mut().consulted.load(Ordering::Relaxed) > 0,
        "the reassemble asked the lent image about the tree's elements"
    );
}

/// A reassemble whose adopt is refused raises to a restart (ADR-0394 §2): the UI runtime keeps
/// the revision it reassembled to and reports the view types behind, the restart is due to the
/// newest version loaded when it runs, and it carries its own reason, which a raise after it does
/// not take.
#[cfg(not(target_os = "ios"))]
fn a_refused_adopt_raises_the_reassemble_to_a_restart() {
    let hook = Scripted::default();
    let reload = installed(&hook);
    let (ui_runtime, handle) = registered(&reload);
    hook.then(ReloadEvent::Loaded(version(1, 1)));
    frame_boundary(&handle, &ui_runtime);
    drain(&ui_runtime);
    assert_eq!(
        reload.take_restart_due().map(|due| due.version),
        None,
        "an adopting image raises nothing"
    );

    hook.0.borrow_mut().refuse.store(true, Ordering::Relaxed);
    hook.then(ReloadEvent::Loaded(version(1, 2)));
    frame_boundary(&handle, &ui_runtime);
    drain(&ui_runtime);
    assert_eq!(
        hook.applied(),
        [
            Applied::Reassembled(version(1, 1)),
            Applied::Reassembled(version(1, 2)),
        ]
    );
    let behind = std::mem::take(&mut hook.0.borrow_mut().behind);
    assert!(
        behind[0].is_empty() && !behind[1].is_empty(),
        "the refused elements are behind: {behind:?}"
    );
    assert!(reload.restart_owed());
    frame_boundary(&handle, &ui_runtime);
    assert!(
        !ui_runtime.widgets().has_pending_builds(),
        "the UI runtime keeps the revision it reassembled to"
    );

    hook.then(ReloadEvent::Loaded(version(1, 3)));
    frame_boundary(&handle, &ui_runtime);
    drain(&ui_runtime);
    let due = reload.take_restart_due().expect("the raise is due");
    assert_eq!(
        due.version,
        version(1, 3),
        "a version loaded before the restart runs is its target"
    );
    assert!(matches!(
        due.raised,
        Some(flui_view::dev_reload::RaiseReason::ElementRefused { .. })
    ));

    // A raise while that restart has not reported yet is the next restart's, with its own
    // reason; a version of another layout loaded before it runs is its target.
    hook.then(ReloadEvent::Loaded(version(1, 4)));
    frame_boundary(&handle, &ui_runtime);
    hook.then(ReloadEvent::Loaded(version(2, 5)));
    frame_boundary(&handle, &ui_runtime);
    reload.restarted(due, Unapplied::default());
    let next = reload.take_restart_due().expect("the second raise is due");
    assert_eq!(next.version, version(2, 5));
    assert!(
        next.raised.is_some(),
        "the layout's version keeps the raise"
    );
    reload.restart_failed(next.version, RestartFailure::NoApplication);
    assert_eq!(reload.take_restart_due(), None, "each raise is taken once");
    assert_eq!(
        hook.applied()[2..],
        [
            Applied::Restarted(version(1, 3)),
            Applied::RestartFailed(version(2, 5)),
        ]
    );
    let raised = std::mem::take(&mut hook.0.borrow_mut().raised);
    assert!(
        matches!(
            raised.as_slice(),
            [Some(
                flui_view::dev_reload::RaiseReason::ElementRefused { .. }
            )]
        ),
        "the restart names why it was raised: {raised:?}"
    );
}

/// An element the tree finds behind after the reassemble, in a reassemble the UI runtime ran on
/// its own command, raises at the next frame boundary when its adopt is refused (ADR-0394 §2).
#[cfg(not(target_os = "ios"))]
fn a_refusal_after_a_reassemble_raises_at_the_next_boundary() {
    let hook = Scripted::default();
    let reload = installed(&hook);
    let (ui_runtime, handle) = registered(&reload);
    hook.then(ReloadEvent::Loaded(version(1, 1)));
    frame_boundary(&handle, &ui_runtime);
    drain(&ui_runtime);
    frame_boundary(&handle, &ui_runtime);
    assert!(
        !reload.restart_owed(),
        "the kept image adopts every element"
    );

    hook.0.borrow_mut().refuse.store(true, Ordering::Relaxed);
    ui_runtime
        .command_sender()
        .request_reassemble()
        .expect("the inbox takes the reassemble");
    let _ = ui_runtime.drain_commands();
    drain(&ui_runtime);
    assert!(
        !reload.restart_owed(),
        "the refusal waits for the loop's next boundary"
    );
    frame_boundary(&handle, &ui_runtime);
    let due = reload.take_restart_due().expect("the refusal raised");
    assert_eq!(due.version, version(1, 1), "to the newest version loaded");
    assert!(due.raised.is_some());
}

/// A reassemble whose image panics is recorded before its panic is raised: the panic reaches the
/// loop's caller, and the wake that caught it still reports the outcome (ADR-0394 §2, ADR-0281).
#[cfg(not(target_os = "ios"))]
fn a_panicking_reassemble_is_recorded_before_it_is_raised() {
    let hook = Scripted::default();
    let reload = installed(&hook);
    let (ui_runtime, handle) = registered(&reload);
    hook.0.borrow_mut().panics.store(true, Ordering::Relaxed);
    hook.then(ReloadEvent::Loaded(version(1, 1)));
    let mut first = flui_foundation::panic::FirstPanic::new();
    first.contain(|| ui_runtime.enter(|ui_runtime| handle.poll_and_apply(ui_runtime)));
    assert_eq!(
        first
            .held()
            .and_then(|payload| payload.downcast_ref::<&str>())
            .copied(),
        Some("the lent image panicked"),
        "the image's panic reaches the loop's caller"
    );
    ui_runtime.enter(|ui_runtime| handle.report_owed(ui_runtime));
    assert_eq!(
        hook.applied(),
        [Applied::Reassembled(version(1, 1))],
        "the reassemble was owed before its panic was raised"
    );
}

/// The outcome of a reassemble names what is still behind when the turn's frame ends, not what
/// the pass left (ADR-0394 §2): that frame adopts by the parent's view each element the pass
/// could not adopt by its type, a generic view's among them.
#[cfg(not(target_os = "ios"))]
fn a_reassemble_names_what_is_behind_when_its_frame_ends() {
    let hook = Scripted::default();
    let reload = installed(&hook);
    let (ui_runtime, handle) = registered(&reload);
    hook.0.borrow_mut().stale.store(true, Ordering::Relaxed);
    hook.then(ReloadEvent::Loaded(version(1, 1)));
    ui_runtime.enter(|ui_runtime| handle.poll_and_apply(ui_runtime));
    assert_eq!(hook.applied(), [], "the outcome waits for the turn's end");
    // The frame adopts every element: the image now answers each as its own.
    hook.0.borrow_mut().stale.store(false, Ordering::Relaxed);
    drain(&ui_runtime);
    ui_runtime.enter(|ui_runtime| handle.report_owed(ui_runtime));
    assert_eq!(hook.applied(), [Applied::Reassembled(version(1, 1))]);
    assert_eq!(
        std::mem::take(&mut hook.0.borrow_mut().behind),
        [Vec::<&'static str>::new()],
        "nothing is behind once the frame ended"
    );

    // A turn whose gate deferred the frame keeps the outcome owed, past the next boundary that
    // reassembles nothing; a later reassemble reports it first, with what is behind then.
    hook.0.borrow_mut().stale.store(true, Ordering::Relaxed);
    hook.then(ReloadEvent::Loaded(version(1, 2)));
    ui_runtime.enter(|ui_runtime| handle.poll_and_apply(ui_runtime));
    ui_runtime.enter(|ui_runtime| handle.poll_and_apply(ui_runtime));
    assert_eq!(hook.applied(), [], "the deferred frame keeps it owed");
    hook.then(ReloadEvent::Loaded(version(1, 3)));
    ui_runtime.enter(|ui_runtime| handle.poll_and_apply(ui_runtime));
    assert_eq!(hook.applied(), [Applied::Reassembled(version(1, 2))]);
    let behind = std::mem::take(&mut hook.0.borrow_mut().behind);
    assert!(
        !behind[0].is_empty(),
        "the stale tree is behind: {behind:?}"
    );
    ui_runtime.enter(|ui_runtime| handle.report_owed(ui_runtime));
    assert_eq!(
        hook.applied(),
        [Applied::Reassembled(version(1, 3))],
        "each outcome is reported once"
    );
    ui_runtime.enter(|ui_runtime| handle.report_owed(ui_runtime));
    assert_eq!(hook.applied(), []);
}

/// The outcome of a version two windows reassembled to is the application's (ADR-0394 §4): it is
/// reported once, when the second window's frame ended, and names the view types each window
/// left behind, a type both left once.
#[cfg(not(target_os = "ios"))]
fn the_outcome_of_a_version_names_what_every_window_left_behind() {
    let hook = Scripted::default();
    let reload = installed(&hook);
    let (a, handle_a) = registered(&reload);
    let b = settled_ui_runtime_of(&flui_widgets::ColoredBox::new(
        flui_painting::styling::Color::BLACK,
    ));
    let handle_b = reload.register_ui_runtime(&b);
    // Every element stays behind: the images adopt none.
    hook.0.borrow_mut().stale.store(true, Ordering::Relaxed);
    hook.then(ReloadEvent::Loaded(version(1, 1)));

    frame_boundary(&handle_a, &a);
    assert_eq!(
        hook.applied(),
        [],
        "the first window's frame ended, and the second will still reassemble"
    );
    frame_boundary(&handle_b, &b);
    assert_eq!(hook.applied(), [Applied::Reassembled(version(1, 1))]);

    let behind = std::mem::take(&mut hook.0.borrow_mut().behind);
    let [named] = behind.as_slice() else {
        panic!("one outcome names what is behind: {behind:?}");
    };
    let alone = |ui_runtime: &UiRuntime| {
        ui_runtime.enter(|ui_runtime| ui_runtime.behind_entered().behind().to_vec())
    };
    let (at_a, at_b) = (alone(&a), alone(&b));
    assert!(
        at_a.iter().any(|view| view.contains("SizedBox"))
            && at_b.iter().any(|view| view.contains("ColoredBox")),
        "each window leaves its own root behind: {at_a:?}, {at_b:?}"
    );
    assert!(
        at_a.iter().any(|view| at_b.contains(view)),
        "the windows share a view type left behind, so the merge has one to name once: \
         {at_a:?}, {at_b:?}"
    );
    let mut both = at_a.clone();
    both.extend(at_b.iter().filter(|view| !at_a.contains(view)));
    assert_eq!(
        *named, both,
        "the first window's view types, then the second's it did not name"
    );
}

/// A window that closes before it reports a version waits for nothing (ADR-0394 §4): the owner
/// turn after reports what the windows left open gathered, and a window whose walk panicked
/// leaves its version unreported, as it would alone.
#[cfg(not(target_os = "ios"))]
fn a_window_that_closes_is_not_waited_for() {
    let hook = Scripted::default();
    let reload = installed(&hook);
    let ((a, handle_a), (b, handle_b)) = (registered(&reload), registered(&reload));
    hook.then(ReloadEvent::Loaded(version(1, 1)));
    frame_boundary(&handle_a, &a);
    assert_eq!(hook.applied(), [], "the second window will reassemble");
    drop(handle_b);
    drop(b);
    assert_eq!(hook.applied(), [], "the window closed within a turn");
    reload.report_settled();
    assert_eq!(
        hook.applied(),
        [Applied::Reassembled(version(1, 1))],
        "the owner turn after reports it"
    );

    // The remaining window's walk panics after it reassembled to the next version: that
    // version's outcome is lost, as it would be alone, and the one after is reported.
    let (c, handle_c) = registered(&reload);
    hook.then(ReloadEvent::Loaded(version(1, 2)));
    frame_boundary(&handle_c, &c);
    a.enter(|ui_runtime| handle_a.poll_and_apply(ui_runtime));
    drain(&a);
    hook.0.borrow_mut().panics.store(true, Ordering::Relaxed);
    let mut first = flui_foundation::panic::FirstPanic::new();
    first.contain(|| a.enter(|ui_runtime| handle_a.report_owed(ui_runtime)));
    assert!(first.held().is_some(), "the walk panicked");
    frame_boundary(&handle_c, &c);
    assert_eq!(hook.applied(), [], "the version waits for the walk it lost");

    hook.then(ReloadEvent::Loaded(version(1, 3)));
    frame_boundary(&handle_a, &a);
    assert_eq!(
        hook.applied(),
        [],
        "the lost version is dropped, and the next waits for the other window"
    );
    frame_boundary(&handle_c, &c);
    assert_eq!(hook.applied(), [Applied::Reassembled(version(1, 3))]);
}

/// A window whose frame deferred the outcome of one version, while the other window reassembled
/// to the next, reports the earlier version at its next boundary and holds the later one until
/// its own frame ends: each is reported once (ADR-0394 §4).
#[cfg(not(target_os = "ios"))]
fn a_deferred_frame_holds_the_next_version_until_it_ends() {
    let hook = Scripted::default();
    let ((a, handle_a), (b, handle_b)) = two_windows_on_the_first_version(&hook);
    hook.then(ReloadEvent::Loaded(version(1, 2)));
    // a reassembles; its gate defers the frame, so its outcome stays owed.
    a.enter(|ui_runtime| handle_a.poll_and_apply(ui_runtime));
    hook.then(ReloadEvent::Loaded(version(1, 3)));
    frame_boundary(&handle_b, &b);
    assert_eq!(hook.applied(), [], "both versions wait for a");

    a.enter(|ui_runtime| handle_a.poll_and_apply(ui_runtime));
    assert_eq!(
        hook.applied(),
        [Applied::Reassembled(version(1, 2))],
        "a's next boundary reports the version its frame deferred, and the later one waits for \
         a's frame"
    );
    a.enter(|ui_runtime| handle_a.report_owed(ui_runtime));
    assert_eq!(hook.applied(), [Applied::Reassembled(version(1, 3))]);
    frame_boundary(&handle_a, &a);
    frame_boundary(&handle_b, &b);
    assert_eq!(hook.applied(), [], "each once");
}

/// A restart builds every UI runtime anew (ADR-0394 §4): a version whose outcome a deferred frame
/// still owed is reported with what the other windows left behind, before the restart's own.
#[cfg(not(target_os = "ios"))]
fn a_restart_reports_the_outcome_a_deferred_frame_owed_first() {
    let hook = Scripted::default();
    let reload = installed(&hook);
    let ((a, handle_a), (b, handle_b)) = (registered(&reload), registered(&reload));
    hook.then(ReloadEvent::Loaded(version(1, 1)));
    for (ui_runtime, handle) in [(&a, &handle_a), (&b, &handle_b)] {
        frame_boundary(handle, ui_runtime);
        drain(ui_runtime);
    }
    hook.applied();

    hook.then(ReloadEvent::Loaded(version(1, 2)));
    // a reassembles; its gate defers the frame, so its outcome stays owed.
    a.enter(|ui_runtime| handle_a.poll_and_apply(ui_runtime));
    frame_boundary(&handle_b, &b);
    hook.then(ReloadEvent::Loaded(version(2, 3)));
    frame_boundary(&handle_b, &b);
    assert_eq!(hook.applied(), [], "a's frame still owes the version");
    let due = reload
        .take_restart_due()
        .expect("another layout is a due restart");

    reload.restarted(due, Unapplied::default());
    assert_eq!(
        hook.applied(),
        [
            Applied::Reassembled(version(1, 2)),
            Applied::Restarted(version(2, 3))
        ],
        "the restart settles what a's frame owed, and reports it first"
    );
    a.enter(|ui_runtime| handle_a.report_owed(ui_runtime));
    assert_eq!(hook.applied(), [], "a owes nothing after the restart");
}

/// A raise whose turn wake panics has raised all the same (ADR-0394 §2, ADR-0281): the restart
/// is due before the wake runs, the wake's panic reaches the loop's caller, and the reassemble's
/// outcome is still owed and reported once.
#[cfg(not(target_os = "ios"))]
fn a_raise_whose_turn_panics_keeps_the_restart_it_raised() {
    let hook = Scripted::default();
    let looped = LoopReload::attach(
        &installing(&hook),
        no_wake(),
        Arc::new(|| panic!("the turn wake panicked")),
    );
    let reload = looped.reload();
    let (ui_runtime, handle) = registered(&reload);
    hook.0.borrow_mut().refuse.store(true, Ordering::Relaxed);
    hook.then(ReloadEvent::Loaded(version(1, 1)));

    let mut first = flui_foundation::panic::FirstPanic::new();
    first.contain(|| ui_runtime.enter(|ui_runtime| handle.poll_and_apply(ui_runtime)));

    assert_eq!(
        first
            .held()
            .and_then(|payload| payload.downcast_ref::<&str>())
            .copied(),
        Some("the turn wake panicked"),
        "the wake's panic reaches the loop's caller"
    );
    let due = reload
        .take_restart_due()
        .expect("the raise was due before its wake ran");
    assert_eq!(due.version, version(1, 1));
    assert!(matches!(
        due.raised,
        Some(flui_view::dev_reload::RaiseReason::ElementRefused { .. })
    ));
    drain(&ui_runtime);
    ui_runtime.enter(|ui_runtime| handle.report_owed(ui_runtime));
    assert_eq!(
        hook.applied(),
        [Applied::Reassembled(version(1, 1))],
        "the reassemble's outcome is still reported"
    );
    let behind = std::mem::take(&mut hook.0.borrow_mut().behind);
    assert!(
        !behind[0].is_empty(),
        "the refused elements are behind: {behind:?}"
    );
    ui_runtime.enter(|ui_runtime| handle.report_owed(ui_runtime));
    assert_eq!(hook.applied(), [], "and reported once");
}

/// An outcome whose walk panics is not owed again (ADR-0394 §2, ADR-0281): `report_owed` takes
/// it before it asks the loader's image, so the image's panic reaches the caller once, the next
/// turn reports nothing, and a later version reassembles and reports as before.
#[cfg(not(target_os = "ios"))]
fn an_outcome_whose_walk_panics_is_not_owed_again() {
    let hook = Scripted::default();
    let reload = installed(&hook);
    let (ui_runtime, handle) = registered(&reload);
    hook.then(ReloadEvent::Loaded(version(1, 1)));
    ui_runtime.enter(|ui_runtime| handle.poll_and_apply(ui_runtime));
    drain(&ui_runtime);
    hook.0.borrow_mut().panics.store(true, Ordering::Relaxed);

    let mut first = flui_foundation::panic::FirstPanic::new();
    first.contain(|| ui_runtime.enter(|ui_runtime| handle.report_owed(ui_runtime)));

    assert_eq!(
        first
            .held()
            .and_then(|payload| payload.downcast_ref::<&str>())
            .copied(),
        Some("the lent image panicked"),
        "the image's panic reaches the caller"
    );
    assert_eq!(hook.applied(), [], "the walk panicked before the report");
    ui_runtime.enter(|ui_runtime| handle.report_owed(ui_runtime));
    assert_eq!(hook.applied(), [], "the outcome is not owed again");

    hook.then(ReloadEvent::Loaded(version(1, 2)));
    frame_boundary(&handle, &ui_runtime);
    drain(&ui_runtime);
    ui_runtime.enter(|ui_runtime| handle.report_owed(ui_runtime));
    assert_eq!(
        hook.applied(),
        [Applied::Reassembled(version(1, 2))],
        "a later version reassembles and reports"
    );
}

fn without_a_hook_the_frame_is_unchanged() {
    let reload = CodeReload::from_config(&AppConfig::new());
    let (ui_runtime, handle) = registered(&reload);
    frame_boundary(&handle, &ui_runtime);
    assert!(
        !ui_runtime.widgets().has_pending_builds(),
        "no hook, no reassemble"
    );
    assert!(
        reload.attach(no_wake()).is_none(),
        "no hook, nothing to attach"
    );

    let hook = Scripted::default();
    let reload = installed(&hook);
    let (ui_runtime, handle) = registered(&reload);
    frame_boundary(&handle, &ui_runtime);
    assert_eq!(hook.polls(), 1);
    assert!(
        !ui_runtime.widgets().has_pending_builds(),
        "an Unchanged poll reassembles nothing"
    );
}

fn one_version_reaches_every_ui_runtime_exactly_once() {
    let hook = Scripted::default();
    let reload = installed(&hook);
    // Two windows of one loop.
    let ((a, handle_a), (b, handle_b)) = (registered(&reload), registered(&reload));
    assert_ne!(a.id(), b.id());

    hook.then(ReloadEvent::Loaded(version(1, 1)));
    frame_boundary(&handle_a, &a);
    assert!(
        a.widgets().has_pending_builds(),
        "the polling ui_runtime applies it"
    );
    assert!(
        !b.widgets().has_pending_builds(),
        "the other ui_runtime applies it at its own boundary, not before"
    );
    frame_boundary(&handle_b, &b);
    assert!(
        b.widgets().has_pending_builds(),
        "the version the first ui_runtime's poll consumed must still reach the second"
    );

    drain(&a);
    drain(&b);
    frame_boundary(&handle_a, &a);
    frame_boundary(&handle_b, &b);
    assert!(
        !a.widgets().has_pending_builds() && !b.widgets().has_pending_builds(),
        "a version is applied once per ui_runtime, not again at the next boundary"
    );
    assert_eq!(hook.polls(), 4, "every boundary polls");
}

fn a_ui_runtime_mounted_after_a_version_does_not_replay_it() {
    let hook = Scripted::default();
    let reload = installed(&hook);
    let (older, older_handle) = registered(&reload);
    hook.then(ReloadEvent::Loaded(version(1, 1)));
    frame_boundary(&older_handle, &older);
    assert!(older.widgets().has_pending_builds());

    let (newer, newer_handle) = registered(&reload);
    frame_boundary(&newer_handle, &newer);
    assert!(
        !newer.widgets().has_pending_builds(),
        "a ui_runtime mounted after the version was built from it already"
    );
}

fn a_ui_runtime_mounted_before_a_version_applies_it_at_its_first_boundary() {
    let hook = Scripted::default();
    let reload = installed(&hook);
    let (main, main_handle) = registered(&reload);
    hook.then(ReloadEvent::Loaded(version(1, 1)));
    frame_boundary(&main_handle, &main);
    drain(&main);

    // A secondary window mounts its tree from the code loaded now...
    let (second, second_handle) = registered(&reload);
    // ...and the main window's next boundary takes a version before the
    // secondary window has produced a frame.
    hook.then(ReloadEvent::Loaded(version(1, 2)));
    frame_boundary(&main_handle, &main);
    assert!(main.widgets().has_pending_builds());

    frame_boundary(&second_handle, &second);
    assert!(
        second.widgets().has_pending_builds(),
        "a ui_runtime built before the version must reassemble at its first boundary"
    );
}

/// Two windows that ran version 1, and the hook's record of it cleared.
fn two_windows_on_the_first_version(
    hook: &Scripted,
) -> ((UiRuntime, RuntimeReload), (UiRuntime, RuntimeReload)) {
    let reload = installed(hook);
    let ((a, handle_a), (b, handle_b)) = (registered(&reload), registered(&reload));
    hook.then(ReloadEvent::Loaded(version(1, 1)));
    for (ui_runtime, handle) in [(&a, &handle_a), (&b, &handle_b)] {
        frame_boundary(handle, ui_runtime);
        drain(ui_runtime);
    }
    hook.applied();
    ((a, handle_a), (b, handle_b))
}

fn a_window_that_draws_late_reassembles_to_the_latest_revision() {
    let hook = Scripted::default();
    let ((a, handle_a), (b, handle_b)) = two_windows_on_the_first_version(&hook);

    hook.then(ReloadEvent::Loaded(version(1, 2)));
    frame_boundary(&handle_a, &a);
    drain(&a);
    assert_eq!(
        hook.applied(),
        [],
        "the outcome waits for the idle window, which will reassemble to it"
    );
    hook.then(ReloadEvent::Loaded(version(1, 3)));
    frame_boundary(&handle_a, &a);
    drain(&a);
    assert_eq!(
        hook.applied(),
        [Applied::Reassembled(version(1, 2))],
        "a later version settles it: the idle window will not reassemble to the one it missed"
    );

    frame_boundary(&handle_b, &b);
    assert!(
        b.widgets().has_pending_builds(),
        "the idle window reassembles when it draws"
    );
    assert_eq!(
        hook.applied(),
        [Applied::Reassembled(version(1, 3))],
        "to the latest revision, reported once both windows run it"
    );
    assert_eq!(
        hook.0.borrow_mut().images_asked[2..],
        [version(1, 2), version(1, 3), version(1, 3)],
        "the idle window asks for the latest image, not the one it missed"
    );
}

fn two_versions_before_a_boundary_apply_once() {
    let hook = Scripted::default();
    let ((a, handle_a), (b, handle_b)) = two_windows_on_the_first_version(&hook);

    hook.then(ReloadEvent::Loaded(version(1, 2)));
    frame_boundary(&handle_a, &a);
    hook.then(ReloadEvent::Loaded(version(1, 3)));
    frame_boundary(&handle_a, &a);

    let asked = hook.0.borrow_mut().images_asked.len();
    frame_boundary(&handle_b, &b);
    drain(&b);
    frame_boundary(&handle_b, &b);
    assert!(
        !b.widgets().has_pending_builds(),
        "the second version the window missed is no second reassemble"
    );
    assert_eq!(
        hook.0.borrow_mut().images_asked[asked..],
        [version(1, 3)],
        "one reassemble for both versions"
    );
}

fn a_version_reported_twice_changes_nothing() {
    let hook = Scripted::default();
    let ((a, handle_a), _b) = two_windows_on_the_first_version(&hook);

    hook.then(ReloadEvent::Loaded(version(1, 1)));
    frame_boundary(&handle_a, &a);
    assert!(
        !a.widgets().has_pending_builds(),
        "the version the window runs is reported again"
    );
    assert_eq!(hook.applied(), [], "and nothing is reported back");
}

#[cfg(not(target_os = "ios"))]
fn a_changed_layout_is_a_due_restart_and_nothing_reassembles() {
    let hook = Scripted::default();
    let reload = installed(&hook);
    let ((a, handle_a), (b, handle_b)) = (registered(&reload), registered(&reload));
    hook.then(ReloadEvent::Loaded(version(1, 1)));
    frame_boundary(&handle_a, &a);
    drain(&a);
    assert_eq!(hook.applied(), [], "b will reassemble to the version");

    hook.then(ReloadEvent::Loaded(version(2, 2)));
    frame_boundary(&handle_a, &a);
    frame_boundary(&handle_b, &b);
    assert!(
        !a.widgets().has_pending_builds() && !b.widgets().has_pending_builds(),
        "a version of another layout never reassembles"
    );
    assert_eq!(
        hook.applied(),
        [Applied::Reassembled(version(1, 1))],
        "the earlier version settles, since b will not reassemble to it; the loop reports the \
         restart, not a frame"
    );
    assert_eq!(
        reload.take_restart_due().map(|due| due.version),
        Some(version(2, 2)),
        "it is due once"
    );
    assert_eq!(reload.take_restart_due().map(|due| due.version), None);

    reload.restart_failed(version(2, 2), RestartFailure::NoApplication);
    assert_eq!(hook.applied(), [Applied::RestartFailed(version(2, 2))]);
    hook.then(ReloadEvent::Loaded(version(2, 2)));
    frame_boundary(&handle_a, &a);
    assert_eq!(
        reload.take_restart_due().map(|due| due.version),
        None,
        "a failed restart is not tried again for the same version"
    );

    hook.then(ReloadEvent::Loaded(version(1, 3)));
    frame_boundary(&handle_a, &a);
    assert!(
        !a.widgets().has_pending_builds(),
        "after a failed restart no application runs the composed layout"
    );
    assert_eq!(
        reload.take_restart_due().map(|due| due.version),
        Some(version(1, 3))
    );

    reload.restarted(
        DueRestart {
            version: version(1, 3),
            raised: None,
        },
        Unapplied::default(),
    );
    assert_eq!(hook.applied(), [Applied::Restarted(version(1, 3))]);
    hook.then(ReloadEvent::Loaded(version(1, 4)));
    frame_boundary(&handle_b, &b);
    assert!(
        b.widgets().has_pending_builds(),
        "the restart's layout reassembles again"
    );
    assert_eq!(reload.take_restart_due().map(|due| due.version), None);
}

/// A version two UI runtimes reassembled to is reported once, when the second one's frame ended
/// (ADR-0394 §4); a restart once, when the loop ran it.
#[cfg(not(target_os = "ios"))]
fn each_reassembled_version_and_each_restart_is_reported_once() {
    let hook = Scripted::default();
    let reload = installed(&hook);
    let ((a, handle_a), (b, handle_b)) = (registered(&reload), registered(&reload));
    hook.then(ReloadEvent::Loaded(version(1, 1)));
    for _ in 0..2 {
        frame_boundary(&handle_a, &a);
        frame_boundary(&handle_b, &b);
    }
    hook.then(ReloadEvent::Loaded(version(2, 2)));
    for _ in 0..2 {
        frame_boundary(&handle_a, &a);
        frame_boundary(&handle_b, &b);
    }
    assert_eq!(
        hook.applied(),
        [Applied::Reassembled(version(1, 1))],
        "a restart the loop has not run yet is not reported"
    );
    assert_eq!(
        reload.take_restart_due().map(|due| due.version),
        Some(version(2, 2))
    );
    reload.restarted(
        DueRestart {
            version: version(2, 2),
            raised: None,
        },
        Unapplied::default(),
    );
    assert_eq!(hook.applied(), [Applied::Restarted(version(2, 2))]);
}

fn a_retired_ui_runtime_leaves_the_record() {
    let hook = Scripted::default();
    let reload = installed(&hook);
    let (ui_runtime, handle) = registered(&reload);
    let record_holds = |id| {
        reload
            .reload
            .as_ref()
            .expect("the hook is installed")
            .state
            .borrow()
            .record
            .holds(id)
    };
    assert!(record_holds(ui_runtime.id()));
    drop(handle);
    assert!(!record_holds(ui_runtime.id()), "the window closed");
}

fn a_panicking_applied_retires_the_hook() {
    let (calls, drops) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let reload = CodeReload::from_config(&AppConfig::new().dev_reload({
        let (calls, drops) = (Arc::clone(&calls), Arc::clone(&drops));
        move || Panics {
            in_applied: true,
            calls: Arc::clone(&calls),
            drops: Arc::clone(&drops),
            ..Panics::default()
        }
    }));
    let (ui_runtime, handle) = registered(&reload);

    frame_boundary(&handle, &ui_runtime);
    assert_eq!(calls.load(Ordering::SeqCst), 2, "polled, then told");
    assert_eq!(drops.load(Ordering::SeqCst), 1, "the hook is retired");
    assert!(
        ui_runtime.widgets().has_pending_builds(),
        "the reassemble the report was about stands"
    );
    drain(&ui_runtime);

    frame_boundary(&handle, &ui_runtime);
    assert_eq!(calls.load(Ordering::SeqCst), 2, "never called again");
}

fn a_panicking_poll_disables_the_hook_and_the_frame_continues() {
    let (calls, drops) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let reload = CodeReload::from_config(&AppConfig::new().dev_reload({
        let (calls, drops) = (Arc::clone(&calls), Arc::clone(&drops));
        move || Panics {
            in_poll: true,
            in_drop: true,
            calls: Arc::clone(&calls),
            drops: Arc::clone(&drops),
            ..Panics::default()
        }
    }));
    let (ui_runtime, handle) = registered(&reload);

    frame_boundary(&handle, &ui_runtime);
    assert_eq!(calls.load(Ordering::SeqCst), 1, "polled once");
    assert_eq!(
        drops.load(Ordering::SeqCst),
        1,
        "the panicking hook is dropped, and its panicking Drop is contained"
    );
    assert!(
        !ui_runtime.widgets().has_pending_builds(),
        "the ui_runtime is untouched"
    );

    frame_boundary(&handle, &ui_runtime);
    assert_eq!(calls.load(Ordering::SeqCst), 1, "never polled again");
    assert_eq!(drops.load(Ordering::SeqCst), 1, "never dropped twice");
    assert!(
        reload.attach(no_wake()).is_none(),
        "a disabled hook is not attached"
    );
    drain(&ui_runtime);
}

/// A loop attaches the hook it built once, and its end detaches and destroys it; a loop started
/// from a clone of the configuration while the first runs attaches one of its own.
fn each_loop_attaches_and_detaches_a_hook_of_its_own() {
    let (first, second) = (Scripted::default(), Scripted::default());
    let hooks = RefCell::new(VecDeque::from([first.clone(), second.clone()]));
    let config = AppConfig::new().dev_reload(move || {
        hooks
            .borrow_mut()
            .pop_front()
            .expect("one hook for each loop")
    });
    let reload = CodeReload::from_config(&config);
    let wakes = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&wakes);
    let guard = reload
        .attach(Arc::new(move || {
            counted.fetch_add(1, Ordering::SeqCst);
        }))
        .expect("the installed hook attaches");
    let calls = |hook: &Scripted| {
        let script = hook.0.borrow_mut();
        (script.attaches, script.detaches)
    };
    assert_eq!((calls(&first), calls(&second)), ((1, 0), (0, 0)));

    let wake = first
        .0
        .borrow_mut()
        .wake
        .clone()
        .expect("the hook kept its wake");
    wake.wake();
    assert_eq!(wakes.load(Ordering::SeqCst), 1, "the wake reaches the host");

    let other = CodeReload::from_config(&config);
    let other_guard = other
        .attach(no_wake())
        .expect("another loop attaches a hook of its own");
    assert_eq!((calls(&first), calls(&second)), ((1, 0), (1, 0)));

    drop(guard);
    assert_eq!((calls(&first), calls(&second)), ((1, 1), (1, 0)));
    assert_eq!(
        Rc::strong_count(&first.0),
        1,
        "the hook is destroyed with its loop, though a window's driver still holds `reload`"
    );
    assert!(
        reload.attach(no_wake()).is_none(),
        "a loop that ended has no hook"
    );
    drop(other_guard);
    assert_eq!((calls(&first), calls(&second)), ((1, 1), (1, 1)));
}

fn a_detach_that_arrives_during_a_hook_call_runs_when_the_call_returns() {
    let hook = Scripted::default();
    let reload = installed(&hook);
    let held = Rc::strong_count(&hook.0);
    let guard = Rc::new(RefCell::new(Some(
        reload.attach(no_wake()).expect("attaches"),
    )));
    let dropped_inside = Rc::clone(&guard);
    let inside = Rc::new(Cell::new(None));
    let (seen, script) = (Rc::clone(&inside), Rc::downgrade(&hook.0));
    hook.0.borrow_mut().during_poll = Some(Box::new(move || {
        drop(dropped_inside.take());
        let script = script.upgrade().expect("the test holds the script");
        let detaches = script.borrow().detaches;
        seen.set(Some(detaches));
    }));
    let (ui_runtime, handle) = registered(&reload);

    frame_boundary(&handle, &ui_runtime);
    assert_eq!(inside.get(), Some(0), "not while the poll has the hook");
    assert_eq!(
        hook.0.borrow_mut().detaches,
        1,
        "the owed detach ran after the poll"
    );
    assert_eq!(
        Rc::strong_count(&hook.0),
        held - 1,
        "and the hook was destroyed after it"
    );

    frame_boundary(&handle, &ui_runtime);
    assert_eq!(hook.polls(), 1, "a loop that ended polls nothing");
}

fn a_panicking_attach_leaves_the_loop_without_reload() {
    let (calls, drops) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let reload = CodeReload::from_config(&AppConfig::new().dev_reload({
        let (calls, drops) = (Arc::clone(&calls), Arc::clone(&drops));
        move || Panics {
            in_attach: true,
            calls: Arc::clone(&calls),
            drops: Arc::clone(&drops),
            ..Panics::default()
        }
    }));

    assert!(reload.attach(no_wake()).is_none(), "the panic is contained");
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(drops.load(Ordering::SeqCst), 1, "the hook is gone");

    let (ui_runtime, handle) = registered(&reload);
    frame_boundary(&handle, &ui_runtime);
    assert_eq!(calls.load(Ordering::SeqCst), 1, "never polled");
    assert!(!ui_runtime.widgets().has_pending_builds());
    assert!(reload.attach(no_wake()).is_none());
}

/// The end of a loop is contained whichever part of the hook's end panics (ADR-0311 §5): its
/// `detach`, its `Drop`, or both. The hook is destroyed once each time.
fn a_hook_that_panics_as_its_loop_ends_is_destroyed_with_it() {
    for (in_detach, in_drop) in [(true, false), (false, true), (true, true)] {
        let (calls, drops) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        let reload = CodeReload::from_config(&AppConfig::new().dev_reload({
            let (calls, drops) = (Arc::clone(&calls), Arc::clone(&drops));
            move || Panics {
                in_detach,
                in_drop,
                calls: Arc::clone(&calls),
                drops: Arc::clone(&drops),
                ..Panics::default()
            }
        }));
        let guard = reload.attach(no_wake()).expect("attaches");
        let mut ended = FirstPanic::new();
        ended.contain(|| drop(guard));
        let case = format!("detach panics: {in_detach}, drop panics: {in_drop}");
        assert!(ended.held().is_none(), "{case}: the loop ends as any other");
        assert_eq!(calls.load(Ordering::SeqCst), 2, "{case}: attach, detach");
        assert_eq!(drops.load(Ordering::SeqCst), 1, "{case}");
    }
}

/// Ends its loop inside its first poll, which then panics.
struct EndsItsLoop {
    end: Box<dyn Fn()>,
    panics: Panics,
}

impl DevReloadHook for EndsItsLoop {
    fn attach(&mut self, wake: ReloadWake) {
        self.panics.attach(wake);
    }

    fn detach(&mut self) {
        self.panics.detach();
    }

    fn poll(&mut self) -> ReloadEvent {
        (self.end)();
        self.panics.poll()
    }
}

/// A poll that ends its loop and then panics retires the hook as any panic does, with no
/// `detach`.
fn a_poll_that_panics_after_its_loop_ended_gets_no_detach() {
    let (calls, drops) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let guard = Rc::new(RefCell::new(None));
    let reload = CodeReload::from_config(&AppConfig::new().dev_reload({
        let (calls, drops) = (Arc::clone(&calls), Arc::clone(&drops));
        let guard = Rc::clone(&guard);
        move || {
            let guard = Rc::clone(&guard);
            EndsItsLoop {
                end: Box::new(move || drop(guard.take())),
                panics: Panics {
                    in_poll: true,
                    calls: Arc::clone(&calls),
                    drops: Arc::clone(&drops),
                    ..Panics::default()
                },
            }
        }
    }));
    guard.replace(Some(reload.attach(no_wake()).expect("attaches")));
    let (ui_runtime, handle) = registered(&reload);

    frame_boundary(&handle, &ui_runtime);
    assert!(guard.borrow().is_none(), "the poll ended the loop");
    assert_eq!(calls.load(Ordering::SeqCst), 2, "attach, poll, no detach");
    assert_eq!(drops.load(Ordering::SeqCst), 1);
}

/// A development agent that records what the loop told it of each reload.
#[cfg(not(target_os = "ios"))]
#[derive(Clone, Default)]
struct Agent(Arc<CrossThreadMutex<Vec<Applied>>>);

#[cfg(not(target_os = "ios"))]
impl flui_view::dev_agent::DevAgentHook for Agent {
    fn attach(&mut self) -> bool {
        true
    }

    fn window_opened(&mut self, _window: flui_view::dev_agent::AgentWindow) {}

    fn code_reloaded(&mut self, outcome: &ReloadOutcome<'_>) {
        let applied = match *outcome {
            ReloadOutcome::Reassembled { version, .. } => Applied::Reassembled(version),
            ReloadOutcome::Restarted { version, .. } => Applied::Restarted(version),
            ReloadOutcome::RestartFailed { version, .. } => Applied::RestartFailed(version),
            _ => unreachable!("a test host reports no other outcome"),
        };
        self.0.lock().push(applied);
    }
}

/// Every outcome the loop gives its reload hook reaches the loop's development agents too, in
/// the same order, each once: a reassemble of two UI runtimes, a restart and a failed one. A hook
/// that panics in `applied` leaves the agents told.
#[cfg(not(target_os = "ios"))]
fn each_outcome_reaches_the_loops_dev_agents_as_the_hook_has_it() {
    let agent = Agent::default();
    crate::app::runner::start_dev_agents(&AppConfig::new().dev_agent(agent.clone()));
    let hook = Scripted::default();
    let reload = installed(&hook);
    let ((a, handle_a), (b, handle_b)) = (registered(&reload), registered(&reload));
    hook.then(ReloadEvent::Loaded(version(1, 1)));
    for _ in 0..2 {
        frame_boundary(&handle_a, &a);
        frame_boundary(&handle_b, &b);
    }
    reload.restarted(
        DueRestart {
            version: version(2, 2),
            raised: None,
        },
        Unapplied::default(),
    );
    reload.restart_failed(version(3, 3), RestartFailure::NoApplication);
    let applied = hook.applied();
    assert_eq!(
        applied,
        [
            Applied::Reassembled(version(1, 1)),
            Applied::Restarted(version(2, 2)),
            Applied::RestartFailed(version(3, 3)),
        ]
    );
    assert_eq!(
        std::mem::take(&mut *agent.0.lock()),
        applied,
        "the agents are told what the hook is"
    );

    let panics = CodeReload::from_config(&AppConfig::new().dev_reload(move || Panics {
        in_applied: true,
        calls: Arc::default(),
        drops: Arc::default(),
        ..Panics::default()
    }));
    let (c, handle_c) = registered(&panics);
    frame_boundary(&handle_c, &c);
    assert_eq!(
        std::mem::take(&mut *agent.0.lock()),
        [Applied::Reassembled(version(1, 1))],
        "a hook that panics in `applied` leaves the agents told"
    );
    crate::app::runner::end_dev_agents();
}

#[test]
fn dev_reload_hook_matrix() {
    crate::table_test::run_table(
        "dev_reload_hook_matrix",
        &[
            (
                "a_version_polled_through_the_hook_reassembles_the_ui_runtime",
                a_version_polled_through_the_hook_reassembles_the_ui_runtime as fn(),
            ),
            (
                "a_reassemble_asks_the_hook_for_the_code_of_its_version",
                a_reassemble_asks_the_hook_for_the_code_of_its_version as fn(),
            ),
            (
                "without_a_hook_the_frame_is_unchanged",
                without_a_hook_the_frame_is_unchanged as fn(),
            ),
            (
                "one_version_reaches_every_ui_runtime_exactly_once",
                one_version_reaches_every_ui_runtime_exactly_once as fn(),
            ),
            (
                "a_ui_runtime_mounted_after_a_version_does_not_replay_it",
                a_ui_runtime_mounted_after_a_version_does_not_replay_it as fn(),
            ),
            (
                "a_ui_runtime_mounted_before_a_version_applies_it_at_its_first_boundary",
                a_ui_runtime_mounted_before_a_version_applies_it_at_its_first_boundary as fn(),
            ),
            (
                "a_window_that_draws_late_reassembles_to_the_latest_revision",
                a_window_that_draws_late_reassembles_to_the_latest_revision as fn(),
            ),
            (
                "two_versions_before_a_boundary_apply_once",
                two_versions_before_a_boundary_apply_once as fn(),
            ),
            (
                "a_version_reported_twice_changes_nothing",
                a_version_reported_twice_changes_nothing as fn(),
            ),
            (
                "a_retired_ui_runtime_leaves_the_record",
                a_retired_ui_runtime_leaves_the_record as fn(),
            ),
            (
                "a_panicking_applied_retires_the_hook",
                a_panicking_applied_retires_the_hook as fn(),
            ),
            (
                "a_panicking_poll_disables_the_hook_and_the_frame_continues",
                a_panicking_poll_disables_the_hook_and_the_frame_continues as fn(),
            ),
            (
                "each_loop_attaches_and_detaches_a_hook_of_its_own",
                each_loop_attaches_and_detaches_a_hook_of_its_own as fn(),
            ),
            (
                "a_detach_that_arrives_during_a_hook_call_runs_when_the_call_returns",
                a_detach_that_arrives_during_a_hook_call_runs_when_the_call_returns as fn(),
            ),
            (
                "a_panicking_attach_leaves_the_loop_without_reload",
                a_panicking_attach_leaves_the_loop_without_reload as fn(),
            ),
            (
                "a_hook_that_panics_as_its_loop_ends_is_destroyed_with_it",
                a_hook_that_panics_as_its_loop_ends_is_destroyed_with_it as fn(),
            ),
            (
                "a_poll_that_panics_after_its_loop_ended_gets_no_detach",
                a_poll_that_panics_after_its_loop_ended_gets_no_detach as fn(),
            ),
        ],
    );
}

/// The rows that restart in the process, which the iOS host does not run yet (ADR-0393 §4).
#[cfg(not(target_os = "ios"))]
#[test]
fn dev_reload_restart_matrix() {
    crate::table_test::run_table(
        "dev_reload_restart_matrix",
        &[
            (
                "a_refused_adopt_raises_the_reassemble_to_a_restart",
                a_refused_adopt_raises_the_reassemble_to_a_restart as fn(),
            ),
            (
                "a_refusal_after_a_reassemble_raises_at_the_next_boundary",
                a_refusal_after_a_reassemble_raises_at_the_next_boundary as fn(),
            ),
            (
                "a_reassemble_names_what_is_behind_when_its_frame_ends",
                a_reassemble_names_what_is_behind_when_its_frame_ends as fn(),
            ),
            (
                "the_outcome_of_a_version_names_what_every_window_left_behind",
                the_outcome_of_a_version_names_what_every_window_left_behind as fn(),
            ),
            (
                "a_window_that_closes_is_not_waited_for",
                a_window_that_closes_is_not_waited_for as fn(),
            ),
            (
                "a_deferred_frame_holds_the_next_version_until_it_ends",
                a_deferred_frame_holds_the_next_version_until_it_ends as fn(),
            ),
            (
                "a_restart_reports_the_outcome_a_deferred_frame_owed_first",
                a_restart_reports_the_outcome_a_deferred_frame_owed_first as fn(),
            ),
            (
                "a_panicking_reassemble_is_recorded_before_it_is_raised",
                a_panicking_reassemble_is_recorded_before_it_is_raised as fn(),
            ),
            (
                "a_raise_whose_turn_panics_keeps_the_restart_it_raised",
                a_raise_whose_turn_panics_keeps_the_restart_it_raised as fn(),
            ),
            (
                "an_outcome_whose_walk_panics_is_not_owed_again",
                an_outcome_whose_walk_panics_is_not_owed_again as fn(),
            ),
            (
                "a_changed_layout_is_a_due_restart_and_nothing_reassembles",
                a_changed_layout_is_a_due_restart_and_nothing_reassembles as fn(),
            ),
            (
                "each_reassembled_version_and_each_restart_is_reported_once",
                each_reassembled_version_and_each_restart_is_reported_once as fn(),
            ),
            (
                "each_outcome_reaches_the_loops_dev_agents_as_the_hook_has_it",
                each_outcome_reaches_the_loops_dev_agents_as_the_hook_has_it as fn(),
            ),
        ],
    );
}
