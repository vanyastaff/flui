//! `emulation.set_preferences` (ADR-0605): what a driver sets for its window lies over what the
//! host reports and under the application's motion policy, reaches the root in the turn of the call,
//! and is gone with the lease, the host's latest report in its place.

use std::cell::RefCell;
use std::rc::Rc;

use flui_animation::{MotionOverride, MotionPolicy};
use flui_foundation::{MonotonicClock as _, PresentationAddress};
use flui_painting::{TextSizing, TextSizingKind};
use flui_platform::{Brightness, MotionPreference, SystemPreferences};
use flui_protocol::audit::AuditParams;
use flui_protocol::emulation::{EmulatedPreferences, EmulationParams, TextScale};
use flui_protocol::error::{ErrorCode, ErrorObject};
use flui_protocol::input_recording;
use flui_protocol::method::{self, WindowMethod};
use flui_protocol::native_recording::Motion;
use flui_protocol::record::{RecordParams, RecordStopParams};
use flui_protocol::session::{ClientRole, WindowParams};
use flui_protocol::window::{self, Environment};
use flui_runtime::owner::WindowObservation;
use flui_view::dev_agent::WindowLease;
use flui_view::environment::{MediaQuery, MediaQueryData};
use flui_view::prelude::*;
use flui_widgets::Text;

use crate::agent_rig::Rig;

/// What the media query said at each build of the page.
type Built = Rc<RefCell<Vec<MediaQueryData>>>;

/// A text that keeps what the media query said when it was built.
#[derive(Clone, StatelessView)]
struct Page {
    built: Built,
}

impl StatelessView for Page {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        self.built.borrow_mut().push(MediaQuery::of(ctx));
        Text::new("Invoices")
    }
}

/// A page in a window of its own, driven through its lease.
fn page() -> (Rig, Built) {
    let built = Built::default();
    let page = Page {
        built: Rc::clone(&built),
    };
    (Rig::showing(&page), built)
}

/// The answer `lease`'s call has at the next owner turn, which draws no frame.
fn asked<M: WindowMethod>(
    rig: &Rig,
    lease: &WindowLease,
    params: M::Params,
) -> Result<M::Output, ErrorObject> {
    let mut answer = lease.call::<M>(params).expect("the inbox has room");
    let _ = rig.runtime.drain_owner_inbox();
    answer.try_take().expect("the turn answers the call")
}

fn emulate(rig: &Rig, set: EmulatedPreferences) -> Result<Environment, ErrorObject> {
    let params = EmulationParams::new(rig.lease.window(), set);
    asked::<method::EmulationSetPreferences>(rig, &rig.lease, params)
}

fn environment(rig: &Rig, lease: &WindowLease) -> Environment {
    let params = WindowParams::new(lease.window());
    asked::<method::WindowEnvironment>(rig, lease, params).expect("the environment is read")
}

/// The scale the text of the window's last frame is laid out at.
fn laid_out(rig: &Rig) -> Option<f64> {
    let params = AuditParams::new(rig.lease.window());
    let report = asked::<method::AuditScreen>(rig, &rig.lease, params).expect("the audit answers");
    report.text_scale.map(TextScale::get)
}

/// A lease on `window` in `role`, delivered at one owner turn.
fn leased(rig: &Rig, role: ClientRole) -> WindowLease {
    let mut asked = rig.window.lease(role).expect("the inbox has room");
    let _ = rig.runtime.drain_owner_inbox();
    asked
        .try_take()
        .expect("the turn answers the lease")
        .expect("the lease is free")
}

/// Ends the driver's lease in one owner turn; the rig asks through an observer's from now on.
fn end_lease(rig: &mut Rig) {
    let watching = leased(rig, ClientRole::Observer);
    std::mem::replace(&mut rig.lease, watching).end();
    let _ = rig.runtime.drain_owner_inbox();
}

/// The host reports `observation` of the window.
fn observed(rig: &Rig, observation: WindowObservation) {
    let address = PresentationAddress {
        ui_runtime_id: rig.runtime.id(),
        presentation_id: rig.runtime.presentation_id(),
    };
    rig.runtime
        .apply_window_observation(address, observation, &|_| {});
}

fn reported(rig: &Rig, preferences: SystemPreferences) {
    rig.runtime.apply_system_preferences_for_test(preferences);
}

