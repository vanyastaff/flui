//! Exploration: a run nobody wrote (ADR-0238 §10). [`Explore`] taps, types, swipes, presses keys and does
//! commands (what a screen reader is offered on an element) in an app until something goes wrong, and
//! answers the shortest list of steps that makes it go wrong again.
//!
//! ```no_run
//! # #[cfg(feature = "headless")]
//! # fn counter() -> flui_widgets::Text { flui_widgets::Text::new("Count: 0") }
//! # #[cfg(feature = "headless")]
//! # fn main() -> flui_driver::Result<()> {
//! use flui_driver::{Driver, Explore, Launch};
//!
//! Explore::new(|| Driver::launch(Launch::headless(counter)))
//!     .steps(500)
//!     .run()?
//!     .assert_clean();
//! # Ok(())
//! # }
//! # #[cfg(not(feature = "headless"))]
//! # fn main() {}
//! ```
//!
//! - **What must hold** after every step: the app runs, answers and contains no failure; no input is
//!   left held; its tree does not contradict itself; a control that offers a press can be pressed; and
//!   the conditions the test names ([`Explore::holds`]).
//! - **What it does next** is led by what each act has brought so far. Every step answers with the
//!   application's code that ran for it (`app.trail`), so the search knows which acts reach something
//!   new, which screens have acts left to try and the way back to them (`map`).
//! - **What it answers** is steps on locators, never points or handles: [`FoundDefect::steps`] is a
//!   list seen to fail, of which no step can be left out alone, and [`FoundDefect::again`] says how
//!   often it fails.
//! - **A seed** decides every choice that is a choice: an app that does the same for the same input
//!   is explored the same way. What reproduces a failure is its steps, not the seed, so a later
//!   version of the app or of FLUI does not lose it.
//! - **What it cannot see:** a headless app runs in this process and on its own clock, so a handler that
//!   never returns holds up the exploration too, where one in an app of its own is found
//!   ([`Violation::Unresponsive`]).

mod defects;
mod map;
mod rounds;
mod run;
mod sample;
mod screen;
mod shrink;
mod step;
mod violation;

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt;
use std::rc::Rc;
use std::time::{Duration, Instant};

use fastrand::Rng;
use flui_protocol::arguments::{ArgumentForm, ArgumentValues};
use flui_protocol::audit::AuditRule;
use flui_protocol::emulation::TextScale;
use flui_protocol::locator::{Locator, LocatorParams};
use flui_protocol::method::{self, Method as _};
use flui_protocol::tree::{ElementId, ElementRef, Node, Tree, WindowId};
use flui_protocol::window::Environment;
use flui_protocol::wire::ActionName;

pub use defects::{Audits, Defect, UncheckedRule};
pub use rounds::{Growth, RepeatedLoop};
pub use sample::{Sample, Samples};
pub use screen::Mix;
pub use step::{Act, Gesture, Step};
pub use violation::Violation;

use crate::driver::Driver;
use crate::error::{Error, Result};
use crate::interrupt::Interrupt;
use crate::trace::{CodegenOptions, TestLine};
use crate::window::Window;
use defects::Defects;
use map::{Map, Next, Outcome, Round};
use rounds::Went;
use run::{Came, Place, RunningApp, StartOutcome};
use screen::{Attempt, Move, Offer, OfferedAction, SampleArgument, WindowView};
use shrink::{Failing, ShrinkBudget, Stop};
use step::arguments_of;

/// One step in this many is taken while what the one before it began still runs.
const HURRY: u32 = 10;

/// Steps in a row that show nothing new before the app is started again.
const DULL: u32 = 60;

/// How often the shortest list is run again to see how often it fails.
const AGAIN: u32 = 3;

/// How often the app is started at most to shorten the ways to the defects of its screens.
const RUNS_FOR_WAYS: u32 = 60;

/// How long that lasts at most.
const WAYS_LAST: Duration = Duration::from_secs(30);

/// How often in a row the app is started and no step is taken in it, since it fails or offers nothing to
/// do, before the search ends.
const IN_VAIN: u32 = 3;

/// How long a step waits for its element, and for the window to settle after it.
const PATIENCE: Duration = Duration::from_millis(500);

type Condition<'a> = dyn FnMut(&mut Window<'_>) -> std::result::Result<(), String> + 'a;

/// What makes a condition for a run of the app.
type Begins<'a> = dyn Fn() -> Box<Condition<'a>> + 'a;

/// What a test takes some trees or elements by.
type Takes<'a, T> = dyn Fn(&T) -> bool + 'a;

/// What [`Explore::see_each_step`] shows: the app as the search has just left it.
#[derive(Debug)]
#[non_exhaustive]
pub struct Sight<'s> {
    /// The window the search is in.
    pub window: WindowId,
    /// What the search tried before this; `None` as a run of the app opens, and again once the search
    /// [audited](Explore::audits) the screen: what the app did meanwhile was no step's.
    pub after: Option<SearchStep<'s>>,
}

/// A step of the search, as [`Sight::after`] names it.
#[derive(Debug)]
#[non_exhaustive]
pub struct SearchStep<'s> {
    /// Its number among the steps of the search, from 1: [`Exploration::steps`] counts the same.
    pub number: u32,
    /// The step; `None` where the search only waited for the app.
    pub step: Option<&'s Step>,
    /// Whether what the step led to was read once the app settled. Not after a
    /// [hurried](Step::hurried) step that was taken and is not the last: the app may still be
    /// drawing what it led to, and the step after answers for both.
    pub is_awaited: bool,
}

/// Is shown the app after the start of a run and after each step the run goes on from.
type Sees<'a> = dyn FnMut(&Sight<'_>, &mut Driver) + 'a;

/// Hears how far an exploration is.
type Watches<'a> = dyn FnMut(&Progress) + 'a;

/// What must hold after every step beside what holds of any app, and where the steps stay.
#[derive(Default)]
struct Conditions<'a> {
    /// By its name, what makes the condition for a run of the app.
    held: Vec<(String, Box<Begins<'a>>)>,
    within: Option<Box<Takes<'a, Tree>>>,
    /// What is left alone.
    avoid: Option<Box<Takes<'a, Node>>>,
}

/// An exploration to run: see the [module docs](self).
#[must_use]
pub struct Explore<'a> {
    start: Box<dyn FnMut() -> Result<Driver> + 'a>,
    seed: u64,
    steps: u32,
    lasting: Option<Duration>,
    shortening: Option<Duration>,
    repeating: Option<Duration>,
    mix: Mix,
    patience: Duration,
    pause: Duration,
    failures: usize,
    runs: u32,
    conditions: Conditions<'a>,
    /// The rules every screen is held to; none where no screen is audited.
    audits: Option<Vec<AuditRule>>,
    /// The size of text each different screen is audited at beside its own.
    larger_text: Option<TextScale>,
    interrupt: Interrupt,
    watched: Option<Box<Watches<'a>>>,
    seen: Option<Box<Sees<'a>>>,
}

impl<'a> Explore<'a> {
    /// Explore the app `start` starts, 300 steps from the seed 0 until the first failure. It is called
    /// for every fresh start: the exploration begins again where nothing new is left to see, and
    /// shortens what it finds by doing it over.
    pub fn new(start: impl FnMut() -> Result<Driver> + 'a) -> Self {
        Self {
            start: Box::new(start),
            seed: 0,
            steps: 300,
            lasting: None,
            shortening: None,
            repeating: None,
            mix: Mix::default(),
            patience: PATIENCE,
            pause: Duration::ZERO,
            failures: 1,
            runs: 200,
            conditions: Conditions::default(),
            audits: None,
            larger_text: None,
            interrupt: Interrupt::new(),
            watched: None,
            seen: None,
        }
    }

    /// Choose from `seed`.
    pub const fn seed(mut self, seed: u64) -> Self {
        self.seed = seed;
        self
    }

    /// Take at most `steps`. The app is started once at least, and what is wrong with it then is found
    /// with no step.
    pub const fn steps(mut self, steps: u32) -> Self {
        self.steps = steps;
        self
    }

    /// Take no step once `lasting` of the wall clock went by. A failure found is shortened beside that time, by
    /// the [runs](Self::runs) that takes or [for as long](Self::shortening_for) as is allowed.
    pub const fn lasting(mut self, lasting: Duration) -> Self {
        self.lasting = Some(lasting);
        self
    }

    /// Shorten a failure for `shortening` of the wall clock at most, and answer the fewest steps found by
    /// then: for a caller that waits no longer. The last third of it is for seeing how often what is left of the
    /// steps fails. A run of the app that has steps left at the end is cut off before the next and says nothing.
    pub const fn shortening_for(mut self, shortening: Duration) -> Self {
        self.shortening = Some(shortening);
        self
    }

