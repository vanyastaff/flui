//! [`Tester`]: one test over a [`Connection`] (ADR-0400 §1).

use std::collections::VecDeque;
use std::panic::Location;
use std::time::Duration;

use flui_protocol::act::{
    ActOutcome, ActParams, ActionabilityCheck, ActionabilityParams, EffectKind,
};
use flui_protocol::arguments::{ArgumentValues, CommandCall};
use flui_protocol::audit::{AuditParams, AuditReport, AuditRule, TextScaleParams};
use flui_protocol::client::{CallError, Connection, EndChecks, audit_text_scale};
use flui_protocol::emulation::{EmulationParams, TextScale};
use flui_protocol::error::{ErrorCode, ErrorObject};
use flui_protocol::geometry::LogicalRect;
use flui_protocol::input::{
    ActionSequence, Direction, DragParams, GestureOptions, ImeAction, InputParams, InputSource,
    LongPressParams, PointerButton, PressKeysParams, ScrollIntoViewParams,
    ScrollUntilVisibleParams, SwipeParams, TapParams, TypeMode, TypeTextParams,
};
use flui_protocol::inspect::{InspectLevel, InspectParams, InspectReading};
use flui_protocol::layout::{ExplainParams, LayoutReading, RelativePlacement, Spacing};
use flui_protocol::locator::{LocateParams, Locator, Match, STRICT_CANDIDATES, resolve_strict};
use flui_protocol::method::{
    AuditScreen, ElementActionability, ElementDoubleTap, ElementDragTo, ElementFling,
    ElementLocate, ElementLongPress, ElementPerformAction, ElementPressKeys, ElementScrollIntoView,
    ElementScrollUntilVisible, ElementSwipe, ElementTap, ElementTypeText, EmulationSetPreferences,
    InputInject, InspectRenderTree, InspectWidgetTree, LayoutExplain, Method, WindowMethod,
    WindowSnapshot,
};
use flui_protocol::tree::{
    Node, ReadParams, TextLimit, Tree, TreeDiagnostic, WindowId, element_line, outline,
};
use flui_protocol::verdict::Verdict;
use flui_protocol::wait::{SettleScope, UnsettledCause, UnsettledReason, WaitEnd};
use flui_protocol::wire::{ActionName, Role};
use flui_view::IntoView;

use super::capture::{CaptureSite, OpenWindow, StepCapture};
use super::emulated::EmulatedSettings;
use super::error::{Diagnosis, TestError};
use super::find::{Find, Many, One, Quantity};
use super::headless::{Headless, ObservedWindow};
use super::matcher::Matcher;
use super::report::{Exit, Report, Running, TestReport, write_report};
use super::target::Target;
use super::window::TestWindow;
use crate::drop_ledger::DropLedger;
use flui_protocol::client::{FRAME, SETTLE_LIMIT, VirtualClock};

/// Outline lines a failure lists.
const SHOWN_LINES: usize = 15;

/// Candidates a failure to find lists.
const NEAREST: usize = 5;

/// Journal steps a failure lists, the latest last.
const JOURNAL_KEPT: usize = 32;

/// One test of an application over a connection (ADR-0400 §1).
///
/// Over a [`Connection`], its verbs find with a [`Find`], act
/// through the window's agent and expect with a [`Matcher`], so each is evaluated once, in the
/// application's runtime, on every connection. Every verb has a `try_` twin returning
/// [`TestError`]; the plain form panics at its caller. The tester keeps no copy of the
/// application's state: what is settled is the host's, the input held between steps is the
/// agent's (ADR-0400 §2), and the wait loop is the connection's. A tester over
/// [`Headless<UnobservedWindow>`](super::UnobservedWindow), which has no agent, pumps, settles and
/// freezes on its host's own list of causes, reads its frame, measures, and performs a gesture as
/// it was built ([`Tester::perform`]) as host input, refusing one that ends holding input, since no
/// agent keeps it.
///
/// ```
/// use flui_testing::scenario::{Tester, find, matcher::exists};
/// use flui_widgets::{Center, Text};
///
/// let mut t = Tester::mount(Center::new().child(Text::new("Hello")));
/// t.expect(&find::text("Hello"), exists());
/// ```
///
/// # The end of a test
///
/// The tester's report owns the first failure, the soft failures, whether a call may have run
/// and the errors its `try_` verbs returned that are still alive (ADR-0400 §7). [`finish`]
/// and `Drop` run the end checks when the report is not poisoned (no verb unwound, no call went
/// unanswered) and the thread is not unwinding, and `Drop` only when no returned error is alive
/// (it may be on its way to the caller through `?`; a test that calls `finish` says it is
/// done, an error it kept included): the application is
/// settled, its frame audited (a rule the test [says it breaks](Tester::expect_finding) has to find
/// something, any other nothing) and what it published for assistive technology held to its render
/// tree, its root unmounted, its driver lease released (on an unobserved
/// target, which has no agent, the end runs neither of the two nor a release), the tester's
/// [`ledger`](Tester::ledger) read, and what keeps the application busy after that (a timer, a
/// ticker or background work left behind) or a node the unmount left in the window's element,
/// render or semantics tree or in its retained scene fails the end. `finish` raises what did not
/// pass; `Drop` writes it to the test's output and raises nothing. Otherwise the end releases
/// and checks nothing, since the first failure is already on its way to the caller.
///
/// [`finish`]: Tester::finish
pub struct Tester<C: Target = Headless> {
    connection: C,
    window: WindowId,
    report: Report,
    journal: Journal,
    /// The rules the last frame breaks on purpose, and why ([`Tester::expect_finding`]).
    expected: Vec<(AuditRule, String)>,
    /// The options the next gesture takes ([`Tester::with`]).
    options: Option<GestureOptions>,
    /// Whether the end ran: [`Tester::finish`] or its twins.
    ended: bool,
    /// Where the captures of its steps are written (ADR-0406 §2).
    capture: CaptureSite,
}

impl<C: Target> std::fmt::Debug for Tester<C> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Tester")
            .field("window", &self.window)
            .field("steps", &self.journal.next)
            .finish_non_exhaustive()
    }
}

/// One step of a tester's journal.
#[derive(Clone, Copy)]
pub(crate) struct Step {
    number: u64,
    verb: &'static str,
    caller: &'static Location<'static>,
}

impl Step {
    /// The step's number in the journal, from 1.
    pub(crate) fn number(&self) -> u64 {
        self.number
    }
}

impl std::fmt::Display for Step {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} `{}` at {}", self.number, self.verb, self.caller)
    }
}

/// The steps a tester ran, the latest [`JOURNAL_KEPT`] of them, each with its caller.
///
/// A step is recorded as it is and written out only when a failure reads the journal, in storage
/// sized for [`JOURNAL_KEPT`] steps when the tester is made: beginning a step asks nothing of the
/// heap, so a [`Tester::measure`] window counts the application's allocations and none of the
/// tester's (ADR-0396 §1).
struct Journal {
    /// The latest steps, the oldest first; never more than [`JOURNAL_KEPT`].
    steps: VecDeque<Step>,
    next: u64,
}

impl Journal {
    fn new() -> Self {
        Self {
            steps: VecDeque::with_capacity(JOURNAL_KEPT),
            next: 0,
        }
    }

    fn begin(&mut self, verb: &'static str, caller: &'static Location<'static>) -> Step {
        self.next = self.next.saturating_add(1);
        if self.steps.len() == JOURNAL_KEPT {
            self.steps.pop_front();
        }
        let step = Step {
            number: self.next,
            verb,
            caller,
        };
        self.steps.push_back(step);
        step
    }

    /// The steps kept before `step`, the latest last, each written as its line.
    fn before(&self, step: &Step) -> Vec<String> {
        self.steps
            .iter()
            .filter(|kept| kept.number < step.number)
            .map(Step::to_string)
            .collect::<Vec<String>>()
    }
}

impl Tester<Headless<ObservedWindow>> {
    /// Mount `view` in an 800 by 600 window, as `run_app` mounts it: the window is handed to its
    /// agent and two frames are presented, so the first read finds a tree.
    ///
    /// # Panics
    ///
    /// When a first frame fails.
    #[track_caller]
    #[must_use]
    pub fn mount(view: impl IntoView) -> Self {
        Self::mount_in(view, TestWindow::default())
    }

    /// Mount `view` in `window`, as [`mount`](Self::mount) does.
    ///
    /// # Panics
    ///
    /// When a registration of `window` conflicts with another, or a first frame fails.
    #[track_caller]
    #[must_use]
    pub fn mount_in(view: impl IntoView, window: impl Into<TestWindow>) -> Self {
        let window = window.into();
        let connection = Headless::mount(view, &window);
        let id = connection.window_id();
        Self::over(connection, id)
    }
}

impl<S> Tester<Headless<S>>
where
    Headless<S>: Target,
{
    /// The ledger the end of the test reads: plant a [`DropSentinel`](crate::drop_ledger::DropSentinel)
    /// from it in each value the test hands the application, and the end fails while one is
    /// alive once the root is unmounted and what it held released.
    #[must_use]
    pub fn ledger(&self) -> &DropLedger {
        self.connection.ledger()
    }

    /// The render objects whose paint panicked in the test's frames since the last take, oldest
    /// first, each reported once per streak (ADR-0478 §5). A paint panic presents its frame, so
    /// the next verb, or the end of the test, raises one the test did not take: a test that
    /// expects it takes it here. Empty once the test has ended.
    pub fn take_paint_panics(&mut self) -> Vec<crate::host::PaintPanicSeen> {
        self.connection
            .host_mut()
            .map_or_else(|_| Vec::new(), crate::host::HeadlessHost::take_paint_panics)
    }

    /// The removed views and render objects whose destructors panicked since the last take,
    /// oldest first, the first of each window's turn (ADR-0541 §4). They run once the frame is
    /// out and fail none, so the next verb, or the end of the test, raises one the test did not
    /// take: a test that expects it takes it here. Empty once the test has ended.
    pub fn take_destructor_panics(&mut self) -> Vec<crate::host::DestructorPanicSeen> {
        self.connection.host_mut().map_or_else(
            |_| Vec::new(),
            crate::host::HeadlessHost::take_destructor_panics,
        )
    }
}

/// The chords as the protocol takes them.
fn owned(chords: &[&str]) -> Vec<String> {
    chords.iter().map(|chord| (*chord).to_owned()).collect()
}

impl<C: Target> Tester<C> {
    pub(super) fn over(connection: C, window: WindowId) -> Self {
        Self {
            connection,
            window,
            report: Report::default(),
            journal: Journal::new(),
            expected: Vec::new(),
            options: None,
            ended: false,
            capture: CaptureSite::of_mount(),
        }
    }

    /// Raise `error` at the caller, the capture of its step's frame written first and named in
    /// its diagnosis (ADR-0406 §2): the panicking form of every verb ends here, so the thread is
    /// not unwinding while the frame is read. The write runs contained, so the failure raised is
    /// `error` whatever the write does.
    #[track_caller]
    pub(crate) fn raise(&mut self, mut error: TestError) -> ! {
        let step = error.diagnosis().step;
        error.diagnosis_mut().capture = Some(self.write_capture(step));
        error.raise()
    }

    /// `result`'s value, or [`Self::raise`] with its error.
    #[track_caller]
    pub(crate) fn raised<T>(&mut self, result: Result<T, TestError>) -> T {
        match result {
            Ok(value) => value,
            Err(error) => self.raise(error),
        }
    }

