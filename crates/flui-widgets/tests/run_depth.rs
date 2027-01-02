//! Runs inside runs (ADR-0443 §2): a `#[nest]` variant whose child has
//! `#[nest]` variants of its own.
//!
//! # Scenarios
//!
//! A deep link opens every shell on the way and the pages of each level. An
//! edit from any level keeps the shells its entry still shares with the one
//! below it, and starts new ones from the first level that differs. The
//! handle of a level edits that level's run and leaves the prefixes above it.
//! A Back takes one entry, and with it exactly the shells no entry is left
//! under. A popup covers the outermost shell. A shell at any level that
//! mounts no `Outlet` is reported once. A swipe over a shell asks the pages of
//! every level below it. An `Outlet` of a middle level may leave its shell and
//! come back: the edits made meanwhile show then, at every level below. A pop
//! asks the same of the heap one, two and three levels deep, and a push no more
//! than one of the same location in a Router with no nest.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::fmt;
use std::rc::Rc;
use std::str::FromStr;
use std::time::Duration;

use flui_foundation::testing::heap::{CountingAllocator, HeapCounts};
use flui_foundation::{Listenable, ValueListenable, ValueNotifier};
use flui_protocol::geometry::LogicalPoint;
use flui_testing::log_capture;
use flui_testing::scenario::gesture::{Gesture, Pointer};
use flui_testing::scenario::{TestWindow, Tester, WindowSpec};
use flui_widgets::__test_access::NavigatorHandle;
use flui_widgets::prelude::*;
use flui_widgets::{
    Nested, Outlet, PageHandle, PageTransitions, ParallaxPageTransition, PopScope, PopupRoute,
    Restore, RouteResult, RouterError, SizedBox, ValueListenableBuilder,
};

const FRAME: Duration = Duration::from_millis(50);

#[derive(Routable, Debug, Clone, PartialEq)]
enum AppRoute {
    #[route("/")]
    Home,
    #[nest("/shop/:shop")]
    Shop { shop: u32, route: Nested<ShopRoute> },
    #[nest("/sale/:sale")]
    Sale {
        sale: Hooked,
        route: Nested<ShopRoute>,
    },
}

#[derive(Routable, Debug, Clone, PartialEq)]
enum ShopRoute {
    #[route("/")]
    Front,
    #[route("/cart", returns = u32)]
    Cart,
    #[nest("/item/:item")]
    Item { item: u32, route: Nested<ItemRoute> },
    #[nest("/deal/:deal")]
    Deal {
        deal: Hooked,
        route: Nested<ItemRoute>,
    },
}

#[derive(Routable, Debug, Clone, PartialEq)]
enum ItemRoute {
    #[route("/")]
    Overview,
    #[route("/reviews")]
    Reviews,
    #[nest("/photos")]
    Photos(Nested<PhotoRoute>),
}

#[derive(Routable, Debug, Clone, PartialEq)]
enum PhotoRoute {
    #[route("/")]
    Grid,
    #[route("/:id", returns = i32)]
    Photo { id: u32 },
}

thread_local! {
    /// What each comparison and printing of a [`Hooked`] runs first, itself apart: a
    /// prefix that navigates.
    static HOOK: RefCell<Option<Rc<dyn Fn()>>> = const { RefCell::new(None) };
    /// Whether a comparison leaves [`HOOK`] to the printings.
    static PRINTED_ONLY: Cell<bool> = const { Cell::new(false) };
}

/// A prefix parameter that runs [`HOOK`] when it is compared or printed.
#[derive(Debug, Clone)]
struct Hooked(u32);

impl Hooked {
    fn run_hook() {
        if let Some(hook) = HOOK.take() {
            hook();
            HOOK.set(Some(hook));
        }
    }
}

impl PartialEq for Hooked {
    fn eq(&self, other: &Self) -> bool {
        if !PRINTED_ONLY.get() {
            Self::run_hook();
        }
        self.0 == other.0
    }
}

impl Eq for Hooked {}

impl FromStr for Hooked {
    type Err = std::num::ParseIntError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        text.parse().map(Self)
    }
}

impl fmt::Display for Hooked {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        Self::run_hook();
        write!(f, "{}", self.0)
    }
}

/// Run `edit` with `hook` run by each comparison and printing of a [`Hooked`].
fn hooked<T>(hook: impl Fn() + 'static, edit: impl FnOnce() -> T) -> T {
    HOOK.set(Some(Rc::new(hook)));
    let edited = edit();
    drop(HOOK.take());
    edited
}

/// Run `edit` with `hook` run by each printing of a [`Hooked`], which building its
/// page does, and by no comparison.
fn hooked_when_printed<T>(hook: impl Fn() + 'static, edit: impl FnOnce() -> T) -> T {
    PRINTED_ONLY.set(true);
    let edited = hooked(hook, edit);
    PRINTED_ONLY.set(false);
    edited
}

fn sale(route: ShopRoute) -> AppRoute {
    AppRoute::Sale {
        sale: Hooked(6),
        route: Nested::new(route),
    }
}

fn deal(route: ItemRoute) -> ShopRoute {
    ShopRoute::Deal {
        deal: Hooked(5),
        route: Nested::new(route),
    }
}

fn shop(shop: u32, route: ShopRoute) -> AppRoute {
    AppRoute::Shop {
        shop,
        route: Nested::new(route),
    }
}

fn item(item: u32, route: ItemRoute) -> ShopRoute {
    ShopRoute::Item {
        item,
        route: Nested::new(route),
    }
}

fn photos(route: PhotoRoute) -> ItemRoute {
    ItemRoute::Photos(Nested::new(route))
}

/// What the pages under test saw, each page by the name [`name`] gives it.
#[derive(Default)]
struct PageLog {
    app: RefCell<Option<RouterHandle<AppRoute>>>,
    shop: RefCell<Option<RouterHandle<ShopRoute>>>,
    item: RefCell<Option<RouterHandle<ItemRoute>>>,
    photos: RefCell<Option<RouterHandle<PhotoRoute>>>,
    /// Each page built under a name, in build order, with the navigator it
    /// is on. A page that is covered builds again, so the last one under a
    /// name need not be the one shown.
    pages: RefCell<BTreeMap<String, Vec<(PageHandle, NavigatorHandle)>>>,
    /// Whether each page could pop when it last built.
    buttons: RefCell<BTreeMap<String, bool>>,
    /// The route each shell of an item was built from, in build order.
    item_shells: RefCell<Vec<ShopRoute>>,
    /// The page whose scope refuses a Back.
    refuses: Cell<Option<&'static str>>,
    /// Whether each `Outlet` has transitions of its own, which take no swipe.
    own_transitions: Cell<bool>,
    /// Whether the shop's shell places its `Outlet` in a view it updates with
    /// an equal one, so building the shell again does not reach the `Outlet`.
    keeps_outlet: Cell<bool>,
    /// Whether the shell of an item mounts no `Outlet`, heard by the shell.
    no_item_outlet: ShellSetting,
}

