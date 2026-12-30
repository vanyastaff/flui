//! A `TabBar` and a `TabBarView` under taps, keys, a finger and their controller, against the tab
//! that is selected.
//!
//! The model is the selected tab, the one before it and how many there are. A tap, a step and the
//! controller select at once; a finger and the keys of the pages select once the pages rest. At
//! rest the controller, the position, the bar, the page in sight and what the listener heard name
//! one tab, whatever came while the pages were on their way to another.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use flui_foundation::testing::goals::{Goal, Goals, cases};
use flui_material::{
    DefaultTabController, Tab, TabBar, TabBarView, TabController, Theme, ThemeData,
};
use flui_protocol::geometry::LogicalPoint;
use flui_sdk::foundation::Subscription;
use flui_sdk::interaction::FocusNode;
use flui_sdk::painting::Alignment;
use flui_sdk::view::BoxedView;
use flui_sdk::view::prelude::*;
use flui_sdk::widgets::{Align, Column, Expanded, Focus, SizedBox, Text};
use flui_testing::scenario::{HeldPointer, TestWindow, Tester, WindowSpec, find, matcher::exists};
use proptest::collection::vec;
use proptest::prelude::*;
use proptest::sample::select;

/// The window, square, and the most room the pages take across.
const WINDOW: f64 = 400.0;
const MOST: usize = 6;
/// How far a finger may go before it is a drag, which begins with the report after.
const SLOP: f64 = 20.0;

#[derive(Clone, Debug)]
enum Step {
    Tap(usize),
    /// A tap on the selected tab.
    Return,
    /// The controller goes to a tab over its motion, or at once.
    Select(usize, bool),
    /// The keys that select the tab beside.
    Beside(bool),
    /// The keys that turn a page.
    Turn(bool),
    /// A finger drags by this many tenths of a page toward the next one, rests and lifts.
    Drag(i32),
    /// It lifts as it moves.
    Fling(i32),
    /// A finger rests on the pages and lifts.
    Hold,
    Resize(f64),
    /// The pages leave the screen, or come back.
    Pages,
    Tabs(usize),
}

fn step() -> impl Strategy<Value = Step> {
    let tenths = || prop_oneof![-9_i32..=-2, 2_i32..=9];
    prop_oneof![
        4 => (0..MOST).prop_map(Step::Tap),
        3 => (0..MOST, any::<bool>()).prop_map(|(tab, runs)| Step::Select(tab, runs)),
        3 => any::<bool>().prop_map(Step::Beside),
        3 => any::<bool>().prop_map(Step::Turn),
        4 => tenths().prop_map(Step::Drag),
        4 => tenths().prop_map(Step::Fling),
        3 => Just(Step::Hold),
        2 => select(vec![0.0, 200.0, 300.0, 400.0]).prop_map(Step::Resize),
        2 => Just(Step::Pages),
        2 => (1..=MOST).prop_map(Step::Tabs),
    ]
}

/// Steps, and whether the pages come to rest after each. A tap on the selected tab, or a finger that
/// catches the pages, as a fling takes them from it is rare among steps drawn alone.
fn steps() -> impl Strategy<Value = Vec<(Step, bool)>> {
    let one = (step(), prop::bool::weighted(0.6)).prop_map(|step| vec![step]);
    let then = select(vec![Step::Return, Step::Hold]);
    let back = (select(vec![-8, 8]), then)
        .prop_map(|(tenths, then)| vec![(Step::Fling(tenths), false), (then, true)]);
    vec(prop_oneof![6 => one, 1 => back], 1..14).prop_map(|steps| steps.concat())
}

/// The controller the tabs have now, what listens to it, and what it heard.
struct Seen {
    /// What each page holds the focus with.
    focus: [Rc<FocusNode>; MOST],
    controller: Option<TabController>,
    listening: Option<Subscription>,
    told: Vec<(usize, usize)>,
}

type Watch = Rc<RefCell<Seen>>;

/// Takes the controller above it.
#[derive(Clone, StatelessView)]
struct Watcher {
    watch: Watch,
    child: BoxedView,
}

