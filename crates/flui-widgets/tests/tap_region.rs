//! `TapRegion` and `TapRegionScope` in a mounted window: where a press is inside a region,
//! which regions the window's frame shows and a modal route's scope hides, and a region that
//! takes the callbacks and the consume flag of its latest build (ADR-0424).
//!
//! The binding's classification, the events' order and every way a contact ends are pinned
//! without widgets in `flui-interaction`'s `tap_regions`; these scenarios hold what only the
//! widgets, the render tree and the navigator decide.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_interaction::pointer::{TapRegionEvent, TapRegionGroup, TapSide};
use flui_painting::Alignment;
use flui_painting::styling::Color;
use flui_protocol::geometry::LogicalPoint;
use flui_testing::scenario::gesture::tap_at;
use flui_testing::scenario::{Tester, find, matcher};
use flui_view::prelude::*;
use flui_view::{BoxedView, GlobalKey};
use flui_widgets::{
    Align, Center, ColoredBox, GestureDetector, IndexedStack, Offstage, PageHandle, PopupRoute,
    Positioned, Routable, Router, RouterHandle, Semantics, SizedBox, Stack, TapRegion, Text,
};

/// What the regions of a scenario heard, one line per event: its name, phase and side.
type Log = Rc<RefCell<Vec<String>>>;

/// `child` in a region named `name` that writes every event it hears to `log`.
fn logged(name: &'static str, log: &Log, child: impl IntoView) -> TapRegion {
    let log = Rc::clone(log);
    TapRegion::new(child).on_event(move |_ctx, event: &TapRegionEvent, side: TapSide| {
        log.borrow_mut()
            .push(format!("{name} {:?} {side:?}", event.phase));
    })
}

/// The three lines a tap gives a region named `name` on `side`.
fn tap_lines(name: &str, side: &str) -> Vec<String> {
    ["Down", "Up", "Tap"]
        .iter()
        .map(|phase| format!("{name} {phase} {side}"))
        .collect::<Vec<String>>()
}

/// What `log` holds, emptied.
fn drain(log: &Log) -> Vec<String> {
    std::mem::take(&mut *log.borrow_mut())
}

/// A 100-pixel square that takes its hits.
fn solid() -> SizedBox {
    SizedBox::new(100.0, 100.0).child(ColoredBox::new(Color::rgb(200, 200, 200)))
}

/// `child` with its top-left corner at (`left`, `top`).
fn at(left: f64, top: f64, child: impl IntoView) -> Positioned {
    Positioned::new(child).left(left).top(top)
}

/// A tap at (`x`, `y`).
fn tap(t: &mut Tester, x: f64, y: f64) {
    t.perform(&tap_at(LogicalPoint::new(x, y)));
}

/// A region is on the path wherever a press lands in its box: a press on a part its child
/// does not take is inside it, and outside a region beside it.
///
/// Fails if a region joins the path only through a child's hit, which leaves the empty part
/// outside.
#[test]
fn a_tap_on_an_empty_part_of_a_region_is_inside_it() {
    let log = Log::default();
    let mut t = Tester::mount(Stack::new((
        at(0.0, 0.0, logged("empty", &log, SizedBox::new(100.0, 100.0))),
        at(200.0, 0.0, logged("beside", &log, solid())),
    )));

    tap(&mut t, 50.0, 50.0);
    let lines = drain(&log);
    let inside = tap_lines("empty", "Inside");
    let outside = tap_lines("beside", "Outside");
    assert!(
        inside.iter().all(|line| lines.contains(line)),
        "the empty region heard the tap inside: {lines:?}"
    );
    assert!(
        outside.iter().all(|line| lines.contains(line)),
        "the region beside heard it outside: {lines:?}"
    );
    t.finish();
}

