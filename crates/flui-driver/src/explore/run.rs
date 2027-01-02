//! One run of the app under an exploration: it takes a step, waits for the window to settle, and says
//! what must hold and does not.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use flui_protocol::act::{Actionability, ActionabilityParams};
use flui_protocol::arguments::ArgumentValues;
use flui_protocol::error::Retry;
use flui_protocol::geometry::{LogicalPoint, LogicalRect};
use flui_protocol::locator::Locator;
use flui_protocol::method::{self, Method as _};
use flui_protocol::session::{Empty, WindowParams};
use flui_protocol::trail::{TrailEntry, TrailEntryId, TrailKind, TrailParams};
use flui_protocol::tree::{ElementRef, Node, Tree, WindowId};

use super::screen::{self, LeftAlone, Mix, WindowView};
use super::step::{Act, Gesture, LocatorName, Step};
use super::violation::{self, StepRefusal, Violation};
use super::{Condition, Conditions, Takes};
use crate::compose;
use crate::driver::Driver;
use crate::error::{AwaitedCondition, Error, Result};
use crate::window::Window;

/// The most entries of the trail read after one step, several alike as one.
const TRAIL_ENTRIES: u32 = 1000;

/// How often what a step came to is read again where the app was busy, or a window came or went
/// meanwhile.
pub(super) const READS: u32 = 5;

/// A place of the application's code a step can reach: a handler, a write to a signal, a view built
/// again, a mark.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Place(pub(super) String);

/// The app running, as the last step left it.
pub(super) struct RunningApp<'r, 'a> {
    driver: Driver,
    /// How many windows the app had open when it was last read.
    windows: usize,
    /// The window steps are taken in: the one opened last.
    window: WindowId,
    pub(super) tree: Tree,
    /// The last entry read of each window's log.
    logged: BTreeMap<WindowId, u64>,
    /// The last entry read of the app's trail.
    trail: Option<TrailEntryId>,
    /// The places of the application's code that ran since they were last taken.
    places: BTreeSet<Place>,
    /// The values the last step gave its operation.
    values: ArgumentValues,
    /// What ran since the last step was taken.
    step_trail: StepTrail,
    /// How long a step waits for its element, and for the window to settle after it.
    patience: Duration,
    conditions: &'r Conditions<'a>,
    /// The test's own conditions, made for this run, by their names.
    held: Vec<(&'r str, Box<Condition<'a>>)>,
}

/// What came of starting the app.
pub(super) enum StartOutcome<'r, 'a> {
    Run(Box<RunningApp<'r, 'a>>),
    /// Something is wrong before anything is done.
    Wrong(Violation),
}

/// What came of a step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Came {
    /// It would have reached what is left alone, and was not tried.
    Barred,
    /// It could not be taken on this screen, and something may have gone wrong while it was tried.
    Missed(Option<Violation>),
    /// The app refused the values it was given, and nothing was done.
    Refused,
    /// The app ended as an app does, opened a dialog of the system, or left what the exploration stays
    /// within.
    Left,
    /// Something is wrong.
    Wrong(Violation),
    /// It was taken, and all that must hold does.
    Taken {
        /// Whether nothing at all came of it: no code ran, the application's or the framework's, and
        /// the tree is as it was. Never when the app does not say what code ran.
        is_silent: bool,
    },
}

/// What an exploration ends with that whoever waits for it gave up.
pub(super) fn interrupted() -> Error {
    Error::Timeout {
        awaited: AwaitedCondition::Agent,
        effect: None,
        message: "the exploration was interrupted".to_owned(),
        retry: Retry::Soon,
    }
}

/// What the app's trail says ran in the time of a step.
#[derive(Debug, Default)]
struct StepTrail {
    /// Where the application's last handler was given.
    handler: Option<String>,
    /// Whether any code did, the application's or the framework's; so it is taken where the app does
    /// not say.
    any: bool,
}

