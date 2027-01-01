//! The development restart (ADR-0393 §4): a version of another layout
//! retires the running application, runs its entry again and composes what
//! the entry hands over into the window the loop kept. Each row runs a whole
//! application on the headless platform with the testing kit's scripted
//! hook.

use flui_foundation::sync::CrossThreadMutex;
use flui_foundation::testing::eventually;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use flui_app::testing::{
    HeadlessRun, HeadlessRunHandle, RestartReason, ScriptedOutcome, ScriptedReload,
};
use flui_app::{
    AppConfig, AppHandle, Application, CloseRequestHandler, CloseResponse, ExitPolicy, LaunchError,
    ServiceDefinition, ServiceLifetime,
};
use flui_view::NewWindow;
use flui_view::dev_reload::{CodeVersion, LayoutEpoch, Revision, Unapplied};
use flui_widgets::SizedBox;

fn version(layout: u64, revision: u64) -> CodeVersion {
    CodeVersion::new(
        LayoutEpoch::try_new(layout).expect("a test layout is not zero"),
        Revision::try_new(revision).expect("a test revision is not zero"),
    )
}

/// A restart to `version` that applied everything the application
/// configured.
fn restarted(version: CodeVersion) -> ScriptedOutcome {
    ScriptedOutcome::Restarted(version, Unapplied::default())
}

/// How many states of one [`Note`] were created and disposed.
#[derive(Default)]
struct Lives {
    created: AtomicUsize,
    disposed: AtomicUsize,
}

impl Lives {
    fn new() -> Arc<Self> {
        Arc::default()
    }

    fn created(&self) -> usize {
        self.created.load(Ordering::SeqCst)
    }

    fn disposed(&self) -> usize {
        self.disposed.load(Ordering::SeqCst)
    }
}

/// A stateful root that counts its states' lives, and panics where a test
/// asks it to.
#[derive(Clone)]
struct Note {
    lives: Arc<Lives>,
    build_panics: bool,
    dispose_panics: bool,
}

struct NoteState {
    lives: Arc<Lives>,
    dispose_panics: bool,
}

impl flui_view::StatefulView for Note {
    type State = NoteState;

    fn create_state(&self, _ctx: &dyn flui_view::LifecycleContext) -> Self::State {
        self.lives.created.fetch_add(1, Ordering::SeqCst);
        NoteState {
            lives: Arc::clone(&self.lives),
            dispose_panics: self.dispose_panics,
        }
    }
}

impl flui_view::ViewState<Note> for NoteState {
    fn build(&self, view: &Note, _ctx: &dyn flui_view::BuildContext) -> impl flui_view::IntoView {
        assert!(!view.build_panics, "the later root's build fails");
        flui_widgets::SizedBox::square(10.0)
    }

    fn dispose(&mut self) {
        self.lives.disposed.fetch_add(1, Ordering::SeqCst);
        assert!(!self.dispose_panics, "the earlier state's dispose fails");
    }
}

impl flui_view::View for Note {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateful(self)
    }
}

fn note(lives: &Arc<Lives>) -> Note {
    Note {
        lives: Arc::clone(lives),
        build_panics: false,
        dispose_panics: false,
    }
}

fn development(hook: &ScriptedReload) -> AppConfig {
    AppConfig::new()
        .exit_policy(ExitPolicy::ExplicitQuit)
        .dev_reload({
            let hook = hook.clone();
            move || hook.clone()
        })
}

/// `application` running `first` with `hook` installed, its main window
/// open and on the first version.
fn running_with(
    hook: &ScriptedReload,
    application: Application,
    first: impl flui_view::View + Clone + 'static,
) -> HeadlessRunHandle {
    let run = HeadlessRun::start(application, first);
    run.run_owner_turn();
    hook.load(version(1, 1));
    turns(&run);
    assert_eq!(
        hook.take_outcomes(),
        [ScriptedOutcome::Reassembled(version(1, 1))],
        "the first version is the one the application was composed from, which each UI \
         runtime, on no known revision yet, reassembles to, reported once for all of them"
    );
    run
}

fn running(hook: &ScriptedReload, first: Note) -> HeadlessRunHandle {
    running_with(hook, Application::new().config(development(hook)), first)
}

/// An entry that runs `later` as the application's root.
fn runs(later: Note) -> impl FnMut() + Send + 'static {
    move || {
        Application::new()
            .run(later.clone())
            .expect("a run inside a restart hands its application over");
    }
}

fn turns(run: &HeadlessRunHandle) {
    for _ in 0..4 {
        run.run_owner_turn();
    }
}

fn window_ids(run: &HeadlessRunHandle) -> Vec<flui_platform::WindowId> {
    run.open_windows()
        .iter()
        .map(flui_platform::PlatformWindow::id)
        .collect()
}

/// §4 steps 1 to 4: the earlier application's states are disposed before
/// its entry runs, the entry's application is composed into the same
/// window, and the hook hears `Restarted`.
fn a_restart_disposes_every_state_before_the_entry_runs() {
    let (first, later) = (Lives::new(), Lives::new());
    let hook = ScriptedReload::new();
    let disposed_when_entered = Arc::new(AtomicUsize::new(usize::MAX));
    {
        let (first, seen, mut entry) = (
            Arc::clone(&first),
            Arc::clone(&disposed_when_entered),
            runs(note(&later)),
        );
        hook.entry(move || {
            seen.store(first.disposed(), Ordering::SeqCst);
            entry();
        });
    }
    let run = running(&hook, note(&first));
    let window = window_ids(&run);
    assert_eq!(window.len(), 1, "the main window is open");

    hook.load(version(2, 2));
    turns(&run);

    assert_eq!(hook.take_outcomes(), [restarted(version(2, 2))]);
    assert_eq!(hook.entries_run(), 1);
    assert_eq!(
        disposed_when_entered.load(Ordering::SeqCst),
        1,
        "the earlier state was disposed before the entry ran"
    );
    assert_eq!(later.created(), 1, "the later application was composed");
    assert_eq!(window_ids(&run), window, "the restart kept the window");
    run.join().expect("the run ends");
    assert_eq!(
        later.disposed(),
        1,
        "the later application ends with the run"
    );
}