impl StatelessView for Watcher {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let controller = DefaultTabController::of(ctx);
        if self.watch.borrow().controller.as_ref() != Some(&controller) {
            let (watch, tabs) = (Rc::downgrade(&self.watch), controller.clone());
            let listening = controller.listen(move || {
                if let Some(watch) = watch.upgrade() {
                    let told = (tabs.previous_index(), tabs.index());
                    watch.borrow_mut().told.push(told);
                }
            });
            let mut seen = self.watch.borrow_mut();
            seen.controller = Some(controller);
            seen.listening = Some(listening);
        }
        self.child.clone()
    }
}

struct Reached {
    selected: Goal,
    under_way: Goal,
    caught: Goal,
    turned_by_key: Goal,
    back_in_flight: Goal,
    fewer: Goal,
    alone: Goal,
}

struct Run<'a> {
    tester: Tester,
    watch: Watch,
    tabs: usize,
    selected: usize,
    before: usize,
    /// What the listener has to hear until the next rest.
    told: Vec<(usize, usize)>,
    /// The tab the pages go to, which a finger or a key asked for: selected as they rest.
    asked: Option<usize>,
    width: f64,
    has_pages: bool,
    is_moving: bool,
    /// Whether keys were the last input. The first key after a finger brings the page that has the
    /// focus back in sight, so keys are pressed where that is the page shown.
    by_keys: bool,
    reached: &'a Reached,
}

impl<'a> Run<'a> {
    fn open(tabs: usize, selected: usize, reached: &'a Reached) -> Self {
        let watch = Rc::new(RefCell::new(Seen {
            focus: std::array::from_fn(|_| FocusNode::new()),
            controller: None,
            listening: None,
            told: Vec::new(),
        }));
        let app = app(tabs, selected, WINDOW, true, &watch);
        let window = TestWindow::new(WindowSpec::new(400, 400));
        Self {
            tester: Tester::mount_in(app, window),
            watch,
            tabs,
            selected,
            before: selected,
            told: Vec::new(),
            asked: None,
            width: WINDOW,
            has_pages: true,
            is_moving: false,
            by_keys: false,
            reached,
        }
    }

    fn controller(&self) -> TabController {
        self.watch.borrow().controller.clone().expect("mounted")
    }

    fn position(&self) -> f64 {
        self.controller().position().value()
    }

    /// Whether keys go to the pages.
    fn takes_keys(&self) -> bool {
        (self.by_keys || !self.is_moving)
            && self.is_open()
            && self
                .watch
                .borrow()
                .focus
                .iter()
                .any(|node| node.has_focus())
    }

    /// Whether there are pages in sight.
    fn is_open(&self) -> bool {
        self.has_pages && self.width > 0.0
    }

    /// The controller selects `tab`: one that is selected already changes nothing.
    fn select(&mut self, tab: usize) {
        if tab != self.selected {
            self.go_to(tab);
        }
    }

    fn go_to(&mut self, tab: usize) {
        if self.tabs < 2 {
            return;
        }
        self.reached
            .back_in_flight
            .reach_if(tab == self.selected && self.asked.is_some_and(|asked| asked != tab));
        self.asked = None;
        if tab != self.selected {
            self.reached.selected.reach();
            self.reached.under_way.reach_if(self.is_moving);
            self.before = std::mem::replace(&mut self.selected, tab);
            self.told.push((self.before, tab));
        }
    }

    fn replace(&mut self) {
        let width = self.width;
        let app = app(self.tabs, 0, width, self.has_pages, &self.watch);
        self.tester.replace_root(app);
    }

    /// The pages may have come to the tab they were sent to meanwhile, which selects it.
    fn arrive(&mut self) {
        let asked = self
            .asked
            .filter(|&asked| self.controller().index() == asked);
        if let Some(asked) = asked.filter(|&asked| (self.position() - asked as f64).abs() < 1e-6) {
            self.go_to(asked);
        }
    }