impl<'r, 'a> RunningApp<'r, 'a> {
    /// See that all is well in the app of `driver` before the first step.
    pub(super) fn open(
        driver: Driver,
        patience: Duration,
        conditions: &'r Conditions<'a>,
    ) -> Result<StartOutcome<'r, 'a>> {
        let held = conditions.held.iter();
        let mut run = Self {
            driver,
            windows: 1,
            window: WindowId::nth(1).ok_or_else(|| Error::not_found("the app has no window"))?,
            tree: Tree::new(flui_protocol::tree::Preorder::new(), false),
            logged: BTreeMap::new(),
            trail: None,
            places: BTreeSet::new(),
            values: ArgumentValues::new(),
            step_trail: StepTrail::default(),
            patience,
            conditions,
            held: held.map(|(name, start)| (&**name, start())).collect(),
        };
        run.window = run.driver.top_window()?.id();
        let came = run.look();
        match run.unless_interrupted(came)? {
            Came::Wrong(violation) => Ok(StartOutcome::Wrong(violation)),
            Came::Left => Err(Error::not_found(
                "the app left before the exploration took a step",
            )),
            Came::Barred | Came::Missed(_) | Came::Refused | Came::Taken { .. } => {
                Ok(StartOutcome::Run(Box::new(run)))
            }
        }
    }

    /// What the window shows, and what it offers in `mix`.
    pub(super) fn window_view(&self, mix: &Mix) -> WindowView {
        screen::read(&self.tree, mix, self.left_alone().as_ref())
    }

    /// What is left alone of the tree last read; none where the exploration leaves nothing alone.
    fn left_alone(&self) -> Option<LeftAlone> {
        let avoid = self.conditions.avoid.as_deref()?;
        Some(LeftAlone::of(&self.tree, avoid))
    }

    pub(super) const fn window(&self) -> WindowId {
        self.window
    }

    /// How many windows the app had open when it was last read.
    pub(super) const fn windows(&self) -> usize {
        self.windows
    }

    pub(super) const fn driver(&mut self) -> &mut Driver {
        &mut self.driver
    }

    /// The places of the application's code that ran since the last call.
    pub(super) fn take_places(&mut self) -> BTreeSet<Place> {
        std::mem::take(&mut self.places)
    }

    /// The values the last step gave, one with arguments.
    pub(super) fn take_values(&mut self) -> ArgumentValues {
        std::mem::take(&mut self.values)
    }

    /// Take `step`. One that is `hurried` is not waited for, unless it is the last: what its handler came to
    /// is seen, and the step after it answers for the rest.
    pub(super) fn take(&mut self, step: &Step, is_last: bool) -> Result<Came> {
        let came = self.take_and_look(step, is_last);
        self.unless_interrupted(came)
    }

    /// What was read, unless whoever waits for the exploration has stopped: the calls they withdrew answer
    /// as those of an app that hangs do, and a condition fails with them.
    fn unless_interrupted(&self, came: Result<Came>) -> Result<Came> {
        if self.driver.is_interrupted() {
            return Err(interrupted());
        }
        came
    }

    fn take_and_look(&mut self, step: &Step, is_last: bool) -> Result<Came> {
        self.values = ArgumentValues::new();
        let conditions = self.conditions;
        if let Some(avoid) = conditions.avoid.as_deref() {
            return self.take_guarded(step, avoid);
        }
        let mut window = self.driver.window(self.window);
        let taken = step.values(&mut window, self.patience).and_then(|values| {
            self.values = values;
            step.take(&mut window, &self.values, self.patience)
        });
        match taken {
            Err(error) => self.refuse(error, step),
            Ok(()) if step.hurried && !is_last => {
                let came = self.glance();
                Ok(self.unless_asking(came))
            }
            Ok(()) => self.judge(),
        }
    }

    /// Take `step` where something is left alone, unless it would reach that. It is held against what the
    /// window shows at each frame it waits for its element, which may come up as what is left alone, and it is
    /// waited for whatever its haste, since the next one is held against what it came to.
    fn take_guarded(&mut self, step: &Step, avoid: &Takes<'a, Node>) -> Result<Came> {
        let (window, tree, values) = (self.window, &mut self.tree, &mut self.values);
        let deadline = self.driver.clock().saturating_add(self.patience);
        let taken = compose::until(&mut self.driver, window, deadline, |driver| {
            let mut window = driver.window(window);
            *tree = window.read()?;
            let left_alone = LeftAlone::of(tree, avoid);
            let reach = reach(&mut window, tree, step, &left_alone)?;
            // The app goes on between two questions: what was seen counts where nothing came up meanwhile that is
            // left alone.
            *tree = window.read()?;
            match reach {
                Reach::LeftAlone => return Ok(Ok(false)),
                // Not tried, for it may come up as what is left alone in the meantime.
                Reach::Nothing => return Ok(Err(Error::not_found("its element does not show"))),
                Reach::Clear if LeftAlone::of(tree, avoid) != left_alone => {
                    return Ok(Err(Error::not_found("what is left alone changed")));
                }
                Reach::Clear => {}
            }
            let taken = step.values(&mut window, Duration::ZERO).and_then(|given| {
                *values = given;
                step.take(&mut window, values, Duration::ZERO)
            });
            match taken {
                Ok(()) => Ok(Ok(true)),
                // Again only where none of it was done, as the tap is that gives a field the focus to type.
                Err(not_yet @ (Error::NotFound { .. } | Error::NotActionable { .. }))
                    if !not_yet.may_have_run() =>
                {
                    Ok(Err(not_yet))
                }
                Err(error) => Err(error),
            }
        });
        match taken.flatten() {
            Ok(true) => self.judge(),
            Ok(false) => Ok(Came::Barred),
            Err(error) => self.refuse(error, step),
        }
    }