    /// Close `step`, which returned `value`: with `FLUI_TEST_CAPTURE_EVERY` set, its capture is
    /// written, or held by the open [`measure`](Tester::measure) window for when it closes. Every
    /// verb's step that returns ends here, as every one that raises ends in [`Self::raise`].
    pub(crate) fn returned<T>(&mut self, step: &Step, value: T) -> T {
        if self.capture.every() && !self.capture.hold(step.number) {
            self.write_returned(step.number);
        }
        value
    }

    /// A measure window over the tester's steps, opened when a step that returns writes its
    /// capture and no window is open: see [`Tester::measure`].
    pub(crate) fn capture_window(&self) -> Option<OpenWindow> {
        self.capture.open_window()
    }

    /// Write the capture of `step`, which returned; a refusal or a panicked write is logged, since
    /// no diagnosis prints it. The log runs contained, as the write does: a subscriber is user
    /// code, and a step that returned does not unwind for its capture.
    pub(crate) fn write_returned(&mut self, step: u64) {
        let capture = self.write_capture(step);
        if let StepCapture::Refused { .. } | StepCapture::Panicked { .. } = capture {
            super::capture::log_contained(|| {
                tracing::warn!(step, %capture, "the capture of a step that returned");
            });
        }
    }

    /// Write the capture of the window's frame as the capture of `step`, through the
    /// connection's hook. Writing it runs no owner turn and no code of the application's, and a
    /// panic in it is the outcome [`StepCapture::Panicked`], so a raise that writes first
    /// commits the same failure as one that does not.
    pub(crate) fn write_capture(&mut self, step: u64) -> StepCapture {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.capture.write(&mut self.connection, step)
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = step;
            self.capture.refusal()
        }
    }

    /// The directory of `step`'s capture, `suffix` appended to its number, for a capture taken
    /// before the frame moved on (a parted recomputation's), or why the tester writes none.
    pub(crate) fn capture_directory(
        &self,
        step: u64,
        suffix: &str,
    ) -> Result<std::path::PathBuf, StepCapture> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.capture.directory(step, suffix)
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = (step, suffix);
            Err(self.capture.refusal())
        }
    }

    /// The connection, for what only its target has.
    #[must_use]
    pub fn connection(&self) -> &C {
        &self.connection
    }

    /// The connection, for what only its target has: a call the verbs do not make, an
    /// [`ActionSequence`] performed as it is.
    ///
    /// What the call does to the window is no step's, so a [`Tester::measure`] window
    /// lets go of the step it held: the frame at its close may be this call's.
    pub fn connection_mut(&mut self) -> &mut C {
        self.capture.began();
        &mut self.connection
    }

    /// Mark the tester as ended so `Drop` skips end checks (used by [`Tester::kill`]).
    pub(crate) fn mark_ended(&mut self) {
        self.ended = true;
    }

    /// The connection, to a step that has begun: it has let go of any step a window held.
    pub(crate) fn connection_of_step(&mut self) -> &mut C {
        &mut self.connection
    }

    /// The window the tester drives.
    #[must_use]
    pub fn window(&self) -> WindowId {
        self.window
    }

    /// Begin a step of the journal; an open [`measure`](Tester::measure) window lets go of the
    /// step it held, whose frame this step may move on.
    fn step(&mut self, verb: &'static str, caller: &'static Location<'static>) -> Step {
        self.capture.began();
        self.journal.begin(verb, caller)
    }

    /// The number of the latest step the journal began; 0 before the first.
    pub(crate) fn journal_step(&self) -> u64 {
        self.journal.next
    }

    /// A step of the journal, and the guard that poisons the report should it unwind: what
    /// every read of the tester's target begins with.
    pub(crate) fn begin(
        &mut self,
        verb: &'static str,
        caller: &'static Location<'static>,
    ) -> (Step, Running) {
        let step = self.step(verb, caller);
        let running = self.report.guard(step.verb, step.caller);
        (step, running)
    }

    /// The step's error for a call of the target that failed and names no find: an unanswered
    /// call poisons the tester.
    pub(super) fn failed(&mut self, step: &Step, error: CallError) -> TestError {
        if let CallError::Unanswered { may_have_run, .. } = error {
            self.report.unanswered(step.verb, may_have_run);
        }
        let diagnosis = self.diagnosis(step, Vec::new(), Vec::new());
        TestError::of_call(error, diagnosis)
    }
}

impl<C: Connection> Tester<C> {
    /// The protocol's options for the next act only: `force`, which skips every
    /// actionability check but `attached`, the act's timeout, the input path. A semantics action or a
    /// command takes the timeout alone.
    pub fn with(&mut self, options: GestureOptions) -> &mut Self {
        self.options = Some(options);
        self
    }

    fn take_options(&mut self) -> GestureOptions {
        self.options.take().unwrap_or_default()
    }

    /// `params` with the timeout the next act was given: a semantics action takes no other option.
    fn waited_for(&mut self, mut params: ActParams) -> ActParams {
        params.timeout_ms = self.take_options().timeout_ms;
        params
    }

    // --- Reading ----------------------------------------------------------

    /// The one element `find` names, as the semantics tree publishes it. A read is a turn with
    /// no frame: it reads the frame the window last presented.
    ///
    /// # Panics
    ///
    /// As [`Self::try_read`] fails.
    #[track_caller]
    #[must_use]
    pub fn read(&mut self, find: &Find<One>) -> Node {
        let result = self.try_read(find);
        self.raised(result)
    }

    /// The one element `find` names.
    ///
    /// # Errors
    ///
    /// [`TestError::NotFound`] or [`TestError::Ambiguous`] unless exactly one element matches
    /// (or the find picks one); [`TestError::Agent`] when the window cannot answer.
    #[track_caller]
    pub fn try_read(&mut self, find: &Find<One>) -> Result<Node, TestError> {
        let step = self.step("read", Location::caller());
        let _running = self.report.guard(step.verb, step.caller);
        let node = self.resolve(&step, find)?.node;
        Ok(self.returned(&step, node))
    }

    /// Every element `find` matches now, in tree order.
    ///
    /// # Panics
    ///
    /// As [`Self::try_find_all`] fails.
    #[track_caller]
    #[must_use]
    pub fn find_all(&mut self, find: &Find<Many>) -> Vec<Match> {
        let result = self.try_find_all(find);
        self.raised(result)
    }

    /// Every element `find` matches now, in tree order.
    ///
    /// # Errors
    ///
    /// [`TestError::Agent`] when the window cannot answer.
    #[track_caller]
    pub fn try_find_all(&mut self, find: &Find<Many>) -> Result<Vec<Match>, TestError> {
        let step = self.step("find_all", Location::caller());
        let _running = self.report.guard(step.verb, step.caller);
        let matches = self.locate(&step, find.locator(), None)?.matches;
        Ok(self.returned(&step, matches))
    }

    /// Whether any element `find` matches is visible now: inside the window and every clipping
    /// ancestor, read without waiting or advancing the clock.
    ///
    /// # Panics
    ///
    /// As [`Self::try_is_visible`] fails.
    #[track_caller]
    #[must_use]
    pub fn is_visible<Q: Quantity>(&mut self, find: &Find<Q>) -> bool {
        let result = self.try_is_visible(find);
        self.raised(result)
    }

    /// Whether any element `find` matches is visible now, read without waiting or advancing the
    /// clock.
    ///
    /// # Errors
    ///
    /// [`TestError::Agent`] when the window cannot answer.
    #[track_caller]
    pub fn try_is_visible<Q: Quantity>(&mut self, find: &Find<Q>) -> Result<bool, TestError> {
        let step = self.step("is_visible", Location::caller());
        let _running = self.report.guard(step.verb, step.caller);
        let matches = self.locate(&step, find.locator(), None)?.matches;
        for matched in &matches {
            let facts = self
                .connection
                .call::<ElementActionability>(ActionabilityParams::new(matched.element))
                .map_err(|error| self.call_error(&step, Some(find.locator()), error))?;
            if facts.visible {
                return Ok(self.returned(&step, true));
            }
        }
        Ok(self.returned(&step, false))
    }

    /// The bounds of the one element `find` names, in the window's logical pixels.
    ///
    /// # Panics
    ///
    /// As [`Self::try_rect`] fails.
    #[track_caller]
    #[must_use]
    pub fn rect(&mut self, find: &Find<One>) -> LogicalRect {
        let result = self.try_rect(find);
        self.raised(result)
    }

    /// The bounds of the one element `find` names.
    ///
    /// # Errors
    ///
    /// As [`Self::try_read`], and [`TestError::NotActionable`] (`visible`) for an element with
    /// no bounds.
    #[track_caller]
    pub fn try_rect(&mut self, find: &Find<One>) -> Result<LogicalRect, TestError> {
        let step = self.step("rect", Location::caller());
        let _running = self.report.guard(step.verb, step.caller);
        let found = self.resolve(&step, find)?;
        let facts = self
            .connection
            .call::<ElementActionability>(ActionabilityParams::new(found.element))
            .map_err(|error| self.call_error(&step, Some(find.locator()), error))?;
        match facts.rect {
            Some(rect) => Ok(self.returned(&step, rect)),
            None => Err(TestError::NotActionable {
                find: Box::new(find.locator().clone()),
                check: Some(ActionabilityCheck::Visible),
                covered_by: None,
                diagnosis: Box::new(self.diagnosis(&step, Vec::new(), Vec::new())),
            }),
        }
    }

    /// Where the one element `find` names stands and by whose doing: how far its content is off the
    /// centre of the box drawn around it, the gaps between it and its neighbours, and which padding,
    /// alignment or spacing made each. [`Self::explain_against`] asks about another element.
    ///
    /// ```
    /// # use flui_testing::scenario::{Tester, find};
    /// # use flui_painting::styling::Color;
    /// # use flui_widgets::{Center, ColoredBox, Padding, RawButton, Text};
    /// let face = Padding::only(16.0, 0.0, 4.0, 0.0).child(Text::new("Save"));
    /// let face = ColoredBox::new(Color::rgb(0, 0, 80)).child(face);
    /// let button = RawButton::new(face).on_pressed(|_| {});
    /// let mut t = Tester::mount(Center::new().child(button));
    /// let label = t.explain(&find::button("Save")).placed.expect("a label is drawn");
    /// assert_eq!(label.right, 6.0);
    /// assert_eq!(label.shifts[0].by.kind, "RenderPadding");
    /// ```
    ///
    /// # Panics
    ///
    /// As [`Self::try_explain`] fails.
    #[track_caller]
    #[must_use]
    pub fn explain(&mut self, find: &Find<One>) -> LayoutReading {
        let result = self.try_explain(find);
        self.raised(result)
    }

    /// Where the one element `find` names stands and by whose doing.
    ///
    /// # Errors
    ///
    /// As [`Self::try_read`], and [`TestError::NotActionable`] for an element the last frame does not
    /// show.
    #[track_caller]
    pub fn try_explain(&mut self, find: &Find<One>) -> Result<LayoutReading, TestError> {
        let (step, _running) = self.begin("explain", Location::caller());
        self.explained(&step, find, None)
    }

    /// Expect the content of the one element `find` names in the centre of the box drawn around it, as the
    /// frame shows it now: to half a pixel, a text up and down by its lines or by its letters.
    ///
    /// ```should_panic
    /// # use flui_testing::scenario::{Tester, find};
    /// # use flui_painting::styling::Color;
    /// # use flui_widgets::{Center, ColoredBox, Padding, RawButton, Text};
    /// # let face = |label| ColoredBox::new(Color::rgb(0, 0, 80)).child(label);
    /// let label = Padding::only(16.0, 0.0, 4.0, 0.0).child(Text::new("Save"));
    /// let button = RawButton::new(face(label)).on_pressed(|_| {});
    /// let mut t = Tester::mount(Center::new().child(button));
    /// // Fails: 6 right by RenderPadding (padding=left 16 right 4) at src/toolbar.rs:25:9
    /// t.expect_centred(&find::button("Save"));
    /// ```
    ///
    /// # Panics
    ///
    /// As [`Self::try_expect_centred`] fails.
    #[track_caller]
    pub fn expect_centred(&mut self, find: &Find<One>) {
        let result = self.try_expect_centred(find);
        self.raised(result);
    }

