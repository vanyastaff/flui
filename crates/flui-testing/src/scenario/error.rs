//! [`TestError`]: why a [`Tester`](super::Tester) verb failed, with the [`Diagnosis`] an engineer
//! or an agent acts on without a rerun (ADR-0400 §2).

use std::fmt;
use std::panic::Location;
use std::time::Duration;

use flui_protocol::act::ActionabilityCheck;
use flui_protocol::audit::AuditReport;
use flui_protocol::client::CallError;
use flui_protocol::error::{ErrorCode, ErrorObject};
use flui_protocol::layout::LayoutReading;
use flui_protocol::locator::Locator;
use flui_protocol::report::CheckFailure;
use flui_protocol::session::Placement;
use flui_protocol::wait::{Condition, Observation, UnsettledCause, WaitEnd};
use flui_protocol::window::Environment;

use super::capture::StepCapture;
use super::report::Registration;
use super::window::WindowSpec;

/// The most bytes of a [`TestError::Misplaced`] that its gaps are listed in.
const MAX_LAYOUT_TEXT: usize = 2000;

/// Why a verb failed. Each carries the [`Diagnosis`] of the step that failed.
///
/// An error a `try_` verb returned is registered with its tester's report until it is dropped:
/// while one is alive, a tester that drops runs no end checks, since the error may be on its way
/// to the caller through `?`; an explicit [`Tester::finish`](super::Tester::finish) runs them
/// (ADR-0400 §7). It is therefore neither `Clone` nor `Send`.
#[derive(Debug)]
#[non_exhaustive]
pub enum TestError {
    /// Nothing matches the find.
    #[non_exhaustive]
    NotFound {
        /// What was looked for.
        find: Box<Locator>,
        /// The step.
        diagnosis: Box<Diagnosis>,
    },
    /// Nothing matches the find, and the semantics tree lifted away a generic or presentation
    /// node carrying an identifier the find (or one of its scopes) asked for (ADR-0240 §3).
    #[non_exhaustive]
    UnpublishedIdentifier {
        /// What was looked for.
        find: Box<Locator>,
        /// The identifier the semantics tree lifted away.
        identifier: String,
        /// The enclosing control whose name a group there would cut, when the lifted node sat
        /// inside one.
        control: Option<String>,
        /// The step.
        diagnosis: Box<Diagnosis>,
    },
    /// A trip to the background or back was asked of a window that plays no phone's window
    /// system (only Android and iOS outside a browser leave the screen this way).
    #[non_exhaustive]
    NotAPhone {
        /// The platform the window followed (`TargetPlatform::Unknown` when it named none).
        platform: flui_platform::TargetPlatform,
        /// The step.
        diagnosis: Box<Diagnosis>,
    },
    /// A trip to the background was asked while the application is already in the background.
    #[non_exhaustive]
    InBackground {
        /// The step.
        diagnosis: Box<Diagnosis>,
    },
    /// A return to the foreground was asked while the application is not in the background.
    #[non_exhaustive]
    InForeground {
        /// The step.
        diagnosis: Box<Diagnosis>,
    },
    /// The find requires one element and several match; every candidate is listed, and nothing
    /// was acted on.
    #[non_exhaustive]
    Ambiguous {
        /// What was looked for.
        find: Box<Locator>,
        /// How many elements match.
        matched: u32,
        /// The step; its candidates are the matches' outline lines.
        diagnosis: Box<Diagnosis>,
    },
    /// The element never became actionable within the act's timeout, and nothing was sent.
    #[non_exhaustive]
    NotActionable {
        /// What was acted on.
        find: Box<Locator>,
        /// The check that did not hold.
        check: Option<ActionabilityCheck>,
        /// What the hit-test reached instead.
        covered_by: Option<String>,
        /// The step.
        diagnosis: Box<Diagnosis>,
    },
    /// The element offers what it was asked for and did not do it: its action is off, or had nowhere left
    /// to go.
    #[non_exhaustive]
    Declined {
        /// What was acted on.
        find: Box<Locator>,
        /// The step.
        diagnosis: Box<Diagnosis>,
    },
    /// An expectation's condition did not hold within its limit, or the application went idle
    /// with it false.
    #[non_exhaustive]
    Unsatisfied {
        /// The condition the expectation lowered to.
        condition: Box<Condition>,
        /// How the wait ended: [`WaitEnd::Unsatisfied`] at the limit, [`WaitEnd::Idle`] when
        /// only the test could change the state.
        end: WaitEnd,
        /// What the application showed last.
        observation: Box<Observation>,
        /// The step; its causes are what kept the application busy.
        diagnosis: Box<Diagnosis>,
    },
    /// The application did not settle within the limit; every cause is named.
    #[non_exhaustive]
    NotSettled {
        /// How long the settle held out, on the connection's clock.
        limit: Duration,
        /// The step; its causes are what kept the application busy.
        diagnosis: Box<Diagnosis>,
    },
    /// The application, or the connection on its behalf, refused or failed the call.
    #[non_exhaustive]
    Agent {
        /// The protocol's error object.
        error: ErrorObject,
        /// The step.
        diagnosis: Box<Diagnosis>,
    },
    /// The window [`Tester::attach`](super::Tester::attach) was given is not the one its spec
    /// describes, and no step ran.
    #[non_exhaustive]
    WindowMismatch {
        /// The window the scenario is written for.
        spec: Box<WindowSpec>,
        /// The window the application has.
        placement: Box<Placement>,
        /// What it follows, read when the spec names a platform.
        environment: Option<Box<Environment>>,
        /// The step.
        diagnosis: Box<Diagnosis>,
    },
    /// The target cannot do what the step asked: a gesture an input lane does not send, a method
    /// the application does not serve. The error names the capability it lacks.
    #[non_exhaustive]
    NotSupported {
        /// The protocol's error object.
        error: ErrorObject,
        /// The step.
        diagnosis: Box<Diagnosis>,
    },
    /// An audit did not pass ([`Tester::audit`](super::Tester::audit)): an element breaks a rule,
    /// or a rule asked for did not run.
    #[non_exhaustive]
    AuditFailed {
        /// What the window answered: its findings, the rules that ran and the ones that did not.
        report: Box<AuditReport>,
        /// The step; its candidates are the findings.
        diagnosis: Box<Diagnosis>,
    },
    /// An element does not stand as the test expects
    /// ([`Tester::expect_centred`](super::Tester::expect_centred),
    /// [`Tester::expect_even_gaps`](super::Tester::expect_even_gaps)).
    #[non_exhaustive]
    Misplaced {
        /// The element.
        find: Box<Locator>,
        /// What was expected of it.
        expected: &'static str,
        /// Where it stands, and by whose doing.
        reading: Box<LayoutReading>,
        /// The step.
        diagnosis: Box<Diagnosis>,
    },
    /// A read in process starts at the render object that forms the element a find names, and
    /// none forms it: the element is a region a render object's semantics authored.
    #[non_exhaustive]
    NoRenderObject {
        /// What was read at.
        find: Box<Locator>,
        /// The step.
        diagnosis: Box<Diagnosis>,
    },
    /// A typed read of one render object found another number of render objects of its type,
    /// in the frame or at and under the element the find names.
    #[non_exhaustive]
    RenderObjectCount {
        /// The type read, as `std::any::type_name` spells it.
        render_type: &'static str,
        /// What was read at; `None` for a read of the whole frame.
        find: Option<Box<Locator>>,
        /// How many render objects of the type were found.
        found: usize,
        /// The step.
        diagnosis: Box<Diagnosis>,
    },
    /// The call's answer did not arrive. The tester is poisoned: its end checks nothing.
    #[non_exhaustive]
    Unanswered {
        /// Whether the call may have reached the application.
        may_have_run: bool,
        /// Whether the agent answered that it released the input the lease holds.
        released: bool,
        /// The step.
        diagnosis: Box<Diagnosis>,
    },
    /// The frame a reassemble computed whole parts from the settled frame it was compared with
    /// ([`Tester::recompute`](super::Tester::recompute), ADR-0406 §3): the incremental path kept
    /// a result past its input, or did not make a mark, at each blamed seam.
    #[non_exhaustive]
    Stale {
        /// The seams the two captures part at, each with its first line that differs: `ours` is
        /// the settled frame's, `theirs` the recomputed one's.
        divergences: Box<crate::seam::Divergences>,
        /// What became of the recomputed frame's capture, written beside the step's at
        /// `<step>.recomputed/` (ADR-0406 §2): `None` from
        /// [`Tester::try_recompute`](super::Tester::try_recompute), which writes none. The
        /// settled frame's is the diagnosis's.
        recomputed_capture: Option<StepCapture>,
        /// The step.
        diagnosis: Box<Diagnosis>,
    },
    /// A held frame is not its golden (`StillFrame::golden`, feature
    /// `golden`): it differs from its reference, could not be drawn, or the run requires goldens
    /// and could not verify it.
    #[non_exhaustive]
    Golden {
        /// What the hold found, with the images it wrote for a reader.
        reason: String,
        /// The step.
        diagnosis: Box<Diagnosis>,
    },
    /// A held frame's elements are not where the file has them, or there is no such file
    /// (`StillFrame::expect_layout`).
    #[non_exhaustive]
    Layout {
        /// What moved, or what is wrong with the file.
        reason: String,
        /// The step.
        diagnosis: Box<Diagnosis>,
    },
    /// The renderer the window was mounted with gave no image of a frame a recomputation compares
    /// ([`TestWindow::drawn_by`](super::TestWindow::drawn_by)).
    #[non_exhaustive]
    NotDrawn {
        /// What the renderer answered.
        reason: String,
        /// The step.
        diagnosis: Box<Diagnosis>,
    },
    /// A recomputation sent no reassemble: the window was hidden, so it would present no frame,
    /// or its UI runtime refused the request (its command inbox is full). Nothing was
    /// compared, and the tree is as it was.
    #[non_exhaustive]
    NotRecomputed {
        /// The step.
        diagnosis: Box<Diagnosis>,
    },
}

