//! `RawTooltip`: what shows the tip, what sends it away, where it stands and what assistive
//! technology is told of it.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use flui_foundation::geometry::{Point, Rect, Size};
use flui_painting::Alignment;
use flui_protocol::geometry::LogicalPoint;
use flui_rendering::constraints::BoxConstraints;
use flui_semantics::SemanticsRole;
use flui_testing::a11y::{Action, ActionRequest, NodeId, Role, TreeId};
use flui_testing::scenario::gesture::{Gesture, Wheel};
use flui_testing::scenario::{HeldPointer, TestWindow, Tester, WindowSpec};
use flui_testing::widgets::{LaidOut, lay_out};
use flui_view::BoxedView;
use flui_view::prelude::*;
use flui_widgets::{
    Actions, Align, CallbackAction, Column, DismissIntent, GeometryObserver, RawButton, RawTooltip,
    Row, Semantics, SingleChildScrollView, SizedBox, WidgetsApp,
};

/// A tip that stands: its words, and where it is.
type Tip = (String, Rc<Cell<Option<Rect>>>);

/// No tip shows.
const NONE: [&str; 0] = [];

/// The tips that stand.
#[derive(Clone, Default)]
struct Shown(Rc<RefCell<Vec<Tip>>>);

/// A tip 100 by 30 that is written down while it stands.
#[derive(Clone, StatefulView)]
struct Probe {
    message: String,
    shown: Shown,
}

struct ProbeState {
    message: String,
    shown: Shown,
    rect: Rc<Cell<Option<Rect>>>,
}

impl StatefulView for Probe {
    type State = ProbeState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> ProbeState {
        let rect = Rc::new(Cell::new(None));
        let entry = (self.message.clone(), Rc::clone(&rect));
        self.shown.0.borrow_mut().push(entry);
        ProbeState {
            message: self.message.clone(),
            shown: self.shown.clone(),
            rect,
        }
    }
}

impl ViewState<Probe> for ProbeState {
    fn build(&self, _view: &Probe, _ctx: &dyn BuildContext) -> impl IntoView {
        let rect = Rc::clone(&self.rect);
        GeometryObserver::new(
            move |_ctx, is| {
                rect.set(
                    (is.origin)
                        .map(|Point { x, y }| Rect::from_ltwh(x, y, is.size.width, is.size.height)),
                );
            },
            SizedBox::new(100.0, 30.0),
        )
    }

    fn dispose(&mut self) {
        let mut shown = self.shown.0.borrow_mut();
        shown.retain(|(message, rect)| *message != self.message || !Rc::ptr_eq(rect, &self.rect));
    }
}

impl Shown {
    fn tip(&self, message: &str, child: impl IntoView) -> RawTooltip {
        let shown = self.clone();
        RawTooltip::new(message, child).look(move |message, _ctx| Probe {
            message: message.to_owned(),
            shown: shown.clone(),
        })
    }

    fn words(&self) -> Vec<String> {
        let shown = self.0.borrow();
        shown.iter().map(|(message, _)| message.clone()).collect()
    }

    fn rect(&self) -> Rect {
        let shown = self.0.borrow();
        let [(_, rect)] = shown.as_slice() else {
            panic!("one tip shows: {}", shown.len());
        };
        rect.get().expect("the tip is laid out")
    }
}

/// A button 100 by 40, with no words of its own.
fn button() -> BoxedView {
    SizedBox::new(100.0, 40.0)
        .child(RawButton::new(SizedBox::new(20.0, 20.0)).on_pressed(|_ctx| {}))
        .boxed()
}

struct Scene {
    t: Tester,
    shown: Shown,
    mouse: HeldPointer,
}

const FRAME: Duration = Duration::from_millis(16);

fn at(x: f64, y: f64) -> LogicalPoint {
    LogicalPoint::new(x, y)
}

fn ms(ms: u64) -> Duration {
    Duration::from_millis(ms)
}

impl Scene {
    /// `content` in a window of 400 by 300.
    fn new<V: IntoView>(content: impl FnOnce(&Shown) -> V) -> Self {
        let shown = Shown::default();
        let app = WidgetsApp::new(content(&shown));
        let window = TestWindow::new(WindowSpec::new(400, 300));
        let mut scene = Self {
            t: Tester::mount_in(app, window),
            shown,
            mouse: HeldPointer::mouse(),
        };
        scene.wait(ms(32));
        scene
    }

