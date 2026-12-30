//! A `PageView` under a finger, the keys and its controller, against the page it is on.
//!
//! The model is a page and how long a page is. A turn, a jump, a key, a drag and a fling each name
//! the page the pager goes to, also while it is on its way to another; a pager that takes another
//! size stays on its page, one squeezed to nothing opens on it, and one whose pages change in
//! number keeps the page where there still is one. At rest the frame shows that page where a page
//! rests, the controller names it, the label counts it, and the listener heard of it last.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use flui_animation::{SharedCurve, curves};
use flui_foundation::TextDirection;
use flui_foundation::geometry::{Axis, Size};
use flui_foundation::testing::goals::{Goal, Goals, cases};
use flui_objects::RenderDecoratedBox;
use flui_painting::styling::Color;
use flui_protocol::audit::AuditRule;
use flui_protocol::geometry::LogicalPoint;
use flui_rendering::layout::Mounted;
use flui_testing::fixture::Constrain;
use flui_testing::scenario::{HeldPointer, Tester, find, matcher::exists};
use flui_view::prelude::*;
use flui_view::{BoxedView, ViewExt};
use flui_widgets::{
    Alternative, Center, ColoredBox, Directionality, GestureAlternatives, GestureCommand, MenuSpec,
    PageController, PageIntent, PageView, SizedBox, ViewportFraction,
};
use proptest::collection::vec;
use proptest::prelude::*;
use proptest::sample::select;

/// The window, square, and the pager across its axis.
const WINDOW: f64 = 400.0;
/// The most pages a pager has.
const MOST: usize = 7;
/// How far a page may stand from its place: it is drawn at whole pixels.
const SNAP: f64 = 1.0;
/// How far a finger may go before it is a drag, which begins with the report after.
const SLOP: f64 = 20.0;

const TURN: Duration = Duration::from_millis(200);

/// What does not change in a run.
#[derive(Clone, Copy, Debug)]
struct Shape {
    axis: Axis,
    direction: TextDirection,
    fraction: f64,
    pads: bool,
}

impl Shape {
    /// Whether the pages go on toward the left or the top.
    fn is_mirrored(self) -> bool {
        self.axis == Axis::Horizontal && self.direction == TextDirection::Rtl
    }
}

fn shape() -> impl Strategy<Value = Shape> {
    let axis = select(vec![Axis::Horizontal, Axis::Horizontal, Axis::Vertical]);
    let direction = select(vec![TextDirection::Ltr, TextDirection::Rtl]);
    let fraction = select(vec![1.0, 0.8, 0.6, 0.5, 0.25]);
    (axis, direction, fraction, any::<bool>()).prop_map(|(axis, direction, fraction, pads)| Shape {
        axis,
        direction,
        fraction,
        pads,
    })
}

#[derive(Clone, Copy, Debug)]
enum KeyName {
    Forward,
    Back,
    PageForward,
    PageBack,
    First,
    Last,
}

#[derive(Clone, Debug)]
enum Step {
    Next,
    Previous,
    Animate(usize),
    Jump(usize),
    Key(KeyName),
    /// A finger drags by this many tenths of a page toward the next one, rests and lifts.
    Drag(i32),
    /// It lifts as it moves.
    Fling(i32),
    /// The pager is this long.
    Resize(f64),
    Collapse,
    Pages(usize),
    /// Another controller, on this page of its own.
    Controller(usize),
}

fn step() -> impl Strategy<Value = Step> {
    let page = || 0..MOST;
    let tenths = || prop_oneof![-9_i32..=-2, 2_i32..=9];
    let key = select(vec![
        KeyName::Forward,
        KeyName::Back,
        KeyName::PageForward,
        KeyName::PageBack,
        KeyName::First,
        KeyName::Last,
    ]);
    prop_oneof![
        4 => Just(Step::Next),
        3 => Just(Step::Previous),
        2 => page().prop_map(Step::Animate),
        2 => page().prop_map(Step::Jump),
        4 => key.prop_map(Step::Key),
        4 => tenths().prop_map(Step::Drag),
        4 => tenths().prop_map(Step::Fling),
        2 => select(vec![200.0, 300.0, 400.0]).prop_map(Step::Resize),
        1 => Just(Step::Collapse),
        3 => (1..=MOST).prop_map(Step::Pages),
        1 => page().prop_map(Step::Controller),
    ]
}

