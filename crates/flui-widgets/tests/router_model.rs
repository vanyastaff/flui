//! A `Router`'s stack beside a model of what its documentation promises.
//!
//! A case is a stack to open on and a list of navigations through the Router's handle, a run's
//! handle, a page's handle and the system's Back, with frames between them or none, so that an
//! edit meets a transition the one before it started. After each one the stack, what the call
//! answered, the results of the pages that left, the handles of the runs and the saved stack are
//! the model's. At rest the pages and the popups mounted are the model's: a page kept is the one
//! there was, built from its route of now, and a page that left is gone. `proptest` cuts a failing
//! case down to the few steps it needs, and those are what to put in a test of `router` or
//! `outlet`.
//!
//! The model holds a list of entries, each with an identity and the run it is in, and the page
//! each popup is over, and nothing of navigators or transitions.
//!
//! A guard refuses and redirects by rules that change between the steps, and is asked again. A page
//! may hold the stack by a `NavigationBlocker`, which is told of each edit it blocked. Branches
//! are not here, nor is a route or a popup whose own code navigates:
//! `outlet`, `router_guard`, `router_nextgen` and `branches` hold those.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::rc::Rc;
use std::time::Duration;

use crate::drawn;
use flui_foundation::Listenable as _;
use flui_foundation::testing::goals::{Goal, Goals};
use flui_testing::scenario::Tester;
use flui_view::navigation::RoutePath;
use flui_widgets::__test_access::NavigatorHandle;
use flui_widgets::prelude::*;
use flui_widgets::{
    BlockerCause, BlockerDecision, Guard, NavigationBlocker, Nested, Outlet, PageHandle,
    PopupRoute, Recheck, Restore, ResultType, RouteResult, RouterError, RunStart, SizedBox,
};
use proptest::{collection::vec, option, prelude::*};

const FRAME: Duration = Duration::from_millis(50);

#[derive(Routable, Debug, Clone, PartialEq)]
enum Place {
    #[route("/")]
    Home,
    #[route("/note/:id", returns = u8)]
    Note {
        id: u8,
        #[query]
        find: Option<u8>,
    },
    #[route("/note/:id/edit")]
    Edit { id: u8 },
    #[nest("/desk/:desk")]
    Desk { desk: u8, at: Nested<Paper> },
}

/// What a desk shows in its `Outlet`.
#[derive(Routable, Debug, Clone, PartialEq)]
enum Paper {
    #[route("/")]
    Index,
    #[route("/card/:id", returns = u8)]
    Card {
        id: u8,
        #[query]
        find: Option<u8>,
    },
}

impl Place {
    fn desk(desk: u8, at: Paper) -> Self {
        Self::Desk {
            desk,
            at: Nested::new(at),
        }
    }

    fn desk_of(&self) -> Option<u8> {
        match self {
            Self::Desk { desk, .. } => Some(*desk),
            _ => None,
        }
    }

    fn paper(&self) -> Option<Paper> {
        match self {
            Self::Desk { at, .. } => Some((**at).clone()),
            _ => None,
        }
    }

    /// Whether its page returns a number, and not nothing.
    fn returns_a_number(&self) -> bool {
        matches!(self, Self::Note { .. }) || matches!(self.paper(), Some(Paper::Card { .. }))
    }

    /// The route with nothing in its query: what tells one page from another.
    fn page(&self) -> Self {
        match self {
            Self::Note { id, .. } => Self::Note {
                id: *id,
                find: None,
            },
            Self::Desk { desk, at } => Self::desk(*desk, at.page()),
            _ => self.clone(),
        }
    }

    /// The stack its location opens.
    fn way(&self) -> Vec<Self> {
        let mut way = vec![Self::Home];
        match self {
            Self::Home => way.clear(),
            Self::Note { .. } => {}
            Self::Edit { id } => way.push(Self::Note {
                id: *id,
                find: None,
            }),
            Self::Desk { desk, at } => {
                way.extend(at.way().into_iter().map(|at| Self::desk(*desk, at)));
                return way;
            }
        }
        way.push(self.clone());
        way
    }
}

impl Paper {
    fn page(&self) -> Self {
        match self {
            Self::Index => Self::Index,
            Self::Card { id, .. } => Self::Card {
                id: *id,
                find: None,
            },
        }
    }

    fn way(&self) -> Vec<Self> {
        match self {
            Self::Index => vec![Self::Index],
            Self::Card { .. } => vec![Self::Index, self.clone()],
        }
    }
}

/// One navigation, or time that passes. A `u8` is a share of 255 of what there is to choose from.
#[derive(Clone, Debug)]
enum Step {
    Edit(Edit<Place>),
    /// Through the handle of a run, one that left among them.
    InRun(u8, Edit<Paper>),
    /// Open a popup from a page that was mounted at the last rest.
    Popup(u8),
    /// Dismiss a page that was mounted at the last rest, shells among them.
    Dismiss(u8),
    /// The system's Back.
    Back,
    Frame,
    /// Every transition ends.
    Rest,
    /// From now on the guard says this of a page, or allows it.
    Rule(Place, Option<Verdict>),
    /// From now on the guard says this of a page on the stack.
    Close(u8, Verdict),
    /// Ask the guard about the stack, through the handle of a run or the Router's.
    Recheck(Option<u8>),
    /// A page of the stack that was mounted at the last rest, shells among them, holds, or lets go.
    Hold(u8, bool),
    /// Save, close, and open another Router on what was saved.
    Reopen,
}

#[derive(Clone, Debug)]
enum Edit<R> {
    Push(R),
    /// Push and wait for the number the page returns.
    Ask(R),
    Replace(R),
    Go(R),
    Pop,
    PopWith(u8),
}

fn find() -> impl Strategy<Value = Option<u8>> {
    prop_oneof![1 => Just(None), 2 => (0..2_u8).prop_map(Some)]
}

fn paper() -> impl Strategy<Value = Paper> {
    prop_oneof![
        1 => Just(Paper::Index),
        2 => (0..2_u8, find()).prop_map(|(id, find)| Paper::Card { id, find }),
    ]
}

fn place() -> impl Strategy<Value = Place> {
    prop_oneof![
        1 => Just(Place::Home),
        2 => (0..2_u8, find()).prop_map(|(id, find)| Place::Note { id, find }),
        1 => (0..2_u8).prop_map(|id| Place::Edit { id }),
        5 => (0..2_u8, paper()).prop_map(|(desk, at)| Place::desk(desk, at)),
    ]
}

