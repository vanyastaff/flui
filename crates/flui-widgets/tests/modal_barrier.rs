//! A dismissible modal route's barrier for assistive technology, through the
//! public route surface and the scenario tester, with no design package
//! mounted.
//!
//! # Scenarios
//!
//! A dismissible popup's barrier is one button, named by the localized
//! "Dismiss" ("Dismiss menu" behind a menu), read after the popup, whose
//! action pops the route with no value, as a tap on the barrier does. It is
//! published under the Android, iOS and macOS conventions only, as Flutter
//! 3.50.1's `ModalBarrier` publishes it; a barrier that is not dismissible, or
//! one an opaque page covers, offers nothing anywhere. A barrier pops only its
//! own route: once that route has popped and is leaving, or while a page
//! pushed over it enters, neither its tap nor its click pops another route.
//! A tap on a barrier that is not dismissible plays the system's alert, where
//! the system has one, and pops nothing.
//! A text selection's popup is presented by the same menu route as a context
//! menu, which names its barrier; the scenario tester cannot open that popup.

use std::cell::RefCell;
use std::rc::Rc;

use flui_foundation::TextDirection;
use flui_platform::capability::ProviderContext;
use flui_platform::sound::{SoundCapability, SystemSound, SystemSounds};
use flui_platform::testing::RecordedSounds;
use flui_platform::{TargetPlatform, Unsupported};
use flui_protocol::input::{GestureOptions, InputPath, InputPolicy};
use flui_protocol::tree::Node;
use flui_protocol::wire::{ActionName, Role};
use flui_testing::scenario::{TestWindow, Tester, WindowSpec, find, matcher};
use flui_view::BoxedView;
use flui_view::prelude::*;
use flui_widgets::{
    BoxedWidgetsLocalizations, Center, DefaultWidgetsLocalizations, LocalizationsDelegate,
    PageHandle, PageRoute, PopupRoute, Routable, RouteAnimation, RouteResult, Router, Semantics,
    SizedBox, Text, WidgetsLocalizations,
};

/// The one screen the app shows.
#[derive(Routable, Clone, Debug, PartialEq)]
enum Screen {
    #[route("/")]
    Home,
}

/// The home page's route, as its page builder resolved it.
type PageSlot = Rc<RefCell<Option<PageHandle>>>;

/// A `Router` whose one page is a text, with nothing above it: no theme, no
/// localizations, no design package.
fn app(slot: &PageSlot) -> impl View {
    let slot = Rc::clone(slot);
    Router::new(Screen::Home, move |_route: &Screen, ctx| {
        *slot.borrow_mut() = PageHandle::of(ctx);
        Center::new()
            .child(Text::new("Home page"))
            .into_view()
            .boxed()
    })
}

/// Mount the app in an 800 by 600 window following `platform`'s conventions.
fn mounted(platform: TargetPlatform) -> (Tester, PageHandle) {
    let slot = PageSlot::default();
    let t = Tester::mount_in(
        app(&slot),
        TestWindow::new(WindowSpec::new(800, 600).platform(platform)),
    );
    let page = slot
        .borrow()
        .clone()
        .expect("the home page built on its route");
    (t, page)
}

/// A popup whose content is a 200 by 100 panel in the middle of the window,
/// so most of the window is barrier.
fn popup() -> PopupRoute<u32> {
    PopupRoute::new(|_ctx, _animation, _secondary| {
        Center::new()
            .child(
                Semantics::new()
                    .container(true)
                    .label("Popup body")
                    .child(SizedBox::new(200.0, 100.0)),
            )
            .into_view()
            .boxed()
    })
}

/// Push `route` from the home page and let its entrance settle.
fn show(t: &mut Tester, page: &PageHandle, route: PopupRoute<u32>) -> RouteResult<u32> {
    let result = page.push_popup(route).expect("the home page is mounted");
    t.wait_settled();
    t.expect(&find::text("Popup body"), matcher::exists());
    result
}

