//! The audit of a window as its text grows, over a scripted connection: what it asks for, what it
//! judges, and that every return gives the window back what it emulated (ADR-0605 §3).

use std::any::Any;
use std::time::Duration;

use flui_protocol::audit::{
    AuditFinding, AuditParams, AuditReport, AuditRule, TextScaleChecked, TextScaleParams,
};
use flui_protocol::client::{
    ActionReport, CallError, ClockReading, Connection, EndChecks, audit_text_scale,
};
use flui_protocol::emulation::{EmulatedPreferences, EmulationParams, TextScale};
use flui_protocol::error::{ErrorCode, ErrorObject};
use flui_protocol::input::ActionSequence;
use flui_protocol::input_recording::Brightness;
use flui_protocol::method::{Method, WindowEnvironment, WindowMethod};
use flui_protocol::report::UnpassedCheck;
use flui_protocol::tree::{ElementId, ElementRef, WindowId};
use flui_protocol::verdict::Verdict;
use flui_protocol::wait::{Condition, WaitEnd, WaitOutcome};
use flui_protocol::window::Environment;

/// What an audit of a window finds at a scale.
type Audit = dyn Fn(TextScale, &AuditParams) -> AuditReport;

/// A [`Connection`] to a window that is audited at one text scale after another
/// (`audit_text_scale`): it takes the preferences it is given, lays its text out at their scale and
/// answers the findings its script has for that scale. It answers no other call.
///
/// # Panics
///
/// On a call the audit of a window at its scales does not make.
struct ScaledWindow {
    /// What the window emulates now.
    emulated: EmulatedPreferences,
    /// The scale of the window's last frame; `None` where its text is not sized by one factor.
    laid_out: Option<TextScale>,
    /// Whether the window draws no frame.
    is_hidden: bool,
    /// The scales the window comes to no rest at.
    restless: Vec<TextScale>,
    /// The call that fails, counted from 0, and with what.
    fails: Option<(usize, CallError)>,
    /// Whether the caller stopped waiting for the calls.
    is_withdrawn: bool,
    /// The name of each call made so far, `give back` before one that puts the window back.
    calls: Vec<String>,
    /// Each set the window was given.
    sets: Vec<EmulatedPreferences>,
    audit: Box<Audit>,
}

impl ScaledWindow {
    /// A shown window that emulates `emulated` and is found by an audit at a scale what `audit` says.
    fn new(
        emulated: EmulatedPreferences,
        audit: impl Fn(TextScale, &AuditParams) -> AuditReport + 'static,
    ) -> Self {
        Self {
            emulated,
            laid_out: Some(emulated.text_scale.unwrap_or(TextScale::ONE)),
            is_hidden: false,
            restless: Vec::new(),
            fails: None,
            is_withdrawn: false,
            calls: Vec::new(),
            sets: Vec::new(),
            audit: Box::new(audit),
        }
    }

    /// The window every call is of.
    fn id() -> WindowId {
        WindowId::nth(1).expect("nonzero")
    }

    /// Counts the call `name`, and fails it where the script says so.
    fn called(&mut self, name: &str) -> Result<(), CallError> {
        let number = self.calls.len();
        self.calls.push(name.to_owned());
        match &self.fails {
            Some((at, error)) if *at == number => Err(error.clone()),
            _ => Ok(()),
        }
    }

    fn environment(&self) -> Environment {
        let mut environment = Environment::new(Self::id(), Brightness::Light);
        environment.emulated = Some(self.emulated).filter(|emulated| !emulated.is_empty());
        environment
    }

    fn answer<M: WindowMethod>(&mut self, params: &M::Params) -> Box<dyn Any> {
        let params: &dyn Any = params;
        if let Some(EmulationParams { preferences, .. }) = params.downcast_ref() {
            self.emulated = *preferences;
            self.sets.push(*preferences);
            if !self.is_hidden && self.laid_out.is_some() {
                self.laid_out = Some(preferences.text_scale.unwrap_or(TextScale::ONE));
            }
            return Box::new(self.environment());
        }
        if let Some(asked) = params.downcast_ref::<AuditParams>() {
            let shown = self.laid_out.unwrap_or(TextScale::ONE);
            return Box::new((self.audit)(shown, asked).text_scale(self.laid_out));
        }
        assert_eq!(M::NAME, WindowEnvironment::NAME, "a call no audit makes");
        Box::new(self.environment())
    }
}