/// A setting of a shell, which builds again when it is set.
struct ShellSetting {
    value: Cell<bool>,
    changed: Rc<ValueNotifier<()>>,
}

impl ShellSetting {
    fn set(&self, value: bool) {
        self.value.set(value);
        self.changed.notify();
    }
}

impl Default for ShellSetting {
    fn default() -> Self {
        Self {
            value: Cell::new(false),
            changed: Rc::new(ValueNotifier::new(())),
        }
    }
}

fn handle<R: Clone>(cell: &RefCell<Option<R>>) -> R {
    cell.borrow().clone().expect("the level was built")
}

impl PageLog {
    /// The page under `name` that is current, else the last one built.
    fn built(&self, name: &str) -> (PageHandle, NavigatorHandle) {
        let pages = self.pages.borrow();
        let built = pages
            .get(name)
            .unwrap_or_else(|| panic!("no page `{name}` was built"));
        let current = built.iter().rev().find(|(page, _)| page.is_current());
        current.or(built.last()).cloned().expect("a page")
    }

    fn page(&self, name: &str) -> PageHandle {
        self.built(name).0
    }

    /// How many pages the navigator that `name` is on holds.
    fn siblings(&self, name: &str) -> usize {
        self.built(name).1.route_ids().len()
    }

    /// The names of the pages on top at every level, each current.
    fn current(&self) -> Vec<String> {
        let pages = self.pages.borrow();
        let current = pages
            .iter()
            .filter(|(_, built)| built.iter().any(|(page, _)| page.is_current()));
        current.map(|(name, _)| name.clone()).collect()
    }

    fn paths(&self) -> Vec<String> {
        let app = handle(&self.app);
        app.stack()
            .iter()
            .map(|r| r.to_path().to_string())
            .collect()
    }

    fn saw(&self, name: &str, ctx: &dyn BuildContext) {
        let page = PageHandle::of(ctx).expect("a page of a Router");
        let navigator = NavigatorHandle::maybe_of(ctx).expect("a page is on a navigator");
        self.buttons
            .borrow_mut()
            .insert(name.to_owned(), page.can_pop());
        self.pages
            .borrow_mut()
            .entry(name.to_owned())
            .or_default()
            .push((page, navigator));
    }
}

/// `child` under a scope that refuses a Back while `PageLog::refuses` names it.
fn scoped(page_log: &PageLog, name: &str, child: BoxedView) -> BoxedView {
    PopScope::new(child)
        .can_pop(page_log.refuses.get() != Some(name))
        .boxed()
}

fn placed<C: Routable>(page_log: &PageLog, outlet: Outlet<C>) -> BoxedView {
    if page_log.own_transitions.get() {
        outlet
            .transitions(|_ctx, _animation, _secondary, child| child)
            .boxed()
    } else {
        outlet.boxed()
    }
}

fn square() -> BoxedView {
    SizedBox::new(10.0, 10.0).boxed()
}

fn shop_page(page_log: &Rc<PageLog>) -> BoxedView {
    let pages = Rc::clone(page_log);
    let outlet = Outlet::new(move |route: &ShopRoute, ctx: &dyn BuildContext| {
        *pages.shop.borrow_mut() = Router::<ShopRoute>::of(ctx).ok();
        match route {
            ShopRoute::Front => pages.saw("front", ctx),
            ShopRoute::Cart => pages.saw("cart", ctx),
            ShopRoute::Deal { .. } => {
                pages.saw("deal", ctx);
                return item_page(&pages);
            }
            ShopRoute::Item { item, .. } => {
                pages.saw(&format!("item {item}"), ctx);
                pages.item_shells.borrow_mut().push(route.clone());
                return item_shell(&pages);
            }
        }
        square()
    });
    let view = placed(page_log, outlet);
    if page_log.keeps_outlet.get() {
        Panel(view).boxed()
    } else {
        view
    }
}

/// The shell of an item, with its `Outlet` unless `PageLog::no_item_outlet`.
fn item_shell(page_log: &Rc<PageLog>) -> BoxedView {
    let pages = Rc::clone(page_log);
    let told = Rc::clone(&page_log.no_item_outlet.changed) as Rc<dyn ValueListenable<()>>;
    ValueListenableBuilder::new(told, move |_ctx, (), _child| {
        if pages.no_item_outlet.value.get() {
            square()
        } else {
            scoped(&pages, "item", item_page(&pages))
        }
    })
    .boxed()
}

/// A view that is equal to every other, so the build of the view around it
/// goes no further.
#[derive(Clone, StatelessView)]
struct Panel(BoxedView);

impl PartialEq for Panel {
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}

impl StatelessView for Panel {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        self.0.clone()
    }
}

fn item_page(page_log: &Rc<PageLog>) -> BoxedView {
    let pages = Rc::clone(page_log);
    let outlet = Outlet::new(move |route: &ItemRoute, ctx: &dyn BuildContext| {
        *pages.item.borrow_mut() = Router::<ItemRoute>::of(ctx).ok();
        match route {
            ItemRoute::Overview => {
                pages.saw("overview", ctx);
                return scoped(&pages, "overview", square());
            }
            ItemRoute::Reviews => pages.saw("reviews", ctx),
            ItemRoute::Photos(_) => {
                pages.saw("photos", ctx);
                return photos_page(&pages);
            }
        }
        square()
    });
    placed(page_log, outlet)
}

fn photos_page(page_log: &Rc<PageLog>) -> BoxedView {
    let pages = Rc::clone(page_log);
    let outlet = Outlet::new(move |route: &PhotoRoute, ctx: &dyn BuildContext| {
        *pages.photos.borrow_mut() = Router::<PhotoRoute>::of(ctx).ok();
        match route {
            PhotoRoute::Grid => pages.saw("grid", ctx),
            PhotoRoute::Photo { id } => pages.saw(&format!("photo {id}"), ctx),
        }
        square()
    });
    placed(page_log, outlet)
}

fn router(stack: Vec<AppRoute>, page_log: &Rc<PageLog>) -> Router<AppRoute> {
    let pages = Rc::clone(page_log);
    Router::new(
        AppRoute::Home,
        move |route: &AppRoute, ctx: &dyn BuildContext| {
            *pages.app.borrow_mut() = Router::<AppRoute>::of(ctx).ok();
            match route {
                AppRoute::Home => {
                    pages.saw("home", ctx);
                    square()
                }
                AppRoute::Sale { .. } => {
                    pages.saw("sale", ctx);
                    shop_page(&pages)
                }
                AppRoute::Shop { shop, .. } => {
                    pages.saw(&format!("shop {shop}"), ctx);
                    shop_page(&pages)
                }
            }
        },
    )
    .restore(Restore::new(stack))
}

