//! What an exploration has learned of an app: which acts were tried on which screen and in which state
//! of it, what each came to and where it led. It says what to do next, and the shortest way to a screen
//! it has seen.
//!
//! An act is chosen for what it promises, by one measure for what is at hand and what is a way off:
//!
//! - **one never tried on its screen** promises as much as its like has brought so far. An act that
//!   opened screens or ran new code wherever it was tried is worth a detour; a key that never did
//!   anything is tried once the rest is. One on an element that is on no other screen promises more;
//! - **one tried there, but never on this element with the screen saying what it says now** promises half
//!   of that where the app's code runs for it, and the less the more often it was tried so. This is how a
//!   state builds up that no screen names: a basket is emptied at one, at two and at three, and what was
//!   left out at two is made good before what there is to do at ten. And it is how each row of a menu
//!   has its turn, and a list of a thousand rows does not take all there is;
//! - **any other** promises little, the less the more often it was tried.
//!
//! One of those at hand that promise about as much as the best is taken.
//!
//! Each time an act could not be done on its screen leaves it a quarter of its promise there. What is a
//! way off promises the less the longer the way, and a fresh start of the app is a way of a few
//! steps. Ways lead from state to state where the app came to the same one again, and from screen to
//! screen where it does not, as one that shows the time never does. They go by pointers: what a key comes
//! to is up to what holds the focus, so one is pressed only where it is at hand. One act in [`WANDER`] is
//! chosen by its weight alone, so no order of the rules is the only one taken.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use fastrand::Rng;

use super::screen::{Attempt, ElementAction, Move, Offer, Place, Screen, State, Who, WindowView};
use super::step::{Act, Gesture, Step};

/// One choice in this many follows the mix alone.
const WANDER: u32 = 16;

/// How much more an act on an element of a kind tried nowhere promises than one tried on another screen.
const NEW_KIND: f64 = 8.0;

/// What an act tried on its screen promises while the screen says what it never said when it was.
const NEW_STATE: f64 = 0.5;

/// What an act promises that was tried while the screen said just this.
const KNOWN: f64 = 0.05;

/// How much of the best promise at hand another has to make to be chosen beside it. The rest have their
/// turn once the best is tried: a promise falls with each try.
const CLOSE: f64 = 0.5;

/// What is left of a promise where none of the app's code runs for the act.
const IDLE: f64 = 0.05;

/// How often a way may lead elsewhere than it did before it is no longer taken for one.
const MISLED: u32 = 3;

/// What is left of a promise for each time the act could not be done on its screen: it may be covered now
/// and not later.
const MISSED: f64 = 0.25;

/// What is left of what a fresh start of the app promises for each one before it, in a row, that brought
/// nothing new.
const IN_VAIN: f64 = 0.5;

/// How many steps a fresh start of the app counts for.
const START: usize = 3;

/// The most states looked at for one choice, the nearest ones: there is no end to those of a counter.
const NEAREST: usize = 200;

/// What an exploration does next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Next {
    /// The offer at this place of the list, on the element at that place of its own.
    Offer { offer: usize, element: usize },
    /// Start the app again: what promises most is nearest from there.
    StartAgain,
}

/// What an act came to that was taken and left the app running.
#[derive(Debug)]
pub(super) struct Outcome<'s> {
    /// Places of the app's code it was the first to reach.
    pub(super) new_places: usize,
    /// Whether any of the app's code ran for it.
    pub(super) ran: bool,
    /// The step it was done by.
    pub(super) step: &'s Step,
}

/// What trying a move on a screen came to.
#[derive(Debug, Clone, Default)]
struct MoveOutcome {
    /// Whether it is a key, which is offered only while its element holds the focus. No way promises that.
    is_key: bool,
    /// How often it is chosen, against the screen's other offers.
    weight: f64,
    times: u32,
    /// The elements it was tried on.
    on: BTreeSet<Who>,
    /// How often that was in a state, or on an element, it had not been tried in.
    anew: u32,
    /// Whether any of the app's code ever ran for it here.
    ran: bool,
    /// Where it led from each element.
    to: BTreeMap<Who, MoveDestination>,
    /// How often it was tried since it was last done, and could not be.
    missed: u32,
    /// The elements from which it leaves the app, or what the exploration stays within.
    leaves: BTreeSet<Who>,
}

/// Where a move led when it was last done.
#[derive(Debug, Clone)]
struct MoveDestination {
    to: Screen,
    step: Step,
    /// How often it led elsewhere than the time before, or nowhere, for it could not be done.
    misled: u32,
}

impl MoveOutcome {
    /// What it promises in a state, or on an element, it was not tried in.
    fn promise_anew(&self) -> f64 {
        let runs = if self.ran { 1.0 } else { IDLE };
        self.weight * runs * NEW_STATE / f64::from(self.anew.max(1)) * after_misses(self.missed)
    }
}

/// What was done in a state.
#[derive(Debug)]
struct StateActions {
    /// The screen it is a state of.
    screen: Screen,
    /// The moves it offers on an element they were not tried on in it, the keys aside.
    left: BTreeSet<Move>,
    tried: BTreeSet<Attempt>,
    /// The state each led to when it was last done, and the step that did.
    to: BTreeMap<Attempt, (State, Step)>,
}

/// What one deed has brought on every element it was tried on.
#[derive(Debug, Clone, Copy, Default)]
struct ActionEffects {
    times: u32,
    /// How often it opened a screen never seen or ran code that never ran.
    new: u32,
}