    /// Expect the content of the one element `find` names in the centre of the box drawn around it.
    ///
    /// # Errors
    ///
    /// [`TestError::Misplaced`] with the distance and by whose doing it is, or where nothing in the element is
    /// drawn; else as [`Self::try_explain`].
    #[track_caller]
    pub fn try_expect_centred(&mut self, find: &Find<One>) -> Result<(), TestError> {
        let expected = "is not in the centre of the box drawn around it";
        self.stands(find, expected, Location::caller(), |reading| {
            reading
                .placed
                .as_ref()
                .is_some_and(RelativePlacement::is_centred)
        })
    }

    /// Expect the gaps between the one element `find` names and its neighbours to be alike, as the
    /// frame shows them now: to half a pixel, and in a grid across and down apart from one another.
    /// Eight neighbours on either side are compared; ask again further along a longer line.
    ///
    /// # Panics
    ///
    /// As [`Self::try_expect_even_gaps`] fails.
    #[track_caller]
    pub fn expect_even_gaps(&mut self, find: &Find<One>) {
        let result = self.try_expect_even_gaps(find);
        self.raised(result);
    }

    /// Expect the gaps between the one element `find` names and its neighbours to be alike.
    ///
    /// # Errors
    ///
    /// [`TestError::Misplaced`] with each gap that differs and what keeps it, or where there are no two gaps to
    /// compare; else as [`Self::try_explain`].
    #[track_caller]
    pub fn try_expect_even_gaps(&mut self, find: &Find<One>) -> Result<(), TestError> {
        let expected = "does not stand among neighbours with even gaps";
        self.stands(find, expected, Location::caller(), |reading| {
            let lines = || [&reading.row, &reading.column].into_iter().flatten();
            lines().any(|line| line.gaps.len() > 1) && lines().all(Spacing::is_even)
        })
    }

    /// Whether the element `find` names stands as `holds` asks, else the error that it does not.
    fn stands(
        &mut self,
        find: &Find<One>,
        expected: &'static str,
        caller: &'static Location<'static>,
        holds: impl FnOnce(&LayoutReading) -> bool,
    ) -> Result<(), TestError> {
        let (step, _running) = self.begin("expect", caller);
        let reading = self.explained(&step, find, None)?;
        if holds(&reading) {
            return Ok(());
        }
        Err(TestError::Misplaced {
            find: Box::new(find.locator().clone()),
            expected,
            reading: Box::new(reading),
            diagnosis: Box::new(self.diagnosis(&step, Vec::new(), Vec::new())),
        })
    }

    /// Where the one element `find` names stands against the one `to` names, and by whose doing.
    ///
    /// # Panics
    ///
    /// As [`Self::try_explain_against`] fails.
    #[track_caller]
    #[must_use]
    pub fn explain_against(&mut self, find: &Find<One>, to: &Find<One>) -> LayoutReading {
        let result = self.try_explain_against(find, to);
        self.raised(result)
    }

    /// Where the one element `find` names stands against the one `to` names.
    ///
    /// # Errors
    ///
    /// As [`Self::try_explain`].
    #[track_caller]
    pub fn try_explain_against(
        &mut self,
        find: &Find<One>,
        to: &Find<One>,
    ) -> Result<LayoutReading, TestError> {
        let (step, _running) = self.begin("explain", Location::caller());
        self.explained(&step, find, Some(to))
    }

    fn explained(
        &mut self,
        step: &Step,
        find: &Find<One>,
        to: Option<&Find<One>>,
    ) -> Result<LayoutReading, TestError> {
        let of = self.resolve(step, find)?.element;
        let other = match to {
            Some(to) => Some(self.resolve(step, to)?.element),
            None => None,
        };
        let mut params = ExplainParams::new(of);
        params.to = other;
        let reading = self
            .connection
            .call::<LayoutExplain>(params)
            .map_err(|error| {
                // The one of the two the frame does not show.
                let is_the_other = matches!((&error, other), (CallError::Failed(object), Some(to))
                    if object.handle.as_deref() == Some(to.element.to_string().as_str()));
                let about = to.filter(|_| is_the_other).unwrap_or(find);
                self.call_error(step, Some(about.locator()), error)
            })?;
        Ok(self.returned(step, reading))
    }

    /// The window's semantics tree, as an agent reads it.
    ///
    /// # Panics
    ///
    /// As [`Self::try_snapshot`] fails.
    #[track_caller]
    #[must_use]
    pub fn snapshot(&mut self) -> Tree {
        let result = self.try_snapshot();
        self.raised(result)
    }

    /// The window's semantics tree.
    ///
    /// # Errors
    ///
    /// [`TestError::Agent`] when the window cannot answer.
    #[track_caller]
    pub fn try_snapshot(&mut self) -> Result<Tree, TestError> {
        let step = self.step("snapshot", Location::caller());
        let _running = self.report.guard(step.verb, step.caller);
        self.tree_in(&step)
    }

    /// The window's semantics tree, read in `step`.
    pub(super) fn tree_in(&mut self, step: &Step) -> Result<Tree, TestError> {
        self.connection
            .call::<WindowSnapshot>(ReadParams::new(self.window))
            .map_err(|error| self.call_error(step, None, error))
            .map(|tree| self.returned(step, tree))
    }

    /// The window's widget tree, as an agent inspects it: each element with the view it was built
    /// from, its fields up to `level`, and the render object it owns.
    ///
    /// # Panics
    ///
    /// As [`Self::try_inspect_widget_tree`] fails.
    #[track_caller]
    #[must_use]
    pub fn inspect_widget_tree(&mut self, level: InspectLevel) -> InspectReading {
        let result = self.try_inspect_widget_tree(level);
        self.raised(result)
    }

    /// The window's widget tree.
    ///
    /// # Errors
    ///
    /// [`TestError::Agent`] when the window cannot answer.
    #[track_caller]
    pub fn try_inspect_widget_tree(
        &mut self,
        level: InspectLevel,
    ) -> Result<InspectReading, TestError> {
        self.inspect::<InspectWidgetTree>("inspect_widget_tree", level, Location::caller())
    }

    /// The window's render tree, as an agent inspects it: each render object with its layout, its
    /// fields up to `level`, and where the window shows it.
    ///
    /// # Panics
    ///
    /// As [`Self::try_inspect_render_tree`] fails.
    #[track_caller]
    #[must_use]
    pub fn inspect_render_tree(&mut self, level: InspectLevel) -> InspectReading {
        let result = self.try_inspect_render_tree(level);
        self.raised(result)
    }

    /// The window's render tree.
    ///
    /// # Errors
    ///
    /// [`TestError::Agent`] when the window cannot answer.
    #[track_caller]
    pub fn try_inspect_render_tree(
        &mut self,
        level: InspectLevel,
    ) -> Result<InspectReading, TestError> {
        self.inspect::<InspectRenderTree>("inspect_render_tree", level, Location::caller())
    }

    fn inspect<M>(
        &mut self,
        verb: &'static str,
        level: InspectLevel,
        caller: &'static Location<'static>,
    ) -> Result<InspectReading, TestError>
    where
        M: WindowMethod<Params = InspectParams, Output = InspectReading>,
    {
        let step = self.step(verb, caller);
        let _running = self.report.guard(step.verb, step.caller);
        let mut params = InspectParams::new(self.window);
        params.level = level;
        self.connection
            .call::<M>(params)
            .map_err(|error| self.call_error(&step, None, error))
            .map(|reading| self.returned(&step, reading))
    }

    // --- Acting -----------------------------------------------------------

    /// Tap the one element `find` names, once the agent finds it actionable: attached, visible,
    /// still over two frames, enabled and receiving the hit.
    ///
    /// # Panics
    ///
    /// As [`Self::try_tap`] fails.
    #[track_caller]
    pub fn tap(&mut self, find: &Find<One>) {
        if let Err(error) = self.try_tap(find) {
            self.raise(error);
        }
    }

    /// Tap the one element `find` names.
    ///
    /// # Errors
    ///
    /// [`TestError::NotFound`], [`TestError::Ambiguous`] or [`TestError::NotActionable`], and
    /// nothing was sent; [`TestError::Agent`] for another refusal.
    #[track_caller]
    pub fn try_tap(&mut self, find: &Find<One>) -> Result<(), TestError> {
        let step = self.step("tap", Location::caller());
        let mut params = TapParams::new(find.locator().clone());
        params.options = self.take_options();
        self.act::<ElementTap>(&step, find.locator(), params)
            .map(|()| self.returned(&step, ()))
    }

    /// Tap the one element `find` names twice, within the platform's double-tap time.
    ///
    /// # Panics
    ///
    /// As [`Self::try_double_tap`] fails.
    #[track_caller]
    pub fn double_tap(&mut self, find: &Find<One>) {
        if let Err(error) = self.try_double_tap(find) {
            self.raise(error);
        }
    }

    /// Tap the one element `find` names twice, within the platform's double-tap time.
    ///
    /// # Errors
    ///
    /// As [`Self::try_tap`].
    #[track_caller]
    pub fn try_double_tap(&mut self, find: &Find<One>) -> Result<(), TestError> {
        let step = self.step("double_tap", Location::caller());
        let mut params = TapParams::new(find.locator().clone());
        params.options = self.take_options();
        self.act::<ElementDoubleTap>(&step, find.locator(), params)
            .map(|()| self.returned(&step, ()))
    }

    /// Tap the one element `find` names with the secondary button, a right click, once the agent
    /// finds it actionable as [`Self::tap`] does. The click reaches the element's secondary-tap
    /// recognizers as pointer input. It has no semantic form: assistive technology's request for
    /// a context menu is `show_context_menu`, which a widget binds where it chooses (a
    /// `GestureDetector` binds it to its long press), so a policy that requires
    /// [`InputPath::Semantic`](flui_protocol::input::InputPath) refuses the step.
    ///
    /// The counterpart in Flutter 3.50.1's `flutter_test` is `tap(finder, buttons:
    /// kSecondaryButton)`.
    ///
    /// # Panics
    ///
    /// As [`Self::try_secondary_tap`] fails.
    #[track_caller]
    pub fn secondary_tap(&mut self, find: &Find<One>) {
        if let Err(error) = self.try_secondary_tap(find) {
            error.raise();
        }
    }

    /// Tap the one element `find` names with the secondary button.
    ///
    /// # Errors
    ///
    /// As [`Self::try_tap`], and [`TestError::NotSupported`] when the policy requires the
    /// semantic path.
    #[track_caller]
    pub fn try_secondary_tap(&mut self, find: &Find<One>) -> Result<(), TestError> {
        let step = self.step("secondary_tap", Location::caller());
        let mut params = TapParams::new(find.locator().clone());
        params.button = PointerButton::Secondary;
        params.options = self.take_options();
        self.act::<ElementTap>(&step, find.locator(), params)
            .map(|()| self.returned(&step, ()))
    }

    /// Press the one element `find` names for the platform's long-press delay, then release.
    ///
    /// # Panics
    ///
    /// As [`Self::try_long_press`] fails.
    #[track_caller]
    pub fn long_press(&mut self, find: &Find<One>) {
        if let Err(error) = self.try_long_press(find) {
            self.raise(error);
        }
    }