/// Every node of the published tree, in reading order.
fn reading_order(t: &mut Tester) -> Vec<Node> {
    let tree = t.snapshot();
    tree.nodes.iter().map(|node| node.node().clone()).collect()
}

/// The nodes that offer `invoke`, by name.
fn invocable(t: &mut Tester) -> Vec<Option<String>> {
    reading_order(t)
        .into_iter()
        .filter(|node| node.actions.contains(&ActionName::Invoke))
        .map(|node| node.name)
        .collect::<Vec<Option<String>>>()
}

/// Options that take the semantics action, never a pointer, and skip the
/// pointer checks it does not need: the barrier's bounds are the window's,
/// and the popup sits over their centre.
fn semantic_only() -> GestureOptions {
    let mut options = GestureOptions::default();
    options.via = Some(InputPolicy::require(InputPath::Semantic));
    options.force = true;
    options
}

/// On Android a dismissible popup's barrier is one button named "Dismiss",
/// read after the popup, and its action pops the route with no value, as a
/// tap on the barrier does.
#[test]
fn a_dismissible_barrier_is_a_dismiss_button_whose_action_pops_the_route() {
    let (mut t, page) = mounted(TargetPlatform::Android);
    let result = show(&mut t, &page, popup().barrier_dismissible(true));

    let barrier = find::button("Dismiss");
    t.expect(&barrier, matcher::count(1));
    let node = t.read(&barrier);
    assert_eq!(node.role, Role::Button);
    assert!(
        node.actions.contains(&ActionName::Invoke),
        "the barrier offers its dismissal: {:?}",
        node.actions
    );
    assert_eq!(
        invocable(&mut t),
        [Some("Dismiss".to_owned())],
        "the barrier is the one control, and nothing above it took its click"
    );
    let names = reading_order(&mut t)
        .into_iter()
        .filter_map(|node| node.name)
        .collect::<Vec<String>>();
    let body = names.iter().position(|name| name == "Popup body");
    let dismiss = names.iter().position(|name| name == "Dismiss");
    assert!(
        matches!((body, dismiss), (Some(body), Some(dismiss)) if body < dismiss),
        "a screen reader reaches the popup before the barrier: {names:?}"
    );

    t.with(semantic_only()).tap(&barrier);
    t.wait_settled();
    t.expect(&find::text("Popup body"), matcher::gone());
    t.expect(&barrier, matcher::gone());
    assert!(page.is_current(), "the popup was popped");
    assert!(
        matches!(result.try_take(), Some(None)),
        "a dismissal pops with no value"
    );
    t.finish();
}

/// The barrier publishes under Android, iOS and macOS conventions; under the
/// others a screen-reader user closes a modal with Escape, and the barrier
/// offers nothing, its tap included.
#[test]
fn a_dismissible_barrier_publishes_only_where_screen_readers_dismiss_through_it() {
    for (platform, publishes) in [
        (TargetPlatform::Android, true),
        (TargetPlatform::iOS, true),
        (TargetPlatform::MacOS, true),
        (TargetPlatform::Windows, false),
        (TargetPlatform::Linux, false),
        (TargetPlatform::Fuchsia, false),
        (TargetPlatform::Unknown, false),
    ] {
        let (mut t, page) = mounted(platform);
        let _result = show(&mut t, &page, popup().barrier_dismissible(true));
        let expected: Vec<Option<String>> = if publishes {
            vec![Some("Dismiss".to_owned())]
        } else {
            Vec::new()
        };
        assert_eq!(invocable(&mut t), expected, "under {platform:?}");
        // The key the barrier names closes the popup.
        t.press_keys(&["Escape"]);
        t.settle();
        t.expect(&find::text("Popup body"), matcher::gone());
        t.finish();
    }
}