    /// After the search, repeat ways it saw lead back to where they began, for `repeating` of the wall clock at
    /// most, and answer what the app's heap grew by each round ([`Exploration::repeated`]): a screen that is
    /// opened and closed again and again leaves nothing behind in an app that leaks nothing. What fails
    /// meanwhile is found as in the search, and shortened.
    ///
    /// These steps are none of the [`steps`](Self::steps) and the [time](Self::lasting) of the search: they are
    /// not [paused](Self::pause) after nor [shown](Self::see_each_step), and [`Exploration::steps`] and
    /// [`Exploration::launches`] count none of them. They are taken though as many
    /// [failures](Self::failures) were found as are looked for, and what else fails then is not told.
    ///
    /// Of an app in a process of its own. A headless app shares this one, and its heap is not told apart.
    pub const fn repeating_for(mut self, repeating: Duration) -> Self {
        self.repeating = Some(repeating);
        self
    }

    /// Do each kind of act as often as `mix` says.
    pub const fn mix(mut self, mix: Mix) -> Self {
        self.mix = mix;
        self
    }

    /// Give each step `patience` to find its element, and the window as long to settle after it: 500 ms
    /// when not named, of the app's virtual clock on the headless target.
    pub const fn patience(mut self, patience: Duration) -> Self {
        self.patience = patience;
        self
    }

    /// Wait `pause` after each step, for a person who watches.
    pub const fn pause(mut self, pause: Duration) -> Self {
        self.pause = pause;
        self
    }

    /// Go on until `failures` different ones are found, one at least.
    pub const fn failures(mut self, failures: usize) -> Self {
        self.failures = if failures == 0 { 1 } else { failures };
        self
    }

    /// Start the app at most `runs` times to shorten one failure, 200 when not named, and three times more
    /// to see how often what is left of it fails.
    pub const fn runs(mut self, runs: u32) -> Self {
        self.runs = runs;
        self
    }

    /// End early once `interrupt` is raised: the call under way is withdrawn, no step is taken and no app
    /// started any more. What was found by then is answered as short as it was made, and
    /// [`Exploration::cut_short`] says why there is no more of it. An app that is being started is the caller's to
    /// end: give its [`Launch::interruptible`](crate::Launch::interruptible) the same word.
    pub fn interruptible(mut self, interrupt: &Interrupt) -> Self {
        self.interrupt = interrupt.clone();
        self
    }

    /// Tell `watch` how far the exploration has come, after every step and every run that shortens a
    /// failure: for a person who waits.
    pub fn watch(mut self, watch: impl FnMut(&Progress) + 'a) -> Self {
        self.watched = Some(Box::new(watch));
        self
    }

