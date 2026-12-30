//! A [`Wrap`] that stops after a number of runs and labels its overflow
//! indicator with the number of children it hides: the indicator is rebuilt
//! in the frame after the layout that changed the count and at no other
//! time, a label whose width follows the count settles, and the hidden
//! children take no focus and run no ticker.

use std::cell::{Cell, RefCell};
use std::num::NonZeroUsize;
use std::rc::Rc;

use flui_foundation::geometry::Size;
use flui_foundation::{ValueKey, ValueNotifier};
use flui_testing::fixture::Constrain;
use flui_testing::scenario::{Tester, find, matcher};
use flui_view::prelude::*;
use flui_view::{BoxedView, GlobalKey, ViewExt};
use flui_widgets::{RawButton, SizedBox, Text, TickerMode, ValueListenableBuilder, Wrap};

/// The constraints every wrap here is laid out under: 100 wide.
const WINDOW: Size = Size::new(100.0, 200.0);

/// The counts the indicator was built with, in build order.
type Built = Rc<RefCell<Vec<usize>>>;

/// An indicator 20 tall whose width is `width`, which records the count it
/// was built with.
#[derive(Clone, StatelessView)]
struct Label {
    hidden: usize,
    width: f64,
    built: Built,
}

impl StatelessView for Label {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        self.built.borrow_mut().push(self.hidden);
        SizedBox::new(self.width, 20.0)
    }
}

/// A chip 20 tall whose width the test changes through `width`, and
/// rebuilds by notifying `rebuild`, which rebuilds nothing else.
struct Resizable {
    width: Rc<Cell<f64>>,
    rebuild: Rc<ValueNotifier<u32>>,
}

impl Resizable {
    fn new(width: f64) -> Self {
        Self {
            width: Rc::new(Cell::new(width)),
            rebuild: Rc::new(ValueNotifier::new(0)),
        }
    }

    fn view(&self) -> BoxedView {
        let width = Rc::clone(&self.width);
        ValueListenableBuilder::new(
            Rc::clone(&self.rebuild) as Rc<dyn flui_foundation::ValueListenable<u32>>,
            move |_ctx, _value, _child| SizedBox::new(width.get(), 20.0).boxed(),
        )
        .boxed()
    }

    /// Gives the chip `width` and runs the frame that lays it out.
    fn resize(&self, t: &mut Tester, width: f64) {
        self.width.set(width);
        self.rebuild.notify();
        t.pump();
    }
}

/// `count` chips `width` wide after `first`.
fn chips(first: BoxedView, count: usize, width: f64) -> Vec<BoxedView> {
    std::iter::once(first)
        .chain((1..count).map(|_| SizedBox::new(width, 20.0).boxed()))
        .collect()
}

/// A wrap of `children` that stops after `max_runs` runs, under constraints
/// 100 wide, `limit` wide at most, with an indicator `label` wide for each
/// count that records the counts it is built with.
fn wrap(
    children: Vec<BoxedView>,
    max_runs: usize,
    limit: f64,
    label: fn(usize) -> f64,
    built: &Built,
) -> impl IntoView {
    let built = Rc::clone(built);
    Constrain::loose(Size::new(limit, WINDOW.height)).child(
        Wrap::new(children)
            .max_runs(NonZeroUsize::new(max_runs).expect("a maximum of at least one run"))
            .overflow_indicator(move |hidden| Label {
                hidden,
                width: label(hidden),
                built: Rc::clone(&built),
            }),
    )
}

/// How many elements the frame `t` ran last built.
fn elements_built(t: &mut Tester) -> usize {
    t.frame().report().build.elements_built
}

/// The indicator is built with the count the wrap's last layout found, in
/// the frame after that layout: the first build precedes the first layout
/// and reads zero, and a chip that narrows, rebuilding nothing but itself,
/// changes the count in its frame and the label in the next, which the
/// wrap's state asks for alone.
#[test]
fn a_wrap_relabels_its_indicator_in_the_frame_after_the_count_changed() {
    let built = Built::default();
    let first = Resizable::new(30.0);
    let mut t = Tester::mount(wrap(
        chips(first.view(), 8, 30.0),
        2,
        WINDOW.width,
        |_| 20.0,
        &built,
    ));
    assert_eq!(
        *built.borrow(),
        [0, 3],
        "zero before the first layout, then five chips shown and three hidden"
    );
    t.pump();
    assert_eq!(elements_built(&mut t), 0, "built once");

    // Ten wide, the first chip leaves room for four in the first run, so
    // two are hidden.
    first.resize(&mut t, 10.0);
    assert_eq!(*built.borrow(), [0, 3], "one frame late");
    t.pump();
    assert_eq!(*built.borrow(), [0, 3, 2], "relabelled in the next frame");
    let by_reason = t.frame().report().build.by_reason.clone();
    assert!(
        by_reason
            .iter()
            .any(|(reason, _)| matches!(reason, RebuildReason::StateChange)),
        "a state asked for the rebuild: {by_reason:?}"
    );
    assert!(
        by_reason.iter().all(|(reason, _)| matches!(
            reason,
            RebuildReason::StateChange | RebuildReason::ParentUpdate
        )),
        "states asked for the rebuild, and their updates went down: {by_reason:?}"
    );
    t.pump();
    assert_eq!(elements_built(&mut t), 0, "and once only");
    t.finish();
}