/// A barrier that is not dismissible offers no action and has no node.
#[test]
fn a_barrier_that_is_not_dismissible_offers_no_action() {
    let (mut t, page) = mounted(TargetPlatform::Android);
    let _result = show(&mut t, &page, popup());
    t.expect(&find::button("Dismiss"), matcher::gone());
    assert_eq!(invocable(&mut t), Vec::<Option<String>>::new());
    assert!(!page.is_current(), "the popup stays up");
    t.finish();
}

/// An opaque route's page covers its barrier, so a dismissible page route
/// publishes no barrier node.
#[test]
fn an_opaque_route_publishes_no_barrier() {
    use flui_widgets::__test_access::{Navigator, NavigatorHandle, SimpleRoute};

    let navigator = NavigatorHandle::new(flui_foundation::BuildPhase::default());
    navigator.seed_initial(SimpleRoute::<()>::new(|_ctx| {
        Text::new("Home page").into_view().boxed()
    }));
    let mut t = Tester::mount_in(
        Navigator::new(navigator.clone()),
        TestWindow::new(WindowSpec::new(800, 600).platform(TargetPlatform::Android)),
    );
    let _result = navigator.push(
        PageRoute::<u32>::new(|_ctx, _animation, _secondary| {
            Text::new("Full-screen dialog").into_view().boxed()
        })
        .barrier_dismissible(true),
    );
    t.wait_settled();
    t.expect(&find::text("Full-screen dialog"), matcher::exists());
    assert_eq!(invocable(&mut t), Vec::<Option<String>>::new());
    t.finish();
}

/// Open the context menu of the area named "Alice".
fn open_context_menu(t: &mut Tester) {
    t.with(forced()).long_press(&find::text("Alice"));
    t.wait_settled();
    t.expect(&find::text(ARCHIVE), matcher::exists());
}

/// A menu's barrier is named "Dismiss menu", as Flutter 3.50.1's `showMenu`
/// names it, and its action closes the menu. A text selection's popup is
/// presented by the same menu route.
#[test]
fn a_menu_barrier_is_named_dismiss_menu() {
    let (mut t, _page) = mounted_with(TargetPlatform::Android, |child| child);
    open_context_menu(&mut t);
    let barrier = find::button("Dismiss menu");
    t.expect(&barrier, matcher::count(1));
    t.with(semantic_only()).tap(&barrier);
    t.wait_settled();
    t.expect(&find::text(ARCHIVE), matcher::gone());
    t.finish();
}

/// Both barrier names are the locale's: a popup's and a menu's.
#[test]
fn the_barrier_names_follow_the_locale() {
    use flui_platform::Locale;
    use flui_widgets::{BoxedLocalizationsDelegate, Localizations};

    let (mut t, page) = mounted_with(TargetPlatform::Android, |child| {
        Localizations::new(
            Locale::try_new("de", None::<&str>).expect("valid German locale"),
            vec![BoxedLocalizationsDelegate::new(GermanDelegate)],
            child,
        )
        .into_view()
        .boxed()
    });
    let _result = show(&mut t, &page, popup().barrier_dismissible(true));
    let popup_barrier = find::button("Schließen");
    t.expect(&popup_barrier, matcher::count(1));
    t.with(semantic_only()).tap(&popup_barrier);
    t.wait_settled();
    t.expect(&find::text("Popup body"), matcher::gone());

    open_context_menu(&mut t);
    t.expect(&find::button("Menü schließen"), matcher::count(1));
    t.finish();
}

const ARCHIVE: &str = "Archive Alice";

#[derive(Clone, Copy, Debug)]
struct Archive;
impl flui_widgets::Intent for Archive {}

