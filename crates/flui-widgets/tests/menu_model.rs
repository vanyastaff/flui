//! A menu with submenus under the keyboard, fingers and a mouse, against which submenus are open,
//! which line has the focus and which commands ran.
//!
//! The model is the way from the menu to the innermost open submenu, one line of each, and the
//! place of the focus. It is compared with what assistive technology reads after every step.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use flui_foundation::TextDirection;
use flui_foundation::testing::goals::{Goal, Goals, cases};
use flui_painting::Alignment;
use flui_protocol::geometry::{LogicalPoint, LogicalRect};
use flui_protocol::locator::{Locator, StateFilter};
use flui_protocol::wire::{ActionName, Role};
use flui_testing::scenario::{Find, HeldPointer, TestWindow, Tester, WindowSpec, find};
use flui_view::prelude::*;
use flui_widgets::{
    Action, ActionOutcome, Actions, Align, Directionality, GestureCommand, Intent, MenuAnchor,
    MenuEntry, RawButton, SingleActivator, SizedBox, Text, WidgetsApp,
};
use proptest::collection::vec;
use proptest::prelude::*;

/// The window, wide enough for the deepest menu on either side of the button.
const WIDTH: f64 = 1000.0;
/// A width in which a submenu covers the menu it hangs from.
const NARROW: f64 = 150.0;
const HEIGHT: f64 = 700.0;
const MOMENT: Duration = Duration::from_millis(16);
/// Longer than the pointer rests before a submenu opens, or before one it goes to closes.
const REST: Duration = Duration::from_millis(350);

/// The command of the item with this number.
#[derive(Clone, Copy, Debug)]
struct Run(usize);
impl Intent for Run {}

#[derive(Clone, Debug)]
enum Line {
    /// An item, which can run or not.
    Item(bool),
    Submenu(Vec<Self>),
}

#[derive(Clone, Debug)]
struct Shown {
    label: String,
    of: Of,
}

#[derive(Clone, Debug)]
enum Of {
    /// Its number, the digit of its key and whether it can run.
    Item(usize, Option<char>, bool),
    Submenu(Vec<Shown>),
}

/// The lines numbered from `next` as they are written, three first letters among them. The first
/// ten items have a key.
fn numbered(lines: &[Line], next: &mut usize) -> Vec<Shown> {
    fn go(
        lines: &[Line],
        next: &mut usize,
        digits: &mut std::ops::RangeInclusive<char>,
    ) -> Vec<Shown> {
        let mut shown = Vec::with_capacity(lines.len());
        for line in lines {
            let number = *next;
            *next += 1;
            let letter = ["A", "B", "C"][number % 3];
            let of = match line {
                Line::Item(can_run) => Of::Item(number, digits.next(), *can_run),
                Line::Submenu(lines) => Of::Submenu(go(lines, next, digits)),
            };
            shown.push(Shown {
                label: format!("{letter}{number}"),
                of,
            });
        }
        shown
    }
    go(lines, next, &mut ('0'..='9'))
}

fn entry(line: &Shown) -> MenuEntry {
    match &line.of {
        Of::Item(number, digit, _) => {
            let command = GestureCommand::new(line.label.clone(), Run(*number));
            match digit {
                Some(digit) => {
                    let key = SingleActivator::character(*digit).control();
                    command.key(key).into()
                }
                None => command.into(),
            }
        }
        Of::Submenu(lines) => MenuEntry::submenu(line.label.clone(), lines.iter().map(entry)),
    }
}

/// The numbers of the items that can run.
fn able(lines: &[Shown], into: &mut Vec<usize>) {
    for line in lines {
        match &line.of {
            Of::Item(number, _, true) => into.push(*number),
            Of::Item(..) => {}
            Of::Submenu(lines) => able(lines, into),
        }
    }
}

/// Performs what can run.
#[derive(Clone, Default)]
struct Runs {
    able: Rc<RefCell<Vec<usize>>>,
    ran: Rc<RefCell<Vec<usize>>>,
}

impl Action<Run> for Runs {
    fn is_enabled(&self, run: &Run) -> bool {
        self.able.borrow().contains(&run.0)
    }