    /// Two buttons in a row from the corner, "Cut" and "Copy".
    fn toolbar() -> Self {
        Self::new(|shown| {
            Align::new(Alignment::TOP_LEFT).child(Row::new((
                shown.tip("Cut", button()),
                shown.tip("Copy", button()),
            )))
        })
    }

    fn wait(&mut self, time: Duration) {
        let mut left = time;
        while left > Duration::ZERO {
            let step = left.min(FRAME);
            self.t.pump_for(step);
            left -= step;
        }
    }

    fn point(&mut self, x: f64, y: f64) {
        self.mouse.move_to(&mut self.t, at(x, y));
        self.wait(FRAME);
    }

    fn press(&mut self, key: &str) {
        self.t.press_keys(&[key]);
        self.wait(ms(32));
    }

    fn words(&self) -> Vec<String> {
        self.shown.words()
    }
}

/// The tip shows under the view once the pointer has rested on it, and goes a moment after the
/// pointer left.
///
/// Red-check: it shows at once, as Flutter's does under a pointer that only crosses the view.
/// ```diff
/// src/tooltip/tip.rs
/// -                if !reasons.at_once() && !self.reads_along() {
/// +                if !reasons.hovered && !self.reads_along() {
/// ```
/// Nothing sends it away.
/// ```diff
/// src/tooltip.rs
/// -        let goes = tell(|tip| tip.because(|reasons| reasons.hovered = false));
/// +        let goes = tell(|_tip| ());
/// ```
#[test]
fn a_tip_shows_under_a_view_the_pointer_rests_on() {
    let mut scene = Scene::toolbar();
    scene.point(50.0, 20.0);
    scene.wait(ms(400));
    assert_eq!(scene.words(), NONE, "the pointer may be passing");
    scene.wait(ms(150));
    assert_eq!(scene.words(), ["Cut"]);
    let tip = scene.shown.rect();
    assert_eq!(tip.top(), 48.0, "8 px under the view");
    assert!(tip.left() >= 8.0, "inside the window: {tip:?}");

    scene.point(300.0, 200.0);
    scene.wait(ms(50));
    assert_eq!(
        scene.words(),
        ["Cut"],
        "the pointer may be on its way to it"
    );
    scene.wait(ms(100));
    assert_eq!(scene.words(), NONE);
    scene.t.finish();
}

/// The pointer goes over to the tip and rests there: a reader who magnifies the screen moves along
/// the words (WCAG 1.4.13).
///
/// Red-check: the tip does not notice.
/// ```diff
/// src/tooltip/layer.rs
/// -            tip.because(|reasons| reasons.reading = is_over);
/// ```
#[test]
fn the_pointer_may_rest_on_the_tip() {
    let mut scene = Scene::toolbar();
    scene.point(50.0, 20.0);
    scene.wait(ms(550));
    let tip = scene.shown.rect();
    scene.point(50.0, 44.0);
    scene.point(tip.left() + 20.0, tip.top() + 10.0);
    scene.wait(ms(1000));
    assert_eq!(scene.words(), ["Cut"]);
    scene.point(300.0, 200.0);
    scene.wait(ms(150));
    assert_eq!(scene.words(), NONE);
    scene.t.finish();
}

/// Along a toolbar the next tip takes the place of the last without a wait, and after a pause the
/// pointer rests again first.
///
/// Red-check: each tip waits.
/// ```diff
/// src/tooltip/tip.rs
/// -        self.open.borrow().upgrade().is_some()
/// -            || (self.closed.get())
/// -                .is_some_and(|closed| now.saturating_duration_since(closed) < STILL_READING)
/// +        let _ = now;
/// +        false
/// ```
/// Both stand for a moment.
/// ```diff
/// src/tooltip/tip.rs
/// -            failure.contain(|| open.give_way());
/// +            let _ = open;
/// ```
#[test]
fn the_next_tip_along_a_toolbar_does_not_wait() {
    let mut scene = Scene::toolbar();
    scene.point(50.0, 20.0);
    scene.wait(ms(550));
    scene.point(150.0, 20.0);
    scene.wait(FRAME);
    assert_eq!(scene.words(), ["Copy"]);

    scene.point(300.0, 200.0);
    scene.wait(ms(1000));
    scene.point(50.0, 20.0);
    scene.wait(ms(100));
    assert_eq!(scene.words(), NONE, "the user is reading no more");
    scene.t.finish();
}