/// The home page with a context menu area named "Alice" above the text, the
/// app wrapped by `wrap`.
fn mounted_with(
    platform: TargetPlatform,
    wrap: impl FnOnce(BoxedView) -> BoxedView,
) -> (Tester, PageHandle) {
    use flui_widgets::{Column, ContextMenuArea, GestureCommand};

    let slot = PageSlot::default();
    let page_slot = Rc::clone(&slot);
    let router = Router::new(Screen::Home, move |_route: &Screen, ctx| {
        *page_slot.borrow_mut() = PageHandle::of(ctx);
        let area = ContextMenuArea::try_new(GestureCommand::new(ARCHIVE, Archive), [])
            .expect("one labelled command")
            .target("Alice")
            .child(
                Semantics::new()
                    .label("Alice")
                    .child(SizedBox::new(300.0, 50.0)),
            );
        Column::new((area,)).into_view().boxed()
    });
    let t = Tester::mount_in(
        wrap(router.into_view().boxed()),
        TestWindow::new(WindowSpec::new(800, 600).platform(platform)),
    );
    let page = slot
        .borrow()
        .clone()
        .expect("the home page built on its route");
    (t, page)
}

/// German barrier names, every other string the default's.
#[derive(Debug)]
struct German;

impl WidgetsLocalizations for German {
    fn text_direction(&self) -> TextDirection {
        TextDirection::Ltr
    }
    fn reorder_item_to_start(&self) -> &'static str {
        DefaultWidgetsLocalizations.reorder_item_to_start()
    }
    fn reorder_item_to_end(&self) -> &'static str {
        DefaultWidgetsLocalizations.reorder_item_to_end()
    }
    fn reorder_item_up(&self) -> &'static str {
        DefaultWidgetsLocalizations.reorder_item_up()
    }
    fn reorder_item_down(&self) -> &'static str {
        DefaultWidgetsLocalizations.reorder_item_down()
    }
    fn reorder_item_left(&self) -> &'static str {
        DefaultWidgetsLocalizations.reorder_item_left()
    }
    fn reorder_item_right(&self) -> &'static str {
        DefaultWidgetsLocalizations.reorder_item_right()
    }
    fn search_results_found(&self) -> &'static str {
        DefaultWidgetsLocalizations.search_results_found()
    }
    fn no_results_found(&self) -> &'static str {
        DefaultWidgetsLocalizations.no_results_found()
    }
    fn copy_button_label(&self) -> &'static str {
        DefaultWidgetsLocalizations.copy_button_label()
    }
    fn cut_button_label(&self) -> &'static str {
        DefaultWidgetsLocalizations.cut_button_label()
    }
    fn paste_button_label(&self) -> &'static str {
        DefaultWidgetsLocalizations.paste_button_label()
    }
    fn select_all_button_label(&self) -> &'static str {
        DefaultWidgetsLocalizations.select_all_button_label()
    }
    fn add_to_dictionary_button_label(&self) -> &'static str {
        DefaultWidgetsLocalizations.add_to_dictionary_button_label()
    }
    fn ignore_spelling_button_label(&self) -> &'static str {
        DefaultWidgetsLocalizations.ignore_spelling_button_label()
    }
    fn look_up_button_label(&self) -> &'static str {
        DefaultWidgetsLocalizations.look_up_button_label()
    }
    fn search_web_button_label(&self) -> &'static str {
        DefaultWidgetsLocalizations.search_web_button_label()
    }
    fn share_button_label(&self) -> &'static str {
        DefaultWidgetsLocalizations.share_button_label()
    }
    fn more_button_label(&self) -> &'static str {
        DefaultWidgetsLocalizations.more_button_label()
    }
    fn back_button_label(&self) -> &'static str {
        DefaultWidgetsLocalizations.back_button_label()
    }
    fn open_navigation_menu_label(&self) -> &'static str {
        DefaultWidgetsLocalizations.open_navigation_menu_label()
    }
    fn radio_button_unselected_label(&self) -> &'static str {
        DefaultWidgetsLocalizations.radio_button_unselected_label()
    }
    fn context_menu_button_label(&self, target: Option<&str>) -> String {
        DefaultWidgetsLocalizations.context_menu_button_label(target)
    }
    fn page_label(&self, page: usize, page_count: usize) -> String {
        DefaultWidgetsLocalizations.page_label(page, page_count)
    }
    fn scroll_position_label(&self) -> &'static str {
        DefaultWidgetsLocalizations.scroll_position_label()
    }
    fn autoplay_pause_label(&self) -> &'static str {
        DefaultWidgetsLocalizations.autoplay_pause_label()
    }
    fn autoplay_resume_label(&self) -> &'static str {
        DefaultWidgetsLocalizations.autoplay_resume_label()
    }
    fn minimize_window_label(&self) -> &'static str {
        DefaultWidgetsLocalizations.minimize_window_label()
    }
    fn maximize_window_label(&self) -> &'static str {
        DefaultWidgetsLocalizations.maximize_window_label()
    }
    fn restore_window_label(&self) -> &'static str {
        DefaultWidgetsLocalizations.restore_window_label()
    }
    fn close_window_label(&self) -> &'static str {
        DefaultWidgetsLocalizations.close_window_label()
    }
    fn delete_button_tooltip(&self) -> &'static str {
        DefaultWidgetsLocalizations.delete_button_tooltip()
    }
    fn modal_barrier_dismiss_label(&self) -> &'static str {
        "Schließen"
    }
    fn menu_dismiss_label(&self) -> &'static str {
        "Menü schließen"
    }
    fn menu_title(&self, menu: flui_widgets::StandardMenu) -> &'static str {
        flui_widgets::DefaultWidgetsLocalizations.menu_title(menu)
    }
    fn select_row_label(&self, row: usize) -> String {
        DefaultWidgetsLocalizations.select_row_label(row)
    }
    fn reorder_item_moved(&self, item: Option<&str>, position: usize, count: usize) -> String {
        DefaultWidgetsLocalizations.reorder_item_moved(item, position, count)
    }
}