    fn invoke(&self, _ctx: &mut EventContext<'_>, run: &Run) -> ActionOutcome {
        self.ran.borrow_mut().push(run.0);
        ActionOutcome::Performed
    }
}

fn app(menu: &[Shown], direction: TextDirection, runs: Runs) -> impl IntoView {
    let anchor = menu.iter().map(entry).fold(
        MenuAnchor::new(|menu, _ctx| {
            SizedBox::new(100.0, 40.0)
                .child(RawButton::new(Text::new("Menu")).on_pressed(move |ctx| menu.toggle(ctx)))
        }),
        MenuAnchor::item,
    );
    let content = Align::new(Alignment::TOP_CENTER).child(anchor);
    Actions::new(WidgetsApp::new(Directionality::new(direction, content))).action(runs)
}

#[derive(Clone, Debug)]
enum Step {
    /// The button, by a key or by a finger.
    Open(bool),
    Down,
    Up,
    Home,
    End,
    Into,
    Out,
    Escape,
    Enter,
    Letter(usize),
    /// The key of an item, wherever it is in the menu.
    Key(usize),
    /// A tap on the line with this share of those in sight.
    Tap(f64),
    /// A click of the mouse on a line.
    Click(f64),
    TapOutside,
    /// The mouse comes to a line and rests there.
    Point(f64),
    /// The mouse comes to a line, and an arrow goes on from the focus before its submenu opens.
    Overtaken(f64),
    /// The mouse leaves the menu.
    Leave,
    /// What a reader does with a line: runs it, or opens or closes its submenu.
    Read(f64),
    /// A reader closes the submenu with this share of those open.
    ReadShut(f64),
    /// The application gives the button another menu; an open one stays as it is.
    Replace(Vec<Line>),
}

struct Reached {
    third: Goal,
    ran: Goal,
    refused: Goal,
    by_mouse: Goal,
    focus_back: Goal,
    escaped_one: Goal,
    from_afar: Goal,
    collapsed: Goal,
    overtaken: Goal,
    covered: Goal,
}

struct Menu<'a> {
    tester: Tester,
    /// The menu that is open.
    lines: Vec<Shown>,
    /// The menu the button opens.
    offered: Vec<Shown>,
    /// The number of the next line.
    next: usize,
    width: f64,
    direction: TextDirection,
    performs: Runs,
    mouse: HeldPointer,
    /// Where the mouse is, and whether it has come over the window.
    mouse_at: Option<LogicalPoint>,
    /// The lines whose submenus are open, from the outermost in; none while the menu is closed.
    way: Option<Vec<usize>>,
    /// The menu and the line of it that has the focus.
    focus: (usize, usize),
    /// What has to run in this step.
    runs: Vec<usize>,
    reached: &'a Reached,
}

fn item(label: &str) -> Locator {
    Locator::role(Role::MenuItem).name(label)
}

fn center(of: LogicalRect) -> LogicalPoint {
    LogicalPoint::new(of.x + of.width / 2.0, of.y + of.height / 2.0)
}

fn click(pointer: &HeldPointer, tester: &mut Tester, at: LogicalPoint) {
    pointer.press(tester, at);
    pointer.release(tester);
}

impl<'a> Menu<'a> {
    fn mount(lines: &[Line], width: f64, direction: TextDirection, reached: &'a Reached) -> Self {
        let mut next = 0;
        let lines = numbered(lines, &mut next);
        let runs = Runs::default();
        able(&lines, &mut runs.able.borrow_mut());
        let window = TestWindow::new(WindowSpec::new(width as u32, HEIGHT as u32));
        let mut menu = Self {
            tester: Tester::mount_in(app(&lines, direction, runs.clone()), window),
            offered: lines.clone(),
            lines,
            next,
            width,
            direction,
            performs: runs,
            mouse: HeldPointer::mouse(),
            mouse_at: None,
            way: None,
            focus: (0, 0),
            runs: Vec::new(),
            reached,
        };
        menu.tester.press_keys(&["Tab"]);
        menu.settle();
        menu
    }

    fn settle(&mut self) {
        for _ in 0..4 {
            self.tester.pump_for(MOMENT);
        }
    }

