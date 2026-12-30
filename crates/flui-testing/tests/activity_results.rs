//! Activity results on the headless host (ADR-0154 §9): a widget's service
//! starts another application's activity, the test answers for it, and the
//! answer reaches the service at an owner turn under the Android host's rules.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use flui_platform::capability::{
    Activity, Capability, CapabilityRegistrar, CompletionSource, DataRefused,
    MAX_OPEN_REQUESTS_PER_CAPABILITY, ProviderContext, ResultCode, ResultIntent, ResultKey,
    ResultOutcome, ResultRefused, ResultTicket,
};
use flui_platform::{Unsupported, UnsupportedReason};
use flui_testing::host::{
    HeadlessHost, HeadlessWindow, HeadlessWindowId, ScriptedActivity, ScriptedAnswer,
};

use flui_view::prelude::*;
use flui_view::{CloseReason, LifecycleContextExt};

use crate::capability_seam::{acquire_capability, acquire_capability_in};

const PICK: ResultKey = match ResultKey::try_new("pick") {
    Ok(key) => key,
    Err(_) => panic!("BUG: a printable key"),
};

enum Picker {}
enum Camera {}

impl Capability for Picker {
    type Handle = Service;
    const NAME: &'static str = "picker";
}

impl Capability for Camera {
    type Handle = Service;
    const NAME: &'static str = "camera";
}

/// A service over the Activity: what it asked for and what it heard.
#[derive(Clone)]
struct Service {
    activity: Activity,
    completions: CompletionSource,
    heard: Rc<RefCell<Vec<ResultOutcome>>>,
}

fn provide<C: Capability>(ctx: &ProviderContext<'_>) -> Result<Service, Unsupported> {
    Ok(Service {
        activity: ctx
            .activity()
            .ok_or(Unsupported::of::<C>(UnsupportedReason::NotOnThisPlatform))?,
        completions: ctx.completions().clone(),
        heard: Rc::default(),
    })
}

fn services(registrar: &mut CapabilityRegistrar) {
    registrar.provide::<Picker>(provide::<Picker>);
    registrar.provide::<Camera>(provide::<Camera>);
}

struct Services;

impl flui_platform::capability::Plugin for Services {
    fn register(&self, registrar: &mut CapabilityRegistrar) {
        services(registrar);
    }
}

impl Service {
    fn hear(&self, request: flui_platform::capability::ResultRequest) -> ResultTicket {
        let (ticket, completion) = request.into_parts();
        let heard = Rc::clone(&self.heard);
        completion.on_complete(move |outcome| {
            heard
                .borrow_mut()
                .push(outcome.unwrap_or(Err(ResultRefused::ActivityEnded)));
        });
        ticket
    }

    fn pick(&self) -> Result<ResultTicket, ResultRefused> {
        let request = self
            .activity
            .launch_for_result(&self.completions, PICK, |_| true)?;
        Ok(self.hear(request))
    }

    fn reattach(&self) -> Result<ResultTicket, ResultRefused> {
        let request = self.activity.reattach(&self.completions, PICK)?;
        Ok(self.hear(request))
    }

    /// The `Intent` the last answer heard carried, which is no longer heard.
    fn data(&self) -> ResultIntent {
        let last = self.heard.borrow_mut().pop().expect("heard");
        let data = last.expect("an answer").take_data();
        data.expect("it carried an Intent")
    }

    /// The codes of the answers heard, a refusal in place of the one it ended.
    fn codes(&self) -> Vec<Result<ResultCode, ResultRefused>> {
        self.heard
            .borrow()
            .iter()
            .map(|outcome| match outcome {
                Ok(answer) => Ok(answer.code()),
                Err(refused) => Err(*refused),
            })
            .collect()
    }
}

/// A host whose providers reach `activity`.
fn host(activity: &ScriptedActivity) -> HeadlessHost {
    HeadlessHost::with_plugin(
        HeadlessWindow::new(10, 10).with_activity(activity),
        &Services,
    )
}

fn turn(host: &mut HeadlessHost) {
    let _ = host.pump(Duration::ZERO);
}