    /// Show `see` the app as each run of it opens, and again after every step the run goes on from:
    /// one that was taken, one that missed its element or was refused its values, a wait. With
    /// [`Self::audits`] it is shown once more when the search audited the screen, after no step. For a
    /// caller that measures or audits what the steps lead to, by any call of the [`Driver`].
    ///
    /// The step a run ends with is not shown where it fails or the app leaves under it, and what a
    /// hurried step led to is not shown where the search takes no other after it. Nor
    /// is a step that was [left alone](Self::avoid). The runs that shorten a failure, and those that
    /// [repeat](Self::repeating_for) the ways back, take steps the
    /// caller has seen already, and show it nothing. What `see` asks of the app is its own to judge: no
    /// answer of it is a failure of the app, which is what [`Self::holds`] is for.
    pub fn see_each_step(mut self, see: impl FnMut(&Sight<'_>, &mut Driver) + 'a) -> Self {
        self.seen = Some(Box::new(see));
        self
    }

    /// Audit each screen the search comes by with `rules`, every one the app has where there is none given
    /// ([`audit.screen`](flui_protocol::audit)), and tell what they find as [`Exploration::defects`]. A defect is no
    /// failure: it ends no search, and [`Exploration::is_clean`] says nothing of it.
    ///
    /// A screen is audited once the search waited for the app and something may have changed. Once the search is
    /// through, the ways to the defects are shortened in fresh starts of the app, for half a minute at most:
    /// [`Defect::is_seen_again`] tells whether the way told led there again.
    pub fn audits(mut self, rules: impl IntoIterator<Item = AuditRule>) -> Self {
        self.audits = Some(rules.into_iter().collect());
        self
    }

    /// Of the [audits](Self::audits), have one of each different screen with every text `scale` times its size, as
    /// a person has it who set that in the settings of the system: by the rules a layout breaks as its text grows
    /// ([`AuditRule::LAYOUT`]), those of them that were asked for. A defect the app shows as it is, is told as
    /// that alone; the way to one of the others [ends](Defect::text_scale) in the step that sets the size.
    ///
    /// The search then goes on with the text as it was. What fails meanwhile is a failure like any other, a condition
    /// of the test's own ([`Self::holds`]) among it, which is asked of the screen at that size too.
    pub fn at_larger_text(mut self, scale: TextScale) -> Self {
        self.audits.get_or_insert_default();
        self.larger_text = Some(scale);
        self
    }

    /// See after every step that `holds`, which answers what is wrong when it does not. `name` names it
    /// in what is found.
    ///
    /// It is asked of a screen, and remembers nothing: what must hold of how the app changes is
    /// [`Self::holds_throughout`].
    pub fn holds(
        self,
        name: impl Into<String>,
        holds: impl Fn(&mut Window<'_>) -> std::result::Result<(), String> + 'a,
    ) -> Self {
        let holds = Rc::new(holds);
        self.holds_throughout(name, move || {
            let holds = Rc::clone(&holds);
            move |window: &mut Window<'_>| holds(window)
        })
    }

    /// As [`Self::holds`], of a run of the app as a whole: `start` makes the condition anew for every
    /// start of the app, so it may compare what it sees after a step with what it saw before.
    ///
    /// ```no_run
    /// # use flui_driver::{Driver, Explore, Locator, Window};
    /// # fn main() -> flui_driver::Result<()> {
    /// # let launch = || -> flui_driver::Result<Driver> { unimplemented!() };
    /// Explore::new(launch)
    ///     .holds_throughout("the list never grows shorter", || {
    ///         let mut before = 0;
    ///         move |window: &mut Window<'_>| {
    ///             let rows = window.matches(Locator::identifier("row"));
    ///             let rows = rows.map_err(|error| error.to_string())?.len();
    ///             if std::mem::replace(&mut before, rows) > rows {
    ///                 return Err(format!("{rows} rows are left"));
    ///             }
    ///             Ok(())
    ///         }
    ///     })
    ///     .run()?
    ///     .assert_clean();
    /// # Ok(())
    /// # }
    /// ```
    pub fn holds_throughout<C>(
        mut self,
        name: impl Into<String>,
        start: impl Fn() -> C + 'a,
    ) -> Self
    where
        C: FnMut(&mut Window<'_>) -> std::result::Result<(), String> + 'a,
    {
        let start = move || -> Box<Condition<'a>> { Box::new(start()) };
        self.conditions.held.push((name.into(), Box::new(start)));
        self
    }

    /// Leave alone what `avoid` takes, and all within it: a button that signs out, a link out of the app.
    /// No pointer is aimed at it, or lands on it by way of what holds it; nothing is tapped twice, as the
    /// second tap falls on whatever the first brought up; and while it holds the focus no key is pressed
    /// but `Tab`. No command is done of an element that holds it.
    ///
    /// A command has a label and nothing else: it is left alone where `avoid` takes a button, a link or an entry
    /// of a menu of that name, for a closed menu is in no tree and its commands are offered all the same. One
    /// that is told by an identifier alone is not known there: name it too.
    ///
    /// It is looked for before every step and at each frame that waits for its element, in what the app shows
    /// then, those that shorten a failure or [replay](Self::replay) one among them: a step that would reach
    /// it is not taken, and stands in no list of steps a failure is told by. What changes in the frame of the
    /// step itself is not seen. No step is [hurried](Step::hurried).
    pub fn avoid(mut self, avoid: impl Fn(&Node) -> bool + 'a) -> Self {
        self.conditions.avoid = Some(Box::new(avoid));
        self
    }

    /// Start the app again when a step leads to a tree `within` does not take, and do not take it
    /// there again. No condition of the test's own is asked of such a tree.
    pub fn stay_within(mut self, within: impl Fn(&Tree) -> bool + 'a) -> Self {
        self.conditions.within = Some(Box::new(within));
        self
    }

    /// Explore.
    ///
    /// # Errors
    ///
    /// The app not starting, or leaving at once; a lane or a connection that fails; a call the app refuses for what
    /// the exploration asked, not for what the app is, and not for the values it gave ([`Exploration::refused`]).
    /// What is wrong with the app is no error: it is in [`Exploration::found`], and where something was found before
    /// such an error, the error is told beside it ([`Exploration::cut_short`]).
    pub fn run(mut self) -> Result<Exploration> {
        let mut began = Instant::now();
        let mut search = Search {
            rng: Rng::with_seed(self.seed),
            map: Map::default(),
            places: BTreeSet::new(),
            silent: Vec::new(),
            silent_moves: BTreeSet::new(),
            given: BTreeMap::new(),
            taken: 0,
            launches: 0,
            rounds: 0,
            repeated_loops: Vec::new(),
            unread_heap: None,
            ways_back: 0,
            met: VecDeque::new(),
            found_defects: Vec::new(),
            shortened: Duration::ZERO,
            defects: Defects::with(self.larger_text),
        };
        let mut in_vain = 0;
        let cut_short = loop {
            let taken = search.taken;
            let ran = self.one_run(&mut search, began);
            let shortens = Instant::now();
            let shortened = ran.and_then(|()| self.shorten_all(&mut search));
            // What a failure takes to shorten is no part of the time the steps have.
            began += shortens.elapsed();
            if let Err(error) = shortened {
                self.keep_all(&mut search);
                break Some(error);
            }
            in_vain = if search.taken > taken { 0 } else { in_vain + 1 };
            if in_vain == IN_VAIN || self.is_over(&search, began) {
                break None;
            }
        };
        let cut_short = match (cut_short, self.repeating) {
            // The search is done, so what it found stands whatever ends this.
            (None, Some(lasting)) => self.repeat(&mut search, lasting).err().map(|error| {
                self.keep_all(&mut search);
                if self.interrupt.is_raised() {
                    run::interrupted().to_string()
                } else {
                    error.to_string()
                }
            }),
            (Some(_), _) if self.interrupt.is_raised() => Some(run::interrupted().to_string()),
            (Some(error), _) if search.found_defects.is_empty() => return Err(error),
            (cut_short, _) => cut_short.map(|error| error.to_string()),
        };
        let cut_short = cut_short.or_else(|| {
            let broke = self.shorten_ways(&mut search).err()?;
            let is_interrupted = self.interrupt.is_raised();
            Some(
                if is_interrupted {
                    run::interrupted()
                } else {
                    broke
                }
                .to_string(),
            )
        });
        // Met on the way to a defect, once the time to shorten a failure was over.
        self.keep_all(&mut search);
        // What the app shows as it is comes first.
        let mut defects = search.defects;
        (defects.found).sort_by_key(|defect| defect.text_scale.is_some());
        Ok(Exploration {
            seed: self.seed,
            steps: search.taken,
            launches: search.launches,
            screens: search.map.screens(),
            places: search.places.into_iter().map(|place| place.0).collect(),
            silent: search.silent,
            refused: search.given.into_values().flatten().collect(),
            repeated: search.repeated_loops,
            unread_heap: search.unread_heap,
            ways_back: search.ways_back,
            found: search.found_defects,
            audits: defects.audits,
            audits_at_larger_text: defects.at_larger_text,
            defects: defects.found,
            cut_short,
        })
    }

    /// A fresh run of the app, whose calls end with the exploration's.
    fn started(&mut self) -> Result<Driver> {
        if self.interrupt.is_raised() {
            return Err(run::interrupted());
        }
        let mut driver = (self.start)()?;
        driver.cancel_on(self.interrupt.clone());
        Ok(driver)
    }

    /// Whether the exploration has done or found all it may.
    fn is_over(&self, search: &Search, began: Instant) -> bool {
        search.taken >= self.steps
            || search.found_defects.len() >= self.failures
            || self.is_late(began)
    }

    /// Whether the time of the search is over.
    fn is_late(&self, began: Instant) -> bool {
        self.lasting
            .is_some_and(|lasting| began.elapsed() >= lasting)
    }

    /// Explore one run of the app, until something is wrong, it leaves, or it has nothing new to show.
    fn one_run(&mut self, search: &mut Search, began: Instant) -> Result<()> {
        let driver = self.started()?;
        search.launches += 1;
        let mut run = match RunningApp::open(driver, self.patience, &self.conditions)? {
            StartOutcome::Run(run) => run,
            StartOutcome::Wrong(violation) => {
                search.come_upon(FailureRecord::after(rounds::Path::default(), violation));
                return Ok(());
            }
        };
        if let Some(see) = &mut self.seen {
            let window = run.window();
            see(
                &Sight {
                    window,
                    after: None,
                },
                run.driver(),
            );
        }
        search.places.append(&mut run.take_places());
        let mut here = run.window_view(&self.mix);
        search.map.opened(&here);
        let mut path = rounds::Path::default();
        match self.audit(search, &mut run, here, &mut path, began)? {
            Some(there) => here = there,
            None => return Ok(()),
        }
        if self.audits.is_some() {
            see_anew(&mut self.seen, &mut run);
        }
        // Whether something may have changed since the last audit.
        let mut is_unaudited = false;
        let mut dull = 0;
        // Whether the step before was hurried. What comes of the next one is then no news of the screen it
        // was chosen on, which may be gone.
        let mut in_haste = false;
        while dull < DULL && !self.is_over(search, began) {
            // Raised between two steps: the next one is not begun.
            if self.interrupt.is_raised() {
                return Err(run::interrupted());
            }
            let next = search
                .map
                .choose(&mut search.rng, &here, !path.steps.is_empty());
            let Some(Next::Offer { offer, element }) = next else {
                break;
            };
            search.taken += 1;
            let is_last = search.taken >= self.steps;
            let offer = &here.offers[offer];
            let (on, element) = offer.elements[element];
            let what = Attempt { of: offer.of, on };
            let step = aim(&mut run, &mut search.rng, offer, element)?.map(|step| {
                if self.conditions.avoid.is_none() && search.rng.u32(..HURRY) == 0 {
                    step.hurried()
                } else {
                    step
                }
            });
            let came = match &step {
                Some(step) => run.take(step, is_last)?,
                None => run.rest()?,
            };
            let goes_on = matches!(
                came,
                Came::Taken { .. } | Came::Missed(None) | Came::Refused
            );
            if let (Some(see), true) = (&mut self.seen, goes_on) {
                let window = run.window();
                let after = Some(SearchStep {
                    number: search.taken,
                    step: step.as_ref(),
                    // One that missed or was refused was waited for whatever its haste.
                    is_awaited: is_last
                        || !matches!(came, Came::Taken { .. })
                        || !step.as_ref().is_some_and(|step| step.hurried),
                });
                see(&Sight { window, after }, run.driver());
            }
            if !self.pause.is_zero() {
                #[expect(
                    clippy::disallowed_methods,
                    reason = "ADR-0634: the pause itself is what the caller asked for"
                )]
                std::thread::sleep(self.pause);
            }
            let is_awaited = !std::mem::take(&mut in_haste);
            let is_hurried = !is_last && step.as_ref().is_some_and(|step| step.hurried);
            let mut ran = run.take_places();
            let does_something = !ran.is_empty();
            let before = search.places.len();
            search.places.append(&mut ran);
            let new_places = search.places.len() - before;
            if new_places > 0 {
                search.map.reset_vain_starts();
            }
            // One that could not be taken took its time all the same, and is run again with the others. One
            // that would have reached what is left alone was not tried, and is no step of anything.
            let step = step.filter(|_| came != Came::Barred);
            path.steps.extend(step.clone());
            let is_missed = matches!(came, Came::Missed(_) | Came::Refused);
            if step.is_some() && is_missed {
                path.idle.push(path.steps.len() - 1);
            }
            let values = run.take_values();
            if let Some(step) = &step
                && !values.is_empty()
            {
                search.gave(what.of, step, &came);
                path.given.insert(path.steps.len() - 1, values);
            }
            tell(&mut self.watched, search.progress());
            let was_worth_it = match (came, step) {
                (Came::Left, _) => {
                    if is_awaited {
                        search.map.record_exit(&here, what);
                    }
                    return Ok(());
                }
                (Came::Wrong(violation) | Came::Missed(Some(violation)), _) => {
                    if is_awaited {
                        if is_missed {
                            search.map.missed(&here, what);
                        } else {
                            search.map.failed(&here, what);
                        }
                    }
                    let way = is_awaited
                        .then(|| search.map.way_to(here.place()))
                        .flatten();
                    let guess =
                        way.map(|way| way.into_iter().chain(path.steps.last().cloned()).collect());
                    let failed = FailureRecord::after(path, violation);
                    search.come_upon(FailureRecord { guess, ..failed });
                    return Ok(());
                }
                (Came::Taken { .. }, Some(_)) if is_hurried => {
                    in_haste = true;
                    is_unaudited = true;
                    continue;
                }
                (Came::Taken { is_silent }, Some(step)) => {
                    if is_silent
                        && is_awaited
                        && matches!(step.act, Act::On(_, Gesture::Tap))
                        && search.silent_moves.insert(what.of)
                    {
                        search.silent.push(step.clone());
                    }
                    let outcome = Outcome {
                        new_places,
                        ran: does_something,
                        step: &step,
                    };
                    let there = run.window_view(&self.mix);
                    let was_worth_it = if is_awaited {
                        search.map.done(&here, what, &outcome, &there)
                    } else {
                        search.map.see(&there) || new_places > 0
                    };
                    here = there;
                    is_unaudited |= !is_silent;
                    was_worth_it
                }
                (Came::Barred | Came::Missed(None) | Came::Refused | Came::Taken { .. }, _) => {
                    if is_awaited {
                        search.map.missed(&here, what);
                    }
                    let there = run.window_view(&self.mix);
                    // It may have changed by itself while the step waited.
                    is_unaudited |= there.place() != here.place();
                    here = there;
                    search.map.see(&here) || new_places > 0
                }
            };
            dull = if was_worth_it { 0 } else { dull + 1 };
            if std::mem::take(&mut is_unaudited) {
                match self.audit(search, &mut run, here, &mut path, began)? {
                    Some(there) => here = there,
                    None => return Ok(()),
                }
                if self.audits.is_some() {
                    see_anew(&mut self.seen, &mut run);
                }
            }
        }
        // A hurried step was the last one, and what it came to is still to be read.
        if in_haste {
            let came = run.rest()?;
            search.places.append(&mut run.take_places());
            if let Came::Missed(Some(violation)) = came {
                search.come_upon(FailureRecord::after(path, violation));
            } else if !matches!(came, Came::Left) {
                let there = run.window_view(&self.mix);
                self.audit(search, &mut run, there, &mut path, began)?;
            }
        }
        Ok(())
    }

    /// Audit the screen `run` is on, where [`Self::audits`] asked for it, and each different one with
    /// [larger text](Self::at_larger_text) too. `path` led there. The screen the search goes on from; none where
    /// this run is over.
    fn audit(
        &self,
        search: &mut Search,
        run: &mut RunningApp<'_, '_>,
        here: WindowView,
        path: &mut rounds::Path,
        began: Instant,
    ) -> Result<Option<WindowView>> {
        let Some(rules) = &self.audits else {
            return Ok(Some(here));
        };
        search.defects.look(rules, run, &here, &path.steps, None)?;
        match self.larger_text {
            Some(scale)
                if !self.is_late(began)
                    && !defects::of_layout(rules).is_empty()
                    && search.defects.is_new_at_larger_text(&here) =>
            {
                self.audit_at(scale, rules, search, run, here, path)
            }
            _ => Ok(Some(here)),
        }
    }

    /// Lay the screen `run` is on out with its text at `scale`, audit it, and give it its own text back. What goes
    /// wrong is found as after any step.
    fn audit_at(
        &self,
        scale: TextScale,
        rules: &[AuditRule],
        search: &mut Search,
        run: &mut RunningApp<'_, '_>,
        here: WindowView,
        path: &mut rounds::Path,
    ) -> Result<Option<WindowView>> {
        let window = run.window();
        let serves = run.driver().serves(method::EmulationSetPreferences::NAME);
        let own = if serves {
            let own = run.driver().window(window).environment();
            own.map(own_size).map_err(|error| error.to_string())
        } else {
            Err("the app lets no size of text be set".to_owned())
        };
        let own = match own {
            Ok(own) if own != Some(scale) => own,
            Ok(_) => {
                let why = "the app was started with text of that size".to_owned();
                search.defects.at_larger_text.went_unanswered(why);
                return Ok(Some(here));
            }
            Err(why) => {
                search.defects.at_larger_text.went_unanswered(why);
                return Ok(Some(here));
            }
        };
        let (larger, back) = (Step::text_scale(Some(scale)), Step::text_scale(own));
        let mut at_scale = path.steps.clone();
        if let Some(last) = at_scale.last_mut() {
            // It was waited for, or the screen was not audited.
            last.hurried = false;
        }
        at_scale.push(larger.clone());
        let came = run.take(&larger, true)?;
        // What ran is no news of the step before, nor of the next.
        search.places.append(&mut run.take_places());
        match came {
            Came::Taken { .. } => {
                search.defects.look(rules, run, &here, &at_scale, None)?;
            }
            Came::Wrong(violation) | Came::Missed(Some(violation)) => {
                path.steps = at_scale;
                search.come_upon(FailureRecord::after(std::mem::take(path), violation));
                return Ok(None);
            }
            Came::Left => return Ok(None),
            Came::Missed(None) | Came::Refused | Came::Barred => {
                let why = "the app did not take another size of text".to_owned();
                search.defects.at_larger_text.went_unanswered(why);
                // Nobody knows which size it has now.
                return Ok(None);
            }
        }
        // The window on top is another one: the one with larger text would keep it.
        if run.window() != window {
            return Ok(None);
        }
        let came = run.take(&back, true)?;
        search.places.append(&mut run.take_places());
        if let Came::Wrong(violation) | Came::Missed(Some(violation)) = came {
            path.steps = at_scale;
            path.steps.push(back);
            search.come_upon(FailureRecord::after(std::mem::take(path), violation));
            return Ok(None);
        }
        // An app that keeps the larger text is not the one the steps so far lead to.
        if !matches!(came, Came::Taken { .. }) || run.window() != window {
            return Ok(None);
        }
        let there = run.window_view(&self.mix);
        if there.in_view != here.in_view {
            // The text of another size left a trace: a way that leads on from here leads by it.
            path.steps = at_scale;
            path.steps.push(back);
        }
        if there.place() != here.place() {
            search.map.see(&there);
        }
        Ok(Some(there))
    }

    /// Shorten the ways to the defects, as failures are shortened: a list of steps is one more way where the
    /// audit at its end shows the defect. The way the map knows is tried first. That takes [`RUNS_FOR_WAYS`] starts
    /// of the app at most, and what [shortening](Self::shortening_for) left of its time, or [`WAYS_LAST`]. What
    /// failed on such a way is met, and told as it was.
    ///
    /// # Errors
    ///
    /// The app does not start any more, or the word to end came: what was walked by then is told.
    fn shorten_ways(&mut self, search: &mut Search) -> Result<()> {
        let Some(rules) = self.audits.clone() else {
            return Ok(());
        };
        let left = self.shortening.map_or(WAYS_LAST, |all| {
            all.saturating_sub(search.shortened).min(WAYS_LAST)
        });
        let ends = Instant::now() + left;
        let mix = self.mix;
        let mut runs = RUNS_FOR_WAYS.min(self.runs);
        let mut progress = search.progress();
        let mut met = Vec::new();
        let mut broke = None;
        for nth in 0..search.defects.found.len() {
            let steps = search.defects.found[nth].steps.clone();
            if steps.is_empty() || runs == 0 || broke.is_some() {
                continue;
            }
            // Each has its share of what is left: a long way does not leave the others untried.
            let ways = search.defects.found.len() - nth;
            progress.ways = Some(ways);
            let share = u32::try_from(ways).unwrap_or(u32::MAX);
            let time = ends.saturating_duration_since(Instant::now()) / share;
            let until = Instant::now().checked_add(time);
            let shrink_budget = ShrinkBudget {
                runs: runs.div_ceil(share),
                until,
            };
            let guess = search.map.way_to(search.defects.seen_on(nth));
            let resized = steps
                .last()
                .filter(|_| search.defects.found[nth].text_scale.is_some());
            let guess =
                guess.map(|way| way.into_iter().chain(resized.cloned()).collect::<Vec<_>>());
            let guess = guess.filter(|guess| guess.len() < steps.len());
            let defects = &mut search.defects;
            let shows = |steps: &[Step]| -> std::result::Result<_, Stop<Error>> {
                tell(&mut self.watched, progress);
                let mut shown = false;
                let mut audit = |run: &mut RunningApp<'_, '_>| {
                    let here = run.window_view(&mix);
                    shown = defects.look(&rules, run, &here, steps, Some(nth))?;
                    Ok(())
                };
                let steps_outcome = self.take_steps(steps, until, &mut audit);
                let mut steps_outcome = steps_outcome.map_err(Stop::Broke)?.ok_or(Stop::Spent)?;
                if let Some(violation) = steps_outcome.violation.take()
                    && !steps_outcome.is_barred
                {
                    met.push(FailureRecord {
                        violation,
                        path: steps[..steps_outcome.steps.length].to_vec(),
                        idle: steps_outcome.steps.idle.clone(),
                        given: steps_outcome.given,
                        guess: None,
                    });
                }
                Ok(shown.then_some(steps_outcome.steps))
            };
            let shrunk = shrink::shrink(steps, guess, shrink_budget, shows);
            runs -= shrunk.runs;
            broke = shrunk.broke;
        }
        for failed in met {
            search.meet(failed);
        }
        broke.map_or(Ok(()), Err)
    }

    /// Repeat the ways that lead back, for as long as is allowed, and shorten what fails meanwhile.
    fn repeat(&mut self, search: &mut Search, lasting: Duration) -> Result<()> {
        // One too long to name has no end.
        let until = Instant::now().checked_add(lasting);
        let until = until.unwrap_or_else(|| Instant::now() + Duration::from_hours(24));
        let mut rounds = VecDeque::from(search.map.rounds());
        search.ways_back = rounds.len();
        let mut in_vain = 0;
        while !rounds.is_empty()
            && search.unread_heap.is_none()
            && in_vain < IN_VAIN
            && Instant::now() < until
        {
            let left = rounds.len();
            self.repeat_in_one_run(search, &mut rounds, until)?;
            // An app that is wrong as it opens is tried again, as one that opens and shuts may be.
            in_vain = if rounds.len() < left { 0 } else { in_vain + 1 };
        }
        self.shorten_all(search)
    }

    /// Repeat `rounds` in one run of the app, one after another, until one of them leads elsewhere. An app
    /// that goes on has its caches filled by the first.
    fn repeat_in_one_run(
        &mut self,
        search: &mut Search,
        rounds: &mut VecDeque<Round>,
        until: Instant,
    ) -> Result<()> {
        let driver = self.started()?;
        let mut path = rounds::Path::default();
        let mut run = match RunningApp::open(driver, self.patience, &self.conditions)? {
            StartOutcome::Run(run) => run,
            StartOutcome::Wrong(violation) => {
                search.come_upon(FailureRecord::after(path, violation));
                return Ok(());
            }
        };
        // Told before anything is repeated in vain.
        match rounds::read_heap(&mut run)? {
            rounds::Heap::Bytes(_) => {}
            rounds::Heap::Unread(why) => {
                search.unread_heap = Some(why);
                return Ok(());
            }
            rounds::Heap::Wrong(violation) => {
                search.come_upon(FailureRecord::after(path, violation));
                return Ok(());
            }
            rounds::Heap::Left => return Ok(()),
        }
        let mut here = None;
        while Instant::now() < until
            && let Some(round) = rounds.pop_front()
        {
            let way = match here {
                None => Some(round.way.clone()),
                Some(here) => search.map.steps_between(here, round.state),
            };
            // Where the app does not lead there from here, the way from the start has its turn in the next run.
            let Some(way) = way else {
                rounds.push_front(round);
                return Ok(());
            };
            let came = rounds::take_all(&mut run, &way, &mut path)?;
            search.places.append(&mut run.take_places());
            if let Some(Came::Wrong(violation) | Came::Missed(Some(violation))) = came {
                search.come_upon(FailureRecord::after(path, violation));
                return Ok(());
            }
            if came.is_some() || run.window_view(&self.mix).state != round.state {
                if here.is_some() {
                    rounds.push_front(round);
                }
                return Ok(());
            }
            // A window left open over one like it shows the same, and is no way back.
            let windows = run.windows();
            let is_back = |run: &RunningApp<'_, '_>| {
                run.windows() == windows && run.window_view(&self.mix).state == round.state
            };
            let watched = &mut self.watched;
            let went = rounds::go(&mut run, &round.steps, &mut path, until, is_back, || {
                search.rounds += 1;
                tell(watched, search.progress());
            })?;
            search.places.append(&mut run.take_places());
            match went {
                Went::Round(heap) => {
                    here = Some(round.state);
                    if heap.len() > 1 {
                        search.repeated_loops.push(RepeatedLoop {
                            growth: rounds::growth_of(&heap),
                            way: round.way,
                            round: round.steps,
                            heap,
                        });
                    }
                }
                Went::Astray => return Ok(()),
                Went::Wrong(violation) => {
                    search.come_upon(FailureRecord::after(path, violation));
                    return Ok(());
                }
                Went::Unread(why) => {
                    search.unread_heap = Some(why);
                    return Ok(());
                }
            }
        }
        Ok(())
    }

    /// Answer the failures come upon as they were, where the app cannot be run any more to shorten them.
    fn keep_all(&self, search: &mut Search) {
        while search.found_defects.len() < self.failures
            && let Some(failed) = search.met.pop_front()
        {
            search.found_defects.push(failed.as_it_was(self.patience));
        }
    }

    /// Shorten the failures come upon, as many as are looked for. Shortening one may come upon another.
    fn shorten_all(&mut self, search: &mut Search) -> Result<()> {
        while search.found_defects.len() < self.failures
            && let Some(failed) = search.met.pop_front()
        {
            self.shorten(failed, search)?;
        }
        Ok(())
    }

    /// Find the fewest steps of `failed` that fail as it did. It is found though the app cannot be run
    /// any more, as short as it was made until then.
    fn shorten(&mut self, failed: FailureRecord, search: &mut Search) -> Result<()> {
        let mut found_defect = failed.as_it_was(self.patience);
        let began = Instant::now();
        let once = |spent: Duration| began.checked_add(spent);
        // A third of the time is kept to see how what is left of the steps fails.
        let until = self.shortening.and_then(|all| once(all / 3 * 2));
        let over = self.shortening.and_then(once);
        let shrink_budget = ShrinkBudget {
            runs: self.runs,
            until,
        };
        let mut others = Vec::new();
        let mut progress = search.progress();
        progress.failures += 1;
        progress.shortening = Some(found_defect.steps.len());
        // What the list held came to when it last failed: another is only tried while it is no longer than that.
        let mut latest = None;
        let mut fails = |steps: &[Step]| -> std::result::Result<Option<Failing>, Stop<Error>> {
            let came = self.run_again(&found_defect.violation, steps, until, &mut others);
            let came = came.map_err(Stop::Broke)?;
            if let Rerun::Failed(failing, ..) = &came {
                progress.shortening = progress.shortening.min(Some(failing.length));
            }
            tell(&mut self.watched, progress);
            match came {
                Rerun::Failed(failing, given, met) => {
                    latest = Some((failing.idle.clone(), given, met));
                    Ok(Some(failing))
                }
                Rerun::Otherwise => Ok(None),
                Rerun::CutOff => Err(Stop::Spent),
            }
        };
        let shrunk = shrink::shrink(
            found_defect.steps.clone(),
            failed.guess,
            shrink_budget,
            &mut fails,
        );
        let mut broke = shrunk.broke;
        while broke.is_none() && found_defect.again.runs < AGAIN {
            match self.run_again(&found_defect.violation, &shrunk.list, over, &mut others) {
                Ok(Rerun::CutOff) => break,
                Ok(Rerun::Otherwise) => found_defect.again.runs += 1,
                Ok(Rerun::Failed(failing, given, met)) => {
                    found_defect.again.runs += 1;
                    found_defect.again.failed += 1;
                    // One that failed before its last step says nothing of the rest.
                    if failing.length == shrunk.list.len() {
                        latest = Some((failing.idle, given, met));
                    }
                }
                Err(error) => broke = Some(error),
            }
        }
        if let Some((idle, given, violation)) = latest {
            (
                found_defect.idle,
                found_defect.given,
                found_defect.violation,
            ) = (idle, given, violation);
        }
        found_defect.steps = shrunk.list;
        found_defect.runs = shrunk.runs;
        found_defect.is_minimal = shrunk.is_minimal;
        search.found_defects.push(found_defect);
        for other in others {
            search.meet(other);
        }
        search.shortened += began.elapsed();
        broke.map_or(Ok(()), Err)
    }

    /// What `steps` come to in a fresh run of the app, looked at for a failure like `violation` and cut off
    /// at `until`. Another failure goes to `others`.
    fn run_again(
        &mut self,
        violation: &Violation,
        steps: &[Step],
        until: Option<Instant>,
        others: &mut Vec<FailureRecord>,
    ) -> Result<Rerun> {
        let Some(steps_outcome) = self.take_steps(steps, until, &mut |_| Ok(()))? else {
            return Ok(Rerun::CutOff);
        };
        let Some(met) = steps_outcome.violation.filter(|_| !steps_outcome.is_barred) else {
            return Ok(Rerun::Otherwise);
        };
        if met.is_like(violation) {
            return Ok(Rerun::Failed(steps_outcome.steps, steps_outcome.given, met));
        }
        others.push(FailureRecord {
            violation: met,
            path: steps[..steps_outcome.steps.length].to_vec(),
            idle: steps_outcome.steps.idle,
            given: steps_outcome.given,
            guess: None,
        });
        Ok(Rerun::Otherwise)
    }

    /// Start the app, take `steps` in it and answer what went wrong, looking after each step as an
    /// exploration does. A step whose element is not there is passed over, and so is one that would reach
    /// what is to be [left alone](Self::avoid).
    ///
    /// # Errors
    ///
    /// As [`Self::run`].
    pub fn replay(&mut self, steps: &[Step]) -> Result<ReplayOutcome> {
        let StepsOutcome {
            steps: Failing { length, idle },
            violation,
            ..
        } = self
            .take_steps(steps, None, &mut |_| Ok(()))?
            .unwrap_or_default();
        let ran = steps[..length].iter().enumerate();
        Ok(ReplayOutcome {
            taken: ran
                .filter(|(at, _)| !idle.contains(at))
                .map(|(_, step)| step.clone())
                .collect(),
            violation,
        })
    }

    /// What `steps` come to in a fresh run of the app; nothing when `until` came before the last of them was
    /// taken. `arrived` is shown the app after the last of them, where nothing went wrong and nothing is
    /// left alone that one would have reached.
    fn take_steps(
        &mut self,
        steps: &[Step],
        until: Option<Instant>,
        arrived: &mut dyn FnMut(&mut RunningApp<'_, '_>) -> Result<()>,
    ) -> Result<Option<StepsOutcome>> {
        let is_late = || until.is_some_and(|until| Instant::now() >= until);
        if is_late() {
            return Ok(None);
        }
        let driver = self.started()?;
        let mut steps_outcome = StepsOutcome::default();
        let mut run = match RunningApp::open(driver, self.patience, &self.conditions)? {
            StartOutcome::Run(run) => run,
            StartOutcome::Wrong(violation) => {
                steps_outcome.violation = Some(violation);
                return Ok(Some(steps_outcome));
            }
        };
        for (at, step) in steps.iter().enumerate() {
            if is_late() {
                return Ok(None);
            }
            steps_outcome.steps.length = at + 1;
            let came = run.take(step, at + 1 == steps.len())?;
            let values = run.take_values();
            if !values.is_empty() {
                steps_outcome.given.insert(at, values);
            }
            if matches!(came, Came::Barred | Came::Missed(_) | Came::Refused) {
                steps_outcome.steps.idle.push(at);
            }
            match came {
                Came::Barred => steps_outcome.is_barred = true,
                Came::Missed(None) | Came::Refused | Came::Taken { .. } => {}
                Came::Left => return Ok(Some(steps_outcome)),
                Came::Wrong(violation) | Came::Missed(Some(violation)) => {
                    steps_outcome.violation = Some(violation);
                    return Ok(Some(steps_outcome));
                }
            }
        }
        if !steps_outcome.is_barred {
            arrived(&mut run)?;
        }
        Ok(Some(steps_outcome))
    }
}

impl fmt::Debug for Explore<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Explore")
            .field("seed", &self.seed)
            .field("steps", &self.steps)
            .field("mix", &self.mix)
            .finish_non_exhaustive()
    }
}