/// The keyboard brings the tip up as it brings the focus, and takes it away with it.
///
/// Red-check: the tip shows for the pointer alone, as Flutter's does.
/// ```diff
/// src/tooltip.rs
/// -            tip.because(|reasons| reasons.focused = is_focused);
/// +            let _ = (&tip, is_focused);
/// ```
#[test]
fn the_keyboard_brings_the_tip_up() {
    let mut scene = Scene::toolbar();
    scene.press("Tab");
    assert_eq!(scene.words(), ["Cut"]);
    scene.press("Tab");
    assert_eq!(scene.words(), ["Copy"]);
    scene.press("Tab");
    scene.press("Shift+Tab");
    assert_eq!(scene.words(), ["Copy"]);
    scene.t.finish();
}

/// Escape takes the tip away and nothing else: the focus stays, and the dialog around stays open.
/// The next Escape is the dialog's.
///
/// Red-check: the key goes on to what is around.
/// ```diff
/// src/tooltip/tip.rs
/// -                    KeyEventResult::Handled
/// +                    KeyEventResult::Ignored
/// ```
#[test]
fn escape_takes_the_tip_and_nothing_else() {
    let dismissed = Rc::new(Cell::new(0));
    let count = Rc::clone(&dismissed);
    let mut scene = Scene::new(|shown| {
        Actions::new(shown.tip("Cut", button())).action(CallbackAction::new(
            move |_ctx, _: &DismissIntent| count.set(count.get() + 1),
        ))
    });
    scene.press("Tab");
    assert_eq!(scene.words(), ["Cut"]);
    scene.press("Escape");
    assert_eq!(scene.words(), NONE);
    assert_eq!(dismissed.get(), 0);
    scene.press("Escape");
    assert_eq!(dismissed.get(), 1, "the button still has the focus");
    scene.t.finish();
}

/// A press goes on with something else: the tip goes at once and does not come back while the
/// pointer stays. The focus that the press gives the button is no reason for one.
///
/// Red-check: a press on the view changes nothing.
/// ```diff
/// src/tooltip.rs
/// -        let pressed = tell(Tip::dismiss);
/// +        let pressed = tell(|_tip| ());
/// ```
#[test]
fn a_press_takes_the_tip_away() {
    let mut scene = Scene::toolbar();
    scene.point(50.0, 20.0);
    scene.wait(ms(300));
    scene.mouse.press(&mut scene.t, at(50.0, 20.0));
    scene.mouse.release(&mut scene.t);
    scene.wait(ms(1000));
    assert_eq!(scene.words(), NONE, "a press before it showed");

    scene.point(300.0, 200.0);
    scene.point(50.0, 20.0);
    scene.wait(ms(550));
    assert_eq!(scene.words(), ["Cut"], "the pointer came anew");
    scene.t.finish();
}

/// A press beside the view takes away the tip the keyboard brought.
///
/// Red-check: nobody hears of it.
/// ```diff
/// src/tooltip/layer.rs
/// -        if event.phase == TapPhase::Down
/// +        if event.phase == TapPhase::Cancel
/// ```
#[test]
fn a_press_elsewhere_takes_the_tip_away() {
    let mut scene = Scene::toolbar();
    scene.press("Tab");
    scene.mouse.press(&mut scene.t, at(300.0, 250.0));
    scene.wait(FRAME);
    assert_eq!(scene.words(), NONE);
    scene.mouse.release(&mut scene.t);
    scene.t.finish();
}

/// A finger that rests on the view brings the tip up, which stays long enough to be read once the
/// finger, which covered it, lifted.
///
/// Red-check: it goes with the finger.
/// ```diff
/// src/tooltip/tip.rs
/// -                    let time = self.said.borrow().reading_time;
/// +                    let time = WAY_TO_THE_TIP;
/// ```
#[test]
fn a_finger_that_rests_brings_the_tip_up() {
    let mut scene = Scene::toolbar();
    let finger = HeldPointer::touch();
    finger.press(&mut scene.t, at(50.0, 20.0));
    scene.wait(ms(700));
    assert_eq!(scene.words(), ["Cut"]);
    finger.release(&mut scene.t);
    scene.wait(ms(1400));
    assert_eq!(scene.words(), ["Cut"]);
    scene.wait(ms(200));
    assert_eq!(scene.words(), NONE);
    scene.t.finish();
}