/// The answer a test gives reaches the service at the next owner turn, once,
/// with its `Intent` to take; a host offered no Activity refuses the service.
pub(crate) fn an_answer_reaches_the_service_at_the_next_turn() {
    let mut without = HeadlessHost::with_plugin(HeadlessWindow::new(10, 10), &Services);
    assert!(
        acquire_capability::<Picker>(&mut without).is_err(),
        "no Activity unless the window offers one"
    );

    let activity = ScriptedActivity::new();
    let mut host = host(&activity);
    let picker = acquire_capability::<Picker>(&mut host).expect("provided");
    let second = host.open_window(HeadlessWindow::new(10, 10));
    let camera = acquire_capability_in::<Camera>(&mut host, second).expect("provided");
    let ticket = picker.pick().expect("admitted");
    assert_eq!(activity.taken(), 1);
    assert!(activity.key(0).matches("picker", "pick"));
    turn(&mut host);
    assert!(picker.codes().is_empty(), "nobody answered");

    activity.answer(0, ScriptedAnswer::with_intent(ResultCode::Ok));
    assert!(picker.codes().is_empty(), "an answer waits for a turn");
    turn(&mut host);
    assert_eq!(picker.codes(), [Ok(ResultCode::Ok)]);
    assert_eq!(activity.intents_held(), 1);

    let data = picker.data();
    assert_eq!(
        camera.activity.take_data(data, |_| ()),
        Err(DataRefused::OtherCapability),
        "a service reads the answers of its own requests"
    );
    drop(ticket);

    let _ticket = picker.pick().expect("admitted");
    activity.answer(1, ScriptedAnswer::with_intent(ResultCode::Ok));
    turn(&mut host);
    assert_eq!(picker.activity.take_data(picker.data(), |_| 7), Ok(7));
    assert_eq!(activity.intents_read(), 1);
    assert_eq!(activity.intents_held(), 0, "the host let it go");
}
/// A request whose ticket is let go ends as cancelled and frees its place. One
/// past the bound is accepted, as on Android, whose main thread refuses it
/// later: it starts nothing and ends so at a turn.
pub(crate) fn a_ticket_let_go_ends_its_request_and_frees_its_place() {
    let activity = ScriptedActivity::new();
    let mut host = host(&activity);
    let picker = acquire_capability::<Picker>(&mut host).expect("provided");
    let mut tickets: Vec<ResultTicket> = (0..MAX_OPEN_REQUESTS_PER_CAPABILITY)
        .map(|_| picker.pick().expect("within the bound"))
        .collect();
    let _past = picker.pick().expect("refused later");
    assert_eq!(activity.taken(), MAX_OPEN_REQUESTS_PER_CAPABILITY);
    assert!(picker.codes().is_empty(), "the refusal waits for a turn");
    turn(&mut host);
    assert_eq!(picker.codes(), [Err(ResultRefused::TooManyOpen)]);

    assert!(!activity.is_cancelled(0));
    drop(tickets.remove(0));
    assert!(activity.is_cancelled(0));
    turn(&mut host);
    assert_eq!(
        picker.codes(),
        [
            Err(ResultRefused::TooManyOpen),
            Err(ResultRefused::Cancelled)
        ]
    );
    tickets.push(picker.pick().expect("its place is free"));
    turn(&mut host);
    assert_eq!(activity.taken(), MAX_OPEN_REQUESTS_PER_CAPABILITY + 1);
    assert_eq!(picker.codes().len(), 2, "it waits for its answer");
}

/// How the run that asked ends before its answer.
#[derive(Debug, Clone, Copy)]
enum RunEnds {
    /// Android ends the Activity and the application still runs.
    ActivityEnds,
    /// The application quits.
    Quit,
    /// The host is dropped, as a process that dies.
    Dropped,
}

/// A request outlives its Activity however the run ends: the answer reaches
/// the service that reattaches in the next run, whether it reattaches before
/// the answer or after, and the ended run's service reaches neither.
pub(crate) fn an_answer_that_outlives_its_activity_reaches_the_next_run() {
    let cases = [RunEnds::ActivityEnds, RunEnds::Quit, RunEnds::Dropped]
        .into_iter()
        .flat_map(|ends| [true, false].map(|answered_first| (ends, answered_first)));
    for (ends, answered_first) in cases {
        let activity = ScriptedActivity::new();
        let mut first = host(&activity);
        let old = acquire_capability::<Picker>(&mut first).expect("provided");
        let ticket = old.pick().expect("admitted");
        match ends {
            RunEnds::ActivityEnds => {
                activity.finish();
                turn(&mut first);
                assert_eq!(old.codes(), [Err(ResultRefused::ActivityEnded)]);
            }
            RunEnds::Quit => {
                first.request_quit();
                turn(&mut first);
                assert!(first.is_retired());
            }
            RunEnds::Dropped => {}
        }
        drop(first);
        drop(ticket);
        assert!(
            !activity.is_cancelled(0),
            "{ends:?}: its Activity ended first"
        );

        let mut next = host(&activity);
        let picker = acquire_capability::<Picker>(&mut next).expect("provided");
        assert_eq!(
            old.pick().map(|_| ()),
            Err(ResultRefused::ActivityEnded),
            "{ends:?}: the ended Activity starts nothing"
        );
        assert_eq!(
            old.reattach().map(|_| ()),
            Err(ResultRefused::ActivityEnded),
            "{ends:?}: and hears nothing"
        );
        if answered_first {
            activity.answer(0, ResultCode::Ok);
        }
        let _claim = picker.reattach().expect("one answer is still to come");
        assert_eq!(
            picker.reattach().map(|_| ()),
            Err(ResultRefused::NothingPending),
            "{ends:?}: and only one"
        );
        if !answered_first {
            activity.answer(0, ResultCode::Ok);
        }
        turn(&mut next);
        assert_eq!(
            picker.codes(),
            [Ok(ResultCode::Ok)],
            "{ends:?}, answered_first={answered_first}"
        );
    }
}