#[derive(Debug)]
struct GermanDelegate;

impl LocalizationsDelegate for GermanDelegate {
    type Resources = BoxedWidgetsLocalizations;
    fn is_supported(&self, _locale: &flui_platform::Locale) -> bool {
        true
    }
    fn load(&self, _locale: &flui_platform::Locale) -> Self::Resources {
        BoxedWidgetsLocalizations::new(German)
    }
}

/// Options that skip the hit-test check: the long press lands on the area
/// around the labelled row, which is what the area listens to.
fn forced() -> GestureOptions {
    let mut options = GestureOptions::default();
    options.force = true;
    options
}

/// A touch tap at the window's corner: barrier on every popup here, the
/// popup's content sitting in the middle.
fn tap_the_corner(t: &mut Tester) {
    use flui_protocol::geometry::LogicalPoint;
    use flui_testing::scenario::gesture::tap_at;

    t.perform(&tap_at(LogicalPoint::new(10.0, 10.0)));
}

/// A pointer reaches a settled barrier: a touch tap at the window's corner
/// pops the popup, as the click of its node does.
#[test]
fn a_tap_on_a_settled_barrier_pops_its_popup() {
    let (mut t, page) = mounted(TargetPlatform::Android);
    let result = show(&mut t, &page, popup().barrier_dismissible(true));
    tap_the_corner(&mut t);
    t.wait_settled();
    t.expect(&find::text("Popup body"), matcher::gone());
    assert!(
        matches!(result.try_take(), Some(None)),
        "the tap popped the popup with no value"
    );
    t.finish();
}