    /// Press the one element `find` names for the platform's long-press delay.
    ///
    /// # Errors
    ///
    /// As [`Self::try_tap`].
    #[track_caller]
    pub fn try_long_press(&mut self, find: &Find<One>) -> Result<(), TestError> {
        let step = self.step("long_press", Location::caller());
        let mut params = LongPressParams::new(find.locator().clone());
        params.options = self.take_options();
        self.act::<ElementLongPress>(&step, find.locator(), params)
            .map(|()| self.returned(&step, ()))
    }

    /// Pick up the one element `find` names and drop it on the one `to` names.
    ///
    /// # Panics
    ///
    /// As [`Self::try_drag`] fails.
    #[track_caller]
    pub fn drag(&mut self, find: &Find<One>, to: &Find<One>) {
        if let Err(error) = self.try_drag(find, to) {
            self.raise(error);
        }
    }

    /// Pick up the one element `find` names and drop it on the one `to` names.
    ///
    /// # Errors
    ///
    /// As [`Self::try_tap`].
    #[track_caller]
    pub fn try_drag(&mut self, find: &Find<One>, to: &Find<One>) -> Result<(), TestError> {
        let step = self.step("drag", Location::caller());
        let mut params = DragParams::new(find.locator().clone(), to.locator().clone());
        params.options = self.take_options();
        self.act::<ElementDragTo>(&step, find.locator(), params)
            .map(|()| self.returned(&step, ()))
    }

    /// Swipe over the one element `find` names towards `direction`: a stroke that ends below the
    /// platform's fling velocity, so what it scrolls stops with it.
    ///
    /// # Panics
    ///
    /// As [`Self::try_swipe`] fails.
    #[track_caller]
    pub fn swipe(&mut self, find: &Find<One>, direction: Direction) {
        if let Err(error) = self.try_swipe(find, direction) {
            self.raise(error);
        }
    }

    /// Swipe over the one element `find` names towards `direction`.
    ///
    /// # Errors
    ///
    /// As [`Self::try_tap`].
    #[track_caller]
    pub fn try_swipe(&mut self, find: &Find<One>, direction: Direction) -> Result<(), TestError> {
        let step = self.step("swipe", Location::caller());
        let mut params = SwipeParams::new(find.locator().clone(), direction);
        params.options = self.take_options();
        self.act::<ElementSwipe>(&step, find.locator(), params)
            .map(|()| self.returned(&step, ()))
    }

    /// Fling the one element `find` names towards `direction`: a stroke that ends above the
    /// platform's fling velocity.
    ///
    /// # Panics
    ///
    /// As [`Self::try_fling`] fails.
    #[track_caller]
    pub fn fling(&mut self, find: &Find<One>, direction: Direction) {
        if let Err(error) = self.try_fling(find, direction) {
            self.raise(error);
        }
    }

    /// Fling the one element `find` names towards `direction`.
    ///
    /// # Errors
    ///
    /// As [`Self::try_tap`].
    #[track_caller]
    pub fn try_fling(&mut self, find: &Find<One>, direction: Direction) -> Result<(), TestError> {
        let step = self.step("fling", Location::caller());
        let mut params = SwipeParams::new(find.locator().clone(), direction);
        params.options = self.take_options();
        self.act::<ElementFling>(&step, find.locator(), params)
            .map(|()| self.returned(&step, ()))
    }

    /// Scroll each scrollable ancestor of the one element `find` names until it is visible.
    ///
    /// # Panics
    ///
    /// As [`Self::try_scroll_into_view`] fails.
    #[track_caller]
    pub fn scroll_into_view(&mut self, find: &Find<One>) {
        if let Err(error) = self.try_scroll_into_view(find) {
            self.raise(error);
        }
    }

    /// Scroll the one element `find` names into view.
    ///
    /// # Errors
    ///
    /// As [`Self::try_tap`].
    #[track_caller]
    pub fn try_scroll_into_view(&mut self, find: &Find<One>) -> Result<(), TestError> {
        let step = self.step("scroll_into_view", Location::caller());
        let mut params = ScrollIntoViewParams::new(find.locator().clone());
        params.options = self.take_options();
        self.act::<ElementScrollIntoView>(&step, find.locator(), params)
            .map(|()| self.returned(&step, ()))
    }

    /// Scroll the one scrollable `scrollable` names a viewport at a time, at frame boundaries,
    /// until `find` resolves inside it or its scroll extent ends.
    ///
    /// # Panics
    ///
    /// As [`Self::try_scroll_until_visible`] fails.
    #[track_caller]
    pub fn scroll_until_visible(&mut self, scrollable: &Find<One>, find: &Find<One>) {
        if let Err(error) = self.try_scroll_until_visible(scrollable, find) {
            self.raise(error);
        }
    }

    /// Scroll `scrollable` until `find` resolves inside it.
    ///
    /// # Errors
    ///
    /// As [`Self::try_tap`], for the scrollable and for what it scrolls to.
    #[track_caller]
    pub fn try_scroll_until_visible(
        &mut self,
        scrollable: &Find<One>,
        find: &Find<One>,
    ) -> Result<(), TestError> {
        let step = self.step("scroll_until_visible", Location::caller());
        let mut params =
            ScrollUntilVisibleParams::new(scrollable.locator().clone(), find.locator().clone());
        params.options = self.take_options();
        self.act::<ElementScrollUntilVisible>(&step, find.locator(), params)
            .map(|()| self.returned(&step, ()))
    }

    /// Ask the one element `find` names to perform `action`, as assistive technology asks: the
    /// action reaches the handler the element's semantics published for it, with no pointer and
    /// no key. It is how a test proves that a control works for a screen reader or a switch, and
    /// the only way to reach an action no gesture carries, such as
    /// [`ActionName::ShowContextMenu`] where a widget binds it. The counterparts are Compose's
    /// `performSemanticsAction` and Flutter 3.50.1's `SemanticsOwner.performAction`.
    ///
    /// # Panics
    ///
    /// As [`Self::try_semantics_action`] fails.
    #[track_caller]
    pub fn semantics_action(&mut self, find: &Find<One>, action: ActionName) {
        if let Err(error) = self.try_semantics_action(find, action) {
            self.raise(error);
        }
    }

    /// Ask the one element `find` names to perform `action`.
    ///
    /// # Errors
    ///
    /// [`TestError::NotFound`] or [`TestError::Ambiguous`] unless exactly one element matches,
    /// and nothing was asked; [`TestError::Agent`] when the element does not offer the action
    /// or the window refuses it; [`TestError::Declined`] when the element was asked and did not do it.
    #[track_caller]
    pub fn try_semantics_action(
        &mut self,
        find: &Find<One>,
        action: ActionName,
    ) -> Result<(), TestError> {
        self.try_semantics_action_with(find, action, ArgumentValues::new())
    }

    /// Ask the one element `find` names for `action` with `arguments`, as an agent presses a button that takes
    /// some: the fields of its operation they name are set, and the others stay as the application filled them.
    ///
    /// # Panics
    ///
    /// As [`Self::try_semantics_action_with`] fails.
    #[track_caller]
    pub fn semantics_action_with(
        &mut self,
        find: &Find<One>,
        action: ActionName,
        arguments: ArgumentValues,
    ) {
        if let Err(error) = self.try_semantics_action_with(find, action, arguments) {
            self.raise(error);
        }
    }

    /// Ask the one element `find` names for `action` with `arguments`.
    ///
    /// # Errors
    ///
    /// As [`Self::try_semantics_action`]; [`TestError::Agent`] also where the action does not take the
    /// arguments.
    #[track_caller]
    pub fn try_semantics_action_with(
        &mut self,
        find: &Find<One>,
        action: ActionName,
        arguments: ArgumentValues,
    ) -> Result<(), TestError> {
        let step = self.step("semantics_action", Location::caller());
        let params = ActParams::new(find.locator().clone(), action).arguments(arguments);
        let params = self.waited_for(params);
        self.act::<ElementPerformAction>(&step, find.locator(), params)
            .map(|()| self.returned(&step, ()))
    }

    /// Ask the one element `find` names to do a command it offers, by its label, as assistive technology
    /// does: the row that a swipe archives offers `Archive Alice`. A [`CommandCall`] gives it arguments.
    ///
    /// # Panics
    ///
    /// As [`Self::try_command`] fails.
    #[track_caller]
    pub fn command(&mut self, find: &Find<One>, call: impl Into<CommandCall>) {
        if let Err(error) = self.try_command(find, call) {
            self.raise(error);
        }
    }

    /// Ask the one element `find` names to do a command it offers, by its label.
    ///
    /// # Errors
    ///
    /// As [`Self::try_semantics_action`]; [`TestError::Agent`] also where no command of the element has that
    /// label, and where the command does not take the arguments.
    #[track_caller]
    pub fn try_command(
        &mut self,
        find: &Find<One>,
        call: impl Into<CommandCall>,
    ) -> Result<(), TestError> {
        let step = self.step("command", Location::caller());
        let params = self.waited_for(ActParams::command(find.locator().clone(), call));
        self.act::<ElementPerformAction>(&step, find.locator(), params)
            .map(|()| self.returned(&step, ()))
    }

    /// Ask the one element `find` names to take `value`, as assistive technology sets a field's
    /// text or a slider's value: the element's `set_value` action with its argument.
    ///
    /// # Panics
    ///
    /// As [`Self::try_set_value`] fails.
    #[track_caller]
    pub fn set_value(&mut self, find: &Find<One>, value: &str) {
        if let Err(error) = self.try_set_value(find, value) {
            self.raise(error);
        }
    }

    /// Ask the one element `find` names to take `value`.
    ///
    /// # Errors
    ///
    /// As [`Self::try_semantics_action`].
    #[track_caller]
    pub fn try_set_value(&mut self, find: &Find<One>, value: &str) -> Result<(), TestError> {
        let step = self.step("set_value", Location::caller());
        let params = self.waited_for(ActParams::set_value(find.locator().clone(), value));
        self.act::<ElementPerformAction>(&step, find.locator(), params)
            .map(|()| self.returned(&step, ()))
    }

    /// Audit the frame the window last presented by `rules`, the protocol's `audit.screen`
    /// (ADR-0400 §5): an element with no name, out of reach or under the minimum size, content with no
    /// room, a cut text, text under the
    /// contrast its size needs, each judged by the rule the window itself runs. The report says
    /// which rules ran. The counterparts are Flutter 3.50.1's `meetsGuideline` and XCUITest's
    /// `performAccessibilityAudit`.
    ///
    /// The frame is the one the window last presented, whatever still moves in it: a screen
    /// with an animation running is audited at a frame that holds still, through
    /// [`StillFrame::audit`] after [`settle`](Self::settle) or [`freeze_at`](Self::freeze_at).
    ///
    /// The end of every test audits its last frame by [`EndChecks::RULES`]; this verb audits a
    /// frame in the middle of one, and by the rules the test names.
    ///
    /// # Panics
    ///
    /// As [`Self::try_audit`] fails.
    #[track_caller]
    pub fn audit(&mut self, rules: &[AuditRule]) -> AuditReport {
        let result = self.try_audit(rules);
        self.raised(result)
    }

    /// Audit the frame the window last presented by `rules`. An empty list asks every rule the
    /// protocol names ([`AuditRule::ALL`]), so it passes only on a window that runs them all:
    /// the failure lists each rule that did not run, with its reason. A test names the rules
    /// it holds its screen to.
    ///
    /// # Errors
    ///
    /// [`TestError::AuditFailed`] with the report when an element breaks a rule, or when a rule
    /// asked for did not run: a rule that cannot run is never a pass. [`TestError::Agent`] when
    /// the window cannot answer.
    #[track_caller]
    pub fn try_audit(&mut self, rules: &[AuditRule]) -> Result<AuditReport, TestError> {
        let step = self.step("audit", Location::caller());
        let _running = self.report.guard(step.verb, step.caller);
        let mut params = AuditParams::new(self.window);
        params.rules = rules.to_vec();
        let report = self
            .connection
            .call::<AuditScreen>(params)
            .map_err(|error| self.call_error(&step, None, error))?;
        self.judged(&step, report)
    }