/// §4 step 1: a `dispose` that panics does not stop the unmount or the
/// restart; every other state is disposed.
fn a_panicking_dispose_does_not_stop_a_restart() {
    let (first, later) = (Lives::new(), Lives::new());
    let hook = ScriptedReload::new();
    hook.entry(runs(note(&later)));
    let failing = Note {
        dispose_panics: true,
        ..note(&first)
    };
    let run = running_with(
        &hook,
        Application::new().config(development(&hook)),
        flui_widgets::Column::new((failing, note(&first))),
    );

    hook.load(version(2, 2));
    turns(&run);
    assert_eq!(hook.take_outcomes(), [restarted(version(2, 2))]);
    assert_eq!(first.disposed(), 2, "both earlier states were disposed");
    assert_eq!(later.created(), 1);
    assert!(
        run.is_running(),
        "a retired application's panic ends no loop"
    );
    run.join().expect("the run ends");
}

/// §4 step 1: the windows the earlier application opened close as the end
/// of a run closes them; their close handlers are not asked.
fn a_restart_closes_the_windows_the_application_opened_without_asking() {
    let later = Lives::new();
    let hook = ScriptedReload::new();
    hook.entry(runs(note(&later)));
    let asked = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&asked);
    // Every window of the application, the one it opens included, refuses a
    // close it is asked for.
    let refuses = CloseRequestHandler::new(move |_| {
        counted.fetch_add(1, Ordering::SeqCst);
        CloseResponse::KeepOpen
    });
    let application = Application::new()
        .config(development(&hook).close_request_handler(refuses))
        .on_ready(move |_, windows| {
            windows
                .expect("the desktop runner hands on_ready the capability")
                .open(NewWindow::new(), SizedBox::new(10.0, 10.0))
                .expect("the runner admits the open")
                .detach();
        });
    let run = running_with(&hook, application, note(&Lives::new()));
    let opened = window_ids(&run);
    assert_eq!(opened.len(), 2, "the main window and the application's");

    hook.load(version(2, 2));
    turns(&run);
    assert_eq!(hook.take_outcomes(), [restarted(version(2, 2))]);
    let main = window_ids(&run);
    assert_eq!(main.len(), 1, "only the main window is kept: {main:?}");
    assert!(opened.contains(&main[0]));
    assert_eq!(
        asked.load(Ordering::SeqCst),
        0,
        "no close request was asked"
    );
    run.join().expect("the run ends");
}

/// A window the earlier application keeps through `Windows`.
type KeptWindow = Rc<RefCell<Option<flui_view::OpenWindow>>>;

/// A root whose `dispose` opens a window through the capability its state
/// was born with, as the restart retires it.
#[derive(Clone)]
struct OpensAsItGoes {
    kept: KeptWindow,
}

struct OpensAsItGoesState {
    windows: Option<flui_view::Windows>,
    kept: KeptWindow,
}

impl flui_view::StatefulView for OpensAsItGoes {
    type State = OpensAsItGoesState;

    fn create_state(&self, ctx: &dyn flui_view::LifecycleContext) -> Self::State {
        OpensAsItGoesState {
            windows: ctx.windows(),
            kept: Rc::clone(&self.kept),
        }
    }
}

impl flui_view::View for OpensAsItGoes {
    fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateful(self)
    }
}

impl flui_view::ViewState<OpensAsItGoes> for OpensAsItGoesState {
    fn build(
        &self,
        _view: &OpensAsItGoes,
        _ctx: &dyn flui_view::BuildContext,
    ) -> impl flui_view::IntoView {
        flui_widgets::SizedBox::square(10.0)
    }

    fn dispose(&mut self) {
        let windows = self
            .windows
            .as_ref()
            .expect("the runner gives the capability");
        let window = windows
            .open(
                flui_view::NewWindow::new(),
                flui_widgets::SizedBox::square(10.0),
            )
            .expect("the retiring application's open is admitted");
        self.kept.replace(Some(window));
    }
}

/// §4 step 1, for the windows opened through `Windows` (ADR-0446): a window
/// the earlier application kept open closes with the restart and its record
/// reads `Closed`, and an open it asked for as it was retired fails as
/// `Quitting`, since the application that asked is gone.
fn a_restart_ends_the_opens_of_the_earlier_application() {
    let hook = ScriptedReload::new();
    hook.entry(runs(note(&Lives::new())));
    let (open, asked) = (KeptWindow::default(), KeptWindow::default());
    let ready = Rc::clone(&open);
    let application = Application::new()
        .config(development(&hook))
        .on_ready(move |_, windows| {
            let windows = windows.expect("the desktop runner hands on_ready the capability");
            let window = windows
                .open(
                    flui_view::NewWindow::new(),
                    flui_widgets::SizedBox::square(10.0),
                )
                .expect("the runner admits the open");
            ready.replace(Some(window));
        });
    let run = running_with(
        &hook,
        application,
        OpensAsItGoes {
            kept: Rc::clone(&asked),
        },
    );
    let state = |kept: &KeptWindow| {
        kept.borrow()
            .as_ref()
            .map(flui_view::OpenWindow::state)
            .expect("the window was opened")
    };
    assert!(
        state(&open).is_open(),
        "the earlier application's window opened"
    );

    hook.load(version(2, 2));
    turns(&run);
    assert_eq!(hook.take_outcomes(), [restarted(version(2, 2))]);
    assert!(
        matches!(state(&open), flui_view::OpenState::Closed),
        "the kept window closed with the restart: {:?}",
        state(&open)
    );
    assert!(
        matches!(
            state(&asked),
            flui_view::OpenState::Failed(flui_view::OpenError::Quitting)
        ),
        "the open the retired application asked for fails: {:?}",
        state(&asked)
    );
    assert_eq!(
        window_ids(&run).len(),
        1,
        "only the kept main window is open"
    );
    run.join().expect("the run ends");
}

/// §4 step 1: the earlier application's scope is dropped: its services are
/// stopped before the entry runs.
fn a_restart_drops_the_earlier_scope() {
    struct Stopped(Arc<AtomicBool>);
    impl Drop for Stopped {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }
    let stopped = Arc::new(AtomicBool::new(false));
    let marker = Arc::clone(&stopped);
    let service = ServiceDefinition::new(
        "earlier",
        ServiceLifetime::StopsWithLastWindow,
        move |context| {
            let held = Stopped(Arc::clone(&marker));
            let cancellation = context.cancellation().clone();
            Box::pin(async move {
                let _held = held;
                cancellation.cancelled().await;
            })
        },
    );
    let hook = ScriptedReload::new();
    let stopped_when_entered = Arc::new(AtomicBool::new(false));
    {
        let (stopped, seen, mut entry) = (
            Arc::clone(&stopped),
            Arc::clone(&stopped_when_entered),
            runs(note(&Lives::new())),
        );
        hook.entry(move || {
            seen.store(stopped.load(Ordering::SeqCst), Ordering::SeqCst);
            entry();
        });
    }
    let run = running_with(
        &hook,
        Application::new().config(development(&hook).service(service)),
        note(&Lives::new()),
    );
    assert!(!stopped.load(Ordering::SeqCst), "the service runs");

    hook.load(version(2, 2));
    turns(&run);
    assert_eq!(hook.take_outcomes(), [restarted(version(2, 2))]);
    assert!(
        stopped_when_entered.load(Ordering::SeqCst),
        "the earlier service was stopped before the entry ran"
    );
    run.join().expect("the run ends");
}