/// The app under test in its one window.
struct App {
    t: Tester,
    page_log: Rc<PageLog>,
}

impl App {
    fn open(stack: Vec<AppRoute>) -> Self {
        Self::open_seen(stack, Rc::new(PageLog::default()))
    }

    fn open_seen(stack: Vec<AppRoute>, page_log: Rc<PageLog>) -> Self {
        let window = TestWindow::new(WindowSpec::new(200, 200));
        let t = Tester::mount_in(router(stack, &page_log), window);
        let mut app = Self { t, page_log };
        app.settle();
        app
    }

    fn settle(&mut self) {
        for _ in 0..10 {
            self.t.pump_for(FRAME);
        }
    }

    /// Mount the `Outlet` of an item's shell, or take it off, the shell staying.
    fn show_item_outlet(&mut self, shown: bool) {
        self.page_log.no_item_outlet.set(!shown);
        self.settle();
    }

    fn back(&mut self) -> bool {
        let handled = self.t.platform().system_back();
        self.settle();
        handled
    }

    fn current(&self) -> Vec<String> {
        self.page_log.current()
    }
}

/// Home, the front of shop 1, its item 7, and that item's photos.
fn deep() -> Vec<AppRoute> {
    vec![
        AppRoute::Home,
        shop(1, ShopRoute::Front),
        shop(1, item(7, ItemRoute::Overview)),
        shop(1, item(7, photos(PhotoRoute::Grid))),
        shop(1, item(7, photos(PhotoRoute::Photo { id: 3 }))),
    ]
}

#[test]
fn a_deep_stack_shows_one_shell_for_each_run_and_each_entry_in_the_innermost_outlet() {
    let page_log = Rc::new(PageLog::default());
    let window = TestWindow::new(WindowSpec::new(200, 200));
    // One frame: the window has no agent, which would take a second.
    let t = Tester::mount_unobserved(router(deep(), &page_log), window);
    assert_eq!(
        page_log.current(),
        ["item 7", "photo 3", "photos", "shop 1"]
    );
    assert_eq!(page_log.siblings("shop 1"), 2, "Home and the shop's shell");
    assert_eq!(
        page_log.siblings("item 7"),
        2,
        "the front and the item's shell"
    );
    assert_eq!(
        page_log.siblings("photos"),
        2,
        "the overview and the photos' shell"
    );
    assert_eq!(page_log.siblings("photo 3"), 2, "the grid and the photo");
    t.finish();
}

/// A way to go back that takes one entry.
type Back = fn(&mut App) -> bool;

#[test]
fn a_back_takes_one_entry_and_the_shells_left_with_none() {
    let ways: [(&str, Back); 3] = [
        ("a system Back", App::back),
        ("the Router pops", |app| {
            let popped = handle(&app.page_log.app).pop();
            app.settle();
            popped == Ok(true)
        }),
        ("the outermost shell pops", |app| {
            let popped = app.page_log.page("shop 1").pop();
            app.settle();
            popped == Ok(true)
        }),
    ];
    let shown: [&[&str]; 4] = [
        &["grid", "item 7", "photos", "shop 1"],
        &["item 7", "overview", "shop 1"],
        &["front", "shop 1"],
        &["home"],
    ];
    for (name, back) in ways {
        let mut app = App::open(deep());
        let shells = ["shop 1", "item 7", "photos"].map(|name| app.page_log.page(name));
        for (taken, shown) in shown.iter().enumerate() {
            assert!(back(&mut app), "{name}, entry {taken}");
            assert_eq!(app.current(), *shown, "{name}, entry {taken}");
            assert_eq!(
                handle(&app.page_log.app).stack(),
                deep()[..4 - taken],
                "{name}"
            );
            // A shell an entry is left under is the page it was.
            for (shell, page) in ["shop 1", "item 7", "photos"].iter().zip(&shells) {
                if shown.contains(shell) {
                    assert_eq!(app.page_log.page(shell), *page, "{name}: {shell}");
                }
            }
        }
        assert!(!app.back(), "{name}: nothing is left to go back to");
    }
}

#[test]
fn a_push_from_each_level_keeps_the_shells_it_shares() {
    let mut app = App::open(deep());
    let shells = ["shop 1", "item 7", "photos"].map(|name| app.page_log.page(name));
    let photos = handle(&app.page_log.photos);
    assert_eq!(photos.push(PhotoRoute::Photo { id: 4 }), Ok(()));
    app.settle();
    assert_eq!(app.current(), ["item 7", "photo 4", "photos", "shop 1"]);
    assert_eq!(app.page_log.siblings("photo 4"), 3);

    // The item's level: the photos' run is covered, and refuses edits.
    let item_level = handle(&app.page_log.item);
    assert_eq!(item_level.push(ItemRoute::Reviews), Ok(()));
    app.settle();
    assert_eq!(app.current(), ["item 7", "reviews", "shop 1"]);
    assert_eq!(
        app.page_log.siblings("reviews"),
        3,
        "overview, photos, reviews"
    );
    assert_eq!(photos.push(PhotoRoute::Grid), Err(RouterError::NotCurrent));

    // The shop's level: another item is another run, with a shell of its own.
    let shop_level = handle(&app.page_log.shop);
    assert_eq!(shop_level.push(item(8, ItemRoute::Overview)), Ok(()));
    app.settle();
    assert_eq!(app.current(), ["item 8", "overview", "shop 1"]);
    assert_eq!(app.page_log.siblings("item 8"), 3, "front, item 7, item 8");
    assert_eq!(app.page_log.siblings("overview"), 1);
    assert_eq!(
        item_level.push(ItemRoute::Reviews),
        Err(RouterError::NotCurrent)
    );

    assert_eq!(
        app.page_log.paths(),
        [
            "/",
            "/shop/1",
            "/shop/1/item/7",
            "/shop/1/item/7/photos",
            "/shop/1/item/7/photos/3",
            "/shop/1/item/7/photos/4",
            "/shop/1/item/7/reviews",
            "/shop/1/item/8",
        ]
    );
    for (name, page) in ["shop 1", "item 7", "photos"].iter().zip(shells) {
        assert_eq!(app.page_log.page(name), page, "{name} stays");
    }
}

#[test]
fn the_same_child_under_another_prefix_is_another_run_at_every_level() {
    let mut app = App::open(vec![shop(1, item(7, ItemRoute::Overview))]);
    let first = app.page_log.page("item 7");
    let router = handle(&app.page_log.app);
    assert_eq!(router.push(shop(2, item(7, ItemRoute::Reviews))), Ok(()));
    app.settle();
    assert_eq!(app.current(), ["item 7", "reviews", "shop 2"]);
    assert_ne!(
        app.page_log.page("item 7"),
        first,
        "the item of the other shop"
    );
    assert_eq!(app.page_log.siblings("shop 2"), 2);
    assert_eq!(app.page_log.siblings("item 7"), 1);
    assert!(app.back());
    assert_eq!(app.page_log.paths(), ["/shop/1/item/7"]);
    assert!(first.is_current());
}