    /// Lay the window out with its text at each of `scales`, and audit it at each by the rules a
    /// layout breaks when its text grows ([`AuditRule::LAYOUT`]): the protocol's
    /// `audit.text_scale` (ADR-0605 §3), the same loop on every connection.
    ///
    /// Each defect is told once, with the smallest of the scales that shows it; one found above a scale
    /// that was not judged whole names none, and its detail says at which it was found. The window is given
    /// back what it [emulated](Self::emulate) before, and once it has settled, which is waited for as long as
    /// for a scale, the frame it shows is laid out in that. The test's clock moves as each scale settles.
    ///
    /// A pass says that nothing the window shows now, at its scroll offsets, breaks a rule at those
    /// scales. It does not say that every text grew: one under a `MediaQuery` of its own, or a
    /// `RichText`, is sized by its author.
    ///
    /// # Panics
    ///
    /// As [`Self::try_audit_text_scale`] fails.
    #[track_caller]
    pub fn audit_text_scale(&mut self, scales: &[f64]) -> AuditReport {
        let result = self.try_audit_text_scale(scales);
        self.raised(result)
    }

    /// [`Self::audit_text_scale`], its failure returned. No scales are those of the protocol: 1, 1.5
    /// and 2.
    ///
    /// # Errors
    ///
    /// [`TestError::AuditFailed`] with the report when an element breaks a rule, a rule did not run,
    /// or the window was not judged at a scale: it did not settle within two seconds, or it draws no
    /// frame, as a hidden window does. [`TestError::Agent`] for a scale that is no number from 0.02
    /// to 64 in steps of 0.01, for more than eight, and when the window cannot answer.
    #[track_caller]
    pub fn try_audit_text_scale(&mut self, scales: &[f64]) -> Result<AuditReport, TestError> {
        let step = self.step("audit_text_scale", Location::caller());
        let _running = self.report.guard(step.verb, step.caller);
        let scales = scales.iter().map(|scale| TextScale::try_new(*scale));
        let report = (scales.collect::<Result<Vec<_>, _>>())
            .map_err(invalid_argument)
            .and_then(|scales| {
                let params = TextScaleParams::new(self.window).scales(scales);
                audit_text_scale(&mut self.connection, &params)
            })
            .map_err(|error| self.call_error(&step, None, error))?;
        self.judged(&step, report)
    }

    /// `step`, whose audit answered `report`: returned where it passed, and failed otherwise.
    fn judged(&mut self, step: &Step, report: AuditReport) -> Result<AuditReport, TestError> {
        if report.verdict == Verdict::Pass {
            return Ok(self.returned(step, report));
        }
        let broken = report
            .findings
            .iter()
            .map(|finding| {
                let from = (finding.text_scale)
                    .map_or_else(String::new, |scale| format!(" from the text scale {scale}"));
                format!(
                    "{} at {}{from}: {}",
                    finding.rule.name(),
                    finding.node,
                    finding.detail
                )
            })
            .collect::<Vec<String>>();
        Err(TestError::AuditFailed {
            report: Box::new(report),
            diagnosis: Box::new(self.diagnosis(step, broken, Vec::new())),
        })
    }

    /// Show the window as it is for a user with other preferences: `emulated_settings` lies over
    /// what the host reports and under the application's motion policy, in the place of the set
    /// before it, until the test ends or [`EmulatedSettings::new`] is set
    /// (`emulation.set_preferences`, ADR-0605). The next frame is built in it.
    ///
    /// It goes over the connection, so it works on a device too, whose system the test cannot set.
    /// [`TestPlatform::set_system_preferences`](super::TestPlatform::set_system_preferences) is the
    /// host's own report, for a test of how the application follows one.
    ///
    /// # Panics
    ///
    /// As [`Self::try_emulate`] fails.
    #[track_caller]
    pub fn emulate(&mut self, emulated_settings: EmulatedSettings) {
        let result = self.try_emulate(emulated_settings);
        self.raised(result);
    }

    /// [`Self::emulate`], its failure returned.
    ///
    /// # Errors
    ///
    /// [`TestError::Agent`] for a value the protocol refuses, while a recording of the application's
    /// input runs, and when the window cannot answer: nothing is set then.
    #[track_caller]
    pub fn try_emulate(&mut self, emulated_settings: EmulatedSettings) -> Result<(), TestError> {
        let step = self.step("emulate", Location::caller());
        let _running = self.report.guard(step.verb, step.caller);
        (emulated_settings.to_wire())
            .map_err(invalid_argument)
            .and_then(|set| {
                let params = EmulationParams::new(self.window, set);
                self.connection.call::<EmulationSetPreferences>(params)
            })
            .map_err(|error| self.call_error(&step, None, error))?;
        self.returned(&step, ());
        Ok(())
    }

    /// Focus the one field `find` names, then put `text` in place of all it holds; an empty `text`
    /// clears it.
    ///
    /// # Panics
    ///
    /// As [`Self::try_type_text`] fails.
    #[track_caller]
    pub fn type_text(&mut self, find: &Find<One>, text: &str) {
        self.type_text_with(find, text, TypeMode::Replace);
    }

    /// Focus the one field `find` names, then commit `text` into it as `mode` says: at the caret,
    /// as an input method does, for [`TypeMode::Insert`].
    ///
    /// # Panics
    ///
    /// As [`Self::try_type_text_with`] fails.
    #[track_caller]
    pub fn type_text_with(&mut self, find: &Find<One>, text: &str, mode: TypeMode) {
        if let Err(error) = self.try_type_text_with(find, text, mode) {
            self.raise(error);
        }
    }

    /// Focus the one field `find` names, then put `text` in place of all it holds.
    ///
    /// # Errors
    ///
    /// As [`Self::try_tap`], and [`TestError::NotActionable`] naming `focused` or
    /// `editable` when the focus never reached the field or it takes no text.
    #[track_caller]
    pub fn try_type_text(&mut self, find: &Find<One>, text: &str) -> Result<(), TestError> {
        self.try_type_text_with(find, text, TypeMode::Replace)
    }

    /// Focus the one field `find` names, then commit `text` into it as `mode` says.
    ///
    /// # Errors
    ///
    /// As [`Self::try_type_text`].
    #[track_caller]
    pub fn try_type_text_with(
        &mut self,
        find: &Find<One>,
        text: &str,
        mode: TypeMode,
    ) -> Result<(), TestError> {
        let step = self.step("type_text", Location::caller());
        let mut params = TypeTextParams::new(find.locator().clone(), text).mode(mode);
        params.options = self.take_options();
        self.act::<ElementTypeText>(&step, find.locator(), params)
            .map(|()| self.returned(&step, ()))
    }

    /// Press `chords` in turn to the window's focused element: `"Enter"`, `"Control+a"`,
    /// `"Shift+Tab"`. A chord is read as the protocol reads it
    /// ([`chord_keys`](flui_protocol::input::gestures::chord_keys)), presses its keys left to
    /// right and releases them right to left. A key the window's driver lease already holds, as an
    /// earlier step left it down, is neither pressed again nor released: the lease is the one
    /// owner of held input.
    ///
    /// # Panics
    ///
    /// As [`Self::try_press_keys`] fails.
    #[track_caller]
    pub fn press_keys(&mut self, chords: &[&str]) {
        if let Err(error) = self.try_press_keys(chords) {
            self.raise(error);
        }
    }

    /// Press `chords` in turn to the window's focused element.
    ///
    /// # Errors
    ///
    /// [`TestError::Agent`] (`invalid_argument`) for a chord that does not read, and nothing is
    /// pressed then.
    #[track_caller]
    pub fn try_press_keys(&mut self, chords: &[&str]) -> Result<(), TestError> {
        let step = self.step("press_keys", Location::caller());
        let mut params = PressKeysParams::new(self.window, owned(chords));
        params.options = self.take_options();
        let _running = self.report.guard(step.verb, step.caller);
        self.connection
            .call::<ElementPressKeys>(params)
            .map_err(|error| self.call_error(&step, None, error))
            .map(|_outcome| self.returned(&step, ()))
    }

    /// Focus the one element `find` names, then press `chords` in turn, as
    /// [`press_keys`](Self::press_keys) reads them.
    ///
    /// # Panics
    ///
    /// As [`Self::try_press_keys_on`] fails.
    #[track_caller]
    pub fn press_keys_on(&mut self, find: &Find<One>, chords: &[&str]) {
        if let Err(error) = self.try_press_keys_on(find, chords) {
            self.raise(error);
        }
    }

    /// Focus the one element `find` names, then press `chords` in turn.
    ///
    /// # Errors
    ///
    /// As [`Self::try_tap`] for the element, and [`Self::try_press_keys`] for the chords.
    #[track_caller]
    pub fn try_press_keys_on(
        &mut self,
        find: &Find<One>,
        chords: &[&str],
    ) -> Result<(), TestError> {
        let step = self.step("press_keys_on", Location::caller());
        let mut params = PressKeysParams::new(self.window, owned(chords));
        params.target = Some(find.locator().clone().into());
        params.window = None;
        params.options = self.take_options();
        self.act::<ElementPressKeys>(&step, find.locator(), params)
            .map(|()| self.returned(&step, ()))
    }

    /// Show `text` as the focused field's input-method composition, with the
    /// caret `caret` characters into it, or hidden when `caret` is `None`.
    ///
    /// # Panics
    ///
    /// As [`Self::try_compose`] fails.
    #[track_caller]
    pub fn compose(&mut self, text: &str, caret: Option<u32>) {
        if let Err(error) = self.try_compose(text, caret) {
            self.raise(error);
        }
    }

    /// Fallible [`Self::compose`].
    ///
    /// # Errors
    ///
    /// [`TestError`] when the window refuses the input-method step.
    #[track_caller]
    pub fn try_compose(&mut self, text: &str, caret: Option<u32>) -> Result<(), TestError> {
        self.inject_ime(
            "compose",
            Location::caller(),
            ImeAction::SetComposition {
                text: text.to_owned(),
                cursor: caret,
                caret_hidden: caret.is_none(),
            },
        )
    }

    /// End the focused field's composition by committing `text` in its place,
    /// or insert `text` at the selection when nothing is composed.
    ///
    /// # Panics
    ///
    /// As [`Self::try_commit_composition`] fails.
    #[track_caller]
    pub fn commit_composition(&mut self, text: &str) {
        if let Err(error) = self.try_commit_composition(text) {
            self.raise(error);
        }
    }

    /// Fallible [`Self::commit_composition`].
    ///
    /// # Errors
    ///
    /// [`TestError`] when the window refuses the input-method step.
    #[track_caller]
    pub fn try_commit_composition(&mut self, text: &str) -> Result<(), TestError> {
        self.inject_ime(
            "commit_composition",
            Location::caller(),
            ImeAction::Commit {
                text: text.to_owned(),
            },
        )
    }

    /// End the focused field's composition without committing: its text goes
    /// and the caret returns to where it began.
    ///
    /// # Panics
    ///
    /// As [`Self::try_cancel_composition`] fails.
    #[track_caller]
    pub fn cancel_composition(&mut self) {
        if let Err(error) = self.try_cancel_composition() {
            self.raise(error);
        }
    }

    /// Fallible [`Self::cancel_composition`].
    ///
    /// # Errors
    ///
    /// [`TestError`] when the window refuses the input-method step.
    #[track_caller]
    pub fn try_cancel_composition(&mut self) -> Result<(), TestError> {
        self.inject_ime("cancel_composition", Location::caller(), ImeAction::Cancel)
    }