/// A box drawn over a region that takes the press keeps the region off the path: the region's
/// geometry is not consulted, so the press is outside it.
///
/// Fails if a region is classified by where it lies instead of by the hit path.
#[test]
fn a_tap_on_an_overlay_above_a_region_is_outside_it() {
    let log = Log::default();
    let mut t = Tester::mount(Stack::new((
        at(0.0, 0.0, logged("under", &log, solid())),
        at(0.0, 0.0, solid()),
    )));

    tap(&mut t, 50.0, 50.0);
    assert_eq!(drain(&log), tap_lines("under", "Outside"));
    t.finish();
}

/// A leaf that records the group of the nearest region above it at each build.
#[derive(Clone, StatelessView)]
struct GroupReader {
    seen: Rc<Cell<Option<TapRegionGroup>>>,
}

impl StatelessView for GroupReader {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        self.seen.set(TapRegion::maybe_group_of(ctx));
        solid()
    }
}

/// An opener region at the top left, whose child reads its group, a popup at (200, 0) in the
/// group the opener's child read, and a region with no group at (400, 0). The popup takes the
/// group in a second build of the same tree, so the opener keeps the state that minted it.
fn opener_and_popup(log: &Log) -> Tester {
    let seen = Rc::new(Cell::new(None));
    let tree = |group: Option<TapRegionGroup>| {
        let popup = logged("popup", log, solid());
        Stack::new((
            at(
                0.0,
                0.0,
                logged(
                    "opener",
                    log,
                    GroupReader {
                        seen: Rc::clone(&seen),
                    },
                ),
            ),
            at(
                200.0,
                0.0,
                match group {
                    Some(group) => popup.group(group),
                    None => popup,
                },
            ),
            at(400.0, 0.0, logged("apart", log, solid())),
        ))
    };
    let mut t = Tester::mount(tree(None));
    let group = seen
        .get()
        .expect("the opener's child read the opener's group");
    t.replace_root(tree(Some(group)));
    t
}

/// A popup built in the group its opener's subtree reads: a tap inside the popup is inside the
/// opener, and outside a region of no group.
///
/// Fails if `TapRegion::maybe_group_of` reads no group, or if a group member's presence on the
/// path does not make the press inside every member.
#[test]
fn a_tap_inside_a_popup_is_inside_its_opener() {
    let log = Log::default();
    let mut t = opener_and_popup(&log);

    tap(&mut t, 250.0, 50.0);
    let lines = drain(&log);
    for line in tap_lines("opener", "Inside")
        .iter()
        .chain(&tap_lines("popup", "Inside"))
        .chain(&tap_lines("apart", "Outside"))
    {
        assert!(lines.contains(line), "{line} in {lines:?}");
    }
    t.finish();
}

/// The converse: a press on the opener of an open popup is inside the popup.
///
/// Fails as the popup test does, from the other member.
#[test]
fn a_press_on_the_opener_of_an_open_menu_is_inside_the_menu() {
    let log = Log::default();
    let mut t = opener_and_popup(&log);

    tap(&mut t, 50.0, 50.0);
    let lines = drain(&log);
    for line in tap_lines("popup", "Inside")
        .iter()
        .chain(&tap_lines("opener", "Inside"))
    {
        assert!(lines.contains(line), "{line} in {lines:?}");
    }
    t.finish();
}

/// A region under an offstage parent is not on the frame, so it hears no tap outside it; the
/// same region shown hears it.
///
/// Fails if a region's liveness ignores whether the window shows it.
#[test]
fn a_region_under_an_offstage_parent_hears_no_outside_tap() {
    for (offstage, heard) in [(false, tap_lines("hidden", "Outside")), (true, Vec::new())] {
        let log = Log::default();
        let mut t = Tester::mount(Stack::new((
            at(
                0.0,
                0.0,
                Offstage::new()
                    .offstage(offstage)
                    .child(logged("hidden", &log, solid())),
            ),
            at(200.0, 0.0, solid()),
        )));
        tap(&mut t, 250.0, 50.0);
        assert_eq!(drain(&log), heard, "offstage {offstage}");
        t.finish();
    }
}