/// A label that widens as the count gains a digit settles: 18 chips 10
/// wide hide 9 beside the empty label, the label for 9 is wider and hides
/// one more, and the label for 10, wider again, fits in the same room, so
/// the count stays at 10 and nothing is built again.
#[test]
fn a_wrap_whose_label_widens_settles() {
    fn label(hidden: usize) -> f64 {
        match hidden {
            0 => 10.0,
            1..=9 => 20.0,
            _ => 28.0,
        }
    }
    let built = Built::default();
    let mut t = Tester::mount(wrap(
        chips(SizedBox::new(10.0, 20.0).boxed(), 18, 10.0),
        1,
        108.0,
        label,
        &built,
    ));
    assert_eq!(*built.borrow(), [0, 9], "the frame after the first layout");
    t.pump();
    assert_eq!(*built.borrow(), [0, 9, 10], "the count settles at 10");
    t.pump();
    assert_eq!(elements_built(&mut t), 0, "and asks for nothing more");
    assert_eq!(built.borrow().len(), 3);
    t.finish();
}

/// A label that narrows when more is hidden ("99+" for more than 99)
/// settles. The label built before the first layout keeps no width, so the
/// narrow label for 100 leaves room for one more chip and brings the count
/// back to 99 and the wide label with it; the wrap keeps the room of the
/// wide label for 99, so the count returns to 100 and stays there.
#[test]
fn a_wrap_whose_label_narrows_when_more_is_hidden_settles() {
    fn label(hidden: usize) -> f64 {
        if hidden > 99 { 20.0 } else { 30.0 }
    }
    let built = Built::default();
    let mut t = Tester::mount(wrap(
        chips(SizedBox::new(10.0, 20.0).boxed(), 107, 10.0),
        1,
        WINDOW.width,
        label,
        &built,
    ));
    t.pump();
    t.pump();
    t.pump();
    assert_eq!(
        *built.borrow(),
        [0, 100, 99, 100],
        "the count settles at 100"
    );
    t.pump();
    assert_eq!(elements_built(&mut t), 0, "and asks for nothing more");
    assert_eq!(built.borrow().len(), 4);
    t.finish();
}

/// A replaced indicator gets the room of its own width: 8 chips 30 wide
/// hide 7 beside a 50 wide label, and a 10 wide badge built in its place
/// for the same count leaves room for three chips, which a room kept for
/// the label would not.
#[test]
fn a_wrap_whose_indicator_is_replaced_holds_the_room_of_the_new_one() {
    let built = Built::default();
    let mut t = Tester::mount(wrap(
        chips(SizedBox::new(30.0, 20.0).boxed(), 8, 30.0),
        1,
        WINDOW.width,
        |_| 50.0,
        &built,
    ));
    assert_eq!(
        *built.borrow(),
        [0, 7],
        "premise: one chip beside the label"
    );
    t.replace_root(wrap(
        chips(SizedBox::new(30.0, 20.0).boxed(), 8, 30.0),
        1,
        WINDOW.width,
        |_| 10.0,
        &built,
    ));
    t.pump();
    t.pump();
    assert_eq!(
        built.borrow().last(),
        Some(&5),
        "three chips beside the badge: {:?}",
        built.borrow()
    );
    t.finish();
}

/// A wrap whose children change in number starts its room again: ten chips
/// 30 wide hide nine beside the room of a label 50 wide for seven hidden,
/// and with the last chip removed that room is dropped, so three chips fit
/// beside the label 10 wide.
#[test]
fn a_wrap_whose_children_change_in_number_starts_its_room_again() {
    fn label(hidden: usize) -> f64 {
        if hidden == 7 { 50.0 } else { 10.0 }
    }
    let built = Built::default();
    let mut t = Tester::mount(wrap(
        chips(SizedBox::new(30.0, 20.0).boxed(), 10, 30.0),
        1,
        WINDOW.width,
        label,
        &built,
    ));
    t.pump();
    t.pump();
    assert_eq!(
        *built.borrow(),
        [0, 7, 9],
        "premise: one chip beside the room of the wide label"
    );
    t.replace_root(wrap(
        chips(SizedBox::new(30.0, 20.0).boxed(), 9, 30.0),
        1,
        WINDOW.width,
        label,
        &built,
    ));
    t.pump();
    t.pump();
    assert_eq!(
        built.borrow().last(),
        Some(&6),
        "three chips beside the narrow label: {:?}",
        built.borrow()
    );
    t.finish();
}

