//! The stacks of a `#[nest("/", branches)]` variant beside a model of what the documentation of
//! `Branches` and ADR-0443 §4 promise.
//!
//! A case is a list of navigations over three tabs and a page beside them. After each one the
//! stack, the stacks of the tabs not shown, what the call answered and the results of the pages
//! that left are the model's. At rest the page on top is the one there was when it was last on top,
//! wherever its tab was meanwhile: its state is what a tab keeps.
//!
//! The model holds a list of entries, each with an identity and the run of tabs it is in, and what
//! each run keeps by tab. A guard, a blocker, a tab with tabs or with a parameter in its prefix and
//! a popup are not here: `branches` holds those, and `router_model` the first two over one stack.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::time::Duration;

use crate::drawn;
use flui_foundation::testing::goals::{Goal, Goals};
use flui_testing::scenario::Tester;
use flui_widgets::prelude::*;
use flui_widgets::{
    Branches, Nested, Outlet, PageHandle, Restore, ResultType, RouteResult, RouterError, SizedBox,
};
use proptest::prelude::*;

const FRAME: Duration = Duration::from_millis(50);

#[derive(Routable, Debug, Clone, PartialEq)]
enum Place {
    #[route("/about")]
    About,
    #[nest("/", branches)]
    Tabs(Nested<Tab>),
}

#[derive(Routable, Debug, Clone, PartialEq)]
enum Tab {
    #[nest("/")]
    Feed(Nested<Page>),
    #[nest("/search")]
    Search(Nested<Page>),
    #[nest("/shop")]
    Shop(Nested<Page>),
}

#[derive(Routable, Debug, Clone, PartialEq)]
enum Page {
    #[route("/", returns = u8)]
    Index,
    #[route("/item/:id", returns = u8)]
    Item { id: u8 },
}

impl Place {
    fn tab(tab: usize, page: Page) -> Self {
        let page = Nested::new(page);
        Self::Tabs(Nested::new(match tab {
            0 => Tab::Feed(page),
            1 => Tab::Search(page),
            _ => Tab::Shop(page),
        }))
    }

    /// The tab it is in, and the page of that.
    fn within(&self) -> Option<(usize, &Page)> {
        match self {
            Self::About => None,
            Self::Tabs(tab) => Some(match &**tab {
                Tab::Feed(page) => (0, &**page),
                Tab::Search(page) => (1, &**page),
                Tab::Shop(page) => (2, &**page),
            }),
        }
    }

    fn tab_of(&self) -> Option<usize> {
        self.within().map(|(tab, _)| tab)
    }

    /// The tab this is the front page of.
    fn root_of(&self) -> Option<usize> {
        let (tab, page) = self.within()?;
        (*page == Page::Index).then_some(tab)
    }

    /// The stack a `go` here makes: the front page of its tab is under a page of it, and that of
    /// the first tab, which is at `/`, under the page beside them.
    fn way(&self) -> Vec<Self> {
        match self.within() {
            Some((_, Page::Index)) => vec![self.clone()],
            Some((tab, Page::Item { .. })) => vec![Self::tab(tab, Page::Index), self.clone()],
            None => vec![Self::tab(0, Page::Index), self.clone()],
        }
    }
}

#[derive(Clone, Debug)]
enum Step {
    Push(Place),
    /// Push and wait for the number the page returns.
    Ask(Place),
    Replace(Place),
    Go(Place),
    Pop,
    PopWith(u8),
    /// The system's Back.
    Back,
    Frame,
    Rest,
    /// Save, close, and open another Router on what was saved.
    Reopen,
}

fn place() -> impl Strategy<Value = Place> {
    let page = prop_oneof![
        3 => Just(Page::Index),
        2 => (0..2_u8).prop_map(|id| Page::Item { id }),
    ];
    prop_oneof![
        1 => Just(Place::About),
        6 => (0..3_usize, page).prop_map(|(tab, page)| Place::tab(tab, page)),
    ]
}

fn step() -> impl Strategy<Value = Step> {
    prop_oneof![
        4 => place().prop_map(Step::Push),
        2 => place().prop_map(Step::Ask),
        3 => place().prop_map(Step::Replace),
        5 => place().prop_map(Step::Go),
        2 => Just(Step::Pop),
        1 => any::<u8>().prop_map(Step::PopWith),
        1 => Just(Step::Back),
        2 => Just(Step::Frame),
        4 => Just(Step::Rest),
        1 => Just(Step::Reopen),
    ]
}

