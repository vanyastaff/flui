//! The close rules every host keeps (ADR-0258, ADR-0446): what a window's
//! close guard, its close-request handler, a quit and the session's end do to
//! the windows of an application.
//!
//! [`assert_keeps_the_close_rules`] runs one row for each. A host's test hands it a
//! [`CloseHost`], which starts an application with the row's windows; the rows
//! run on [`HeadlessHost`](crate::host::HeadlessHost) and on `flui-app`'s
//! runner, so a rule the two carry out differently fails on one of them.
//!
//! A row reads only what an application and its window system see. What one
//! host alone plays (another platform's session end, a browser's page, a
//! budget on the test's clock) is that host's own test.

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_platform::{SessionEndAnswer, SessionEndBlock, SessionEndPhase};
use flui_runtime::owner_turn::{CloseRequestHandler, CloseResponse};
use flui_view::prelude::*;
use flui_view::{
    AppLifecycleState, BoxedView, CloseGuard, CloseHold, CloseReason, HostNoticeSubscription,
    LifecycleSubscription, PendingClose, WindowHandle,
};

/// Starts applications on one host.
pub trait CloseHost {
    /// An application with a window over each of `roots`, every one mounted
    /// and drawn once, whose close requests `handler` answers. It ends with its
    /// last window.
    fn start(
        &self,
        roots: Vec<BoxedView>,
        handler: Option<CloseRequestHandler>,
    ) -> Box<dyn ClosingApp>;
}

/// A running application, its windows named by their place in the roots it
/// started with.
pub trait ClosingApp {
    /// Run one owner turn, and return the panic of application code the host
    /// hands on from it. A host that reports such a panic itself returns none.
    fn turn(&mut self) -> Option<Box<dyn Any + Send>>;

    /// The user closes `window` by its close button.
    fn press_close(&mut self, window: usize);

    /// Whether `window` has closed.
    fn is_closed(&self, window: usize) -> bool;

    /// Whether `window` says that it holds unsaved work.
    fn marks_unsaved_work(&self, window: usize) -> bool;

    /// The application asks itself to quit.
    fn request_quit(&mut self);

    /// How many turns the host takes from a quit nothing holds to its end.
    fn turns_to_quit(&self) -> usize;

    /// Whether the application has ended.
    fn has_ended(&self) -> bool;

    /// The window system tells the application of the session's end.
    fn end_session(&mut self, phase: SessionEndPhase) -> SessionEndAnswer;

    /// How many times the application let a session end it had held go on.
    fn session_end_releases(&self) -> usize;
}

/// Panic, naming each rule the applications of `host` break.
///
/// # Panics
///
/// When a rule fails.
pub fn assert_keeps_the_close_rules(host: &dyn CloseHost) {
    let mut broken = Vec::new();
    for (name, rule) in RULES {
        let mut first = flui_foundation::panic::FirstPanic::new();
        first.contain(|| rule(host));
        if let Some(payload) = first.into_payload() {
            broken.push(*name);
            flui_foundation::panic::discard_payload(payload);
        }
    }
    assert!(
        broken.is_empty(),
        "the host breaks {broken:?}: their panics are above"
    );
}

/// One rule, run against a host.
type Rule = fn(&dyn CloseHost);