fn edit<R: std::fmt::Debug + Clone + 'static>(
    route: impl Strategy<Value = R> + Clone + 'static,
) -> impl Strategy<Value = Edit<R>> {
    prop_oneof![
        2 => route.clone().prop_map(Edit::Push),
        2 => route.clone().prop_map(Edit::Ask),
        2 => route.clone().prop_map(Edit::Replace),
        3 => route.prop_map(Edit::Go),
        2 => Just(Edit::Pop),
        1 => any::<u8>().prop_map(Edit::PopWith),
    ]
}

fn verdict() -> impl Strategy<Value = Verdict> {
    prop_oneof![
        1 => Just(Verdict::Refuse),
        2 => place().prop_map(Verdict::Redirect),
    ]
}

fn step() -> impl Strategy<Value = Step> {
    prop_oneof![
        8 => edit(place().boxed()).prop_map(Step::Edit),
        4 => (any::<u8>(), edit(paper().boxed())).prop_map(|(run, edit)| Step::InRun(run, edit)),
        2 => any::<u8>().prop_map(Step::Popup),
        3 => any::<u8>().prop_map(Step::Dismiss),
        1 => Just(Step::Back),
        2 => Just(Step::Frame),
        4 => Just(Step::Rest),
        1 => Just(Step::Reopen),
        3 => (any::<u8>(), prop::bool::weighted(0.7)).prop_map(|(part, holds)| Step::Hold(part, holds)),
        2 => (place(), option::weighted(0.7, verdict())).prop_map(|(page, verdict)| Step::Rule(page, verdict)),
        1 => (any::<u8>(), verdict()).prop_map(|(part, verdict)| Step::Close(part, verdict)),
        2 => option::weighted(0.3, any::<u8>()).prop_map(Step::Recheck),
    ]
}

/// What follows a sign-out: the guard closes the top page and is asked again, with a popup left open
/// over that page or under it now and then, or with a page under it that holds.
fn sign_out() -> impl Strategy<Value = Vec<Step>> {
    let push = |page| Step::Edit(Edit::Push(page));
    let left = prop_oneof![
        2 => Just(Vec::new()),
        1 => (any::<u8>(), option::of(place())).prop_map(move |(part, cover)| {
            let popup = [Step::Popup(part)];
            popup.into_iter().chain(cover.map(push)).collect()
        }),
        1 => place().prop_map(move |cover| {
            vec![Step::Rest, Step::Hold(u8::MAX, true), push(cover)]
        }),
    ];
    (left, verdict()).prop_map(|(mut steps, verdict)| {
        steps.extend([Step::Close(u8::MAX, verdict), Step::Recheck(None)]);
        steps
    })
}

/// A page between two visits to one desk leaves.
fn desk_twice() -> impl Strategy<Value = Vec<Step>> {
    let visits = (0..2_u8, paper(), paper(), 0..2_u8, any::<u8>());
    visits.prop_map(|(desk, first, second, id, part)| {
        let between = Place::Edit { id };
        let way = [Place::desk(desk, first), between, Place::desk(desk, second)];
        let pushes = way.map(|page| Step::Edit(Edit::Push(page)));
        let leaves = [Step::Rest, Step::Dismiss(part)];
        pushes.into_iter().chain(leaves).collect()
    })
}

/// A page is gone to again, with other queries.
fn page_again() -> impl Strategy<Value = Vec<Step>> {
    (0..2_u8, find(), find()).prop_map(|(id, first, second)| {
        let note = |find| Step::Edit(Edit::Go(Place::Note { id, find }));
        vec![note(first), note(second)]
    })
}

/// One step, or a few that lead to a state steps drawn apart seldom reach.
fn some_steps() -> impl Strategy<Value = Vec<Step>> {
    prop_oneof![
        40 => step().prop_map(|step| vec![step]),
        2 => sign_out(),
        1 => desk_twice(),
        1 => page_again(),
    ]
}

/// What the Router opens on, and what its guard says then.
fn opening_with_rules() -> impl Strategy<Value = (Vec<Place>, Rules)> {
    let closed = option::weighted(0.3, vec((place(), verdict()), 1..4));
    let rules = closed.prop_map(|closed| {
        let mut rules = Rules::default();
        for (page, verdict) in closed.unwrap_or_default() {
            rules.set(&page, Some(verdict));
        }
        rules
    });
    (vec(place(), 0..4), rules)
}

/// What the guard says of a page.
#[derive(Clone, Debug)]
enum Verdict {
    Refuse,
    Redirect(Place),
}

/// The pages the guard does not allow, each told from another as [`Place::page`] tells them. The
/// Router's guard and the model read one.
#[derive(Clone, Debug, Default)]
struct Rules(Vec<(Place, Verdict)>);

impl Rules {
    fn set(&mut self, page: &Place, verdict: Option<Verdict>) {
        let page = page.page();
        self.0.retain(|(closed, _)| *closed != page);
        self.0.extend(verdict.map(|verdict| (page, verdict)));
    }

    fn of(&self, route: &Place) -> Option<&Verdict> {
        let page = route.page();
        let mut rules = self.0.iter();
        rules
            .find(|(closed, _)| *closed == page)
            .map(|(_, verdict)| verdict)
    }

    /// The first of `added` that is not allowed.
    fn stops<'a>(&self, added: impl IntoIterator<Item = &'a Place>) -> Option<(usize, &Verdict)> {
        let mut added = added.into_iter().enumerate();
        added.find_map(|(at, route)| Some((at, self.of(route)?)))
    }

    /// What a push or a replacement of `route` puts on the stack, and the run it is in: a redirect
    /// leaves that.
    fn admit(
        &self,
        mut route: Place,
        mut within: Option<Id>,
    ) -> Result<(Place, Option<Id>), RouterError> {
        let mut chain = Chain::default();
        while let Some(verdict) = self.of(&route) {
            let Verdict::Redirect(to) = verdict else {
                return Err(RouterError::Refused {
                    to: route.to_path(),
                });
            };
            chain.follow(&route, to)?;
            route = to.clone();
            within = None;
        }
        Ok((route, within))
    }

    /// What a Router opens of `stack`, and which of its entries those are, unless it is another
    /// stack.
    fn open(&self, stack: Vec<Place>) -> Option<(Vec<Place>, Option<Range<usize>>)> {
        let mut chain = Chain::default();
        let (mut stack, mut of) = (stack.clone(), Some(0..stack.len()));
        loop {
            match self.stops(&stack) {
                None => return Some((stack, of)),
                Some((0, _)) if leaves_out_root(&stack) => {
                    stack.remove(0);
                    of = of.map(|of| of.start + 1..of.end);
                }
                Some((0, Verdict::Refuse)) => return None,
                Some((at, Verdict::Refuse)) => {
                    stack.truncate(at);
                    return Some((stack, of.map(|of| of.start..of.start + at)));
                }
                Some((_, Verdict::Redirect(to))) => {
                    chain.follow(stack.last()?, to).ok()?;
                    (stack, of) = (to.way(), None);
                }
            }
        }
    }
}

