//! `flui check`: one run that says what is wrong with an application and where it is slow.
//!
//! The application is built once and started. An exploration (`flui_driver::Explore`) taps, types and
//! scrolls through it, audits each screen it comes by (`audit.screen`), each different one with text of
//! twice its size too, and after each step the app was waited for this command asks it what the step
//! cost (`perf.stop`: the frames, the views that built).
//! A step the exploration hurries past is measured together with the one after it.
//! Then the ways that led back are gone again and again, and the heap is read after each (`app.memory`).
//! What comes back is one [`Report`]: a score, the failures with the steps that reach them, the steps
//! whose frames ran late, the views that build because their parent did and are never skipped, the
//! defects of the screens, the ways there and back that leave memory behind. Beside them it reads the
//! trees of the screens (`inspect`) for elements that another shape would spare.

mod against;
mod report;
mod served;

pub(super) use served::checker;

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::io::{self, Write as _};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use flui_driver::explore::{Exploration, Progress, SearchStep};
use flui_driver::spare::Spares;
use flui_driver::{Driver, Explore, Interrupt, Launch};

use flui_protocol::check::CheckedWork;
use flui_protocol::emulation::TextScale;
use flui_protocol::inspect::{InspectLevel, InspectParams, InspectReading};
use flui_protocol::locator::Locator;
use flui_protocol::method::{
    InspectRenderTree, InspectWidgetTree, PerfExplain, PerfStart, PerfStop,
};
use flui_protocol::perf::{FrameCost, PerfExplainParams, PerfReport, PerfStartParams, ViewCost};
use flui_protocol::session::WindowParams;
use flui_protocol::tree::WindowId;

use self::against::{Earlier, Keep};
use self::report::{Frames, Report, SlowStep, StepReport, ViewAt};
use crate::build::platform::BuildUnit;
use crate::commands::drive::trace::printable;
use crate::commands::run::BuildOf;
use crate::commands::run::built_app::{BuiltApp, Heap};
use crate::error::{CliError, CliResult};
use crate::{interrupt, ui};

/// The frames a step's span keeps, slowest first: every frame of a step short of an animation that
/// runs for a second.
const FRAMES_KEPT: u32 = 64;

/// The views a step's span names, by the time their builds took.
const VIEWS_KEPT: u32 = 16;

/// Of the time of a check, the part that reading the trees of its screens may take: one in this many.
const READING_TAKES_ONE_IN: u32 = 20;

/// How many failures a check looks for.
const FAILURES: usize = 3;

/// What `flui check` was asked for.
#[derive(Debug)]
pub(crate) struct CheckArgs {
    /// The example checked in place of the package's binary.
    pub(crate) example: Option<String>,
    /// The package whose binary is checked.
    pub(crate) package: Option<String>,
    /// The seed the steps are chosen from.
    pub(crate) seed: u64,
    /// The most steps taken.
    pub(crate) steps: u32,
    /// The time after which no step is taken.
    pub(crate) lasting: Duration,
    /// The score below which the check fails.
    pub(crate) min_score: Option<u8>,
    /// The report of an earlier check this one is held against.
    pub(crate) against: Option<PathBuf>,
    /// The file the report is kept in.
    pub(crate) save: Option<PathBuf>,
    /// What the app is started with.
    pub(crate) args: Vec<String>,
}

impl CheckArgs {
    /// The command that takes the same steps again, as a POSIX shell reads it.
    fn repeated(&self) -> String {
        let mut words = vec!["flui".to_owned(), "check".to_owned()];
        if let Some(example) = &self.example {
            words.extend(["--example".to_owned(), quoted(example)]);
        }
        if let Some(package) = &self.package {
            words.extend(["--package".to_owned(), quoted(package)]);
        }
        words.extend([
            "--seed".to_owned(),
            self.seed.to_string(),
            "--steps".to_owned(),
            self.steps.to_string(),
            "--for".to_owned(),
            format!("{}s", self.lasting.as_secs()),
        ]);
        if !self.args.is_empty() {
            words.push("--".to_owned());
            words.extend(self.args.iter().map(|arg| quoted(arg)));
        }
        words.join(" ")
    }
}