    /// The lines of the menu at `depth` of the way.
    fn at(&self, depth: usize) -> &[Shown] {
        let way = self.way.as_deref().unwrap_or_default();
        way[..depth].iter().fold(&self.lines, |lines, &line| {
            let Of::Submenu(lines) = &lines[line].of else {
                unreachable!("the way goes by submenus")
            };
            lines
        })
    }

    fn close_from(&mut self, depth: usize) {
        let way = self.way.as_mut().expect("open");
        if way.len() > depth {
            if self.focus.0 > depth {
                self.focus = (depth, way[depth]);
                self.reached.focus_back.reach();
            }
            way.truncate(depth);
        }
    }

    /// A line is chosen: by the keyboard, which goes into its submenu, or by a tap.
    fn choose(&mut self, depth: usize, line: usize, enters: bool) {
        match self.at(depth)[line].of {
            Of::Item(number, _, can_run) => self.run(number, can_run),
            Of::Submenu(_) => {
                let is_open = self.way.as_deref().expect("open").get(depth) == Some(&line);
                if !is_open {
                    self.close_from(depth);
                    let way = self.way.as_mut().expect("open");
                    way.push(line);
                    self.reached.third.reach_if(way.len() > 1);
                    self.focus = (depth, line);
                }
                if enters {
                    self.focus = (depth + 1, 0);
                }
            }
        }
    }

    fn run(&mut self, number: usize, can_run: bool) {
        if can_run {
            self.reached.ran.reach();
            self.runs.push(number);
            self.way = None;
        } else {
            self.reached.refused.reach();
        }
    }

    /// The menu and the place in it of the line `share` of the way through those in sight.
    fn in_sight(&self, share: f64) -> (usize, usize) {
        let depths = self.way.as_ref().expect("open").len() + 1;
        let all: Vec<(usize, usize)> = (0..depths)
            .flat_map(|depth| (0..self.at(depth).len()).map(move |line| (depth, line)))
            .collect();
        all[((all.len() as f64 * share) as usize).min(all.len() - 1)]
    }

    /// [`Self::in_sight`], where no submenu covers the middle of that line.
    fn uncovered(&mut self, share: f64) -> Option<(usize, usize)> {
        let place = self.in_sight(share);
        let at = self.place(place);
        let depths = self.way.as_ref().map_or(0, Vec::len) + 1;
        for depth in place.0 + 1..depths {
            let corners = [0, self.at(depth).len() - 1].map(|line| {
                let label = self.at(depth)[line].label.clone();
                self.tester.rect(&Find::from_locator(item(&label)))
            });
            let [first, last] = corners;
            // The room around the lines of a menu.
            let room = 8.0;
            let across = first.x - room..=first.x + first.width + room;
            let down = first.y - room..=last.y + last.height + room;
            if across.contains(&at.x) && down.contains(&at.y) {
                self.reached.covered.reach();
                return None;
            }
        }
        Some(place)
    }

    fn place(&mut self, (depth, line): (usize, usize)) -> LogicalPoint {
        let label = self.at(depth)[line].label.clone();
        center(self.tester.rect(&Find::from_locator(item(&label))))
    }

    fn key(&mut self, name: &str) {
        self.tester.press_keys(&[name]);
    }

    fn step(&mut self, step: &Step) {
        if self.way.is_none() {
            self.step_closed(step);
        } else {
            self.step_open(step);
        }
        self.settle();
        self.compare(step);
    }

    fn step_closed(&mut self, step: &Step) {
        match *step {
            Step::Open(by_key) => {
                if by_key {
                    self.key("Enter");
                } else {
                    let button = center(self.tester.rect(&find::text("Menu")));
                    click(&HeldPointer::touch(), &mut self.tester, button);
                }
                self.lines = self.offered.clone();
                self.way = Some(Vec::new());
                self.focus = (0, 0);
            }
            Step::Key(digit) => self.item_key(digit),
            Step::Replace(ref lines) => self.replace(lines),
            _ => {}
        }
    }