    fn inject_ime(
        &mut self,
        verb: &'static str,
        caller: &'static Location<'static>,
        action: ImeAction,
    ) -> Result<(), TestError> {
        let step = self.step(verb, caller);
        let sequence = ActionSequence::new(vec![InputSource::Ime {
            actions: vec![action],
        }]);
        let params = InputParams::new(self.window, sequence);
        let _running = self.report.guard(step.verb, step.caller);
        self.connection
            .call::<InputInject>(params)
            .map_err(|error| self.call_error(&step, None, error))
            .map(|_outcome| self.returned(&step, ()))
    }

    // --- Expecting --------------------------------------------------------

    /// Hold out until `matcher` holds of what `find` names, at most the connection's own
    /// [limit](Connection::expect_limit) of the
    /// connection's clock. The condition is evaluated by the application, at frame boundaries
    /// and after input; it holds once it is first true.
    ///
    /// # Panics
    ///
    /// As [`Self::try_expect`] fails.
    #[track_caller]
    pub fn expect<Q: Quantity>(&mut self, find: &Find<Q>, matcher: Matcher) {
        if let Err(error) = self.try_expect(find, matcher) {
            self.raise(error);
        }
    }

    /// Hold out until `matcher` holds of what `find` names.
    ///
    /// # Errors
    ///
    /// [`TestError::Unsatisfied`] when the condition did not hold within the limit, or the
    /// application went idle with it false, naming what kept it busy;
    /// [`TestError::UnpublishedIdentifier`] when nothing matched and `find` names a lifted
    /// identifier.
    #[track_caller]
    pub fn try_expect<Q: Quantity>(
        &mut self,
        find: &Find<Q>,
        matcher: Matcher,
    ) -> Result<(), TestError> {
        let step = self.step("expect", Location::caller());
        let _running = self.report.guard(step.verb, step.caller);
        let condition = matcher.condition(find);
        let limit = self.connection.expect_limit();
        let outcome = self
            .connection
            .wait(&condition, limit)
            .map_err(|error| self.call_error(&step, Some(find.locator()), error))?;
        if outcome.end == WaitEnd::Satisfied {
            self.returned(&step, ());
            return Ok(());
        }
        if outcome.observation.matched.is_empty() {
            let tree = self
                .connection
                .call::<WindowSnapshot>(ReadParams::new(self.window))
                .ok();
            if let Some((identifier, control)) = tree
                .as_ref()
                .and_then(|tree| unpublished_identifier(tree, find.locator()))
            {
                let nearest = tree
                    .as_ref()
                    .map_or_else(Vec::new, |tree| nearest(find.locator(), tree));
                return Err(TestError::UnpublishedIdentifier {
                    find: Box::new(find.locator().clone()),
                    identifier,
                    control,
                    diagnosis: Box::new(self.diagnosis(&step, nearest, outcome.unsettled)),
                });
            }
        }
        let seen = outcome
            .observation
            .matched
            .iter()
            .take(NEAREST)
            .map(line_of)
            .collect::<Vec<String>>();
        Err(TestError::Unsatisfied {
            condition: Box::new(condition),
            end: outcome.end,
            observation: Box::new(outcome.observation),
            diagnosis: Box::new(self.diagnosis(&step, seen, outcome.unsettled)),
        })
    }

    /// Hold out until the application settles, at most the connection's own
    /// [limit](Connection::expect_limit): on any connection, the
    /// frame it was answered on and which halves of the causes the answer counted.
    ///
    /// # Panics
    ///
    /// As [`Self::try_wait_settled`] fails.
    #[track_caller]
    pub fn wait_settled(&mut self) -> SettledAt {
        let result = self.try_wait_settled();
        self.raised(result)
    }

    /// Hold out until the application settles.
    ///
    /// # Errors
    ///
    /// [`TestError::NotSettled`] naming every cause still holding it.
    #[track_caller]
    pub fn try_wait_settled(&mut self) -> Result<SettledAt, TestError> {
        let step = self.step("wait_settled", Location::caller());
        let _running = self.report.guard(step.verb, step.caller);
        self.settled(&step, self.connection.expect_limit())
            .map(|at| self.returned(&step, at))
    }

    /// Run `body` with soft expectations: each failure is kept in the report instead of
    /// raised, and the list is raised once when `body` returns, then cleared. A soft failure a
    /// panic in `body` leaves unraised is written to the test's output at its end.
    ///
    /// # Panics
    ///
    /// When a soft expectation failed, listing them all.
    #[track_caller]
    pub fn checks<R>(&mut self, body: impl FnOnce(&mut Checks<'_, C>) -> R) -> R {
        let caller = Location::caller();
        let step = self.step("checks", caller);
        let _running = self.report.guard(step.verb, step.caller);
        let result = body(&mut Checks { tester: self });
        if self.report.has_soft() {
            // The frame at the end of the body (ADR-0406 §2), later than a soft failure the body
            // acted after, written while the report still holds them.
            let capture = self.write_capture(step.number);
            let soft = self.report.take_soft();
            let message = format!(
                "{} soft failure(s) in the checks at {caller}:\n- {}\nThe frame's capture: \
                 {capture}",
                soft.len(),
                soft.join("\n- ")
            );
            self.report.raised(&message);
            panic!("{message}");
        }
        self.returned(&step, result)
    }
}

impl<C: Target> Tester<C> {
    // --- The end ----------------------------------------------------------

    /// This test's last frame breaks `rule` on purpose, for the stated `reason`: a test of what a
    /// cut text or a row with no room does leaves one on its screen. The end passes over what the
    /// rule finds, fails when it finds nothing, and holds the frame to its other rules all the same
    /// ([`EndChecks::RULES`]). A target whose end audits nothing asks nothing here either: an attached
    /// device, and an unobserved window.
    pub fn expect_finding(&mut self, rule: AuditRule, reason: &str) {
        self.expected.push((rule, reason.to_owned()));
    }

    /// End the test, running its end checks (see [the type's docs](Tester#the-end-of-a-test)).
    ///
    /// # Panics
    ///
    /// With the [`TestReport`] when an end check did not pass, a soft failure was never raised,
    /// or the checks could not run.
    #[track_caller]
    pub fn finish(self) {
        if let Err(report) = self.try_finish() {
            panic!("{report}");
        }
    }

    /// End the test, running its end checks.
    ///
    /// # Errors
    ///
    /// The [`TestReport`] unless it is clean.
    pub fn try_finish(mut self) -> Result<(), TestReport> {
        let report = self.end(Exit::Finish);
        if report.is_clean() {
            Ok(())
        } else {
            Err(report)
        }
    }

    /// End the test without its checks, for the stated `reason`: the connection releases what it
    /// holds and nothing is read. A soft failure a panic in [`Self::checks`] left unraised is
    /// written to the test's output, as the end of a dropped tester writes it.
    pub fn finish_unchecked(mut self, reason: &str) {
        self.ended = true;
        tracing::debug!(reason, "a test ended without its end checks");
        let soft = self.report.take_soft();
        let _unpassed = self.connection.end(&EndChecks::none());
        write_report(&TestReport {
            unpassed: Vec::new(),
            soft,
            skipped: None,
        });
    }

    /// The end of the test (ADR-0400 §7): the checks when the report lets them run, else the
    /// release alone, unless the thread is unwinding, when the fields' own drops release.
    fn end(&mut self, exit: Exit) -> TestReport {
        self.ended = true;
        let soft = self.report.take_soft();
        if let Some(skipped) = self.report.skips_end_checks(exit) {
            if !std::thread::panicking() {
                let _unpassed = self.connection.end(&EndChecks::none());
            }
            return TestReport {
                unpassed: Vec::new(),
                soft,
                skipped: Some(skipped),
            };
        }
        let mut checks = self.connection.checks();
        // What a connection does not audit, it is not expected to find.
        if !checks.audit.is_empty() {
            for (rule, reason) in std::mem::take(&mut self.expected) {
                checks = checks.expect_finding(rule, reason);
            }
        }
        let unpassed = self.connection.end(&checks);
        TestReport {
            unpassed,
            soft,
            skipped: None,
        }
    }
}

impl<C: Connection> Tester<C> {
    // --- Internals --------------------------------------------------------

    /// Send one act: what the agent refused is the step's error, and so is an act that the app was asked for and
    /// did not do.
    fn act<M: WindowMethod + Method<Output = ActOutcome>>(
        &mut self,
        step: &Step,
        find: &Locator,
        params: M::Params,
    ) -> Result<(), TestError> {
        let _running = self.report.guard(step.verb, step.caller);
        let answered = self.connection.call::<M>(params);
        let outcome = answered.map_err(|error| self.call_error(step, Some(find), error))?;
        if outcome.effect.kind == EffectKind::Declined {
            return Err(TestError::Declined {
                find: Box::new(find.clone()),
                diagnosis: Box::new(self.diagnosis(step, Vec::new(), Vec::new())),
            });
        }
        Ok(())
    }

    /// The matches of `locator`, at most `max_matches` of them reported and the rest counted.
    fn locate(
        &mut self,
        step: &Step,
        locator: &Locator,
        max_matches: Option<u32>,
    ) -> Result<flui_protocol::locator::Matches, TestError> {
        let mut params = LocateParams::new(locator.clone());
        params.max_matches = max_matches;
        self.connection
            .call::<ElementLocate>(params)
            .map_err(|error| self.call_error(step, Some(locator), error))
    }

    /// The one match of `find`, or why there is not one. The locate reports at most the
    /// [`STRICT_CANDIDATES`] an ambiguity names and counts the rest.
    pub(crate) fn resolve(&mut self, step: &Step, find: &Find<One>) -> Result<Match, TestError> {
        let matches = self.locate(step, find.locator(), Some(STRICT_CANDIDATES))?;
        match resolve_strict(matches.matches.iter(), matches.omitted) {
            Ok(Some(found)) => Ok(found.clone()),
            Ok(None) => Err(self.not_found(step, find.locator())),
            Err(ambiguity) => Err(TestError::Ambiguous {
                find: Box::new(find.locator().clone()),
                matched: u32::try_from(ambiguity.matched).unwrap_or(u32::MAX),
                diagnosis: Box::new(self.diagnosis(step, ambiguity.candidates, Vec::new())),
            }),
        }
    }

    fn not_found(&mut self, step: &Step, find: &Locator) -> TestError {
        let tree = self
            .connection
            .call::<WindowSnapshot>(ReadParams::new(self.window))
            .ok();
        let nearest = tree
            .as_ref()
            .map_or_else(Vec::new, |tree| nearest(find, tree));
        if let Some((identifier, control)) = tree
            .as_ref()
            .and_then(|tree| unpublished_identifier(tree, find))
        {
            return TestError::UnpublishedIdentifier {
                find: Box::new(find.clone()),
                identifier,
                control,
                diagnosis: Box::new(self.diagnosis(step, nearest, Vec::new())),
            };
        }
        TestError::NotFound {
            find: Box::new(find.clone()),
            diagnosis: Box::new(self.diagnosis(step, nearest, Vec::new())),
        }
    }

