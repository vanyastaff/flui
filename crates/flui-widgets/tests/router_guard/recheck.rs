//! `RouterHandle::recheck`: the guard asked again about the entries already on
//! the stack.
//!
//! # Scenarios
//!
//! A stack the guard admits stays, with its popup. The first entry it does not
//! admit leaves with those above it, whether its redirect is admitted, refused
//! or loops. A bottom entry it does not admit opens the floor, or leaves the
//! Router vacant, from which a later recheck opens the floor again. A run's
//! handle asks about the whole stack. Whatever fails or navigates during one,
//! what it refused has left.

use std::task::{Context, Poll, Waker};

use flui_foundation::Listenable;
use flui_widgets::{Recheck, RouteResult};

use super::*;

/// What a guard answers for an entry.
type Answer = fn(&AppRoute) -> Guard<AppRoute>;

/// An application on `stack` whose guard admits everything until the flag is
/// set, and then answers `answer`.
fn rechecked(stack: &[AppRoute], answer: Answer) -> (App, Rc<PageLog>, Rc<Cell<bool>>) {
    let signed_out = Rc::new(Cell::new(false));
    let reads = Rc::clone(&signed_out);
    let (app, page_log) = running(stack.to_vec(), move |navigation| {
        if reads.get() {
            answer(navigation.to())
        } else {
            Guard::Allow
        }
    });
    (app, page_log, signed_out)
}

fn resolved(result: RouteResult<u32>) -> Poll<Option<u32>> {
    let mut result = std::pin::pin!(result);
    let mut context = Context::from_waker(Waker::noop());
    result.as_mut().poll(&mut context)
}

/// Asks everyone but `Login` to sign in.
fn to_login(to: &AppRoute) -> Guard<AppRoute> {
    match to {
        Login => Guard::Allow,
        _ => Guard::Redirect(Login),
    }
}

#[test]
fn a_recheck_of_an_admitted_stack_moves_nothing() {
    let (mut app, page_log, _) = rechecked(&[Home, Admin, Users], to_login);
    let router = page_log.router();
    let told = Rc::new(Cell::new(0));
    let tells = Rc::clone(&told);
    let _listens = router.listen(Rc::new(move || tells.set(tells.get() + 1)));
    page_log.built.take();

    assert_eq!(router.recheck(), Ok(Recheck::Unchanged));
    app.settle();
    let causes = page_log.asked.take();
    assert_eq!(
        causes,
        [Home, Admin, Users].map(|to| (Some(Users), to, NavigationCause::Recheck))
    );
    assert_eq!(page_log.stack(), [Home, Admin, Users]);
    assert_eq!(told.get(), 0);
    assert!(page_log.built.borrow().is_empty());

    // With no guard there is nothing to ask.
    let page_log = Rc::new(PageLog::default());
    let pages = Rc::clone(&page_log);
    let unguarded = Router::new(Home, move |_: &AppRoute, ctx: &dyn BuildContext| {
        *pages.app.borrow_mut() = Router::<AppRoute>::of(ctx).ok();
        SizedBox::new(10.0, 10.0).boxed()
    });
    let _app = App::open(None, &unguarded);
    assert_eq!(page_log.router().recheck(), Ok(Recheck::Unchanged));
}

#[test]
fn recheck_cuts_the_stack_below_the_first_refused_entry() {
    let (mut app, page_log, signed_out) = rechecked(&[Home], |to| match to {
        Admin => Guard::Refuse,
        _ => Guard::Allow,
    });
    let router = page_log.router();
    let page = Page { n: 1 };
    let stays = router.push_for_result::<u32>(page.clone());
    let refused = router.push_for_result::<u32>(Admin).expect("admitted");
    let above = router.push_for_result::<u32>(Users).expect("admitted");
    app.settle();
    let told = Rc::new(Cell::new(0));
    let tells = Rc::clone(&told);
    let _listens = router.listen(Rc::new(move || tells.set(tells.get() + 1)));
    page_log.asked.take();

    signed_out.set(true);
    assert_eq!(router.recheck(), Ok(Recheck::Cut));
    assert_eq!(page_log.stack(), [Home, page.clone()]);
    app.settle();
    assert_eq!(
        page_log.asked(),
        [Home, page, Admin],
        "`Users` leaves unasked, though the guard admits it"
    );
    assert_eq!(told.get(), 1, "one edit");
    assert_eq!(resolved(refused), Poll::Ready(None));
    assert_eq!(resolved(above), Poll::Ready(None));
    assert_eq!(resolved(stays.expect("admitted")), Poll::Pending);
}

