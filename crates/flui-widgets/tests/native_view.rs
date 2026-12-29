//! `NativeView`: a view of the system stands where the widget does, over the placeholder, for as
//! long as a frame can show it (ADR-0577).

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_foundation::geometry::{EdgeInsets, Matrix4, Point, Rect, Size};
use flui_foundation::{ChangeNotifier, Listenable, TextDirection};
use flui_interaction::focus::FocusNode;
use flui_painting::paint::{FilterLength, ImageFilter};
use flui_platform::native_view::{
    FocusSide, NativeViewError, NativeViewEvent, NativeViewPlacement, NativeViewSource, NotPlaced,
};
use flui_platform::{Unsupported, UnsupportedReason};
use flui_testing::host::NativeViewCall::{self, Dropped, Focused, Mounted, Resized};
use flui_testing::host::ScriptedNativeView;
use flui_testing::scenario::{TestWindow, Tester, WindowSpec, find};
use flui_widgets::prelude::*;
use flui_widgets::{
    AnimatedBuilder, ImageFiltered, IndexedStack, NativeView, SingleChildScrollView, TickerMode,
};

const WINDOW: Size = Size::new(200.0, 100.0);
/// The page's, on every side of the view.
const MARGIN: f64 = 10.0;
/// The view's own, inside it.
const PLACE: Size = Size::new(180.0, 80.0);

/// What the application is told, in order.
type Heard = Rc<RefCell<Vec<NativeViewEvent>>>;

/// A page that builds what `build` says, and builds it again when `changed` tells.
struct Page {
    t: Tester,
    view: ScriptedNativeView,
    heard: Heard,
    changed: Rc<ChangeNotifier>,
}

impl Page {
    /// A page of `build`, given the scripted view's widget, in a system that shows such views.
    fn open(build: impl Fn(NativeView) -> BoxedView + 'static) -> Self {
        let window = TestWindow::new(WindowSpec::new(200, 100)).native_views();
        Self::open_in(window, build)
    }

    fn open_in(window: TestWindow, build: impl Fn(NativeView) -> BoxedView + 'static) -> Self {
        let (view, heard) = (ScriptedNativeView::new(), Heard::default());
        let changed = Rc::new(ChangeNotifier::new());
        let (source, hears) = (view.source(), Rc::clone(&heard));
        let page = move || {
            let hears = Rc::clone(&hears);
            let shown = NativeView::new(source.clone())
                .placeholder(Text::new("Loading"))
                .on_event(move |_ctx, event| hears.borrow_mut().push(event));
            build(shown)
        };
        let app = AnimatedBuilder::new(Rc::clone(&changed) as Rc<dyn Listenable>, page);
        let app = Directionality::new(TextDirection::Ltr, app);
        let mut page = Self {
            t: Tester::mount_in(app, window),
            view,
            heard,
            changed,
        };
        page.settle();
        page
    }

    fn settle(&mut self) {
        for _ in 0..3 {
            self.t.pump();
        }
    }

    fn rebuild(&mut self) {
        self.changed.notify_listeners();
        self.settle();
    }

    /// The view has something to show, and what the window then shows of it.
    fn ready(&mut self) -> NativeViewPlacement {
        self.view.ready();
        self.settle();
        self.placed().expect("a frame shows the view")
    }

    fn placed(&mut self) -> Option<NativeViewPlacement> {
        let mut places = self.t.platform().native_views();
        assert!(places.len() <= 1, "one view: {places:?}");
        places.pop()
    }

    fn heard(&self) -> Vec<NativeViewEvent> {
        self.heard.take()
    }

    fn placeholders(&mut self) -> usize {
        self.t.find_all(&find::text("Loading").all()).len()
    }
}

fn inset(view: impl IntoView) -> BoxedView {
    Padding::new(EdgeInsets::all(MARGIN)).child(view).boxed()
}

fn moved(x: f64, y: f64) -> Matrix4 {
    Matrix4::translation(x, y, 0.0)
}

/// Its source is given the size the frame gave the widget, in that frame, and the view shows
/// where the widget is from the first frame after it is ready.
#[test]
fn a_view_is_made_at_its_size_and_shown_once_ready() {
    let mut page = Page::open(inset);
    assert_eq!(page.view.take_calls(), [Mounted(PLACE, 1.0)]);
    assert_eq!(page.placed(), None, "it has nothing to show yet");
    assert_eq!((page.placeholders(), page.heard()), (1, vec![]));

    let place = page.ready();
    assert_eq!(
        (place.size, place.transform),
        (PLACE, moved(MARGIN, MARGIN))
    );
    let whole = Rect::from_origin_size(Point::new(MARGIN, MARGIN), PLACE);
    assert_eq!(place.visible, whole);
    assert_eq!(
        page.heard(),
        [NativeViewEvent::Ready, NativeViewEvent::Placed]
    );
    page.t.finish();
}

