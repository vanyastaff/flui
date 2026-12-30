//! Activity results on the headless host (ADR-0154 §9): a widget's service
//! starts another application's activity, the test answers for it, and the
//! answer reaches the service at an owner turn under the Android host's rules.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use flui_platform::capability::{
    Activity, Capability, CapabilityRegistrar, CompletionSource, DataRefused,
    MAX_OPEN_REQUESTS_PER_CAPABILITY, ProviderContext, ResultCode, ResultKey, ResultOutcome,
    ResultRefused, ResultTicket,
};
use flui_platform::{Unsupported, UnsupportedReason};
use flui_testing::host::{HeadlessHost, HeadlessWindow, ScriptedActivity};

use crate::capability_seam::acquire_capability;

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
    let camera = acquire_capability_again(&mut host);
    let ticket = picker.pick().expect("admitted");
    assert_eq!(activity.taken(), 1);
    assert!(activity.key(0).matches("picker", "pick"));
    turn(&mut host);
    assert!(picker.codes().is_empty(), "nobody answered");

    activity.answer(0, ResultCode::Ok, true);
    assert!(picker.codes().is_empty(), "an answer waits for a turn");
    turn(&mut host);
    assert_eq!(picker.codes(), [Ok(ResultCode::Ok)]);
    assert_eq!(activity.intents_held(), 1);

    let mut answer = picker
        .heard
        .borrow_mut()
        .pop()
        .expect("heard")
        .expect("an answer");
    let data = answer.take_data().expect("it carried an Intent");
    assert_eq!(
        camera.activity.take_data(data, |_| ()),
        Err(DataRefused::OtherCapability),
        "a service reads the answers of its own requests"
    );
    drop(ticket);
    activity_reads_its_own(&activity, &mut host, &picker);
}

fn acquire_capability_again(host: &mut HeadlessHost) -> Service {
    let second = host.open_window(HeadlessWindow::new(10, 10));
    crate::capability_seam::acquire_capability_in::<Camera>(host, second).expect("provided")
}

fn activity_reads_its_own(activity: &ScriptedActivity, host: &mut HeadlessHost, picker: &Service) {
    let _ticket = picker.pick().expect("admitted");
    activity.answer(1, ResultCode::Ok, true);
    turn(host);
    let mut answer = picker
        .heard
        .borrow_mut()
        .pop()
        .expect("heard")
        .expect("an answer");
    let data = answer.take_data().expect("it carried an Intent");
    assert_eq!(picker.activity.take_data(data, |_| 7), Ok(7));
    assert_eq!(activity.intents_read(), 1);
    assert_eq!(activity.intents_held(), 0, "the host let it go");
}

/// A request whose ticket is let go ends as cancelled and frees its place, and
/// a service holds no more than its bound.
pub(crate) fn a_ticket_let_go_ends_its_request_and_frees_its_place() {
    let activity = ScriptedActivity::new();
    let mut host = host(&activity);
    let picker = acquire_capability::<Picker>(&mut host).expect("provided");
    let mut tickets: Vec<ResultTicket> = (0..MAX_OPEN_REQUESTS_PER_CAPABILITY)
        .map(|_| picker.pick().expect("within the bound"))
        .collect();
    assert_eq!(
        picker.pick().map(|_| ()),
        Err(ResultRefused::TooManyOpen),
        "one past the bound"
    );
    assert!(!activity.is_cancelled(0));
    drop(tickets.remove(0));
    assert!(activity.is_cancelled(0));
    turn(&mut host);
    assert_eq!(picker.codes(), [Err(ResultRefused::Cancelled)]);
    tickets.push(picker.pick().expect("its place is free"));
}

/// Android replaces the Activity while the started one is open, as it does
/// where the application's process dies behind it: the request ends, and the
/// answer reaches the service that reattaches in the next run, whether it
/// reattaches before the answer or after.
pub(crate) fn an_answer_that_outlives_its_activity_reaches_the_next_run() {
    for answered_first in [true, false] {
        let activity = ScriptedActivity::new();
        let mut first = host(&activity);
        let picker = acquire_capability::<Picker>(&mut first).expect("provided");
        let _ticket = picker.pick().expect("admitted");
        activity.finish();
        assert_eq!(
            picker.pick().map(|_| ()),
            Err(ResultRefused::ActivityEnded),
            "an Activity that ended starts nothing"
        );
        turn(&mut first);
        assert_eq!(picker.codes(), [Err(ResultRefused::ActivityEnded)]);
        drop(first);

        let mut next = host(&activity);
        let picker = acquire_capability::<Picker>(&mut next).expect("provided");
        if answered_first {
            activity.answer(0, ResultCode::Ok, false);
        }
        let _claim = picker.reattach().expect("one answer is still to come");
        assert_eq!(
            picker.reattach().map(|_| ()),
            Err(ResultRefused::NothingPending),
            "and only one"
        );
        if !answered_first {
            activity.answer(0, ResultCode::Ok, false);
        }
        turn(&mut next);
        assert_eq!(
            picker.codes(),
            [Ok(ResultCode::Ok)],
            "answered_first={answered_first}"
        );
        assert_eq!(activity.reattachments(), 2);
    }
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
        ],
    );
}