/// `word` as one word of a POSIX shell.
fn quoted(word: &str) -> String {
    let is_plain = |c: char| c.is_ascii_alphanumeric() || "_-./=:,@%+".contains(c);
    if !word.is_empty() && word.chars().all(is_plain) {
        word.to_owned()
    } else {
        format!("'{}'", word.replace('\'', "'\\''"))
    }
}

/// What a span of frames came to.
struct FrameSpanStats {
    report: PerfReport,
    /// What the longest of its frames spent the most time of its own on, where the app told it.
    longest: Option<CheckedWork>,
}

/// The app, as the check asks it about a window.
trait CheckedApp {
    /// Opens a span of frames; whether the app did.
    fn start(&mut self, window: WindowId) -> bool;
    /// Closes the span, for what it measured; `None` where the app has none or does not answer.
    fn stop(&mut self, window: WindowId) -> Option<FrameSpanStats>;
    /// The widget tree and the render tree of what the window shows; `None` where the app does not answer.
    fn trees(&mut self, window: WindowId) -> Option<[InspectReading; 2]>;
}

impl CheckedApp for Driver {
    fn start(&mut self, window: WindowId) -> bool {
        let mut start = PerfStartParams::new(window);
        start.worst = Some(FRAMES_KEPT);
        start.views = Some(VIEWS_KEPT);
        start.timeline = Some(true);
        self.call::<PerfStart>(start).is_ok()
    }

    fn stop(&mut self, window: WindowId) -> Option<FrameSpanStats> {
        // The time line goes with its span, so it is read first.
        let told = self.call::<PerfExplain>(PerfExplainParams::new(window));
        let report = self.call::<PerfStop>(WindowParams::new(window)).ok()?;
        let longest = told.ok().and_then(|told| {
            // The report's times are the owners' work alone, and so is the frame that it names.
            let work = |frame: &FrameCost| frame.parts.work_ms();
            let frames = told.slowest.into_iter();
            let frame = frames.max_by(|one, other| work(one).total_cmp(&work(other)))?;
            let most = frame.work.into_iter().next()?;
            let (name, place) = (most.name, most.created_at);
            Some(CheckedWork::new(most.kind, name, place, most.own_ms))
        });
        Some(FrameSpanStats { report, longest })
    }

    fn trees(&mut self, window: WindowId) -> Option<[InspectReading; 2]> {
        let renders = InspectParams::new(window);
        // Where a widget is created is a field of this level.
        let mut widgets = renders.clone();
        widgets.level = InspectLevel::Debug;
        Some([
            self.call::<InspectWidgetTree>(widgets).ok()?,
            self.call::<InspectRenderTree>(renders).ok()?,
        ])
    }
}

/// A step of the search the app is looked at after.
#[derive(Debug)]
struct After {
    /// Its number among the steps of the search.
    number: u32,
    /// What it did, as the exploration words it.
    action: String,
    /// Whether the app was waited for after it.
    is_awaited: bool,
}

impl After {
    fn of(search_step: &SearchStep<'_>) -> Self {
        Self {
            number: search_step.number,
            action: match search_step.step {
                Some(step) => step.to_string(),
                None => "wait for the app".to_owned(),
            },
            is_awaited: search_step.is_awaited,
        }
    }
}

/// A span of frames that is open in the app.
#[derive(Debug)]
struct Span {
    /// The window it measures, which closes it: a step may have led to another window.
    window: WindowId,
    opened: Instant,
    /// The steps taken while it is open, as the exploration words them: the one it is closed after,
    /// and before it those the app was not waited for.
    actions: Vec<String>,
}