    /// See what the step just taken came to.
    fn judge(&mut self) -> Result<Came> {
        let came = self.look()?;
        Ok(self.unless_asking(came))
    }

    /// What the step just taken came to. One that opened a dialog left the app: it is said of that
    /// step, not of the one the dialog would refuse next.
    fn unless_asking(&mut self, came: Came) -> Came {
        match came {
            Came::Taken { .. } if self.is_under_a_dialog() => Came::Left,
            came => came,
        }
    }

    /// Whether the window asks a person something. What cannot be read now is met by the next step.
    fn is_under_a_dialog(&mut self) -> bool {
        let window = WindowParams::new(self.window);
        self.driver.serves(method::WindowDialog::NAME)
            && (self.driver.call::<method::WindowDialog>(window))
                .is_ok_and(|dialog| dialog.open.is_some())
    }

    /// What `error`, answered to `step` or to what was asked before it, comes to.
    fn refuse(&mut self, error: Error, step: &Step) -> Result<Came> {
        // The values were chosen from what the operation takes as it is filled in: one may move the bounds of another,
        // and the app goes on between the question and the act.
        if matches!(error, Error::InvalidArgument { .. }) && !self.values.is_empty() {
            return Ok(match self.rest()? {
                Came::Missed(None) => Came::Refused,
                came => came,
            });
        }
        match self.read_refusal(error, step)? {
            // What it did before it was refused may have gone wrong all the same.
            None => Ok(match self.rest()? {
                // An answer that came too late: the step may have opened the dialog all the same.
                Came::Missed(None) if self.is_under_a_dialog() => Came::Left,
                came => came,
            }),
            Some(came) => Ok(came),
        }
    }

    /// Take no step, and see what the ones before it came to.
    pub(super) fn rest(&mut self) -> Result<Came> {
        let came = self.look();
        Ok(match self.unless_interrupted(came)? {
            Came::Taken { .. } => Came::Missed(None),
            Came::Wrong(violation) => Came::Missed(Some(violation)),
            came => came,
        })
    }

    /// What `error`, answered to `step`, comes to; none when the step was only not possible.
    fn read_refusal(&mut self, error: Error, step: &Step) -> Result<Option<Came>> {
        Ok(match violation::refused(error, &mut self.driver) {
            StepRefusal::Missed | StepRefusal::Busy(_) | StepRefusal::Late(_) => None,
            StepRefusal::Left => Some(Came::Left),
            StepRefusal::Wrong(violation) => Some(Came::Wrong(violation)),
            StepRefusal::Broke(error) => return Err(error),
            StepRefusal::FellThrough => {
                let Some(on) = step.element() else {
                    return Ok(None);
                };
                let mut window = self.driver.window(self.window);
                let offers_a_press = window.matches(on.clone()).is_ok_and(|found| {
                    found
                        .first()
                        .is_some_and(|found| screen::is_pressed(&found.node))
                });
                offers_a_press.then(|| {
                    Came::Wrong(Violation::OutOfReach {
                        element: LocatorName(on).to_string(),
                    })
                })
            }
        })
    }

    /// See whether the step just taken failed at once, and wait for nothing: a failure of its handler is told
    /// of that one, and not of the handler of the next step.
    fn glance(&mut self) -> Came {
        self.step_trail = StepTrail::default();
        let failed = self.read_trail().and_then(|()| {
            let windows = self.driver.windows()?;
            self.read_logs(windows)
        });
        match failed {
            Ok(Some(failed)) => Came::Wrong(failed),
            // What cannot be read now is met by the next step.
            Ok(None) | Err(_) => Came::Taken { is_silent: false },
        }
    }