/// Every rule by its name.
const RULES: &[(&str, Rule)] = &[
    (
        "a_held_close_is_carried_out_once_the_hold_is_released",
        a_held_close_is_carried_out_once_the_hold_is_released,
    ),
    (
        "a_decided_close_is_carried_out_past_the_hold",
        a_decided_close_is_carried_out_past_the_hold,
    ),
    (
        "a_window_says_whether_its_content_holds_work",
        a_window_says_whether_its_content_holds_work,
    ),
    (
        "each_window_holds_its_own_close",
        each_window_holds_its_own_close,
    ),
    (
        "a_guard_survives_its_contents_replacement",
        a_guard_survives_its_contents_replacement,
    ),
    (
        "every_due_close_is_carried_out_past_one_that_panics",
        every_due_close_is_carried_out_past_one_that_panics,
    ),
    (
        "a_quit_nothing_holds_closes_every_window",
        a_quit_nothing_holds_closes_every_window,
    ),
    (
        "a_quit_a_hold_refuses_waits_for_its_release",
        a_quit_a_hold_refuses_waits_for_its_release,
    ),
    (
        "a_quit_a_window_stays_open_for_is_cancelled",
        a_quit_a_window_stays_open_for_is_cancelled,
    ),
    (
        "a_quit_asks_the_handler_for_every_window_and_waits_for_each_record",
        a_quit_asks_the_handler_for_every_window_and_waits_for_each_record,
    ),
    (
        "a_close_asked_through_the_handle_is_the_owners_and_a_quit_still_asks",
        a_close_asked_through_the_handle_is_the_owners_and_a_quit_still_asks,
    ),
    (
        "a_close_asked_as_the_user_through_the_handle_is_the_users",
        a_close_asked_as_the_user_through_the_handle_is_the_users,
    ),
    (
        "a_close_handler_is_asked_after_the_guard_and_first_at_a_session_end",
        a_close_handler_is_asked_after_the_guard_and_first_at_a_session_end,
    ),
    (
        "a_session_end_asks_the_handler_before_the_guard_refuses",
        a_session_end_asks_the_handler_before_the_guard_refuses,
    ),
    (
        "a_cancelled_session_end_withdraws_only_its_own_record",
        a_cancelled_session_end_withdraws_only_its_own_record,
    ),
    (
        "a_session_end_query_reaches_the_subscribers_and_their_block_holds_it",
        a_session_end_query_reaches_the_subscribers_and_their_block_holds_it,
    ),
    (
        "a_session_end_closes_every_window_past_its_hold",
        a_session_end_closes_every_window_past_its_hold,
    ),
];

/// What a [`GuardedView`] view saw of its window's close.
#[derive(Clone, Default)]
struct CloseObservations {
    /// The guard the view acquired.
    guard: Rc<RefCell<Option<CloseGuard>>>,
    /// The holds the view took, kept beyond the view's own life.
    holds: Rc<RefCell<Vec<CloseHold>>>,
    /// How many times its window was told it is detached.
    detached: Rc<Cell<usize>>,
    /// The handle of the window the view is presented in.
    window: Rc<RefCell<Option<WindowHandle>>>,
}

impl CloseObservations {
    fn guard(&self) -> CloseGuard {
        self.guard
            .borrow()
            .clone()
            .expect("the view mounted with its window's guard")
    }

    /// The close recorded on the window's guard, which a refusal left.
    fn pending(&self) -> PendingClose {
        self.guard().pending().expect("the close is recorded")
    }

    /// The reason of the recorded close, `None` where none is.
    fn reason(&self) -> Option<CloseReason> {
        self.guard().pending().map(|pending| pending.reason())
    }

    fn release(&self) {
        let holds = std::mem::take(&mut *self.holds.borrow_mut());
        drop(holds);
    }
}

/// Acquires its window's close guard, takes a hold over the close when `hold`
/// is set, and counts the window's Detached deliveries.
#[derive(Clone, StatefulView)]
struct GuardedView {
    hold: bool,
    close_observations: CloseObservations,
}

struct GuardedState {
    _observation: LifecycleSubscription,
}

/// A root that holds its window's close, and what it saw.
fn holding() -> (BoxedView, CloseObservations) {
    guarded(true)
}

/// A root that lets its window close, and what it saw.
fn free() -> (BoxedView, CloseObservations) {
    guarded(false)
}

fn guarded(hold: bool) -> (BoxedView, CloseObservations) {
    let close_observations = CloseObservations::default();
    let root = GuardedView {
        hold,
        close_observations: close_observations.clone(),
    };
    (root.boxed(), close_observations)
}

impl StatefulView for GuardedView {
    type State = GuardedState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        let guard = ctx.close_guard().expect("a hosted window has a guard");
        if self.hold {
            self.close_observations
                .holds
                .borrow_mut()
                .push(guard.hold());
        }
        self.close_observations.guard.replace(Some(guard));
        self.close_observations.window.replace(ctx.window());
        let detached = Rc::clone(&self.close_observations.detached);
        GuardedState {
            _observation: observe(ctx, move |state| {
                if state == AppLifecycleState::Detached {
                    detached.set(detached.get() + 1);
                }
            }),
        }
    }
}