/// Whether what is below every location is left out of `stack` when the guard does not allow it.
fn leaves_out_root(stack: &[Place]) -> bool {
    matches!(stack, [Place::Home, _, ..])
}

/// The locations one edit was at.
#[derive(Default)]
struct Chain(Vec<RoutePath>);

impl Chain {
    /// The edit is sent from `at` to `to`: five times at most, and nowhere twice.
    fn follow(&mut self, at: &Place, to: &Place) -> Result<(), RouterError> {
        if self.0.is_empty() {
            self.0.push(at.to_path());
        }
        let to = to.to_path();
        let ends = self.0.len() > 5 || self.0.contains(&to);
        self.0.push(to);
        if ends {
            return Err(RouterError::RedirectLoop {
                chain: std::mem::take(&mut self.0),
            });
        }
        Ok(())
    }
}

/// Who was told of an edit it blocked: which page, from where, to where and by what.
type Blocked = (Id, Option<RoutePath>, Option<RoutePath>, BlockerCause);

/// The identity of an entry, or of a run.
type Id = usize;

#[derive(Clone, Debug)]
struct Entry {
    id: Id,
    route: Place,
    run: Option<Id>,
    /// How often the route changed in place.
    version: u32,
}

impl Entry {
    /// What shows it on the Router's own navigator: its page, or the shell of its run.
    fn own_page(&self) -> Id {
        self.run.unwrap_or(self.id)
    }
}

/// The stack as the documentation has it.
#[derive(Default)]
struct Model {
    stack: Vec<Entry>,
    ids: Id,
    /// What the entry of each asked page returned, once it left.
    returned: BTreeMap<Id, Option<u8>>,
    /// Each popup under the page of the Router's own that it is over, bottom to top.
    popups: Vec<(Id, Id)>,
    /// What the guard says, which the Router asks too.
    rules: Rc<RefCell<Rules>>,
    /// The pages that hold what is on top of the stack, entries and shells.
    holds: BTreeSet<Id>,
    /// What the pages that hold were told they blocked, since the last step.
    blocked: Vec<Blocked>,
}

impl Model {
    fn id(&mut self) -> Id {
        self.ids += 1;
        self.ids
    }

    fn versions(&self) -> Vec<(Id, u32)> {
        let version = |entry: &Entry| (entry.id, entry.version);
        self.stack.iter().map(version).collect()
    }

    fn routes(&self) -> Vec<Place> {
        self.stack.iter().map(|entry| entry.route.clone()).collect()
    }

    /// Puts `route` on top. It is in the run `within`, or goes on with the run below it, or starts
    /// one, if it is a desk's.
    fn add(&mut self, route: Place, within: Option<Id>) {
        let below = self.stack.last();
        let run = route.desk_of().map(|desk| {
            within.or_else(|| {
                below
                    .filter(|below| below.route.desk_of() == Some(desk))?
                    .run
            })
        });
        if let Some(Some(run)) = run
            && self
                .stack
                .last()
                .is_some_and(|below| below.run == Some(run))
        {
            self.uncover();
        }
        let run = run.map(|run| run.unwrap_or_else(|| self.id()));
        let id = self.id();
        self.stack.push(Entry {
            id,
            route,
            run,
            version: 0,
        });
    }

    /// The page of the Router's own that is on top, unless the guard allowed none.
    fn on_top(&self) -> Option<Id> {
        self.stack.last().map(Entry::own_page)
    }

    /// Takes the popups off the page on top, as an edit does that moves it or goes over it in its
    /// run.
    fn uncover(&mut self) {
        let top = self.on_top();
        self.popups.retain(|(under, _)| Some(*under) != top);
    }

    /// Takes the entries at `range` off, the last with `value`.
    fn take(&mut self, range: Range<usize>, value: Option<u8>) {
        for entry in self.stack.drain(range).rev().enumerate() {
            let (above, entry) = entry;
            self.returned.insert(entry.id, value.filter(|_| above == 0));
        }
        let stays = |page: &Id| self.stack.iter().any(|entry| entry.own_page() == *page);
        self.popups.retain(|(under, _)| stays(under));
    }

    /// The entries of `run`.
    fn run(&self, run: Id) -> Range<usize> {
        let holds = |entry: &Entry| entry.run == Some(run);
        let from = self
            .stack
            .iter()
            .position(holds)
            .unwrap_or(self.stack.len());
        let to = self
            .stack
            .iter()
            .rposition(holds)
            .map_or(from, |last| last + 1);
        from..to
    }

    /// What a handle of `run` may do.
    fn current(&self, run: Option<Id>) -> Result<(), RouterError> {
        let Some(run) = run else { return Ok(()) };
        let entries = self.run(run);
        if entries.is_empty() {
            Err(RouterError::Disposed)
        } else if entries.end < self.stack.len() {
            Err(RouterError::NotCurrent)
        } else {
            Ok(())
        }
    }

    /// Asks the pages on top that hold about an edit that goes `to`, each of which is told that it
    /// blocked it.
    fn asks_top(&mut self, to: Option<&Place>, cause: BlockerCause) -> Result<(), RouterError> {
        let pages = self.stack.last().map(|top| [Some(top.id), top.run]);
        self.asks(self.stack.len(), pages.unwrap_or_default(), to, cause)
    }

    /// Asks those of `pages` that hold about an edit that takes the entry below `end` off, or is
    /// made on top of it.
    fn asks(
        &mut self,
        end: usize,
        pages: [Option<Id>; 2],
        to: Option<&Place>,
        cause: BlockerCause,
    ) -> Result<(), RouterError> {
        let from = end.checked_sub(1).map(|at| self.stack[at].route.to_path());
        let holds = pages
            .into_iter()
            .flatten()
            .filter(|id| self.holds.contains(id));
        let blocked = holds.map(|id| (id, from.clone(), to.map(Place::to_path), cause));
        let before = self.blocked.len();
        self.blocked.extend(blocked);
        if self.blocked.len() > before {
            return Err(RouterError::Blocked);
        }
        Ok(())
    }

    /// What `value` is refused with, and else takes the popup on top off, or the top page unless it
    /// is the last.
    fn pop(&mut self, value: Option<u8>) -> Result<bool, RouterError> {
        if self
            .popups
            .last()
            .is_some_and(|(under, _)| Some(*under) == self.on_top())
        {
            if value.is_some() {
                return Err(mismatch());
            }
            self.popups.pop();
            return Ok(true);
        }
        let declines = |top: &Entry| !top.route.returns_a_number();
        if value.is_some() && self.stack.last().is_some_and(declines) {
            return Err(mismatch());
        }
        let top = self.stack.len().saturating_sub(1);
        if top > 0 {
            self.asks_top(None, BlockerCause::Pop)?;
            self.take(top..top + 1, value);
        }
        Ok(top > 0)
    }