/// It follows the page: a scroll moves it in the frame that scrolls, and a new size reaches the
/// view. A page that builds again keeps it.
#[test]
fn a_view_follows_its_widget() {
    let margin = Rc::new(Cell::new(MARGIN));
    let given = Rc::clone(&margin);
    let mut page = Page::open(move |view| {
        Padding::new(EdgeInsets::only_left(given.get()))
            .child(view)
            .boxed()
    });
    page.ready();
    let _ = page.view.take_calls();
    page.heard();

    page.rebuild();
    assert_eq!(page.view.take_calls(), [], "a rebuild is nothing to it");
    margin.set(30.0);
    page.rebuild();
    let size = Size::new(170.0, 100.0);
    let place = page.placed().expect("shown");
    assert_eq!((place.size, place.transform), (size, moved(30.0, 0.0)));
    assert_eq!(page.view.take_calls(), [Resized(size, 1.0)]);
    assert_eq!(page.heard(), [], "it was in every frame");
    page.t.finish();
}

/// A view on an axis nothing bounds takes what a browser gives a frame that names no size.
#[test]
fn a_view_in_a_scrolled_column_has_a_height() {
    let page = Page::open(|view| SingleChildScrollView::new().child(view).boxed());
    let size = Size::new(WINDOW.width, 150.0);
    assert_eq!(page.view.take_calls(), [Mounted(size, 1.0)]);
    page.t.finish();
}

/// On a system without such views the source is not asked, the application hears why, and the
/// placeholder is all there is.
#[test]
fn a_system_without_native_views_keeps_the_placeholder() {
    let window = TestWindow::new(WindowSpec::new(200, 100));
    let mut page = Page::open_in(window, inset);
    let heard = page.heard();
    let [NativeViewEvent::Gone(NativeViewError::Unsupported(why))] = &heard[..] else {
        panic!("{heard:?}");
    };
    assert_eq!(why.reason, UnsupportedReason::NotOnThisPlatform);
    assert_eq!(page.view.take_calls(), []);
    assert_eq!((page.placeholders(), page.placed()), (1, None));
    page.t.finish();
}

/// A view that went down is out of the next frame, and the application hears it once.
#[test]
fn a_view_that_goes_down_leaves_the_placeholder() {
    let mut page = Page::open(inset);
    page.ready();
    let _ = page.view.take_calls();
    page.heard();
    let error = NativeViewError::Platform("the page's process died".to_owned());
    page.view.failed(error.clone());
    page.settle();
    assert_eq!(page.placed(), None);
    assert_eq!(page.view.take_calls(), [Dropped]);
    assert_eq!(page.heard(), [NativeViewEvent::Gone(error)]);
    assert_eq!(page.placeholders(), 1);
    page.t.finish();
}

/// A source that makes no view says so the same way.
#[test]
fn a_source_that_makes_nothing_leaves_the_placeholder() {
    let heard = Heard::default();
    let hears = Rc::clone(&heard);
    let error = NativeViewError::Unsupported(Unsupported::new(UnsupportedReason::NotOnThisDevice));
    let refuses = error.clone();
    let source = NativeViewSource::new(move |_mounting| Err(refuses.clone()));
    let view = NativeView::new(source).on_event(move |_ctx, event| hears.borrow_mut().push(event));
    let window = TestWindow::new(WindowSpec::new(200, 100)).native_views();
    let mut t = Tester::mount_in(view, window);
    t.pump();
    t.pump();
    assert_eq!(heard.take(), [NativeViewEvent::Gone(error)]);
    t.finish();
}

/// The view goes with the widget, in the frame that leaves it out.
#[test]
fn a_view_goes_with_its_widget() {
    let is_shown = Rc::new(Cell::new(true));
    let given = Rc::clone(&is_shown);
    let mut page = Page::open(move |view| {
        if given.get() {
            inset(view)
        } else {
            SizedBox::shrink().boxed()
        }
    });
    page.ready();
    let _ = page.view.take_calls();
    page.heard();
    is_shown.set(false);
    page.rebuild();
    assert_eq!(page.view.take_calls(), [Dropped]);
    assert_eq!((page.placed(), page.heard()), (None, vec![]));
    page.t.finish();
}