/// See the [module docs](self).
#[derive(Debug, Default)]
pub(super) struct Map {
    screens: BTreeMap<Screen, BTreeMap<Move, MoveOutcome>>,
    states: BTreeMap<State, StateActions>,
    /// Moves tried on any screen.
    tried: BTreeSet<Move>,
    brought: BTreeMap<ElementAction, ActionEffects>,
    /// What the app opens on.
    first: Option<First>,
    /// How often in a row the app was started and nothing new came of it ([`Self::reset_vain_starts`]).
    vain: u32,
}

/// What the app opens on.
#[derive(Debug)]
struct First {
    at: (Screen, State),
    /// What it offers there. A way that begins with an element that was only there later is none from a start.
    offered: BTreeSet<Attempt>,
}

/// Steps that lead from a state back to it.
#[derive(Debug, Clone)]
pub(super) struct Round {
    /// The way to where it begins, from what the app opens on.
    pub(super) way: Vec<Step>,
    pub(super) steps: Vec<Step>,
    /// Where it begins and ends.
    pub(super) state: State,
}

/// The shortest known way to a place, a screen or a state of one.
struct Way<'m, P> {
    length: usize,
    /// What it begins with.
    first: Option<Attempt>,
    /// Its last step, what that did, and the place it was taken in.
    last: Option<(P, Attempt, &'m Step)>,
}

/// The shortest known ways from `from`, the nearest `most` places first. `leads` says where what is done in
/// a place leads. A way begins with an act of `begins`, which is what `from` offers now, and goes on by
/// pointers alone.
fn ways<'m, P: Copy + Ord, L: Iterator<Item = (Attempt, P, &'m Step)>>(
    from: P,
    most: usize,
    begins: &BTreeSet<Attempt>,
    leads: impl Fn(P) -> L,
) -> BTreeMap<P, Way<'m, P>> {
    let start = Way {
        length: 0,
        first: None,
        last: None,
    };
    let mut ways = BTreeMap::from([(from, start)]);
    let mut next = VecDeque::from([(from, 0, None)]);
    while let Some((at, length, first)) = next.pop_front() {
        for (what, to, step) in leads(at) {
            if ways.len() == most {
                return ways;
            }
            // Past the first step nothing says what holds the focus, and so what a key would come to.
            let is_open = if length == 0 {
                begins.contains(&what)
            } else {
                step.element().is_some()
            };
            if !is_open || ways.contains_key(&to) {
                continue;
            }
            let (length, first) = (length + 1, first.or(Some(what)));
            let last = Some((at, what, step));
            let way = Way {
                length,
                first,
                last,
            };
            ways.insert(to, way);
            next.push_back((to, length, first));
        }
    }
    ways
}

/// The steps of the way to `to`, the first one first, each with what it does and the place it leads to; none
/// where no way leads there.
fn walk<P: Copy + Ord>(
    ways: &BTreeMap<P, Way<'_, P>>,
    mut to: P,
) -> Option<Vec<(Attempt, P, Step)>> {
    let mut steps = Vec::new();
    let mut way = ways.get(&to)?;
    while let Some((before, what, step)) = way.last {
        steps.push((what, to, step.clone()));
        to = before;
        way = ways.get(&to)?;
    }
    steps.reverse();
    Some(steps)
}

/// As [`steps_of`], and the app is waited for after each, whatever the haste it was first taken in.
fn awaited<P>(walk: Vec<(Attempt, P, Step)>) -> Vec<Step> {
    let steps = steps_of(walk).into_iter();
    steps
        .map(|step| Step {
            hurried: false,
            ..step
        })
        .collect()
}

fn steps_of<P>(walk: Vec<(Attempt, P, Step)>) -> Vec<Step> {
    walk.into_iter().map(|(.., step)| step).collect()
}

/// The most a place another than the first of `ways` promises for the way there, which is `before` steps
/// longer than they say, and what that way begins with.
fn best_way_off<P: Copy>(
    ways: &BTreeMap<P, Way<'_, P>>,
    before: usize,
    promise: impl Fn(P) -> f64,
) -> (f64, Option<Attempt>) {
    let mut best = (0.0, None);
    for (at, way) in ways {
        if way.length > 0 {
            let promise = promise(*at) / away(before + way.length);
            if promise > best.0 {
                best = (promise, way.first);
            }
        }
    }
    best
}

impl Map {
    /// How many screens were seen.
    pub(super) fn screens(&self) -> usize {
        self.screens.len()
    }

    /// The app opened on `window_view`.
    pub(super) fn opened(&mut self, window_view: &WindowView) {
        self.first = Some(First {
            at: (window_view.screen, window_view.state),
            offered: offered(window_view),
        });
        self.vain = self.vain.saturating_add(1);
        self.see(window_view);
    }

    /// `window_view` is what is on now. Whether that screen was never seen before.
    ///
    /// What was offered on that screen before, was never tried and is offered no more is forgotten: no
    /// way leads back for it.
    pub(super) fn see(&mut self, window_view: &WindowView) -> bool {
        let is_new = !self.screens.contains_key(&window_view.screen);
        if is_new {
            self.reset_vain_starts();
        }
        let moves = self.screens.entry(window_view.screen).or_default();
        let offered: BTreeSet<Move> = window_view.offers.iter().map(|offer| offer.of).collect();
        moves.retain(|of, move_outcome| move_outcome.times > 0 || offered.contains(of));
        for offer in &window_view.offers {
            let move_outcome = moves.entry(offer.of).or_default();
            move_outcome.weight = offer.weight;
            move_outcome.is_key = offer.is_key();
        }
        let left = window_view
            .offers
            .iter()
            .filter(|offer| !offer.is_key() && self.is_left(window_view, offer));
        let left = left.map(|offer| offer.of).collect();
        self.stood(window_view).left = left;
        is_new
    }