/// What the steps of a run came to.
#[derive(Debug, Default)]
struct StepSummary {
    span: Option<Span>,
    frames: Frames,
    slow: Vec<SlowStep>,
    views: BTreeMap<(String, Option<String>), ViewCost>,
    spares: Spares,
    /// When the app was looked at first, and the time that reading its trees took since.
    since: Option<Instant>,
    reading: Duration,
}

impl StepSummary {
    /// Reads the trees of what `window` shows, as long as the readings take a small part of the check: the
    /// app answers nothing else meanwhile, and the same screen comes again and again.
    fn read(&mut self, window: WindowId, app: &mut impl CheckedApp) {
        let asked = Instant::now();
        let since = *self.since.get_or_insert(asked);
        if self.reading * READING_TAKES_ONE_IN > asked.duration_since(since) {
            return;
        }
        if let Some([widgets, renders]) = app.trees(window) {
            self.spares.take(&widgets, &renders);
        }
        self.reading += asked.elapsed();
    }

    /// Takes in what `app` says of `window` `after` a step. With none, it is measured afresh: as a run opens,
    /// and once the exploration has audited the screen, which costs the app time and frames of its own.
    fn look(&mut self, window: WindowId, after: Option<After>, app: &mut impl CheckedApp) {
        match after {
            // The app the last span was opened in is gone, or did what no step of the search asked for.
            None => {
                self.span = None;
                self.read(window, app);
            }
            Some(tried) => {
                if let Some(span) = &mut self.span {
                    span.actions.push(tried.action);
                }
                // The app may still be drawing what the step led to: its frames are the next step's
                // too.
                if !tried.is_awaited {
                    return;
                }
                let cost = self
                    .span
                    .take()
                    .and_then(|span| Some((app.stop(span.window)?, span)));
                match cost {
                    Some((cost, span)) => self.cost(tried.number, span, cost),
                    None => self.frames.unmeasured += 1,
                }
            }
        }
        // A span the app still holds, one whose end it never heard asked for, refuses the next:
        // it is ended unread.
        let is_open = app.start(window) || (app.stop(window).is_some() && app.start(window));
        self.span = is_open.then(|| Span {
            window,
            opened: Instant::now(),
            actions: Vec::new(),
        });
    }

    /// Takes in the frames and builds of `span`, closed after step `number`.
    fn cost(&mut self, number: u32, span: Span, frame_span_stats: FrameSpanStats) {
        let FrameSpanStats {
            report: cost,
            longest,
        } = frame_span_stats;
        let late_ms = self.frames.take(&cost, span.opened.elapsed());
        if late_ms > 0.0 || cost.dropped.is_some_and(|dropped| dropped > 0) {
            self.slow.push(SlowStep {
                step: number,
                action: span.actions.join(", then "),
                worst_ms: cost.frame_time.max,
                late_ms,
                frames: cost.frames,
                dropped: cost.dropped,
                longest,
                costliest_view: cost.views.first().map(|view| ViewAt {
                    view: view.view.clone(),
                    created_at: view.created_at.clone(),
                    ms: view.ms,
                }),
            });
        }
        for view in cost.views {
            let total = self
                .views
                .entry((view.type_name.clone(), view.created_at.clone()))
                .or_insert_with(|| ViewCost::new(view.view.clone(), view.type_name.clone()));
            total.created_at.clone_from(&view.created_at);
            total.builds += view.builds;
            total.skips += view.skips;
            total.ms += view.ms;
            for cause in view.causes {
                match total.causes.iter_mut().find(|had| had.cause == cause.cause) {
                    Some(had) => had.builds += cause.builds,
                    None => total.causes.push(cause),
                }
            }
            if total.uncompared.is_none() {
                total.uncompared = view.uncompared;
            }
        }
    }
}

/// What a check does with an application that was built for it.
#[derive(Debug)]
struct Search<'a> {
    seed: u64,
    /// The most steps taken.
    steps: u32,
    /// The time after which no step is taken, and as long again at most for the ways there and back.
    lasting: Duration,
    /// What is left alone, and all within it.
    avoid: &'a [Locator],
    /// What the app is started with.
    args: &'a [String],
    /// The time each failure found is shortened for at most.
    shortening: Duration,
    /// The most failures it goes on for: those the check it is held against had must not end it before
    /// it comes upon a new one.
    failures: usize,
}