impl ViewState<GuardedView> for GuardedState {
    fn build(&self, _view: &GuardedView, _ctx: &dyn BuildContext) -> impl IntoView {
        flui_widgets::SizedBox::new(10.0, 10.0)
    }
}

/// Subscribe `observer` to the lifecycle of the window `ctx` is in.
fn observe(
    ctx: &dyn LifecycleContext,
    observer: impl Fn(AppLifecycleState) + 'static,
) -> LifecycleSubscription {
    let (_, observation) = ctx
        .lifecycle_handle()
        .expect("a hosted window has a lifecycle")
        .subscribe(observer)
        .expect("the window is open");
    observation
}

/// Panics as its window detaches, and counts that it did.
#[derive(Clone, Default, StatefulView)]
struct FailsAsItDetaches {
    failed: Rc<Cell<usize>>,
}

struct FailsAsItDetachesState {
    _observation: LifecycleSubscription,
}

impl StatefulView for FailsAsItDetaches {
    type State = FailsAsItDetachesState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        let failed = Rc::clone(&self.failed);
        FailsAsItDetachesState {
            _observation: observe(ctx, move |state| {
                if state == AppLifecycleState::Detached {
                    failed.set(failed.get() + 1);
                    panic!("an observer fails as its window detaches");
                }
            }),
        }
    }
}

impl ViewState<FailsAsItDetaches> for FailsAsItDetachesState {
    fn build(&self, _view: &FailsAsItDetaches, _ctx: &dyn BuildContext) -> impl IntoView {
        flui_widgets::SizedBox::new(10.0, 10.0)
    }
}

/// The application of [`two_held_windows`].
struct TwoHeld {
    app: Box<dyn ClosingApp>,
    first: CloseObservations,
    second: CloseObservations,
    /// How many times the first window's observer failed.
    failed: Rc<Cell<usize>>,
}

/// Run one turn in which no application code fails.
#[track_caller]
fn calm_turn(app: &mut dyn ClosingApp) {
    if let Some(payload) = app.turn() {
        std::panic::resume_unwind(payload);
    }
}

/// Two windows that hold their close, the first of them failing as it
/// detaches.
fn two_held_windows(host: &dyn CloseHost) -> TwoHeld {
    let (first_root, first) = holding();
    let (second_root, second) = holding();
    let fails = FailsAsItDetaches::default();
    let failed = Rc::clone(&fails.failed);
    let failing = flui_widgets::Column::new((first_root, fails)).boxed();
    let app = host.start(vec![failing, second_root], None);
    TwoHeld {
        app,
        first,
        second,
        failed,
    }
}

/// A close the guard holds is recorded, not carried out, and the turn after
/// the hold is released carries it out once.
fn a_held_close_is_carried_out_once_the_hold_is_released(host: &dyn CloseHost) {
    let (root, close_observations) = holding();
    let mut app = host.start(vec![root], None);

    app.press_close(0);
    assert_eq!(close_observations.reason(), Some(CloseReason::User));
    calm_turn(&mut *app);
    assert!(!app.is_closed(0), "a held close stays recorded");
    assert_eq!(
        close_observations.detached.get(),
        0,
        "a refused close tears nothing down"
    );

    close_observations.release();
    calm_turn(&mut *app);
    assert!(app.is_closed(0), "the released close is carried out");
    assert_eq!(close_observations.detached.get(), 1);
    calm_turn(&mut *app);
    assert_eq!(close_observations.detached.get(), 1, "and carried out once");
}

/// A close waiting for the user's decision stays open until the decision:
/// kept open, a later release closes nothing; closed without saving, the
/// turn closes the window past the hold.
fn a_decided_close_is_carried_out_past_the_hold(host: &dyn CloseHost) {
    let (root, close_observations) = free();
    let mut app = host.start(vec![root], None);
    let decision = close_observations.guard().require_decision();

    app.press_close(0);
    close_observations
        .pending()
        .stay_open()
        .expect("the recording is current");
    calm_turn(&mut *app);
    assert!(!app.is_closed(0), "kept open");

    app.press_close(0);
    close_observations
        .pending()
        .discard_and_close()
        .expect("the recording is current");
    calm_turn(&mut *app);
    assert!(app.is_closed(0), "closed past the hold");
    assert_eq!(close_observations.detached.get(), 1);
    drop(decision);
}