/// §4 step 1: the earlier application's tasks end with it. A task whose
/// handle outlived its service is cancelled and waited for before the entry
/// runs, and a spawner it kept refuses from then on.
fn a_restart_cancels_and_joins_the_earlier_applications_tasks() {
    type Kept = Arc<CrossThreadMutex<Option<(flui_app::TaskSpawner, flui_app::TaskHandle<()>)>>>;
    let kept: Kept = Arc::default();
    let ended = Arc::new(AtomicBool::new(false));
    let (starts, started) = std::sync::mpsc::channel();
    let service = {
        let (kept, ended) = (Arc::clone(&kept), Arc::clone(&ended));
        ServiceDefinition::new(
            "spawns",
            ServiceLifetime::StopsWithLastWindow,
            move |context| {
                let (ended, starts) = (Arc::clone(&ended), starts.clone());
                let task = context
                    .spawner()
                    .spawn_compute("until cancelled", move |task| {
                        starts.send(()).expect("the test waits for it");
                        eventually("the task is cancelled", Duration::from_secs(20), || {
                            task.is_cancelled().then_some(())
                        });
                        ended.store(true, Ordering::SeqCst);
                    })
                    .expect("the compute lane admits the task");
                *kept.lock() = Some((context.spawner().clone(), task));
                let cancellation = context.cancellation().clone();
                Box::pin(async move { cancellation.cancelled().await })
            },
        )
    };
    let hook = ScriptedReload::new();
    let ended_when_entered = Arc::new(AtomicBool::new(false));
    {
        let (ended, seen, mut entry) = (
            Arc::clone(&ended),
            Arc::clone(&ended_when_entered),
            runs(note(&Lives::new())),
        );
        hook.entry(move || {
            seen.store(ended.load(Ordering::SeqCst), Ordering::SeqCst);
            entry();
        });
    }
    let run = running_with(
        &hook,
        Application::new().config(development(&hook).service(service)),
        note(&Lives::new()),
    );
    let (spawner, task) = kept.lock().take().expect("the service spawned its task");
    // A task still in the lane's queue would be cancelled without a run.
    let started = started.recv_timeout(std::time::Duration::from_secs(30));
    started.expect("the task runs");
    assert!(!ended.load(Ordering::SeqCst), "the task runs");

    hook.load(version(2, 2));
    turns(&run);
    assert_eq!(hook.take_outcomes(), [restarted(version(2, 2))]);
    assert!(
        ended_when_entered.load(Ordering::SeqCst),
        "the task was cancelled, and had returned, before the entry ran"
    );
    assert!(
        matches!(
            spawner.spawn_compute("late", |_| ()),
            Err(flui_app::SpawnError::ShuttingDown)
        ),
        "a spawner of the earlier application refuses"
    );
    drop(task);
    run.join().expect("the run ends");
}
/// §4: an `AppHandle` of the earlier application is refused once it
/// retired.
fn an_app_handle_of_the_earlier_application_is_refused() {
    let hook = ScriptedReload::new();
    hook.entry(runs(note(&Lives::new())));
    let earlier: Rc<RefCell<Option<AppHandle>>> = Rc::default();
    let kept = Rc::clone(&earlier);
    let application = Application::new()
        .config(development(&hook))
        .on_ready(move |handle, _| {
            kept.borrow_mut().replace(handle.clone());
        });
    let run = running_with(&hook, application, note(&Lives::new()));

    hook.load(version(2, 2));
    turns(&run);
    assert_eq!(hook.take_outcomes(), [restarted(version(2, 2))]);
    let handle = earlier
        .borrow_mut()
        .take()
        .expect("the earlier application was ready");
    assert!(
        handle.request_quit().is_err(),
        "the earlier application's handle reaches nothing"
    );
    turns(&run);
    assert!(run.is_running(), "the later application was not quit");
    run.join().expect("the run ends");
}

/// §4 step 2: an entry that panics fails the restart and is not tried again
/// for that version; the hook stays, the window is kept, and a later
/// version restarts into it.
fn a_panicking_entry_fails_the_restart_and_is_not_tried_again() {
    let later = Lives::new();
    let hook = ScriptedReload::new();
    hook.entry(|| panic!("the entry fails"));
    let run = running(&hook, note(&Lives::new()));
    let window = window_ids(&run);

    hook.load(version(2, 2));
    turns(&run);
    assert_eq!(
        hook.take_outcomes(),
        [ScriptedOutcome::RestartFailed(
            version(2, 2),
            RestartReason::EntryPanicked
        )]
    );
    assert!(hook.is_attached(), "the entry's panic is not the hook's");
    assert_eq!(window_ids(&run), window, "the window is kept");

    hook.load(version(2, 2));
    turns(&run);
    assert_eq!(
        hook.take_outcomes(),
        [],
        "the same version is not tried again"
    );
    assert_eq!(hook.entries_run(), 1);

    hook.entry(runs(note(&later)));
    hook.load(version(3, 3));
    turns(&run);
    assert_eq!(hook.take_outcomes(), [restarted(version(3, 3))]);
    assert_eq!(later.created(), 1);
    assert_eq!(window_ids(&run), window, "into the kept window");
    run.join().expect("the run ends");
}

/// §4 step 2: an entry that hands no application over fails the restart.
fn an_entry_without_an_application_fails_the_restart() {
    let hook = ScriptedReload::new();
    hook.entry(|| {});
    let run = running(&hook, note(&Lives::new()));
    hook.load(version(2, 2));
    turns(&run);
    assert_eq!(
        hook.take_outcomes(),
        [ScriptedOutcome::RestartFailed(
            version(2, 2),
            RestartReason::NoApplication
        )]
    );
    assert_eq!(run.open_windows().len(), 1, "the window is kept");
    run.join().expect("the run ends");
}