fn scaled(factor: f64) -> SystemPreferences {
    SystemPreferences::default()
        .with_text_scale(factor)
        .expect("a scale a system offers")
}

fn larger() -> EmulatedPreferences {
    EmulatedPreferences::new().text_scale(TextScale::DOUBLE)
}

/// The answer of the set is the window as its next frame is built, and it comes in the turn of the
/// call: the frame that follows builds the page in it and lays its text out at the scale. The lease
/// says it holds the set.
#[test]
fn an_emulated_scale_is_in_the_answer_and_the_next_frame() {
    let (mut rig, built) = page();
    let before = environment(&rig, &rig.lease);
    assert_eq!((before.emulated, laid_out(&rig)), (None, Some(1.0)));
    let builds = built.borrow().len();

    let set = larger()
        .brightness(input_recording::Brightness::Dark)
        .motion(Motion::Scaled(0.5))
        .high_contrast(true);
    let answer = emulate(&rig, set).expect("the set is taken");
    let mut expected = before.clone();
    expected.brightness = input_recording::Brightness::Dark;
    expected.high_contrast = Some(true);
    expected.text_scale = Some(2.0);
    expected.motion_preference = Some(Motion::Scaled(0.5));
    expected.text_sizing = window::TextSizing::Linear { factor: 2.0 };
    expected.emulated = Some(set);
    assert_eq!(answer, expected);
    assert_eq!(built.borrow().len(), builds, "no frame has run");
    assert_eq!(laid_out(&rig), Some(1.0), "the last frame is the old one");
    assert!(rig.runtime.needs_redraw(), "a frame is asked for");
    let mut holds = rig.lease.holds().expect("the inbox has room");
    let _ = rig.runtime.drain_owner_inbox();
    let holds = holds.try_take().expect("the turn answers").expect("holds");
    assert_eq!(holds.emulated, Some(set));

    rig.frame();
    let shown = built.borrow().last().cloned().expect("the page is built");
    assert_eq!(shown.text_sizing.kind(), TextSizingKind::Linear(2.0));
    assert_eq!(shown.platform_brightness, Brightness::Dark);
    assert!(shown.high_contrast);
    assert_eq!(laid_out(&rig), Some(2.0));
    assert_eq!(environment(&rig, &rig.lease), expected);

    // A set takes the place of the one before, whole.
    let calm = EmulatedPreferences::new().motion(Motion::Reduce);
    let answer = emulate(&rig, calm).expect("the set is taken");
    let mut expected = before.clone();
    expected.motion_preference = Some(Motion::Reduce);
    expected.motion = window::MotionPolicy::Reduce;
    expected.emulated = Some(calm);
    assert_eq!(answer, expected);
    rig.frame();
    let shown = built.borrow().last().cloned().expect("the page is built");
    assert_eq!(shown.motion, MotionPolicy::Reduce);
    assert_eq!(emulate(&rig, EmulatedPreferences::new()), Ok(before));
}

/// While a preference is emulated the host's report of it waits under the emulated one and its
/// other reports show; the end of the lease, or the empty set, shows the latest of them in its own
/// turn, not the one that stood at the set.
#[test]
fn the_window_reads_its_hosts_latest_report_once_its_lease_ends() {
    struct Case {
        set: EmulatedPreferences,
        /// What the host reports of the emulated preference during the emulation.
        report: fn(&Rig),
        /// The preference as the window answers it.
        read: fn(&Environment) -> String,
        emulated: &'static str,
        latest: &'static str,
    }
    let new = EmulatedPreferences::new;
    let cases = [
        Case {
            set: larger(),
            report: |rig| reported(rig, scaled(1.25)),
            read: |told| format!("{:?} {:?}", told.text_scale, told.text_sizing),
            emulated: "Some(2.0) Linear { factor: 2.0 }",
            latest: "Some(1.25) Linear { factor: 1.25 }",
        },
        Case {
            set: new().brightness(input_recording::Brightness::Light),
            report: |rig| observed(rig, WindowObservation::Brightness(Brightness::Dark)),
            read: |told| format!("{:?}", told.brightness),
            emulated: "Light",
            latest: "Dark",
        },
        Case {
            set: new().motion(Motion::NoPreference),
            report: |rig| {
                let calm = SystemPreferences::default().with_motion(MotionPreference::Reduce);
                reported(rig, calm);
            },
            read: |told| format!("{:?} {:?}", told.motion_preference, told.motion),
            emulated: "Some(NoPreference) Full",
            latest: "Some(Reduce) Reduce",
        },
        Case {
            set: new().high_contrast(false),
            report: |rig| {
                reported(rig, SystemPreferences::default().with_high_contrast(true));
            },
            read: |told| format!("{:?}", told.high_contrast),
            emulated: "Some(false)",
            latest: "Some(true)",
        },
    ];
    for case in cases {
        for by_the_lease in [false, true] {
            let (mut rig, built) = page();
            reported(&rig, scaled(1.1));
            rig.frame();
            let _ = emulate(&rig, case.set).expect("the set is taken");
            rig.frame();
            (case.report)(&rig);
            rig.frame();
            let during = environment(&rig, &rig.lease);
            assert_eq!((case.read)(&during), case.emulated);
            assert_eq!(during.emulated, Some(case.set));

            if by_the_lease {
                end_lease(&mut rig);
            } else {
                let _ = emulate(&rig, EmulatedPreferences::new()).expect("the empty set is taken");
            }
            let after = environment(&rig, &rig.lease);
            assert_eq!((case.read)(&after), case.latest);
            assert_eq!(after.emulated, None);
            let builds = built.borrow().len();
            assert!(rig.runtime.needs_redraw(), "a frame shows the end");
            rig.frame();
            assert!(built.borrow().len() > builds, "the page is built in it");
        }
    }
}