    fn stood(&mut self, window_view: &WindowView) -> &mut StateActions {
        self.states
            .entry(window_view.state)
            .or_insert_with(|| StateActions {
                screen: window_view.screen,
                left: BTreeSet::new(),
                tried: BTreeSet::new(),
                to: BTreeMap::new(),
            })
    }

    /// Something new came of this start of the app: a screen, a place of its code, an act on an element it had not
    /// been tried on there. That a state is new is none, for a clock makes each one so.
    pub(super) fn reset_vain_starts(&mut self) {
        self.vain = 0;
    }

    /// `what` was chosen on `from` and could not be done there.
    pub(super) fn missed(&mut self, from: &WindowView, what: Attempt) {
        self.stood(from).to.remove(&what);
        let move_outcome = self.tried_on(from.screen, what.of);
        move_outcome.missed = move_outcome.missed.saturating_add(1);
        if let Some(move_destination) = move_outcome.to.get_mut(&what.on) {
            move_destination.misled += 1;
        }
    }

    /// `what`, tried on `from`, made the app fail.
    pub(super) fn failed(&mut self, from: &WindowView, what: Attempt) {
        self.count(from, what, false);
    }

    /// `what`, tried on `from`, leaves the app: it is not taken there again.
    pub(super) fn record_exit(&mut self, from: &WindowView, what: Attempt) {
        self.stood(from).to.remove(&what);
        let move_outcome = self.count(from, what, false);
        move_outcome.leaves.insert(what.on);
        move_outcome.to.remove(&what.on);
    }

    /// `what`, done on `from`, came to `outcome` and `there` is what is on now. Whether that was worth
    /// the step: it was never tried there, ran code that never ran or opened a screen never seen.
    pub(super) fn done(
        &mut self,
        from: &WindowView,
        what: Attempt,
        outcome: &Outcome<'_>,
        there: &WindowView,
    ) -> bool {
        let is_new = outcome.new_places > 0 || !self.screens.contains_key(&there.screen);
        let move_outcome = self.count(from, what, is_new);
        move_outcome.ran |= outcome.ran;
        let is_first = move_outcome.times == 1;
        let move_destination = move_outcome
            .to
            .entry(what.on)
            .or_insert_with(|| MoveDestination {
                to: there.screen,
                step: outcome.step.clone(),
                misled: 0,
            });
        if move_destination.to != there.screen {
            move_destination.to = there.screen;
            move_destination.misled += 1;
        }
        move_destination.step = outcome.step.clone();
        let led = (there.state, outcome.step.clone());
        self.stood(from).to.insert(what, led);
        self.see(there);
        is_new || is_first
    }

    fn count(&mut self, from: &WindowView, what: Attempt, is_new: bool) -> &mut MoveOutcome {
        if self.tried_on(from.screen, what.of).on.insert(what.on) {
            self.reset_vain_starts();
        }
        self.tried.insert(what.of);
        let is_anew = self.stood(from).tried.insert(what);
        let offer = from.offers.iter().find(|offer| offer.of == what.of);
        if !offer.is_some_and(|offer| self.is_left(from, offer)) {
            self.stood(from).left.remove(&what.of);
        }
        let action_effects = self.brought.entry(what.of.action).or_default();
        action_effects.times = action_effects.times.saturating_add(1);
        action_effects.new = action_effects.new.saturating_add(u32::from(is_new));
        let move_outcome = self.tried_on(from.screen, what.of);
        move_outcome.times = move_outcome.times.saturating_add(1);
        move_outcome.anew = move_outcome.anew.saturating_add(u32::from(is_anew));
        move_outcome.missed = 0;
        move_outcome
    }

    fn tried_on(&mut self, screen: Screen, of: Move) -> &mut MoveOutcome {
        let moves = self.screens.entry(screen).or_default();
        moves.entry(of).or_default()
    }

    /// Whether `offer` stands on `here` for an element it was not tried on in this state, and does not
    /// leave from.
    fn is_left(&self, here: &WindowView, offer: &Offer) -> bool {
        offer.attempts().any(|what| self.is_untried(here, what))
    }

    fn is_untried(&self, here: &WindowView, what: Attempt) -> bool {
        let state_actions = self.states.get(&here.state);
        !state_actions.is_some_and(|state_actions| state_actions.tried.contains(&what))
            && !self.is_leaving(here, what)
    }

    fn is_leaving(&self, here: &WindowView, what: Attempt) -> bool {
        self.known(here.screen, what.of)
            .is_some_and(|move_outcome| move_outcome.leaves.contains(&what.on))
    }