/// §4 step 2: a second `run` in one entry is refused, and the first
/// application is the one composed.
fn a_second_run_in_one_entry_is_refused_and_the_first_is_composed() {
    let (composed, refused) = (Lives::new(), Lives::new());
    let hook = ScriptedReload::new();
    let second = Arc::new(CrossThreadMutex::new(None));
    {
        let (composed, refused, second) = (note(&composed), note(&refused), Arc::clone(&second));
        hook.entry(move || {
            Application::new()
                .run(composed.clone())
                .expect("the first run hands its application over");
            let answer = Application::new().run(refused.clone());
            second.lock().replace(answer);
        });
    }
    let run = running(&hook, note(&Lives::new()));
    hook.load(version(2, 2));
    turns(&run);
    assert_eq!(hook.take_outcomes(), [restarted(version(2, 2))]);
    assert!(matches!(
        second.lock().take(),
        Some(Err(LaunchError::AlreadyHandedOver))
    ));
    assert_eq!((composed.created(), refused.created()), (1, 0));
    run.join().expect("the run ends");
}

/// §4 step 3: a composition that fails (here the later application's `ready`
/// panics) fails the restart and retires what it built; the window stays.
fn a_failed_composition_retires_what_it_built() {
    let (later, after) = (Lives::new(), Lives::new());
    let hook = ScriptedReload::new();
    {
        let later = note(&later);
        hook.entry(move || {
            Application::new()
                .on_ready(|_, _| panic!("the later application's ready fails"))
                .run(later.clone())
                .expect("the run hands its application over");
        });
    }
    let run = running(&hook, note(&Lives::new()));
    let window = window_ids(&run);
    hook.load(version(2, 2));
    turns(&run);
    let reports = hook.take_outcomes();
    assert!(
        matches!(
            reports.as_slice(),
            [ScriptedOutcome::RestartFailed(failed, RestartReason::Launch(_))]
                if *failed == version(2, 2)
        ),
        "{reports:?}"
    );
    assert_eq!(
        later.created(),
        later.disposed(),
        "what the composition built was retired"
    );
    assert_eq!(later.created(), 1, "the composition mounted the later root");
    assert_eq!(window_ids(&run), window, "the window is kept");

    hook.entry(runs(note(&after)));
    hook.load(version(3, 3));
    turns(&run);
    assert_eq!(hook.take_outcomes(), [restarted(version(3, 3))]);
    assert_eq!(after.created(), 1, "a later version restarts into it");
    run.join().expect("the run ends");
}

/// §4 step 3: a panic in the new root's build shows what a build's panic
/// shows and is still a restart.
fn a_panic_in_the_new_roots_mount_is_still_a_restart() {
    let later = Lives::new();
    let hook = ScriptedReload::new();
    hook.entry(runs(Note {
        build_panics: true,
        ..note(&later)
    }));
    let run = running(&hook, note(&Lives::new()));
    hook.load(version(2, 2));
    turns(&run);
    assert_eq!(hook.take_outcomes(), [restarted(version(2, 2))]);
    assert_eq!(
        later.created(),
        1,
        "the later root was mounted, and its build panicked"
    );
    assert!(run.is_running());
    assert_eq!(run.open_windows().len(), 1);
    run.join().expect("the run ends");
}

/// §4 step 4: the exit question is answered by the later application's
/// policy.
fn a_resident_application_is_asked_to_exit_by_its_new_policy() {
    let hook = ScriptedReload::new();
    hook.entry(|| {
        Application::new()
            .config(AppConfig::new().exit_policy(ExitPolicy::OnLastWindowClosed))
            .run_resident(|_: &AppHandle| -> flui_widgets::Text {
                panic!("the later application opens no main window")
            })
            .expect("the run hands its application over");
    });
    let application = Application::new()
        .config(development(&hook))
        .on_ready(|_, windows| {
            windows
                .expect("the desktop runner hands on_ready the capability")
                .open(NewWindow::new(), SizedBox::new(10.0, 10.0))
                .expect("the runner admits the open")
                .detach();
        });
    let run = HeadlessRun::start_resident(application, |_: &AppHandle| -> flui_widgets::Text {
        panic!("the earlier application opens no main window")
    });
    run.run_owner_turn();
    hook.load(version(1, 1));
    turns(&run);
    let _first = hook.take_outcomes();
    assert!(run.is_running(), "the earlier policy quits explicitly");

    hook.load(version(2, 2));
    turns(&run);
    assert_eq!(hook.take_outcomes(), [restarted(version(2, 2))]);
    assert!(
        !run.is_running(),
        "the later application, with no window, exits by its policy"
    );
    run.join().expect("the run ends");
}

/// §3: a version of another layout restarts, and a later version of the
/// restart's layout reassembles the UI runtime the restart built.
fn a_changed_layout_restarts_and_a_later_body_edit_reassembles() {
    let later = Lives::new();
    let hook = ScriptedReload::new();
    hook.entry(runs(note(&later)));
    let run = running(&hook, note(&Lives::new()));

    hook.load(version(2, 2));
    turns(&run);
    assert_eq!(
        hook.take_outcomes(),
        [restarted(version(2, 2))],
        "nothing reassembles across layouts"
    );

    hook.load(version(2, 3));
    turns(&run);
    assert_eq!(
        hook.take_outcomes(),
        [ScriptedOutcome::Reassembled(version(2, 3))],
        "a body edit of the restart's layout reassembles"
    );
    assert_eq!(later.created(), 1, "a reassemble keeps the later state");
    assert_eq!(hook.entries_run(), 1);
    run.join().expect("the run ends");
}

/// §2, §3: a restart-tier save and a body save that arrive before one poll
/// restart once, to the latest version, and the restart's UI runtime is
/// built from it, so nothing reassembles after.
fn a_restart_tier_save_then_a_body_save_restart_once() {
    let later = Lives::new();
    let hook = ScriptedReload::new();
    hook.entry(runs(note(&later)));
    let run = running(&hook, note(&Lives::new()));

    hook.load(version(2, 2));
    hook.load(version(2, 3));
    turns(&run);
    turns(&run);
    assert_eq!(hook.take_outcomes(), [restarted(version(2, 3))]);
    assert_eq!(hook.entries_run(), 1);
    assert_eq!(later.created(), 1);
    run.join().expect("the run ends");
}

/// §3: the wake of the hook that reports the version gives the loop the
/// turn that polls it and restarts: one owner turn, no frame asked for.
fn an_idle_loop_restarts_on_the_wake_that_reported_the_version() {
    let later = Lives::new();
    let hook = ScriptedReload::new();
    hook.entry(runs(note(&later)));
    let run = running(&hook, note(&Lives::new()));

    hook.load(version(2, 2));
    run.run_owner_turn();
    assert_eq!(hook.take_outcomes(), [restarted(version(2, 2))]);
    assert_eq!(later.created(), 1);
    run.join().expect("the run ends");
}