/// The identity of an entry, or of a run.
type Id = usize;

#[derive(Clone, Debug)]
struct Entry {
    id: Id,
    route: Place,
    /// The run of tabs it is in.
    run: Option<Id>,
}

/// What an edit puts on the stack.
enum Added {
    New(Place),
    Back(Entry),
}

#[derive(Default)]
struct Model {
    stack: Vec<Entry>,
    /// What each run keeps of a tab it does not show.
    kept: BTreeMap<(Id, usize), Vec<Entry>>,
    ids: Id,
    /// What the entry of each asked page returned, once it left.
    returned: BTreeMap<Id, Option<u8>>,
}

impl Model {
    fn id(&mut self) -> Id {
        self.ids += 1;
        self.ids
    }

    fn routes(&self) -> Vec<Place> {
        self.stack.iter().map(|entry| entry.route.clone()).collect()
    }

    fn lives(&self, id: Id) -> bool {
        let mut entries = self.stack.iter().chain(self.kept.values().flatten());
        entries.any(|entry| entry.id == id)
    }

    /// The run of tabs that `route` goes on with when it is put on `below` as `leaving` leaves: that
    /// of the entry below it, or else the topmost that leaves and that nothing below is in.
    fn goes_on_with(route: &Place, below: &[Entry], leaving: &[Entry]) -> Option<Id> {
        route.tab_of()?;
        if let Some(run) = below.last().and_then(|entry| entry.run) {
            return Some(run);
        }
        let free = |run: &Id| !below.iter().any(|entry| entry.run == Some(*run));
        let mut runs = leaving.iter().rev().filter_map(|entry| entry.run);
        runs.find(free)
    }

    /// Puts `way` in place of the entries from `at` up. When `returns`, the front page of a tab, if
    /// it is the last of `way`, stands for what is kept of that tab.
    fn edit(
        &mut self,
        at: usize,
        mut way: Vec<Place>,
        returns: bool,
        whole: bool,
        value: Option<u8>,
    ) {
        let leaving = self.stack.split_off(at);
        let last = way.last().cloned().filter(|_| returns);
        let mut added: Vec<Added> = Vec::new();
        if let Some(last) = last
            && let Some(tab) = last.root_of()
            && way.len() == 1
            && let Some(run) = Self::goes_on_with(&last, &self.stack, &leaving)
            && let Some(kept) = self.kept.remove(&(run, tab))
        {
            way.clear();
            added.extend(kept.into_iter().map(Added::Back));
        }
        added.extend(way.into_iter().map(Added::New));

        // Those that leave are what the run keeps once it shows another tab.
        let mut gone = leaving;
        for add in added {
            let (entry, tab) = match add {
                Added::Back(entry) => {
                    let tab = entry.route.tab_of();
                    (entry, tab)
                }
                Added::New(route) => {
                    let tab = route.tab_of();
                    let run = Self::goes_on_with(&route, &self.stack, &gone);
                    let run = tab.map(|_| run.unwrap_or_else(|| self.id()));
                    let id = self.id();
                    (Entry { id, route, run }, tab)
                }
            };
            if let Some((run, tab)) = entry.run.zip(tab) {
                let hides =
                    |under: &Entry| under.run == Some(run) && under.route.tab_of() != Some(tab);
                let (hidden, stays) = std::mem::take(&mut self.stack).into_iter().partition(hides);
                self.stack = stays;
                self.keep(run, hidden);
            }
            self.stack.push(entry);
        }
        if whole {
            // What a `go` takes off a run that stays is what the run keeps of that tab.
            let shown = |entry: &Entry| {
                let mut stack = self.stack.iter();
                let shows = stack.find(|shown| shown.run == entry.run)?;
                Some(shows.route.tab_of() != entry.route.tab_of())
            };
            let (hidden, left): (Vec<_>, _) = gone
                .into_iter()
                .partition(|entry| entry.run.is_some() && shown(entry) == Some(true));
            gone = left;
            let runs: BTreeSet<_> = hidden.iter().filter_map(|entry| entry.run).collect();
            for run in runs {
                let of_run = hidden.iter().filter(|entry| entry.run == Some(run));
                self.keep(run, of_run.cloned().collect());
            }
        }
        self.settle(gone, value);
    }

    fn keep(&mut self, run: Id, hidden: Vec<Entry>) {
        if let Some(tab) = hidden.first().and_then(|entry| entry.route.tab_of()) {
            let was = self.kept.insert((run, tab), hidden);
            self.leave(was.unwrap_or_default(), None);
        }
    }