/// What a [`Search`] came to.
struct SearchOutcome {
    explored: Exploration,
    step_report: StepReport,
    lasted: Duration,
}

impl Search<'_> {
    /// Explores `app` and looks at it after each step, until `stop` is raised at the latest.
    fn of(
        &self,
        app: &BuiltApp,
        stop: &Interrupt,
        watch: impl FnMut(&Progress),
    ) -> flui_driver::Result<SearchOutcome> {
        let started = Instant::now();
        let seen = RefCell::new(StepSummary::default());
        let launch = || {
            let fresh = app.launch().quiet().interruptible(stop);
            Driver::launch(self.args.iter().fold(fresh, Launch::arg))
        };
        let mut explore = Explore::new(launch)
            .seed(self.seed)
            .steps(self.steps)
            .lasting(self.lasting)
            .shortening_for(self.shortening)
            .repeating_for(self.lasting)
            .failures(self.failures)
            .audits([])
            .at_larger_text(TextScale::DOUBLE)
            .interruptible(stop)
            .watch(watch)
            .see_each_step(|sight, driver| {
                let after = sight.after.as_ref().map(After::of);
                seen.borrow_mut().look(sight.window, after, driver);
            });
        if !self.avoid.is_empty() {
            explore =
                explore.avoid(|node| self.avoid.iter().any(|locator| locator.describes(node)));
        }
        let explored = explore.run()?;
        let seen = seen.into_inner();
        Ok(SearchOutcome {
            explored,
            step_report: StepReport {
                frames: seen.frames,
                slow: seen.slow,
                views: seen.views.into_values().collect(),
                spares: seen.spares.told(),
            },
            lasted: started.elapsed(),
        })
    }
}

/// Checks the application of the project in the working directory.
///
/// # Errors
///
/// [`CliError::BuildFailed`]; [`CliError::Refused`] when the app does not start, when a file asked for
/// cannot be read or kept, when the check found a
/// failure (held against an earlier check, one that check had not, a new kind of defect or a way that keeps
/// memory since), and when
/// the score is under the one asked for.
pub(crate) fn execute(asked: &CheckArgs) -> CliResult<()> {
    // Before the build, which takes minutes.
    let earlier = asked.against.as_deref().map(Earlier::read).transpose()?;
    let keep = (asked.save.as_deref())
        .map(|file| Keep::into(file, asked.against.as_deref()))
        .transpose()?;
    let unit = match (&asked.example, &asked.package) {
        (Some(example), _) => BuildUnit::Example(example.clone()),
        (None, Some(package)) => BuildUnit::Package(package.clone()),
        (None, None) => BuildUnit::DefaultBinary,
    };
    let app = BuiltApp::build(
        &unit,
        ui::policy().verbosity == ui::Verbosity::Verbose,
        Heap::Counted,
        &BuildOf::Run,
    )?;
    if let Some(earlier) = &earlier {
        earlier.check_same_app(app.package(), app.name())?;
    }
    let spinner = ui::spinner();
    spinner.start("Checking");
    let search = Search {
        seed: asked.seed,
        steps: asked.steps,
        lasting: asked.lasting,
        avoid: &[],
        args: &asked.args,
        shortening: asked.lasting,
        failures: FAILURES + earlier.as_ref().map_or(0, Earlier::failures),
    };
    let search_outcome = search
        .of(&app, interrupt::for_calls(), |progress| {
            spinner.say(match (progress.shortening, progress.rounds) {
                (Some(steps), _) => format!("Shortening a failure: {steps} steps reach it"),
                (None, rounds @ 1..) => {
                    format!("Checking what stays in memory: {rounds} rounds there and back")
                }
                (None, 0) => format!(
                    "Checking: {} steps, {} screens",
                    progress.steps, progress.screens
                ),
            });
        })
        .map_err(|error| {
            if interrupt::is_ending() {
                spinner.stop("Interrupted");
                return CliError::Interrupted;
            }
            spinner.error("The app cannot be checked");
            CliError::Refused(printable(&error))
        })?;
    spinner.stop(format!(
        "Checked in {:.0} s",
        search_outcome.lasted.as_secs_f64()
    ));
    let explored = search_outcome.explored;
    let mut report = Report::new(
        app.name(),
        app.package(),
        asked.repeated(),
        search_outcome.lasted,
        &explored,
        search_outcome.step_report,
    );
    if let Some(earlier) = &earlier {
        report.hold_against(earlier);
    }
    if ui::is_json() {
        ui::emit("check.report", &report);
    } else {
        // It names elements and views by what the app shows.
        let mut text = String::new();
        for line in report.to_string().lines() {
            text.push_str(&printable(&line));
            text.push('\n');
        }
        let mut out = io::stdout().lock();
        match out.write_all(text.as_bytes()).and_then(|()| out.flush()) {
            Err(error) if error.kind() == io::ErrorKind::BrokenPipe => {}
            written => written?,
        }
    }
    if interrupt::is_ending() {
        return Err(CliError::Interrupted);
    }
    if let Some(keep) = &keep {
        keep.write(&report, &explored)?;
    }
    if let Some(against) = report.against() {
        against.verdict()?;
        return verdict(0, report.score.total, asked.min_score);
    }
    verdict(explored.found.len(), report.score.total, asked.min_score)
}