    fn item_key(&mut self, sought: usize) {
        fn find(lines: &[Shown], sought: &str) -> Option<(usize, bool)> {
            lines.iter().find_map(|line| match &line.of {
                Of::Item(number, digit, can_run) => digit
                    .is_some_and(|digit| digit.to_string() == sought)
                    .then_some((*number, *can_run)),
                Of::Submenu(lines) => find(lines, sought),
            })
        }
        self.key(&format!("Control+{sought}"));
        let is_open = self.way.is_some();
        let lines = if is_open { &self.lines } else { &self.offered };
        if let Some((number, can_run)) = find(lines, &sought.to_string()) {
            let in_sight = (0..self.way.as_ref().map_or(0, |way| way.len() + 1)).any(|depth| {
                let is_it = |line: &Shown| matches!(line.of, Of::Item(of, ..) if of == number);
                self.at(depth).iter().any(is_it)
            });
            self.reached
                .from_afar
                .reach_if(can_run && is_open && !in_sight);
            self.run(number, can_run);
        }
    }

    fn replace(&mut self, lines: &[Line]) {
        let lines = numbered(lines, &mut self.next);
        able(&lines, &mut self.performs.able.borrow_mut());
        let app = app(&lines, self.direction, self.performs.clone());
        self.tester.replace_root(app);
        self.offered = lines;
    }

    fn step_open(&mut self, step: &Step) {
        let (depth, line) = self.focus;
        let count = self.at(depth).len();
        let (into, out) = match self.direction {
            TextDirection::Ltr => ("ArrowRight", "ArrowLeft"),
            TextDirection::Rtl => ("ArrowLeft", "ArrowRight"),
        };
        let is_submenu = matches!(self.at(depth)[line].of, Of::Submenu(_));
        let go = |menu: &mut Self, key: &str, to: usize| {
            menu.key(key);
            menu.close_from(depth);
            menu.focus = (depth, to);
        };
        match *step {
            Step::Open(_) => {}
            Step::ReadShut(share) => {
                let open = self.way.as_ref().map_or(0, Vec::len);
                if open > 0 {
                    let depth = ((open as f64 * share) as usize).min(open - 1);
                    let line = self.way.as_ref().expect("open")[depth];
                    self.read(depth, line);
                }
            }
            Step::Down => go(self, "ArrowDown", (line + 1) % count),
            Step::Up => go(self, "ArrowUp", (line + count - 1) % count),
            Step::Home => go(self, "Home", 0),
            Step::End => go(self, "End", count - 1),
            Step::Letter(letter) => {
                let letter = ["A", "B", "C"][letter];
                let begins = |line: &usize| self.at(depth)[*line].label.starts_with(letter);
                let next = (line + 1..count).chain(0..=line).find(begins);
                match next {
                    Some(next) => go(self, &letter.to_lowercase(), next),
                    None => self.key(&letter.to_lowercase()),
                }
            }
            Step::Into => {
                self.key(into);
                if is_submenu {
                    self.choose(depth, line, true);
                }
            }
            Step::Out => {
                self.key(out);
                if depth > 0 {
                    self.close_from(depth - 1);
                }
            }
            Step::Escape => {
                self.key("Escape");
                if self.way.as_ref().is_some_and(|way| way.len() > depth) {
                    self.close_from(depth);
                    self.reached.escaped_one.reach();
                } else if depth > 0 {
                    self.close_from(depth - 1);
                } else {
                    self.way = None;
                }
            }
            Step::Enter => {
                self.key("Enter");
                self.choose(depth, line, true);
            }
            Step::Key(digit) => self.item_key(digit),
            Step::Replace(ref lines) => self.replace(lines),
            Step::Tap(share) => {
                let Some(place) = self.uncovered(share) else {
                    return;
                };
                let at = self.place(place);
                click(&HeldPointer::touch(), &mut self.tester, at);
                self.choose(place.0, place.1, false);
            }
            Step::Click(share) => {
                let Some((depth, line)) = self.uncovered(share) else {
                    return;
                };
                let at = self.place((depth, line));
                if matches!(self.at(depth)[line].of, Of::Item(_, _, false)) {
                    self.point(depth, line);
                } else {
                    self.mouse.move_to(&mut self.tester, at);
                    self.mouse_at = Some(at);
                }
                click(&self.mouse, &mut self.tester, at);
                self.choose(depth, line, false);
            }
            Step::Read(share) => {
                let (depth, line) = self.in_sight(share);
                self.read(depth, line);
            }
            Step::TapOutside => {
                let finger = HeldPointer::touch();
                finger.press(&mut self.tester, LogicalPoint::new(5.0, HEIGHT - 5.0));
                finger.release(&mut self.tester);
                self.way = None;
            }
            Step::Leave => {
                let away = LogicalPoint::new(self.width - 5.0, HEIGHT - 5.0);
                self.mouse.move_to(&mut self.tester, away);
                self.mouse_at = Some(away);
            }
            Step::Overtaken(share) => {
                let Some(place) = self.uncovered(share) else {
                    return;
                };
                let open = self.way.as_ref().map_or(0, Vec::len);
                // Before an open submenu the pointer may be on its way there, which takes a rest.
                if place.0 < open {
                    return;
                }
                let at = self.place(place);
                let is_submenu = matches!(self.at(place.0)[place.1].of, Of::Submenu(_));
                let is_new = self.mouse_at.replace(at) != Some(at);
                self.mouse.move_to(&mut self.tester, at);
                self.tester.pump_for(MOMENT);
                go(self, "ArrowDown", (line + 1) % count);
                self.tester.pump_for(MOMENT);
                self.tester.pump_for(REST);
                self.reached.overtaken.reach_if(is_new && is_submenu);
            }
            Step::Point(share) => {
                let Some((depth, line)) = self.uncovered(share) else {
                    return;
                };
                self.point(depth, line);
            }
        }
    }