impl TestError {
    /// The error of a step whose call of the target failed with `error` and names no find.
    pub(super) fn of_call(error: CallError, diagnosis: Diagnosis) -> Self {
        let diagnosis = Box::new(diagnosis);
        match error {
            CallError::Unanswered {
                may_have_run,
                released,
            } => Self::Unanswered {
                may_have_run,
                released,
                diagnosis,
            },
            CallError::Failed(error) if error.code == ErrorCode::NotSupported => {
                Self::NotSupported { error, diagnosis }
            }
            CallError::Failed(error) => Self::Agent { error, diagnosis },
            other => Self::Agent {
                error: ErrorObject::new(ErrorCode::Platform, other.to_string()),
                diagnosis,
            },
        }
    }

    /// The diagnosis of the step that failed, to fill in before the error is raised.
    pub(crate) fn diagnosis_mut(&mut self) -> &mut Diagnosis {
        match self {
            Self::NotFound { diagnosis, .. }
            | Self::UnpublishedIdentifier { diagnosis, .. }
            | Self::NotAPhone { diagnosis, .. }
            | Self::InBackground { diagnosis }
            | Self::InForeground { diagnosis }
            | Self::Ambiguous { diagnosis, .. }
            | Self::NotActionable { diagnosis, .. }
            | Self::Declined { diagnosis, .. }
            | Self::Unsatisfied { diagnosis, .. }
            | Self::NotSettled { diagnosis, .. }
            | Self::Agent { diagnosis, .. }
            | Self::WindowMismatch { diagnosis, .. }
            | Self::NotSupported { diagnosis, .. }
            | Self::AuditFailed { diagnosis, .. }
            | Self::Misplaced { diagnosis, .. }
            | Self::NoRenderObject { diagnosis, .. }
            | Self::RenderObjectCount { diagnosis, .. }
            | Self::Unanswered { diagnosis, .. }
            | Self::Stale { diagnosis, .. }
            | Self::Golden { diagnosis, .. }
            | Self::Layout { diagnosis, .. }
            | Self::NotDrawn { diagnosis, .. }
            | Self::NotRecomputed { diagnosis } => diagnosis,
        }
    }