/// §3: a loop with no UI runtime polls the hook when its wake arrives, and
/// restarts on a version of another layout.
fn a_loop_without_a_ui_runtime_polls_on_the_wake() {
    let hook = ScriptedReload::new();
    let later_ready = Arc::new(AtomicBool::new(false));
    {
        let later_ready = Arc::clone(&later_ready);
        hook.entry(move || {
            let later_ready = Arc::clone(&later_ready);
            Application::new()
                .config(AppConfig::new().exit_policy(ExitPolicy::ExplicitQuit))
                .on_ready(move |_, _| later_ready.store(true, Ordering::SeqCst))
                .run_resident(|_: &AppHandle| -> flui_widgets::Text {
                    panic!("the later application opens no main window")
                })
                .expect("the run hands its application over");
        });
    }
    let run = HeadlessRun::start_resident(
        Application::new().config(development(&hook)),
        |_: &AppHandle| -> flui_widgets::Text {
            panic!("the earlier application opens no main window")
        },
    );
    run.run_owner_turn();
    assert!(run.open_windows().is_empty(), "no window, so no UI runtime");

    hook.load(version(1, 1));
    turns(&run);
    assert_eq!(
        hook.take_outcomes(),
        [],
        "the first version is the one the application was composed from"
    );
    hook.load(version(2, 2));
    run.run_owner_turn();
    assert_eq!(hook.take_outcomes(), [restarted(version(2, 2))]);
    assert!(
        later_ready.load(Ordering::SeqCst),
        "the later application is ready"
    );
    assert!(run.is_running());
    run.join().expect("the run ends");
}

/// A capability whose handle says which application provided it.
enum Provided {}

impl flui_platform::capability::Capability for Provided {
    type Handle = u32;
    const NAME: &'static str = "restart-provided";
}

/// A root that asks for [`Provided`] when its state is created.
#[derive(Clone)]
struct Asks(Arc<CrossThreadMutex<Vec<Option<u32>>>>);

struct AsksState;

impl flui_view::StatefulView for Asks {
    type State = AsksState;

    fn create_state(&self, ctx: &dyn flui_view::LifecycleContext) -> Self::State {
        use flui_view::LifecycleContextExt as _;
        let answer = ctx.capability::<Provided>().ok();
        self.0.lock().push(answer);
        AsksState
    }
}

impl flui_view::ViewState<Asks> for AsksState {
    fn build(&self, _: &Asks, _ctx: &dyn flui_view::BuildContext) -> impl flui_view::IntoView {
        flui_widgets::SizedBox::square(10.0)
    }
}

impl flui_view::View for Asks {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateful(self)
    }
}

/// §4 step 3: the later application's capabilities are the ones its
/// widgets acquire; the earlier application's provider is gone with its
/// scope.
fn a_restart_composes_the_later_applications_capabilities() {
    let answers = Arc::new(CrossThreadMutex::new(Vec::new()));
    let hook = ScriptedReload::new();
    {
        let asks = Asks(Arc::clone(&answers));
        hook.entry(move || {
            Application::new()
                .capability::<Provided>(|_: &flui_platform::capability::ProviderContext<'_>| Ok(2))
                .run(asks.clone())
                .expect("the run hands its application over");
        });
    }
    let application = Application::new()
        .config(development(&hook))
        .capability::<Provided>(|_: &flui_platform::capability::ProviderContext<'_>| Ok(1));
    let run = running_with(&hook, application, Asks(Arc::clone(&answers)));

    hook.load(version(2, 2));
    turns(&run);
    assert_eq!(hook.take_outcomes(), [restarted(version(2, 2))]);
    assert_eq!(
        *answers.lock(),
        [Some(1), Some(2)],
        "each application's widgets acquire its own provider"
    );
    run.join().expect("the run ends");
}

const PROBE_FONT: &[u8] = include_bytes!("../../flui-painting/assets/fonts/probe-sans-400.ttf");

/// §4 step 3: the window stays, and the font registrations, which are the
/// application's, are made again by the later application.
fn a_restart_keeps_the_window_and_registers_the_fonts_again() {
    fn registers(
        seen: &Arc<CrossThreadMutex<Vec<String>>>,
    ) -> impl FnOnce(&AppHandle, Option<flui_view::Windows>) + 'static {
        let seen = Arc::clone(seen);
        move |_, _| {
            let outcome = flui_app::register_font(PROBE_FONT);
            seen.lock().push(format!("{outcome:?}"));
        }
    }
    let outcomes = Arc::new(CrossThreadMutex::new(Vec::new()));
    let hook = ScriptedReload::new();
    {
        let (outcomes, later) = (Arc::clone(&outcomes), note(&Lives::new()));
        hook.entry(move || {
            Application::new()
                .on_ready(registers(&outcomes))
                .run(later.clone())
                .expect("the run hands its application over");
        });
    }
    let application = Application::new()
        .config(development(&hook))
        .on_ready(registers(&outcomes));
    let run = running_with(&hook, application, note(&Lives::new()));
    let window = window_ids(&run);

    hook.load(version(2, 2));
    turns(&run);
    assert_eq!(hook.take_outcomes(), [restarted(version(2, 2))]);
    assert_eq!(window_ids(&run), window, "the restart kept the window");
    assert_eq!(
        *outcomes.lock(),
        ["Ok(())", "Ok(())"],
        "the later application registers the font the earlier one did"
    );
    run.join().expect("the run ends");
}

/// §4 step 1: the font collection is add-only, so the later application
/// shapes over a fresh one, and a face only the earlier application
/// registered is not in it. Fails if the restart keeps the collection.
fn a_face_only_the_earlier_application_registered_is_gone() {
    use flui_painting::testing::collection_holds;
    /// A face no other case of this thread registers: the loop's collection
    /// outlives a run on its thread.
    const PROBE_MONO: &[u8] = include_bytes!("../../flui-painting/assets/fonts/probe-mono-600.ttf");

    let hook = ScriptedReload::new();
    hook.entry(runs(note(&Lives::new())));
    let application = Application::new()
        .config(development(&hook))
        .on_ready(|_, _| {
            flui_app::register_font(PROBE_MONO).expect("the probe face is accepted");
        });
    let run = running_with(&hook, application, note(&Lives::new()));
    let earlier = run.font_collection();
    assert!(collection_holds(&earlier, "FLUI Probe Mono"));

    hook.load(version(2, 2));
    turns(&run);

    assert_eq!(hook.take_outcomes(), [restarted(version(2, 2))]);
    let later = run.font_collection();
    assert!(!flui_painting::FontCollection::ptr_eq(&later, &earlier));
    assert!(
        !collection_holds(&later, "FLUI Probe Mono"),
        "the later application registered no face"
    );
    run.join().expect("the run ends");
}

/// §4: what the operating system opens after a restart reaches the later
/// application's callback; the earlier application's is gone with it.
fn opened_files_after_a_restart_reach_the_later_application() {
    fn hears(
        heard: &Arc<CrossThreadMutex<Vec<&'static str>>>,
        who: &'static str,
    ) -> impl Fn(&[flui_platform::OpenedFile], Option<flui_view::Windows>) + 'static {
        let heard = Arc::clone(heard);
        move |files, _| {
            heard.lock().extend(files.iter().map(|_| who));
        }
    }
    fn open(run: &HeadlessRunHandle) {
        run.open(
            flui_platform::Opened::bounded(
                [],
                [flui_platform::OpenedFile::new("/a.note")],
                flui_platform::OpenTarget::Application,
                flui_platform::Launch::Running,
            )
            .0,
        );
        run.run_owner_turn();
    }
    let heard = Arc::new(CrossThreadMutex::new(Vec::new()));
    let hook = ScriptedReload::new();
    {
        let (heard, later) = (Arc::clone(&heard), note(&Lives::new()));
        hook.entry(move || {
            Application::new()
                .on_open_files(hears(&heard, "later"))
                .run(later.clone())
                .expect("the run hands its application over");
        });
    }
    let application = Application::new()
        .config(development(&hook))
        .on_open_files(hears(&heard, "earlier"));
    let run = running_with(&hook, application, note(&Lives::new()));
    open(&run);

    hook.load(version(2, 2));
    turns(&run);
    assert_eq!(hook.take_outcomes(), [restarted(version(2, 2))]);
    open(&run);
    assert_eq!(*heard.lock(), ["earlier", "later"]);
    run.join().expect("the run ends");
}