/// Of a row and a button in it, each with a tip, the button's shows while the pointer is on it.
///
/// Red-check: both have a reason, and the last one wins.
/// ```diff
/// src/tooltip/tip.rs
/// -        reasons.hovered &= self.covered[0].get() == 0;
/// ```
#[test]
fn the_tip_of_the_inner_view_shows() {
    let mut scene = Scene::new(|shown| {
        let row = Row::new((SizedBox::new(100.0, 40.0), shown.tip("Delete", button())));
        Align::new(Alignment::TOP_LEFT).child(shown.tip("Letter from Anna", row))
    });
    scene.point(150.0, 20.0);
    scene.wait(ms(550));
    assert_eq!(scene.words(), ["Delete"]);
    scene.wait(ms(1000));
    assert_eq!(scene.words(), ["Delete"]);
    scene.point(10.0, 200.0);
    scene.wait(ms(200));
    assert_eq!(scene.words(), NONE);
    scene.t.finish();
}

/// A tooltip that says nothing takes nothing from the one around it, whether it was silent as the
/// pointer came or its words went while they showed.
///
/// Red-check: it keeps the pointer.
/// ```diff
/// src/tooltip/tip.rs
/// -        let (reasons, speaks) = (self.reasons.get(), !self.said.borrow().message.is_empty());
/// +        let (reasons, speaks) = (self.reasons.get(), true);
/// ```
#[test]
fn a_silent_inner_tip_leaves_the_pointer_to_the_one_around() {
    let app = |shown: &Shown, inner: &str| {
        let row = Row::new((SizedBox::new(100.0, 40.0), shown.tip(inner, button())));
        let around = shown.tip("Letter from Anna", row);
        WidgetsApp::new(Align::new(Alignment::TOP_LEFT).child(around))
    };
    let mut scene = Scene::toolbar();
    let shown = scene.shown.clone();
    scene.t.replace_root(app(&shown, ""));
    scene.point(150.0, 20.0);
    scene.wait(ms(550));
    assert_eq!(scene.words(), ["Letter from Anna"]);

    scene.t.replace_root(app(&shown, "Delete"));
    scene.wait(ms(1000));
    assert_eq!(scene.words(), ["Delete"]);
    scene.t.replace_root(app(&shown, ""));
    scene.wait(ms(1000));
    assert_eq!(scene.words(), ["Letter from Anna"]);
    scene.t.finish();
}

/// The tip stands over a view with no room under it, and goes along as the page is scrolled.
///
/// Red-check: it stays where it opened.
/// ```diff
/// src/tooltip/layer.rs
/// -    let pinned = LinkFollower::pinned(live.link, Offset::new(-view.left(), -view.top()), page);
/// +    let pinned = page;
/// ```
#[test]
fn a_tip_stands_by_its_view() {
    let mut scene = Scene::new(|shown| {
        SingleChildScrollView::new().child(Column::new((
            SizedBox::new(400.0, 250.0),
            shown.tip("Cut", button()),
            SizedBox::new(400.0, 1000.0),
        )))
    });
    scene.point(200.0, 270.0);
    scene.wait(ms(550));
    assert_eq!(scene.shown.rect().bottom(), 242.0, "8 px over the view");

    let turned = Wheel::at(at(200.0, 270.0)).scroll(0.0, 10.0);
    scene.t.perform(&Gesture::new().wheel(turned).build());
    scene.wait(ms(32));
    assert_eq!(scene.shown.rect().bottom(), 232.0);
    scene.t.finish();
}

/// A view that goes away takes its tip along.
///
/// Red-check: the tip outlives it.
/// ```diff
/// src/tooltip/tip.rs
/// -        shown.entry.remove();
/// +        shown.entry.mark_needs_build();
/// ```
#[test]
fn a_view_that_goes_takes_its_tip_along() {
    let mut scene = Scene::toolbar();
    scene.press("Tab");
    assert_eq!(scene.words(), ["Cut"]);
    scene
        .t
        .replace_root(WidgetsApp::new(SizedBox::new(10.0, 10.0)));
    scene.wait(ms(50));
    assert_eq!(scene.words(), NONE);
    scene.t.finish();
}