    /// Wait for the window to settle and read what it came to.
    fn look(&mut self) -> Result<Came> {
        self.step_trail = StepTrail::default();
        let mut reads = 1;
        loop {
            let error = match self.read() {
                Ok(came) => return Ok(came),
                Err(error) => error,
            };
            match violation::refused(error, &mut self.driver) {
                StepRefusal::Left => return Ok(Came::Left),
                StepRefusal::Wrong(violation) => return Ok(Came::Wrong(violation)),
                StepRefusal::Late(message) => {
                    return Ok(Came::Wrong(Violation::Unresponsive { message }));
                }
                // No step was refused this: a window came or went between two of the reads.
                StepRefusal::Missed | StepRefusal::FellThrough if reads == READS => {
                    return Ok(Came::Left);
                }
                StepRefusal::Busy(error) if reads == READS => return Err(error),
                StepRefusal::Missed | StepRefusal::FellThrough | StepRefusal::Busy(_) => reads += 1,
                StepRefusal::Broke(error) => return Err(error),
            }
        }
    }

    fn read(&mut self) -> Result<Came> {
        let Some(windows) = self.settle()? else {
            return Ok(Came::Left);
        };
        self.read_trail()?;
        if let Some(failed) = self.read_logs(windows)? {
            return Ok(Came::Wrong(failed));
        }
        if self.driver.serves(method::SessionHolds::NAME) {
            let holds = self.driver.call::<method::SessionHolds>(Empty {})?;
            if let Some(held) = violation::still_held(holds) {
                return Ok(Came::Wrong(held));
            }
        }
        let tree = self.driver.window(self.window).read()?;
        let before = std::mem::replace(&mut self.tree, tree);
        if let Some(contradiction) = violation::contradiction(&self.tree) {
            return Ok(Came::Wrong(contradiction));
        }
        if let Some(within) = &self.conditions.within
            && !within(&self.tree)
        {
            return Ok(Came::Left);
        }
        for (name, holds) in &mut self.held {
            if let Err(message) = holds(&mut self.driver.window(self.window)) {
                let broken = Came::Wrong(Violation::Broken {
                    name: (*name).to_owned(),
                    message,
                });
                // Broken it is where the window is there to say so: an app that ended or hangs under the
                // condition's questions broke nothing, and a window that closed under them has left the one
                // below to be asked. Where it is only busy the condition is not asked again, for it may
                // remember what it saw.
                let Err(error) = self.driver.window(self.window).read() else {
                    return Ok(broken);
                };
                // An answer that did not come is no word of being busy.
                let is_busy =
                    error.retry() == Retry::Soon && !matches!(error, Error::Timeout { .. });
                return if is_busy { Ok(broken) } else { Err(error) };
            }
        }
        Ok(Came::Taken {
            is_silent: !self.step_trail.any && before.nodes == self.tree.nodes,
        })
    }

    /// The first failure the logs of `windows` tell of since they were last read.
    fn read_logs(&mut self, windows: Vec<WindowId>) -> Result<Option<Violation>> {
        for window in windows {
            let since = self.logged.get(&window).copied();
            let log = self.driver.window(window).log(since)?;
            if let Some(last) = log.entries.last() {
                self.logged.insert(window, last.seq);
            }
            if let Some(failed) = violation::failure(log.entries, self.step_trail.handler.clone()) {
                return Ok(Some(failed));
            }
        }
        Ok(None)
    }

    /// Wait for the window on top to settle, whichever that is by then. The app's windows, that one last;
    /// none when it has none left.
    fn settle(&mut self) -> Result<Option<Vec<WindowId>>> {
        let windows = self.driver.settle_from(self.window, self.patience)?;
        let Some(top) = windows.last().copied() else {
            return Ok(None);
        };
        self.window = top;
        self.windows = windows.len();
        Ok(Some(windows))
    }