    /// Makes the entries from `base` up those of `way`. Pages they share from the bottom stay.
    /// The popups under a page of the Router's own that leaves go with it.
    fn go(&mut self, base: usize, way: Vec<Place>, within: Option<Id>) {
        let there = self.stack[base..].iter().map(|entry| &entry.route);
        if there.eq(&way) {
            return;
        }
        self.uncover();
        let shared = self.stack[base..]
            .iter()
            .zip(&way)
            .take_while(|(entry, route)| entry.route.page() == route.page())
            .count();
        for (entry, route) in self.stack[base..].iter_mut().zip(&way).take(shared) {
            if entry.route != *route {
                entry.route = route.clone();
                entry.version += 1;
            }
        }
        let kept = base + shared;
        if within.is_none() && 0 < kept && kept < self.stack.len() {
            let under = self.stack[kept - 1].own_page();
            if self.stack[kept..]
                .iter()
                .any(|entry| entry.own_page() != under)
            {
                self.popups.retain(|(page, _)| *page != under);
            }
        }
        self.take(kept..self.stack.len(), None);
        for route in way.into_iter().skip(shared) {
            self.add(route, within);
        }
    }

    fn replace(&mut self, route: Place, within: Option<Id>) {
        self.uncover();
        self.take(self.stack.len().saturating_sub(1)..self.stack.len(), None);
        self.add(route, within);
    }

    /// Puts what the guard allows of `was`, a stack that was saved, in place of the stack, all of it
    /// new, or else what it allows of the Router's floor.
    fn open(&mut self, was: Vec<Entry>, rules: &Rules) {
        self.popups.clear();
        self.holds.clear();
        self.stack.clear();
        let routes: Vec<_> = was.iter().map(|entry| entry.route.clone()).collect();
        let opens = (!routes.is_empty()).then(|| rules.open(routes)).flatten();
        let floor = || {
            rules
                .open(vec![Place::Home])
                .map(|(stack, _)| (stack, None))
        };
        match opens.or_else(floor) {
            Some((_, Some(of))) => {
                let mut runs = BTreeMap::new();
                for Entry { route, run, .. } in &was[of] {
                    let run = run.map(|run| *runs.entry(run).or_insert_with(|| self.id()));
                    let id = self.id();
                    self.stack.push(Entry {
                        id,
                        route: route.clone(),
                        run,
                        version: 0,
                    });
                }
            }
            Some((stack, None)) => {
                for route in stack {
                    self.add(route, None);
                }
            }
            None => {}
        }
    }

    /// Goes to `way` from `base` up, or to where the guard sends that, or nowhere.
    fn go_guarded(
        &mut self,
        mut base: usize,
        mut way: Vec<Place>,
        mut within: Option<Id>,
        rules: &Rules,
        mut chain: Chain,
    ) -> Result<(), RouterError> {
        loop {
            let there = self.stack[base..].iter().map(|entry| &entry.route);
            let stay = there.zip(&way).take_while(|(is, to)| is == to).count();
            match rules.stops(&way[stay..]) {
                None => break,
                Some((0, _)) if stay == 0 && leaves_out_root(&way) => {
                    way.remove(0);
                }
                Some((at, Verdict::Refuse)) => {
                    return Err(RouterError::Refused {
                        to: way[stay + at].to_path(),
                    });
                }
                Some((_, Verdict::Redirect(to))) => {
                    chain.follow(way.last().expect("a way ends somewhere"), to)?;
                    (base, way, within) = (0, to.way(), None);
                }
            }
        }
        self.go(base, way, within);
        Ok(())
    }

    /// Takes the first entry the guard does not allow off with those above it, and goes where it
    /// is sent, unless that is the bottom one: the Router then opens on its floor.
    fn recheck(&mut self, rules: &Rules, reached: &Reached) -> Recheck {
        let stopped = rules.stops(self.stack.iter().map(|entry| &entry.route));
        let (at, verdict) = match stopped {
            None if self.stack.is_empty() => (0, &Verdict::Refuse),
            None => return Recheck::Unchanged,
            Some(stopped) => stopped,
        };
        let from = self.stack.get(at).map(|entry| entry.route.clone());
        // The popups of the page that is then on top go too, as they do in a `go`.
        if let Some(under) = at.checked_sub(1).map(|below| self.stack[below].own_page()) {
            self.popups.retain(|(page, _)| *page != under);
        }
        self.take(at..self.stack.len(), None);
        let Some(from) = from.filter(|_| at > 0) else {
            self.open(Vec::new(), rules);
            return if self.stack.is_empty() {
                Recheck::Vacant
            } else {
                Recheck::Floor
            };
        };
        let Verdict::Redirect(to) = verdict else {
            return Recheck::Cut;
        };
        let holds = |top: &Entry| {
            [Some(top.id), top.run]
                .iter()
                .flatten()
                .any(|id| self.holds.contains(id))
        };
        reached
            .sent_over_hold
            .reach_if(self.stack.last().is_some_and(holds));
        let mut chain = Chain::default();
        let goes = chain
            .follow(&from, to)
            .and_then(|()| self.go_guarded(0, to.way(), None, rules, chain));
        if goes.is_ok() {
            Recheck::Redirected
        } else {
            Recheck::Cut
        }
    }

    /// Where a run starts next to one of the same desk.
    fn run_starts(&self) -> Vec<RunStart> {
        let pairs = self.stack.windows(2).enumerate();
        pairs
            .filter(|(_, two)| {
                let desk = two[0].route.desk_of();
                desk.is_some() && desk == two[1].route.desk_of() && two[0].run != two[1].run
            })
            .map(|(below, _)| RunStart::new(below + 1, 1))
            .collect()
    }
}

fn mismatch() -> RouterError {
    RouterError::ResultType {
        declared: ResultType::of::<()>(),
        asked: ResultType::of::<u8>(),
    }
}

/// Where the content of a page is.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    /// On the Router's own page of an entry.
    Page,
    /// On the page of a run's shell.
    Shell,
    /// On a page of the `Outlet` in the shell of this number.
    Inner(usize),
}

/// The content of one page, while it is mounted.
struct Mounted {
    kind: Kind,
    /// The route it was built from last.
    route: Place,
    page: PageHandle,
    navigator: NavigatorHandle,
    run: Option<RouterHandle<Paper>>,
    /// Whether it blocks an edit that takes it off or goes on from it.
    holds: Rc<Cell<bool>>,
}