    /// What to do on `here`; nothing when it offers nothing. `can_start_again` is whether the app did
    /// anything since it was started.
    pub(super) fn choose(
        &self,
        rng: &mut Rng,
        here: &WindowView,
        can_start_again: bool,
    ) -> Option<Next> {
        if rng.u32(..WANDER) == 0 {
            let weight = |offer: &Offer| {
                let stays = offer.attempts().any(|what| !self.is_leaving(here, what));
                if stays { offer.weight } else { 0.0 }
            };
            let offer = pick(rng, &here.offers, weight)?;
            return Some(self.on_one(rng, here, offer));
        }
        let promise = |offer: &Offer| self.promise(here, offer);
        let at_hand = here.offers.iter().map(promise).fold(0.0, f64::max);
        let (way_off, first) = self.best_off((here.screen, here.state), 0, &offered(here));
        let from_start = match self.first.as_ref().filter(|_| can_start_again) {
            Some(First { at, offered }) => {
                let there = self.untried(at.0).max(self.left(at.1)) / away(START);
                self.best_off(*at, START, offered).0.max(there) * after_starts(self.vain)
            }
            None => 0.0,
        };
        if from_start > at_hand.max(way_off) {
            return Some(Next::StartAgain);
        }
        if way_off > at_hand
            && let Some(first) = first
            && let Some(next) = here.offers.iter().enumerate().find_map(|(offer, of)| {
                let element = of.attempts().position(|what| what == first)?;
                Some(Next::Offer { offer, element })
            })
        {
            return Some(next);
        }
        let among_the_best = |offer: &Offer| {
            let promise = promise(offer);
            if promise < at_hand * CLOSE {
                0.0
            } else {
                promise
            }
        };
        let offer = pick(rng, &here.offers, among_the_best)?;
        Some(self.on_one(rng, here, offer))
    }

    /// The offer at `offer` on one of its elements: one it was not tried on in this state, or else one it
    /// does not leave from.
    fn on_one(&self, rng: &mut Rng, here: &WindowView, offer: usize) -> Next {
        let on = |fits: &dyn Fn(Attempt) -> bool| -> Vec<usize> {
            let attempts = here.offers[offer].attempts().enumerate();
            attempts
                .filter(|(_, what)| fits(*what))
                .map(|(at, _)| at)
                .collect()
        };
        let mut elements = on(&|what| self.is_untried(here, what));
        if elements.is_empty() {
            elements = on(&|what| !self.is_leaving(here, what));
        }
        let element = elements[rng.usize(..elements.len())];
        Next::Offer { offer, element }
    }

    fn known(&self, screen: Screen, of: Move) -> Option<&MoveOutcome> {
        self.screens.get(&screen)?.get(&of)
    }

    /// What `offer` promises on `here`.
    fn promise(&self, here: &WindowView, offer: &Offer) -> f64 {
        let Some(move_outcome) = self.known(here.screen, offer.of) else {
            return self.promise_untried(offer.of, offer.weight);
        };
        if offer.attempts().all(|what| self.is_leaving(here, what)) {
            return 0.0;
        }
        if move_outcome.times == 0 {
            return self.promise_untried(offer.of, offer.weight)
                * after_misses(move_outcome.missed);
        }
        if self.is_left(here, offer) {
            return move_outcome.promise_anew();
        }
        let runs = if move_outcome.ran { 1.0 } else { IDLE };
        offer.weight * runs * KNOWN / f64::from(move_outcome.times)
            * after_misses(move_outcome.missed)
    }

    /// What a move of `weight` promises on a screen it was never tried on.
    fn promise_untried(&self, of: Move, weight: f64) -> f64 {
        let action_effects = self.brought.get(&of.action).copied().unwrap_or_default();
        let hope = (1.0 + f64::from(action_effects.new)) / (1.0 + f64::from(action_effects.times));
        let new_kind = if self.tried.contains(&of) {
            1.0
        } else {
            NEW_KIND
        };
        weight * hope * new_kind
    }

    /// The most a move never tried on `screen` promises, the keys aside.
    fn untried(&self, screen: Screen) -> f64 {
        self.screens.get(&screen).map_or(0.0, |moves| {
            moves
                .iter()
                .filter(|(_, move_outcome)| move_outcome.times == 0 && !move_outcome.is_key)
                .map(|(of, move_outcome)| {
                    self.promise_untried(*of, move_outcome.weight)
                        * after_misses(move_outcome.missed)
                })
                .fold(0.0, f64::max)
        })
    }

    /// The most a move promises that was tried on the screen of `state`, and in it not on every element, the
    /// keys aside.
    fn left(&self, state: State) -> f64 {
        let Some(state_actions) = self.states.get(&state) else {
            return 0.0;
        };
        let left = state_actions.left.iter();
        left.filter_map(|of| self.known(state_actions.screen, *of))
            .filter(|move_outcome| move_outcome.times > 0)
            .map(MoveOutcome::promise_anew)
            .fold(0.0, f64::max)
    }

    /// The most that is promised a way off from the screen and the state `from`, `before` steps longer
    /// than it is from there, and what that way begins with, as [`ways`] says.
    fn best_off(
        &self,
        (screen, state): (Screen, State),
        before: usize,
        begins: &BTreeSet<Attempt>,
    ) -> (f64, Option<Attempt>) {
        let screens = ways(screen, usize::MAX, begins, |at| self.leads(at));
        let states = ways(state, NEAREST, begins, |at| self.leads_on(at));
        let screen = best_way_off(&screens, before, |at| self.untried(at));
        let state = best_way_off(&states, before, |at| self.left(at));
        if state.0 > screen.0 { state } else { screen }
    }