/// §4: the executor pools are the loop's: a later application that
/// configures its own is composed on the loop's, and the outcome says a
/// process restart applies them.
fn a_restart_reports_the_executors_it_did_not_apply() {
    let later = Lives::new();
    let hook = ScriptedReload::new();
    {
        let later = note(&later);
        hook.entry(move || {
            Application::new()
                .config(
                    AppConfig::new()
                        .executors(flui_app::DeterministicExecutors::new().host_executors()),
                )
                .run(later.clone())
                .expect("the run hands its application over");
        });
    }
    let run = running(&hook, note(&Lives::new()));

    hook.load(version(2, 2));
    turns(&run);
    assert_eq!(
        hook.take_outcomes(),
        [ScriptedOutcome::Restarted(
            version(2, 2),
            Unapplied::default().executors(true)
        )]
    );
    assert_eq!(later.created(), 1, "composed on the loop's pools");
    run.join().expect("the run ends");
}

/// A root whose copy panics: the main window's factory copies the root, so
/// an application run with it fails to install its main window.
struct PanicsWhenCopied;

impl Clone for PanicsWhenCopied {
    fn clone(&self) -> Self {
        panic!("the later main window's factory fails")
    }
}

impl flui_view::View for PanicsWhenCopied {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateless(self)
    }
}

impl flui_view::StatelessView for PanicsWhenCopied {
    fn build(&self, _ctx: &dyn flui_view::BuildContext) -> impl flui_view::IntoView {
        flui_widgets::SizedBox::square(10.0)
    }
}

/// §4 step 3: an install into the kept window that fails is a failed
/// restart, not a `Restarted` with no window; the next version opens a main
/// window anew.
fn a_failed_install_into_the_kept_window_fails_the_restart() {
    let after = Lives::new();
    let hook = ScriptedReload::new();
    hook.entry(|| {
        Application::new()
            .config(AppConfig::new().exit_policy(ExitPolicy::ExplicitQuit))
            .run(PanicsWhenCopied)
            .expect("the run hands its application over");
    });
    let run = running(&hook, note(&Lives::new()));

    hook.load(version(2, 2));
    turns(&run);
    let outcomes = hook.take_outcomes();
    assert!(
        matches!(
            outcomes.as_slice(),
            [ScriptedOutcome::RestartFailed(failed, RestartReason::Launch(_))]
                if *failed == version(2, 2)
        ),
        "{outcomes:?}"
    );
    assert!(run.is_running(), "a failed restart ends no loop");

    // The same edit again: the main window it opens anew fails as well,
    // which fails that restart too and ends no loop.
    hook.load(version(3, 3));
    turns(&run);
    let outcomes = hook.take_outcomes();
    assert!(
        matches!(
            outcomes.as_slice(),
            [ScriptedOutcome::RestartFailed(failed, RestartReason::Launch(_))]
                if *failed == version(3, 3)
        ),
        "a window opened anew that fails fails its restart: {outcomes:?}"
    );
    assert!(run.is_running(), "a second failing window ends no loop");
    assert!(run.open_windows().is_empty());

    hook.entry(runs(note(&after)));
    hook.load(version(4, 4));
    turns(&run);
    assert_eq!(hook.take_outcomes(), [restarted(version(4, 4))]);
    assert_eq!(
        after.created(),
        1,
        "the next version restarts into a new window"
    );
    assert_eq!(run.open_windows().len(), 1);
    run.join().expect("the run ends");
}

/// ADR-0394 §1: a development launcher runs the first image's entry through
/// the hand-over and starts the loop with what it hands over, the loader
/// installed as the loop's reload hook, which then restarts as at any start.
fn a_launch_composes_the_first_images_application_and_installs_its_hook() {
    let (first, later) = (Lives::new(), Lives::new());
    let hook = ScriptedReload::new();
    hook.entry(runs(note(&first)));
    let run = HeadlessRun::launch(hook.clone()).expect("the entry hands its application over");
    run.run_owner_turn();
    assert_eq!(first.created(), 1, "the handed application is composed");
    assert_eq!(hook.entries_run(), 1, "the launch runs the entry once");
    hook.load(version(1, 1));
    turns(&run);
    let reports = hook.take_outcomes();
    assert!(
        !reports.is_empty()
            && reports
                .iter()
                .all(|report| *report == ScriptedOutcome::Reassembled(version(1, 1))),
        "the loop polls the hook the launch installed: {reports:?}"
    );
    hook.entry(runs(note(&later)));
    hook.load(version(2, 2));
    turns(&run);
    assert_eq!(hook.take_outcomes(), [restarted(version(2, 2))]);
    assert_eq!((first.disposed(), later.created()), (1, 1));
    run.join().expect("the run ends");
}