    /// The entries in `gone` left, the last with `value`, and what is kept of a tab that is shown,
    /// or in a run that left, goes too.
    fn settle(&mut self, gone: Vec<Entry>, value: Option<u8>) {
        self.leave(gone, value);
        let shown: Vec<_> = self
            .stack
            .iter()
            .filter_map(|entry| entry.run.zip(entry.route.tab_of()))
            .collect();
        let stands = |(run, tab): &(Id, usize)| {
            shown.iter().any(|(of, _)| of == run) && !shown.contains(&(*run, *tab))
        };
        let (kept, left) = std::mem::take(&mut self.kept)
            .into_iter()
            .partition(|(place, _)| stands(place));
        self.kept = kept;
        for entries in left.into_values() {
            self.leave(entries, None);
        }
    }

    fn leave(&mut self, gone: Vec<Entry>, value: Option<u8>) {
        for (above, entry) in gone.into_iter().rev().enumerate() {
            self.returned.insert(entry.id, value.filter(|_| above == 0));
        }
    }

    fn pop(&mut self, value: Option<u8>) -> Result<bool, RouterError> {
        let declines = |top: &Entry| top.route.tab_of().is_none();
        if value.is_some() && self.stack.last().is_some_and(declines) {
            return Err(mismatch());
        }
        let top = self.stack.len() - 1;
        if top > 0 {
            self.edit(top, Vec::new(), false, false, value);
        }
        Ok(top > 0)
    }

    fn go(&mut self, to: &Place) {
        let mut way = to.way();
        let mut shared = self.shared(&way);
        // The entries that are there already stay. A tab comes back where the `go` adds it.
        let run = Self::goes_on_with(to, &[], &self.stack);
        let place = run.zip(to.root_of()).filter(|_| shared == 0);
        let back = place.and_then(|place| self.kept.get(&place));
        let returns = back.is_some();
        if let Some(kept) = back {
            let routes: Vec<_> = kept.iter().map(|entry| entry.route.clone()).collect();
            shared = self.shared(&routes);
            if shared > 0 {
                way = routes;
            }
        }
        let returns = returns && shared == 0;
        if shared < way.len().max(self.stack.len()) {
            self.edit(shared, way[shared..].to_vec(), returns, true, None);
        }
    }

    /// How many entries from the bottom are those of `way`.
    fn shared(&self, way: &[Place]) -> usize {
        let there = self.stack.iter().zip(way);
        there.take_while(|(is, to)| is.route == **to).count()
    }

    /// Where each run starts, the tab and what is kept of it.
    fn parked(&self) -> Vec<(usize, Vec<Place>)> {
        let mut parked: Vec<_> = self
            .kept
            .iter()
            .map(|((run, _), kept)| {
                let mut stack = self.stack.iter();
                let at = stack.position(|entry| entry.run == Some(*run));
                let routes = kept.iter().map(|entry| entry.route.clone()).collect();
                (at.expect("a run that keeps is on the stack"), routes)
            })
            .collect();
        parked.sort_by_key(|parked| format!("{parked:?}"));
        parked
    }
}

fn mismatch() -> RouterError {
    RouterError::ResultType {
        declared: ResultType::of::<()>(),
        asked: ResultType::of::<u8>(),
    }
}

/// The pages mounted, by a number that grows from one to the next.
#[derive(Default)]
struct Seen {
    router: RefCell<Option<RouterHandle<Place>>>,
    pages: RefCell<BTreeMap<usize, (Place, PageHandle)>>,
    count: Cell<usize>,
}

#[derive(Clone, StatefulView)]
#[view(always_rebuild)]
struct Content(Rc<Seen>, Place);

struct ContentState(Rc<Seen>, usize);

impl StatefulView for Content {
    type State = ContentState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> ContentState {
        let number = self.0.count.replace(self.0.count.get() + 1);
        let router = Router::<Place>::of(ctx).expect("a Router is above");
        self.0.router.borrow_mut().get_or_insert(router);
        let page = PageHandle::of(ctx).expect("content is on a page");
        let mut pages = self.0.pages.borrow_mut();
        pages.insert(number, (self.1.clone(), page));
        ContentState(Rc::clone(&self.0), number)
    }
}

impl ViewState<Content> for ContentState {
    fn build(&self, _view: &Content, _ctx: &dyn BuildContext) -> impl IntoView {
        SizedBox::new(10.0, 10.0)
    }