/// Picks as it mounts and keeps the ticket while it is mounted.
#[derive(Clone, StatefulView)]
struct Picking;

struct PickingState {
    _ticket: ResultTicket,
}

impl StatefulView for Picking {
    type State = PickingState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        let picker = ctx.capability::<Picker>().expect("provided");
        PickingState {
            _ticket: picker.pick().expect("admitted"),
        }
    }
}

impl ViewState<Picking> for PickingState {
    fn build(&self, _view: &Picking, _ctx: &dyn BuildContext) -> impl IntoView {
        flui_widgets::SizedBox::new(10.0, 10.0)
    }
}

/// The Activity ends before the widget that holds the ticket goes, on every
/// way a run ends, so the request is not cancelled and the next run hears its
/// answer.
pub(crate) fn a_ticket_its_widget_holds_outlives_the_run() {
    use flui_platform::{SessionEndPhase, TargetPlatform};
    use flui_testing::scenario::{TestWindow, Tester, WindowSpec};

    /// Ends the run of a host whose first window picks and whose second is
    /// still open.
    type End = fn(HeadlessHost, HeadlessWindowId);
    let ends: [(&str, End); 4] = [
        ("each window closed", |mut host, second| {
            assert!(host.request_close(second, CloseReason::User));
            assert!(host.request_close(host.primary_window(), CloseReason::User));
        }),
        ("quit", |mut host, _| {
            host.request_quit();
            turn(&mut host);
            assert!(host.is_retired());
        }),
        ("session end", |mut host, _| {
            let _ = host.end_session(SessionEndPhase::Ending);
            assert!(host.is_retired());
        }),
        ("dropped", |host, _| drop(host)),
    ];
    for (name, end) in ends {
        let activity = ScriptedActivity::new();
        let window = HeadlessWindow::new(10, 10)
            .with_platform(TargetPlatform::Windows)
            .with_activity(&activity);
        let mut host = HeadlessHost::with_plugin(window, &Services);
        host.attach(&Picking).expect("the root attaches");
        let second =
            host.open_window(HeadlessWindow::new(10, 10).with_platform(TargetPlatform::Windows));
        host.attach_to(second, &flui_widgets::SizedBox::new(10.0, 10.0))
            .expect("the second root attaches");
        turn(&mut host);
        end(host, second);
        assert!(!activity.is_cancelled(0), "{name}");
        activity.answer(0, ResultCode::Ok);
    }

    let activity = ScriptedActivity::new();
    let window = TestWindow::new(WindowSpec::new(10, 10))
        .plugin(Services)
        .activity(&activity);
    Tester::mount_in(Picking, window).finish();
    assert!(!activity.is_cancelled(0), "a finished test's run");
    activity.answer(0, ResultCode::Ok);
}

/// The closure that fills an `Intent` is the provider's own code: an Activity
/// it ends starts nothing.
pub(crate) fn an_activity_that_ends_while_its_intent_is_made_starts_nothing() {
    let activity = ScriptedActivity::new();
    let mut host = host(&activity);
    let picker = acquire_capability::<Picker>(&mut host).expect("provided");
    let ending = activity.clone();
    let request = picker
        .activity
        .launch_for_result(&picker.completions, PICK, move |_| {
            ending.finish();
            true
        });
    assert_eq!(request.map(|_| ()), Err(ResultRefused::ActivityEnded));
    assert_eq!(activity.taken(), 0);
}

#[test]
fn activity_results() {
    crate::run_table(
        "activity_results",
        &[
            (
                "an_answer_reaches_the_service_at_the_next_turn",
                an_answer_reaches_the_service_at_the_next_turn as fn(),
            ),
            (
                "a_ticket_let_go_ends_its_request_and_frees_its_place",
                a_ticket_let_go_ends_its_request_and_frees_its_place,
            ),
            (
                "an_answer_that_outlives_its_activity_reaches_the_next_run",
                an_answer_that_outlives_its_activity_reaches_the_next_run,
            ),
            (
                "an_activity_that_ends_while_its_intent_is_made_starts_nothing",
                an_activity_that_ends_while_its_intent_is_made_starts_nothing,
            ),
            (
                "a_ticket_its_widget_holds_outlives_the_run",
                a_ticket_its_widget_holds_outlives_the_run,
            ),
        ],
    );
}