    /// The diagnosis of the step that failed.
    #[must_use]
    pub fn diagnosis(&self) -> &Diagnosis {
        match self {
            Self::NotFound { diagnosis, .. }
            | Self::UnpublishedIdentifier { diagnosis, .. }
            | Self::NotAPhone { diagnosis, .. }
            | Self::InBackground { diagnosis }
            | Self::InForeground { diagnosis }
            | Self::Ambiguous { diagnosis, .. }
            | Self::NotActionable { diagnosis, .. }
            | Self::Declined { diagnosis, .. }
            | Self::Unsatisfied { diagnosis, .. }
            | Self::NotSettled { diagnosis, .. }
            | Self::Agent { diagnosis, .. }
            | Self::WindowMismatch { diagnosis, .. }
            | Self::NotSupported { diagnosis, .. }
            | Self::AuditFailed { diagnosis, .. }
            | Self::Misplaced { diagnosis, .. }
            | Self::NoRenderObject { diagnosis, .. }
            | Self::RenderObjectCount { diagnosis, .. }
            | Self::Unanswered { diagnosis, .. }
            | Self::Stale { diagnosis, .. }
            | Self::Golden { diagnosis, .. }
            | Self::Layout { diagnosis, .. }
            | Self::NotDrawn { diagnosis, .. }
            | Self::NotRecomputed { diagnosis } => diagnosis,
        }
    }