impl Mounted {
    /// Its place on its navigator, counted from the bottom. A covered page is mounted when it is
    /// uncovered, so what was mounted first may stand above.
    fn place(&self) -> Option<usize> {
        let page = format!("{:?}", self.page);
        let mut routes = self.navigator.route_ids().into_iter();
        routes.position(|route| page.contains(&format!("{route:?}")))
    }
}

/// What the pages of an application tell of themselves.
#[derive(Default)]
struct Seen {
    /// Those mounted, by a number that grows from one to the next.
    mounted: RefCell<BTreeMap<usize, Mounted>>,
    count: Cell<usize>,
    router: RefCell<Option<RouterHandle<Place>>>,
    /// The popups mounted, in the order they were.
    popups: Open,
    /// What the pages that hold were told they blocked.
    blocked: RefCell<Vec<Blocked>>,
}

#[derive(Clone, StatefulView)]
#[view(always_rebuild)]
struct Content {
    seen: Rc<Seen>,
    kind: Kind,
    route: Place,
}

struct ContentState {
    seen: Rc<Seen>,
    number: usize,
    holds: Rc<Cell<bool>>,
}

impl StatefulView for Content {
    type State = ContentState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> ContentState {
        let number = self.seen.count.get();
        self.seen.count.set(number + 1);
        let router = Router::<Place>::of(ctx).expect("a Router is above");
        self.seen.router.borrow_mut().get_or_insert(router);
        let holds = Rc::new(Cell::new(false));
        let mounted = Mounted {
            kind: self.kind,
            route: self.route.clone(),
            page: PageHandle::of(ctx).expect("content is on a page"),
            navigator: NavigatorHandle::maybe_of(ctx).expect("a page is on a navigator"),
            run: Router::<Paper>::of(ctx).ok(),
            holds: Rc::clone(&holds),
        };
        self.seen.mounted.borrow_mut().insert(number, mounted);
        ContentState {
            seen: Rc::clone(&self.seen),
            number,
            holds,
        }
    }
}

impl ViewState<Content> for ContentState {
    fn build(&self, view: &Content, _ctx: &dyn BuildContext) -> impl IntoView {
        let mut mounted = self.seen.mounted.borrow_mut();
        let this = mounted.get_mut(&self.number).expect("this is mounted");
        this.route = view.route.clone();
        let content = match (view.kind, view.route.desk_of()) {
            (Kind::Shell, Some(desk)) => {
                let (seen, number) = (Rc::clone(&self.seen), self.number);
                Outlet::new(move |paper: &Paper, _ctx: &dyn BuildContext| {
                    Content {
                        seen: Rc::clone(&seen),
                        kind: Kind::Inner(number),
                        route: Place::desk(desk, paper.clone()),
                    }
                    .boxed()
                })
                .boxed()
            }
            _ => SizedBox::new(10.0, 10.0).boxed(),
        };
        let (holds, seen, number) = (Rc::clone(&self.holds), Rc::clone(&self.seen), self.number);
        NavigationBlocker::<Place>::new(content)
            .when_fn(move |_| {
                if holds.get() {
                    BlockerDecision::Block
                } else {
                    BlockerDecision::Allow
                }
            })
            .on_blocked(move |_ctx, blocked| {
                let (from, to) = (blocked.from().cloned(), blocked.to().cloned());
                let mut told = seen.blocked.borrow_mut();
                told.push((number, from, to, blocked.cause()));
            })
    }

    fn dispose(&mut self) {
        self.seen.mounted.borrow_mut().remove(&self.number);
    }
}

/// The popups that are mounted.
type Open = Rc<RefCell<Vec<Id>>>;

/// The popup `id`, which is in `open` while it is mounted.
fn popup(open: &Open, id: Id) -> PopupRoute<()> {
    let open = Rc::clone(open);
    PopupRoute::new(move |_ctx, _animation, _secondary| Shown(Rc::clone(&open), id).boxed())
}

#[derive(Clone, StatefulView)]
#[view(always_rebuild)]
struct Shown(Open, Id);

impl StatefulView for Shown {
    type State = ShownState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> ShownState {
        self.0.borrow_mut().push(self.1);
        ShownState(Rc::clone(&self.0), self.1)
    }
}

struct ShownState(Open, Id);

impl ViewState<Shown> for ShownState {
    fn build(&self, _view: &Shown, _ctx: &dyn BuildContext) -> impl IntoView {
        SizedBox::new(10.0, 10.0)
    }

    fn dispose(&mut self) {
        self.0.borrow_mut().retain(|id| *id != self.1);
    }
}

fn application(
    seen: &Rc<Seen>,
    opens: Restore<Place>,
    rules: Rc<RefCell<Rules>>,
) -> impl View + use<> {
    let seen = Rc::clone(seen);
    let page = move |route: &Place, _ctx: &dyn BuildContext| {
        Content {
            seen: Rc::clone(&seen),
            kind: route.desk_of().map_or(Kind::Page, |_| Kind::Shell),
            route: route.clone(),
        }
        .boxed()
    };
    Router::new(Place::Home, page)
        .restore(opens)
        .guard(move |to| match rules.borrow().of(to.to()) {
            None => Guard::Allow,
            Some(Verdict::Refuse) => Guard::Refuse,
            Some(Verdict::Redirect(to)) => Guard::Redirect(to.clone()),
        })
}

/// A mounted application, and which of the model's entries and runs its pages were found to be.
struct App {
    t: Tester,
    seen: Rc<Seen>,
    router: RouterHandle<Place>,
    known: BTreeMap<Id, usize>,
    /// The handle and the page of what was found, those of what left since included.
    runs: Vec<(Id, RouterHandle<Paper>)>,
    pages: BTreeMap<Id, PageHandle>,
    asked: Vec<(Id, RouteResult<u8>)>,
    told: Rc<Cell<usize>>,
    /// The entries and their versions as the listener was last told of them.
    knows: Vec<(Id, u32)>,
    _listening: flui_foundation::Subscription,
}

impl App {
    /// `None` where the guard allows nothing to open, and no page is there to find the Router from.
    fn open(opens: Restore<Place>, model: &Model) -> Option<Self> {
        let seen = Rc::new(Seen::default());
        let mut t = Tester::mount(application(&seen, opens, Rc::clone(&model.rules)));
        t.pump_for(FRAME * 10);
        let router = seen.router.borrow().clone();
        assert_eq!(router.is_none(), model.stack.is_empty(), "nothing opened");
        let router = router?;
        let told = Rc::new(Cell::new(0));
        let listening = router.listen(Rc::new({
            let told = Rc::clone(&told);
            move || told.set(told.get() + 1)
        }));
        Some(Self {
            t,
            seen,
            router,
            known: BTreeMap::new(),
            runs: Vec::new(),
            pages: BTreeMap::new(),
            asked: Vec::new(),
            told,
            knows: model.versions(),
            _listening: listening,
        })
    }