#[test]
fn a_levels_handle_reads_and_edits_its_run_alone() {
    let mut app = App::open(deep());
    let (shop_level, item_level) = (handle(&app.page_log.shop), handle(&app.page_log.item));
    assert_eq!(
        item_level.stack(),
        [
            ItemRoute::Overview,
            photos(PhotoRoute::Grid),
            photos(PhotoRoute::Photo { id: 3 }),
        ]
    );
    assert_eq!(shop_level.stack().len(), 4);
    assert_eq!(
        shop_level.location().expect("an entry").to_string(),
        "/item/7/photos/3"
    );

    // A replacement at the item's level ends the photos' top page alone.
    assert_eq!(item_level.replace(ItemRoute::Reviews), Ok(()));
    app.settle();
    assert_eq!(app.current(), ["item 7", "reviews", "shop 1"]);
    assert_eq!(app.page_log.siblings("reviews"), 3);

    // A `go` there puts the run where the location says, under the shop and
    // the item it is in.
    assert_eq!(item_level.go("/photos/9"), Ok(()));
    app.settle();
    assert_eq!(app.current(), ["item 7", "photo 9", "photos", "shop 1"]);
    let below: Vec<_> = app.page_log.paths().drain(..2).collect();
    assert_eq!(below, ["/", "/shop/1"], "the entries below the run stay");
    assert_eq!(
        app.page_log.paths().last().map(String::as_str),
        Some("/shop/1/item/7/photos/9")
    );

    // And one at the shop's level takes the item's shell with its entries.
    assert_eq!(shop_level.go("/cart"), Ok(()));
    app.settle();
    assert_eq!(app.current(), ["cart", "shop 1"]);
    assert_eq!(
        item_level.push(ItemRoute::Reviews),
        Err(RouterError::Disposed)
    );
    assert_eq!(
        app.page_log.paths().last().map(String::as_str),
        Some("/shop/1/cart")
    );
}

#[test]
fn a_page_of_an_inner_level_pops_its_own_entry() {
    let mut app = App::open(deep());
    assert!(app.page_log.page("photo 3").can_pop());
    assert_eq!(app.page_log.page("photo 3").pop(), Ok(true));
    app.settle();
    assert_eq!(
        handle(&app.page_log.photos).push(PhotoRoute::Photo { id: 4 }),
        Ok(())
    );
    app.settle();
    // A shell in between pops the top entry, and stays.
    assert_eq!(app.page_log.page("item 7").pop(), Ok(true));
    app.settle();
    assert_eq!(handle(&app.page_log.app).stack(), deep()[..4]);
    // The bottom page of the photos takes their shell, and that alone.
    assert_eq!(app.page_log.page("grid").pop(), Ok(true));
    app.settle();
    assert_eq!(app.current(), ["item 7", "overview", "shop 1"]);
    assert_eq!(handle(&app.page_log.app).stack(), deep()[..3]);
}

#[test]
fn a_popup_of_an_inner_level_covers_the_outermost_shell() {
    let mut app = App::open(deep());
    let page = app.page_log.page("photo 3");
    let popup = PopupRoute::<()>::new(|_ctx, _animation, _secondary| square());
    let _result = page.push_popup(popup).expect("the page is shown");
    app.settle();
    assert_eq!(
        app.page_log.siblings("shop 1"),
        3,
        "Home, the shell and the popup"
    );
    assert_eq!(app.current(), Vec::<String>::new(), "every page is covered");
    assert!(app.back(), "the popup goes first");
    assert_eq!(handle(&app.page_log.app).stack(), deep());
    assert_eq!(app.current(), ["item 7", "photo 3", "photos", "shop 1"]);
}

#[test]
fn an_inner_shell_that_mounts_no_outlet_is_reported_once_and_goes_back() {
    let page_log = Rc::new(PageLog::default());
    page_log.no_item_outlet.set(true);
    let (mut app, log) = log_capture::capture(|| App::open_seen(deep(), page_log));
    assert_eq!(log.count_containing("mounted no `Outlet<"), 1, "{log}");
    assert_eq!(log.count_containing("run of `Item` mounted"), 1, "{log}");
    assert_eq!(app.current(), ["item 7", "shop 1"]);
    // Its entries go one at a time, though no page shows them.
    for left in (1..=4).rev() {
        assert!(app.back(), "{left} entries stay");
        assert_eq!(handle(&app.page_log.app).stack(), deep()[..left]);
    }
    assert_eq!(app.current(), ["home"]);
}

#[test]
fn an_inner_shell_is_built_again_from_the_entry_that_becomes_its_runs_bottom_one() {
    let mut app = App::open(deep()[..3].to_vec());
    let shell = app.page_log.page("item 7");
    assert_eq!(
        handle(&app.page_log.item).replace(ItemRoute::Reviews),
        Ok(())
    );
    app.settle();
    assert_eq!(app.current(), ["item 7", "reviews", "shop 1"]);
    assert_eq!(app.page_log.page("item 7"), shell, "the shell stays");
    assert_eq!(
        app.page_log.item_shells.borrow().last(),
        Some(&item(7, ItemRoute::Reviews))
    );
}

#[test]
fn the_back_button_of_every_shell_of_the_first_entry_follows_its_entries() {
    for keeps_outlet in [false, true] {
        let page_log = Rc::new(PageLog::default());
        page_log.keeps_outlet.set(keeps_outlet);
        let mut app = App::open_seen(vec![shop(1, item(7, ItemRoute::Overview))], page_log);
        let buttons = |app: &App| {
            let buttons = app.page_log.buttons.borrow();
            ["shop 1", "item 7"].map(|name| buttons[name])
        };
        assert_eq!(buttons(&app), [false, false], "nothing to go back to");
        assert_eq!(handle(&app.page_log.item).push(ItemRoute::Reviews), Ok(()));
        app.settle();
        assert_eq!(buttons(&app), [true, true], "the item goes back");
        assert!(app.back());
        assert_eq!(buttons(&app), [false, false]);
        assert_eq!(handle(&app.page_log.shop).push(ShopRoute::Cart), Ok(()));
        app.settle();
        assert_eq!(buttons(&app), [true, false], "the shop alone goes back");
        assert!(app.back());
        assert_eq!(buttons(&app), [false, false]);
        assert!(!app.back());
    }
}