    /// Panic at the caller with this error, kept as the report's first failure.
    #[track_caller]
    pub(crate) fn raise(self) -> ! {
        let message = self.to_string();
        if let Some(registration) = &self.diagnosis().registration {
            registration.raised(&message);
        }
        drop(self);
        panic!("{message}");
    }

    fn headline(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound { find, .. } => write!(f, "nothing matches {find}"),
            Self::UnpublishedIdentifier {
                find,
                identifier,
                control,
                ..
            } => write!(
                f,
                "nothing matches {find}: the identifier `{identifier}` sits on a generic or \
                 presentation node that the semantics tree lifts away. {}",
                unpublished_identifier_fix(control.as_deref())
            ),
            Self::NotAPhone { platform, .. } => write!(
                f,
                "the window is on {platform:?}, not Android or iOS: only a phone window that \
                 does not play the browser goes to the background"
            ),
            Self::InBackground { .. } => f.write_str(
                "the application is already in the background; bring it back with `foreground` \
                 first",
            ),
            Self::InForeground { .. } => f.write_str(
                "the application is not in the background; send it there with `background` first",
            ),
            Self::Ambiguous { find, matched, .. } => write!(
                f,
                "{matched} elements match {find}, which names one; narrow it, or pick one with \
                 `.all().first()`, `.nth(..)` or `.last()`"
            ),
            Self::Declined { find, .. } => {
                write!(f, "{find} offers it and did not do it when asked")
            }
            Self::NotActionable {
                find,
                check,
                covered_by,
                ..
            } => {
                write!(f, "{find} did not become actionable")?;
                if let Some(check) = check {
                    write!(f, ": not {}", check.name())?;
                }
                if let Some(by) = covered_by {
                    write!(f, ", the hit-test reaches {by}")?;
                }
                Ok(())
            }
            Self::Unsatisfied {
                condition,
                end,
                observation,
                ..
            } => {
                let ended = match end {
                    WaitEnd::Idle => "the application went idle with it false",
                    _ => "it did not hold within the limit",
                };
                write!(
                    f,
                    "expected {condition}: {ended}; {} element(s) matched",
                    observation.count
                )
            }
            Self::NotSettled { limit, .. } => {
                write!(f, "the application did not settle within {limit:?}")
            }
            Self::Agent { error, .. } => write!(f, "the window answered {error}"),
            Self::WindowMismatch {
                spec,
                placement,
                environment,
                ..
            } => {
                f.write_str("the scenario is written for another window")?;
                let differences = spec.differences(placement, environment.as_deref());
                for (index, difference) in differences.iter().enumerate() {
                    write!(f, "{} {difference}", if index == 0 { ":" } else { ";" })?;
                }
                Ok(())
            }
            Self::NotSupported { error, .. } => write!(f, "the target cannot do it: {error}"),
            Self::AuditFailed { report, .. } => {
                write!(
                    f,
                    "the audit answered {}: {} element(s) break a rule",
                    report.verdict.name(),
                    report.findings.len()
                )?;
                if report.truncated > 0 {
                    write!(f, " and {} more not listed", report.truncated)?;
                }
                for skipped in &report.text_scales_not_checked {
                    write!(
                        f,
                        "\nthe text scale {} was not judged: {}",
                        skipped.scale, skipped.reason
                    )?;
                }
                for skipped in &report.not_checked {
                    write!(
                        f,
                        "\n`{}` did not run: {}",
                        skipped.rule.name(),
                        skipped.reason
                    )?;
                }
                Ok(())
            }
            Self::Misplaced {
                find,
                expected,
                reading,
                ..
            } => write!(
                f,
                "{find} {expected}:\n{}",
                reading.lines(None, MAX_LAYOUT_TEXT).trim_end()
            ),
            Self::NoRenderObject { find, .. } => write!(
                f,
                "no render object forms the element {find} names: a read in process starts at one"
            ),
            Self::RenderObjectCount {
                render_type,
                find,
                found,
                ..
            } => {
                match find {
                    Some(find) => write!(f, "{found} `{render_type}` at or under {find}")?,
                    None => write!(f, "{found} `{render_type}` in the frame")?,
                }
                f.write_str(", where the read takes exactly one")
            }
            Self::Unanswered {
                may_have_run,
                released,
                ..
            } => write!(
                f,
                "the call had no answer ({}; {})",
                if *may_have_run {
                    "it may have run"
                } else {
                    "it did not run"
                },
                if *released {
                    "the agent released the input it held"
                } else {
                    "the agent did not answer that it released its input"
                }
            ),
            Self::Stale {
                divergences,
                recomputed_capture,
                ..
            } => {
                f.write_str("the frame computed whole parts from the settled frame")?;
                for parted in &divergences.blamed {
                    write!(f, "\n{parted}")?;
                }
                if let Some(capture) = recomputed_capture {
                    write!(f, "\nThe recomputed frame's capture: {capture}")?;
                }
                Ok(())
            }
            Self::Golden { reason, .. } | Self::Layout { reason, .. } => f.write_str(reason),
            Self::NotDrawn { reason, .. } => {
                write!(
                    f,
                    "the window's renderer gave no image to compare: {reason}"
                )
            }
            Self::NotRecomputed { .. } => f.write_str(
                "the window presented no frame for the reassemble, so nothing was recomputed",
            ),
        }
    }
}