    fn dispose(&mut self) {
        self.0.pages.borrow_mut().remove(&self.1);
    }
}

fn application(seen: &Rc<Seen>, opens: Restore<Place>) -> impl View + use<> {
    let seen = Rc::clone(seen);
    let page = move |route: &Place, _: &dyn BuildContext| {
        if *route == Place::About {
            return Content(Rc::clone(&seen), Place::About).boxed();
        }
        let seen = Rc::clone(&seen);
        Branches::new(move |tab: &Tab, _| {
            let tab = Place::Tabs(Nested::new(tab.clone())).tab_of();
            let (seen, tab) = (Rc::clone(&seen), tab.expect("a tab"));
            let page = move |page: &Page, _: &dyn BuildContext| {
                Content(Rc::clone(&seen), Place::tab(tab, page.clone())).boxed()
            };
            Outlet::new(page).boxed()
        })
        .boxed()
    };
    Router::new(Place::tab(0, Page::Index), page).restore(opens)
}

struct App {
    t: Tester,
    seen: Rc<Seen>,
    router: RouterHandle<Place>,
    /// The page each entry was found to be on.
    known: BTreeMap<Id, usize>,
    asked: Vec<(Id, RouteResult<u8>)>,
}

impl App {
    fn open(opens: Restore<Place>) -> Self {
        let seen = Rc::new(Seen::default());
        let mut t = Tester::mount(application(&seen, opens));
        t.pump_for(FRAME * 10);
        let router = seen.router.borrow().clone().expect("a page is shown");
        Self {
            t,
            seen,
            router,
            known: BTreeMap::new(),
            asked: Vec::new(),
        }
    }

    fn rest(&mut self, model: &Model, reached: &Reached) {
        self.t.pump_for(FRAME * 10);
        self.known.retain(|id, _| model.lives(*id));
        let pages = self.seen.pages.borrow();
        for (id, number) in &self.known {
            assert!(pages.contains_key(number), "the page of {id} left");
        }
        let current: Vec<_> = pages
            .iter()
            .filter(|(_, (_, page))| page.is_current())
            .collect();
        let [(number, (route, page))] = current[..] else {
            let routes: Vec<_> = current.iter().map(|(_, (route, _))| route).collect();
            panic!("one page is current, not {routes:?}");
        };
        let top = model.stack.last().expect("the Router holds a page");
        assert_eq!(*route, top.route, "the page on top");
        assert_eq!(page.can_pop(), model.stack.len() > 1);
        if let Some(known) = self.known.get(&top.id) {
            assert_eq!(known, number, "{route:?} is another page");
        } else {
            let mut others = self.known.values();
            assert!(others.all(|known| known != number), "{route:?} is new");
            self.known.insert(top.id, *number);
        }
        reached.kept_page.reach_if(
            model
                .kept
                .values()
                .flatten()
                .any(|entry| self.known.contains_key(&entry.id)),
        );
        let live = model.stack.len() + model.kept.values().map(Vec::len).sum::<usize>();
        assert!(pages.len() <= live, "{} pages of {live}", pages.len());
    }

    fn agrees_with(&mut self, model: &Model) {
        assert_eq!(self.router.stack(), model.routes(), "the stack");
        assert_eq!(self.router.can_pop(), model.stack.len() > 1);
        let saved = self.router.save();
        assert_eq!(saved.stack(), model.routes());
        let mut parked: Vec<_> = saved
            .parked()
            .iter()
            .map(|parked| (parked.at(), parked.entries().to_vec()))
            .collect();
        parked.sort_by_key(|parked| format!("{parked:?}"));
        assert_eq!(parked, model.parked(), "what the tabs keep");
        self.asked.retain(|(id, result)| {
            let returned = model.returned.get(id).copied();
            assert_eq!(result.try_take(), returned, "what a page returned");
            returned.is_none()
        });
    }
}

/// The states the cases have to come to.
struct Reached {
    kept_page: Goal,
    returned: Goal,
    came_back: Goal,
    gave_way: Goal,
    two_runs: Goal,
    all_kept: Goal,
    kept_answer: Goal,
}

impl Reached {
    fn of(goals: &Goals) -> Self {
        Self {
            kept_page: goals.must("a tab not shown kept its page"),
            returned: goals.must("a page returned a number"),
            came_back: goals.must("a tab came back"),
            gave_way: goals.must("what a tab kept left"),
            two_runs: goals.must("two runs of tabs were on the stack"),
            all_kept: goals.must("two tabs were kept"),
            kept_answer: goals.must("a tab not shown kept a page that owes an answer"),
        }
    }
}