/// A barrier whose route has popped answers nothing while the route leaves:
/// it offers no action, and a tap on it does not pop the popup under it.
#[test]
fn a_leaving_barrier_pops_nothing_more() {
    let (mut t, page) = mounted(TargetPlatform::Android);
    let under = page
        .push_popup(popup().barrier_dismissible(true))
        .expect("the home page is mounted");
    t.wait_settled();
    let top = page
        .push_popup(
            // Centred, so the barrier around it takes the corner's tap: a page
            // the stack expands over the window would take it instead.
            PopupRoute::<u32>::new(|_ctx, _animation, _secondary| {
                Center::new()
                    .child(Text::new("Top popup"))
                    .into_view()
                    .boxed()
            })
            .barrier_dismissible(true),
        )
        .expect("the home page is mounted");
    t.wait_settled();
    // The top popup hides the one under it from assistive technology, so its
    // barrier is the one node that offers an action.
    assert_eq!(invocable(&mut t), [Some("Dismiss".to_owned())]);
    tap_the_corner(&mut t);
    assert!(top.is_completed(), "the tap popped the top popup");
    // One frame into the exit, which a popup takes 300 ms over.
    t.pump();
    t.expect(&find::text("Top popup"), matcher::exists());
    assert_eq!(
        invocable(&mut t),
        Vec::<Option<String>>::new(),
        "the leaving barrier offers no action"
    );
    // The leaving barrier still covers the window and takes the tap.
    tap_the_corner(&mut t);
    t.expect(&find::text("Top popup"), matcher::exists());
    t.wait_settled();
    t.expect(&find::text("Top popup"), matcher::gone());
    t.expect(&find::text("Popup body"), matcher::exists());
    assert!(!under.is_completed(), "the popup under it stays");
    t.finish();
}

/// A barrier pops only its own route: while a page pushed over a popup
/// enters, the popup's barrier still publishes its node, and its click pops
/// neither the page nor the popup.
#[test]
fn a_covered_barrier_pops_nothing() {
    use flui_widgets::__test_access::{Navigator, NavigatorHandle, SimpleRoute};

    let navigator = NavigatorHandle::new(flui_foundation::BuildPhase::default());
    navigator.seed_initial(SimpleRoute::<()>::new(|_ctx| {
        Text::new("Home page").into_view().boxed()
    }));
    let mut t = Tester::mount_in(
        Navigator::new(navigator.clone()),
        TestWindow::new(WindowSpec::new(800, 600).platform(TargetPlatform::Android)),
    );
    let popup_result = navigator.push(popup().barrier_dismissible(true));
    t.wait_settled();
    let page_result = navigator.push(PageRoute::<u32>::new(|_ctx, _animation, _secondary| {
        Text::new("Next page").into_view().boxed()
    }));
    // One frame into the page's entrance.
    t.pump();
    let barrier = find::button("Dismiss");
    t.expect(&barrier, matcher::count(1));
    t.with(semantic_only()).tap(&barrier);
    t.wait_settled();
    t.expect(&find::text("Next page"), matcher::exists());
    assert!(!page_result.is_completed(), "the page stays");
    assert!(!popup_result.is_completed(), "the covered popup stays");
    t.finish();
}

/// A barrier builder wraps the barrier the popup built: the wrapper is shown,
/// the animation it is given is the route's (at its end once the entrance
/// settles), and the barrier inside keeps its "Dismiss" button and its tap,
/// which pops the popup with no value.
#[test]
fn a_barrier_builder_wraps_the_barrier_and_keeps_its_dismissal() {
    let (mut t, page) = mounted(TargetPlatform::Android);
    let given: Rc<RefCell<Option<RouteAnimation>>> = Rc::default();
    let record = Rc::clone(&given);
    let route =
        popup()
            .barrier_dismissible(true)
            .barrier_builder(move |_ctx, animation, barrier| {
                *record.borrow_mut() = Some(Rc::clone(animation));
                Semantics::new()
                    .container(true)
                    .label("Frosted")
                    .child(barrier)
                    .into_view()
                    .boxed()
            });
    let result = show(&mut t, &page, route);
    t.expect(&find::text("Frosted"), matcher::count(1));
    t.expect(&find::button("Dismiss"), matcher::count(1));
    let animation = given
        .borrow()
        .clone()
        .expect("the builder ran when the barrier was built");
    assert_eq!(animation.value(), 1.0, "the route's settled entrance");

    tap_the_corner(&mut t);
    t.wait_settled();
    t.expect(&find::text("Popup body"), matcher::gone());
    t.expect(&find::text("Frosted"), matcher::gone());
    assert_eq!(animation.value(), 0.0, "the route's finished exit");
    assert!(
        matches!(result.try_take(), Some(None)),
        "the wrapped barrier's tap popped the popup with no value"
    );
    t.finish();
}