/// Steps, and whether the pager comes to rest after each. Pages that come while the pager is on its
/// way to its last one are rare among steps drawn alone.
fn steps() -> impl Strategy<Value = Vec<(Step, bool)>> {
    let to_the_last = select(vec![Step::Animate(MOST), Step::Key(KeyName::Last)]);
    let one = (step(), prop::bool::weighted(0.7)).prop_map(|step| vec![step]);
    let grown = to_the_last.prop_map(|step| vec![(step, false), (Step::Pages(MOST), true)]);
    vec(prop_oneof![4 => one, 1 => grown], 1..12).prop_map(|steps| steps.concat())
}

/// What the listener heard.
type Told = Rc<RefCell<Vec<usize>>>;

struct Reached {
    turned: Goal,
    under_way: Goal,
    grew: Goal,
    grew_under_way: Goal,
    squeezed: Goal,
}

struct Run<'a> {
    tester: Tester,
    shape: Shape,
    controller: PageController,
    told: Told,
    /// The page last told, or the one the pager opened on.
    last_told: usize,
    pages: usize,
    /// The length of the pager, or the last one of a pager squeezed to nothing.
    size: f64,
    is_open: bool,
    /// The page the pager is on or on its way to.
    page: usize,
    /// The page last asked for, which an unpadded pager may be too short to show at its place yet.
    asked: usize,
    is_moving: bool,
    reached: &'a Reached,
}

fn color_of(page: usize) -> Color {
    Color::rgb(u8::try_from(page).expect("a few pages"), 200, 30)
}

fn alternatives() -> GestureAlternatives {
    let menu = MenuSpec::new(
        GestureCommand::new("Previous page", PageIntent::Previous),
        |_ctx, _request| {},
    )
    .item(GestureCommand::new("Next page", PageIntent::Next));
    GestureAlternatives::try_new(Alternative::ContextMenu(menu)).expect("two labelled commands")
}

fn controller(page: usize, fraction: f64) -> PageController {
    let fraction = ViewportFraction::try_new(fraction).expect("a positive share");
    PageController::with_params(page, fraction)
}

impl<'a> Run<'a> {
    fn open(shape: Shape, pages: usize, page: usize, reached: &'a Reached) -> Self {
        let controller = controller(page, shape.fraction);
        let told = Told::default();
        let tester = Tester::mount(app(shape, pages, WINDOW, &controller, &told));
        let mut run = Self {
            tester,
            shape,
            controller,
            told,
            last_told: page,
            pages,
            size: WINDOW,
            is_open: true,
            page,
            asked: page,
            is_moving: false,
            reached,
        };
        run.go_to(page);
        run
    }

    fn page_length(&self) -> f64 {
        self.size * self.shape.fraction
    }

    /// Where the first page starts, with the pager at its start.
    fn padding(&self) -> f64 {
        if self.shape.pads {
            (self.size - self.page_length()) / 2.0
        } else {
            0.0
        }
    }

    fn end(&self) -> f64 {
        let whole = self.page_length() * self.pages as f64 + 2.0 * self.padding();
        (whole - self.size).max(0.0)
    }

    /// Where the pager rests on `page`: an unpadded one ends before the offsets of its last pages.
    fn offset(&self, page: usize) -> f64 {
        (page as f64 * self.page_length()).min(self.end())
    }

    fn is_end(&self, offset: f64) -> bool {
        self.end() > 0.5 && offset >= self.end() - 0.5
    }

    /// The page a pager resting at `offset` is on: the last one at the end.
    fn page_at(&self, offset: f64) -> usize {
        if self.is_end(offset) {
            return self.pages - 1;
        }
        let page = (offset.clamp(0.0, self.end()) / self.page_length()).round();
        page as usize
    }