    /// Read what code ran since the last look, and keep the application's own places.
    fn read_trail(&mut self) -> Result<()> {
        if !self.driver.serves(method::AppTrail::NAME) {
            self.step_trail.any = true;
            return Ok(());
        }
        let mut unread = TrailParams::new();
        unread.max_entries = Some(TRAIL_ENTRIES);
        // Read past, so that the framework's code of this step is not counted for the next.
        unread.include_framework = true;
        for _ in 0..READS {
            unread.since = self.trail;
            let trail = self.driver.call::<method::AppTrail>(unread)?;
            let is_read = trail.omitted == 0 || trail.entries.is_empty();
            self.step_trail.any |= !trail.is_unhandled()
                || trail
                    .entries
                    .iter()
                    .any(|entry| entry.kind != TrailKind::Key);
            for entry in trail.entries {
                self.trail = Some(entry.id);
                self.note(entry);
            }
            if is_read {
                break;
            }
        }
        Ok(())
    }

    /// Keep the place `entry` names, when it is the application's.
    fn note(&mut self, entry: TrailEntry) {
        if entry.framework || entry.kind == TrailKind::Key {
            return;
        }
        let at = match (entry.at, entry.name) {
            (Some(at), _) => format!("{}:{}:{}", at.file, at.line, at.column),
            (None, Some(name)) => name,
            (None, None) => return,
        };
        self.places
            .insert(Place(format!("{} {at}", entry.kind.name())));
        if entry.kind == TrailKind::Handler {
            self.step_trail.handler = Some(at);
        }
    }
}

fn holds(at: LogicalRect, point: LogicalPoint) -> bool {
    (at.x..at.x + at.width).contains(&point.x) && (at.y..at.y + at.height).contains(&point.y)
}

/// What a step would reach.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Reach {
    /// Nothing that is left alone.
    Clear,
    /// Nothing at all: its element does not show.
    Nothing,
    LeftAlone,
}

/// Whether `step`, taken on `window` that shows `tree`, would press what is `left_alone` of it: by a command,
/// by a key, as the second half of a double tap, which falls on whatever the first brings up, or by a
/// pointer that lands on it, aimed at it or at what holds it.
fn reach(
    window: &mut Window<'_>,
    tree: &Tree,
    step: &Step,
    left_alone: &LeftAlone,
) -> Result<Reach> {
    let mut lands = |on: &Locator| lands(window, tree, on, left_alone);
    match &step.act {
        Act::TextScale(_) => Ok(Reach::Clear),
        Act::Press(chord) if left_alone.lets_press(chord) => Ok(Reach::Clear),
        Act::Press(_) | Act::On(_, Gesture::DoubleTap) => Ok(Reach::LeftAlone),
        Act::On(from, Gesture::DragTo(to)) => Ok(lands(from)?.max(lands(to)?)),
        // The app is asked for it, whatever stands over the element.
        Act::On(on, gesture @ (Gesture::Command { .. } | Gesture::Action { .. })) => {
            let found = window.matches(Locator::clone(on))?;
            let mut elements = found.iter().map(|found| found.element.element);
            let is_left_alone = |element| match gesture {
                Gesture::Command { label, .. } => left_alone.takes_command(element, label),
                _ => left_alone.takes(element),
            };
            Ok(if found.is_empty() {
                Reach::Nothing
            } else if elements.any(is_left_alone) {
                Reach::LeftAlone
            } else {
                Reach::Clear
            })
        }
        Act::On(on, _) => lands(on),
    }
}

/// What a pointer aimed at `on` would land on.
fn lands(
    window: &mut Window<'_>,
    tree: &Tree,
    on: &Locator,
    left_alone: &LeftAlone,
) -> Result<Reach> {
    let mut reach = Reach::Nothing;
    for found in window.matches(on.clone())? {
        let holder = found.element;
        if left_alone.takes(holder.element) {
            return Ok(Reach::LeftAlone);
        }
        // Asked of every element: whether one holds still is known from its second read on, and the act that
        // comes next waits for nothing.
        let Some(at) = actionability(window, holder)?.point else {
            continue;
        };
        for element in left_alone.within(tree, holder.element) {
            let element = ElementRef { element, ..holder };
            let bounds = actionability(window, element)?.rect;
            if bounds.is_some_and(|bounds| holds(bounds, at)) {
                return Ok(Reach::LeftAlone);
            }
        }
        reach = Reach::Clear;
    }
    Ok(reach)
}

/// What `element` of `window` passes of the checks before pointer input, and where a pointer aims at it.
fn actionability(window: &mut Window<'_>, element: ElementRef) -> Result<Actionability> {
    window
        .driver
        .call::<method::ElementActionability>(ActionabilityParams::new(element))
}