/// A wrap rebuilt by its parent with the same children and the same count
/// lays nothing out: the count the indicator was built with asks for a
/// layout only when it changes.
#[test]
fn a_wrap_rebuilt_with_the_same_count_lays_nothing_out() {
    let built = Built::default();
    let children = || chips(SizedBox::new(30.0, 20.0).boxed(), 8, 30.0);
    let mut t = Tester::mount(wrap(children(), 2, WINDOW.width, |_| 20.0, &built));
    assert_eq!(*built.borrow(), [0, 3], "premise");
    t.replace_root(wrap(children(), 2, WINDOW.width, |_| 20.0, &built));
    assert_eq!(
        *built.borrow(),
        [0, 3, 3],
        "premise: the indicator is built again"
    );
    assert_eq!(
        t.frame().report().pipeline.nodes_laid_out,
        0,
        "the frame of the rebuild"
    );
    t.finish();
}

/// A layout that changes neither count rebuilds nothing: the first chip
/// narrows within its run, which keeps the split, and neither that frame
/// nor the next builds the indicator or any state.
#[test]
fn a_wrap_whose_count_did_not_change_rebuilds_nothing() {
    let built = Built::default();
    let first = Resizable::new(30.0);
    let mut t = Tester::mount(wrap(
        chips(first.view(), 8, 30.0),
        2,
        WINDOW.width,
        |_| 20.0,
        &built,
    ));
    t.pump();
    assert_eq!(*built.borrow(), [0, 3], "premise");

    first.resize(&mut t, 25.0);
    assert_eq!(built.borrow().len(), 2, "the frame of the resize");
    t.pump();
    assert_eq!(elements_built(&mut t), 0, "the frame after it");
    assert_eq!(built.borrow().len(), 2, "the indicator is not built again");
    t.finish();
}

/// A wrap without `max_runs` never hides a child, so a layout that resizes a
/// child schedules nothing and the frame after it builds nothing.
#[test]
fn a_wrap_without_max_runs_schedules_nothing() {
    let first = Resizable::new(30.0);
    let mut t =
        Tester::mount(Constrain::loose(WINDOW).child(Wrap::new(chips(first.view(), 8, 30.0))));
    t.pump();
    first.resize(&mut t, 10.0);
    t.pump();
    assert_eq!(
        t.frame().report().build.elements_built,
        0,
        "nothing is built after the layout"
    );
    t.finish();
}

/// Records whether tickers run where it is built, at each build, over a chip
/// 30 wide.
#[derive(Clone, StatelessView)]
struct TickerReader(Rc<RefCell<Vec<bool>>>);

impl StatelessView for TickerReader {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        self.0.borrow_mut().push(TickerMode::is_enabled(ctx));
        SizedBox::new(30.0, 20.0)
    }
}

/// From the frame after the layout that hid them, the hidden children take
/// no focus, their tickers stop and they are not published: Tab moves
/// through the shown buttons only, and back to the first.
#[test]
fn a_wrap_keeps_its_hidden_children_out_of_focus() {
    let names = ["b0", "b1", "b2", "b3", "b4", "b5"];
    let ticking = Rc::new(RefCell::new(Vec::new()));
    let mut children = names
        .iter()
        .map(|name| {
            SizedBox::new(30.0, 20.0)
                .child(RawButton::new(Text::new(*name)).on_pressed(|_ctx| {}))
                .boxed()
        })
        .collect::<Vec<BoxedView>>();
    children.push(TickerReader(Rc::clone(&ticking)).boxed());
    let built = Built::default();
    let mut t = Tester::mount(wrap(children, 2, WINDOW.width, |_| 20.0, &built));
    assert_eq!(*built.borrow(), [0, 2], "premise: five shown, two hidden");
    assert_eq!(
        *ticking.borrow(),
        [true, false],
        "tickers run before the first layout and stop once it hid the child"
    );
    t.expect(&find::button("b5"), matcher::gone());

    for name in &names[..5] {
        t.press_keys(&["Tab"]);
        t.expect(&find::button(*name), matcher::focused());
    }
    t.press_keys(&["Tab"]);
    t.expect(&find::button("b0"), matcher::focused());
    t.finish();
}