    /// Asks for `page`.
    fn go_to(&mut self, page: usize) {
        self.asked = page;
        self.page = self.page_at(self.offset(page));
    }

    fn next(&mut self) {
        self.go_to((self.page + 1).min(self.pages - 1));
    }

    /// The pages that share the end with the last one are no place to go back to.
    fn previous(&mut self) {
        let beside = (0..self.page).rev();
        let offset = self.offset(self.page);
        let page = beside
            .into_iter()
            .find(|&page| self.offset(page) < offset - 0.5);
        self.go_to(page.unwrap_or(0));
    }

    fn replace(&mut self) {
        let app = app(
            self.shape,
            self.pages,
            if self.is_open { self.size } else { 0.0 },
            &self.controller,
            &self.told,
        );
        self.tester.replace_root(app);
    }

    fn pixels(&self) -> f64 {
        self.controller.position().extents_snapshot().pixels
    }

    fn key(&mut self, key: KeyName) {
        let (forward, back) = match (self.shape.axis, self.shape.is_mirrored()) {
            (Axis::Vertical, _) => ("ArrowDown", "ArrowUp"),
            (Axis::Horizontal, false) => ("ArrowRight", "ArrowLeft"),
            (Axis::Horizontal, true) => ("ArrowLeft", "ArrowRight"),
        };
        let heading = (self.page, self.asked);
        // A key turns the page nearest to what is shown, not the one a turn under way goes to.
        self.page = self.page_at(self.pixels());
        // A key that cannot move the pager goes on to the focus, which leaves it.
        match key {
            KeyName::Forward | KeyName::PageForward => self.next(),
            KeyName::Back | KeyName::PageBack => self.previous(),
            KeyName::First => self.go_to(0),
            KeyName::Last => self.go_to(self.pages - 1),
        }
        if (self.offset(self.page) - self.pixels()).abs() <= 0.5 {
            (self.page, self.asked) = heading;
            return;
        }
        let chord = match key {
            KeyName::Forward => forward,
            KeyName::Back => back,
            KeyName::PageForward => "PageDown",
            KeyName::PageBack => "PageUp",
            KeyName::First => "Home",
            KeyName::Last => "End",
        };
        self.tester.press_keys(&[chord]);
    }

    /// A finger goes by `tenths` of a page toward the next one.
    fn drag(&mut self, tenths: i32, flings: bool) {
        // Farther than a tap goes.
        let distance = f64::from(tenths.signum())
            * (self.page_length() * f64::from(tenths.abs()) / 10.0).max(2.0 * SLOP);
        let along = if self.shape.is_mirrored() {
            distance
        } else {
            -distance
        };
        let middle = WINDOW / 2.0;
        // Clear of the control that turns the page, which sits in the middle of a side.
        let across = WINDOW / 4.0;
        let point = |share: f64| {
            let at = middle + along * (share - 0.5);
            match self.shape.axis {
                Axis::Horizontal => LogicalPoint::new(at, across),
                Axis::Vertical => LogicalPoint::new(across, at),
            }
        };
        let path: Vec<_> = (1..=10).map(|nth| point(f64::from(nth) / 10.0)).collect();
        let was_moving = self.is_moving;
        let finger = HeldPointer::touch();
        finger.press(&mut self.tester, point(0.0));
        let from = self.pixels();
        finger.sweep(&mut self.tester, &path);
        if !flings {
            self.tester.pump_for(Duration::from_millis(300));
        }
        let at = self.pixels();
        if !was_moving {
            let asked = (from + distance).clamp(0.0, self.end());
            assert!(
                (at - asked).abs() <= SLOP + distance.abs() / 10.0,
                "a drag by {distance} from {from} is at {at}"
            );
        }
        finger.release(&mut self.tester);
        let length = self.page_length();
        let page = if !flings {
            if self.is_end(at) {
                self.pages as f64 - 1.0
            } else {
                (at / length).round()
            }
        } else if tenths > 0 {
            ((at + 0.5) / length).floor() + 1.0
        } else {
            ((at - 0.5) / length).ceil() - 1.0
        };
        self.go_to(page.max(0.0) as usize);
    }

