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
//! mounts no `Outlet` is reported once.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;
use std::time::Duration;

use flui_testing::host::{HeadlessHost, HeadlessWindow, HeadlessWindowId};
use flui_testing::log_capture;
use flui_widgets::__test_access::NavigatorHandle;
use flui_widgets::prelude::*;
use flui_widgets::{Nested, Outlet, PageHandle, PopupRoute, RouterError, SizedBox};

const FRAME: Duration = Duration::from_millis(50);

#[derive(Routable, Debug, Clone, PartialEq)]
enum AppRoute {
    #[route("/")]
    Home,
    #[nest("/shop/:shop")]
    Shop { shop: u32, route: Nested<ShopRoute> },
}

#[derive(Routable, Debug, Clone, PartialEq)]
enum ShopRoute {
    #[route("/")]
    Front,
    #[route("/cart")]
    Cart,
    #[nest("/item/:item")]
    Item { item: u32, route: Nested<ItemRoute> },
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
    #[route("/:id")]
    Photo { id: u32 },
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
struct Seen {
    app: RefCell<Option<RouterHandle<AppRoute>>>,
    shop: RefCell<Option<RouterHandle<ShopRoute>>>,
    item: RefCell<Option<RouterHandle<ItemRoute>>>,
    photos: RefCell<Option<RouterHandle<PhotoRoute>>>,
    /// Each page built under a name, in build order, with the navigator it
    /// is on. A page that is covered builds again, so the last one under a
    /// name need not be the one shown.
    pages: RefCell<BTreeMap<String, Vec<(PageHandle, NavigatorHandle)>>>,
    /// Whether the shell of an item mounts no `Outlet`.
    no_item_outlet: Cell<bool>,
}

fn handle<R: Clone>(cell: &RefCell<Option<R>>) -> R {
    cell.borrow().clone().expect("the level was built")
}

impl Seen {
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
        self.pages
            .borrow_mut()
            .entry(name.to_owned())
            .or_default()
            .push((page, navigator));
    }
}

fn square() -> BoxedView {
    SizedBox::new(10.0, 10.0).boxed()
}

fn shop_page(seen: &Rc<Seen>) -> BoxedView {
    let seen = Rc::clone(seen);
    Outlet::new(move |route: &ShopRoute, ctx: &dyn BuildContext| {
        *seen.shop.borrow_mut() = Router::<ShopRoute>::of(ctx).ok();
        match route {
            ShopRoute::Front => seen.saw("front", ctx),
            ShopRoute::Cart => seen.saw("cart", ctx),
            ShopRoute::Item { item, .. } => {
                seen.saw(&format!("item {item}"), ctx);
                if !seen.no_item_outlet.get() {
                    return item_page(&seen);
                }
            }
        }
        square()
    })
    .boxed()
}

fn item_page(seen: &Rc<Seen>) -> BoxedView {
    let seen = Rc::clone(seen);
    Outlet::new(move |route: &ItemRoute, ctx: &dyn BuildContext| {
        *seen.item.borrow_mut() = Router::<ItemRoute>::of(ctx).ok();
        match route {
            ItemRoute::Overview => seen.saw("overview", ctx),
            ItemRoute::Reviews => seen.saw("reviews", ctx),
            ItemRoute::Photos(_) => {
                seen.saw("photos", ctx);
                let seen = Rc::clone(&seen);
                return Outlet::new(move |route: &PhotoRoute, ctx: &dyn BuildContext| {
                    *seen.photos.borrow_mut() = Router::<PhotoRoute>::of(ctx).ok();
                    match route {
                        PhotoRoute::Grid => seen.saw("grid", ctx),
                        PhotoRoute::Photo { id } => seen.saw(&format!("photo {id}"), ctx),
                    }
                    square()
                })
                .boxed();
            }
        }
        square()
    })
    .boxed()
}

/// The app under test in its one window.
struct App {
    host: HeadlessHost,
    window: HeadlessWindowId,
    seen: Rc<Seen>,
}

impl App {
    fn open(stack: Vec<AppRoute>) -> Self {
        Self::open_seen(stack, Rc::new(Seen::default()))
    }