#[test]
fn a_swipe_over_the_outermost_shell_asks_every_level_below_it() {
    let home_and = |routes: &[ItemRoute]| {
        let items = routes.iter().map(|route| shop(1, item(7, route.clone())));
        [AppRoute::Home]
            .into_iter()
            .chain(items)
            .collect::<Vec<_>>()
    };
    let one = home_and(&[ItemRoute::Overview]);
    let two = home_and(&[ItemRoute::Overview, ItemRoute::Reviews]);
    for (stack, refuses, left) in [
        (&one, None, &vec![AppRoute::Home]),
        (&one, Some("overview"), &one),
        (&one, Some("item"), &one),
        // The shell waits for the last entry under it.
        (&two, None, &two),
    ] {
        let page_log = Rc::new(PageLog::default());
        page_log.own_transitions.set(true);
        page_log.refuses.set(refuses);
        let app = PageTransitions::new(router(stack.clone(), &page_log))
            .page(Rc::new(ParallaxPageTransition::new()));
        let mut t = Tester::mount(app);
        let settle = |t: &mut Tester| {
            for _ in 0..20 {
                t.pump_for(FRAME);
            }
        };
        settle(&mut t);
        let swipe = Gesture::new()
            .pointer(
                Pointer::touch(LogicalPoint::new(4.0, 200.0))
                    .down()
                    .move_to(LogicalPoint::new(700.0, 200.0), Duration::from_millis(200))
                    .up(),
            )
            .build();
        t.perform(&swipe);
        settle(&mut t);
        assert_eq!(handle(&page_log.app).stack(), *left, "refuses: {refuses:?}");
    }
}

/// A popup on the navigator the page `on` is on, as a menu is.
fn menu(app: &mut App, on: &str) -> RouteResult<()> {
    let popup = PopupRoute::new(|_ctx, _animation, _secondary| square());
    let menu = app.page_log.built(on).1.push(popup);
    app.settle();
    menu
}

#[test]
fn a_popup_of_a_middle_level_goes_before_the_entry_below_it() {
    let ways: [(&str, Back); 5] = [
        ("a system Back", App::back),
        ("the Router pops", |app| {
            handle(&app.page_log.app).pop() == Ok(true)
        }),
        ("the innermost level pops", |app| {
            handle(&app.page_log.photos).pop() == Ok(true)
        }),
        ("the outermost shell pops", |app| {
            app.page_log.page("shop 1").pop() == Ok(true)
        }),
        ("its back button", |app| {
            app.page_log.page("shop 1").maybe_pop()
        }),
    ];
    for (name, back) in ways {
        for on in ["photos", "item 7"] {
            let mut app = App::open(deep());
            let menu = menu(&mut app, on);
            assert!(back(&mut app), "{name}, above {on}");
            app.settle();
            assert!(
                menu.try_take().is_some(),
                "{name}, above {on}: the popup goes"
            );
            assert_eq!(
                handle(&app.page_log.app).stack(),
                deep(),
                "{name}, above {on}"
            );
        }
    }
}

#[test]
fn an_edit_below_a_popup_of_a_middle_level_takes_it() {
    type Edit = fn(&PageLog) -> Result<(), RouterError>;
    let edits: [(&str, Edit); 3] = [
        ("push", |page_log| {
            handle(&page_log.photos).push(PhotoRoute::Photo { id: 4 })
        }),
        ("replace", |page_log| {
            handle(&page_log.photos).replace(PhotoRoute::Photo { id: 4 })
        }),
        ("go", |page_log| handle(&page_log.photos).go("/4")),
    ];
    for (name, edit) in edits {
        for on in ["photos", "item 7"] {
            let mut app = App::open(deep());
            let menu = menu(&mut app, on);
            assert_eq!(edit(&app.page_log), Ok(()), "{name}, above {on}");
            app.settle();
            assert!(
                menu.try_take().is_some(),
                "{name}, above {on}: the popup goes"
            );
            assert_eq!(
                app.current(),
                ["item 7", "photo 4", "photos", "shop 1"],
                "{name}, above {on}"
            );
        }
    }
}

fn fails() {
    panic!("the popup fails");
}

/// Go to `location` while the page `on`'s navigator shows a popup whose
/// dismissal panics, so the edit is cut short once it has committed.
fn go_cut_short(app: &mut App, on: &str, location: &str) {
    drop(
        app.page_log
            .built(on)
            .1
            .push(PopupRoute::<()>::new(|_ctx, _animation, _secondary| {
                PopScope::new(square())
                    .on_pop_invoked(|_ctx, _| fails())
                    .boxed()
            })),
    );
    app.settle();
    let router = handle(&app.page_log.app);
    let gone = flui_foundation::panic::catch(|| router.go(location));
    assert!(gone.is_err(), "the popup's panic reaches the caller");
    assert_eq!(router.location().expect("an entry").to_string(), location);
}

#[test]
fn an_edit_ends_the_sync_a_panic_cut_short_at_every_level() {
    // The front stays, and the item's shell in the cart's place is lost.
    let stack = vec![
        AppRoute::Home,
        shop(1, ShopRoute::Front),
        shop(1, ShopRoute::Cart),
    ];
    let mut app = App::open(stack);
    go_cut_short(&mut app, "cart", "/shop/1/item/7");
    assert_eq!(
        handle(&app.page_log.app).push(shop(1, item(7, ItemRoute::Reviews))),
        Ok(())
    );
    app.settle();
    assert_eq!(app.current(), ["item 7", "reviews", "shop 1"]);

    // The item's run loses a page while the cut level is the one above it.
    let stack = vec![
        AppRoute::Home,
        shop(1, ShopRoute::Front),
        shop(1, item(7, ItemRoute::Overview)),
        shop(1, item(7, ItemRoute::Reviews)),
        shop(1, ShopRoute::Cart),
    ];
    for pushes in [false, true] {
        let mut app = App::open(stack.clone());
        go_cut_short(&mut app, "cart", "/shop/1/item/7/photos");
        let router = handle(&app.page_log.app);
        let entries = router.stack().len();
        if pushes {
            let photo = shop(1, item(7, photos(PhotoRoute::Photo { id: 3 })));
            assert_eq!(router.push(photo), Ok(()));
            app.settle();
            assert_eq!(app.current(), ["item 7", "photo 3", "photos", "shop 1"]);
        } else {
            assert_eq!(router.pop(), Ok(true));
            app.settle();
            assert_eq!(router.stack().len(), entries - 1, "one entry goes");
            assert_eq!(app.current(), ["item 7", "overview", "shop 1"]);
        }
        assert_eq!(app.page_log.siblings("item 7"), 2, "the front and the item");
    }

    // The item's run is in step and only the level above it was cut.
    let mut app = App::open(stack);
    go_cut_short(&mut app, "cart", "/shop/1/item/7/reviews");
    let again = shop(1, item(7, ItemRoute::Overview));
    assert_eq!(handle(&app.page_log.app).push(again), Ok(()));
    app.settle();
    assert_eq!(app.current(), ["item 7", "overview", "shop 1"]);
}