/// A tab that was never in front has no size to make a view at, and one that went behind keeps
/// its page: the view is hidden and not made again.
#[test]
fn a_view_in_a_tab_behind_waits_and_is_kept() {
    let tab = Rc::new(Cell::new(1));
    let given = Rc::clone(&tab);
    let mut page = Page::open(move |view| {
        IndexedStack::new(vec![view.boxed(), SizedBox::expand().boxed()])
            .index(Some(given.get()))
            .boxed()
    });
    let _ = page.view.take_calls();
    tab.set(0);
    page.rebuild();
    page.ready();
    page.heard();
    tab.set(1);
    page.rebuild();
    assert_eq!(page.placed(), None);
    let hidden = NativeViewEvent::NotPlaced(NotPlaced::NotInTheFrame);
    assert_eq!(page.heard(), [hidden]);
    tab.set(0);
    page.rebuild();
    assert!(page.placed().is_some());
    assert_eq!(page.heard(), [NativeViewEvent::Placed]);
    assert_eq!(page.view.take_calls(), []);
    page.t.finish();
}

/// Under a blur no view of the system can be drawn: the placeholder is seen, moving again, and
/// stands still while the view covers it.
#[test]
fn a_placeholder_moves_only_while_it_is_seen() {
    let (is_blurred, is_moving) = (Rc::new(Cell::new(true)), Rc::new(Cell::new(false)));
    let (given, seen) = (Rc::clone(&is_blurred), Rc::clone(&is_moving));
    let mut page = Page::open(move |view| {
        let seen = Rc::clone(&seen);
        let moves = LayoutBuilder::new(move |ctx, _constraints| {
            seen.set(TickerMode::is_enabled(ctx));
            SizedBox::shrink()
        });
        let filter = ImageFilter::blur(FilterLength::new(4.0));
        ImageFiltered::new(filter)
            .enabled(given.get())
            .child(view.placeholder(moves))
            .boxed()
    });
    page.view.ready();
    page.settle();
    assert_eq!((page.placed(), is_moving.get()), (None, true));
    is_blurred.set(false);
    page.rebuild();
    assert!(page.placed().is_some());
    assert!(!is_moving.get(), "the view hides it");
    is_blurred.set(true);
    page.rebuild();
    assert_eq!((page.placed(), is_moving.get()), (None, true));
    page.t.finish();
}

/// A field on each side of the view, by the page's focus.
struct Stops {
    page: Page,
    before: Rc<FocusNode>,
    view: Rc<FocusNode>,
    after: Rc<FocusNode>,
}

impl Stops {
    fn open() -> Self {
        let node = FocusNode::new;
        let (before, view, after) = (node(), node(), node());
        let nodes = [&before, &view, &after].map(Rc::clone);
        let page = Page::open(move |shown| {
            let [before, view, after] = nodes.each_ref().map(Rc::clone);
            let field = |node| Focus::new(SizedBox::new(200.0, 10.0)).focus_node(node);
            Column::new(vec![
                field(before).boxed(),
                SizedBox::new(200.0, 50.0)
                    .child(shown.focus_node(view))
                    .boxed(),
                field(after).boxed(),
            ])
            .boxed()
        });
        Self {
            page,
            before,
            view,
            after,
        }
    }

    /// Who has the page's focus, and whether the view has the keyboard.
    fn now(&mut self) -> (&'static str, bool) {
        self.page.settle();
        let stops = [
            ("before", &self.before),
            ("view", &self.view),
            ("after", &self.after),
        ];
        let has = stops.iter().find(|(_, node)| node.has_primary_focus());
        (
            has.map_or("none", |(name, _)| *name),
            self.page.view.has_keyboard(),
        )
    }

    fn tab(&mut self) -> (&'static str, bool) {
        self.page.t.press_keys(&["Tab"]);
        self.now()
    }

    fn back_tab(&mut self) -> (&'static str, bool) {
        self.page.t.press_keys(&["Shift+Tab"]);
        self.now()
    }

    fn asked(&self) -> Vec<NativeViewCall> {
        self.page.view.take_calls()
    }
}

/// Tab enters the view from the side it comes from, and what leaves it goes on to its neighbour.
#[test]
fn tab_goes_through_a_view() {
    let mut stops = Stops::open();
    let _ = stops.before.request_focus();
    assert_eq!(stops.tab(), ("after", false), "the view shows nothing yet");
    stops.page.ready();
    stops.asked();

    let _ = stops.before.request_focus();
    assert_eq!(stops.tab(), ("view", true));
    assert_eq!(stops.asked(), [Focused(FocusSide::Start)]);
    // The system tells of the keyboard it was asked to move: no news.
    stops.page.view.focused();
    assert_eq!((stops.now(), stops.asked()), (("view", true), vec![]));
    stops.page.view.leaves(FocusSide::End);
    assert_eq!(stops.now(), ("after", false));

    assert_eq!(stops.back_tab(), ("view", true));
    assert_eq!(stops.asked(), [Focused(FocusSide::End)]);
    stops.page.view.leaves(FocusSide::Start);
    assert_eq!((stops.now(), stops.asked()), (("before", false), vec![]));
    stops.page.t.finish();
}