/// A `Wrap` with `max_runs` and no `overflow_indicator` still keeps its hidden
/// children out of focus and stops their tickers from the frame after the
/// layout that hid them: Tab moves through the shown buttons only and wraps
/// back to the first.
#[test]
fn a_wrap_without_an_indicator_keeps_its_hidden_children_out_of_focus() {
    let one = NonZeroUsize::new(1).expect("a maximum of at least one run");
    let names = ["b0", "b1", "b2", "b3", "b4"];
    let ticking = Rc::new(RefCell::new(Vec::new()));
    let mut children = names
        .iter()
        .map(|name| {
            SizedBox::new(30.0, 20.0)
                .child(RawButton::new(Text::new(*name)).on_pressed(|_ctx| {}))
                .boxed()
        })
        .collect::<Vec<BoxedView>>();
    children.push(TickerReader(Rc::clone(&ticking)).boxed());
    let mut t = Tester::mount(
        Constrain::loose(Size::new(90.0, 80.0)).child(Wrap::new(children).max_runs(one)),
    );
    assert_eq!(
        *ticking.borrow(),
        [true, false],
        "tickers run before the first layout and stop once max_runs hides the child"
    );
    t.expect(&find::button("b3"), matcher::gone());

    for name in &names[..3] {
        t.press_keys(&["Tab"]);
        t.expect(&find::button(*name), matcher::focused());
    }
    t.press_keys(&["Tab"]);
    t.expect(&find::button("b0"), matcher::focused());
    t.finish();
}

/// An indicator the wrap hides because every child fits takes no focus
/// from the frame after that layout: Tab moves through the chips and back
/// to the first, never to the indicator's button. An indicator the wrap
/// shows runs its tickers from its first build on.
#[test]
fn a_wrap_keeps_an_indicator_out_of_focus_only_while_it_hides_it() {
    let one = NonZeroUsize::new(1).expect("a maximum of at least one run");
    let names = ["b0", "b1", "b2"];
    let children = names
        .iter()
        .map(|name| {
            SizedBox::new(30.0, 20.0)
                .child(RawButton::new(Text::new(*name)).on_pressed(|_ctx| {}))
                .boxed()
        })
        .collect::<Vec<BoxedView>>();
    let mut t = Tester::mount(
        Constrain::loose(WINDOW).child(Wrap::new(children).max_runs(one).overflow_indicator(
            |hidden| {
                SizedBox::new(10.0, 20.0).child(
                    RawButton::new(Text::new(format!("more {hidden}"))).on_pressed(|_ctx| {}),
                )
            },
        )),
    );
    t.expect(&find::button("more 0"), matcher::gone());
    for name in names {
        t.press_keys(&["Tab"]);
        t.expect(&find::button(name), matcher::focused());
    }
    t.press_keys(&["Tab"]);
    t.expect(&find::button("b0"), matcher::focused());
    t.finish();

    let ticking = Rc::new(RefCell::new(Vec::new()));
    let reader = Rc::clone(&ticking);
    let t = Tester::mount(
        Constrain::loose(WINDOW).child(
            Wrap::new(chips(SizedBox::new(30.0, 20.0).boxed(), 5, 30.0))
                .max_runs(one)
                .overflow_indicator(move |_hidden| TickerReader(Rc::clone(&reader))),
        ),
    );
    let history = ticking.borrow().clone();
    assert!(
        !history.is_empty() && history.iter().all(|&enabled| enabled),
        "a shown indicator's tickers run before and after the first layout: {history:?}"
    );
    t.finish();
}

/// A keyed chip that counts the states made for it.
#[derive(Clone, StatefulView)]
struct KeyedChip {
    #[view(key)]
    key: ValueKey<&'static str>,
    states: Rc<Cell<usize>>,
}

struct KeyedChipState;

impl StatefulView for KeyedChip {
    type State = KeyedChipState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        self.states.set(self.states.get() + 1);
        KeyedChipState
    }
}

impl ViewState<KeyedChip> for KeyedChipState {
    fn build(&self, _view: &KeyedChip, _ctx: &dyn BuildContext) -> impl IntoView {
        SizedBox::new(30.0, 20.0)
    }
}

/// A chip with a global key that counts the states made for it.
#[derive(Clone, StatefulView)]
struct GlobalChip {
    #[view(key)]
    key: GlobalKey<KeyedChipState>,
    states: Rc<Cell<usize>>,
}