fn follow(steps: &[Step], reached: &Reached) {
    let mut model = Model::default();
    model.edit(0, vec![Place::tab(0, Page::Index)], false, false, None);
    let mut app = App::open(Restore::new(Vec::new()));
    app.rest(&model, reached);
    app.agrees_with(&model);

    for step in steps {
        let was = model.kept.clone();
        match step {
            Step::Push(to) => {
                model.edit(model.stack.len(), vec![to.clone()], true, false, None);
                assert_eq!(app.router.push(to.clone()), Ok(()));
            }
            Step::Ask(to) if to.tab_of().is_none() => {
                let answer = app.router.push_for_result::<u8>(to.clone());
                assert_eq!(answer.map(drop), Err(mismatch()));
            }
            Step::Ask(to) => {
                model.edit(model.stack.len(), vec![to.clone()], false, false, None);
                let result = app.router.push_for_result(to.clone());
                let id = model.stack.last().expect("it was pushed").id;
                app.asked.push((id, result.expect("it returns a number")));
            }
            Step::Replace(to) => {
                model.edit(model.stack.len() - 1, vec![to.clone()], true, false, None);
                assert_eq!(app.router.replace(to.clone()), Ok(()));
            }
            Step::Go(to) => {
                model.go(to);
                assert_eq!(app.router.go(to.to_path().as_str()), Ok(()));
            }
            Step::Pop => assert_eq!(app.router.pop(), model.pop(None)),
            Step::PopWith(value) => {
                assert_eq!(app.router.pop_with(*value), model.pop(Some(*value)));
            }
            Step::Back => {
                let goes = model.pop(None).expect("no value is given");
                assert_eq!(app.t.platform().system_back(), goes, "Back was taken");
            }
            Step::Frame => app.t.pump_for(FRAME),
            Step::Rest => app.rest(&model, reached),
            Step::Reopen => {
                let saved = app.router.save();
                let results = std::mem::take(&mut app.asked);
                drop(app);
                for (_, result) in results {
                    assert_eq!(result.try_take(), Some(None), "a page left unanswered");
                }
                let mut ids = model.ids;
                for entry in model
                    .stack
                    .iter_mut()
                    .chain(model.kept.values_mut().flatten())
                {
                    ids += 1;
                    entry.id = ids;
                }
                model.ids = ids;
                app = App::open(saved);
                app.rest(&model, reached);
            }
        }
        app.agrees_with(&model);

        let on_stack = |id: Id| model.stack.iter().any(|entry| entry.id == id);
        let ids = |kept: &Vec<Entry>| kept.iter().map(|entry| entry.id).collect::<Vec<_>>();
        let was: Vec<_> = was.values().map(ids).collect();
        let back = |ids: &Vec<Id>| ids.iter().all(|id| on_stack(*id));
        let left = |ids: &Vec<Id>| !ids.iter().any(|id| model.lives(*id));
        reached.came_back.reach_if(was.iter().any(back));
        let reopened = matches!(step, Step::Reopen);
        reached.gave_way.reach_if(!reopened && was.iter().any(left));
        let runs: BTreeSet<_> = model.stack.iter().filter_map(|entry| entry.run).collect();
        reached.two_runs.reach_if(runs.len() > 1);
        reached.all_kept.reach_if(model.kept.len() > 1);
        reached
            .returned
            .reach_if(model.returned.values().any(Option::is_some));
        reached
            .kept_answer
            .reach_if(app.asked.iter().any(|(id, _)| {
                let mut kept = model.kept.values().flatten();
                kept.any(|entry| entry.id == *id)
            }));
    }
    app.rest(&model, reached);
}

/// Any navigations in any order leave in each tab what the model keeps there.
#[test]
fn the_tabs_keep_what_the_model_of_their_stacks_keeps() {
    let goals = Goals::new();
    let reached = Reached::of(&goals);
    proptest!(ProptestConfig::with_cases(1024), |(steps in prop::collection::vec(step(), 1..24))| {
        follow(&steps, &reached);
    });
}

/// The navigations the bytes of a fuzzer's input say, beside the model.
pub(crate) fn follow_bytes(bytes: &[u8]) {
    let steps = drawn::steps(&step(), bytes, 24);
    drawn::beside(|goals| follow(&steps, &Reached::of(goals)));
}