/// The page's focus and the keyboard are in one place, whoever moves either.
#[test]
fn the_page_s_focus_and_the_keyboard_stay_together() {
    let mut stops = Stops::open();
    stops.page.ready();
    let _ = stops.before.request_focus();
    stops.asked();

    stops.page.view.focused();
    assert_eq!(stops.now(), ("view", true), "a press on the view");
    assert_eq!(stops.asked(), [], "it has the keyboard already");
    let _ = stops.after.request_focus();
    assert_eq!(stops.now(), ("after", false), "the application's own word");

    let _ = stops.view.request_focus();
    assert_eq!(stops.now(), ("view", true));
    stops.page.view.failed(NativeViewError::Panicked);
    assert!(!stops.now().1, "a view that is gone keeps no keyboard");
    assert!(!stops.view.has_primary_focus());
    stops.page.t.finish();
}

/// With nothing else on the page, Tab goes round into the view again.
#[test]
fn a_view_alone_on_its_page_is_gone_round() {
    let view = FocusNode::new();
    let given = Rc::clone(&view);
    let mut page = Page::open(move |shown| shown.focus_node(Rc::clone(&given)).boxed());
    page.ready();
    let _ = page.view.take_calls();
    let _ = view.request_focus();
    for (side, comes_from) in [
        (FocusSide::End, FocusSide::Start),
        (FocusSide::Start, FocusSide::End),
    ] {
        page.settle();
        let _ = page.view.take_calls();
        page.view.leaves(side);
        page.settle();
        assert_eq!(page.view.take_calls(), [Focused(comes_from)]);
        assert!(page.view.has_keyboard() && view.has_primary_focus());
    }
    page.t.finish();
}

/// A field of the placeholder is the page's: the view gets nothing of its focus, and takes it off
/// the page as it covers the field.
#[test]
fn a_placeholder_keeps_the_keyboard_until_the_view_is_ready() {
    let field = FocusNode::new();
    let given = Rc::clone(&field);
    let mut page = Page::open(move |shown| {
        let field = Focus::new(Text::new("Loading")).focus_node(Rc::clone(&given));
        shown.placeholder(field).boxed()
    });
    let _ = field.request_focus();
    page.settle();
    assert!(field.has_primary_focus());
    let _ = page.view.take_calls();
    assert!(!page.view.has_keyboard());

    page.ready();
    assert_eq!(page.view.take_calls(), []);
    assert!(!field.has_primary_focus(), "it lies under the view");
    page.t.finish();
}

/// Under a blur the user sees the placeholder, and a press and the keyboard are its own: the view
/// gets them with the frame that shows it.
#[test]
fn what_the_user_sees_takes_the_press_and_the_keyboard() {
    let (is_blurred, taps) = (Rc::new(Cell::new(true)), Rc::new(Cell::new(0)));
    let (given, tapped) = (Rc::clone(&is_blurred), Rc::clone(&taps));
    let (retry, stop) = (FocusNode::new(), FocusNode::new());
    let nodes = [Rc::clone(&retry), Rc::clone(&stop)];
    let mut page = Page::open(move |shown| {
        let (tapped, [retry, stop]) = (Rc::clone(&tapped), nodes.each_ref().map(Rc::clone));
        let button = GestureDetector::new()
            .on_tap(move |_ctx| tapped.set(tapped.get() + 1))
            .child(Text::new("Retry"));
        let filter = ImageFilter::blur(FilterLength::new(4.0));
        ImageFiltered::new(filter)
            .enabled(given.get())
            .child(
                shown
                    .placeholder(Focus::new(button).focus_node(retry))
                    .focus_node(stop),
            )
            .boxed()
    });
    page.view.ready();
    page.settle();
    let _ = page.view.take_calls();
    page.t.tap(&find::text("Retry"));
    assert_eq!(taps.get(), 1);
    let _ = retry.request_focus();
    page.settle();
    assert!(retry.has_primary_focus(), "a stop as any other");

    let _ = stop.request_focus();
    page.settle();
    assert_eq!(page.view.take_calls(), [], "nobody would see what it types");
    assert!(!page.view.is_read(), "nor hear it read");
    is_blurred.set(false);
    page.rebuild();
    assert_eq!(page.view.take_calls(), [Focused(FocusSide::Start)]);
    let _ = page.t.try_tap(&find::text("Retry"));
    assert_eq!(taps.get(), 1, "the view lies over it");
    is_blurred.set(true);
    page.rebuild();
    assert!(!page.view.has_keyboard() && stop.has_primary_focus());
    page.t.finish();
}