/// A window says that closing it would lose work while its content holds any,
/// each window for its own, a hold of the first build included, and stops
/// once the last hold is gone.
fn a_window_says_whether_its_content_holds_work(host: &dyn CloseHost) {
    let (held, held_seen) = holding();
    let (other, other_seen) = free();
    let mut app = host.start(vec![held, other], None);
    calm_turn(&mut *app);
    assert!(app.marks_unsaved_work(0), "held since its first build");
    assert!(!app.marks_unsaved_work(1));

    let decision = other_seen.guard().require_decision();
    let work = other_seen.guard().hold();
    held_seen.release();
    calm_turn(&mut *app);
    assert!(!app.marks_unsaved_work(0), "its hold is gone");
    assert!(app.marks_unsaved_work(1));

    drop(decision);
    calm_turn(&mut *app);
    assert!(app.marks_unsaved_work(1), "one hold is left");
    // Gone and back between two turns: the window hears nothing of it.
    drop(work);
    let work = other_seen.guard().hold();
    calm_turn(&mut *app);
    assert!(app.marks_unsaved_work(1));
    drop(work);
    calm_turn(&mut *app);
    assert!(!app.marks_unsaved_work(1));
}

/// Each window has a guard of its own: a hold in one window keeps that window
/// open and lets the other close.
fn each_window_holds_its_own_close(host: &dyn CloseHost) {
    let (held_root, held) = holding();
    let (free_root, free) = free();
    let mut app = host.start(vec![held_root, free_root], None);

    app.press_close(1);
    app.press_close(0);
    calm_turn(&mut *app);
    assert!(app.is_closed(1), "nothing holds the second window's close");
    assert_eq!(free.detached.get(), 1);
    assert!(!app.is_closed(0), "the hold refuses its own window's close");
    assert_eq!(held.detached.get(), 0);

    held.release();
    calm_turn(&mut *app);
    assert!(app.is_closed(0), "the released close is carried out");
}

/// Shows `first` until it is told to show `second`, each mounted anew.
#[derive(Clone, StatefulView)]
struct SwappingView {
    first: CloseObservations,
    second: CloseObservations,
    shows_second: Rc<Cell<bool>>,
    rebuild: Rc<RefCell<Option<RebuildHandle>>>,
}

struct SwappedState;

impl StatefulView for SwappingView {
    type State = SwappedState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        self.rebuild.replace(Some(ctx.rebuild_handle()));
        SwappedState
    }
}

impl ViewState<SwappingView> for SwappedState {
    fn build(&self, view: &SwappingView, _ctx: &dyn BuildContext) -> impl IntoView {
        if view.shows_second.get() {
            // Under another parent, so it takes no state from the first.
            flui_widgets::Center::new()
                .child(GuardedView {
                    hold: false,
                    close_observations: view.second.clone(),
                })
                .boxed()
        } else {
            GuardedView {
                hold: true,
                close_observations: view.first.clone(),
            }
            .boxed()
        }
    }
}

/// The guard belongs to the window, not to its content: a hold taken before
/// the content is replaced still refuses the close, and the new content finds
/// the same recorded close.
fn a_guard_survives_its_contents_replacement(host: &dyn CloseHost) {
    let root = SwappingView {
        first: CloseObservations::default(),
        second: CloseObservations::default(),
        shows_second: Rc::default(),
        rebuild: Rc::default(),
    };
    let mut app = host.start(vec![root.clone().boxed()], None);
    root.shows_second.set(true);
    root.rebuild
        .borrow()
        .as_ref()
        .expect("the root is mounted")
        .schedule(RebuildReason::StateChange);
    calm_turn(&mut *app);

    app.press_close(0);
    assert_eq!(
        root.second.reason(),
        Some(CloseReason::User),
        "the new content sees the close the old hold refused"
    );
    calm_turn(&mut *app);
    assert!(!app.is_closed(0));

    root.first.release();
    calm_turn(&mut *app);
    assert!(app.is_closed(0), "the released close is carried out");
    assert_eq!(root.second.detached.get(), 1);
}