/// A report of another preference reaches the window during the emulation.
#[test]
fn a_report_of_another_preference_shows_during_an_emulation() {
    let (mut rig, built) = page();
    let _ = emulate(&rig, larger()).expect("the set is taken");
    reported(&rig, scaled(1.25).with_high_contrast(true));
    observed(&rig, WindowObservation::Brightness(Brightness::Dark));
    rig.frame();
    let shown = built.borrow().last().cloned().expect("the page is built");
    assert_eq!(shown.text_sizing.kind(), TextSizingKind::Linear(2.0));
    assert!(shown.high_contrast);
    assert_eq!(shown.platform_brightness, Brightness::Dark);
}

/// The application's motion policy is the last word: what it decided stands over what the driver
/// emulates, as it stands over what a real user prefers.
#[test]
fn an_applications_policy_stands_over_an_emulated_preference() {
    let (rig, _built) = page();
    rig.runtime.set_motion_override(MotionOverride::Full);
    let calm = EmulatedPreferences::new().motion(Motion::Reduce);
    let answer = emulate(&rig, calm).expect("the set is taken");
    assert_eq!(answer.motion_preference, Some(Motion::Reduce));
    assert_eq!(answer.motion, window::MotionPolicy::Full);
    rig.runtime
        .set_motion_override(MotionOverride::FollowSystem);
    let followed = environment(&rig, &rig.lease);
    assert_eq!(followed.motion, window::MotionPolicy::Reduce);
}

/// A source the host installs is its read of the user's setting, so an emulated scale stands over
/// it, whenever the source comes or goes; without one, the source sizes the text again.
#[test]
fn an_emulated_scale_stands_over_an_installed_source() {
    let linear = |factor| window::TextSizing::Linear { factor };
    let sizing = |rig: &Rig| environment(rig, &rig.lease).text_sizing;
    let (mut rig, _built) = page();
    let window = rig.runtime.presentation_id();
    reported(&rig, scaled(1.25));
    let (_, admission) = TextSizing::captured();
    let source = admission.source();
    let install = |rig: &Rig| {
        let source = source.clone();
        assert!(rig.runtime.install_captured_text_sizing_for(window, source));
    };
    let withdraw = |rig: &Rig| {
        assert!((rig.runtime).withdraw_captured_text_sizing_for(window, &source));
    };

    install(&rig);
    assert_eq!(sizing(&rig), window::TextSizing::Exact);
    let _ = emulate(&rig, larger()).expect("the set is taken");
    assert_eq!(sizing(&rig), linear(2.0), "set over a source");
    rig.frame();
    assert_eq!(laid_out(&rig), Some(2.0), "and laid out without it");
    withdraw(&rig);
    assert_eq!(sizing(&rig), linear(2.0), "withdrawn under it");
    install(&rig);
    assert_eq!(sizing(&rig), linear(2.0), "installed under it");
    // A host's report publishes the root again.
    reported(&rig, scaled(1.5));
    assert_eq!(sizing(&rig), linear(2.0));
    rig.frame();
    assert_eq!(laid_out(&rig), Some(2.0));
    let _ = emulate(&rig, EmulatedPreferences::new()).expect("the empty set is taken");
    assert_eq!(sizing(&rig), window::TextSizing::Exact, "the source again");

    let _ = emulate(&rig, larger()).expect("the set is taken");
    end_lease(&mut rig);
    assert_eq!(sizing(&rig), window::TextSizing::Exact);
    withdraw(&rig);
    assert_eq!(sizing(&rig), linear(1.5), "the host's report without it");
}