    /// The listener was told once if the stack is not the one it knows.
    fn is_told(&mut self, model: &Model) {
        let now = model.versions();
        let told = std::mem::replace(&mut self.knows, now) != model.versions();
        assert_eq!(self.told.take(), usize::from(told), "how often it was told");
    }

    /// Every transition ends, and the pages mounted are the model's.
    fn rest(&mut self, model: &Model) {
        self.t.pump_for(FRAME * 10);
        self.is_told(model);

        let mounted = self.seen.mounted.borrow();
        let on_stack = |id| {
            let mut entries = model.stack.iter();
            entries.any(|entry| entry.id == id || entry.run == Some(id))
        };
        self.known.retain(|&id, _| on_stack(id));
        let mut new: Vec<usize> = mounted.keys().copied().collect();
        new.retain(|number| !self.known.values().any(|known| known == number));
        new.sort_by_key(|number| mounted[number].place());

        let top = model.stack.len().saturating_sub(1);
        let covered = model
            .popups
            .last()
            .is_some_and(|(under, _)| Some(*under) == model.on_top());
        let mut shows = |id: Id, kind: Kind, route: &Place, at: usize| {
            let number = *self.known.entry(id).or_insert_with(|| {
                // Of two that are alike in one place the lower one is the lower entry.
                let alike = |number: &usize| {
                    let page = &mounted[number];
                    page.kind == kind && page.route == *route
                };
                let found = new.iter().position(alike);
                new.remove(found.unwrap_or_else(|| panic!("no page shows {route:?}")))
            });
            let page = mounted
                .get(&number)
                .unwrap_or_else(|| panic!("the page of {route:?} left"));
            assert_eq!((page.kind, &page.route), (kind, route), "what is built");
            assert_eq!(
                page.page.is_current(),
                at == top && !covered,
                "{route:?} is current"
            );
            assert_eq!(page.page.can_pop(), at > 0, "{route:?} can pop");
            if self.pages.insert(id, page.page.clone()).is_none() && kind == Kind::Shell {
                let run = page.run.clone().expect("a shell is under its run");
                self.runs.push((id, run));
            }
            number
        };
        for (at, entry) in model.stack.iter().enumerate() {
            let kind = entry.run.map_or(Kind::Page, |run| {
                // The shell is built from the run's bottom, and answers for its top.
                let of_run = model.run(run);
                let bottom = &model.stack[of_run.start].route;
                Kind::Inner(shows(run, Kind::Shell, bottom, of_run.end - 1))
            });
            shows(entry.id, kind, &entry.route, at);
        }
        let left: Vec<_> = new.iter().map(|number| &mounted[number].route).collect();
        assert!(left.is_empty(), "{left:?} are still mounted");
        assert_eq!(
            self.seen
                .popups
                .borrow()
                .iter()
                .copied()
                .collect::<BTreeSet<_>>(),
            model.popups.iter().map(|(_, popup)| *popup).collect(),
            "the popups open"
        );
    }

    /// The pages found of what is on the stack, with their numbers.
    fn on_stack(&self, model: &Model) -> impl Iterator<Item = (Id, usize)> {
        let on_stack = |id| {
            let mut entries = model.stack.iter();
            entries.any(|entry| entry.id == id || entry.run == Some(id))
        };
        let known = self.known.iter().map(|(id, number)| (*id, *number));
        known.filter(move |(id, _)| on_stack(*id))
    }

    /// The parts of the model that hold at once.
    fn agrees_with(&self, model: &mut Model) {
        let told = self.seen.blocked.take();
        let expected: BTreeSet<_> = std::mem::take(&mut model.blocked)
            .into_iter()
            .map(|(page, from, to, cause)| (self.known[&page], from, to, cause))
            .map(|told| format!("{told:?}"))
            .collect();
        assert_eq!(told.len(), expected.len(), "each was told once: {told:?}");
        let told: BTreeSet<_> = told.iter().map(|told| format!("{told:?}")).collect();
        assert_eq!(told, expected, "what was blocked");
        assert_eq!(self.router.stack(), model.routes());
        let top = model.stack.last();
        assert_eq!(self.router.current(), top.map(|top| top.route.clone()));
        assert_eq!(self.router.location(), top.map(|top| top.route.to_path()));
        assert_eq!(self.router.can_pop(), model.stack.len() > 1);
        let saved = self.router.save();
        assert_eq!(saved.stack(), model.routes());
        assert_eq!(saved.run_starts(), model.run_starts());
        for (run, handle) in &self.runs {
            let entries = &model.stack[model.run(*run)];
            if !entries.is_empty() {
                let papers: Vec<_> = entries.iter().filter_map(|e| e.route.paper()).collect();
                assert_eq!(handle.stack(), papers, "the stack of a run");
            }
        }
    }

    /// The results of the pages that left, and of those alone, are there.
    fn returns(&mut self, model: &Model) {
        self.asked.retain(|(id, result)| {
            let returned = model.returned.get(id).copied();
            assert_eq!(result.try_take(), returned, "what a page returned");
            returned.is_none()
        });
    }
}

/// The states the cases have to come to.
struct Reached {
    in_place: Goal,
    side_by_side: Goal,
    not_current: Goal,
    left_run: Goal,
    returned: Goal,
    twice_alike: Goal,
    from_the_middle: Goal,
    popup_left: Goal,
    blocked: Goal,
    covered_blocked: Goal,
    both_blocked: Goal,
    sent_over_hold: Goal,
    last_held: Goal,
    refused: Goal,
    looped: Goal,
    cut: Goal,
    sent_on: Goal,
    floor: Goal,
    floor_sent_on: Goal,
    asked_by_run: Goal,
    uncovered: Goal,
    vacant: Goal,
}

