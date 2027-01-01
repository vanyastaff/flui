//! What `#[derive(Routable)]` reads and prints: redirects, catch-all routes and the `#[query]` fields
//! `go` changes in place.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_testing::scenario::find;
use flui_testing::scenario::matcher::exists;
use flui_view::navigation::RoutePath;
use flui_widgets::prelude::*;
use flui_widgets::{Nested, Outlet, Text};

use crate::common::article_routes::AppRoute;
use crate::common::settled_in_window;

/// `/:..catchall` and `#[redirect("...")]` parse, print canonical URLs, and
/// obey specificity ordering inside a live `Router`.
#[test]
pub(crate) fn catch_all_and_redirect_parse_and_print_canonical_urls() {
    let handle_cell: Rc<RefCell<Option<RouterHandle<AppRoute>>>> = Rc::default();
    let hc = Rc::clone(&handle_cell);

    let router = Router::new(AppRoute::Home, move |route: &AppRoute, ctx| {
        *hc.borrow_mut() = Router::<AppRoute>::of(ctx).ok();
        match route {
            AppRoute::Home => Text::new("Home").boxed(),
            AppRoute::Article { id } => Text::new(format!("Article {id}")).boxed(),
            AppRoute::Search { q } => Text::new(format!("Search {q}")).boxed(),
            AppRoute::Docs { path } => Text::new(format!("Docs {}", path.join("/"))).boxed(),
            AppRoute::Help => Text::new("Help").boxed(),
            AppRoute::NotFound { segments } => {
                Text::new(format!("404 {}", segments.join("/"))).boxed()
            }
        }
    });
    let mut t = settled_in_window(router, 400, 400);
    let r = handle_cell.borrow().clone().expect("router handle");

    // Redirect `/posts/42` lands on canonical `/articles/42`.
    r.go("/posts/42").expect("go via redirect");
    t.wait_settled();
    assert_eq!(r.current(), Some(AppRoute::Article { id: 42 }));
    assert_eq!(
        r.location(),
        Some(RoutePath::parse("/articles/42").expect("valid route path"))
    );
    t.expect(&find::text("Article 42"), exists());

    // Second redirect `/legacy/article/9` also lands on canonical `/articles/9`.
    r.go("/legacy/article/9").expect("go via legacy redirect");
    t.wait_settled();
    assert_eq!(r.current(), Some(AppRoute::Article { id: 9 }));
    assert_eq!(
        r.location(),
        Some(RoutePath::parse("/articles/9").expect("valid route path"))
    );

    // Prefixed catch-all `/docs/:..path` matches 0 and N segments.
    r.go("/docs").expect("go to empty docs catch-all");
    t.wait_settled();
    assert_eq!(r.current(), Some(AppRoute::Docs { path: vec![] }));
    assert_eq!(
        r.location(),
        Some(RoutePath::parse("/docs").expect("valid route path"))
    );

    r.go("/docs/guides/routing/v4")
        .expect("go to nested docs catch-all");
    t.wait_settled();
    assert_eq!(
        r.current(),
        Some(AppRoute::Docs {
            path: vec!["guides".into(), "routing".into(), "v4".into()]
        })
    );
    assert_eq!(
        r.location(),
        Some(RoutePath::parse("/docs/guides/routing/v4").expect("valid route path"))
    );

    // Global catch-all `/:..segments` handles unknown paths without shadowing `/`.
    r.go("/does/not/exist").expect("go to global catch-all");
    t.wait_settled();
    assert_eq!(
        r.current(),
        Some(AppRoute::NotFound {
            segments: vec!["does".into(), "not".into(), "exist".into()]
        })
    );
    r.go("/").expect("go home");
    t.wait_settled();
    assert_eq!(r.current(), Some(AppRoute::Home));
    t.finish();
}