/// The one node that says `name`, as a reader meets it: its role, and what can be done to it.
fn read(laid: &LaidOut, name: &str) -> (NodeId, Role, bool) {
    let tree = laid.a11y_tree().expect("published semantics");
    let named: Vec<_> = (tree.nodes())
        .filter(|node| node.label() == Some(name))
        .collect();
    let [node] = named.as_slice() else {
        panic!("{} nodes say {name}", named.len());
    };
    assert!(
        node.supports_action(Action::ShowTooltip),
        "the tip can be asked for"
    );
    (node.id(), node.role(), node.supports_action(Action::Click))
}

fn lay(content: impl IntoView) -> LaidOut {
    let app = WidgetsApp::new(Align::new(Alignment::TOP_LEFT).child(content));
    let mut laid = lay_out(app, BoxConstraints::tight(Size::new(400.0, 300.0)));
    laid.enable_semantics();
    laid.tick();
    laid
}

/// The words name what has no name: a button with an icon alone, also one that is off, and an icon
/// that is no control. Assistive technology asks for the tip, which goes by itself.
///
/// Red-check: the icon has no name.
/// ```diff
/// src/tooltip.rs
/// -            described = described.tooltip(&*view.message);
/// ```
/// An empty label is a name.
/// ```diff
/// ../flui-semantics/src/accesskit_translation.rs
/// -        let is_named = node.label().is_some_and(|label| !label.is_empty())
/// +        let is_named = node.label().is_some()
/// ```
/// Nothing takes the tip away.
/// ```diff
/// src/tooltip.rs
/// -            tip.because(|reasons| reasons.held = false);
/// ```
#[test]
fn a_tip_names_an_icon() {
    let shown = Shown::default();
    let mut laid = lay(Column::new((
        shown.tip("Cut", button()),
        shown.tip("Paste", RawButton::new(SizedBox::new(20.0, 20.0))),
        shown.tip("Online", SizedBox::new(20.0, 20.0)),
        Semantics::new()
            .role(SemanticsRole::Button)
            .label("")
            .tooltip("Offline")
            .child(SizedBox::new(20.0, 20.0)),
    )));
    let (_, role, does) = read(&laid, "Online");
    assert_eq!((role, does), (Role::Image, false));
    let tree = laid.a11y_tree().expect("published semantics");
    let is_named = (tree.nodes()).any(|node| node.label() == Some("Offline"));
    assert!(is_named, "an empty label is none");
    let (off, role, does) = read(&laid, "Paste");
    assert_eq!((role, does), (Role::Button, false));
    let (on, role, does) = read(&laid, "Cut");
    assert_eq!((role, does), (Role::Button, true));

    let act = |laid: &mut LaidOut, target_node, action| {
        let request = ActionRequest {
            action,
            target_tree: TreeId::ROOT,
            target_node,
            data: None,
        };
        laid.invoke_semantics_action(request)
            .expect("the button offers it");
        laid.pump_for(FRAME);
        laid.pump_for(FRAME);
    };
    act(&mut laid, off, Action::ShowTooltip);
    assert_eq!(shown.words(), ["Paste"], "of a button that is off too");
    act(&mut laid, on, Action::ShowTooltip);
    assert_eq!(shown.words(), ["Cut"]);
    act(&mut laid, on, Action::HideTooltip);
    assert_eq!(shown.words(), NONE);
    act(&mut laid, on, Action::ShowTooltip);
    for _ in 0..100 {
        laid.pump_for(FRAME);
    }
    assert_eq!(shown.words(), NONE, "it goes by itself");
}

/// A tooltip that says nothing leaves its view as it is: no name, and a slow press of a finger is
/// a press.
///
/// Red-check: the hold is taken for a tip that does not show.
/// ```diff
/// src/tooltip.rs
/// -        let says = !view.message.is_empty();
/// +        let says = true;
/// ```
#[test]
fn a_tooltip_with_no_words_does_nothing() {
    let presses = Rc::new(Cell::new(0));
    let count = Rc::clone(&presses);
    let button = Semantics::new().label("Cut").child(
        RawButton::new(SizedBox::new(100.0, 40.0))
            .on_pressed(move |_ctx| count.set(count.get() + 1)),
    );
    let mut scene = Scene::new(|shown| shown.tip("", button));
    let finger = HeldPointer::touch();
    finger.press(&mut scene.t, at(50.0, 20.0));
    scene.wait(ms(700));
    finger.release(&mut scene.t);
    scene.wait(FRAME);
    assert_eq!(presses.get(), 1);
    assert_eq!(scene.words(), NONE);
    scene.t.finish();
}