impl fmt::Display for TestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.headline(f)?;
        write!(f, "\n{}", self.diagnosis())
    }
}

impl std::error::Error for TestError {}

/// A check a tester made is cannot-verify when its target lacks what the step needed, as a step through an
/// input lane the host cannot run is; any other error is the check failing.
impl CheckFailure for TestError {
    fn is_cannot_verify(&self) -> bool {
        matches!(self, Self::NotSupported { .. })
    }

    fn missing_capability(&self) -> Option<String> {
        let Self::NotSupported { error, .. } = self else {
            return None;
        };
        Some(
            error
                .capability
                .clone()
                .unwrap_or_else(|| "unnamed".to_owned()),
        )
    }
}

/// What a failed step was and what the window showed (ADR-0400 §2): the journal step and its
/// caller, the frame and the time, the nearest candidates, an outline excerpt, and for a wait the
/// causes that kept the application busy.
pub struct Diagnosis {
    /// The step's number in the tester's journal, from 1.
    pub step: u64,
    /// The verb.
    pub verb: &'static str,
    /// Where the test called it.
    pub caller: &'static Location<'static>,
    /// The frame the window last presented, when the connection knows it.
    pub frame: Option<u64>,
    /// The connection's clock.
    pub time: Duration,
    /// The elements nearest what was looked for, as outline lines.
    pub candidates: Vec<String>,
    /// The window's outline, cut to its first lines.
    pub outline: String,
    /// What kept the application from being idle, for a wait.
    pub unsettled: Vec<UnsettledCause>,
    /// The steps before this one, the latest last, each with its caller.
    pub journal: Vec<String>,
    /// What became of the capture of the step's frame (ADR-0406 §2): `None` until the step
    /// raises, since a `try_` form's error writes none.
    pub capture: Option<StepCapture>,
    pub(crate) registration: Option<Registration>,
}