    /// The step's error for a call that failed: the agent's refusals of a find become their
    /// own variants, an unanswered call poisons the tester.
    fn call_error(&mut self, step: &Step, find: Option<&Locator>, error: CallError) -> TestError {
        match error {
            CallError::Failed(object) => match (object.code, find) {
                (ErrorCode::NotFound, Some(find)) => self.not_found(step, find),
                (ErrorCode::Ambiguous, Some(find)) => {
                    let matched = self
                        .connection
                        .call::<ElementLocate>(LocateParams::new(find.clone()))
                        .map_or(0, |matches| {
                            matches.matches.len().saturating_add(
                                usize::try_from(matches.omitted).unwrap_or(usize::MAX),
                            )
                        });
                    TestError::Ambiguous {
                        find: Box::new(find.clone()),
                        matched: u32::try_from(matched).unwrap_or(u32::MAX),
                        diagnosis: Box::new(self.diagnosis(
                            step,
                            object.candidates.clone(),
                            Vec::new(),
                        )),
                    }
                }
                (ErrorCode::NotActionable, Some(find)) => TestError::NotActionable {
                    find: Box::new(find.clone()),
                    check: object.failed,
                    covered_by: object.covered_by.clone(),
                    diagnosis: Box::new(self.diagnosis(step, Vec::new(), Vec::new())),
                },
                _ => self.failed(step, CallError::Failed(object)),
            },
            other => self.failed(step, other),
        }
    }
}

impl<C: Target> Tester<C> {
    /// The diagnosis of `step`, registered with the report: the window's outline is read now, a
    /// turn with no frame.
    pub(crate) fn diagnosis(
        &mut self,
        step: &Step,
        candidates: Vec<String>,
        unsettled: Vec<UnsettledCause>,
    ) -> Diagnosis {
        let shown = self.connection.outline(self.window);
        let reading = self.connection.reading();
        Diagnosis {
            step: step.number,
            verb: step.verb,
            caller: step.caller,
            frame: reading.frame,
            time: reading.time,
            candidates,
            outline: shown,
            unsettled,
            journal: self.journal.before(step),
            capture: None,
            registration: Some(self.report.register()),
        }
    }

    /// Wait, at most `limit`, for nothing to keep the window busy: the frame it was answered
    /// on, or [`TestError::NotSettled`] naming every cause still holding it.
    fn settled(&mut self, step: &Step, limit: Duration) -> Result<SettledAt, TestError> {
        let outcome = self
            .connection
            .settle(limit)
            .map_err(|error| self.failed(step, error))?;
        if outcome.end == WaitEnd::Satisfied {
            return Ok(SettledAt {
                frame: self.connection.reading().frame,
                scope: outcome.scope,
            });
        }
        Err(TestError::NotSettled {
            limit,
            diagnosis: Box::new(self.diagnosis(step, Vec::new(), outcome.unsettled)),
        })
    }
}

impl<C: Target + VirtualClock> Tester<C> {
    /// Run one frame, [`FRAME`] after the last.
    ///
    /// # Panics
    ///
    /// With the first failure the frame raised.
    #[track_caller]
    pub fn pump(&mut self) {
        self.advance("pump", Location::caller(), FRAME);
    }

    /// Move the clock by `by`, in frames of [`FRAME`], the last one shorter when `by` is not a
    /// whole number of frames. By zero, a window mounted in memory runs one frame at the time of the
    /// last: what was asked since is shown, and an animation started since counts from there. An
    /// application run whole has the turn of its loop, and its frame at the next refresh.
    ///
    /// # Panics
    ///
    /// With the first failure a frame raised.
    #[track_caller]
    pub fn pump_for(&mut self, by: Duration) {
        self.advance("pump_for", Location::caller(), by);
    }

    #[track_caller]
    fn advance(&mut self, verb: &'static str, caller: &'static Location<'static>, by: Duration) {
        let step = self.step(verb, caller);
        let _running = self.report.guard(step.verb, step.caller);
        if let Err(error) = self.connection.advance(by) {
            let error = self.failed(&step, error);
            self.raise(error);
        }
        self.returned(&step, ());
    }
}

impl<C: Target + VirtualClock> Tester<C> {
    /// Run the application until nothing keeps it busy (ADR-0400 §3), on the virtual clock, at
    /// most five seconds of it: the frame it gives is still, the only one a frame-exact check
    /// reads.
    ///
    /// # Panics
    ///
    /// As [`Self::try_settle`] fails.
    #[track_caller]
    pub fn settle(&mut self) -> StillFrame<'_, C> {
        let at = self.settle_step(Location::caller());
        let at = self.raised(at);
        StillFrame {
            frame: at.frame,
            running: Vec::new(),
            tester: self,
        }
    }

    /// Run the application until nothing keeps it busy.
    ///
    /// # Errors
    ///
    /// [`TestError::NotSettled`] naming every cause still holding it, a repeating animation
    /// among them: [`Self::freeze_at`] holds such a frame instead.
    #[track_caller]
    pub fn try_settle(&mut self) -> Result<StillFrame<'_, C>, TestError> {
        let at = self.settle_step(Location::caller())?;
        Ok(StillFrame {
            frame: at.frame,
            running: Vec::new(),
            tester: self,
        })
    }

    /// The step of [`Self::settle`] and [`Self::try_settle`].
    fn settle_step(&mut self, caller: &'static Location<'static>) -> Result<SettledAt, TestError> {
        let step = self.step("settle", caller);
        let _running = self.report.guard(step.verb, step.caller);
        self.settled(&step, SETTLE_LIMIT)
            .map(|at| self.returned(&step, at))
    }

    /// Run the application for `after`, then hold the frame at that instant with the causes
    /// still running named: a screen with a repeating animation has a still frame at a stated
    /// instant, and no switch in the widget. At zero, the frame held is the one shown now.
    ///
    /// # Panics
    ///
    /// With the first failure a frame raised.
    #[track_caller]
    pub fn freeze_at(&mut self, after: Duration) -> StillFrame<'_, C> {
        let caller = Location::caller();
        if !after.is_zero() {
            self.advance("freeze_at", caller, after);
        }
        let step = self.step("freeze_at", caller);
        let _running = self.report.guard(step.verb, step.caller);
        let running = match self.connection.settle(Duration::ZERO) {
            Ok(outcome) => outcome.unsettled,
            Err(error) => {
                let error = self.failed(&step, error);
                self.raise(error)
            }
        };
        self.returned(&step, ());
        StillFrame {
            frame: self.connection.reading().frame,
            running,
            tester: self,
        }
    }
}

impl<C: Target> Drop for Tester<C> {
    /// The end of the test in report-only mode: the end checks run as [`Tester::finish`] runs
    /// them, and what did not pass is written to the test's output, never raised.
    fn drop(&mut self) {
        if self.ended {
            return;
        }
        let report = self.end(Exit::Drop);
        write_report(&report);
    }
}

/// Soft expectations inside [`Tester::checks`].
pub struct Checks<'t, C: Connection> {
    tester: &'t mut Tester<C>,
}

impl<C: Connection> std::fmt::Debug for Checks<'_, C> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Checks").finish_non_exhaustive()
    }
}

impl<C: Connection> Checks<'_, C> {
    /// [`Tester::expect`], kept as a soft failure instead of raised.
    #[track_caller]
    pub fn expect<Q: Quantity>(&mut self, find: &Find<Q>, matcher: Matcher) {
        if let Err(error) = self.tester.try_expect(find, matcher) {
            self.tester.report.soft(error.to_string());
        }
    }

    /// The tester, to act between soft expectations.
    pub fn tester(&mut self) -> &mut Tester<C> {
        self.tester
    }
}

/// The frame a wait for settledness was answered on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct SettledAt {
    /// The frame the window last presented, when the connection knows it.
    pub frame: Option<u64>,
    /// Which halves of the causes the answer counted.
    pub scope: SettleScope,
}

/// A frame that does not move: what [`Tester::settle`] and [`Tester::freeze_at`] give, and
/// nothing acts or pumps while it lives (ADR-0400 §6).
pub struct StillFrame<'t, C: Target> {
    frame: Option<u64>,
    running: Vec<UnsettledCause>,
    tester: &'t mut Tester<C>,
}

impl<C: Target> std::fmt::Debug for StillFrame<'_, C> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StillFrame")
            .field("frame", &self.frame)
            .field("running", &self.running)
            .finish_non_exhaustive()
    }
}

impl<C: Target> StillFrame<'_, C> {
    /// The frame held, when the connection knows its number.
    #[must_use]
    pub fn frame(&self) -> Option<u64> {
        self.frame
    }

    /// What still runs at the frame held: empty after a settle, the repeating causes after
    /// [`Tester::freeze_at`].
    #[must_use]
    pub fn running(&self) -> &[UnsettledCause] {
        &self.running
    }

    /// Whether a ticker runs at the frame held: a cause of [`UnsettledReason::Ticker`] among
    /// [`Self::running`]. A running ticker, an animation controller's run among them, asks for
    /// every frame and keeps the window busy. No cause is named for a controller registered with
    /// the window but stopped, nor for a running one while the window is hidden or closing, its
    /// frames are off or its motion clock is paused. Read at the instant it holds, as
    /// `t.freeze_at(ZERO).ticking()`, it runs no frame.
    #[must_use]
    pub fn ticking(&self) -> bool {
        self.running
            .iter()
            .any(|cause| cause.reason == UnsettledReason::Ticker)
    }

    /// The tester whose frame is held, to read it.
    #[cfg(feature = "golden")]
    pub(super) fn held(&self) -> &Tester<C> {
        self.tester
    }

    /// The tester whose frame is held, to begin and close a step on it.
    pub(super) fn held_mut(&mut self) -> &mut Tester<C> {
        self.tester
    }
}

impl<C: Connection> StillFrame<'_, C> {
    /// [`Tester::audit`] of the frame held: an audit of a frame that does not move, which a
    /// screen with a repeating animation gets from [`Tester::freeze_at`] (ADR-0400 §6).
    ///
    /// # Panics
    ///
    /// As [`Tester::try_audit`] fails.
    #[track_caller]
    pub fn audit(&mut self, rules: &[AuditRule]) -> AuditReport {
        self.tester.audit(rules)
    }

    /// [`Tester::try_audit`] of the frame held.
    ///
    /// # Errors
    ///
    /// As [`Tester::try_audit`].
    #[track_caller]
    pub fn try_audit(&mut self, rules: &[AuditRule]) -> Result<AuditReport, TestError> {
        self.tester.try_audit(rules)
    }
}

/// `node` as one outline line.
fn line_of(node: &Node) -> String {
    element_line(node, None, TextLimit::WHOLE)
        .trim_end()
        .to_owned()
}

/// The window's outline, cut to its first lines.
pub(super) fn excerpt(tree: &Tree) -> String {
    let full = outline(&tree.nodes);
    let mut lines: Vec<&str> = full.lines().take(SHOWN_LINES).collect();
    if full.lines().count() > SHOWN_LINES {
        lines.push("…");
    }
    if lines.is_empty() {
        "(an empty semantics tree)".to_owned()
    } else {
        lines.join("\n")
    }
}

/// Whether a name and the text a locator looks for share text: the name holds the text, or the
/// text holds the name as one of its words, so "Save" finds "Save draft" and "Save draft" finds
/// "Save", and a one-letter name is not nearest to every text that contains the letter.
fn shares_text(needle: &str, name: &str) -> bool {
    name.contains(needle) || needle.split_whitespace().any(|word| word == name)
}

/// The published nodes nearest what `find` looks for: its identifier, a name sharing its text
/// regardless of case, or its role.
fn nearest(find: &Locator, tree: &Tree) -> Vec<String> {
    // The text the locator compares names with, never its `Debug` form, whose field names would
    // match any short name.
    let needle = find
        .name
        .as_ref()
        .map(|name| name.needle().to_lowercase())
        .filter(|needle| !needle.is_empty());
    let mut found = Vec::new();
    for node in &tree.nodes {
        let by_identifier = find
            .identifier
            .as_ref()
            .is_some_and(|identifier| node.identifier.as_ref() == Some(identifier));
        let by_name = node.name.as_ref().is_some_and(|name| {
            let name = name.to_lowercase();
            !name.is_empty()
                && needle
                    .as_ref()
                    .is_some_and(|needle| shares_text(needle, &name))
        });
        let by_role = find.role.is_some_and(|role| role == node.role);
        if by_identifier || by_name || by_role {
            found.push(line_of(&node));
            if found.len() == NEAREST {
                break;
            }
        }
    }
    found
}