impl Reached {
    fn of(goals: &Goals) -> Self {
        Self {
            in_place: goals.must("a query changed on the page that shows it"),
            side_by_side: goals.must("two runs of one desk stood side by side"),
            not_current: goals.must("a run was driven under another page"),
            left_run: goals.must("a run was driven after it left"),
            returned: goals.must("a page returned a number"),
            twice_alike: goals.must("two equal routes stood one on the other"),
            from_the_middle: goals.must("a page left from under another"),
            popup_left: goals.must("a page was dismissed with its popup"),
            blocked: goals.must("a page blocked an edit"),
            covered_blocked: goals.must("a covered page blocked its dismissal"),
            both_blocked: goals.must("a page and its shell blocked one edit"),
            sent_over_hold: goals
                .must("the guard, asked again, sent the Router on over a page that holds"),
            last_held: goals.must("the last page was dismissed as it held"),
            refused: goals.must("the guard refused a navigation"),
            looped: goals.must("the guard sent a navigation in a loop"),
            cut: goals.must("the guard, asked again, took pages off"),
            sent_on: goals.must("the guard, asked again, sent the Router elsewhere"),
            floor: goals.must("the guard, asked again, left the floor alone"),
            floor_sent_on: goals.must("the guard, asked again, sent the floor elsewhere"),
            asked_by_run: goals.must("the handle of a run asked the guard again"),
            uncovered: goals.must("a cut took the popup of the page it came down to"),
            vacant: goals.must("the guard, asked again, left nothing"),
        }
    }
}

/// The item at the share `part`.
fn chosen<T>(part: u8, items: &[T]) -> Option<&T> {
    items.get(usize::from(part) * items.len() / 256)
}

/// Makes `edit` through `handle`, of `run` or of the whole stack, and in the model.
fn both<R: Routable>(
    edit: &Edit<R>,
    handle: &RouterHandle<R>,
    run: Option<Id>,
    route: impl Fn(&R) -> Place,
    model: &mut Model,
    asked: &mut Vec<(Id, RouteResult<u8>)>,
    reached: &Reached,
) {
    let rules = model.rules.borrow().clone();
    let current = model.current(run);
    let answers = match edit {
        Edit::Push(to) => {
            let expected = current.and_then(|()| {
                let to = route(to);
                model.asks_top(Some(&to), BlockerCause::Push)?;
                let (place, within) = rules.admit(to, run)?;
                model.add(place, within);
                Ok(true)
            });
            (handle.push(to.clone()).map(|()| true), expected)
        }
        Edit::Ask(to) => {
            let place = route(to);
            let returns = if place.returns_a_number() {
                current
            } else {
                Err(mismatch())
            };
            let expected = returns.and_then(|()| {
                model.asks_top(Some(&place), BlockerCause::Push)?;
                let (place, within) = rules.admit(place, run)?;
                model.add(place, within);
                Ok(true)
            });
            let answer = handle.push_for_result::<u8>(to.clone()).map(|result| {
                let id = model.stack.last().map_or(0, |top| top.id);
                asked.push((id, result));
            });
            (answer.map(|()| true), expected)
        }
        Edit::Replace(to) => {
            let expected = current.and_then(|()| {
                let to = route(to);
                model.asks_top(Some(&to), BlockerCause::Replace)?;
                let (place, within) = rules.admit(to, run)?;
                model.replace(place, within);
                Ok(true)
            });
            (handle.replace(to.clone()).map(|()| true), expected)
        }
        Edit::Go(to) => {
            let expected = current.and_then(|()| {
                let base = run.map_or(0, |run| model.run(run).start);
                let mut way = route(to).way();
                // The location of a run's handle is the desk's own.
                if run.is_some() {
                    way.remove(0);
                }
                let there = model.stack[base..].iter().map(|entry| &entry.route);
                if !there.eq(&way) {
                    model.asks_top(way.last(), BlockerCause::Go)?;
                }
                model.go_guarded(base, way, run, &rules, Chain::default())?;
                Ok(true)
            });
            let answer = handle.go(to.to_path().as_str());
            (answer.map(|()| true), expected)
        }
        Edit::Pop => (handle.pop(), current.and_then(|()| model.pop(None))),
        Edit::PopWith(value) => (
            handle.pop_with(*value),
            current.and_then(|()| model.pop(Some(*value))),
        ),
    };
    reached
        .refused
        .reach_if(matches!(answers.1, Err(RouterError::Refused { .. })));
    reached
        .looped
        .reach_if(matches!(answers.1, Err(RouterError::RedirectLoop { .. })));
    assert_eq!(answers.0, answers.1, "what the call answered");
}