    fn open_seen(stack: Vec<AppRoute>, seen: Rc<Seen>) -> Self {
        let pages = Rc::clone(&seen);
        let router = Router::from_stack(stack, move |route: &AppRoute, ctx: &dyn BuildContext| {
            *pages.app.borrow_mut() = Router::<AppRoute>::of(ctx).ok();
            match route {
                AppRoute::Home => {
                    pages.saw("home", ctx);
                    square()
                }
                AppRoute::Shop { shop, .. } => {
                    pages.saw(&format!("shop {shop}"), ctx);
                    shop_page(&pages)
                }
            }
        })
        .expect("a stack that is not empty");
        let host = HeadlessHost::new(HeadlessWindow::new(200, 200));
        host.attach(&router).expect("a fresh window");
        let window = host.primary_window();
        let mut app = Self { host, window, seen };
        app.settle();
        app
    }

    fn settle(&mut self) {
        for _ in 0..10 {
            let _ = self.host.pump(FRAME);
        }
    }

    fn back(&mut self) -> bool {
        let handled = self.host.simulate_system_back(self.window);
        self.settle();
        handled
    }

    /// The names of the pages on top at every level, each current.
    fn current(&self) -> Vec<String> {
        let pages = self.seen.pages.borrow();
        let current = pages
            .iter()
            .filter(|(_, built)| built.iter().any(|(page, _)| page.is_current()));
        current.map(|(name, _)| name.clone()).collect()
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
    let app = App::open(deep());
    assert_eq!(app.current(), ["item 7", "photo 3", "photos", "shop 1"]);
    assert_eq!(app.seen.siblings("shop 1"), 2, "Home and the shop's shell");
    assert_eq!(
        app.seen.siblings("item 7"),
        2,
        "the front and the item's shell"
    );
    assert_eq!(
        app.seen.siblings("photos"),
        2,
        "the overview and the photos' shell"
    );
    assert_eq!(app.seen.siblings("photo 3"), 2, "the grid and the photo");
}

#[test]
fn a_back_takes_one_entry_and_the_shells_left_with_none() {
    let ways: [(&str, fn(&mut App) -> bool); 3] = [
        ("a system Back", App::back),
        ("the Router pops", |app| {
            let popped = handle(&app.seen.app).pop();
            app.settle();
            popped == Ok(true)
        }),
        ("the outermost shell pops", |app| {
            let popped = app.seen.page("shop 1").pop();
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
        let shells = ["shop 1", "item 7", "photos"].map(|name| app.seen.page(name));
        for (taken, shown) in shown.iter().enumerate() {
            assert!(back(&mut app), "{name}, entry {taken}");
            assert_eq!(app.current(), *shown, "{name}, entry {taken}");
            assert_eq!(handle(&app.seen.app).stack(), deep()[..4 - taken], "{name}");
            // A shell an entry is left under is the page it was.
            for (shell, page) in ["shop 1", "item 7", "photos"].iter().zip(&shells) {
                if shown.contains(shell) {
                    assert_eq!(app.seen.page(shell), *page, "{name}: {shell}");
                }
            }
        }
        assert!(!app.back(), "{name}: nothing is left to go back to");
    }
}

#[test]
fn a_push_from_each_level_keeps_the_shells_it_shares() {
    let mut app = App::open(deep());
    let shells = ["shop 1", "item 7", "photos"].map(|name| app.seen.page(name));
    let photos = handle(&app.seen.photos);
    assert_eq!(photos.push(PhotoRoute::Photo { id: 4 }), Ok(()));
    app.settle();
    assert_eq!(app.current(), ["item 7", "photo 4", "photos", "shop 1"]);
    assert_eq!(app.seen.siblings("photo 4"), 3);

    // The item's level: the photos' run is covered, and refuses edits.
    let item_level = handle(&app.seen.item);
    assert_eq!(item_level.push(ItemRoute::Reviews), Ok(()));
    app.settle();
    assert_eq!(app.current(), ["item 7", "reviews", "shop 1"]);
    assert_eq!(app.seen.siblings("reviews"), 3, "overview, photos, reviews");
    assert_eq!(photos.push(PhotoRoute::Grid), Err(RouterError::NotCurrent));

    // The shop's level: another item is another run, with a shell of its own.
    let shop_level = handle(&app.seen.shop);
    assert_eq!(shop_level.push(item(8, ItemRoute::Overview)), Ok(()));
    app.settle();
    assert_eq!(app.current(), ["item 8", "overview", "shop 1"]);
    assert_eq!(app.seen.siblings("item 8"), 3, "front, item 7, item 8");
    assert_eq!(app.seen.siblings("overview"), 1);
    assert_eq!(
        item_level.push(ItemRoute::Reviews),
        Err(RouterError::NotCurrent)
    );

    assert_eq!(
        app.seen.paths(),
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
        assert_eq!(app.seen.page(name), page, "{name} stays");
    }
}

#[test]
fn the_same_child_under_another_prefix_is_another_run_at_every_level() {
    let mut app = App::open(vec![shop(1, item(7, ItemRoute::Overview))]);
    let first = app.seen.page("item 7");
    let router = handle(&app.seen.app);
    assert_eq!(router.push(shop(2, item(7, ItemRoute::Reviews))), Ok(()));
    app.settle();
    assert_eq!(app.current(), ["item 7", "reviews", "shop 2"]);
    assert_ne!(app.seen.page("item 7"), first, "the item of the other shop");
    assert_eq!(app.seen.siblings("shop 2"), 2);
    assert_eq!(app.seen.siblings("item 7"), 1);
    assert!(app.back());
    assert_eq!(app.seen.paths(), ["/shop/1/item/7"]);
    assert!(first.is_current());
}

#[test]
fn a_levels_handle_reads_and_edits_its_run_alone() {
    let mut app = App::open(deep());
    let (shop_level, item_level) = (handle(&app.seen.shop), handle(&app.seen.item));
    assert_eq!(
        item_level.stack(),
        [
            ItemRoute::Overview,
            photos(PhotoRoute::Grid),
            photos(PhotoRoute::Photo { id: 3 }),
        ]
    );
    assert_eq!(shop_level.stack().len(), 4);
    assert_eq!(shop_level.location().to_string(), "/item/7/photos/3");

    // A replacement at the item's level ends the photos' top page alone.
    assert_eq!(item_level.replace(ItemRoute::Reviews), Ok(()));
    app.settle();
    assert_eq!(app.current(), ["item 7", "reviews", "shop 1"]);
    assert_eq!(app.seen.siblings("reviews"), 3);

    // A `go` there puts the run where the location says, under the shop and
    // the item it is in.
    assert_eq!(item_level.go("/photos/9"), Ok(()));
    app.settle();
    assert_eq!(app.current(), ["item 7", "photo 9", "photos", "shop 1"]);
    let below: Vec<_> = app.seen.paths().drain(..2).collect();
    assert_eq!(below, ["/", "/shop/1"], "the entries below the run stay");
    assert_eq!(
        app.seen.paths().last().map(String::as_str),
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
        app.seen.paths().last().map(String::as_str),
        Some("/shop/1/cart")
    );
}

#[test]
fn a_page_of_an_inner_level_pops_its_own_entry() {
    let mut app = App::open(deep());
    assert!(app.seen.page("photo 3").can_pop());
    assert_eq!(app.seen.page("photo 3").pop(), Ok(true));
    app.settle();
    assert_eq!(handle(&app.seen.app).stack(), deep()[..4]);
    // The bottom page of the photos takes their shell, and that alone.
    assert_eq!(app.seen.page("grid").pop(), Ok(true));
    app.settle();
    assert_eq!(app.current(), ["item 7", "overview", "shop 1"]);
    assert_eq!(handle(&app.seen.app).stack(), deep()[..3]);
}

#[test]
fn a_popup_of_an_inner_level_covers_the_outermost_shell() {
    let mut app = App::open(deep());
    let page = app.seen.page("photo 3");
    let popup = PopupRoute::<()>::new(|_ctx, _animation, _secondary| square());
    let _result = page.push_popup(popup).expect("the page is shown");
    app.settle();
    assert_eq!(
        app.seen.siblings("shop 1"),
        3,
        "Home, the shell and the popup"
    );
    assert_eq!(app.current(), Vec::<String>::new(), "every page is covered");
    assert!(app.back(), "the popup goes first");
    assert_eq!(handle(&app.seen.app).stack(), deep());
    assert_eq!(app.current(), ["item 7", "photo 3", "photos", "shop 1"]);
}

#[test]
fn an_inner_shell_that_mounts_no_outlet_is_reported_once_and_goes_back() {
    let seen = Rc::new(Seen::default());
    seen.no_item_outlet.set(true);
    let (mut app, log) = log_capture::capture(|| App::open_seen(deep(), seen));
    assert_eq!(log.count_containing("mounted no `Outlet<"), 1, "{log}");
    assert_eq!(log.count_containing("run of `Item` mounted"), 1, "{log}");
    assert_eq!(app.current(), ["item 7", "shop 1"]);
    // Its entries go one at a time, though no page shows them.
    for left in (1..=4).rev() {
        assert!(app.back(), "{left} entries stay");
        assert_eq!(handle(&app.seen.app).stack(), deep()[..left]);
    }
    assert_eq!(app.current(), ["home"]);
}