impl fmt::Debug for Diagnosis {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Diagnosis")
            .field("step", &self.step)
            .field("verb", &self.verb)
            .field("caller", &self.caller)
            .field("frame", &self.frame)
            .field("time", &self.time)
            .field("candidates", &self.candidates)
            .field("outline", &self.outline)
            .field("unsettled", &self.unsettled)
            .field("journal", &self.journal)
            .field("capture", &self.capture)
            .finish_non_exhaustive()
    }
}

impl fmt::Display for Diagnosis {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "step {} `{}` at {}, frame {}, {:?} on the clock",
            self.step,
            self.verb,
            self.caller,
            self.frame
                .map_or_else(|| "unknown".to_owned(), |frame| frame.to_string()),
            self.time,
        )?;
        if !self.candidates.is_empty() {
            write!(f, "\nCandidates:")?;
            for candidate in &self.candidates {
                write!(f, "\n  {candidate}")?;
            }
        }
        if !self.unsettled.is_empty() {
            write!(f, "\nThe application was kept busy by:")?;
            for cause in &self.unsettled {
                write!(
                    f,
                    "\n  {:?}, cleared by {:?}",
                    cause.reason, cause.cleared_by
                )?;
                if let Some(window) = cause.window {
                    write!(f, " in {window}")?;
                }
                if let Some(due) = cause.due_in_ms {
                    write!(f, ", due in {due} ms")?;
                }
                if let Some(site) = &cause.site {
                    write!(f, ", asked for at {}:{}", site.file, site.line)?;
                }
            }
        }
        if !self.journal.is_empty() {
            write!(f, "\nThe steps before it:")?;
            for step in &self.journal {
                write!(f, "\n  {step}")?;
            }
        }
        if let Some(capture) = &self.capture {
            write!(f, "\nThe frame's capture: {capture}")?;
        }
        write!(f, "\nThe window shows:\n{}", self.outline)
    }
}

/// What [`TestError::UnpublishedIdentifier`] tells the author to do: give the identifier to the
/// control the node is lifted into, since a group there would cut the name the control's label
/// gives it, or else give the node a role.
fn unpublished_identifier_fix(control: Option<&str>) -> String {
    match control {
        Some(control) => format!(
            "Give the identifier to the control it is inside, `{control}`: a group there can \
             cut the name its label gives it."
        ),
        None => "Give that node a role other than generic or presentation, as \
                 `Semantics::new().container(true).role(SemanticsRole::Group).identifier(..)`."
            .to_owned(),
    }
}