#[test]
fn a_push_whose_prefix_opens_an_equal_run_at_an_inner_level_joins_it() {
    let mut app = App::open(vec![shop(1, ShopRoute::Front)]);
    let router = handle(&app.page_log.app);
    let first = Cell::new(true);
    let detour = router.clone();
    let pushed = hooked(
        move || {
            if first.replace(false) {
                let overview = shop(1, deal(ItemRoute::Overview));
                assert_eq!(detour.push(overview), Ok(()));
            }
        },
        || router.push(shop(1, deal(ItemRoute::Reviews))),
    );
    assert_eq!(pushed, Ok(()));
    app.settle();
    assert_eq!(app.current(), ["deal", "reviews", "shop 1"]);
    assert_eq!(router.stack().len(), 3);
    assert_eq!(app.page_log.siblings("deal"), 2, "the front and one deal");
    assert_eq!(
        app.page_log.siblings("reviews"),
        2,
        "both entries of the deal"
    );
}

#[test]
fn a_push_of_a_level_whose_prefix_navigates_each_time_it_runs_ends() {
    let mut app = App::open(vec![
        shop(1, ShopRoute::Front),
        shop(1, deal(ItemRoute::Overview)),
    ]);
    let router = handle(&app.page_log.app);
    let detours = Rc::new(Cell::new(0));
    let (detour, counted) = (router.clone(), Rc::clone(&detours));
    let pushed = hooked(
        move || {
            counted.set(counted.get() + 1);
            assert!(counted.get() < 100, "the push goes round for ever");
            let overview = shop(1, deal(ItemRoute::Overview));
            assert_eq!(detour.replace(overview), Ok(()));
        },
        || handle(&app.page_log.shop).push(deal(ItemRoute::Reviews)),
    );
    assert_eq!(pushed, Ok(()));
    assert!(detours.get() > 0, "the prefix navigated");
    app.settle();
    assert_eq!(app.current(), ["deal", "reviews", "shop 1"]);
    assert_eq!(router.stack().len(), 3);
}

#[test]
fn a_result_pushed_at_an_inner_level_is_delivered_by_its_pop() {
    let mut app = App::open(deep());
    let photos = handle(&app.page_log.photos);
    let photo = photos.push_for_result::<i32>(PhotoRoute::Photo { id: 4 });
    let photo = photo.expect("the push is taken");
    app.settle();
    assert_eq!(app.page_log.page("photo 4").pop_with(9), Ok(true));
    app.settle();
    assert_eq!(photo.try_take(), Some(Some(9)));
    assert_eq!(handle(&app.page_log.app).stack(), deep());
}

#[test]
fn a_scope_of_an_inner_shell_refuses_the_back_that_would_take_it() {
    let stack = deep()[..3].to_vec();
    for back in [App::back as Back, |app| {
        app.page_log.page("shop 1").maybe_pop()
    }] {
        let page_log = Rc::new(PageLog::default());
        page_log.refuses.set(Some("item"));
        let mut app = App::open_seen(stack.clone(), page_log);
        assert!(back(&mut app), "refused, so handled");
        app.settle();
        assert_eq!(handle(&app.page_log.app).stack(), stack);
    }
}

#[test]
fn a_levels_listener_hears_the_edits_of_its_run_alone() {
    let mut app = App::open(deep()[..3].to_vec());
    let heard = Rc::new(Cell::new(0));
    let counted = Rc::clone(&heard);
    let _listening = handle(&app.page_log.item).listen(Rc::new(move || {
        counted.set(counted.get() + 1);
    }));
    let shop_level = handle(&app.page_log.shop);
    assert_eq!(shop_level.push(ShopRoute::Cart), Ok(()));
    app.settle();
    assert_eq!(heard.get(), 0, "an entry above the run");
    assert!(app.back());
    assert_eq!(shop_level.push(item(7, ItemRoute::Reviews)), Ok(()));
    app.settle();
    assert_eq!(heard.get(), 1, "an entry of the run, from the level above");
}

#[test]
fn a_push_whose_prefix_moves_the_stack_ends_in_one_shell() {
    type Detour = fn(&RouterHandle<AppRoute>) -> Result<(), RouterError>;
    let pushes: Detour = |router| router.push(sale(ShopRoute::Front));
    let replaces: Detour = |router| router.replace(sale(ShopRoute::Front));
    let covers: Detour = |router| router.push(AppRoute::Home);
    let front = vec![AppRoute::Home, sale(ShopRoute::Front)];
    // The detour, how many runs of the hook take it, the stack it starts on and how
    // many entries that ends with.
    for (name, detour, times, stack, entries) in [
        ("opens the run", pushes, 1, vec![AppRoute::Home], Some(3)),
        ("adds to the run each time", pushes, 100, front, None),
        (
            "covers the run each time",
            covers,
            100,
            vec![AppRoute::Home],
            None,
        ),
        (
            "starts the run again",
            replaces,
            1,
            vec![AppRoute::Home],
            Some(2),
        ),
    ] {
        let mut app = App::open(stack);
        let router = handle(&app.page_log.app);
        let (moved, taken) = (router.clone(), Rc::new(Cell::new(0)));
        let counted = Rc::clone(&taken);
        let pushed = hooked(
            move || {
                counted.set(counted.get() + 1);
                assert!(counted.get() < 100, "the push goes round for ever");
                if counted.get() <= times {
                    assert_eq!(detour(&moved), Ok(()));
                }
            },
            || router.push(sale(ShopRoute::Cart)),
        );
        assert_eq!(pushed, Ok(()), "{name}");
        assert!(taken.get() > 0, "{name}: the prefix ran its hook");
        app.settle();
        assert_eq!(app.current(), ["cart", "sale"], "{name}");
        let stack = router.stack();
        assert!(
            entries.is_none_or(|entries| stack.len() == entries),
            "{name}"
        );
        let below = stack
            .iter()
            .filter(|route| **route == AppRoute::Home)
            .count();
        assert_eq!(
            app.page_log.siblings("sale"),
            below + 1,
            "{name}: one shell"
        );
        assert_eq!(app.page_log.siblings("cart"), stack.len() - below, "{name}");
    }
}

#[test]
fn a_popup_over_a_shell_with_no_outlet_goes_before_its_entries() {
    let ways: [(&str, Back); 3] = [
        ("a system Back", App::back),
        ("the outermost shell pops", |app| {
            app.page_log.page("shop 1").pop() == Ok(true)
        }),
        ("its back button", |app| {
            app.page_log.page("shop 1").maybe_pop()
        }),
    ];
    for (name, back) in ways {
        let page_log = Rc::new(PageLog::default());
        page_log.no_item_outlet.set(true);
        let mut app = App::open_seen(deep(), page_log);
        let menu = menu(&mut app, "item 7");
        assert!(back(&mut app), "{name}");
        app.settle();
        assert!(menu.try_take().is_some(), "{name}: the popup goes");
        assert_eq!(handle(&app.page_log.app).stack(), deep(), "{name}");
    }
}