impl Connection for ScaledWindow {
    fn window(&mut self) -> Result<WindowId, CallError> {
        Ok(Self::id())
    }

    fn call<M: WindowMethod>(&mut self, params: M::Params) -> Result<M::Output, CallError> {
        self.called(M::NAME)?;
        let answer = self.answer::<M>(&params);
        Ok(*answer
            .downcast()
            .expect("BUG: each call is answered with its own output"))
    }

    fn give_back<M: WindowMethod>(&mut self, params: M::Params) -> Result<M::Output, CallError> {
        self.called(&format!("give back {}", M::NAME))?;
        let answer = self.answer::<M>(&params);
        Ok(*answer
            .downcast()
            .expect("BUG: each call is answered with its own output"))
    }

    fn wait(&mut self, condition: &Condition, limit: Duration) -> Result<WaitOutcome, CallError> {
        assert_eq!(
            *condition,
            Condition::Settled,
            "the audit waits for no other"
        );
        self.called(&format!("settled within {} ms", limit.as_millis()))?;
        let scale = self.emulated.text_scale;
        let is_restless = scale.is_some_and(|scale| self.restless.contains(&scale));
        let end = if is_restless {
            WaitEnd::Unsatisfied
        } else {
            WaitEnd::Satisfied
        };
        let mut outcome = WaitOutcome::default();
        outcome.end = end;
        Ok(outcome)
    }

    fn perform(&mut self, _: &ActionSequence) -> Result<ActionReport, CallError> {
        unreachable!("an audit performs no input")
    }

    fn now(&self) -> ClockReading {
        ClockReading::new(Duration::ZERO, true)
    }

    fn is_withdrawn(&self) -> bool {
        self.is_withdrawn
    }

    fn finish(&mut self, _: &EndChecks) -> Vec<UnpassedCheck> {
        Vec::new()
    }
}

fn scale(factor: f64) -> TextScale {
    TextScale::try_new(factor).expect("a scale of the test")
}

/// The finding that element `nth` is short of the room its text needs at `at`.
fn cut(nth: u32, at: TextScale) -> AuditFinding {
    AuditFinding::new(
        AuditRule::TextCut,
        ElementRef::new(ScaledWindow::id(), ElementId::nth(nth).expect("nonzero")),
        format!("the text needs {} px and has 20", 16.0 * at.get()),
    )
}

/// The finding [`cut`] answers, of a text made at `line` of one file.
fn cut_at_line(line: u32, nth: u32, at: TextScale) -> AuditFinding {
    let mut finding = cut(nth, at);
    let made = format!("the text \"Save\" made at src/cart.rs:{line} has no room: ");
    finding.detail.insert_str(0, &made);
    finding
}

/// A report of `findings` by the rules asked for.
fn found(asked: &AuditParams, findings: Vec<AuditFinding>) -> AuditReport {
    AuditReport::new(asked.rules.clone(), findings)
}

/// A window whose text is cut from the scale 1.5 up.
fn cut_from_one_and_a_half(emulated: EmulatedPreferences) -> ScaledWindow {
    ScaledWindow::new(emulated, |at, asked| {
        let findings = if at >= TextScale::ONE_AND_A_HALF {
            vec![cut(3, at)]
        } else {
            Vec::new()
        };
        found(asked, findings)
    })
}

fn sound(emulated: EmulatedPreferences) -> ScaledWindow {
    ScaledWindow::new(emulated, |_, asked| found(asked, Vec::new()))
}

/// Each scale's findings as `(element, scale)`.
fn told(report: &AuditReport) -> Vec<(ElementId, f64)> {
    (report.findings.iter())
        .map(|finding| {
            let scale = finding.text_scale.expect("this audit names a scale");
            (finding.node.element, scale.get())
        })
        .collect()
}

#[test]
fn a_scale_costs_three_calls() {
    let mut window = sound(EmulatedPreferences::new());
    let params = TextScaleParams::new(ScaledWindow::id());
    let report = audit_text_scale(&mut window, &params).expect("the audit answers");
    let each = [
        "emulation.set_preferences",
        "settled within 2000 ms",
        "audit.screen",
    ];
    let mut expected = vec!["window.environment"];
    expected.extend([each; 3].concat());
    expected.extend([
        "give back emulation.set_preferences",
        "settled within 2000 ms",
    ]);
    assert_eq!(window.calls, expected);
    assert_eq!(report.verdict, Verdict::Pass);
    assert_eq!(report.checked, AuditRule::LAYOUT);
    let judged: Vec<_> = (report.text_scales.iter())
        .map(
            |TextScaleChecked {
                 scale, findings, ..
             }| (scale.get(), *findings),
        )
        .collect();
    assert_eq!(judged, [(1.0, 0), (1.5, 0), (2.0, 0)]);
}