/// A region on the branch an `IndexedStack` does not show hears no tap outside it; the region
/// on the branch shown does.
///
/// Fails if a region's liveness ignores whether the window shows it.
#[test]
fn a_region_on_a_branch_that_is_not_shown_hears_no_outside_tap() {
    let log = Log::default();
    let mut t = Tester::mount(Stack::new((
        at(
            0.0,
            0.0,
            IndexedStack::new(vec![
                logged("shown", &log, solid()).into_view().boxed(),
                logged("branch", &log, solid()).into_view().boxed(),
            ])
            .index(Some(0)),
        ),
        at(200.0, 0.0, solid()),
    )));
    tap(&mut t, 250.0, 50.0);
    assert_eq!(drain(&log), tap_lines("shown", "Outside"));
    t.finish();
}

/// Holds its child under a global key, so the child moves with it when the holder changes
/// parents.
#[derive(Clone, StatefulView)]
struct Held {
    #[view(key)]
    key: GlobalKey<HeldState>,
    child: Rc<dyn Fn() -> BoxedView>,
}

struct HeldState;

impl StatefulView for Held {
    type State = HeldState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        HeldState
    }
}

impl ViewState<Held> for HeldState {
    fn build(&self, view: &Held, _ctx: &dyn BuildContext) -> impl IntoView {
        (view.child)()
    }
}

/// A region a global key moves to another parent is detached and attached again, and it is
/// live where it lands.
///
/// Fails if the region's render object publishes its id only once, so the detach of the move
/// leaves the region with no render object to ask about.
#[test]
fn a_region_attached_again_is_live_again() {
    let log = Log::default();
    let held = Held {
        key: GlobalKey::new(),
        child: {
            let log = Rc::clone(&log);
            Rc::new(move || logged("moved", &log, solid()).into_view().boxed())
        },
    };
    let view = |right: bool| {
        let (left, right) = if right {
            (SizedBox::shrink().boxed(), held.clone().boxed())
        } else {
            (held.clone().boxed(), SizedBox::shrink().boxed())
        };
        Stack::new((
            at(0.0, 0.0, Align::new(Alignment::TOP_LEFT).child(left)),
            at(150.0, 0.0, Align::new(Alignment::TOP_LEFT).child(right)),
            at(400.0, 0.0, solid()),
        ))
    };
    let mut t = Tester::mount(view(false));
    tap(&mut t, 450.0, 50.0);
    assert_eq!(
        drain(&log),
        tap_lines("moved", "Outside"),
        "before the move"
    );

    t.replace_root(view(true));
    tap(&mut t, 450.0, 50.0);
    assert_eq!(drain(&log), tap_lines("moved", "Outside"), "after the move");
    tap(&mut t, 200.0, 50.0);
    assert_eq!(
        drain(&log),
        tap_lines("moved", "Inside"),
        "inside where it landed"
    );
    t.finish();
}

/// A region rebuilt with another callback and the consume flag set runs the new callback, and
/// its outside tap no longer reaches the detector under the press.
///
/// Fails if the cell keeps the callbacks or the flag of the region's first build.
#[test]
fn a_rebuilt_region_uses_its_new_callback_and_consume_flag() {
    let first = Log::default();
    let second = Log::default();
    let taps = Rc::new(Cell::new(0_u32));
    let view = |log: &Log, consume: bool| {
        let taps = Rc::clone(&taps);
        Stack::new((
            at(
                0.0,
                0.0,
                logged("region", log, solid()).consume_outside(consume),
            ),
            at(
                200.0,
                0.0,
                GestureDetector::new()
                    .on_tap(move |_ctx| taps.set(taps.get() + 1))
                    .child(solid()),
            ),
        ))
    };
    let mut t = Tester::mount(view(&first, false));
    tap(&mut t, 250.0, 50.0);
    assert_eq!(drain(&first), tap_lines("region", "Outside"));
    assert_eq!(
        taps.get(),
        1,
        "a region that does not consume lets the tap act"
    );

    t.replace_root(view(&second, true));
    tap(&mut t, 250.0, 50.0);
    assert_eq!(
        drain(&first),
        Vec::<String>::new(),
        "the old callback is gone"
    );
    assert_eq!(drain(&second), tap_lines("region", "Outside"));
    assert_eq!(
        taps.get(),
        1,
        "the consuming region kept the tap from the detector"
    );
    t.finish();
}