/// The set is committed and answered before the code it notifies runs: that code panics, once or at
/// each of its points, the answer is the whole new state, the hold stands and the end still takes it
/// back, whose own notification may panic too.
#[test]
fn a_panic_the_emulation_notifies_leaves_it_committed() {
    let (mut rig, built) = page();
    let host = environment(&rig, &rig.lease);
    let params = EmulationParams::new(rig.lease.window(), larger());
    let mut answer = rig
        .lease
        .call::<method::EmulationSetPreferences>(params)
        .expect("the inbox has room");
    assert_eq!(rig.failing_turn(), "wake 1", "the first failure is raised");
    let answer = answer.try_take().expect("the answer goes first");
    let answer = answer.expect("the set is taken");
    assert_eq!(answer.emulated, Some(larger()));
    assert_eq!(environment(&rig, &rig.lease), answer);
    rig.frame();
    let shown = built.borrow().last().cloned().expect("the page is built");
    assert_eq!(shown.text_sizing.kind(), TextSizingKind::Linear(2.0));

    let watching = leased(&rig, ClientRole::Observer);
    std::mem::replace(&mut rig.lease, watching).end();
    let _ = rig.failing_turn();
    assert_eq!(environment(&rig, &rig.lease), host);
    rig.frame();
    assert_eq!(laid_out(&rig), Some(1.0));
    let _next = leased(&rig, ClientRole::Driver);
}

/// A value the window cannot take refuses the set whole: the fields beside it are not written.
#[test]
fn a_refused_set_writes_nothing() {
    let (rig, _built) = page();
    let _ = emulate(&rig, larger()).expect("the set is taken");
    let before = environment(&rig, &rig.lease);
    for scale in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        let set = EmulatedPreferences::new()
            .high_contrast(true)
            .motion(Motion::Scaled(scale));
        let refused = emulate(&rig, set).expect_err("the scale is no motion preference");
        assert_eq!(refused.code, ErrorCode::InvalidArgument, "{scale}");
        assert_eq!(environment(&rig, &rig.lease), before, "{scale}");
    }
}

/// A recording of input tells no emulation, so the two exclude each other, whichever came first;
/// the empty set is always taken.
#[test]
fn a_recording_and_an_emulation_exclude_each_other() {
    let (rig, _built) = page();
    let window = rig.lease.window();
    let record = |rig: &Rig| {
        let params = RecordParams::input(Some(window));
        asked::<method::RecordingStart>(rig, &rig.lease, params)
    };
    let none = EmulatedPreferences::new();

    let _ = emulate(&rig, larger()).expect("the set is taken");
    let refused = record(&rig).expect_err("the window is emulated");
    assert_eq!(refused.code, ErrorCode::Busy);
    assert!(refused.message.contains("emulated"), "{refused:?}");
    let _ = emulate(&rig, none).expect("the empty set is taken");

    let recording = record(&rig).expect("nothing is emulated");
    let refused = emulate(&rig, larger()).expect_err("a recording runs");
    assert_eq!(refused.code, ErrorCode::Busy);
    assert!(refused.message.contains("recording"), "{refused:?}");
    assert_eq!(environment(&rig, &rig.lease).emulated, None);
    let _ = emulate(&rig, none).expect("the empty set is taken");
    let stop = RecordStopParams::new(window, recording.recording);
    let _ = asked::<method::RecordingStop>(&rig, &rig.lease, stop).expect("the recording stops");
    let _ = emulate(&rig, larger()).expect("the set is taken");
}