#[test]
fn recheck_goes_where_the_first_entry_is_redirected() {
    let (mut app, page_log, signed_out) = rechecked(&[Home, Admin, Users], |to| match to {
        Admin | Users => Guard::Redirect(Login),
        _ => Guard::Allow,
    });
    let router = page_log.router();
    signed_out.set(true);
    assert_eq!(router.recheck(), Ok(Recheck::Redirected));
    app.settle();
    assert_eq!(page_log.stack(), [Home, Login]);
    let asked = page_log.asked.take();
    assert!(asked.iter().all(|ask| ask.2 == NavigationCause::Recheck));
    let asked: Vec<AppRoute> = asked.into_iter().map(|ask| ask.1).collect();
    assert_eq!(asked, [Home, Admin, Login]);
}

#[test]
fn recheck_drops_a_redirected_entry_whose_target_is_refused() {
    let (mut app, page_log, signed_out) = rechecked(&[Home, Admin, Users], |to| match to {
        Admin => Guard::Redirect(Page { n: 1 }),
        Page { .. } => Guard::Refuse,
        _ => Guard::Allow,
    });
    signed_out.set(true);
    assert_eq!(page_log.router().recheck(), Ok(Recheck::Cut));
    app.settle();
    assert_eq!(page_log.stack(), [Home]);
}