/// The window keeps its dark appearance through the audit and has its own scale again after it,
/// whichever call the audit ends at.
#[test]
fn the_audit_gives_back_the_set_it_found_on_every_exit() {
    let before = EmulatedPreferences::new()
        .brightness(Brightness::Dark)
        .text_scale(scale(1.3));
    let params = TextScaleParams::new(ScaledWindow::id());
    let failure = CallError::Failed(ErrorObject::new(ErrorCode::NotFound, "gone"));

    let mut passing = sound(before);
    let report = audit_text_scale(&mut passing, &params).expect("the audit answers");
    assert_eq!((report.verdict, passing.emulated), (Verdict::Pass, before));
    let mut failing = cut_from_one_and_a_half(before);
    let report = audit_text_scale(&mut failing, &params).expect("the audit answers");
    assert_eq!((report.verdict, failing.emulated), (Verdict::Fail, before));

    // 0 reads the window, 1 to 9 are the three scales, 10 gives the set back and 11 waits for the frame
    // of what it gave back.
    for at in 0..=11 {
        let mut window = cut_from_one_and_a_half(before);
        window.fails = Some((at, failure.clone()));
        let audited = audit_text_scale(&mut window, &params);
        assert_eq!(audited, Err(failure.clone()), "call {at}");
        if at != 10 {
            assert_eq!(window.emulated, before, "call {at}");
        }
        let given_back = window.calls.iter().rev().take(2).map(String::as_str);
        let expected: &[&str] = match at {
            0 => &["window.environment"],
            10 => &["give back emulation.set_preferences", "audit.screen"],
            _ => &[
                "settled within 2000 ms",
                "give back emulation.set_preferences",
            ],
        };
        assert_eq!(given_back.collect::<Vec<_>>(), expected, "call {at}");
    }
}

/// A window that comes to no rest after the audit has its scales' verdict all the same, and one whose
/// settling is bounded by the call is waited for no longer than a scale.
#[test]
fn a_window_restless_once_given_back_keeps_its_verdict() {
    let before = EmulatedPreferences::new().text_scale(scale(1.3));
    let mut window = sound(before);
    window.restless = vec![scale(1.3)];
    let params = TextScaleParams::new(ScaledWindow::id()).settle_ms(50);
    let report = audit_text_scale(&mut window, &params).expect("the audit answers");
    assert_eq!(report.verdict, Verdict::Pass);
    let last = window.calls.last().map(String::as_str);
    assert_eq!(last, Some("settled within 50 ms"));
    assert_eq!(params.holds_for(), Duration::from_millis(4 * 50));
}

/// What the last wait fails with is heard of nowhere else, so the audit answers it: an application that
/// went, and an answer that did not come, which had the held input released. One that did not come because
/// the caller stopped waiting is no failure of the audit.
#[test]
fn what_the_last_wait_fails_with_is_the_audits() {
    let gone = CallError::Failed(ErrorObject::new(ErrorCode::Gone, "the view broke"));
    let unanswered = CallError::Unanswered {
        may_have_run: false,
        released: true,
    };
    let params = TextScaleParams::new(ScaledWindow::id());
    for (error, is_withdrawn, is_told) in [
        (&gone, false, true),
        (&gone, true, true),
        (&unanswered, false, true),
        (&unanswered, true, false),
    ] {
        let mut window = sound(EmulatedPreferences::new());
        window.fails = Some((11, error.clone()));
        window.is_withdrawn = is_withdrawn;
        let audited = audit_text_scale(&mut window, &params);
        let case = format!("{error}, withdrawn: {is_withdrawn}");
        if is_told {
            assert_eq!(audited.as_ref(), Err(error), "{case}");
        } else {
            assert_eq!(audited.expect(&case).verdict, Verdict::Pass, "{case}");
        }
    }
}

/// Every scale is set over what the window emulated, not in its place.
#[test]
fn a_scale_is_set_over_the_other_preferences() {
    let dark = EmulatedPreferences::new().brightness(Brightness::Dark);
    let mut window = sound(dark);
    let params = TextScaleParams::new(ScaledWindow::id()).scales([TextScale::DOUBLE]);
    audit_text_scale(&mut window, &params).expect("the audit answers");
    assert_eq!(window.sets, [dark.text_scale(TextScale::DOUBLE), dark]);
}