/// How far an exploration has come: what [`Explore::watch`] is told.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct Progress {
    /// The steps the search took: not those that shorten a failure or [repeat](Explore::repeating_for) a way.
    pub steps: u32,
    /// How often the app was started for them.
    pub launches: u32,
    /// How many different screens were seen.
    pub screens: usize,
    /// How many places of the application's code ran.
    pub places: usize,
    /// How many different failures were come upon.
    pub failures: usize,
    /// How often a way that leads back was [repeated](Explore::repeating_for), of all such ways.
    pub rounds: u32,
    /// While a failure is shortened, the length of the shortest list of steps that failed so far.
    pub shortening: Option<usize>,
    /// While the ways to the defects are shortened ([`Explore::audits`]), how many are left.
    pub ways: Option<usize>,
}

/// The size of text a caller set in a window that shows `environment`.
fn own_size(environment: Environment) -> Option<TextScale> {
    environment.emulated?.text_scale
}

/// Show whoever looks the app again, after a look of the exploration's own.
fn see_anew(seen: &mut Option<Box<Sees<'_>>>, run: &mut RunningApp<'_, '_>) {
    if let Some(see) = seen {
        let window = run.window();
        see(
            &Sight {
                window,
                after: None,
            },
            run.driver(),
        );
    }
}