/// Whether `locator`, which matched nothing in `tree`, names an identifier the window reports on
/// a node it lifts away: its own identifier, or a scope's (`within`, `has`) that no published
/// node carries. A scope a published node satisfies leaves the miss to the rest of the locator
/// (ADR-0240 §4 lets one identifier stand in several places); the target's own identifier is
/// blamed even then, since the lifted instance may be the one its scope holds.
fn unpublished_identifier(tree: &Tree, locator: &Locator) -> Option<(String, Option<String>)> {
    let mut scopes: Vec<&str> = Vec::new();
    let mut pending: Vec<&Locator> = Vec::new();
    pending.extend(locator.within.as_deref());
    pending.extend(locator.has.as_deref());
    while let Some(scope) = pending.pop() {
        scopes.extend(scope.identifier.as_deref());
        pending.extend(scope.within.as_deref());
        pending.extend(scope.has.as_deref());
    }
    if locator.identifier.is_none() && scopes.is_empty() {
        return None;
    }
    let is_published = |identifier: &str| {
        tree.nodes
            .iter()
            .any(|node| node.identifier.as_deref() == Some(identifier))
    };
    scopes.retain(|identifier| !is_published(identifier));
    let mut wanted = scopes;
    wanted.extend(locator.identifier.as_deref());
    // A node lifted inside a control is preferred, since that fix differs.
    let mut lifted = tree
        .diagnostics
        .iter()
        .filter_map(|diagnostic| match diagnostic {
            TreeDiagnostic::UnpublishedIdentifier { identifier, parent }
                if wanted.contains(&identifier.as_str()) =>
            {
                Some((identifier, *parent))
            }
            _ => None,
        })
        .peekable();
    let first = lifted.peek().map(|(identifier, _)| (*identifier).clone())?;
    let pair = lifted
        .find_map(|(identifier, parent)| {
            let control = tree.nodes.iter().find(|node| node.id == parent)?;
            names_from_contents(control.role).then(|| (identifier.clone(), Some(line_of(&control))))
        })
        .unwrap_or((first, None));
    Some(pair)
}

/// Whether AccessKit names a node of `role` from the labels beneath it, so a group between them
/// would cut its name.
fn names_from_contents(role: Role) -> bool {
    matches!(
        role,
        Role::Button | Role::CheckBox | Role::RadioButton | Role::Link | Role::MenuItem
    )
}

/// The failure of a call whose arguments were refused before it was made, for `why`.
fn invalid_argument(why: impl std::fmt::Display) -> CallError {
    CallError::Failed(ErrorObject::new(
        ErrorCode::InvalidArgument,
        why.to_string(),
    ))
}

#[cfg(test)]
mod tests {

    use flui_protocol::client::CallError;
    use flui_protocol::locator::STRICT_CANDIDATES;
    use flui_protocol::tree::WindowId;
    use flui_view::{BoxedView, IntoView as _, ViewExt as _};
    use flui_widgets::{Column, Text};

    use super::super::find;
    use super::super::headless::Headless;
    use super::super::testing::{
        FramelessConnection, PanickingCapture, RecordingConnection, WindowlessConnection,
    };
    use super::super::window::TestWindow;
    use super::{CaptureSite, StepCapture, TestError, Tester};

    /// A strict read asks the window for no more matches than an ambiguity names and counts the
    /// rest from what the window left out; `find_all` asks for every match.
    #[test]
    fn a_strict_read_asks_for_no_more_matches_than_it_names() {
        let rows: Vec<BoxedView> = (0..12)
            .map(|_| Text::new("Row").into_view().boxed())
            .collect();
        let connection = Headless::mount(Column::new(rows), &TestWindow::default());
        let window = connection.window_id();
        let mut t = Tester::over(RecordingConnection::new(connection), window);
        let ambiguous = t.try_read(&find::text("Row"));
        assert!(
            matches!(ambiguous, Err(TestError::Ambiguous { matched: 12, .. })),
            "{ambiguous:?}"
        );
        drop(ambiguous);
        assert_eq!(t.find_all(&find::text("Row").all()).len(), 12);
        assert_eq!(
            t.connection().located(),
            [Some(STRICT_CANDIDATES), None],
            "the strict read is bounded, the read of all is not"
        );
        t.finish();
    }

    /// A call without an answer leaves nobody knowing what the application did: the end of the
    /// test checks nothing, and says which call it was and that it may have run.
    #[test]
    fn an_unanswered_call_ends_the_test_unchecked() {
        let silent = CallError::Unanswered {
            may_have_run: true,
            released: false,
        };
        let window = WindowId::nth(1).expect("one is a handle");
        let mut t = Tester::over(WindowlessConnection::new(silent), window);
        let unanswered = t.try_read(&find::text("Hello"));
        assert!(
            matches!(
                unanswered,
                Err(TestError::Unanswered {
                    may_have_run: true,
                    released: false,
                    ..
                })
            ),
            "{unanswered:?}"
        );
        drop(unanswered);
        let report = t.try_finish().expect_err("nothing was checked");
        assert_eq!(
            report.skipped.as_deref(),
            Some(
                "the tester is poisoned: read had no answer; a call that had no answer may have \
                 run in the application"
            )
        );
    }

    /// A connection that reads no frame in process, as a device's does, writes no capture of a
    /// raised step and says so.
    ///
    /// Fails if the writer names a directory it did not write, or writes the frame of another
    /// connection.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_connection_without_a_frame_says_so() {
        let root = tempfile::tempdir().expect("a scratch directory");
        let connection = Headless::mount(Text::new("Hello"), &TestWindow::default());
        let window = connection.window_id();
        let mut t = Tester::over(FramelessConnection::new(connection), window);
        t.capture = CaptureSite::under(root.path(), false);
        let refused = t.try_tap(&find::text("Absent"));
        let step = refused
            .as_ref()
            .expect_err("nothing matches")
            .diagnosis()
            .step;
        drop(refused);
        let capture = t.write_capture(step);
        assert_eq!(capture, StepCapture::NoFrame);
        assert_eq!(
            capture.to_string(),
            "none: the connection reads no frame in process"
        );
        assert_eq!(
            std::fs::read_dir(root.path())
                .expect("the root is readable")
                .count(),
            0,
            "nothing was written"
        );
        t.finish();
    }

    /// With every step's capture on, a returning step whose write panics still returns and logs
    /// the failed write, and the tester's end runs clean: the write and its log run contained.
    ///
    /// Fails if a returning step's capture write unwinds the step, poisons the tester or logs
    /// nothing.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_returning_step_whose_write_panics_still_returns() {
        let root = tempfile::tempdir().expect("a scratch directory");
        let connection = Headless::mount(Text::new("Hello"), &TestWindow::default());
        let window = connection.window_id();
        let mut t = Tester::over(PanickingCapture::new(connection), window);
        t.capture = CaptureSite::under(root.path(), true);
        let ((), log) = crate::log_capture::capture(|| {
            let _node = t.read(&find::text("Hello"));
            t.tap(&find::text("Hello"));
        });
        assert_eq!(
            log.count_containing("the capture of a step that returned"),
            2,
            "each returning step logs its panicked write: {}",
            log.render_at_least(tracing::Level::TRACE)
        );
        t.finish();
    }

    /// A subscriber whose every event from the scenario tester panics, and which takes no other.
    struct PanicsOnScenarioEvent;

    impl tracing::Subscriber for PanicsOnScenarioEvent {
        fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
            metadata.target().starts_with("flui_testing::scenario")
        }

        fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
            tracing::span::Id::from_u64(1)
        }

        fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}

        fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}

        fn event(&self, _: &tracing::Event<'_>) {
            panic!("the subscriber panics on the tester's event");
        }

        fn enter(&self, _: &tracing::span::Id) {}

        fn exit(&self, _: &tracing::span::Id) {}
    }

    /// A returning step whose failed capture write is logged to a subscriber that panics still
    /// returns: a subscriber is user code, and the log runs contained.
    ///
    /// Fails if the subscriber's panic unwinds the step.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_returning_step_whose_log_panics_still_returns() {
        let root = tempfile::tempdir().expect("a scratch directory");
        let connection = Headless::mount(Text::new("Hello"), &TestWindow::default());
        let window = connection.window_id();
        let mut t = Tester::over(PanickingCapture::new(connection), window);
        t.capture = CaptureSite::under(root.path(), true);
        tracing::subscriber::with_default(PanicsOnScenarioEvent, || {
            let _node = t.read(&find::text("Hello"));
            t.tap(&find::text("Hello"));
        });
        t.finish();
    }

    /// With every step's capture on under a root the test's directory cannot be made in, the
    /// tester says so once, at its mount, and a step that returns writes and logs nothing.
    ///
    /// Fails if the refusal goes unsaid, or each returning step logs it again.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_refused_root_is_said_once_and_no_returning_step_logs_it() {
        let scratch = tempfile::tempdir().expect("a scratch directory");
        let root = scratch.path().join("a-file");
        std::fs::write(&root, "").expect("a file where the root would be");
        // The test's first place, so a root the environment names does not take its number.
        let (site, mounted) = crate::log_capture::capture(|| CaptureSite::under(&root, true));
        assert!(
            matches!(site.directory(1, ""), Err(StepCapture::Refused { .. })),
            "a file is no root: {:?}",
            site.directory(1, "")
        );
        let mut t = Tester::mount(Text::new("Hello"));
        t.capture = site;
        let ((), stepped) = crate::log_capture::capture(|| {
            let _node = t.read(&find::text("Hello"));
        });
        assert_eq!(
            mounted.count_containing("every step's capture is off"),
            1,
            "{}",
            mounted.render_at_least(tracing::Level::TRACE)
        );
        assert_eq!(
            stepped.count_containing("the capture of a step that returned"),
            0,
            "{}",
            stepped.render_at_least(tracing::Level::TRACE)
        );
    }

    /// A capture whose write panics is the outcome `Panicked`, named in the diagnosis, and the
    /// step raises its own failure: the write runs contained after the failure is built.
    ///
    /// Fails if the write's panic replaces the verb's, or if the diagnosis calls the capture
    /// written.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_write_that_panics_leaves_the_failure_raised() {
        use flui_foundation::panic::{FirstPanic, discard_payload, payload_text};

        let root = tempfile::tempdir().expect("a scratch directory");
        let mut first = FirstPanic::new();
        let returned = first.contain(|| {
            let connection = Headless::mount(Text::new("Hello"), &TestWindow::default());
            let window = connection.window_id();
            let mut t = Tester::over(PanickingCapture::new(connection), window);
            t.capture = CaptureSite::under(root.path(), false);
            t.tap(&find::text("Absent"));
        });
        assert!(returned.is_none(), "the tap raised");
        let payload = first.into_payload().expect("a raise is a panic");
        let message = payload_text(payload.as_ref())
            .expect("a raise panics with its message")
            .to_owned();
        discard_payload(payload);
        assert!(message.contains("nothing matches"), "{message}");
        let line = message
            .lines()
            .find_map(|line| line.strip_prefix("The frame's capture: "))
            .unwrap_or_else(|| panic!("no capture line in {message:?}"));
        assert!(
            line.starts_with("not written to ")
                && line.ends_with(": the write panicked: the capture hook failed"),
            "{line}"
        );
    }
}