/// Two closes released in one turn are both carried out though an observer of
/// the first window panics.
fn every_due_close_is_carried_out_past_one_that_panics(host: &dyn CloseHost) {
    let TwoHeld {
        mut app,
        first,
        second,
        failed,
    } = two_held_windows(host);
    app.press_close(0);
    app.press_close(1);
    first.release();
    second.release();
    // A host hands the failure on or reports it; the count shows it happened.
    if let Some(payload) = app.turn() {
        flui_foundation::panic::discard_payload(payload);
    }
    assert_eq!(failed.get(), 1, "the first window's observer failed");
    assert!(app.is_closed(0));
    assert!(
        app.is_closed(1),
        "the second close was carried out past the first one's panic"
    );
}

/// A quit no window holds closes every window and ends the application.
fn a_quit_nothing_holds_closes_every_window(host: &dyn CloseHost) {
    let ((first_root, first), (second_root, second)) = (free(), free());
    let mut app = host.start(vec![first_root, second_root], None);
    app.request_quit();
    assert!(!app.has_ended(), "the next turn asks the windows");
    for _ in 0..app.turns_to_quit() {
        calm_turn(&mut *app);
    }
    assert!(app.has_ended(), "nothing held the quit");
    assert_eq!((first.detached.get(), second.detached.get()), (1, 1));
}

/// A quit a window's hold refuses waits for the hold: the windows stay as they
/// were, and the turn after the last release closes them all.
fn a_quit_a_hold_refuses_waits_for_its_release(host: &dyn CloseHost) {
    let TwoHeld {
        mut app,
        first,
        second,
        failed,
    } = two_held_windows(host);
    app.request_quit();
    calm_turn(&mut *app);
    assert!(!app.is_closed(0) && !app.is_closed(1), "held");
    first.release();
    calm_turn(&mut *app);
    assert!(!app.has_ended(), "the second window still holds it");
    second.release();
    // A host hands the failure on or reports it; the count shows it happened.
    if let Some(payload) = app.turn() {
        flui_foundation::panic::discard_payload(payload);
    }
    assert_eq!(failed.get(), 1, "the first window's observer failed");
    assert!(app.has_ended(), "the released quit closed every window");
}

/// A quit a window decides to stay open for is cancelled: every window stays
/// as it was, and the hold's end later closes nothing.
fn a_quit_a_window_stays_open_for_is_cancelled(host: &dyn CloseHost) {
    let (root, close_observations) = free();
    let mut app = host.start(vec![root], None);
    let decision = close_observations.guard().require_decision();
    app.request_quit();
    calm_turn(&mut *app);
    close_observations
        .pending()
        .stay_open()
        .expect("the recording is current");
    calm_turn(&mut *app);
    drop(decision);
    calm_turn(&mut *app);
    assert!(!app.has_ended(), "the window stayed open: the quit is over");
    assert_eq!(close_observations.detached.get(), 0);
}

/// Each reason a close-request handler was asked for, in order.
type Asked = Rc<RefCell<Vec<CloseReason>>>;

/// A handler that keeps every window open, and what it was asked.
fn keeping_open() -> (CloseRequestHandler, Asked) {
    let asked = Asked::default();
    let log = Rc::clone(&asked);
    let handler = CloseRequestHandler::new(move |request| {
        log.borrow_mut().push(request.reason());
        CloseResponse::KeepOpen
    });
    (handler, asked)
}

/// A quit asks the handler for every window, not only up to the first refusal;
/// it waits for each window whose refusal recorded its close, and goes ahead
/// once both records are carried out, asking nobody again.
fn a_quit_asks_the_handler_for_every_window_and_waits_for_each_record(host: &dyn CloseHost) {
    let (handler, asked) = keeping_open();
    let ((first_root, first), (second_root, second)) = (free(), free());
    let mut app = host.start(vec![first_root, second_root], Some(handler));

    app.request_quit();
    calm_turn(&mut *app);
    assert_eq!(*asked.borrow(), [CloseReason::Program; 2]);
    for close_observations in [&first, &second] {
        assert!(!app.has_ended(), "a record is still waited on");
        close_observations
            .pending()
            .discard_and_close()
            .expect("the recording is current");
        calm_turn(&mut *app);
    }
    assert!(app.has_ended(), "both records carried out");
    assert_eq!(asked.borrow().len(), 2, "nobody is asked again");
}