/// Tell whoever watches.
fn tell(watched: &mut Option<Box<Watches<'_>>>, progress: Progress) {
    if let Some(watch) = watched {
        watch(&progress);
    }
}

/// What an exploration has learned so far.
struct Search {
    rng: Rng,
    map: Map,
    places: BTreeSet<Place>,
    silent: Vec<Step>,
    silent_moves: BTreeSet<Move>,
    /// The operations that were given values, each with the first step that gave some while the app refused them all.
    given: BTreeMap<Move, Option<Step>>,
    taken: u32,
    launches: u32,
    /// How often a way that leads back was gone.
    rounds: u32,
    repeated_loops: Vec<RepeatedLoop>,
    unread_heap: Option<String>,
    /// How many ways back were known as the repeating began.
    ways_back: usize,
    /// The failures come upon and not shortened yet, each once.
    met: VecDeque<FailureRecord>,
    found_defects: Vec<FoundDefect>,
    /// What of the clock was spent on shortening failures.
    shortened: Duration,
    /// What is wrong with the screens it came by.
    defects: Defects,
}

impl Search {
    /// How far it has come.
    fn progress(&self) -> Progress {
        Progress {
            steps: self.taken,
            launches: self.launches,
            screens: self.map.screens(),
            places: self.places.len(),
            failures: self.found_defects.len() + self.met.len(),
            rounds: self.rounds,
            shortening: None,
            ways: None,
        }
    }