/// Updating only `#[query]` fields via `go` refreshes the page in place
/// without remounting stateful widgets, rebuilds enclosing `#[nest]` shell
/// pages that inspect the outer route, and keeps mixed `go` edits atomic when
/// `prepare` fails or `__same_page` re-enters.
#[test]
pub(crate) fn query_only_go_updates_page_in_place_without_remounting() {
    use flui_foundation::Listenable;

    #[derive(Clone, StatefulView)]
    struct StatefulSearchPage {
        query: String,
        mounts: Rc<Cell<u32>>,
    }

    struct StatefulSearchState;

    impl StatefulView for StatefulSearchPage {
        type State = StatefulSearchState;

        fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
            self.mounts.set(self.mounts.get() + 1);
            StatefulSearchState
        }
    }

    impl ViewState<StatefulSearchPage> for StatefulSearchState {
        fn build(&self, view: &StatefulSearchPage, _ctx: &dyn BuildContext) -> impl IntoView {
            Text::new(format!("Inner Query: {}", view.query))
        }
    }

    #[derive(Routable, Debug, Clone, PartialEq)]
    enum ShellChild {
        #[route("/")]
        Index {
            #[query]
            q: Option<String>,
        },
        #[route("/item/:id")]
        Item { id: u32 },
    }

    #[derive(Routable, Debug, Clone, PartialEq)]
    enum ShellOuter {
        #[route("/")]
        Home,
        #[nest("/app")]
        App(Nested<ShellChild>),
    }

    let handle_cell: Rc<RefCell<Option<RouterHandle<ShellOuter>>>> = Rc::default();
    let hc = Rc::clone(&handle_cell);
    let mounts = Rc::new(Cell::new(0_u32));
    let m = Rc::clone(&mounts);

    let router = Router::new(ShellOuter::Home, move |route: &ShellOuter, ctx| {
        *hc.borrow_mut() = Router::<ShellOuter>::of(ctx).ok();
        match route {
            ShellOuter::Home => Text::new("Home").boxed(),
            ShellOuter::App(nested) => {
                let m = Rc::clone(&m);
                let shell_header = match &**nested {
                    ShellChild::Index { q } => {
                        format!("Shell Header: {}", q.as_deref().unwrap_or("none"))
                    }
                    ShellChild::Item { id } => format!("Shell Header Item: {id}"),
                };
                Column::new((
                    Text::new(shell_header),
                    Outlet::<ShellChild>::new(move |sub: &ShellChild, _ctx| match sub {
                        ShellChild::Index { q } => StatefulSearchPage {
                            query: q.clone().unwrap_or_default(),
                            mounts: Rc::clone(&m),
                        }
                        .boxed(),
                        ShellChild::Item { id } => Text::new(format!("Item {id}")).boxed(),
                    }),
                ))
                .boxed()
            }
        }
    });

    let mut t = settled_in_window(router, 400, 400);
    let r = handle_cell.borrow().clone().expect("router handle");

    let listener_hits = Rc::new(Cell::new(0_u32));
    let hits = Rc::clone(&listener_hits);
    let _sub = r.listen(Rc::new(move || {
        hits.set(hits.get() + 1);
    }));

    r.go("/app?q=alpha").expect("go index alpha");
    t.wait_settled();
    assert_eq!(mounts.get(), 1);
    t.expect(&find::text("Inner Query: alpha"), exists());
    t.expect(&find::text("Shell Header: alpha"), exists());

    let hits_before = listener_hits.get();
    r.go("/app?q=beta").expect("go index beta in place");
    t.wait_settled();
    assert_eq!(
        mounts.get(),
        1,
        "query-only go inside #[nest] must update the page in place without remounting state"
    );
    t.expect(&find::text("Inner Query: beta"), exists());
    t.expect(
        &find::text("Shell Header: beta"),
        exists(),
        // Enclosing shell page reading `&ShellOuter` (`bottom_of(run)`) must rebuild too.
    );
    assert!(
        listener_hits.get() > hits_before,
        "in-place query update must notify RouterHandle listeners"
    );

    // Mixed `go` that updates the bottom entry's `#[query]` (`Some("beta") -> None`)
    // AND pushes a new child page updates the kept entry and adds the new leaf atomically.
    r.go("/app/item/7").expect("mixed go");
    t.wait_settled();
    t.expect(&find::text("Shell Header: none"), exists());
    assert_eq!(
        r.stack(),
        vec![
            ShellOuter::Home,
            ShellOuter::App(Nested::new(ShellChild::Index { q: None })),
            ShellOuter::App(Nested::new(ShellChild::Item { id: 7 })),
        ]
    );
    t.finish();

    // Re-entrant `__same_page` (via custom path-parameter `PartialEq`) and panicking mixed-`go`
    // `prepare` keep the committed stack atomic without resurrecting removed entries or leaking
    // half-applied `#[query]` edits.
    thread_local! {
        static REENTER_ACTION: RefCell<Option<Box<dyn FnOnce()>>> = const { RefCell::new(None) };
        static PANIC_ON_EXPLODE_FMT: Cell<bool> = const { Cell::new(false) };
    }

    #[derive(Debug, Clone)]
    struct HookId(u32);

    impl std::fmt::Display for HookId {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            if self.0 == 999 {
                PANIC_ON_EXPLODE_FMT.with(|arm| {
                    assert!(!arm.get(), "simulated prepare panic formatting route path");
                });
            }
            write!(f, "{}", self.0)
        }
    }

    impl std::str::FromStr for HookId {
        type Err = std::num::ParseIntError;

        fn from_str(s: &str) -> Result<Self, Self::Err> {
            s.parse::<u32>().map(Self)
        }
    }

    impl PartialEq for HookId {
        fn eq(&self, other: &Self) -> bool {
            let action = REENTER_ACTION.with(|slot| slot.borrow_mut().take());
            if let Some(run) = action {
                run();
            }
            self.0 == other.0
        }
    }

    #[derive(Routable, Debug, Clone, PartialEq)]
    enum AtomicRoute {
        #[route("/")]
        Home {
            #[query]
            q: Option<String>,
        },
        #[route("/item")]
        Mid,
        #[route("/item/:id")]
        Item {
            id: HookId,
            #[query]
            q: Option<String>,
        },
    }

    let atomic_handle: Rc<RefCell<Option<RouterHandle<AtomicRoute>>>> = Rc::default();
    let ah = Rc::clone(&atomic_handle);
    let atomic_router = Router::new(
        AtomicRoute::Home {
            q: Some("init".into()),
        },
        move |r: &AtomicRoute, ctx| {
            *ah.borrow_mut() = Router::<AtomicRoute>::of(ctx).ok();
            Text::new(format!("{r:?}")).boxed()
        },
    );
    let mut at = settled_in_window(atomic_router, 400, 400);
    let ar = atomic_handle.borrow().clone().expect("atomic router");

    // 1. Mixed `go` where `Home`'s `#[query]` changes (`Some("init") -> None`) AND `prepare`
    // panics while formatting `Item { id: HookId(999) }`'s route name: `Home` must remain
    // `Some("init")`!
    PANIC_ON_EXPLODE_FMT.with(|arm| arm.set(true));
    let prep_unwind = flui_foundation::panic::catch(|| {
        let _ = ar.go("/item/999");
    });
    PANIC_ON_EXPLODE_FMT.with(|arm| arm.set(false));
    assert!(prep_unwind.is_err());
    assert_eq!(
        ar.stack(),
        vec![AtomicRoute::Home {
            q: Some("init".into()),
        }],
        "failed page preparation during mixed go must not leak eager in-place query mutations"
    );

    // 2. Re-entrant `__same_page` returning `false` after mutating the stack (`pop` of `Item(1)`
    // and `Mid` down to `[Home]`): `go("/item/2?q=two")` must refresh its snapshot instead of
    // committing stale removed `EntryKey`s.
    ar.go("/item/1?q=one").expect("seed item 1");
    at.wait_settled();
    let ar_reenter = ar.clone();
    REENTER_ACTION.with(|slot| {
        *slot.borrow_mut() = Some(Box::new(move || {
            let _ = ar_reenter.pop();
            let _ = ar_reenter.pop();
        }));
    });
    ar.go("/item/2?q=two").expect("go diverging with re-entry");
    at.wait_settled();
    assert_eq!(
        ar.stack(),
        vec![
            AtomicRoute::Home { q: None },
            AtomicRoute::Mid,
            AtomicRoute::Item {
                id: HookId(2),
                q: Some("two".into()),
            },
        ]
    );
    assert_eq!(ar.pop(), Ok(true));
    at.wait_settled();
    assert_eq!(
        ar.stack(),
        vec![AtomicRoute::Home { q: None }, AtomicRoute::Mid],
        "Mid must have a fresh valid page on the navigator rather than a resurrected stale EntryKey"
    );

    // 3. Re-entrant `__same_page` returning `true` (`HookId(2) == HookId(2)`) after
    // mutating the stack inside `PartialEq::eq`: `go("/item/2?q=three")` refreshes
    // its snapshot instead of updating a removed `EntryKey` in place.
    ar.go("/item/2?q=two").expect("re-seed item 2");
    at.wait_settled();
    let ar_reenter_same = ar.clone();
    REENTER_ACTION.with(|slot| {
        *slot.borrow_mut() = Some(Box::new(move || {
            let _ = ar_reenter_same.pop();
        }));
    });
    ar.go("/item/2?q=three")
        .expect("go same-page with re-entry");
    at.wait_settled();
    assert_eq!(
        ar.stack(),
        vec![
            AtomicRoute::Home { q: None },
            AtomicRoute::Mid,
            AtomicRoute::Item {
                id: HookId(2),
                q: Some("three".into()),
            },
        ]
    );
    assert_eq!(ar.pop(), Ok(true));
    at.wait_settled();
    assert_eq!(
        ar.stack(),
        vec![AtomicRoute::Home { q: None }, AtomicRoute::Mid]
    );
    at.finish();
}