/// The screens of the navigator scenarios.
#[derive(Routable, Clone, Debug, PartialEq)]
enum Screen {
    #[route("/")]
    Home,
    #[route("/next")]
    Next,
}

/// What the home page's builder resolved: its page and the router.
#[derive(Default)]
struct Handles {
    page: RefCell<Option<PageHandle>>,
    router: RefCell<Option<RouterHandle<Screen>>>,
}

/// A `Router` whose home page is a region named `page` at the top left, consuming when
/// `consume`, over a text; its other page is an opaque panel that fills the window. Around
/// the navigator, when `around`, a region named `around`.
fn navigator_app(log: &Log, handles: &Rc<Handles>, consume: bool, around: bool) -> BoxedView {
    let log_in = Rc::clone(log);
    let handles = Rc::clone(handles);
    let router = Router::new(Screen::Home, move |route: &Screen, ctx| match route {
        Screen::Home => {
            *handles.page.borrow_mut() = PageHandle::of(ctx);
            *handles.router.borrow_mut() = Router::<Screen>::of(ctx).ok();
            Stack::new((
                at(
                    0.0,
                    0.0,
                    logged("page", &log_in, solid()).consume_outside(consume),
                ),
                at(300.0, 250.0, Text::new("Home page")),
            ))
            .into_view()
            .boxed()
        }
        Screen::Next => ColoredBox::new(Color::rgb(30, 30, 30))
            .child(Center::new().child(Text::new("Next page")))
            .into_view()
            .boxed(),
    });
    if around {
        logged("around", log, router).into_view().boxed()
    } else {
        router.into_view().boxed()
    }
}

/// A dialog: a 200 by 100 panel in the middle of the 800 by 600 window, which counts its
/// taps, over a barrier.
fn dialog(taps: &Rc<Cell<u32>>) -> PopupRoute<u32> {
    let taps = Rc::clone(taps);
    PopupRoute::new(move |_ctx, _animation, _secondary| {
        let taps = Rc::clone(&taps);
        Center::new()
            .child(
                Semantics::new().container(true).label("Dialog body").child(
                    GestureDetector::new()
                        .on_tap(move |_ctx| taps.set(taps.get() + 1))
                        .child(
                            SizedBox::new(200.0, 100.0)
                                .child(ColoredBox::new(Color::rgb(90, 90, 90))),
                        ),
                ),
            )
            .into_view()
            .boxed()
    })
}

/// Push the dialog from the home page and let its entrance settle.
fn show_dialog(t: &mut Tester, handles: &Handles, taps: &Rc<Cell<u32>>) {
    let page = handles
        .page
        .borrow()
        .clone()
        .expect("the home page built on its route");
    let _result = page
        .push_popup(dialog(taps))
        .expect("the home page is mounted");
    t.wait_settled();
    t.expect(&find::text("Dialog body"), matcher::exists());
}