/// Does `steps` on a Router opened on `opens` under `rules`, the model beside it.
fn follow(opens: &[Place], rules: Rules, steps: &[Step], reached: &Reached) {
    let mut model = Model::default();
    for route in opens {
        model.add(route.clone(), None);
    }
    model.rules.replace(rules.clone());
    let was = std::mem::take(&mut model.stack);
    model.open(was, &rules);
    let opened = App::open(Restore::new(opens.to_vec()), &model);
    let Some(mut app) = opened else {
        return;
    };
    app.rest(&model);

    for step in steps {
        let before = model.routes();
        let ids: Vec<_> = model.stack.iter().map(|entry| entry.id).collect();
        match step {
            Step::Edit(edit) => {
                let router = app.router.clone();
                both(
                    edit,
                    &router,
                    None,
                    Place::clone,
                    &mut model,
                    &mut app.asked,
                    reached,
                );
            }
            Step::InRun(part, edit) => {
                let Some((run, handle)) = chosen(*part, &app.runs).cloned() else {
                    continue;
                };
                let current = model.current(Some(run));
                reached
                    .not_current
                    .reach_if(current == Err(RouterError::NotCurrent));
                reached
                    .left_run
                    .reach_if(current == Err(RouterError::Disposed));
                let entries = &model.stack[model.run(run)];
                let desk = entries.first().and_then(|entry| entry.route.desk_of());
                let route = |paper: &Paper| Place::desk(desk.unwrap_or_default(), paper.clone());
                both(
                    edit,
                    &handle,
                    Some(run),
                    route,
                    &mut model,
                    &mut app.asked,
                    reached,
                );
            }
            Step::Popup(part) => {
                let entries = model.stack.iter().map(|entry| entry.id);
                let pages: Vec<_> = entries.filter_map(|id| app.pages.get(&id)).collect();
                let Some(page) = chosen(*part, &pages) else {
                    continue;
                };
                let id = model.id();
                let result = page.push_popup(popup(&app.seen.popups, id));
                assert!(result.is_ok(), "a page on the stack opens a popup");
                model.popups.extend(model.on_top().map(|top| (top, id)));
            }
            Step::Dismiss(part) => {
                let entries = model.stack.iter().enumerate();
                let entries = entries.map(|(at, entry)| (entry.id, at..at + 1));
                let runs = model.stack.iter().filter_map(|entry| entry.run);
                let runs = runs.map(|run| (run, model.run(run)));
                let pages: Vec<_> = entries
                    .chain(runs)
                    .filter(|(id, _)| app.pages.contains_key(id))
                    .collect();
                let Some((id, range)) = chosen(*part, &pages).cloned() else {
                    continue;
                };
                let holds = |entry: &Entry| model.holds.contains(&entry.own_page());
                reached
                    .last_held
                    .reach_if(range.len() == model.stack.len() && model.stack.iter().any(holds));
                let goes = range.len() < model.stack.len() && {
                    let entries = &model.stack[range.clone()];
                    let last = entries.last().expect("a page is of an entry");
                    let (entry, run) = (last.id, last.run);
                    let left = |run: &Id| model.run(*run).len() == range.len();
                    if range.end == model.stack.len() {
                        model.asks_top(None, BlockerCause::Pop)
                    } else {
                        let pages = [Some(entry), run.filter(left)];
                        model.asks(range.end, pages, None, BlockerCause::Pop)
                    }
                    .is_ok()
                };
                reached
                    .covered_blocked
                    .reach_if(range.end < model.stack.len() && !model.blocked.is_empty());
                assert_eq!(app.pages[&id].dismiss(), Ok(goes), "a page was dismissed");
                if goes {
                    reached
                        .from_the_middle
                        .reach_if(range.end < model.stack.len());
                    // Over a shell are the popups of the run's top entry.
                    let own_page = model.stack[range.start].own_page();
                    let above = model.stack.get(range.end);
                    if above.is_none_or(|above| above.own_page() != own_page) {
                        let popups = model.popups.len();
                        model.popups.retain(|(under, _)| *under != own_page);
                        reached.popup_left.reach_if(model.popups.len() < popups);
                    }
                    model.take(range, None);
                }
            }
            Step::Back => {
                // A Back that a page blocks is taken all the same: nothing else hears it.
                let taken = model.pop(None).unwrap_or(true);
                assert_eq!(app.t.platform().system_back(), taken, "Back was taken");
            }
            Step::Frame => {
                app.t.pump_for(FRAME);
                app.is_told(&model);
            }
            Step::Rest => app.rest(&model),
            Step::Reopen => {
                let saved = app.router.save();
                app.rest(&model);
                let (router, seen) = (app.router.clone(), Rc::clone(&app.seen));
                let results = std::mem::take(&mut app.asked);
                drop(app);
                assert!(
                    seen.mounted.borrow().is_empty(),
                    "a page outlived its Router"
                );
                assert_eq!(router.push(Place::Home), Err(RouterError::Disposed));
                for (_, result) in results {
                    assert_eq!(result.try_take(), Some(None), "a page left unanswered");
                }
                // The same stack, in which everything is new, as far as the guard allows it now.
                let was = std::mem::take(&mut model.stack);
                let rules = model.rules.borrow().clone();
                model.open(was, &rules);
                let Some(opened) = App::open(saved, &model) else {
                    return;
                };
                app = opened;
                app.rest(&model);
            }
            Step::Hold(part, holds) => {
                let on_stack: Vec<_> = app.on_stack(&model).collect();
                let Some(&(id, number)) = chosen(*part, &on_stack) else {
                    continue;
                };
                app.seen.mounted.borrow()[&number].holds.set(*holds);
                if *holds {
                    model.holds.insert(id);
                } else {
                    model.holds.remove(&id);
                }
            }
            Step::Rule(page, verdict) => {
                model.rules.borrow_mut().set(page, verdict.clone());
            }
            Step::Close(part, verdict) => {
                if let Some(entry) = chosen(*part, &model.stack) {
                    let mut rules = model.rules.borrow_mut();
                    rules.set(&entry.route, Some(verdict.clone()));
                }
            }
            Step::Recheck(through) => {
                let run = through.and_then(|part| chosen(part, &app.runs).cloned());
                let gone = run
                    .as_ref()
                    .is_some_and(|(run, _)| model.run(*run).is_empty());
                if let Some((_, handle)) = run.as_ref().filter(|_| gone) {
                    assert_eq!(handle.recheck(), Err(RouterError::Disposed));
                    continue;
                }
                let popups = model.popups.clone();
                let rules = model.rules.borrow().clone();
                let did = model.recheck(&rules, reached);
                let answer = match &run {
                    Some((_, handle)) => handle.recheck(),
                    None => app.router.recheck(),
                };
                assert_eq!(answer, Ok(did), "what asking again did");
                reached.asked_by_run.reach_if(run.is_some());
                reached.uncovered.reach_if(popups.iter().any(|popup| {
                    let stands = |entry: &Entry| entry.own_page() == popup.0;
                    !model.popups.contains(popup) && model.stack.iter().any(stands)
                }));
                reached.cut.reach_if(did == Recheck::Cut);
                reached.sent_on.reach_if(did == Recheck::Redirected);
                let on_floor = did == Recheck::Floor;
                reached
                    .floor
                    .reach_if(on_floor && model.routes() == [Place::Home]);
                reached
                    .floor_sent_on
                    .reach_if(on_floor && model.routes() != [Place::Home]);
                reached.vacant.reach_if(did == Recheck::Vacant);
            }
        }
        let same_pages = model.stack.iter().map(|entry| entry.id).eq(ids);
        let changed = model.routes() != before || !same_pages;
        reached.in_place.reach_if(changed && same_pages);
        reached
            .side_by_side
            .reach_if(!model.run_starts().is_empty());
        reached
            .returned
            .reach_if(model.returned.values().any(Option::is_some));
        reached.twice_alike.reach_if(
            model
                .stack
                .windows(2)
                .any(|two| two[0].route == two[1].route),
        );
        reached.blocked.reach_if(!model.blocked.is_empty());
        reached.both_blocked.reach_if(model.blocked.len() > 1);
        app.agrees_with(&mut model);
        app.returns(&model);
    }
    app.rest(&model);
}

/// Any navigations in any order leave what the model holds.
#[test]
fn a_router_does_what_the_model_of_its_stack_says() {
    let goals = Goals::new();
    let reached = Reached::of(&goals);
    let steps = vec(some_steps(), 1..32).prop_map(|steps| steps.concat());
    let cases = (opening_with_rules(), steps);
    proptest!(ProptestConfig::with_cases(1024), |(((opens, rules), steps) in cases)| {
        follow(&opens, rules, &steps, &reached);
    });
}

/// The navigations the bytes of a fuzzer's input say, beside the model: what the Router opens on and
/// what the guard says come first.
pub(crate) fn follow_bytes(bytes: &[u8]) {
    let (opening, bytes) = bytes.split_at(bytes.len().min(drawn::STEP));
    let Some((opens, rules)) = drawn::drawn(&opening_with_rules(), opening) else {
        return;
    };
    let steps = drawn::steps(&some_steps(), bytes, 32).concat();
    drawn::beside(|goals| follow(&opens, rules, &steps, &Reached::of(goals)));
}