/// A close a widget asks for through its window's handle is its owner's close:
/// refused by the handler or by a hold, it is recorded for
/// [`CloseReason::Owner`], and a quit asked after it still asks the window as
/// the program's close and waits on that record. Keeping the window open for
/// its owner leaves the quit waiting; carrying the quit's record out lets it go
/// ahead.
fn a_close_asked_through_the_handle_is_the_owners_and_a_quit_still_asks(host: &dyn CloseHost) {
    for held in [false, true] {
        let (handler, asked) = keeping_open();
        let (root, close_observations) = guarded(held);
        let mut app = host.start(vec![root], (!held).then_some(handler));

        let window = close_observations.window.borrow().clone();
        window
            .expect("a hosted window has a handle")
            .request_close()
            .expect("the window is open");
        calm_turn(&mut *app);
        assert!(!app.is_closed(0), "held={held}: the close was refused");
        assert_eq!(
            close_observations.reason(),
            Some(CloseReason::Owner),
            "held={held}"
        );

        app.request_quit();
        calm_turn(&mut *app);
        let expected: &[CloseReason] = if held {
            &[]
        } else {
            &[CloseReason::Owner, CloseReason::Program]
        };
        assert_eq!(*asked.borrow(), expected, "held={held}");
        assert!(!app.has_ended(), "held={held}: the quit waits");

        close_observations
            .pending()
            .stay_open()
            .expect("the recording is current");
        calm_turn(&mut *app);
        assert!(
            !app.has_ended() && !app.is_closed(0),
            "held={held}: staying open for the owner neither ends nor cancels the quit"
        );
        assert_eq!(
            close_observations.reason(),
            Some(CloseReason::Program),
            "held={held}: the quit's own record waits"
        );
        close_observations
            .pending()
            .discard_and_close()
            .expect("the recording is current");
        calm_turn(&mut *app);
        assert!(app.has_ended(), "held={held}: the quit went ahead");
    }
}

/// A close asked through the handle's `request_user_close`, as a control the
/// user pressed asks, is the user's; `request_close` is the owner's.
fn a_close_asked_as_the_user_through_the_handle_is_the_users(host: &dyn CloseHost) {
    for user in [true, false] {
        let (root, close_observations) = holding();
        let mut app = host.start(vec![root], None);
        let window = close_observations.window.borrow().clone();
        let window = window.expect("a hosted window has a handle");
        if user {
            window.request_user_close()
        } else {
            window.request_close()
        }
        .expect("the window is open");
        calm_turn(&mut *app);
        assert!(!app.is_closed(0), "user={user}: the hold refuses");
        let expected = if user {
            CloseReason::User
        } else {
            CloseReason::Owner
        };
        assert_eq!(close_observations.reason(), Some(expected), "user={user}");
    }
}

/// The handler is asked after the window's guard for the user's close, so a
/// hold answers without it, and first at the session's end, so its refusal
/// holds the session though the guard holds only work; the window that refused
/// lets the session go on once its close is carried out.
fn a_close_handler_is_asked_after_the_guard_and_first_at_a_session_end(host: &dyn CloseHost) {
    let (handler, asked) = keeping_open();
    let (root, close_observations) = holding();
    let mut app = host.start(vec![root], Some(handler));

    app.press_close(0);
    assert!(
        asked.borrow().is_empty(),
        "the guard's hold answers the user's close before the handler"
    );
    assert_eq!(
        app.end_session(SessionEndPhase::Query),
        SessionEndAnswer::Block,
        "the handler refuses the session end a hold for work does not"
    );
    assert_eq!(*asked.borrow(), [CloseReason::SessionEnd]);
    assert_eq!(app.session_end_releases(), 0, "the refusal holds it");

    close_observations.release();
    calm_turn(&mut *app);
    assert!(app.is_closed(0), "the released close is carried out");
    assert_eq!(
        app.session_end_releases(),
        1,
        "the window that refused lets the session go on"
    );
}