    fn drag(&mut self, tenths: i32, flings: bool) {
        let share = f64::from(tenths.abs()) / 10.0;
        let distance = f64::from(tenths.signum()) * (self.width * share).max(2.0 * SLOP);
        let at = |share: f64| {
            LogicalPoint::new(self.width / 2.0 - distance * (share - 0.5), WINDOW / 2.0)
        };
        let path: Vec<_> = (1..=10).map(|nth| at(f64::from(nth) / 10.0)).collect();
        let start = at(0.0);
        let finger = HeldPointer::touch();
        finger.press(&mut self.tester, start);
        self.arrive();
        finger.sweep(&mut self.tester, &path);
        if !flings {
            self.tester.pump_for(Duration::from_millis(300));
        }
        let at = self.position();
        assert_eq!(
            self.controller().index(),
            self.selected,
            "a drag selects nothing yet"
        );
        finger.release(&mut self.tester);
        let slack = 0.5 / self.width;
        let page = if !flings {
            at.round()
        } else if tenths > 0 {
            (at + slack).floor() + 1.0
        } else {
            (at - slack).ceil() - 1.0
        };
        self.ask(page);
    }

    fn ask(&mut self, page: f64) {
        self.asked = Some(page.clamp(0.0, self.tabs as f64 - 1.0) as usize);
    }

    fn follow(&mut self, step: &Step) {
        let last = self.tabs - 1;
        let takes_keys = self.takes_keys();
        match step {
            Step::Beside(_) | Step::Turn(_) => self.by_keys |= takes_keys,
            Step::Tap(_) | Step::Return | Step::Drag(_) | Step::Fling(_) | Step::Hold => {
                self.by_keys = false;
            }
            _ => {}
        }
        match *step {
            Step::Return => {
                self.tester
                    .tap(&find::text(format!("Tab {}", self.selected)));
                self.arrive();
                self.go_to(self.selected);
            }
            Step::Tap(tab) if tab <= last => {
                self.tester.tap(&find::text(format!("Tab {tab}")));
                self.go_to(tab);
            }
            Step::Select(tab, runs) if tab <= last => {
                let controller = self.controller();
                let done = if runs {
                    controller.animate_to(tab)
                } else {
                    controller.set_index(tab)
                };
                done.expect("no build runs");
                self.select(tab);
            }
            Step::Beside(forward) if self.takes_keys() => {
                let chord = if forward { "Control+]" } else { "Control+[" };
                self.tester.press_keys(&[chord]);
                let tab = if forward {
                    self.selected + 1
                } else {
                    self.selected.wrapping_sub(1)
                };
                if tab <= last {
                    self.select(tab);
                }
            }
            Step::Turn(forward) if self.takes_keys() => {
                // The page beside the one nearest to what is shown.
                let page = self.position().round() + if forward { 1.0 } else { -1.0 };
                if (0.0..=last as f64).contains(&page) {
                    self.tester
                        .press_keys(&[if forward { "PageDown" } else { "PageUp" }]);
                    self.ask(page);
                    self.reached.turned_by_key.reach();
                }
            }
            Step::Drag(tenths) if self.is_open() => self.drag(tenths, false),
            Step::Fling(tenths) if self.is_open() => self.drag(tenths, true),
            Step::Hold if self.is_open() => {
                let finger = HeldPointer::touch();
                let middle = LogicalPoint::new(self.width / 2.0, WINDOW / 2.0);
                finger.press(&mut self.tester, middle);
                self.arrive();
                self.tester.pump_for(Duration::from_millis(100));
                let page = self.position().round();
                finger.release(&mut self.tester);
                if self.is_moving {
                    self.ask(page);
                    self.reached
                        .caught
                        .reach_if(self.asked != Some(self.selected));
                }
            }
            Step::Resize(width) => {
                self.width = width;
                self.replace();
            }
            Step::Pages => {
                self.has_pages = !self.has_pages;
                self.asked = None;
                self.replace();
                self.reached.alone.reach_if(!self.has_pages);
            }
            Step::Tabs(tabs) if tabs != self.tabs => {
                self.tabs = tabs;
                self.asked = None;
                if self.selected >= tabs {
                    self.before = std::mem::replace(&mut self.selected, tabs - 1);
                    self.reached.fewer.reach();
                }
                self.told.clear();
                self.replace();
                self.watch.borrow_mut().told.clear();
            }
            _ => {}
        }
        if self.asked.is_none() {
            assert_eq!(
                self.controller().index(),
                self.selected,
                "selected at once by {step:?}"
            );
        }
    }