/// A barrier builder that drops the barrier it is given drops its dismissal:
/// a tap where the barrier was leaves the popup up.
#[test]
fn a_barrier_builder_that_replaces_the_barrier_replaces_its_dismissal() {
    let (mut t, page) = mounted(TargetPlatform::Android);
    let route = popup()
        .barrier_dismissible(true)
        .barrier_builder(|_ctx, _animation, _barrier| SizedBox::expand().into_view().boxed());
    let result = show(&mut t, &page, route);
    t.expect(&find::button("Dismiss"), matcher::gone());

    tap_the_corner(&mut t);
    t.wait_settled();
    t.expect(&find::text("Popup body"), matcher::exists());
    assert!(result.try_take().is_none(), "the popup is still up");
    t.finish();
}

/// The builder stays with the route across rebuilds of its barrier: an
/// offstage popup's barrier lets pointers through without calling it, and
/// back onstage the barrier is built through it again.
#[test]
fn a_barrier_builder_is_kept_across_rebuilds_and_skipped_offstage() {
    use flui_widgets::__test_access::PageRouteProbe;
    use std::cell::Cell;

    let (mut t, page) = mounted(TargetPlatform::Android);
    let calls = Rc::new(Cell::new(0_u32));
    let count = Rc::clone(&calls);
    let route =
        popup()
            .barrier_dismissible(true)
            .barrier_builder(move |_ctx, _animation, barrier| {
                count.set(count.get() + 1);
                Semantics::new()
                    .container(true)
                    .label("Frosted")
                    .child(barrier)
                    .into_view()
                    .boxed()
            });
    let modal = route.modal_handle();
    let _result = show(&mut t, &page, route);
    t.expect(&find::text("Frosted"), matcher::count(1));
    let built = calls.get();
    assert!(built >= 1, "the barrier was built through the builder");

    modal.set_offstage(true);
    t.wait_settled();
    t.expect(&find::text("Frosted"), matcher::gone());
    assert_eq!(calls.get(), built, "an offstage barrier skips the builder");

    modal.set_offstage(false);
    t.wait_settled();
    t.expect(&find::text("Frosted"), matcher::count(1));
    assert!(
        calls.get() > built,
        "the rebuilt barrier went through the builder"
    );
    t.finish();
}

/// The app in a window whose system has `sounds`.
fn mounted_with_sounds(sounds: &RecordedSounds) -> (Tester, PageHandle) {
    mounted_around_with_sounds(sounds, |app| app)
}

/// [`mounted_with_sounds`], with what `around` puts around the app.
fn mounted_around_with_sounds(
    sounds: &RecordedSounds,
    around: impl FnOnce(BoxedView) -> BoxedView,
) -> (Tester, PageHandle) {
    let slot = PageSlot::default();
    let sounds = sounds.clone();
    let t = Tester::mount_in(
        around(app(&slot).boxed()),
        TestWindow::new(WindowSpec::new(800, 600)).capability::<SoundCapability>(
            move |_: &ProviderContext<'_>| Ok::<_, Unsupported>(SystemSounds::new(sounds.clone())),
        ),
    );
    let page = slot
        .borrow()
        .clone()
        .expect("the home page built on its route");
    (t, page)
}