/// A reason that Escape or a press has dismissed does not count beside a new one: the tip goes as
/// the new one ends.
///
/// Red-check: a new reason brings back the old.
/// ```diff
/// src/tooltip/tip.rs
/// -        self.dismissed.set(dismissed.without(ended));
/// +        self.dismissed.set(Reasons::default());
/// ```
#[test]
fn a_dismissed_reason_does_not_come_back_with_another() {
    // The focus stays on the button, and the pointer passes over it.
    let mut scene = Scene::toolbar();
    scene.press("Tab");
    scene.press("Escape");
    scene.wait(ms(400));
    scene.point(50.0, 20.0);
    scene.wait(ms(300));
    assert_eq!(scene.words(), NONE, "the pointer waits as ever");
    scene.wait(ms(250));
    assert_eq!(scene.words(), ["Cut"]);
    scene.point(300.0, 200.0);
    scene.wait(ms(200));
    assert_eq!(scene.words(), NONE);
    scene.t.finish();

    // The pointer rests on the button it pressed, and the keyboard comes and goes.
    let mut scene = Scene::toolbar();
    scene.point(50.0, 20.0);
    scene.mouse.press(&mut scene.t, at(50.0, 20.0));
    scene.mouse.release(&mut scene.t);
    scene.press("Tab");
    assert_eq!(scene.words(), ["Cut"]);
    scene.press("Tab");
    assert_eq!(scene.words(), ["Copy"]);
    scene.press("Escape");
    scene.wait(ms(1000));
    assert_eq!(scene.words(), NONE);
    scene.t.finish();
}

/// Words that change while they show are shown as they are now, and none are no tip.
///
/// Red-check: the tip is not built anew.
/// ```diff
/// src/tooltip/tip.rs
/// -            shown.entry.mark_needs_build();
/// +            let _ = shown;
/// ```
#[test]
fn a_tip_says_what_it_says_now() {
    let said = Rc::new(RefCell::new(String::new()));
    let app = |message: &str| {
        let said = Rc::clone(&said);
        let tip = RawTooltip::new(message, button()).look(move |message, _ctx| {
            message.clone_into(&mut said.borrow_mut());
            SizedBox::new(100.0, 30.0)
        });
        WidgetsApp::new(tip)
    };
    let window = TestWindow::new(WindowSpec::new(400, 300));
    let mut t = Tester::mount_in(app("Play"), window);
    t.press_keys(&["Tab"]);
    t.pump_for(FRAME);
    assert_eq!(*said.borrow(), "Play");
    t.replace_root(app("Pause"));
    t.pump_for(FRAME);
    t.pump_for(FRAME);
    assert_eq!(*said.borrow(), "Pause");
    // None are no tip, and words that come back are shown again: the focus is still there.
    t.replace_root(app(""));
    t.pump_for(FRAME);
    said.borrow_mut().clear();
    t.replace_root(app("Play"));
    for _ in 0..40 {
        t.pump_for(FRAME);
    }
    assert_eq!(*said.borrow(), "Play");
    t.finish();
}

/// The tip the pointer brings takes the place of the keyboard's, which does not come back as its
/// view is built anew.
///
/// Red-check: the two take turns.
/// ```diff
/// src/tooltip/tip.rs
/// -        self.dismissed.set(Reasons {
/// +        drop::<Reasons>(Reasons {
/// ```
#[test]
fn a_tip_that_gave_way_does_not_come_back() {
    let shown = Shown::default();
    let app = || {
        WidgetsApp::new(Align::new(Alignment::TOP_LEFT).child(Row::new((
            shown.tip("Cut", button()),
            shown.tip("Copy", button()),
        ))))
    };
    let mut scene = Scene::toolbar();
    scene.shown = shown.clone();
    scene.t.replace_root(app());
    scene.press("Tab");
    scene.point(150.0, 20.0);
    assert_eq!(scene.words(), ["Copy"]);
    scene.t.replace_root(app());
    scene.wait(ms(1000));
    assert_eq!(scene.words(), ["Copy"]);
    scene.t.finish();
}