    /// `step`, a move of `of`, was given values and came to `came`.
    fn gave(&mut self, of: Move, step: &Step, came: &Came) {
        let Some((_, operation, _)) = step.operation() else {
            return;
        };
        let of = of.whatever_given(operation);
        match came {
            Came::Refused => {
                self.given.entry(of).or_insert_with(|| Some(step.clone()));
            }
            Came::Taken { .. } | Came::Wrong(_) | Came::Left => {
                self.given.insert(of, None);
            }
            // It says nothing of the values: the element may have gone.
            Came::Missed(_) | Came::Barred => {}
        }
    }

    /// The exploration came upon `failed`.
    fn come_upon(&mut self, failed: FailureRecord) {
        let mut found_defects = self.found_defects.iter_mut();
        match found_defects.find(|found_defect| found_defect.violation.is_like(&failed.violation)) {
            Some(known) => known.times += 1,
            None => self.meet(failed),
        }
    }

    /// Keep `failed` to be shortened, unless it is known.
    fn meet(&mut self, failed: FailureRecord) {
        let known = self
            .found_defects
            .iter()
            .map(|found_defect| &found_defect.violation);
        let mut known = known.chain(self.met.iter().map(|met| &met.violation));
        if !known.any(|violation| violation.is_like(&failed.violation)) {
            self.met.push_back(failed);
        }
    }
}

/// A failure as it was come upon.
struct FailureRecord {
    violation: Violation,
    /// The steps since the app started, the failing one last.
    path: Vec<Step>,
    /// The places in it of those that were seen to find nothing to be done on.
    idle: Vec<usize>,
    /// What those with arguments gave, by their places in it.
    given: BTreeMap<usize, ArgumentValues>,
    /// The shortest way known to where the last one was taken, and that one.
    guess: Option<Vec<Step>>,
}

impl FailureRecord {
    /// `violation`, after what `path` holds.
    fn after(path: rounds::Path, violation: Violation) -> Self {
        Self {
            violation,
            path: path.steps,
            idle: path.idle,
            given: path.given,
            guess: None,
        }
    }

    /// It as something found, with all the steps that had led to it.
    fn as_it_was(&self, patience: Duration) -> FoundDefect {
        FoundDefect {
            violation: self.violation.clone(),
            steps: self.path.clone(),
            idle: self.idle.clone(),
            given: self.given.clone(),
            first: self.path.len(),
            runs: 0,
            is_minimal: false,
            again: Again { failed: 0, runs: 0 },
            times: 1,
            patience,
        }
    }
}

/// What a list of steps that failed once came to when it was run again.
enum Rerun {
    /// It failed the same way, its steps with arguments giving these.
    Failed(Failing, BTreeMap<usize, ArgumentValues>, Violation),
    /// It did not, or it is none to answer.
    Otherwise,
    /// Its time was over before its steps were.
    CutOff,
}

/// What a list of steps came to in a fresh run of the app.
#[derive(Default)]
struct StepsOutcome {
    /// How far it was run, and which steps were not there to take.
    steps: Failing,
    /// What those with arguments gave, by their places.
    given: BTreeMap<usize, ArgumentValues>,
    /// Whether one of those would have reached what is left alone. Such a list is none to answer: whoever
    /// takes its steps elsewhere does reach that.
    is_barred: bool,
    violation: Option<Violation>,
}

/// `offer` on `element` as a step, the element named by the locator the app derives for it. None when
/// the app has none, since the element is gone or like another.
fn aim(
    run: &mut RunningApp<'_, '_>,
    rng: &mut Rng,
    offer: &Offer,
    element: ElementId,
) -> Result<Option<Step>> {
    let gesture = match &offer.act {
        OfferedAction::Press(chord) => return Ok(Some(Step::press(*chord))),
        OfferedAction::Gesture(gesture) => gesture.clone(),
        OfferedAction::Command { nth, argument, .. } => {
            let node = shown(run, element);
            let Some((node, label)) = node.and_then(|node| Some((node, node.commands.get(*nth)?)))
            else {
                return Ok(None);
            };
            let takes = arguments_of(node, (ActionName::Command, Some(label)));
            Gesture::Command {
                label: label.clone(),
                given: argument
                    .as_ref()
                    .map_or_default(|argument| draw(rng, takes, argument)),
            }
        }
        OfferedAction::Action { action, argument } => {
            let Some(node) = shown(run, element) else {
                return Ok(None);
            };
            let takes = arguments_of(node, (*action, None));
            Gesture::Action {
                action: *action,
                given: draw(rng, takes, argument),
            }
        }
        OfferedAction::DragToAnother => {
            let elements = offer.elements.iter().map(|(_, other)| *other);
            let others: Vec<ElementId> = elements.filter(|other| *other != element).collect();
            if others.is_empty() {
                return Ok(None);
            }
            let Some(to) = locator(run, others[rng.usize(..others.len())])? else {
                return Ok(None);
            };
            Gesture::DragTo(Box::new(to))
        }
    };
    Ok(locator(run, element)?.map(|element| Step::on(element, gesture)))
}