/// A scale that was not laid out is never judged, and a report without all its scales never passes.
#[test]
fn a_scale_that_was_not_laid_out_keeps_the_report_from_a_pass() {
    let params = TextScaleParams::new(ScaledWindow::id());
    type Change = fn(&mut ScaledWindow);
    let table: [(&str, Change, &[f64], &str); 3] = [
        (
            "a hidden window draws none",
            |window| window.is_hidden = true,
            &[1.0],
            "is laid out at 1",
        ),
        (
            "one scale never comes to rest",
            |window| window.restless = vec![TextScale::ONE_AND_A_HALF],
            &[1.0, 2.0],
            "did not settle within 2s",
        ),
        (
            "the text is not sized by one factor",
            |window| window.laid_out = None,
            &[],
            "not sized by one factor",
        ),
    ];
    for (case, change, judged, reason) in table {
        let mut window = sound(EmulatedPreferences::new());
        change(&mut window);
        let report = audit_text_scale(&mut window, &params).expect("the audit answers");
        assert_eq!(report.verdict, Verdict::CannotVerify, "{case}");
        let ran: Vec<f64> = (report.text_scales.iter())
            .map(|checked| checked.scale.get())
            .collect();
        assert_eq!(ran, judged, "{case}");
        assert_eq!(report.text_scales_not_checked.len(), 3 - judged.len());
        for skipped in &report.text_scales_not_checked {
            assert!(skipped.reason.contains(reason), "{case}: {skipped:?}");
        }
        let unpassed = EndChecks::none().judge_audit(&report);
        assert!(!unpassed.is_empty(), "{case}: a check of it does not pass");
    }
}

/// A defect is told once, at the smallest scale that shows it, whatever its measures are at the
/// next; a second defect of the same element or another is told besides.
#[test]
fn a_defect_is_told_at_the_smallest_scale_that_shows_it() {
    type AtScale = fn(TextScale) -> Vec<AuditFinding>;
    type Told = &'static [(u32, f64)];
    let table: [(&str, AtScale, Told); 9] = [
        ("one element", |at| vec![cut(3, at)], &[(3, 1.0)]),
        (
            "another from 2 up",
            |at| {
                let mut findings = vec![cut(3, at)];
                if at >= TextScale::DOUBLE {
                    findings.push(cut(4, at));
                }
                findings
            },
            &[(3, 1.0), (4, 2.0)],
        ),
        (
            "a lazy list mounts its child anew at each scale",
            |at| vec![cut_at_line(7, if at > TextScale::ONE { 9 } else { 3 }, at)],
            &[(3, 1.0)],
        ),
        (
            "a box made elsewhere breaks the rule in the same words once the first has its room",
            |at| {
                let (line, nth) = if at > TextScale::ONE { (21, 9) } else { (7, 3) };
                vec![cut_at_line(line, nth, at)]
            },
            &[(3, 1.0), (9, 1.5)],
        ),
        (
            "one element holds both boxes",
            |at| vec![cut_at_line(if at > TextScale::ONE { 21 } else { 7 }, 3, at)],
            &[(3, 1.0), (3, 1.5)],
        ),
        (
            "nothing tells where the boxes are made",
            |at| vec![cut(if at > TextScale::ONE { 9 } else { 3 }, at)],
            &[(3, 1.0), (9, 1.5)],
        ),
        (
            "the text a box quotes says where it is made, and nothing else does",
            |at| {
                let mut finding = cut(if at > TextScale::ONE { 9 } else { 3 }, at);
                finding.detail.insert_str(0, "\"Cake made at home\": ");
                vec![finding]
            },
            &[(3, 1.0), (9, 1.5)],
        ),
        (
            "the element breaks the rule in another way at 2",
            |at| {
                let mut finding = cut(3, at);
                if at >= TextScale::DOUBLE {
                    finding.detail = "the text is cut at its end".to_owned();
                }
                vec![finding]
            },
            &[(3, 1.0), (3, 2.0)],
        ),
        (
            "the element breaks another rule at 2",
            |at| {
                let mut finding = cut(3, at);
                if at >= TextScale::DOUBLE {
                    finding.rule = AuditRule::ContentOverflow;
                }
                vec![finding]
            },
            &[(3, 1.0), (3, 2.0)],
        ),
    ];
    // Out of order and with a repeat: they are run from the smallest, each once.
    let params = TextScaleParams::new(ScaledWindow::id()).scales([2.0, 1.0, 1.5, 2.0].map(scale));
    for (case, audit, expected) in table {
        let mut window = ScaledWindow::new(EmulatedPreferences::new(), move |at, asked| {
            found(asked, audit(at))
        });
        let report = audit_text_scale(&mut window, &params).expect("the audit answers");
        let expected: Vec<_> = (expected.iter())
            .map(|(nth, at)| (ElementId::nth(*nth).expect("nonzero"), *at))
            .collect();
        assert_eq!(told(&report), expected, "{case}");
        assert_eq!(report.text_scales.len(), 3, "{case}");
    }
}