/// ADR-0394 §1: a launch whose entry hands nothing over starts nothing.
fn a_launch_whose_entry_hands_nothing_over_is_refused() {
    let hook = ScriptedReload::new();
    hook.entry(|| {});
    assert!(matches!(
        HeadlessRun::launch(hook),
        Err(LaunchError::NoApplication)
    ));
}

/// ADR-0394 §1: a launch whose entry's `run` refused its application gives
/// that refusal, and one whose entry panicked gives `NoApplication`.
fn a_launch_whose_entry_fails_gives_its_failure() {
    let hook = ScriptedReload::new();
    hook.entry(|| {
        let refused = Application::new()
            .config(AppConfig::new().size(0, 0))
            .run(note(&Lives::new()));
        assert!(matches!(refused, Err(LaunchError::InvalidWindowOption(_))));
    });
    assert!(matches!(
        HeadlessRun::launch(hook.clone()),
        Err(LaunchError::InvalidWindowOption(_))
    ));
    assert_eq!(hook.entries_run(), 1);
    hook.entry(|| panic!("the launched entry fails"));
    assert!(matches!(
        HeadlessRun::launch(hook.clone()),
        Err(LaunchError::NoApplication)
    ));
    assert_eq!(hook.entries_run(), 2);
}

/// What `#[flui::main]` writes for this test binary's image (ADR-0394 §2):
/// its entry runs [`image_entry`], whose root counts its states in
/// [`IMAGE_LIVES`].
mod image {
    use std::sync::{Arc, LazyLock};

    use flui_app::{Application, LaunchError};

    use super::{Lives, note};

    pub(super) static IMAGE_LIVES: LazyLock<Arc<Lives>> = LazyLock::new(Lives::new);

    pub(super) fn image_entry() -> Result<(), LaunchError> {
        Application::new().run(note(&IMAGE_LIVES))
    }

    flui_app::__entry::image_symbols!(image_entry);
}

/// §4 step 2 through an image: the restart runs the entry the image exports,
/// and the application that entry's `run` hands over is composed.
fn a_restart_runs_the_entry_the_image_exports() {
    let hook = ScriptedReload::new();
    hook.entry(image::flui_image_entry);
    let run = running(&hook, note(&Lives::new()));
    let before = image::IMAGE_LIVES.created();
    hook.load(version(2, 2));
    turns(&run);
    assert_eq!(hook.take_outcomes(), [restarted(version(2, 2))]);
    assert_eq!(
        image::IMAGE_LIVES.created(),
        before + 1,
        "the exported entry's root is composed"
    );
    run.join().expect("the run ends");
}

/// ADR-0394 §1: the image's entry called with no hand-over open runs nothing,
/// where the entry's `run` would start a second loop.
fn an_images_entry_outside_a_hand_over_runs_nothing() {
    let before = image::IMAGE_LIVES.created();
    image::flui_image_entry();
    assert_eq!(
        image::IMAGE_LIVES.created(),
        before,
        "no application started"
    );
}
/// ADR-0394 §2: the adopter table the image exports is this image's own, so
/// it holds an adopter for a view type the image's code declares.
fn the_image_exports_its_own_adopter_table() {
    let table = flui_view::dev_reload::AdopterTable::new(image::flui_image_adopters());
    assert!(
        table
            .adopter(std::any::type_name::<flui_widgets::SizedBox>())
            .is_some(),
        "a view the image declares has its adopter"
    );
    assert!(
        table.adopter(std::any::type_name::<Note>()).is_none(),
        "a view implemented by hand writes no entry"
    );
}

#[test]
fn runner_restart() {
    crate::run_table(
        "runner_restart",
        &[
            (
                "a_launch_composes_the_first_images_application_and_installs_its_hook",
                a_launch_composes_the_first_images_application_and_installs_its_hook,
            ),
            (
                "a_launch_whose_entry_hands_nothing_over_is_refused",
                a_launch_whose_entry_hands_nothing_over_is_refused,
            ),
            (
                "a_launch_whose_entry_fails_gives_its_failure",
                a_launch_whose_entry_fails_gives_its_failure,
            ),
            (
                "a_restart_runs_the_entry_the_image_exports",
                a_restart_runs_the_entry_the_image_exports,
            ),
            (
                "the_image_exports_its_own_adopter_table",
                the_image_exports_its_own_adopter_table,
            ),
            (
                "an_images_entry_outside_a_hand_over_runs_nothing",
                an_images_entry_outside_a_hand_over_runs_nothing,
            ),
            (
                "a_failed_install_into_the_kept_window_fails_the_restart",
                a_failed_install_into_the_kept_window_fails_the_restart,
            ),
            (
                "a_restart_reports_the_executors_it_did_not_apply",
                a_restart_reports_the_executors_it_did_not_apply,
            ),
            (
                "opened_files_after_a_restart_reach_the_later_application",
                opened_files_after_a_restart_reach_the_later_application,
            ),
            (
                "a_changed_layout_restarts_and_a_later_body_edit_reassembles",
                a_changed_layout_restarts_and_a_later_body_edit_reassembles,
            ),
            (
                "a_restart_tier_save_then_a_body_save_restart_once",
                a_restart_tier_save_then_a_body_save_restart_once,
            ),
            (
                "an_idle_loop_restarts_on_the_wake_that_reported_the_version",
                an_idle_loop_restarts_on_the_wake_that_reported_the_version,
            ),
            (
                "a_loop_without_a_ui_runtime_polls_on_the_wake",
                a_loop_without_a_ui_runtime_polls_on_the_wake,
            ),
            (
                "a_restart_composes_the_later_applications_capabilities",
                a_restart_composes_the_later_applications_capabilities,
            ),
            (
                "a_restart_keeps_the_window_and_registers_the_fonts_again",
                a_restart_keeps_the_window_and_registers_the_fonts_again,
            ),
            (
                "a_face_only_the_earlier_application_registered_is_gone",
                a_face_only_the_earlier_application_registered_is_gone,
            ),
            (
                "a_restart_disposes_every_state_before_the_entry_runs",
                a_restart_disposes_every_state_before_the_entry_runs,
            ),
            (
                "a_panicking_dispose_does_not_stop_a_restart",
                a_panicking_dispose_does_not_stop_a_restart,
            ),
            (
                "a_restart_closes_the_windows_the_application_opened_without_asking",
                a_restart_closes_the_windows_the_application_opened_without_asking,
            ),
            (
                "a_restart_ends_the_opens_of_the_earlier_application",
                a_restart_ends_the_opens_of_the_earlier_application,
            ),
            (
                "a_restart_drops_the_earlier_scope",
                a_restart_drops_the_earlier_scope,
            ),
            (
                "a_restart_cancels_and_joins_the_earlier_applications_tasks",
                a_restart_cancels_and_joins_the_earlier_applications_tasks,
            ),
            (
                "an_app_handle_of_the_earlier_application_is_refused",
                an_app_handle_of_the_earlier_application_is_refused,
            ),
            (
                "a_panicking_entry_fails_the_restart_and_is_not_tried_again",
                a_panicking_entry_fails_the_restart_and_is_not_tried_again,
            ),
            (
                "an_entry_without_an_application_fails_the_restart",
                an_entry_without_an_application_fails_the_restart,
            ),
            (
                "a_second_run_in_one_entry_is_refused_and_the_first_is_composed",
                a_second_run_in_one_entry_is_refused_and_the_first_is_composed,
            ),
            (
                "a_failed_composition_retires_what_it_built",
                a_failed_composition_retires_what_it_built,
            ),
            (
                "a_panic_in_the_new_roots_mount_is_still_a_restart",
                a_panic_in_the_new_roots_mount_is_still_a_restart,
            ),
            (
                "a_resident_application_is_asked_to_exit_by_its_new_policy",
                a_resident_application_is_asked_to_exit_by_its_new_policy,
            ),
        ],
    );
}