#[test]
fn pushes_of_each_level_in_one_frame_are_all_placed() {
    let mut app = App::open(vec![AppRoute::Home]);
    let router = handle(&app.page_log.app);
    for route in &deep()[1..] {
        assert_eq!(router.push(route.clone()), Ok(()));
    }
    app.settle();
    assert_eq!(router.stack(), deep());
    assert_eq!(app.current(), ["item 7", "photo 3", "photos", "shop 1"]);
    for name in ["shop 1", "item 7", "photos", "photo 3"] {
        assert_eq!(app.page_log.siblings(name), 2, "{name}");
    }
}

#[test]
fn an_edit_ends_the_cut_sync_of_a_run_below_the_top_one() {
    let stack = vec![
        AppRoute::Home,
        shop(1, ShopRoute::Front),
        shop(1, ShopRoute::Cart),
    ];
    let mut app = App::open(stack);
    go_cut_short(&mut app, "cart", "/shop/1/item/7");
    let router = handle(&app.page_log.app);
    assert_eq!(router.push(AppRoute::Home), Ok(()));
    assert_eq!(router.pop(), Ok(true));
    app.settle();
    assert_eq!(app.current(), ["item 7", "overview", "shop 1"]);
}

/// Push a page from a hook that stays set, so that a page built inside the push
/// runs it again.
fn push_again(router: &RouterHandle<AppRoute>, pushes: &Rc<Cell<u32>>) {
    pushes.set(pushes.get() + 1);
    assert!(pushes.get() < 100, "the page is built for ever");
    let (inner, count) = (router.clone(), Rc::clone(pushes));
    HOOK.set(Some(Rc::new(move || push_again(&inner, &count))));
    assert_eq!(router.push(shop(1, ShopRoute::Cart)), Ok(()));
}
#[test]
fn a_page_that_navigates_at_each_printing_is_built_once_by_the_edit_that_ends_a_cut_sync() {
    let stack = vec![
        AppRoute::Home,
        shop(1, ShopRoute::Front),
        shop(1, ShopRoute::Cart),
    ];
    let mut app = App::open(stack);
    go_cut_short(&mut app, "cart", "/shop/1/deal/5");
    let router = handle(&app.page_log.app);
    let pushes = Rc::new(Cell::new(0));
    let pushed = {
        let (inner, pushes) = (router.clone(), Rc::clone(&pushes));
        hooked(
            move || push_again(&inner, &pushes),
            || router.push(AppRoute::Home),
        )
    };
    assert_eq!(pushed, Ok(()));
    app.settle();
    assert!(pushes.get() > 0, "the deal was printed");
    assert_eq!(router.stack().last(), Some(&AppRoute::Home));
}

#[test]
fn an_edit_of_a_page_built_to_end_a_cut_sync_finds_the_level_in_step() {
    let stack = vec![
        AppRoute::Home,
        shop(1, ShopRoute::Front),
        shop(1, ShopRoute::Cart),
    ];
    // A push from the code of the page: its result waits for its own page.
    let mut app = App::open(stack.clone());
    go_cut_short(&mut app, "cart", "/shop/1/deal/5");
    let router = handle(&app.page_log.app);
    let pushed = Rc::new(RefCell::new(None));
    let again = hooked_when_printed(
        {
            let (inner, pushed) = (router.clone(), Rc::clone(&pushed));
            move || {
                if pushed.borrow().is_none() {
                    let result = inner.push_for_result::<u32>(shop(1, ShopRoute::Cart));
                    *pushed.borrow_mut() = Some(result.expect("the Router takes the push"));
                }
            }
        },
        || router.go("/shop/1/deal/5"),
    );
    app.settle();
    let pushed = pushed.take().expect("the page was built");
    assert_eq!(router.stack().last(), Some(&shop(1, ShopRoute::Cart)));
    assert_eq!(again, Ok(()));
    assert!(pushed.try_take().is_none(), "its page is on the stack");
    assert_eq!(router.pop_with(7_u32), Ok(true));
    app.settle();
    assert_eq!(pushed.try_take(), Some(Some(7)));

    // A pop from there takes the entry of that page.
    let mut app = App::open(stack.clone());
    go_cut_short(&mut app, "cart", "/shop/1/deal/5");
    let router = handle(&app.page_log.app);
    let popped = Rc::new(Cell::new(None));
    let again = hooked_when_printed(
        {
            let (inner, popped) = (router.clone(), Rc::clone(&popped));
            move || {
                if popped.get().is_none() {
                    popped.set(Some(false));
                    popped.set(Some(inner.pop() == Ok(true)));
                }
            }
        },
        || router.push(AppRoute::Home),
    );
    assert_eq!((again, popped.get()), (Ok(()), Some(true)));
    app.settle();
    assert_eq!(router.stack(), [&stack[..2], &[AppRoute::Home]].concat());
}

#[test]
fn a_back_that_places_the_page_a_panic_kept_off_the_screen_takes_no_entry() {
    let below = [AppRoute::Home, shop(1, ShopRoute::Front)];
    for carts in [1, 2] {
        let mut stack = below.to_vec();
        stack.extend((0..carts).map(|_| shop(1, ShopRoute::Cart)));
        let mut app = App::open(stack);
        go_cut_short(&mut app, "cart", "/shop/1/item/7");
        assert!(app.back(), "{carts}: handled");
        app.settle();
        let router = handle(&app.page_log.app);
        assert_eq!(
            router.location().expect("an entry").to_string(),
            "/shop/1/item/7",
            "{carts}"
        );
        assert_eq!(app.current(), ["item 7", "overview", "shop 1"], "{carts}");
    }
}

#[test]
fn a_popup_that_fails_above_the_outermost_shell_keeps_none_above_the_shell_inside_it() {
    let mut app = App::open(deep());
    let menu = menu(&mut app, "item 7");
    drop(app.page_log.built("shop 1").1.push(PopupRoute::<()>::new(
        |_ctx, _animation, _secondary| {
            PopScope::new(square())
                .on_pop_invoked(|_ctx, _| fails())
                .boxed()
        },
    )));
    app.settle();
    let photos = handle(&app.page_log.photos);
    let gone = flui_foundation::panic::catch(|| photos.push(PhotoRoute::Photo { id: 4 }));
    assert!(gone.is_err(), "the popup's panic reaches the caller");
    app.settle();
    assert!(menu.try_take().is_some(), "the popup inside goes as well");
    assert_eq!(handle(&app.page_log.app).stack(), deep());
}

/// An edit made while the shell of the item shows no `Outlet`.
type Edit = fn(&PageLog);