    fn read(&mut self, depth: usize, line: usize) {
        let label = self.at(depth)[line].label.clone();
        let is_open = self.way.as_ref().and_then(|way| way.get(depth)) == Some(&line);
        let action = match self.at(depth)[line].of {
            Of::Item(_, _, false) => return,
            Of::Item(_, _, true) => ActionName::Invoke,
            Of::Submenu(_) if is_open => ActionName::Collapse,
            Of::Submenu(_) => ActionName::Expand,
        };
        self.tester
            .semantics_action(&Find::from_locator(item(&label)), action);
        if is_open {
            self.close_from(depth);
            self.reached.collapsed.reach();
        } else {
            self.choose(depth, line, false);
        }
    }

    /// The mouse comes to a line and rests there.
    fn point(&mut self, depth: usize, line: usize) {
        let at = self.place((depth, line));
        if self.mouse_at.replace(at) == Some(at) {
            return;
        }
        self.mouse.move_to(&mut self.tester, at);
        self.tester.pump_for(MOMENT);
        self.tester.pump_for(REST);
        let is_open = self.way.as_ref().and_then(|way| way.get(depth)) == Some(&line);
        match self.at(depth)[line].of {
            _ if is_open => {}
            Of::Submenu(_) => {
                self.choose(depth, line, false);
                self.reached.by_mouse.reach();
            }
            Of::Item(..) => self.close_from(depth),
        }
    }

    fn finds(&mut self, at: Locator) -> bool {
        !self
            .tester
            .find_all(&Find::from_locator(at).all())
            .is_empty()
    }

    fn compare(&mut self, step: &Step) {
        assert_eq!(*self.performs.ran.borrow(), self.runs, "{step:?}: what ran");
        let depths = self.way.as_ref().map_or(0, |way| way.len() + 1);
        let menus = self
            .tester
            .find_all(&Find::from_locator(Locator::role(Role::Menu)).all());
        assert_eq!(menus.len(), depths, "{step:?}: open menus");
        let items = Locator::role(Role::MenuItem);
        let items = self.tester.find_all(&Find::from_locator(items).all()).len();
        let lines: usize = (0..depths).map(|depth| self.at(depth).len()).sum();
        assert_eq!(items, lines, "{step:?}: lines in sight");
        for depth in 0..depths {
            let open = self.way.as_ref().and_then(|way| way.get(depth).copied());
            for (place, line) in self.at(depth).to_vec().into_iter().enumerate() {
                let mut state = StateFilter::default();
                state.focused = Some(self.focus == (depth, place));
                state.disabled = Some(matches!(line.of, Of::Item(_, _, false)));
                if matches!(line.of, Of::Submenu(_)) {
                    state.expanded = Some(open == Some(place));
                }
                assert!(
                    self.finds(item(&line.label).state(state)),
                    "{step:?}: {} at {:?}, the way {:?}, the focus {:?}",
                    line.label,
                    (depth, place),
                    self.way,
                    self.focus
                );
                let at = self.tester.rect(&Find::from_locator(item(&line.label)));
                assert!(
                    at.x >= 0.0
                        && at.y >= 0.0
                        && at.x + at.width <= self.width
                        && at.y + at.height <= HEIGHT,
                    "{step:?}: {} is in the window",
                    line.label
                );
            }
        }
    }
}