    /// The steps of the shortest known way from what the app opens on to `to`: to the state, or else to
    /// a like one of its screen.
    pub(super) fn way_to(&self, (screen, state): Place) -> Option<Vec<Step>> {
        let First { at, offered } = self.first.as_ref()?;
        let states = ways(at.1, usize::MAX, offered, |at| self.leads_on(at));
        walk(&states, state).map(steps_of).or_else(|| {
            let screens = ways(at.0, usize::MAX, offered, |at| self.leads(at));
            walk(&screens, screen).map(steps_of)
        })
    }

    /// The rounds known: steps that lead from a state back to it. Those by way of another screen come first,
    /// since what a screen leaves behind is left each time it closes; then those a person would go, by taps and
    /// in few steps. Each presses something none before it does, or comes to another screen by it.
    pub(super) fn rounds(&self) -> Vec<Round> {
        let Some(First { at, offered }) = self.first.as_ref() else {
            return Vec::new();
        };
        let ways_there = ways(at.1, NEAREST, offered, |at| self.leads_by_pointer(at));
        let mut known = Vec::new();
        for (&state, way) in &ways_there {
            for (what, to, step) in self.leads_by_pointer(state) {
                let back = if to != state {
                    self.way_between(to, state)
                } else if self.runs_code(state, what) {
                    Some(Vec::new())
                } else {
                    // Nothing of the app's ran that could keep anything.
                    None
                };
                if let Some(back) = back {
                    let steps = std::iter::once((what, to, step.clone())).chain(back);
                    known.push((state, way.length, steps.collect::<Vec<_>>()));
                }
            }
        }
        known.sort_by_cached_key(|(state, away, steps)| {
            let stays = steps
                .iter()
                .all(|(_, to, _)| self.screen_of(*to) == self.screen_of(*state));
            let effort: u32 = steps.iter().map(|(.., step)| effort(step)).sum();
            (stays, effort, steps.len(), *away)
        });
        let mut done = BTreeSet::new();
        let mut rounds = Vec::new();
        for (state, _, steps) in known {
            let mut is_new = false;
            for (what, to, _) in &steps {
                is_new |= done.insert((what.of.on, self.screen_of(*to)));
            }
            if is_new && let Some(way) = walk(&ways_there, state) {
                rounds.push(Round {
                    way: awaited(way),
                    steps: awaited(steps),
                    state,
                });
            }
        }
        rounds
    }

    /// The steps of the shortest known way from a state to another, by pointers alone.
    fn way_between(&self, from: State, to: State) -> Option<Vec<(Attempt, State, Step)>> {
        let begins = self.leads_by_pointer(from).map(|(what, ..)| what).collect();
        walk(
            &ways(from, NEAREST, &begins, |at| self.leads_by_pointer(at)),
            to,
        )
    }

    /// As [`Self::way_between`], for its steps alone.
    pub(super) fn steps_between(&self, from: State, to: State) -> Option<Vec<Step>> {
        self.way_between(from, to).map(awaited)
    }

    fn screen_of(&self, state: State) -> Option<Screen> {
        self.states
            .get(&state)
            .map(|state_actions| state_actions.screen)
    }

    /// Whether any of the app's code ever ran for `what` on the screen of `state`.
    fn runs_code(&self, state: State, what: Attempt) -> bool {
        self.screen_of(state)
            .and_then(|screen| self.known(screen, what.of))
            .is_some_and(|move_outcome| move_outcome.ran)
    }

    /// As [`Self::leads_on`], the least effort first, and but for the keys: what one comes to is up to what
    /// holds the focus.
    fn leads_by_pointer(&self, state: State) -> impl Iterator<Item = (Attempt, State, &Step)> {
        let leads = self.leads_on(state);
        let mut leads: Vec<_> = leads
            .filter(|(.., step)| step.element().is_some())
            .collect();
        leads.sort_by_key(|(.., step)| effort(step));
        leads.into_iter()
    }

    /// The screens that what was done on `screen` leads to, but for what has misled too often.
    fn leads(&self, screen: Screen) -> impl Iterator<Item = (Attempt, Screen, &Step)> {
        let moves = self.screens.get(&screen).into_iter().flatten();
        moves
            .flat_map(|(of, move_outcome)| {
                move_outcome
                    .to
                    .iter()
                    .map(|(on, move_destination)| (*of, *on, move_destination))
            })
            .filter(|(.., move_destination)| move_destination.misled < MISLED)
            .map(|(of, on, move_destination)| {
                (
                    Attempt { of, on },
                    move_destination.to,
                    &move_destination.step,
                )
            })
    }

    /// The states that what was done in `state` leads to.
    fn leads_on(&self, state: State) -> impl Iterator<Item = (Attempt, State, &Step)> {
        let state_actions = self.states.get(&state).into_iter();
        state_actions
            .flat_map(|state_actions| &state_actions.to)
            .map(|(what, (to, step))| (*what, *to, step))
    }
}

/// How much there is to a step, against others that lead to the same.
const fn effort(step: &Step) -> u32 {
    match &step.act {
        Act::On(_, Gesture::Tap) => 0,
        Act::On(_, Gesture::DoubleTap | Gesture::LongPress | Gesture::DragTo(_)) => 2,
        Act::On(..) | Act::Press(_) | Act::TextScale(_) => 1,
    }
}

/// What a promise a start of the app away is multiplied by after `vain` starts that brought nothing new. The
/// way there may have a step the app does not offer any more, which shows only on coming to it.
fn after_starts(vain: u32) -> f64 {
    IN_VAIN.powi(i32::try_from(vain).unwrap_or(i32::MAX))
}

fn offered(window_view: &WindowView) -> BTreeSet<Attempt> {
    window_view
        .offers
        .iter()
        .flat_map(Offer::attempts)
        .collect()
}