/// How a check with `failures` failures and this `score` ends, for a script that asked for `least`.
fn verdict(failures: usize, score: u8, least: Option<u8>) -> CliResult<()> {
    match (failures, least) {
        (0, Some(least)) if score < least => Err(CliError::Refused(format!(
            "the check scored {score}, under the {least} asked for"
        ))),
        (0, _) => Ok(()),
        (1, _) => Err(CliError::Refused("the check found a failure".into())),
        (many, _) => Err(CliError::Refused(format!(
            "the check found {many} failures"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use flui_protocol::inspect::{InspectField, InspectNode, InspectValue};
    use flui_protocol::perf::{BuildCause, CauseCount};
    use flui_protocol::tree::Preorder;

    use super::report::tests::{span, view};
    use super::*;

    fn asked(args: &[&str]) -> CheckArgs {
        CheckArgs {
            example: Some("counter".to_owned()),
            package: None,
            seed: 7,
            steps: 40,
            lasting: Duration::from_secs(90),
            min_score: None,
            against: None,
            save: None,
            args: args.iter().map(|&arg| arg.to_owned()).collect(),
        }
    }

    /// A failure fails the check whatever the score; without one only a score under the one asked
    /// for does.
    #[test]
    fn a_check_fails_for_a_failure_or_a_score_under_the_one_asked_for() {
        let said = |failures, score, least| match verdict(failures, score, least) {
            Ok(()) => String::new(),
            Err(CliError::Refused(why)) => why,
            Err(other) => panic!("{other:?}"),
        };
        assert_eq!(said(0, 0, None), "");
        assert_eq!(said(0, 80, Some(80)), "");
        assert_eq!(
            said(0, 79, Some(80)),
            "the check scored 79, under the 80 asked for"
        );
        assert_eq!(said(1, 100, None), "the check found a failure");
        assert_eq!(said(1, 100, Some(0)), "the check found a failure");
        assert_eq!(said(3, 10, Some(90)), "the check found 3 failures");
    }

    /// The command that takes the steps again names all that chose them, the time among it, and an
    /// argument of the app stays one word of a shell.
    #[test]
    fn the_same_steps_again_take_everything_that_chose_them() {
        assert_eq!(
            asked(&[]).repeated(),
            "flui check --example counter --seed 7 --steps 40 --for 90s"
        );
        assert_eq!(
            asked(&["--user", "Ada Lovelace", "it's", ""]).repeated(),
            "flui check --example counter --seed 7 --steps 40 --for 90s -- --user 'Ada Lovelace' \
             'it'\\''s' ''"
        );
    }

    /// `report` of an app that told no time line.
    fn measured(report: PerfReport) -> FrameSpanStats {
        FrameSpanStats {
            report,
            longest: None,
        }
    }

    fn open(actions: &[&str]) -> Span {
        Span {
            window: WindowId::nth(1).expect("a window"),
            opened: Instant::now(),
            actions: actions.iter().map(|&action| action.to_owned()).collect(),
        }
    }

    /// A span with a late frame is a slow step named by every step taken while it was open, and its
    /// views add up over the spans, cause by cause.
    #[test]
    fn a_span_is_charged_to_the_steps_taken_while_it_was_open() {
        let mut seen = StepSummary::default();
        seen.cost(1, open(&["tap a"]), measured(span(&[4.0])));
        assert!(seen.slow.is_empty(), "no frame ran late: {:?}", seen.slow);

        let mut late = span(&[30.0]);
        late.dropped = None;
        late.views = vec![view("shop::Row", BuildCause::ParentUpdate, 2, Some("enum"))];
        seen.cost(3, open(&["tap b", "tap c"]), measured(late.clone()));
        late.views[0]
            .causes
            .push(CauseCount::new(BuildCause::StateChange, 1));
        seen.cost(4, open(&["tap d"]), measured(late));
        let [slow, _] = seen.slow.as_slice() else {
            panic!("two slow steps: {:?}", seen.slow);
        };
        assert_eq!((slow.step, slow.action.as_str()), (3, "tap b, then tap c"));
        assert_eq!(slow.dropped, None, "the window did not say");
        assert!((slow.late_ms - 20.0).abs() < 1e-9, "{slow:?}");
        assert_eq!(
            slow.costliest_view.as_ref().map(|view| view.view.as_str()),
            Some("Row")
        );
        let [row] = seen
            .views
            .into_values()
            .collect::<Vec<_>>()
            .try_into()
            .expect("one view");
        assert_eq!(row.builds, 4);
        assert_eq!(
            row.causes,
            [
                CauseCount::new(BuildCause::ParentUpdate, 4),
                CauseCount::new(BuildCause::StateChange, 1)
            ]
        );
    }

    /// The widget tree of a screen with sixty times a wrapper in a wrapper, as the application creates them.
    fn sixty_chains() -> InspectReading {
        let node = |kind: &str| {
            let mut node = InspectNode::new("v1".parse().expect("a handle"), kind);
            let place = InspectValue::Str("src/shop.rs:20:9".to_owned());
            node.fields.push(InspectField::new("created_at", place));
            node
        };
        let chains = (0..60).map(|_| {
            let inner = Preorder::leaf(node("Padding"));
            Preorder::under(node("SizedBox"), [inner])
        });
        let mut reading = InspectReading::default();
        reading.nodes = Preorder::under(node("Column"), chains);
        reading
    }

    /// An app that answers from a script, and keeps what it was asked.
    #[derive(Default)]
    struct Scripted {
        asked: Vec<String>,
        /// The windows with a span open.
        open: std::collections::BTreeSet<WindowId>,
        /// The windows whose trees were read.
        trees: Vec<WindowId>,
    }

    impl CheckedApp for Scripted {
        fn start(&mut self, window: WindowId) -> bool {
            self.asked.push(format!("start {window}"));
            self.open.insert(window)
        }

        fn trees(&mut self, window: WindowId) -> Option<[InspectReading; 2]> {
            self.trees.push(window);
            Some([sixty_chains(), InspectReading::default()])
        }

        fn stop(&mut self, window: WindowId) -> Option<FrameSpanStats> {
            self.asked.push(format!("stop {window}"));
            self.open.remove(&window).then(|| measured(span(&[30.0])))
        }
    }

    /// The trees of a screen are read as a run opens and after an audit, never after a step, and not again
    /// while the readings took more than their part of the check.
    #[test]
    fn the_trees_of_the_screens_are_read_in_a_small_part_of_the_time() {
        let window = WindowId::nth(1).expect("a window");
        let mut app = Scripted::default();
        let mut seen = StepSummary::default();
        seen.look(window, None, &mut app);
        assert_eq!(app.trees, [window]);
        seen.reading = Duration::ZERO;
        seen.look(window, Some(after(1, "tap a", true)), &mut app);
        assert_eq!(app.trees, [window], "after a step");
        seen.reading = Duration::from_secs(1);
        seen.look(window, None, &mut app);
        assert_eq!(app.trees, [window], "too soon");
        seen.since = seen
            .since
            .and_then(|since| since.checked_sub(Duration::from_secs(60)));
        seen.look(window, None, &mut app);
        assert_eq!(app.trees, [window, window]);
        let told = seen.spares.told();
        assert_eq!(told.len(), 1, "what was read is taken in: {told:?}");
    }

    fn after(number: u32, action: &str, is_awaited: bool) -> After {
        After {
            number,
            action: action.to_owned(),
            is_awaited,
        }
    }

    /// A span is closed on the window it was opened on, after the step the app was waited for: a step
    /// that led to another window is still measured, and a hurried one is measured with the next.
    #[test]
    fn a_span_is_closed_on_its_own_window_once_the_app_was_waited_for() {
        let [one, two] = [1, 2].map(|n| WindowId::nth(n).expect("a window"));
        let mut app = Scripted::default();
        let mut seen = StepSummary::default();
        seen.look(one, None, &mut app);
        seen.look(one, Some(after(1, "tap a", false)), &mut app);
        assert_eq!(app.asked, [format!("start {one}")]);
        // The step opened a second window.
        seen.look(two, Some(after(2, "tap b", true)), &mut app);
        assert_eq!(
            app.asked[1..],
            [format!("stop {one}"), format!("start {two}")]
        );
        let [slow] = seen.slow.as_slice() else {
            panic!("one slow step: {:?}", seen.slow);
        };
        assert_eq!((slow.step, slow.action.as_str()), (2, "tap a, then tap b"));
        assert_eq!(seen.frames.unmeasured, 0);
        // The exploration audits the screen the step led to: what the app did for that is no step's.
        seen.look(two, None, &mut app);
        let again = [
            format!("start {two}"),
            format!("stop {two}"),
            format!("start {two}"),
        ];
        assert_eq!(app.asked[3..], again);
        assert_eq!((seen.slow.len(), seen.frames.unmeasured), (1, 0));
    }

    /// What the app does not answer is counted and not guessed: a span it lost, and a span
    /// it still holds from a start it was never heard to answer, which is ended unread.
    #[test]
    fn what_the_app_does_not_answer_is_counted() {
        let one = WindowId::nth(1).expect("a window");
        let mut app = Scripted::default();
        let mut seen = StepSummary::default();
        seen.look(one, None, &mut app);
        // The app lost the span.
        app.open.clear();
        seen.look(one, Some(after(1, "tap a", true)), &mut app);
        assert_eq!(seen.frames.unmeasured, 1);
        assert!(seen.slow.is_empty(), "{:?}", seen.slow);

        // A fresh run of the app: the span of the one before is not asked for.
        let mut fresh = Scripted::default();
        // It holds a span nobody here knows of.
        fresh.open.insert(one);
        seen.look(one, None, &mut fresh);
        assert_eq!(
            fresh.asked,
            [
                format!("start {one}"),
                format!("stop {one}"),
                format!("start {one}")
            ]
        );
        seen.look(one, Some(after(2, "wait for the app", true)), &mut fresh);
        assert_eq!(seen.frames.unmeasured, 1, "the span was open again");
        assert_eq!(
            seen.slow.last().map(|slow| slow.action.as_str()),
            Some("wait for the app")
        );
    }
}