/// `Routable::back_stack` never synthesizes catch-all (`/:..name`) routes as
/// intermediate ancestors, even when marked `root`.
#[test]
pub(crate) fn catch_all_routes_are_excluded_from_synthesized_back_stacks() {
    #[derive(Routable, Debug, Clone, PartialEq)]
    enum WithCatchAll {
        #[route("/")]
        Home,
        #[route("/articles/:id")]
        Article { id: u32 },
        #[route("/:..segments")]
        NotFound { segments: Vec<String> },
    }
    assert_eq!(
        WithCatchAll::back_stack(&RoutePath::parse("/articles/42").expect("valid route path"))
            .expect("back stack synthesizes"),
        vec![WithCatchAll::Home, WithCatchAll::Article { id: 42 }],
    );
    assert_eq!(
        WithCatchAll::back_stack(&RoutePath::parse("/does/not/exist").expect("valid route path"))
            .expect("catch-all back stack synthesizes"),
        vec![
            WithCatchAll::Home,
            WithCatchAll::NotFound {
                segments: vec!["does".into(), "not".into(), "exist".into()],
            },
        ],
    );

    #[derive(Routable, Debug, Clone, PartialEq)]
    enum WithRootCatchAll {
        #[route("/")]
        Home,
        #[route("/articles/:id")]
        Article { id: u32 },
        #[route("/:..segments", root)]
        NotFound { segments: Vec<String> },
    }
    assert_eq!(
        WithRootCatchAll::back_stack(&RoutePath::parse("/articles/42").expect("valid route path"))
            .expect("back stack synthesizes"),
        vec![WithRootCatchAll::Home, WithRootCatchAll::Article { id: 42 }],
    );
}