fn lines() -> impl Strategy<Value = Vec<Line>> {
    fn lines(depth: u32) -> BoxedStrategy<Vec<Line>> {
        let item = prop_oneof![4 => Just(true), 1 => Just(false)].prop_map(Line::Item);
        let line = match depth.checked_sub(1) {
            Some(inside) => prop_oneof![
                3 => item,
                2 => lines(inside).prop_map(Line::Submenu),
            ]
            .boxed(),
            None => item.boxed(),
        };
        vec(line, 1..=4).boxed()
    }
    lines(2)
}

fn step() -> impl Strategy<Value = Step> {
    let share = 0.0..1.0_f64;
    prop_oneof![
        4 => any::<bool>().prop_map(Step::Open),
        5 => Just(Step::Down),
        2 => Just(Step::Up),
        1 => Just(Step::Home),
        1 => Just(Step::End),
        6 => Just(Step::Into),
        2 => Just(Step::Out),
        3 => Just(Step::Escape),
        2 => Just(Step::Enter),
        2 => (0..3_usize).prop_map(Step::Letter),
        2 => (0..5_usize).prop_map(Step::Key),
        4 => share.clone().prop_map(Step::Tap),
        2 => share.clone().prop_map(Step::Click),
        2 => share.clone().prop_map(Step::Read),
        3 => share.clone().prop_map(Step::ReadShut),
        1 => lines().prop_map(Step::Replace),
        5 => share.clone().prop_map(Step::Overtaken),
        1 => Just(Step::TapOutside),
        6 => share.prop_map(Step::Point),
        1 => Just(Step::Leave),
    ]
}

/// Steps, some of which are Escape after the mouse opened a submenu beside the focus.
fn steps() -> impl Strategy<Value = Vec<Step>> {
    let escaped = (0.0..1.0_f64).prop_map(|share| vec![Step::Point(share), Step::Escape]);
    let steps = prop_oneof![12 => step().prop_map(|step| vec![step]), 1 => escaped];
    vec(steps, 1..24).prop_map(|steps| steps.concat())
}

/// After each step the menus in sight, their focus and what ran are those of the model.
#[test]
fn a_menu_is_open_as_far_as_the_model_says() {
    let goals = Goals::new();
    let reached = Reached {
        third: goals.must("a submenu of a submenu opened"),
        ran: goals.must("a command ran"),
        refused: goals.must("a command that cannot run was chosen"),
        by_mouse: goals.must("the mouse opened a submenu"),
        focus_back: goals.must("the focus came back from a closed submenu"),
        escaped_one: goals.must("Escape closed a submenu around which the focus is"),
        from_afar: goals.must("a key performed an item of a closed submenu"),
        collapsed: goals.must("a reader closed a submenu"),
        overtaken: goals.must("a key came before the submenu under the mouse opened"),
        covered: goals.must("a submenu covered a line around it"),
    };
    proptest!(ProptestConfig::with_cases(cases(256)), |(
        lines in lines(),
        is_ltr in any::<bool>(),
        is_narrow in any::<bool>(),
        steps in steps(),
    )| {
        let direction = if is_ltr { TextDirection::Ltr } else { TextDirection::Rtl };
        let mut menu = Menu::mount(&lines, if is_narrow { NARROW } else { WIDTH }, direction, &reached);
        menu.step(&Step::Open(is_ltr));
        for step in &steps {
            menu.step(step);
        }
        menu.tester.finish();
    });
}