impl StatefulView for GlobalChip {
    type State = KeyedChipState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        self.states.set(self.states.get() + 1);
        KeyedChipState
    }
}

impl ViewState<GlobalChip> for KeyedChipState {
    fn build(&self, _view: &GlobalChip, _ctx: &dyn BuildContext) -> impl IntoView {
        SizedBox::new(30.0, 20.0)
    }
}

/// A keyed child of a wrap with an indicator keeps its state when the
/// children are reordered: the wrapper that keeps a hidden child out of
/// focus is matched by the child's key, and a child with a global key keeps
/// that key to itself.
#[test]
fn a_wrap_keeps_the_state_of_a_keyed_child_when_it_moves() {
    let states = Rc::new(Cell::new(0));
    let global = GlobalKey::new();
    let children = |keys: [&'static str; 3], global_first: bool| {
        let mut children = keys
            .map(|key| {
                KeyedChip {
                    key: ValueKey::new(key),
                    states: Rc::clone(&states),
                }
                .boxed()
            })
            .to_vec();
        let global = GlobalChip {
            key: global.clone(),
            states: Rc::clone(&states),
        }
        .boxed();
        if global_first {
            children.insert(0, global);
        } else {
            children.push(global);
        }
        children
    };
    let built = Built::default();
    let mut t = Tester::mount(wrap(
        children(["a", "b", "c"], false),
        2,
        WINDOW.width,
        |_| 20.0,
        &built,
    ));
    assert_eq!(states.get(), 4, "premise");
    t.replace_root(wrap(
        children(["c", "a", "b"], true),
        2,
        WINDOW.width,
        |_| 20.0,
        &built,
    ));
    t.pump();
    assert_eq!(states.get(), 4, "each chip keeps its state");
    t.finish();
}

/// A rebuilt wrap hands its new maximum to its render object: one run
/// hides the buttons a second run showed, and no maximum shows them again.
#[test]
fn a_wrap_hands_its_maximum_to_its_layout() {
    let names = ["b0", "b1", "b2", "b3", "b4"];
    let wrap = |max_runs: Option<usize>| {
        let children = names
            .iter()
            .map(|name| {
                SizedBox::new(30.0, 20.0)
                    .child(RawButton::new(Text::new(*name)).on_pressed(|_ctx| {}))
                    .boxed()
            })
            .collect::<Vec<BoxedView>>();
        let wrap = Wrap::new(children);
        Constrain::loose(WINDOW).child(match max_runs.and_then(NonZeroUsize::new) {
            Some(max_runs) => wrap.max_runs(max_runs),
            None => wrap,
        })
    };
    let mut t = Tester::mount(wrap(Some(2)));
    t.expect(&find::button("b4"), matcher::exists());
    t.replace_root(wrap(Some(1)));
    t.pump();
    t.expect(&find::button("b2"), matcher::exists());
    t.expect(&find::button("b3"), matcher::gone());
    t.replace_root(wrap(None));
    t.pump();
    t.expect(&find::button("b4"), matcher::exists());
    t.finish();
}

/// A wrap that stopped, then never stopped and stops again builds its first frame by the split of the
/// layout before it, which showed every child: none of those that fit has its ticker stopped.
#[test]
fn a_wrap_that_stops_again_shows_every_child_that_fits_in_its_first_frame() {
    let runs = Rc::new(Cell::new(1));
    let rebuild = Rc::new(ValueNotifier::new(0_u32));
    let ticks = Rc::new(RefCell::new(Vec::new()));
    let view = {
        let (runs, ticks) = (Rc::clone(&runs), Rc::clone(&ticks));
        ValueListenableBuilder::new(
            Rc::clone(&rebuild) as Rc<dyn flui_foundation::ValueListenable<u32>>,
            move |_ctx, _value, _child| {
                let mut children = chips(SizedBox::new(30.0, 20.0).boxed(), 7, 30.0);
                children.push(TickerReader(Rc::clone(&ticks)).boxed());
                let wrap = Wrap::new(children);
                match NonZeroUsize::new(runs.get()) {
                    Some(runs) => wrap.max_runs(runs).boxed(),
                    None => wrap.boxed(),
                }
            },
        )
    };
    let mut t = Tester::mount(Constrain::loose(WINDOW).child(view));
    t.pump();
    assert_eq!(
        ticks.borrow().last(),
        Some(&false),
        "premise: the last child is hidden"
    );
    runs.set(0);
    rebuild.notify();
    t.pump();
    t.pump();
    ticks.borrow_mut().clear();
    runs.set(10);
    rebuild.notify();
    t.pump();
    assert_eq!(ticks.borrow().first(), Some(&true));
}