/// A recording whose reader keeps the client's calls beside it names the emulation there, so a set
/// is taken while it runs, and refused again once a recording of input alone runs beside it.
#[test]
fn a_recording_kept_beside_its_calls_stands_with_an_emulation() {
    let (rig, _built) = page();
    let params = RecordParams::input(Some(rig.lease.window()));
    let beside_calls = params.clone().beside_calls();
    let _ = asked::<method::RecordingStart>(&rig, &rig.lease, beside_calls).expect("it starts");
    let alone = asked::<method::RecordingStart>(&rig, &rig.lease, params).expect("it starts");
    let refused = emulate(&rig, larger()).expect_err("one of them has the rows alone");
    assert_eq!(refused.code, ErrorCode::Busy);
    let stop = RecordStopParams::new(alone.window, alone.recording);
    let _ = asked::<method::RecordingStop>(&rig, &rig.lease, stop).expect("the recording stops");
    let answer = emulate(&rig, larger()).expect("the other names the set among its calls");
    assert_eq!(answer.text_scale, Some(2.0));
}

/// The recording vouches for the calls of its own lease: an observer that keeps its calls beside
/// the rows never hears of the driver's set, which is refused while the observer records.
#[test]
fn an_observers_recording_beside_its_calls_refuses_the_drivers_set() {
    let (rig, _built) = page();
    let watching = leased(&rig, ClientRole::Observer);
    let params = RecordParams::input(Some(watching.window())).beside_calls();
    let own = asked::<method::RecordingStart>(&rig, &rig.lease, params.clone());
    let _ = own.expect("the driver records beside its calls");
    let theirs = asked::<method::RecordingStart>(&rig, &watching, params).expect("it starts");
    let refused = emulate(&rig, larger()).expect_err("the observer would not hear of the set");
    assert_eq!(refused.code, ErrorCode::Busy);
    let stop = RecordStopParams::new(theirs.window, theirs.recording);
    let _ = asked::<method::RecordingStop>(&rig, &watching, stop).expect("the recording stops");
    let answer = emulate(&rig, larger()).expect("the driver's own recording names the set");
    assert_eq!(answer.text_scale, Some(2.0));
}

/// A window nobody sees draws no frame: it answers the set, and its audit says that its layout is
/// still the one from before, until it is shown.
#[test]
fn a_hidden_window_tells_the_scale_it_was_laid_out_at() {
    let (mut rig, _built) = page();
    observed(&rig, WindowObservation::Visibility(false));
    let answer = emulate(&rig, larger()).expect("the set is taken");
    assert_eq!(answer.text_scale, Some(2.0));
    for _ in 0..3 {
        rig.frame();
    }
    assert_eq!(laid_out(&rig), Some(1.0));
    observed(&rig, WindowObservation::Visibility(true));
    rig.frame();
    assert_eq!(laid_out(&rig), Some(2.0));
}

/// An observer changes nothing of the window.
#[test]
fn an_observer_may_not_emulate() {
    let (rig, _built) = page();
    let watching = leased(&rig, ClientRole::Observer);
    let params = EmulationParams::new(watching.window(), larger());
    let refused = asked::<method::EmulationSetPreferences>(&rig, &watching, params);
    assert_eq!(
        refused.expect_err("only the driver sets").code,
        ErrorCode::NotDriver
    );
    assert_eq!(environment(&rig, &rig.lease).emulated, None);
}

/// A set under a source whose answer is held refuses the layout that waits for the answer. The
/// window is hidden, so no frame withdraws that layout: its retry is no deadline any more, and a
/// host that waits by the owner's turns is not woken again and again for it.
#[test]
fn a_set_leaves_no_deadline_of_the_layout_it_refuses() {
    let (mut rig, _built) = page();
    let (_, admission) = TextSizing::captured();
    let window = rig.runtime.presentation_id();
    assert!((rig.runtime).install_captured_text_sizing_for(window, admission.source()));
    rig.frame();
    let held = rig.runtime.take_text_sizing_frontiers();
    assert_eq!(held.len(), 1, "the layout waits for one source");
    observed(&rig, WindowObservation::Visibility(false));
    let retry = rig.runtime.owner_turn_due().expect("the answer is awaited");
    assert!(retry > rig.clock.now());

    let _ = emulate(&rig, larger()).expect("the set is taken");
    rig.clock.advance(std::time::Duration::from_secs(1));
    rig.runtime.pump_background();
    let due = rig.runtime.owner_turn_due();
    assert!(
        due.is_none_or(|due| due > rig.clock.now()),
        "a turn is due at once after the turn: {due:?}, retry {retry:?}"
    );
    drop(held);
}