/// The handler hears the session's end before the guard is asked: with a decision
/// open, which answers the user's close without the handler, it is asked, lets the
/// session end, and the decision then refuses it.
fn a_session_end_asks_the_handler_before_the_guard_refuses(host: &dyn CloseHost) {
    let asked = Asked::default();
    let log = Rc::clone(&asked);
    let letting_close = CloseRequestHandler::new(move |request| {
        log.borrow_mut().push(request.reason());
        CloseResponse::Close
    });
    let (root, close_observations) = free();
    let mut app = host.start(vec![root], Some(letting_close));
    let _decision = close_observations.guard().require_decision();

    app.press_close(0);
    assert!(asked.borrow().is_empty(), "the decision answers the user");
    assert_eq!(
        app.end_session(SessionEndPhase::Query),
        SessionEndAnswer::Block,
        "the decision refuses the session end"
    );
    assert_eq!(*asked.borrow(), [CloseReason::SessionEnd]);
}

/// A session that ends past a close waiting for the user's decision: the query
/// is refused while the decision is open, its cancel withdraws only that
/// record, and the user's close stays.
fn a_cancelled_session_end_withdraws_only_its_own_record(host: &dyn CloseHost) {
    let (root, close_observations) = holding();
    let mut app = host.start(vec![root], None);
    let _decision = close_observations.guard().require_decision();

    app.press_close(0);
    assert_eq!(
        app.end_session(SessionEndPhase::Query),
        SessionEndAnswer::Block
    );
    let _ = app.end_session(SessionEndPhase::Cancelled);
    assert_eq!(
        close_observations.reason(),
        Some(CloseReason::User),
        "the user's close outlives the cancelled session end"
    );
}

/// Records the notices its window hears and keeps a block on every session end
/// it is told of.
#[derive(Clone, Default, StatefulView)]
struct HoldsSessionEnds {
    heard: Rc<RefCell<Vec<&'static str>>>,
    blocks: Rc<RefCell<Vec<SessionEndBlock>>>,
}

struct HoldsSessionEndsState {
    _notices: HostNoticeSubscription,
}

impl StatefulView for HoldsSessionEnds {
    type State = HoldsSessionEndsState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        let view = self.clone();
        let notices = ctx
            .lifecycle_handle()
            .expect("a hosted window has a lifecycle")
            .subscribe_notices(move |notice| match notice {
                flui_platform::HostNotice::SessionEnding(request) => {
                    view.heard.borrow_mut().push("ending");
                    view.blocks.borrow_mut().push(
                        request
                            .block("a draft is being saved")
                            .expect("the query is not answered yet"),
                    );
                }
                flui_platform::HostNotice::SessionEndCancelled => {
                    view.heard.borrow_mut().push("cancelled");
                }
                _ => {}
            })
            .expect("the window is open");
        HoldsSessionEndsState { _notices: notices }
    }
}

impl ViewState<HoldsSessionEnds> for HoldsSessionEndsState {
    fn build(&self, _view: &HoldsSessionEnds, _ctx: &dyn BuildContext) -> impl IntoView {
        flui_widgets::SizedBox::new(10.0, 10.0)
    }
}

/// A session-end query reaches the window's subscribers, a block one of them
/// takes holds the session until it is released, and a cancel is heard too.
fn a_session_end_query_reaches_the_subscribers_and_their_block_holds_it(host: &dyn CloseHost) {
    let view = HoldsSessionEnds::default();
    let mut app = host.start(vec![view.clone().boxed()], None);

    assert_eq!(
        app.end_session(SessionEndPhase::Query),
        SessionEndAnswer::Block
    );
    assert_eq!(app.session_end_releases(), 0);
    let blocks = std::mem::take(&mut *view.blocks.borrow_mut());
    drop(blocks);
    assert_eq!(
        app.session_end_releases(),
        1,
        "the last block's release lets the session go on"
    );
    let _ = app.end_session(SessionEndPhase::Cancelled);
    assert_eq!(*view.heard.borrow(), ["ending", "cancelled"]);
}

/// The session's end closes every window past its hold and ends the
/// application.
fn a_session_end_closes_every_window_past_its_hold(host: &dyn CloseHost) {
    let ((first_root, first), (second_root, second)) = (holding(), holding());
    let mut app = host.start(vec![first_root, second_root], None);
    assert_eq!(
        app.end_session(SessionEndPhase::Ending),
        SessionEndAnswer::Proceed,
        "nothing is in flight"
    );
    assert!(app.has_ended());
    assert_eq!((first.detached.get(), second.detached.get()), (1, 1));
}