#[test]
fn an_edit_under_a_middle_outlet_taken_off_shows_when_it_is_back() {
    let photo = |id| shop(1, item(7, photos(PhotoRoute::Photo { id })));
    let reviews = || shop(1, item(7, ItemRoute::Reviews));
    let whole = deep();
    let and = |route: AppRoute| [whole.clone(), vec![route]].concat();
    let edits: [(&str, Edit, Vec<AppRoute>, &[&str]); 5] = [
        (
            "a push of the innermost level",
            |page_log| {
                let pushed = handle(&page_log.photos).push(PhotoRoute::Photo { id: 4 });
                assert_eq!(pushed, Ok(()));
            },
            and(photo(4)),
            &["item 7", "photo 4", "photos", "shop 1"],
        ),
        (
            "a push of the level taken off",
            |page_log| assert_eq!(handle(&page_log.item).push(ItemRoute::Reviews), Ok(())),
            and(reviews()),
            &["item 7", "reviews", "shop 1"],
        ),
        (
            "a pop",
            |page_log| assert_eq!(handle(&page_log.app).pop(), Ok(true)),
            whole[..4].to_vec(),
            &["grid", "item 7", "photos", "shop 1"],
        ),
        (
            "a go that takes the innermost run off",
            |page_log| assert_eq!(handle(&page_log.app).go("/shop/1/item/7"), Ok(())),
            whole[..3].to_vec(),
            &["item 7", "overview", "shop 1"],
        ),
        (
            "no edit",
            |_| {},
            whole.clone(),
            &["item 7", "photo 3", "photos", "shop 1"],
        ),
    ];
    for (name, edit, stack, shown) in edits {
        let mut app = App::open(deep());
        let shell = app.page_log.page("item 7");
        app.show_item_outlet(false);
        assert_eq!(app.current(), ["item 7", "shop 1"], "{name}: taken off");
        edit(&app.page_log);
        app.settle();
        assert_eq!(handle(&app.page_log.app).stack(), stack, "{name}");
        assert_eq!(app.current(), ["item 7", "shop 1"], "{name}: still off");
        app.show_item_outlet(true);
        assert_eq!(app.current(), shown, "{name}: back");
        assert!(shell.is_current(), "{name}: the item keeps its shell");
        // Each entry has a page, so each goes back alone.
        for left in (1..stack.len()).rev() {
            assert!(app.back(), "{name}: {left} entries stay");
            assert_eq!(handle(&app.page_log.app).stack(), stack[..left], "{name}");
        }
        assert_eq!(app.current(), ["home"], "{name}");
        app.t.finish();
    }
}

/// What a pop of `top`, pushed over `stack`, asks of the heap, the edit alone.
fn pop_allocations(stack: &[AppRoute], top: AppRoute) -> u64 {
    let mut app = App::open(stack.to_vec());
    let router = handle(&app.page_log.app);
    assert_eq!(router.push(top), Ok(()));
    app.settle();
    let (counts, popped) = HeapCounts::during(|| router.pop());
    assert_eq!(popped, Ok(true));
    app.settle();
    app.t.finish();
    counts.allocations
}

/// Red-check: the Router lists the pages of every level at each edit.
/// ```diff
/// src/router/placement.rs
/// -             if outlet.is_some_and(|outlet| !outlet.retain_absent(&mut left)) {
/// +             let _listed = outlet.as_ref().map(NavigatorHandle::present_route_ids);
/// +             if outlet.is_some_and(|outlet| !outlet.retain_absent(&mut left)) {
/// ```
#[test]
fn perf_a_pop_asks_the_same_of_the_heap_one_to_three_runs_deep() {
    assert!(CountingAllocator::is_installed());
    let photo = shop(1, item(7, photos(PhotoRoute::Photo { id: 3 })));
    // Each goes from beside the entry below it, so no shell goes with it.
    let pops = [
        pop_allocations(&deep()[..2], shop(1, ShopRoute::Cart)),
        pop_allocations(&deep()[..3], shop(1, item(7, ItemRoute::Reviews))),
        pop_allocations(&deep()[..4], photo),
    ];
    assert_ne!(pops[0], 0);
    assert_eq!(pops, [pops[0]; 3], "at depths 1, 2 and 3");
}

/// The locations of [`deep`]'s levels, in a Router with no nest.
#[derive(Routable, Debug, Clone, PartialEq)]
enum FlatRoute {
    #[route("/")]
    Home,
    #[route("/shop/:shop/cart", returns = u32)]
    Cart { shop: u32 },
    #[route("/shop/:shop/item/:item/reviews")]
    Reviews { shop: u32, item: u32 },
    #[route("/shop/:shop/item/:item/photos/:id", returns = i32)]
    Photo { shop: u32, item: u32, id: u32 },
}

/// What `push(route)` over `stack` asks of the heap in a Router with no nest,
/// the edit alone.
fn flat_push_allocations(stack: Vec<FlatRoute>, route: FlatRoute) -> u64 {
    let seen = Rc::new(RefCell::new(None));
    let app = {
        let seen = Rc::clone(&seen);
        Router::new(
            FlatRoute::Home,
            move |_: &FlatRoute, ctx: &dyn BuildContext| {
                *seen.borrow_mut() = Router::<FlatRoute>::of(ctx).ok();
                square()
            },
        )
        .restore(Restore::new(stack))
    };
    let mut t = Tester::mount(app);
    t.pump_for(FRAME);
    let router = handle(&seen);
    let (counts, pushed) = HeapCounts::during(|| router.push(route));
    assert_eq!(pushed, Ok(()));
    t.pump_for(FRAME);
    t.finish();
    counts.allocations
}

/// What `push(route)` over `stack` asks of the heap, the edit alone: the frame
/// that builds the page is not counted.
fn push_allocations(stack: Vec<AppRoute>, route: AppRoute) -> u64 {
    let mut app = App::open(stack);
    let router = handle(&app.page_log.app);
    let (counts, pushed) = HeapCounts::during(|| router.push(route));
    assert_eq!(pushed, Ok(()));
    app.settle();
    app.t.finish();
    counts.allocations
}

#[test]
fn perf_a_push_at_any_depth_allocates_no_more_than_a_flat_push() {
    assert!(CountingAllocator::is_installed());
    let (cart, reviews, photo) = (
        FlatRoute::Cart { shop: 1 },
        FlatRoute::Reviews { shop: 1, item: 7 },
        FlatRoute::Photo {
            shop: 1,
            item: 7,
            id: 3,
        },
    );
    let pushes = [
        (2, shop(1, ShopRoute::Cart), cart),
        (3, shop(1, item(7, ItemRoute::Reviews)), reviews),
        (
            4,
            shop(1, item(7, photos(PhotoRoute::Photo { id: 3 }))),
            photo,
        ),
    ];
    for (entries, route, same) in pushes {
        let nested = push_allocations(deep()[..entries].to_vec(), route.clone());
        let flat = flat_push_allocations(vec![FlatRoute::Home; entries], same);
        assert!(
            nested <= flat,
            "a push of {route:?}: {nested}, of the same location with no nest: {flat}"
        );
    }
}