/// The names an agent serving at `endpoint` answers `app.build` and `app.config` by, on a
/// connection of its own.
#[cfg(all(unix, debug_assertions))]
fn named_by_the_agent(endpoint: &str, token: &str) -> [String; 2] {
    use std::io::{BufRead as _, BufReader, Write as _};

    use serde_json::{Value, json};

    let mut stream = std::os::unix::net::UnixStream::connect(endpoint).expect("the agent serves");
    let protocol = flui_protocol::version::PROTOCOL_VERSION.to_string();
    let mut answers = BufReader::new(stream.try_clone().expect("a second handle")).lines();
    let mut ask = |line: Value| -> Value {
        writeln!(stream, "{line}").expect("the agent reads");
        let answer = answers
            .next()
            .expect("the agent answers")
            .expect("a line of text");
        serde_json::from_str(&answer).expect("a line of JSON")
    };
    // An observer needs no seat, which the connection before this one may not have left yet.
    let hello = json!({ "token": token, "protocol": protocol, "role": "observer" });
    let hello = ask(json!({ "hello": hello }));
    assert!(hello["hello"].is_object(), "{hello}");
    let build = ask(json!({ "id": 1, "method": "app.build", "params": {} }));
    let config = ask(json!({ "id": 2, "method": "app.config", "params": {} }));
    [
        &build["result"]["name"],
        &config["result"]["window"]["title"],
    ]
    .map(|name| name.as_str().unwrap_or_default().to_owned())
}

#[cfg(all(unix, debug_assertions))]
const TOKEN: &str = "a-token-long-enough-for-the-launch-0123456789";

/// The driver agent outlives the application it was launched with, and from a restart on answers for the
/// one the restart started (ADR-0403 §6). A restart whose window fails starts none, whether it was handed
/// the kept window or opened one anew, and the earlier application's answers stand. Run in a process of
/// its own: the launch names the agent's endpoint in the environment. Fails if the restart leaves the
/// agent's account of the application as it was, or replaces it before the window stands.
#[cfg(all(unix, debug_assertions))]
#[test]
fn an_agent_answers_for_the_application_a_restart_started() {
    use std::os::unix::fs::PermissionsExt as _;

    use flui_protocol::launch::{ENDPOINT_ENV, TOKEN_ENV};

    // Made in the parent alone, which removes it: a child ends without a destructor of its own.
    let dir = std::env::var_os(ENDPOINT_ENV).is_none().then(|| {
        // The agent binds in no directory another user may read.
        tempfile::Builder::new()
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir()
            .expect("a directory of this user's own")
    });
    let endpoint = dir
        .as_ref()
        .map_or_default(|dir| dir.path().join("agent.sock"));
    flui_foundation::testing::child::of_this_test()
        .env(ENDPOINT_ENV, endpoint)
        .env(TOKEN_ENV, TOKEN)
        .limit(std::time::Duration::from_secs(60))
        .run(answers_for_the_application_a_restart_started);
}

#[cfg(all(unix, debug_assertions))]
fn answers_for_the_application_a_restart_started() {
    let endpoint = std::env::var(flui_protocol::launch::ENDPOINT_ENV).expect("the parent names it");
    let titled = |title| {
        AppConfig::new()
            .title(title)
            .exit_policy(ExitPolicy::ExplicitQuit)
    };
    let hook = ScriptedReload::new();
    hook.entry(move || {
        Application::new()
            .config(titled("Broken"))
            .run(PanicsWhenCopied)
            .expect("the run hands its application over");
    });
    let run = running_with(
        &hook,
        Application::new().config(development(&hook).title("Ledger")),
        note(&Lives::new()),
    );
    assert_eq!(named_by_the_agent(&endpoint, TOKEN), ["Ledger", "Ledger"]);

    // The first fails in the window it was handed, the second in one it opened.
    for failing in [version(2, 2), version(3, 3)] {
        hook.load(failing);
        turns(&run);
        let outcomes = hook.take_outcomes();
        assert!(
            matches!(
                outcomes.as_slice(),
                [ScriptedOutcome::RestartFailed(failed, RestartReason::Launch(_))]
                    if *failed == failing
            ),
            "{outcomes:?}"
        );
        assert_eq!(
            named_by_the_agent(&endpoint, TOKEN),
            ["Ledger", "Ledger"],
            "{failing:?} started nothing"
        );
    }

    hook.entry(move || {
        Application::new()
            .config(titled("Journal"))
            .run(SizedBox::new(10.0, 10.0))
            .expect("the run hands its application over");
    });
    hook.load(version(4, 4));
    turns(&run);
    assert_eq!(hook.take_outcomes(), [restarted(version(4, 4))]);
    assert_eq!(named_by_the_agent(&endpoint, TOKEN), ["Journal", "Journal"]);
    run.join().expect("the run ends");
}