/// `element` as the run saw it last.
fn shown<'r>(run: &'r RunningApp<'_, '_>, element: ElementId) -> Option<&'r Node> {
    let mut nodes = run.tree.nodes.iter().map(flui_protocol::tree::Place::node);
    nodes.find(|node| node.id == element)
}

/// `argument`, and each other argument that is taken half of the time as it is filled and otherwise
/// at one of its samples: what goes wrong for one value alone is found by the first, what does for
/// two by the others.
fn draw(rng: &mut Rng, takes: &[ArgumentForm], argument: &SampleArgument) -> Samples {
    let mut drawn = Samples::new();
    for form in takes {
        let sample = if form.name == argument.name {
            Some(argument.sample)
        } else if rng.bool() {
            let samples = Sample::all_of(form);
            rng.choice(samples)
        } else {
            None
        };
        let sample = sample.map(|sample| match sample {
            // Anywhere between, but for where that is the value it is filled with.
            Sample::Between(_) => Some(Sample::Between(rng.u8(..)))
                .filter(|drawn| drawn.value(form).as_ref() != Some(&form.default))
                .unwrap_or(sample),
            _ => sample,
        });
        drawn.extend(sample.map(|sample| (form.name.to_string(), sample)));
    }
    drawn
}

/// A locator that finds `element` alone, in whichever window the steps are taken in.
fn locator(run: &mut RunningApp<'_, '_>, element: ElementId) -> Result<Option<Locator>> {
    let element = ElementRef {
        window: run.window(),
        element,
    };
    match run
        .driver()
        .call::<method::ElementLocator>(LocatorParams::new(element))
    {
        Ok(derived) => Ok(Some(in_any_window(derived.locator))),
        Err(error) => match violation::refused(error, run.driver()) {
            violation::StepRefusal::Broke(error) => Err(error),
            _ => Ok(None),
        },
    }
}

fn in_any_window(mut locator: Locator) -> Locator {
    locator.window = None;
    let within = |other: Option<Box<Locator>>| other.map(|other| Box::new(in_any_window(*other)));
    locator.within = within(locator.within);
    locator.has = within(locator.has);
    locator
}

/// What a list of steps came to in a fresh run of the app.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub struct ReplayOutcome {
    /// The steps that were taken: those whose element was there, up to the failure.
    pub taken: Vec<Step>,
    /// What went wrong, when something did.
    pub violation: Option<Violation>,
}

/// What an exploration came to.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
#[must_use]
pub struct Exploration {
    /// The seed its choices came from.
    pub seed: u64,
    /// The steps the search took: not those that shorten a failure or [repeat](Explore::repeating_for) a way.
    pub steps: u32,
    /// How often the app was started for them.
    pub launches: u32,
    /// How many different screens were seen.
    pub screens: usize,
    /// The places of the application's code that ran, a kind and a source location each
    /// (`handler src/lib.rs:46:26`). What is not among them no step reached, but for what ran in the
    /// step an app ended with, which tells nothing any more, and in an app that does not say what runs.
    pub places: Vec<String>,
    /// Taps on a control that did nothing at all: no code ran for them, the application's or the
    /// framework's, and the tree stayed as it was. Such a control is likely not wired up.
    pub silent: Vec<Step>,
    /// Operations the app refused with all the values they were given, though each value lay within what the app
    /// says the operation takes. It takes less than it says, or its fields bound one another and were not met
    /// together; such an operation was performed only as it is filled in, if at all.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub refused: Vec<Step>,
    /// The ways that led back to where they began, each as it was [repeated](Explore::repeating_for), and
    /// what the app's heap did.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub repeated: Vec<RepeatedLoop>,
    /// Why none was: the app's host does not say what its heap holds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unread_heap: Option<String>,
    /// How many ways that lead back the search had seen. Those that are not in [`Self::repeated`] had no turn in
    /// the time, or led elsewhere or into a failure when they were gone again.
    #[serde(default)]
    pub ways_back: usize,
    /// What went wrong, each failure once, and no more than were [looked for](Explore::failures).
    pub found: Vec<FoundDefect>,
    /// The [audits](Explore::audits) of the screens as the app shows them.
    #[serde(default)]
    pub audits: Audits,
    /// Those with [larger text](Explore::at_larger_text), of each different screen once.
    #[serde(default)]
    pub audits_at_larger_text: Audits,
    /// What is wrong with the screens it came by, each kind of defect once, in the order they were come
    /// upon, and then those [larger text](Explore::at_larger_text) alone shows: only with [`Explore::audits`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub defects: Vec<Defect>,
    /// What ended the exploration before its time: the word of whoever [waited for it](Explore::interruptible),
    /// or, when something was found by then, the app that did not start again or the connection that broke.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cut_short: Option<String>,
}

impl Exploration {
    /// Whether nothing went wrong.
    #[must_use]
    pub const fn is_clean(&self) -> bool {
        self.found.is_empty()
    }

    /// Fail the test that calls this when something went wrong, saying what and by which steps.
    ///
    /// # Panics
    ///
    /// When [`Self::found`] is not empty.
    #[track_caller]
    pub fn assert_clean(&self) {
        assert!(self.is_clean(), "{self}");
    }
}

impl fmt::Display for Exploration {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "seed {}: {} steps in {} starts of the app, {} screens, {} places of its code",
            self.seed,
            self.steps,
            self.launches,
            self.screens,
            self.places.len(),
        )?;
        for found_defect in &self.found {
            write!(f, "\n{found_defect}")?;
        }
        for repeated_loop in self
            .repeated
            .iter()
            .filter(|repeated_loop| repeated_loop.keeps().is_some())
        {
            write!(f, "\n{repeated_loop}")?;
        }
        if let Some(why) = &self.unread_heap {
            write!(f, "\nwhat stays on the heap is not known: {why}")?;
        }
        if let Some(why) = &self.cut_short {
            write!(f, "\ncut short: {why}")?;
        }
        for defect in &self.defects {
            write!(f, "\ndefect: {defect}")?;
        }
        for (audits, at) in [
            (&self.audits, ""),
            (&self.audits_at_larger_text, " with larger text"),
        ] {
            if let Some(why) = &audits.why_unanswered {
                write!(
                    f,
                    "\n{} audits{at} went unanswered: {why}",
                    audits.unanswered
                )?;
            }
            for UncheckedRule { rule, reason, .. } in &audits.not_checked {
                write!(f, "\nnot checked everywhere{at}: {}, {reason}", rule.name())?;
            }
            if audits.truncated > 0 {
                write!(f, "\na screen{at} has {} findings more", audits.truncated)?;
            }
        }
        let lists = [
            ("nothing came of", &self.silent),
            ("refused with all the values given", &self.refused),
        ];
        for (what, steps) in lists {
            if !steps.is_empty() {
                write!(f, "\n{what}:")?;
            }
            for step in steps {
                write!(f, "\n  {step}")?;
            }
        }
        Ok(())
    }
}

/// How often a list of steps failed when it was run again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub struct Again {
    /// The runs that failed the same way.
    pub failed: u32,
    /// All of them.
    pub runs: u32,
}

/// Something that went wrong, and the shortest way there that was found.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub struct FoundDefect {
    /// What.
    pub violation: Violation,
    /// The steps, from a fresh start of the app: the shortest list that was run and failed, or all those that
    /// had led to it where none did.
    pub steps: Vec<Step>,
    /// The places in [`steps`](Self::steps) of those that found nothing to be done on when the list last
    /// failed: their element was not there or would not have it, and all they did was take their time.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub idle: Vec<usize>,
    /// The values the steps with arguments gave when the list last failed, by their places in
    /// [`steps`](Self::steps): what each [`Sample`] came to then.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub given: BTreeMap<usize, ArgumentValues>,
    /// How many steps had led to it when it was come upon, those tried in vain among them.
    pub first: usize,
    /// How many runs of the app shortening it took.
    pub runs: u32,
    /// Whether no step of the list can be left out alone. False when it did not fail again, and when
    /// the runs or the time allowed ([`Explore::runs`], [`Explore::shortening_for`]) were spent first.
    pub is_minimal: bool,
    /// How often the list failed when it was run again. Fewer times than it was run means that something
    /// other than the steps decides: a race, the time, a random number.
    pub again: Again,
    /// How often the exploration came upon it.
    pub times: u32,
    /// What the exploration gave each step to settle, which the test written of it gives too.
    patience: Duration,
}