/// A tap on the barrier of a popup the user has to answer plays the system's
/// alert, one for each tap, and the popup stays. A tap that dismisses a popup
/// plays nothing, nor does one on a page.
#[test]
fn a_tap_a_barrier_refuses_plays_the_systems_alert() {
    let sounds = RecordedSounds::default();
    let (mut t, page) = mounted_with_sounds(&sounds);
    // The page is an opaque route, whose barrier is no question to answer.
    tap_the_corner(&mut t);
    assert_eq!(sounds.take_played(), []);

    let _refusing = show(&mut t, &page, popup());
    for _ in 0..2 {
        tap_the_corner(&mut t);
        assert_eq!(sounds.take_played(), [SystemSound::Alert]);
        t.expect(&find::text("Popup body"), matcher::exists());
    }
    t.finish();

    let (mut t, page) = mounted_with_sounds(&sounds);
    let _dismissed = show(&mut t, &page, popup().barrier_dismissible(true));
    tap_the_corner(&mut t);
    t.wait_settled();
    t.expect(&find::text("Popup body"), matcher::gone());
    assert_eq!(sounds.take_played(), []);
    t.finish();
}

/// The tap a barrier refuses is no action assistive technology or an agent is
/// offered, where the system has an alert to answer it with.
#[test]
fn a_barrier_that_plays_the_alert_offers_no_action() {
    let sounds = RecordedSounds::default();
    // A click that no node of its own keeps goes to the region around it.
    let region = |app| {
        Semantics::new()
            .container(true)
            .label("Application")
            .child(app)
            .boxed()
    };
    let (mut t, page) = mounted_around_with_sounds(&sounds, region);
    let _refusing = show(&mut t, &page, popup());
    assert_eq!(invocable(&mut t), Vec::<Option<String>>::new());
    tap_the_corner(&mut t);
    assert_eq!(sounds.take_played(), [SystemSound::Alert]);
    t.finish();
}

/// A popup that was answered refuses nothing more: a tap on its barrier while
/// it leaves is silent.
#[test]
fn a_leaving_barrier_refuses_in_silence() {
    let sounds = RecordedSounds::default();
    let (mut t, page) = mounted_with_sounds(&sounds);
    let slot = PageSlot::default();
    let own = Rc::clone(&slot);
    let result = page
        .push_popup(PopupRoute::<u32>::new(
            move |ctx, _animation, _secondary| {
                *own.borrow_mut() = PageHandle::of(ctx);
                Center::new()
                    .child(Text::new("Popup body"))
                    .into_view()
                    .boxed()
            },
        ))
        .expect("the home page is mounted");
    t.wait_settled();
    let popup = slot.borrow().clone().expect("the popup built on its route");
    popup.maybe_pop();
    assert!(result.is_completed(), "the popup was answered");
    t.pump();
    t.expect(&find::text("Popup body"), matcher::exists());
    tap_the_corner(&mut t);
    assert_eq!(sounds.take_played(), []);
    t.finish();
}

/// Where no alert can be played, on a phone or in an application without the
/// system's sounds, a barrier hears no tap itself: a tap recognizer around the
/// navigator gets it, as it does the tap on a page.
#[test]
fn a_barrier_with_no_alert_to_play_leaves_the_tap_to_what_is_around_it() {
    let phone = RecordedSounds::only(&[SystemSound::Click]);
    for sounds in [Some(phone.clone()), None] {
        let slot = PageSlot::default();
        let heard = Rc::new(std::cell::Cell::new(0));
        let count = Rc::clone(&heard);
        let around = flui_widgets::GestureDetector::new()
            .on_tap(move |_ctx| count.set(count.get() + 1))
            .child(app(&slot));
        let window = TestWindow::new(WindowSpec::new(800, 600));
        let window = match sounds {
            Some(sounds) => window.capability::<SoundCapability>(move |_: &ProviderContext<'_>| {
                Ok::<_, Unsupported>(SystemSounds::new(sounds.clone()))
            }),
            None => window,
        };
        let mut t = Tester::mount_in(around, window);
        let page = slot
            .borrow()
            .clone()
            .expect("the home page built on its route");
        let _result = show(&mut t, &page, popup());
        tap_the_corner(&mut t);
        assert_eq!(heard.get(), 1);
        t.expect(&find::text("Popup body"), matcher::exists());
        t.finish();
    }
    assert_eq!(phone.take_played(), []);
}