    fn step(&mut self, step: &Step, rests: bool) {
        self.follow(step);
        if rests {
            self.tester.settle();
            self.at_rest(step);
        } else {
            self.tester.pump_for(Duration::from_millis(80));
            self.arrive();
        }
        self.is_moving = !rests;
    }

    fn at_rest(&mut self, step: &Step) {
        if let Some(asked) = self.asked.take() {
            self.select(asked);
        }
        let controller = self.controller();
        assert_eq!(controller.length(), self.tabs, "after {step:?}");
        assert_eq!(
            (controller.previous_index(), controller.index()),
            (self.before, self.selected),
            "the tab before and the one selected after {step:?}, at {}",
            self.position()
        );
        let at = self.position();
        assert!(
            (at - self.selected as f64).abs() < 1e-6,
            "at {at} after {step:?}"
        );
        let told = std::mem::take(&mut self.watch.borrow_mut().told);
        assert_eq!(
            told,
            std::mem::take(&mut self.told),
            "what was told after {step:?}"
        );
        let selected = find::text(format!("Tab {}", self.selected));
        self.tester.expect(&selected, exists());
        let (left, _) = crate::tabs::painted_indicator(&mut self.tester);
        let tab = WINDOW / self.tabs as f64;
        assert!(
            (left - tab * self.selected as f64).abs() < 1.0,
            "the bar shows {left}"
        );
        if self.is_open() {
            let page = find::text(format!("Page {} of {}", self.selected + 1, self.tabs));
            self.tester.expect(&page, exists());
            let node = Rc::clone(&self.watch.borrow().focus[self.selected]);
            let _ = node.request_focus();
            self.tester.settle();
        }
    }
}

fn app(tabs: usize, initial: usize, width: f64, has_pages: bool, watch: &Watch) -> BoxedView {
    let mut column = vec![
        TabBar::secondary(
            (0..tabs)
                .map(|tab| Tab::text(format!("Tab {tab}")))
                .collect(),
        )
        .boxed(),
    ];
    if has_pages {
        let pages = watch.borrow().focus[..tabs]
            .iter()
            .enumerate()
            .map(|(page, node)| {
                Focus::new(Text::new(format!("Body {page}")))
                    .focus_node(Rc::clone(node))
                    .include_semantics(false)
                    .boxed()
            })
            .collect();
        let pages = SizedBox::new(width, WINDOW).child(TabBarView::new(pages));
        let pages = Align::new(Alignment::TOP_LEFT).child(pages);
        column.push(Expanded::new(pages).boxed());
    }
    let watcher = Watcher {
        watch: Rc::clone(watch),
        child: Column::new(column).boxed(),
    };
    let tabs = DefaultTabController::new(tabs, watcher).initial_index(initial);
    Theme::new(ThemeData::light(), tabs).boxed()
}

#[test]
fn the_tabs_and_their_pages_are_where_the_model_says() {
    let goals = Goals::new();
    let reached = Reached {
        selected: goals.must("a step selected another tab"),
        under_way: goals.must("a tab was selected as the pages went to another"),
        caught: goals.must("a finger caught the pages nearer another tab than the selected one"),
        turned_by_key: goals.must("a key turned a page"),
        back_in_flight: goals.must("the selected tab was asked for as the pages left it"),
        fewer: goals.must("the selected tab left"),
        alone: goals.must("the bar was alone"),
    };
    proptest!(ProptestConfig::with_cases(cases(256)), |(
        tabs in 1..=MOST,
        selected in 0..MOST,
        steps in steps(),
    )| {
        let mut run = Run::open(tabs, selected.min(tabs - 1), &reached);
        run.tester.settle();
        run.at_rest(&Step::Hold);
        for (step, rests) in &steps {
            run.step(step, *rests);
        }
        run.tester.settle();
        run.at_rest(&Step::Hold);
        run.tester.finish();
    });
}