/// A press in a dialog, on its panel or on its barrier, reaches no region on the page beneath
/// it, one that consumes included, and the panel's detector still acts.
///
/// Fails if a modal route's content is not wrapped in a `TapRegionScope`, or if the scope does
/// not hide the regions drawn before it.
#[test]
fn a_tap_in_a_dialog_reaches_no_region_beneath_it() {
    for consume in [false, true] {
        let log = Log::default();
        let handles = Rc::new(Handles::default());
        let taps = Rc::new(Cell::new(0_u32));
        let mut t = Tester::mount(navigator_app(&log, &handles, consume, false));
        tap(&mut t, 400.0, 300.0);
        assert_eq!(
            drain(&log),
            tap_lines("page", "Outside"),
            "before the dialog, consume {consume}"
        );

        show_dialog(&mut t, &handles, &taps);
        tap(&mut t, 400.0, 300.0);
        assert_eq!(
            drain(&log),
            Vec::<String>::new(),
            "the panel, consume {consume}"
        );
        assert_eq!(
            taps.get(),
            1,
            "the panel's detector acted, consume {consume}"
        );
        tap(&mut t, 750.0, 550.0);
        assert_eq!(
            drain(&log),
            Vec::<String>::new(),
            "the barrier, consume {consume}"
        );
        t.finish();
    }
}

/// A region around the navigator hears a press on the page and one in a dialog over it: the
/// dialog's scope hides only what was drawn before it.
///
/// Fails if a scope hides a region it is drawn inside.
#[test]
fn a_region_above_the_navigator_hears_a_tap_on_every_route() {
    let log = Log::default();
    let handles = Rc::new(Handles::default());
    let taps = Rc::new(Cell::new(0_u32));
    let mut t = Tester::mount(navigator_app(&log, &handles, false, true));
    tap(&mut t, 400.0, 300.0);
    let lines = drain(&log);
    for line in tap_lines("around", "Inside") {
        assert!(lines.contains(&line), "the page: {line} in {lines:?}");
    }

    show_dialog(&mut t, &handles, &taps);
    tap(&mut t, 400.0, 300.0);
    assert_eq!(drain(&log), tap_lines("around", "Inside"), "the dialog");
    t.finish();
}

/// A region on a page another page covers hears no tap outside it.
///
/// Fails if a region the window no longer shows stays live.
#[test]
fn a_region_on_a_covered_page_hears_no_outside_tap() {
    let log = Log::default();
    let handles = Rc::new(Handles::default());
    let mut t = Tester::mount(navigator_app(&log, &handles, false, false));
    tap(&mut t, 400.0, 300.0);
    assert_eq!(drain(&log), tap_lines("page", "Outside"), "uncovered");

    handles
        .router
        .borrow()
        .clone()
        .expect("the home page resolved its router")
        .push(Screen::Next)
        .expect("the router is mounted");
    t.wait_settled();
    t.expect(&find::text("Next page"), matcher::exists());
    tap(&mut t, 400.0, 300.0);
    assert_eq!(drain(&log), Vec::<String>::new(), "covered");
    t.finish();
}

/// A region around a square that counts its outside taps in a signal of its state, and shows
/// the count.
#[derive(Clone, StatefulView)]
struct CountedOutside;

struct OutsideCount(Signal<u32>);

impl StatefulView for CountedOutside {
    type State = OutsideCount;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        OutsideCount(ctx.signal(0))
    }
}

impl ViewState<CountedOutside> for OutsideCount {
    fn build(&self, _view: &CountedOutside, ctx: &dyn BuildContext) -> impl IntoView {
        let count = self.0;
        Stack::new((
            at(
                0.0,
                0.0,
                TapRegion::new(solid())
                    .on_tap_outside(move |ctx, _event| count.update(ctx, |n| *n += 1)),
            ),
            at(0.0, 200.0, Text::new(format!("Outside {}", count.get(ctx)))),
        ))
    }
}

/// A region's callback receives an `EventContext`, so it writes its state's signal, and the
/// view rebuilds from it.
///
/// Fails if a callback runs outside a write, which refuses the signal's update.
#[test]
fn a_region_callback_writes_a_signal_through_its_context() {
    let mut t = Tester::mount(CountedOutside);
    t.expect(&find::text("Outside 0"), matcher::exists());
    tap(&mut t, 400.0, 50.0);
    t.expect(&find::text("Outside 1"), matcher::exists());
    t.finish();
}