/// What a scale left out of its report, or a rule it could not run whole, stays in the merged one.
#[test]
fn what_one_scale_left_open_stays_open() {
    let mut window = ScaledWindow::new(EmulatedPreferences::new(), |at, asked| {
        let mut report = found(asked, Vec::new());
        if at == TextScale::DOUBLE {
            report.checked.retain(|rule| *rule != AuditRule::TextCut);
            report = report.not_checked(AuditRule::TextCut, "a paragraph is unread");
        }
        report
    });
    let params = TextScaleParams::new(ScaledWindow::id());
    let report = audit_text_scale(&mut window, &params).expect("the audit answers");
    assert_eq!(report.verdict, Verdict::CannotVerify);
    assert!(!report.checked.contains(&AuditRule::TextCut));
    let [open] = report.not_checked.as_slice() else {
        panic!("one rule is open: {:?}", report.not_checked);
    };
    assert_eq!(open.rule, AuditRule::TextCut);
    assert_eq!(open.reason, "at 2: a paragraph is unread");
}

/// A finding first told at a scale above one whose report is not whole may break its rule there too:
/// it names no smallest scale, and says at which one it was found and why that is not the smallest.
#[test]
fn a_finding_past_a_scale_left_open_claims_no_smallest_scale() {
    type Leaves = fn(&mut AuditReport);
    let table: [(&str, Leaves, u32); 2] = [
        ("findings left out", |report| report.truncated = 7, 7),
        (
            "the rule was not run whole",
            |report| {
                *report = (report.clone()).not_checked(AuditRule::TextCut, "a paragraph is unread");
            },
            0,
        ),
    ];
    let params = TextScaleParams::new(ScaledWindow::id());
    for (case, leaves, truncated) in table {
        let mut window = ScaledWindow::new(EmulatedPreferences::new(), move |at, asked| {
            let mut findings = vec![cut(3, at)];
            if at >= TextScale::ONE_AND_A_HALF {
                findings.push(cut(4, at));
            }
            let mut report = found(asked, findings);
            if at == TextScale::ONE {
                leaves(&mut report);
            }
            report
        });
        let report = audit_text_scale(&mut window, &params).expect("the audit answers");
        assert_eq!(report.truncated, truncated, "{case}");
        let [first, second] = report.findings.as_slice() else {
            panic!("{case}: two elements are cut: {:?}", report.findings);
        };
        assert_eq!(first.text_scale, Some(TextScale::ONE), "{case}");
        assert_eq!(second.text_scale, None, "{case}");
        let found_at = "found at the text scale 1.5, and a smaller one was not judged whole";
        assert!(second.detail.ends_with(found_at), "{case}: {second:?}");
    }

    // A scale that was not judged at all is as open.
    let mut window = cut_from_one_and_a_half(EmulatedPreferences::new());
    window.restless = vec![TextScale::ONE];
    let report = audit_text_scale(&mut window, &params).expect("the audit answers");
    let scales: Vec<_> = (report.findings.iter())
        .map(|told| told.text_scale)
        .collect();
    assert_eq!(scales, [None], "{report:?}");
}

#[test]
fn an_audit_of_too_many_scales_touches_nothing() {
    let mut window = sound(EmulatedPreferences::new());
    let scales = (0..=TextScaleParams::MAX_SCALES).map(|step| scale(1.0 + step as f64 / 10.0));
    let params = TextScaleParams::new(ScaledWindow::id()).scales(scales);
    let refused = audit_text_scale(&mut window, &params).expect_err("nine scales are refused");
    assert!(
        matches!(&refused, CallError::Failed(error) if error.code == ErrorCode::InvalidArgument),
        "{refused:?}"
    );
    assert_eq!(window.calls, Vec::<String>::new());
}