/// A screen reader finds a view where the page's semantics have it: under what only takes the
/// presses, and neither under a dialog nor in what the page keeps from readers.
#[test]
fn a_view_is_read_where_the_semantics_have_it() {
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Around {
        Nothing,
        PressesTaken,
        Dialog,
        KeptFromReaders,
    }
    use Around::{Dialog, KeptFromReaders, Nothing, PressesTaken};

    let around = Rc::new(Cell::new(Nothing));
    let given = Rc::clone(&around);
    let mut page = Page::open(move |shown| {
        let around = given.get();
        let shown = ExcludeSemantics::new()
            .excluding(around == KeptFromReaders)
            .child(shown);
        let over = AbsorbPointer::new()
            .absorbing(matches!(around, PressesTaken | Dialog))
            .child(SizedBox::expand());
        let over = BlockSemantics::new().blocking(around == Dialog).child(over);
        Stack::new((shown, over)).boxed()
    });
    page.ready();
    for (now, is_read) in [
        (Nothing, true),
        (PressesTaken, true),
        (Dialog, false),
        (PressesTaken, true),
        (KeptFromReaders, false),
        (Nothing, true),
    ] {
        around.set(now);
        page.rebuild();
        // A look of the test's own has the page publish its semantics.
        let _ = page.placeholders();
        page.settle();
        assert_eq!(page.view.is_read(), is_read, "{now:?}");
        assert!(page.placed().is_some(), "in sight all the same");
    }
    page.t.finish();
}

/// A press beside the view takes the keyboard from it and the page's focus with it, so the next
/// word that brings it there is news again.
#[test]
fn a_view_the_user_left_by_a_press_is_entered_again() {
    let mut stops = Stops::open();
    stops.page.ready();
    stops.page.view.focused();
    assert_eq!(stops.now(), ("view", true));
    stops.page.view.unfocused();
    assert_eq!(stops.now(), ("none", false));
    stops.asked();
    let _ = stops.view.request_focus();
    assert_eq!(stops.now(), ("view", true));
    assert_eq!(stops.asked(), [Focused(FocusSide::Start)]);
    stops.page.t.finish();
}

/// A script of the page inside takes the focus before the user sees the page: the field that had
/// the keyboard keeps it, and the view is entered later as any other.
#[test]
fn a_view_that_takes_the_keyboard_unseen_gives_it_back() {
    let mut stops = Stops::open();
    let _ = stops.before.request_focus();
    stops.page.view.focused();
    assert_eq!(stops.now(), ("before", false));
    stops.page.ready();
    stops.asked();
    assert_eq!(stops.tab(), ("view", true));
    assert_eq!(stops.asked(), [Focused(FocusSide::Start)]);
    stops.page.t.finish();
}

/// A `Focus` given another node keeps the focus of neither, and the view gives the keyboard back
/// with it. The new node brings both.
#[test]
fn the_view_follows_the_focus_node_it_is_given_last() {
    let nodes = [FocusNode::new(), FocusNode::new()];
    let of_page = nodes.each_ref().map(Rc::clone);
    let is_second = Rc::new(Cell::new(false));
    let second = Rc::clone(&is_second);
    let mut page = Page::open(move |shown| {
        let node = &of_page[usize::from(second.get())];
        inset(shown.focus_node(Rc::clone(node)))
    });
    page.ready();
    let _ = nodes[0].request_focus();
    page.settle();
    assert!(page.view.has_keyboard());
    is_second.set(true);
    page.rebuild();
    page.settle();
    let has_focus = || nodes.each_ref().map(|node| node.has_primary_focus());
    assert_eq!((has_focus(), page.view.has_keyboard()), ([false; 2], false));
    let _ = nodes[1].request_focus();
    page.settle();
    assert_eq!(
        (has_focus(), page.view.has_keyboard()),
        ([false, true], true)
    );
    let _ = nodes[0].request_focus();
    page.settle();
    assert_eq!(
        (has_focus(), page.view.has_keyboard()),
        ([false, true], true),
        "the old one is of no view"
    );
    page.t.finish();
}