/// What a promise is multiplied by once the act could not be done `missed` times.
fn after_misses(missed: u32) -> f64 {
    MISSED.powi(i32::try_from(missed).unwrap_or(i32::MAX))
}

/// What a promise `steps` away is divided by.
fn away(steps: usize) -> f64 {
    1.0 + f64::from(u32::try_from(steps).unwrap_or(u32::MAX))
}

/// One of `offers`, each as likely as `weight` makes it against the others; none when all weigh
/// nothing.
fn pick(rng: &mut Rng, offers: &[Offer], weight: impl Fn(&Offer) -> f64) -> Option<usize> {
    let total: f64 = offers.iter().map(&weight).sum();
    let mut at = rng.f64() * total;
    let mut last = None;
    for (place, offer) in offers.iter().enumerate() {
        let weight = weight(offer);
        if weight <= 0.0 {
            continue;
        }
        last = Some(place);
        if at < weight {
            break;
        }
        at -= weight;
    }
    last
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use fastrand::Rng;
    use flui_protocol::locator::Locator;
    use flui_protocol::tree::{ElementId, Node, Preorder, Rect, Tree};
    use flui_protocol::wire::{ActionName, Role};

    use super::super::screen::{self, Attempt, Mix, OfferedAction, WindowView};
    use super::super::step::{Gesture, Step};
    use super::{Map, Next, Outcome};

    /// A window with a button for each of `names`, which offers taps alone.
    fn window(names: &[&str]) -> WindowView {
        let at = |y| Rect {
            x: 0,
            y,
            width: 100,
            height: 20,
        };
        let node = |slot: usize, role, y| {
            let id: ElementId = format!("e{slot}").parse().expect("a handle");
            let mut node = Node::new(id, role, "");
            node.rect = Some(at(y));
            node
        };
        let mut root = node(1, Role::Window, 0);
        root.rect = root.rect.map(|at| Rect { height: 400, ..at });
        let below = names.iter().zip(2..).map(|(name, slot)| {
            let mut button = node(slot, Role::Button, 0);
            button.name = Some((*name).to_owned());
            Preorder::leaf(button)
        });
        let mix = Mix {
            tap: 1,
            double_tap: 0,
            long_press: 0,
            swipe: 0,
            drag: 0,
            type_text: 0,
            press: 0,
            command: 0,
        };
        screen::read(&Tree::new(Preorder::under(root, below), false), &mix, None)
    }

    /// A window with a list of `rows`, which offers taps alone.
    fn menu(rows: &[&str]) -> WindowView {
        let node = |slot: usize, role, name: &str| {
            let id: ElementId = format!("e{slot}").parse().expect("a handle");
            let mut node = Node::new(id, role, "");
            node.name = Some(name.to_owned());
            node.rect = Some(Rect {
                x: 0,
                y: 0,
                width: 100,
                height: 20,
            });
            node
        };
        let rows = rows.iter().zip(3..).map(|(name, slot)| {
            let mut row = node(slot, Role::ListItem, name);
            row.actions = vec![ActionName::Invoke];
            Preorder::leaf(row)
        });
        let list = Preorder::under(node(2, Role::List, "Menu"), rows);
        let mix = Mix {
            tap: 1,
            double_tap: 0,
            long_press: 0,
            swipe: 0,
            drag: 0,
            type_text: 0,
            press: 0,
            command: 0,
        };
        let tree = Preorder::under(node(1, Role::Window, "Menu"), [list]);
        screen::read(&Tree::new(tree, false), &mix, None)
    }

    fn tap(window_view: &WindowView, at: usize) -> Attempt {
        let offer = &window_view.offers[at];
        assert_eq!(offer.act, OfferedAction::Gesture(Gesture::Tap));
        offer.attempts().next().expect("it is on something")
    }

    fn door() -> Step {
        Step::on(Locator::identifier("door"), Gesture::Tap)
    }

    /// How often each offer of `here` is chosen in a thousand choices.
    fn chosen(map: &Map, here: &WindowView) -> Vec<u32> {
        let mut times = vec![0; here.offers.len()];
        for seed in 0..1000 {
            if let Some(Next::Offer { offer, .. }) =
                map.choose(&mut Rng::with_seed(seed), here, false)
            {
                times[offer] += 1;
            }
        }
        times
    }

    /// The door of `hall` led to `room`, where nothing was tried yet, and all of the hall was.
    fn a_way(hall: &WindowView, room: &WindowView) -> Map {
        let mut map = Map::default();
        let step = door();
        let outcome = |ran| Outcome {
            new_places: 0,
            ran,
            step: &step,
        };
        map.opened(hall);
        map.done(hall, tap(hall, 0), &outcome(true), room);
        map.done(hall, tap(hall, 1), &outcome(false), hall);
        map
    }

    /// The way to a room with something left to try is taken, until its first move could not be done
    /// three times: then it is no way any more.
    #[test]
    fn a_way_that_cannot_be_gone_is_given_up() {
        let hall = window(&["door", "lamp"]);
        let room = window(&["safe", "window"]);
        let mut map = a_way(&hall, &room);
        let to_the_room = chosen(&map, &hall);
        assert!(to_the_room[0] > 900, "the way leads there: {to_the_room:?}");
        for _ in 0..3 {
            assert!(map.way_to(room.place()).is_some());
            map.missed(&hall, tap(&hall, 0));
        }
        assert!(map.way_to(room.place()).is_none());
        let stays = chosen(&map, &hall);
        assert!(stays[1] > 100, "the other move has its turn: {stays:?}");
    }

    /// A way whose first move is not offered now counts for nothing, and the app is started again where
    /// more is to be had from there.
    #[test]
    fn a_way_that_is_not_offered_is_none() {
        let hall = window(&["door", "lamp"]);
        let room = window(&["safe", "window"]);
        let map = a_way(&hall, &room);
        let mut shut = window(&["door", "lamp"]);
        shut.offers.remove(0);
        let mut starts = 0;
        for seed in 0..100 {
            if map.choose(&mut Rng::with_seed(seed), &shut, true) == Some(Next::StartAgain) {
                starts += 1;
            }
        }
        assert!(starts > 80, "started again {starts} times of 100");
    }

    /// An act that could not be done goes after the one beside it, and has another turn once that was
    /// tried; one that leaves the app has none.
    #[test]
    fn an_act_that_could_not_be_done_is_not_given_up() {
        let hall = window(&["door", "lamp"]);
        let mut map = Map::default();
        map.opened(&hall);
        map.missed(&hall, tap(&hall, 0));
        let after = chosen(&map, &hall);
        assert!(after[0] < 100, "{after:?}");
        let step = door();
        let outcome = Outcome {
            new_places: 0,
            ran: true,
            step: &step,
        };
        map.done(&hall, tap(&hall, 1), &outcome, &hall);
        let after = chosen(&map, &hall);
        assert!(after[0] > 900, "{after:?}");
        map.record_exit(&hall, tap(&hall, 0));
        assert_eq!(chosen(&map, &hall), [0, 1000]);
    }

    /// What was left out in one state is made good before there is more to do in ever new ones: a counter
    /// that breaks when it is emptied at just three breaks soon, whatever the seed.
    #[test]
    fn what_was_left_out_in_a_state_is_gone_back_to() {
        let at = |count: u32| {
            let names = ["more", "empty", "look"].map(|name| format!("{name} {count}"));
            window(&names.each_ref().map(String::as_str))
        };
        let step = door();
        let mut taken = [0; 50];
        for (seed, taken) in (0..).zip(&mut taken) {
            let mut rng = Rng::with_seed(seed);
            let mut map = Map::default();
            let (mut count, mut here) = (0, at(0));
            map.opened(&here);
            loop {
                *taken += 1;
                let Some(Next::Offer { offer: chosen, .. }) = map.choose(&mut rng, &here, false)
                else {
                    panic!("there is something to do at {count}");
                };
                count = match chosen {
                    0 => count + 1,
                    1 if count == 3 => break,
                    1 => 0,
                    _ => count,
                };
                let outcome = Outcome {
                    new_places: 0,
                    ran: true,
                    step: &step,
                };
                let there = at(count);
                map.done(&here, tap(&here, chosen), &outcome, &there);
                here = there;
            }
        }
        taken.sort_unstable();
        assert!(taken[25] <= 20 && taken[49] <= 60, "{taken:?}");
    }

    /// The rows of a menu are one offer. Each has its turn, one that leaves the app closes itself alone,
    /// and a way leads through the row that led there.
    #[test]
    fn one_row_of_a_menu_that_leaves_the_app_leaves_the_others() {
        let here = menu(&["Quit", "Basket", "Search"]);
        let [offer] = here.offers.as_slice() else {
            panic!("the rows are one offer: {:?}", here.offers);
        };
        let rows: Vec<Attempt> = offer.attempts().collect();
        let mut map = Map::default();
        map.opened(&here);
        map.record_exit(&here, rows[0]);
        let step = door();
        let outcome = Outcome {
            new_places: 0,
            ran: true,
            step: &step,
        };
        let row = |map: &Map, seed| match map.choose(&mut Rng::with_seed(seed), &here, false) {
            Some(Next::Offer { element, .. }) => element,
            next => panic!("a row is left: {next:?}"),
        };
        let chosen: BTreeSet<usize> = (0..100).map(|seed| row(&map, seed)).collect();
        assert_eq!(chosen, BTreeSet::from([1, 2]));

        // The basket has nothing left to do, and the search has.
        map.done(&here, rows[1], &outcome, &window(&[]));
        assert!((0..100).all(|seed| row(&map, seed) == 2), "its turn");
        map.done(&here, rows[2], &outcome, &window(&["look"]));
        let ways = (0..100).filter(|seed| row(&map, *seed) == 2).count();
        assert!(ways > 90, "the way to the search: {ways}");
        // It is a way no more once it has left the app.
        map.record_exit(&here, rows[2]);
        assert!(map.way_to(window(&["look"]).place()).is_none());
        assert!((0..100).all(|seed| row(&map, seed) == 1));
    }

    /// A menu whose every row leads to the same dead end is gone back to until each row had its turn: a start of
    /// the app that ends with a row nobody had tried is not in vain, though nothing else is new there.
    #[test]
    fn each_row_of_a_menu_that_leads_nowhere_is_worth_a_start() {
        let names: Vec<String> = ('a'..='j').map(|name| format!("Room {name}")).collect();
        let hall = menu(&names.iter().map(String::as_str).collect::<Vec<_>>());
        let nowhere = window(&["look"]);
        let step = door();
        let outcome = Outcome {
            new_places: 0,
            ran: true,
            step: &step,
        };
        for seed in 0..50 {
            let mut rng = Rng::with_seed(seed);
            let mut map = Map::default();
            let mut rows = BTreeSet::new();
            let mut here = &hall;
            map.opened(here);
            for _ in 0..100 {
                match map.choose(&mut rng, here, here.screen != hall.screen) {
                    Some(Next::Offer { offer, element }) => {
                        let what = here.offers[offer].attempts().nth(element);
                        let what = what.expect("it is offered");
                        if here.screen == hall.screen {
                            rows.insert(what.on);
                        }
                        map.done(here, what, &outcome, &nowhere);
                        here = &nowhere;
                    }
                    Some(Next::StartAgain) => {
                        here = &hall;
                        map.opened(here);
                    }
                    None => panic!("there is something to do"),
                }
            }
            assert_eq!(rows.len(), 10, "seed {seed}");
        }
    }

    /// The way to a room begins at a door the hall had only later. A start of the app is none on that way; and
    /// where a way looks open and never is, the starts it costs are few.
    #[test]
    fn the_app_is_not_started_again_for_a_way_that_is_not_there() {
        let (hall, room) = (window(&["add 1"]), window(&["look", "listen", "pay"]));
        // One kind of button, however many there are.
        let later = window(&["add 1", "add 2"]);
        assert_eq!(hall.screen, later.screen);
        let act = door();
        let outcome = Outcome {
            new_places: 0,
            ran: true,
            step: &act,
        };
        let second = later.offers[0].attempts().nth(1).expect("the second");
        let mut map = Map::default();
        map.opened(&hall);
        map.done(&hall, tap(&hall, 0), &outcome, &later);
        map.done(&later, tap(&later, 0), &outcome, &later);
        map.done(&later, second, &outcome, &room);
        let starts = |map: &Map, here: &WindowView| {
            let again = |seed: &u64| {
                map.choose(&mut Rng::with_seed(*seed), here, true) == Some(Next::StartAgain)
            };
            (0..100).filter(again).count()
        };
        map.opened(&hall);
        assert_eq!(starts(&map, &hall), 0, "the hall has no second door yet");

        // The hall opens with both now, and still the way is never gone.
        map.opened(&later);
        let nowhere = window(&[]);
        assert!(starts(&map, &nowhere) > 90, "there it is worth a start");
        for _ in 0..12 {
            map.opened(&later);
        }
        let at_hand = window(&["one"]);
        map.see(&at_hand);
        map.done(&at_hand, tap(&at_hand, 0), &outcome, &at_hand);
        for _ in 0..12 {
            map.opened(&later);
        }
        assert_eq!(starts(&map, &at_hand), 0, "it was in vain too often");

        // A screen never seen makes the last start one that was worth it, however it was come upon.
        map.see(&window(&["one", "two", "three", "four"]));
        assert!(starts(&map, &at_hand) > 90, "starts bring something again");
    }

    /// A key is offered while its element holds the focus, and no way brings that back: one not tried yet
    /// is no reason to go anywhere, nor to start the app again, and what a key led to is a way only where
    /// it can be pressed now.
    #[test]
    fn a_key_is_pressed_where_it_is_at_hand_alone() {
        let of = |focused: &str| {
            let node = |slot: usize, role| {
                let id: ElementId = format!("e{slot}").parse().expect("a handle");
                let mut node = Node::new(id, role, "");
                node.rect = Some(Rect {
                    x: 0,
                    y: 0,
                    width: 100,
                    height: 20,
                });
                node
            };
            let buttons = ["a", "b"].iter().zip(2..).map(|(name, slot)| {
                let mut button = node(slot, Role::Button);
                button.name = Some((*name).to_owned());
                button.focused = *name == focused;
                Preorder::leaf(button)
            });
            let mix = Mix {
                tap: 0,
                double_tap: 0,
                long_press: 0,
                swipe: 0,
                drag: 0,
                type_text: 0,
                press: 1,
                command: 0,
            };
            let tree = Preorder::under(node(1, Role::Window), buttons);
            screen::read(&Tree::new(tree, false), &mix, None)
        };
        let (on_a, on_b) = (of("a"), of("b"));
        assert_eq!(on_a.state, on_b.state);
        let mut map = Map::default();
        map.opened(&on_a);
        let key =
            |window_view: &WindowView| window_view.offers[0].attempts().next().expect("a key");
        let pressed = Step::press("Tab");
        let outcome = Outcome {
            new_places: 1,
            ran: true,
            step: &pressed,
        };
        map.done(&on_a, key(&on_a), &outcome, &on_b);
        // All there is to do on `b` was done, and the nine other keys on `a` were not.
        for offer in &on_b.offers {
            let what = offer.attempts().next().expect("a key");
            map.done(&on_b, what, &outcome, &on_b);
        }
        for seed in 0..100 {
            let next = map.choose(&mut Rng::with_seed(seed), &on_b, true);
            assert!(matches!(next, Some(Next::Offer { .. })), "{next:?}");
        }
        // Beyond `b` lies a screen with a lot to do; from `a` there is no telling how to reach it.
        let room = window(&["one", "two"]);
        map.done(&on_b, key(&on_b), &outcome, &room);
        assert!(map.way_to(room.place()).is_none());
        let led = (0..100).filter(|seed| {
            let next = map.choose(&mut Rng::with_seed(*seed), &on_b, false);
            next == Some(Next::Offer {
                offer: 0,
                element: 0,
            })
        });
        assert!(led.count() > 90, "the key that led there is at hand");
    }
}
