//! `RouteLink<R>`: its modes, its active state, and how a pointer, a key and a reader use it.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_foundation::trail::TRAIL_TARGET;
use flui_protocol::wire::Role;
use flui_testing::log_capture::{capture, disarm_interest_cache};
use flui_testing::scenario::find;
use flui_testing::scenario::matcher::{exists, focused};
use flui_view::Signal;
use flui_view::navigation::RoutePath;
use flui_widgets::prelude::*;
use flui_widgets::{
    Action, ActionOutcome, Actions, ActivateIntent, DefaultFocusTraversal, Guard, LinkMode,
    RouteLink, RouterError, Shortcuts, SingleActivator, Text,
};

use crate::common::article_routes::AppRoute;
use crate::common::settled_in_window;

/// Typed `RouteLink<R>` reports active state, navigates on tap in Push / Go /
/// Replace modes, passes `&mut EventContext` to `on_refused` so signal writes
/// work directly, and records an application handler in the window's trail.
#[test]
pub(crate) fn route_link_navigates_typed_routes_reports_active_and_refused() {
    #[derive(Clone, StatefulView)]
    struct HomeLinks {
        refused_seen: Rc<RefCell<Option<RouterError>>>,
    }

    struct HomeLinksState {
        refused_banner: Signal<String>,
    }

    impl StatefulView for HomeLinks {
        type State = HomeLinksState;
        fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
            HomeLinksState {
                refused_banner: ctx.signal(String::from("No refusal")),
            }
        }
    }

    impl ViewState<HomeLinks> for HomeLinksState {
        fn build(&self, view: &HomeLinks, ctx: &dyn BuildContext) -> impl IntoView {
            let banner = self.refused_banner.get(ctx);
            let sig = self.refused_banner;
            let rs = Rc::clone(&view.refused_seen);
            Column::new((
                Text::new(banner),
                RouteLink::new(AppRoute::Article { id: 5 }, Text::new("Go Article 5")),
                RouteLink::new(AppRoute::Article { id: 99 }, Text::new("Blocked Article"))
                    .on_refused(move |event_ctx, err| {
                        *rs.borrow_mut() = Some(err.clone());
                        sig.set(event_ctx, format!("Refused: {err}"))
                    }),
            ))
        }
    }

    let handle_cell: Rc<RefCell<Option<RouterHandle<AppRoute>>>> = Rc::default();
    let home_active = Rc::new(Cell::new(false));
    let article_active = Rc::new(Cell::new(false));
    let refused_seen = Rc::new(RefCell::new(None::<RouterError>));

    let hc = Rc::clone(&handle_cell);
    let ha = Rc::clone(&home_active);
    let aa = Rc::clone(&article_active);
    let rs = Rc::clone(&refused_seen);

    let router = Router::new(AppRoute::Home, move |route: &AppRoute, ctx| {
        *hc.borrow_mut() = Router::<AppRoute>::of(ctx).ok();
        ha.set(RouteLink::is_active(ctx, &AppRoute::Home));
        aa.set(RouteLink::is_active(ctx, &AppRoute::Article { id: 5 }));
        match route {
            AppRoute::Home => HomeLinks {
                refused_seen: Rc::clone(&rs),
            }
            .boxed(),
            AppRoute::Article { id } => {
                RouteLink::new(AppRoute::Help, Text::new(format!("Article {id} -> Help")))
                    .replace()
                    .boxed()
            }
            _ => Text::new("Other").boxed(),
        }
    })
    .guard(|nav| match nav.to() {
        AppRoute::Article { id: 99 } => Guard::Refuse,
        _ => Guard::Allow,
    });

    let mut t = settled_in_window(router, 400, 400);
    let r = handle_cell.borrow().clone().expect("router handle");
    assert!(home_active.get());
    assert!(!article_active.get());
    t.expect(&find::text("No refusal"), exists());

    // Tap the blocked link -> guard refuses, `on_refused` receives `&mut EventContext`
    // and writes `Signal<String>`, updating the UI banner immediately.
    t.tap(&find::text("Blocked Article"));
    t.wait_settled();
    assert_eq!(r.current(), Some(AppRoute::Home));
    assert_eq!(
        *refused_seen.borrow(),
        Some(RouterError::Refused {
            to: RoutePath::parse("/articles/99").expect("valid route path")
        })
    );
    t.expect(
        &find::text("Refused: the Router's guard refuses /articles/99"),
        exists(),
    );

    // Tap the allowed link -> pushes Article(5) AND records an application-level
    // DEBUG trail handler entry naming `AppRoute` (ADR-0496).
    disarm_interest_cache();
    let ((), log) = capture(|| {
        t.tap(&find::text("Go Article 5"));
    });
    t.wait_settled();
    assert_eq!(r.stack(), vec![AppRoute::Home, AppRoute::Article { id: 5 }]);
    assert!(!home_active.get());
    assert!(article_active.get());
    assert!(
        log.records().iter().any(|rec| {
            rec.target == TRAIL_TARGET
                && rec.level == tracing::Level::DEBUG
                && rec.message.contains("AppRoute")
        }),
        "RouteLink activation must record an application-typed DEBUG trail handler, got {log}"
    );

    // Tap the `.replace()` link on Article(5) -> replaces top with Help.
    t.tap(&find::text("Article 5 -> Help"));
    t.wait_settled();
    assert_eq!(r.stack(), vec![AppRoute::Home, AppRoute::Help]);
    t.finish();
}

/// `RouteLink` exposes focusable semantics and declines Space (`ActivateIntent`)
/// so Space neither activates the link nor bubbles to an enclosing control.
#[test]
pub(crate) fn route_link_exposes_focusable_semantics_and_declines_space() {
    let outer_activated = Rc::new(Cell::new(false));
    struct OuterActivate(Rc<Cell<bool>>);
    impl Action<ActivateIntent> for OuterActivate {
        fn invoke(
            &self,
            _ctx: &mut flui_view::EventContext<'_>,
            _intent: &ActivateIntent,
        ) -> ActionOutcome {
            self.0.set(true);
            ActionOutcome::Performed
        }
    }

    let oa = Rc::clone(&outer_activated);
    let link_router_handle: Rc<RefCell<Option<RouterHandle<AppRoute>>>> = Rc::default();
    let lrh = Rc::clone(&link_router_handle);
    let link_app = Actions::new(
        Shortcuts::new(Router::new(AppRoute::Home, move |route: &AppRoute, ctx| {
            *lrh.borrow_mut() = Router::<AppRoute>::of(ctx).ok();
            match route {
                AppRoute::Home => RouteLink::new(AppRoute::Article { id: 5 }, Text::new("Read"))
                    .mode(LinkMode::Push)
                    .boxed(),
                _ => Text::new("Article 5").boxed(),
            }
        }))
        .shortcut(SingleActivator::character(" "), ActivateIntent),
    )
    .action::<ActivateIntent>(OuterActivate(oa));

    let mut t = settled_in_window(DefaultFocusTraversal::new(link_app), 400, 400);
    t.press_keys(&["Tab"]);
    t.wait_settled();
    t.expect(&find::role(Role::Link).all().nth(0), focused());
    t.press_keys(&[" "]);
    t.wait_settled();
    let lr = link_router_handle.borrow().clone().expect("link router");
    assert_eq!(lr.stack(), vec![AppRoute::Home]);
    assert!(!outer_activated.get());
    t.finish();
}