    fn follow(&mut self, step: &Step) {
        let is_open = self.is_open;
        let before = self.page;
        let curve = || SharedCurve::new(curves::EASE_IN_OUT);
        match *step {
            Step::Next => {
                self.controller
                    .next_page(TURN, curve())
                    .expect("no build runs");
                self.next();
            }
            Step::Previous => {
                self.controller
                    .previous_page(TURN, curve())
                    .expect("no build runs");
                self.previous();
            }
            Step::Animate(page) => {
                self.controller
                    .animate_to_page(page, TURN, curve())
                    .expect("no build runs");
                self.go_to(page);
            }
            Step::Jump(page) => {
                self.controller.jump_to_page(page).expect("no build runs");
                self.go_to(page);
            }
            Step::Key(key) if is_open => self.key(key),
            Step::Drag(tenths) if is_open => self.drag(tenths, false),
            Step::Fling(tenths) if is_open => self.drag(tenths, true),
            Step::Resize(size) => {
                self.size = size;
                self.is_open = true;
                self.go_to(self.page);
                self.replace();
            }
            Step::Collapse => {
                self.is_open = false;
                self.replace();
            }
            // One squeezed to nothing keeps its place in pages, and an unpadded one at its end is
            // between two: a page put after it then says nothing of which it is on.
            Step::Pages(pages) if is_open => {
                let offset = self.offset(self.page);
                let is_short = offset < self.page as f64 * self.page_length() - 0.5;
                let grew = is_short && pages > self.pages;
                // One on its way goes on to the page asked for, also while it has no room to move, and one
                // at rest goes to the page nearest to where it is.
                let is_under_way = self.controller.position().is_scrolling();
                self.reached.grew.reach_if(grew && !is_under_way);
                self.reached.grew_under_way.reach_if(grew && is_under_way);
                self.pages = pages;
                if is_under_way {
                    self.page = self.page_at(self.offset(self.asked.min(pages - 1)));
                } else {
                    self.page = self.page_at(offset.min(self.end()));
                    self.asked = self.page;
                }
                self.replace();
            }
            Step::Key(_) | Step::Drag(_) | Step::Fling(_) | Step::Pages(_) => {}
            Step::Controller(page) => {
                self.controller = controller(page, self.shape.fraction);
                self.go_to(page);
                self.replace();
            }
        }
        self.reached.turned.reach_if(self.page != before);
        self.reached
            .under_way
            .reach_if(self.is_moving && self.page != before);
        self.reached
            .squeezed
            .reach_if(!is_open && !self.is_open && self.page != before);
    }

    fn step(&mut self, step: &Step, rests: bool) {
        self.follow(step);
        if !rests {
            self.tester.pump_for(Duration::from_millis(48));
            self.is_moving = true;
            return;
        }
        self.tester.settle();
        self.is_moving = false;
        self.at_rest(step);
    }

    fn at_rest(&mut self, step: &Step) {
        assert_eq!(
            self.controller.page(),
            Some(self.page as f64),
            "the page after {step:?}, at {}",
            self.pixels()
        );
        let told = std::mem::take(&mut *self.told.borrow_mut());
        for page in told {
            assert_ne!(page, self.last_told, "told twice after {step:?}");
            self.last_told = page;
        }
        assert_eq!(self.last_told, self.page, "the page told after {step:?}");
        if !self.is_open {
            return;
        }
        let label = format!("Page {} of {}", self.page + 1, self.pages);
        self.tester.expect(&find::text(label), exists());

        let (offset, length) = (self.offset(self.page), self.page_length());
        let start = |page: usize| self.padding() + page as f64 * length - offset;
        let expected: Vec<_> = (0..self.pages)
            .map(|page| (page, start(page)))
            .filter(|&(_, start)| start + length > SNAP && start < self.size - SNAP)
            .collect();
        let shown = self.shown();
        let near = |(one, other): (&(usize, f64), &(usize, f64))| {
            one.0 == other.0 && (one.1 - other.1).abs() <= SNAP
        };
        assert!(
            shown.len() == expected.len() && shown.iter().zip(&expected).all(near),
            "the pages shown after {step:?} are {shown:?}, not {expected:?}"
        );
    }