impl FoundDefect {
    /// The Rust test that takes the steps in a fresh run of the app and fails as long as they go wrong:
    /// named and launched as `options` say, against the driver's own API.
    ///
    /// Each step is taken in the window the app opened last, and the app [settles](Driver::settle) where the
    /// exploration let it. No window's log may tell of a failure, and an app that ends or refuses a step fails
    /// the test at that step, but for one that had been [idle](Self::idle), and for an app that ends well
    /// at the step it had broken at. What the driver's API does not check, a condition of the exploration's
    /// own among it, stands at the end as a `todo!` that names it.
    ///
    /// # Errors
    ///
    /// As [`codegen`](crate::trace::codegen).
    pub fn to_test(&self, options: &CodegenOptions) -> Result<String> {
        let line = |line: &str| TestLine::Statement(line.to_owned());
        let settle = format!(
            "driver.settle(std::time::Duration::from_millis({}))",
            self.patience.as_millis()
        );
        let settled = || line(&format!("{settle}?;"));
        // An app that ended is asked how, and may have ended well by then.
        let ends = matches!(self.violation, Violation::Ended { .. });
        let last = self.steps.len().checked_sub(1);
        let is_kept = ends && last.is_some_and(|last| !self.idle.contains(&last));
        let mut lines = Vec::new();
        if !ends || !self.steps.is_empty() {
            lines.push(settled());
        }
        for (at, step) in self.steps.iter().enumerate() {
            let is_last = Some(at) == last;
            let filled = ArgumentValues::new();
            let (method, params) = step.call(self.given.get(&at).unwrap_or(&filled));
            let is_idle = self.idle.contains(&at);
            lines.push(if is_idle {
                TestLine::Attempt(method, params, self.patience)
            } else if is_last && ends {
                TestLine::Kept("last", method, params)
            } else {
                TestLine::Gesture(method, params)
            });
            // One that found nothing to be done on was waited for, whatever its haste.
            if !(is_last && ends) && (!step.hurried || is_idle || is_last) {
                lines.push(settled());
            }
        }
        let end = match &self.violation {
            Violation::Failed { .. } => {
                lines.extend(
                    [
                        "for window in driver.windows()? {",
                        "let failures = driver.window(window).log(None)?.entries;",
                        "assert!(failures.is_empty(), \"{failures:?}\");",
                        "}",
                    ]
                    .map(line),
                );
                "Ok(())".to_owned()
            }
            Violation::Ended { .. } => {
                let last = if is_kept {
                    "        Ok(()) => last.map(drop),\n"
                } else {
                    ""
                };
                format!(
                    "match {settle} {{\n{last}\
                     \x20       // It may end here, as an app does whose last window closed.\n\
                     \x20       Err(flui_driver::Error::Gone {{ exit: Some(0), .. }} \
                     | flui_driver::Error::ShuttingDown {{ .. }}) => Ok(()),\n\
                     \x20       came => came,\n    }}"
                )
            }
            Violation::Unresponsive { .. } | Violation::OutOfReach { .. } => "Ok(())".to_owned(),
            wrong @ (Violation::Held { .. }
            | Violation::BrokenTree { .. }
            | Violation::Broken { .. }) => {
                let what = format!("check what must hold here: {wrong}");
                format!("todo!(\"{{}}\", {what:?})")
            }
        };
        let about = format!("Written by `flui_driver::explore`: {}", self.violation);
        crate::trace::test_of_lines(&about, lines, &end, options)
    }
}

impl fmt::Display for FoundDefect {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Again { failed, runs } = self.again;
        write!(
            f,
            "{}\n  in {} of the {} steps that led to it, {failed} times of {runs}",
            self.violation,
            self.steps.len(),
            self.first,
        )?;
        if let Violation::Failed {
            handler: Some(at), ..
        } = &self.violation
        {
            write!(f, ", after the handler {at}")?;
        }
        if !self.is_minimal {
            f.write_str(", perhaps not the fewest")?;
        }
        for (at, step) in self.steps.iter().enumerate() {
            write!(f, "\n  {}. {step}", at + 1)?;
            if let Some(given) = self.given.get(&at) {
                let given = given.iter().map(|(name, value)| format!("{name}: {value}"));
                write!(f, " ({})", given.collect::<Vec<_>>().join(", "))?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::time::Duration;

    use flui_protocol::arguments::{ArgumentForm, ArgumentKind};
    use flui_protocol::locator::Locator;

    use super::{Again, FoundDefect, Gesture, Rng, Sample, SampleArgument, Step, Violation, draw};
    use crate::trace::CodegenOptions;

    fn tap(name: &str) -> Step {
        Step::on(Locator::identifier(name), Gesture::Tap)
    }

    /// An offer of one argument between its ends gives another value than the operation is filled with, whatever is
    /// drawn, and the arguments beside it are given now and then.
    #[test]
    fn a_draw_between_the_ends_is_not_what_is_filled_in() {
        let names = ["Small", "Medium", "Large"].map(Into::into).into();
        let whole = ArgumentKind::Integer {
            least: 1_i64.into(),
            most: 12_i64.into(),
        };
        let takes = [
            ArgumentForm::new("count", whole, 1.into()),
            ArgumentForm::new("size", ArgumentKind::Variant { names }, "Small".into()),
        ];
        for tried in &takes {
            let argument = SampleArgument {
                name: tried.name.to_string(),
                sample: Sample::MIDDLE,
            };
            let mut together = 0;
            for seed in 0..200 {
                let drawn = draw(&mut Rng::with_seed(seed), &takes, &argument);
                together += usize::from(drawn.len() == takes.len());
                for form in &takes {
                    let Some(sample) = drawn.get(&*form.name) else {
                        assert_ne!(form.name, tried.name, "it is the one tried");
                        continue;
                    };
                    assert_ne!(sample.value(form), Some(form.default.clone()), "{sample:?}");
                }
            }
            assert!((50..150).contains(&together), "{together} of 200");
        }
    }

    /// The body of the test written of an app that ended after `steps`.
    fn written(steps: Vec<Step>, idle: Vec<usize>) -> Vec<String> {
        let found_defect = FoundDefect {
            violation: Violation::Ended {
                exit: None,
                message: "gone".to_owned(),
            },
            first: steps.len(),
            steps,
            idle,
            given: BTreeMap::new(),
            runs: 0,
            is_minimal: false,
            again: Again { failed: 0, runs: 0 },
            times: 1,
            patience: Duration::from_millis(5),
        };
        let test = found_defect.to_test(&CodegenOptions::new("it_ends", "launch()"));
        let test = test.expect("a test");
        let body = test.lines().skip_while(|line| !line.contains("launch()"));
        body.skip(1)
            .map(|line| line.trim().replace("std::time::Duration::from_millis", ""))
            .collect()
    }

    /// A step is waited for in the test where the exploration waited for it: not after a hurried one,
    /// unless that found nothing to be done on. The step the app ended at may end it well, and so may its
    /// start.
    #[test]
    fn a_test_waits_where_the_exploration_did() {
        let taps = |name: &str| {
            format!(
                "driver.top_window()?.act::<method::ElementTap>\
                 (TapParams::new(Locator::identifier(\"{name}\")))?;"
            )
        };
        let tries = |name: &str| {
            let limited = ".options(GestureOptions::default().timeout_ms(5)));";
            let tried = taps(name).replace(")?;", limited);
            format!("let _ = {tried}")
        };
        let ends = |last: &'static [&'static str]| {
            let end = [
                "// It may end here, as an app does whose last window closed.",
                "Err(flui_driver::Error::Gone { exit: Some(0), .. } | flui_driver::Error::ShuttingDown { .. }) \
                 => Ok(()),",
                "came => came,",
                "}",
                "}",
            ];
            ["match driver.settle((5)) {"]
                .into_iter()
                .chain(last.iter().copied())
                .chain(end)
                .collect::<Vec<_>>()
        };
        let settle = "driver.settle((5))?;";
        let steps = vec![tap("a").hurried(), tap("b").hurried(), tap("c")];
        let (a, b) = (taps("a"), tries("b"));
        let kept = format!("let last = {}", taps("c").replace("?;", ";"));
        let expected = [
            vec![settle, &a, &b, settle, &kept],
            ends(&["Ok(()) => last.map(drop),"]),
        ];
        assert_eq!(written(steps, vec![1]), expected.concat());
        // The last step found nothing to be done on, and the app was seen to have ended after it.
        let (a, b) = (taps("a"), tries("b"));
        let expected = [vec![settle, &a, settle, &b], ends(&[])];
        assert_eq!(
            written(vec![tap("a"), tap("b")], vec![1]),
            expected.concat()
        );
        assert_eq!(written(Vec::new(), Vec::new()), ends(&[]));
    }
}