#[test]
fn recheck_drops_a_redirected_entry_whose_target_loops() {
    let to_itself: Answer = |to| match to {
        Admin => Guard::Redirect(Admin),
        _ => Guard::Allow,
    };
    let there_and_back: Answer = |to| match to {
        Admin => Guard::Redirect(Page { n: 1 }),
        Page { .. } => Guard::Redirect(Admin),
        _ => Guard::Allow,
    };
    for (answer, chain) in [
        (to_itself, r#"["/admin", "/admin"]"#),
        (there_and_back, r#"["/admin", "/page/1", "/admin"]"#),
    ] {
        let (mut app, page_log, signed_out) = rechecked(&[Home, Admin, Users], answer);
        signed_out.set(true);
        let (answered, log) = log_capture::capture(|| page_log.router().recheck());
        assert_eq!(answered, Ok(Recheck::Cut));
        assert_eq!(log.count_containing(chain), 1, "{chain}: {log}");
        app.settle();
        assert_eq!(page_log.stack(), [Home], "{chain}");
    }
}

#[test]
fn recheck_of_a_refused_bottom_opens_the_floor() {
    // The floor, `Home`, is admitted.
    let (mut app, page_log, signed_out) = rechecked(&[Admin, Users], |to| match to {
        Admin => Guard::Redirect(Login),
        _ => Guard::Allow,
    });
    signed_out.set(true);
    assert_eq!(page_log.router().recheck(), Ok(Recheck::Floor));
    app.settle();
    assert_eq!(page_log.stack(), [Home]);
    assert_eq!(page_log.built.borrow().last(), Some(&Home));

    // It is protected too, and a page the guard admits stands above it.
    let (mut app, page_log, signed_out) = rechecked(&[Home, Login], to_login);
    signed_out.set(true);
    assert_eq!(page_log.router().recheck(), Ok(Recheck::Floor));
    app.settle();
    assert_eq!(page_log.stack(), [Login]);
    assert_eq!(
        page_log.router().pop(),
        Ok(false),
        "Back finds no page below"
    );
}

#[test]
fn recheck_of_a_looping_floor_answers_vacant() {
    let (mut app, page_log, signed_out) = rechecked(&[Home, Admin], |_| Guard::Redirect(Home));
    let router = page_log.router();
    let result = router.push_for_result::<u32>(Users).expect("admitted");
    app.settle();
    signed_out.set(true);
    for _ in 0..2 {
        let (answered, log) = log_capture::capture(|| router.recheck());
        assert_eq!(answered, Ok(Recheck::Vacant));
        assert_eq!(log.count_containing(VACANT), 1, "{log}");
        app.settle();
        assert_eq!(router.stack(), []);
        assert_eq!(router.location(), None);
        assert!(!router.can_pop());
        assert_eq!(router.pop(), Ok(false));
    }
    assert_eq!(resolved(result), Poll::Ready(None));

    // Signed in again, the floor opens in place of the blank page.
    signed_out.set(false);
    page_log.built.take();
    assert_eq!(router.recheck(), Ok(Recheck::Floor));
    app.settle();
    assert_eq!(router.stack(), [Home]);
    assert_eq!(page_log.built.take(), [Home]);
    assert_eq!(router.push(Login), Ok(()));
    app.settle();
    assert_eq!(router.pop(), Ok(true));
}

#[test]
fn a_recheck_takes_the_pages_that_left_off_the_screen() {
    // Admits all, then sends all to `Login`, then refuses all.
    let mode = Rc::new(Cell::new(0));
    let reads = Rc::clone(&mode);
    let mounted = Rc::new(());
    let (page_log, held) = (Rc::new(PageLog::default()), Rc::clone(&mounted));
    let sees = Rc::clone(&page_log);
    let view = Router::new(Admin, move |_: &AppRoute, ctx: &dyn BuildContext| {
        *sees.app.borrow_mut() = Router::<AppRoute>::of(ctx).ok();
        let held = Rc::clone(&held);
        ValueListenableBuilder::new(
            Rc::new(ValueNotifier::new(())) as Rc<dyn ValueListenable<()>>,
            move |_ctx, (), _child| {
                assert_eq!(*held, (), "captured");
                SizedBox::new(1.0, 1.0).boxed()
            },
        )
        .boxed()
    })
    .restore(Restore::new(vec![Home, Admin]))
    .guard(move |navigation| match reads.get() {
        0 => Guard::Allow,
        1 => to_login(navigation.to()),
        _ => Guard::Refuse,
    });
    let mut app = App::open(None, &view);
    let (router, one) = (page_log.router(), Rc::strong_count(&mounted));
    mode.set(1);
    assert_eq!(router.recheck(), Ok(Recheck::Floor));
    app.settle();
    let left = Rc::strong_count(&mounted);
    assert!(left < one, "of two pages one is left");
    mode.set(2);
    assert_eq!(router.recheck(), Ok(Recheck::Vacant));
    app.settle();
    assert!(Rc::strong_count(&mounted) < left, "and then none");
}

#[test]
fn a_runs_handle_rechecks_the_whole_stack() {
    let (mut app, page_log, signed_out) = rechecked(
        &[Home, shop(ShopRoute::Front), shop(ShopRoute::Vip)],
        |to| match to {
            AppRoute::Shop(shop) if **shop == ShopRoute::Vip => Guard::Refuse,
            Admin => Guard::Refuse,
            _ => Guard::Allow,
        },
    );
    let shop_handle = page_log
        .shop
        .borrow()
        .clone()
        .expect("the outlet built a page");
    let router = page_log.router();
    assert_eq!(router.push(Admin), Ok(()));
    app.settle();
    signed_out.set(true);
    // `Admin` covers the run, and no other edit of it runs.
    assert_eq!(shop_handle.pop(), Err(RouterError::NotCurrent));
    assert_eq!(shop_handle.recheck(), Ok(Recheck::Cut));
    app.settle();
    assert_eq!(page_log.stack(), [Home, shop(ShopRoute::Front)]);
    let pages = page_log.shop_pages.borrow().clone();
    let front = pages.iter().find(|(route, _)| *route == ShopRoute::Front);
    let bottom = &front.expect("the front page was built").1;
    assert!(bottom.is_current(), "the Outlet shows it again");
    assert_eq!(router.go("/"), Ok(()));
    app.settle();
    assert_eq!(shop_handle.recheck(), Err(RouterError::Disposed));
}

#[test]
fn a_recheck_cut_takes_the_popup_of_the_page_that_leaves() {
    let page: Rc<RefCell<Option<PageHandle>>> = Rc::default();
    let (page_log, pages) = (Rc::new(PageLog::default()), Rc::clone(&page));
    let (sees, protects) = (Rc::clone(&page_log), Rc::new(Cell::new(false)));
    let reads = Rc::clone(&protects);
    let view = Router::new(Home, move |route: &AppRoute, ctx: &dyn BuildContext| {
        *sees.app.borrow_mut() = Router::<AppRoute>::of(ctx).ok();
        if *route == Admin {
            *pages.borrow_mut() = PageHandle::of(ctx);
        }
        SizedBox::new(10.0, 10.0).boxed()
    })
    .restore(Restore::new(vec![Home, Admin]))
    .guard(move |navigation| match navigation.to() {
        Admin if reads.get() => Guard::Refuse,
        _ => Guard::Allow,
    });
    let mut app = App::open(None, &view);
    let admin = page.borrow().clone().expect("the page was built");
    let popup = || {
        let popup = PopupRoute::<u32>::new(|_, _, _| SizedBox::new(5.0, 5.0).boxed());
        admin.push_popup(popup).expect("the page is current")
    };
    let popup = popup();
    app.settle();
    let router = page_log.router();
    assert_eq!(router.recheck(), Ok(Recheck::Unchanged));
    app.settle();
    let mut popup = std::pin::pin!(popup);
    let mut context = Context::from_waker(Waker::noop());
    assert!(popup.as_mut().poll(&mut context).is_pending(), "it stays");
    protects.set(true);
    assert_eq!(router.recheck(), Ok(Recheck::Cut));
    app.settle();
    assert!(popup.as_mut().poll(&mut context).is_ready());
    assert_eq!(page_log.stack(), [Home]);
    assert_eq!(router.pop(), Ok(false));
}

/// A popup under the pages that leave covers the page the cut comes down to, and goes as it does in
/// a `go`; the same popup is back after a pop of the page over it.
#[test]
fn a_recheck_cut_takes_the_popup_of_the_page_it_comes_down_to() {
    for by_pop in [true, false] {
        let page: Rc<RefCell<Option<PageHandle>>> = Rc::default();
        let (page_log, pages) = (Rc::new(PageLog::default()), Rc::clone(&page));
        let (sees, protects) = (Rc::clone(&page_log), Rc::new(Cell::new(false)));
        let reads = Rc::clone(&protects);
        let view = Router::new(Home, move |route: &AppRoute, ctx: &dyn BuildContext| {
            *sees.app.borrow_mut() = Router::<AppRoute>::of(ctx).ok();
            if *route == Home {
                *pages.borrow_mut() = PageHandle::of(ctx);
            }
            SizedBox::new(10.0, 10.0).boxed()
        })
        .guard(move |navigation| match navigation.to() {
            Admin if reads.get() => Guard::Refuse,
            _ => Guard::Allow,
        });
        let mut app = App::open(None, &view);
        let home = page.borrow().clone().expect("the page was built");
        let popup = PopupRoute::<u32>::new(|_, _, _| SizedBox::new(5.0, 5.0).boxed());
        let popup = home.push_popup(popup).expect("the page is current");
        app.settle();
        let router = page_log.router();
        router.push(Admin).expect("admitted");
        app.settle();
        if by_pop {
            assert_eq!(router.pop(), Ok(true));
        } else {
            protects.set(true);
            assert_eq!(router.recheck(), Ok(Recheck::Cut));
        }
        app.settle();
        assert_eq!(page_log.stack(), [Home]);
        let mut popup = std::pin::pin!(popup);
        let left = popup.as_mut().poll(&mut Context::from_waker(Waker::noop()));
        assert_eq!(left.is_pending(), by_pop, "by a pop: {by_pop}");
        assert_eq!(home.is_current(), !by_pop, "by a pop: {by_pop}");
    }
}

/// An application on `[Home, Admin, Users]`, all admitted until the flag is set,
/// and the pages it built. The page of `scoped` panics as it pops.
struct Scoped {
    app: App,
    page_log: Rc<PageLog>,
    signed_out: Rc<Cell<bool>>,
    pages: Rc<RefCell<Vec<(AppRoute, PageHandle)>>>,
}

impl Scoped {
    fn open(scoped: Option<AppRoute>, answer: Answer) -> Self {
        let (page_log, signed_out) = (Rc::new(PageLog::default()), Rc::new(Cell::new(false)));
        let pages: Rc<RefCell<Vec<(AppRoute, PageHandle)>>> = Rc::default();
        let (sees, reads, built) = (
            Rc::clone(&page_log),
            Rc::clone(&signed_out),
            Rc::clone(&pages),
        );
        let view = Router::new(Home, move |route: &AppRoute, ctx: &dyn BuildContext| {
            *sees.app.borrow_mut() = Router::<AppRoute>::of(ctx).ok();
            let page = PageHandle::of(ctx).map(|page| (route.clone(), page));
            built.borrow_mut().extend(page);
            let square = SizedBox::new(10.0, 10.0);
            if scoped.as_ref() == Some(route) {
                PopScope::new(square)
                    .on_pop_invoked(|_ctx, _| fails())
                    .boxed()
            } else {
                square.boxed()
            }
        })
        .restore(Restore::new(vec![Home, Admin, Users]))
        .guard(move |navigation| {
            if reads.get() {
                answer(navigation.to())
            } else {
                Guard::Allow
            }
        });
        let app = App::open(None, &view);
        Self {
            app,
            page_log,
            signed_out,
            pages,
        }
    }

    fn page(&self, of: &AppRoute) -> PageHandle {
        let pages = self.pages.borrow();
        let page = pages.iter().find(|(route, _)| route == of);
        page.expect("the page was built").1.clone()
    }

    /// Sign out and recheck, which panics.
    fn recheck_fails(&mut self) {
        self.signed_out.set(true);
        let router = self.page_log.router();
        let failed = flui_foundation::panic::catch(|| router.recheck());
        assert!(failed.is_err(), "the panic reaches the caller");
    }
}

fn fails() {
    panic!("the page's code fails");
}

fn no_admin(to: &AppRoute) -> Guard<AppRoute> {
    match to {
        Admin | Users => Guard::Refuse,
        _ => Guard::Allow,
    }
}

#[test]
fn a_page_that_fails_as_it_leaves_leaves_no_refused_page_behind() {
    let mut scoped = Scoped::open(Some(Users), no_admin);
    scoped.recheck_fails();
    assert_eq!(scoped.page_log.stack(), [Home]);
    // Nothing is left to refuse, and the pages the panic left go.
    assert_eq!(scoped.page_log.router().recheck(), Ok(Recheck::Unchanged));
    scoped.app.settle();
    assert!(scoped.page(&Home).is_current());
}

#[test]
fn a_popup_that_fails_as_a_recheck_dismisses_it_keeps_no_refused_entry() {
    let mut scoped = Scoped::open(None, no_admin);
    let popup = PopupRoute::<()>::new(|_, _, _| {
        PopScope::new(SizedBox::new(5.0, 5.0))
            .on_pop_invoked(|_ctx, _| fails())
            .boxed()
    });
    let popup = scoped
        .page(&Users)
        .push_popup(popup)
        .expect("it is current");
    scoped.app.settle();
    scoped.recheck_fails();
    assert_eq!(scoped.page_log.stack(), [Home]);
    assert_eq!(scoped.page_log.router().recheck(), Ok(Recheck::Unchanged));
    scoped.app.settle();
    assert!(scoped.page(&Home).is_current());
    drop(popup);
}

#[test]
fn a_guard_that_fails_after_a_recheck_cut_leaves_the_cut_stack() {
    // It fails on where it redirects `Admin`.
    let mut scoped = Scoped::open(None, |to| match to {
        Admin => Guard::Redirect(Login),
        Login => panic!("the guard fails"),
        _ => Guard::Allow,
    });
    scoped.recheck_fails();
    scoped.app.settle();
    assert_eq!(scoped.page_log.stack(), [Home]);
    assert!(scoped.page(&Home).is_current());

    // It refuses the bottom entry, then fails on the floor.
    let mut scoped = Scoped::open(None, |to| match to {
        Home => panic!("the guard fails"),
        _ => Guard::Allow,
    });
    scoped.recheck_fails();
    assert_eq!(
        scoped.page_log.stack(),
        [Home, Admin, Users],
        "nothing was decided"
    );

    let (mut app, page_log) = running(vec![shop(ShopRoute::Front)], |navigation| {
        assert!(navigation.cause() != NavigationCause::Floor, "it fails");
        Guard::Refuse
    });
    let router = page_log.router();
    let front = page_log.shop_pages.borrow()[0].1.clone();
    assert!(front.is_current());
    assert!(flui_foundation::panic::catch(|| router.recheck()).is_err());
    app.settle();
    assert_eq!(router.stack(), []);
    assert!(!front.is_current(), "the blank page is shown");
}

#[test]
fn a_page_pushed_as_a_recheck_dismisses_a_popup_stays() {
    let mut scoped = Scoped::open(None, no_admin);
    let router = scoped.page_log.router();
    let (pushes, answers) = (router.clone(), Rc::new(Cell::new(None)));
    let answered = Rc::clone(&answers);
    let popup = PopupRoute::<()>::new(move |_, _, _| {
        let (pushes, answered) = (pushes.clone(), Rc::clone(&answered));
        PopScope::new(SizedBox::new(5.0, 5.0))
            .on_pop_invoked(move |_ctx, _| {
                let edits = (pushes.push(Users).is_ok(), pushes.push(Login).is_ok());
                answered.set(Some(edits));
            })
            .boxed()
    });
    let popup = scoped
        .page(&Users)
        .push_popup(popup)
        .expect("it is current");
    scoped.app.settle();
    scoped.signed_out.set(true);
    assert_eq!(router.recheck(), Ok(Recheck::Cut));
    scoped.app.settle();
    assert_eq!(answers.get(), Some((false, true)), "`Users` is refused");
    assert_eq!(scoped.page_log.stack(), [Home, Login]);
    assert!(scoped.page(&Login).is_current());
    drop(popup);
}

/// A popup whose code runs `popped` as it is popped, or nothing.
fn popup_that(popped: Option<Rc<dyn Fn()>>) -> PopupRoute<u32> {
    PopupRoute::new(move |_, _, _| {
        let square = SizedBox::new(5.0, 5.0);
        let Some(popped) = popped.clone() else {
            return square.boxed();
        };
        PopScope::new(square)
            .on_pop_invoked(move |_ctx, _| popped())
            .boxed()
    })
}

#[test]
fn a_recheck_cut_in_a_run_takes_every_popup_of_the_page() {
    let (front, vip) = (shop(ShopRoute::Front), shop(ShopRoute::Vip));
    for pushes in [false, true] {
        let (mut app, page_log, signed_out) =
            rechecked(&[Home, front.clone(), vip.clone()], |to| match to {
                AppRoute::Shop(shop) if **shop == ShopRoute::Vip => Guard::Refuse,
                _ => Guard::Allow,
            });
        let router = page_log.router();
        let page = |of: ShopRoute| {
            let pages = page_log.shop_pages.borrow();
            let page = pages.iter().rfind(|(route, _)| *route == of);
            page.expect("the page was built").1.clone()
        };
        let vip_page = page(ShopRoute::Vip);
        // Both open above the shell. The one on top goes first, and fails, or
        // pushes a page over the other.
        let below = vip_page.push_popup(popup_that(None)).expect("current");
        app.settle();
        let pushed = router.clone();
        let popped: Rc<dyn Fn()> = Rc::new(move || {
            if pushes {
                assert_eq!(pushed.push(Login), Ok(()));
            } else {
                fails();
            }
        });
        let above = vip_page.push_popup(popup_that(Some(popped)));
        let above = above.expect("current");
        app.settle();
        signed_out.set(true);
        let answered = flui_foundation::panic::catch(|| router.recheck());
        app.settle();
        assert_eq!(resolved(above), Poll::Ready(None));
        assert_eq!(resolved(below), Poll::Ready(None), "it goes too");
        if pushes {
            assert_eq!(answered.expect("nothing fails"), Ok(Recheck::Cut));
            assert_eq!(page_log.stack(), [Home, front.clone(), Login]);
            assert_eq!(router.pop(), Ok(true));
            app.settle();
        } else {
            assert!(answered.is_err());
        }
        assert_eq!(page_log.stack(), [Home, front.clone()]);
        assert!(page(ShopRoute::Front).is_current());
    }
}

#[test]
fn a_page_pushed_as_the_whole_stack_leaves_stands_in_for_the_floor() {
    let mut scoped = Scoped::open(None, to_login);
    let router = scoped.page_log.router();
    let pushes = router.clone();
    let popped: Rc<dyn Fn()> = Rc::new(move || assert_eq!(pushes.push(Page { n: 1 }), Ok(())));
    let popup = scoped.page(&Users).push_popup(popup_that(Some(popped)));
    let popup = popup.expect("current");
    scoped.app.settle();
    scoped.signed_out.set(true);
    // The guard sends the pushed page to `Login`, which stays the one page.
    assert_eq!(router.recheck(), Ok(Recheck::Cut));
    scoped.app.settle();
    assert_eq!(resolved(popup), Poll::Ready(None));
    assert_eq!(router.stack(), [Login]);
    assert!(scoped.page(&Login).is_current());
    assert_eq!(router.pop(), Ok(false));
}

#[test]
fn a_waker_that_fails_as_the_whole_stack_leaves_keeps_no_page() {
    struct Fails;
    impl std::task::Wake for Fails {
        fn wake(self: std::sync::Arc<Self>) {
            panic!("the waker fails");
        }
    }
    let mut scoped = Scoped::open(None, |to| match to {
        Login => Guard::Allow,
        _ => Guard::Refuse,
    });
    let router = scoped.page_log.router();
    let result = router.push_for_result::<u32>(Page { n: 1 });
    scoped.app.settle();
    let mut result = std::pin::pin!(result.expect("admitted"));
    let waker = Waker::from(std::sync::Arc::new(Fails));
    let mut context = Context::from_waker(&waker);
    assert!(result.as_mut().poll(&mut context).is_pending());

    scoped.recheck_fails();
    assert_eq!(router.stack(), []);
    assert_eq!(router.push(Login), Ok(()));
    scoped.app.settle();
    assert_eq!(router.stack(), [Login]);
    assert!(scoped.page(&Login).is_current());
    let back = scoped.app.navigate(NavigationOp::Pop);
    assert_eq!(back, Err(NavigationRefused::NothingToPop));
    assert_eq!(router.stack(), [Login]);
}

#[test]
fn a_recheck_from_the_guard_or_of_a_router_gone_is_an_error() {
    let inside: Rc<RefCell<Option<Result<Recheck, RouterError>>>> = Rc::default();
    let router: Rc<RefCell<Option<RouterHandle<AppRoute>>>> = Rc::default();
    let (answers, asks) = (Rc::clone(&inside), Rc::clone(&router));
    let (app, page_log) = running(vec![Home], move |_| {
        let router = asks.borrow().clone();
        *answers.borrow_mut() = router.map(|router| router.recheck());
        Guard::Allow
    });
    router.replace(Some(page_log.router()));
    assert_eq!(page_log.router().recheck(), Ok(Recheck::Unchanged));
    assert_eq!(inside.take(), Some(Err(RouterError::InGuard)));
    let handle = page_log.router();
    drop(router.take());
    drop(app);
    assert_eq!(handle.recheck(), Err(RouterError::Disposed));
}