    /// The pages in sight, each with how far its start is from the start of the pager.
    fn shown(&mut self) -> Vec<(usize, f64)> {
        let (shape, size) = (self.shape, self.size);
        let pager = (WINDOW - size) / 2.0;
        let pages = self
            .tester
            .frame()
            .read_all::<Mounted<RenderDecoratedBox>, _>(|page| {
                let color = page.configuration().decoration().color;
                color.map_or([0; 4], |color| color.to_rgba8())
            });
        // What else is drawn, a scrollbar, is of other colors.
        let is_page = |(_, color): &(_, [u8; 4])| color[1..3] == [200, 30];
        let mut shown: Vec<_> = pages
            .into_iter()
            .filter(is_page)
            .filter_map(|(at, color)| {
                let at = at.rect()?;
                let (from, to) = match shape.axis {
                    Axis::Horizontal => (at.left() - pager, at.right() - pager),
                    Axis::Vertical => (at.top() - pager, at.bottom() - pager),
                };
                let (from, to) = if shape.is_mirrored() {
                    (size - to, size - from)
                } else {
                    (from, to)
                };
                (to > SNAP && from < size - SNAP).then_some((usize::from(color[0]), from))
            })
            .collect();
        shown.sort_by_key(|&(page, _)| page);
        shown
    }
}

fn app(
    shape: Shape,
    pages: usize,
    size: f64,
    controller: &PageController,
    told: &Told,
) -> BoxedView {
    let told = Rc::clone(told);
    let page = |page| ColoredBox::new(color_of(page)).into_view().boxed();
    let pages: Vec<BoxedView> = (0..pages).map(page).collect();
    let pager = PageView::new(alternatives(), pages)
        .controller(controller.clone())
        .scroll_direction(shape.axis)
        .pad_ends(shape.pads)
        .autofocus(true)
        .on_page_changed(move |_ctx, page| told.borrow_mut().push(page));
    let (width, height) = match shape.axis {
        Axis::Horizontal => (size, WINDOW),
        Axis::Vertical => (WINDOW, size),
    };
    let pager = Center::new().child(SizedBox::new(width, height).child(pager));
    Constrain::tight(Size::new(WINDOW, WINDOW))
        .child(Directionality::new(shape.direction, pager))
        .into_view()
        .boxed()
}

#[test]
fn a_pager_is_on_the_page_the_model_says() {
    let goals = Goals::new();
    let reached = Reached {
        turned: goals.must("a step turned the page"),
        under_way: goals.must("a step under way to a page turned to another"),
        grew: goals.must("pages came after the last of an unpadded pager at its end"),
        grew_under_way: goals.must("they came as it was on its way there"),
        squeezed: goals.must("a pager squeezed to nothing was turned"),
    };
    proptest!(ProptestConfig::with_cases(cases(256)), |(
        shape in shape(),
        pages in 1..=MOST,
        page in 0..MOST,
        steps in steps(),
    )| {
        let mut run = Run::open(shape, pages, page.min(pages - 1), &reached);
        run.tester.settle();
        run.at_rest(&Step::Pages(pages));
        for (step, rests) in &steps {
            run.step(step, *rests);
        }
        if !run.is_open {
            run.step(&Step::Resize(WINDOW), true);
        }
        run.tester.settle();
        run.is_moving = false;
        run.at_rest(&Step::Pages(run.pages));
        if run.pages == 1 {
            let reason = "the menu of a pager's only page has no page to turn to";
            run.tester.expect_finding(AuditRule::NoAlternative, reason);
        }
        run.tester.finish();
    });
}
