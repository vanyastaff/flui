//! `PageHandle::maybe_pop_with`: a pop the page may refuse, whose value comes
//! back unless the page left with it.

use flui_widgets::__test_access::LocalHistoryEntry;
use flui_widgets::{MaybePopped, PageError, RefusedPop};

use super::*;

/// `[Home]` with `route` over it, awaited, whose scope `vetoes` refuses.
fn refusing(route: Site, vetoes: &'static str) -> (Tester, Rc<App>) {
    let app = Rc::new(App::default());
    app.vetoes.set(Some(vetoes));
    let mut t = open(&app, vec![Home]);
    push(&mut t, &app, route);
    (t, app)
}

impl App {
    /// The page a caller asks: the one built last on the outer navigator.
    fn asker(&self) -> PageHandle {
        self.page.borrow().clone().expect("a page was built")
    }

    /// Ask that page to leave with `value`.
    fn ask<T: 'static>(&self, value: T) -> Result<MaybePopped<T>, PageError> {
        self.asker().maybe_pop_with(value)
    }

    fn refusal(&self, value: u32) -> (u32, Option<String>) {
        refusal(&self.asker(), value)
    }
}

/// The value and the panic's text of `page`'s refusal.
fn refusal(page: &PageHandle, value: u32) -> (u32, Option<String>) {
    match page.maybe_pop_with(value) {
        Ok(MaybePopped::Refused(refused)) => parts(refused),
        answer => panic!("not a refusal: {answer:?}"),
    }
}

fn parts(refused: RefusedPop<u32>) -> (u32, Option<String>) {
    let (value, panic) = refused.into_parts();
    let text = panic.and_then(|panic| panic.text().map(str::to_owned));
    (value, text)
}

/// Each scope of each kind of page, with the scopes that hear it refuse.
fn refusals() -> Vec<(Site, &'static str, &'static [&'static str])> {
    vec![
        (Picker, "outer", &["outer", "inner"]),
        (Picker, "inner", &["outer", "inner"]),
        (shop(), "inner", &["inner"]),
        (shop(), "outer", &["inner", "outer"]),
        (shelf(), "inner", &["inner"]),
        (shelf(), "shelf", &["inner", "shelf"]),
        (shelf(), "outer", &["inner", "shelf", "outer"]),
    ]
}

fn heard(names: &[&'static str], outcome: PopOutcome, value: u32) -> Vec<Heard> {
    let hear = |name: &&'static str| (*name, outcome, Some(value), false);
    names.iter().map(hear).collect()
}

#[test]
fn maybe_pop_with_hands_the_value_back_when_refused() {
    for (route, vetoes, hear) in refusals() {
        let (mut t, app) = refusing(route.clone(), vetoes);
        assert_eq!(app.refusal(7), (7, None), "{route:?}, {vetoes}");
        assert_eq!(
            app.take_heard(),
            heard(hear, PopOutcome::Refused, 7),
            "{route:?}, {vetoes}: the scopes read the value"
        );
        settle(&mut t);
        assert_eq!(app.router().stack(), [Home, route]);
        assert_eq!(app.value(), Poll::Pending, "nothing was delivered");
        // As a caller that asked the user does.
        assert_eq!(app.router().pop_with(7_u32), Ok(true));
        assert_eq!(app.value(), Poll::Ready(Some(7)));
    }
}

#[test]
fn maybe_pop_with_delivers_the_value_when_the_page_leaves() {
    for route in [Picker, shop(), shelf()] {
        let (mut t, app) = open_over(route.clone());
        assert!(matches!(app.ask(7_u32), Ok(MaybePopped::Popped)));
        assert_eq!(app.take_heard(), scopes_of(&route, Some(7)), "{route:?}");
        assert_eq!(app.value(), Poll::Ready(Some(7)), "{route:?}");
        settle(&mut t);
        assert_eq!(app.router().stack(), [Home]);
    }
}

#[test]
fn a_panicking_scope_in_a_refused_maybe_pop_with_hands_back_the_value_and_the_panic() {
    for (route, vetoes, hear) in refusals() {
        let (_t, app) = refusing(route.clone(), vetoes);
        *app.on_pop.borrow_mut() = Some(Box::new(|| panic!("the first scope")));
        let text = Some("the first scope".to_owned());
        assert_eq!(app.refusal(7), (7, text), "{route:?}, {vetoes}");
        assert_eq!(app.take_heard(), heard(hear, PopOutcome::Refused, 7));
        assert_eq!(app.refusal(8), (8, None), "the page hears the next one");
    }
}

#[test]
fn maybe_pop_with_from_its_own_refusal_is_busy() {
    for (route, vetoes, hear) in refusals() {
        let (_t, app) = refusing(route.clone(), vetoes);
        let asks = Rc::clone(&app);
        let asked = Rc::new(Cell::new(false));
        let done = Rc::clone(&asked);
        *app.on_pop.borrow_mut() = Some(Box::new(move || {
            assert!(matches!(asks.ask(8_u32), Ok(MaybePopped::Busy(8))));
            let page = asks.page.borrow().clone().expect("a page was built");
            assert!(!page.maybe_pop(), "nothing is asked");
            done.set(true);
        }));
        assert_eq!(app.refusal(7), (7, None), "{route:?}, {vetoes}");
        assert!(asked.get());
        assert_eq!(app.take_heard(), heard(hear, PopOutcome::Refused, 7));
        assert_eq!(app.router().stack(), [Home, route]);
    }
}

/// The Router's navigator asked past the page that refuses: it reaches that
/// page's scopes through the shell.
#[test]
fn a_shell_is_not_asked_while_a_page_inside_it_hears_a_refusal() {
    let (mut t, app) = refusing(shop(), "inner");
    push(&mut t, &app, shop());
    let asks = Rc::clone(&app);
    let asked = Rc::new(Cell::new(false));
    let done = Rc::clone(&asked);
    *app.on_pop.borrow_mut() = Some(Box::new(move || {
        assert!(!asks.navigator().maybe_pop(), "nothing is asked");
        done.set(true);
    }));
    assert_eq!(app.refusal(7), (7, None));
    assert!(asked.get());
    assert_eq!(app.take_heard(), heard(&["inner"], PopOutcome::Refused, 7));
    assert_eq!(app.router().stack(), [Home, shop(), shop()]);
}

#[test]
fn a_scope_that_pops_during_a_refusal_answers_popped_by_scope() {
    for (route, vetoes, hear) in refusals() {
        let (mut t, app) = refusing(route.clone(), vetoes);
        let router = app.router();
        *app.on_pop.borrow_mut() = Some(Box::new(move || {
            assert_eq!(router.pop_with(9_u32), Ok(true));
        }));
        match app.ask(7_u32) {
            Ok(MaybePopped::PoppedByScope(refused)) => assert_eq!(parts(refused), (7, None)),
            answer => panic!("{route:?}, {vetoes}: {answer:?}"),
        }
        // Every scope hears the refusal before one hears the pop.
        let mut told = heard(hear, PopOutcome::Refused, 7);
        told.extend(scopes_of(&route, Some(9)));
        assert_eq!(app.take_heard(), told, "{route:?}, {vetoes}");
        assert_eq!(app.value(), Poll::Ready(Some(9)), "the callback's value");
        settle(&mut t);
        assert_eq!(app.router().stack(), [Home]);
    }
}

#[test]
fn a_page_that_is_not_asked_hands_the_value_back() {
    // An entry of the page's own history goes in its place.
    let (mut t, app) = open_over(Picker);
    let own = app.own.borrow().clone().expect("a page was built");
    let _entry = own.add(LocalHistoryEntry::new());
    assert!(matches!(app.ask(7_u32), Ok(MaybePopped::NotAsked(7))));
    assert_eq!(app.take_heard(), []);
    assert_eq!(app.router().stack(), [Home, Picker]);

    // A popup covers it.
    let page = app.page.borrow().clone().expect("a page was built");
    push_popup(&mut t, &app);
    assert!(matches!(
        page.maybe_pop_with(7_u32),
        Ok(MaybePopped::NotAsked(7))
    ));
    assert_eq!(app.router().pop(), Ok(true));
    settle(&mut t);
    app.take_heard();

    // Another type than the page returns; then the page, now that the entry of
    // its history is gone; then a page that has left.
    let declared = flui_widgets::ResultType::of::<u32>();
    let asked = flui_widgets::ResultType::of::<bool>();
    let refused = PageError::ResultType { declared, asked };
    assert_eq!(page.maybe_pop_with(true).err(), Some(refused));
    assert_eq!(app.take_heard(), [], "refused before a scope hears");
    assert!(matches!(
        page.maybe_pop_with(7_u32),
        Ok(MaybePopped::Popped)
    ));
    settle(&mut t);
    assert_eq!(page.maybe_pop_with(7_u32).err(), Some(PageError::Gone));

    // The Router's last page.
    let app = Rc::new(App::default());
    let _t = open(&app, vec![Home]);
    assert!(matches!(app.ask(()), Ok(MaybePopped::NotAsked(()))));
}

/// The page an `Outlet` shows asks for the run's top entry, as its shell does.
#[test]
fn a_page_of_a_run_asks_as_its_shell_does() {
    for (route, vetoes, hear) in refusals() {
        if route == Picker {
            continue;
        }
        let (_t, app) = refusing(route.clone(), vetoes);
        let inner = app.inner.borrow().clone().expect("a page was built");
        assert_eq!(refusal(&inner, 7), (7, None), "{route:?}, {vetoes}");
        assert_eq!(app.take_heard(), heard(hear, PopOutcome::Refused, 7));
    }
    for route in [shop(), shelf()] {
        let (_t, app) = open_over(route.clone());
        let inner = app.inner.borrow().clone().expect("a page was built");
        assert!(matches!(
            inner.maybe_pop_with(true),
            Err(PageError::ResultType { .. })
        ));
        assert!(matches!(
            inner.maybe_pop_with(7_u32),
            Ok(MaybePopped::Popped)
        ));
        assert_eq!(app.take_heard(), scopes_of(&route, Some(7)));
        assert_eq!(app.value(), Poll::Ready(Some(7)));
    }
}

#[test]
fn a_popup_is_asked_as_a_page_is() {
    let asked = |vetoes| {
        let app = Rc::new(App::default());
        app.vetoes.set(vetoes);
        let mut t = open(&app, vec![Home]);
        push_popup(&mut t, &app);
        let popup = app.popup.borrow().clone().expect("a popup was built");
        (t, app, popup)
    };
    let names = ["outer", "inner"];
    let (_t, app, popup) = asked(Some("inner"));
    assert_eq!(refusal(&popup, 7), (7, None));
    assert_eq!(app.take_heard(), heard(&names, PopOutcome::Refused, 7));
    assert!(matches!(
        popup.maybe_pop_with(true),
        Err(PageError::ResultType { .. })
    ));
    assert_eq!(app.take_heard(), []);

    let (_t, app, popup) = asked(None);
    assert!(matches!(
        popup.maybe_pop_with(7_u32),
        Ok(MaybePopped::Popped)
    ));
    assert_eq!(app.take_heard(), heard(&names, PopOutcome::Popped, 7));
    assert_eq!(app.value(), Poll::Ready(Some(7)));
}

#[test]
fn a_panic_as_the_scopes_hear_a_pop_made_from_a_refusal_comes_back() {
    // One scope hears the refusal, so the panic is of one that hears the pop.
    let (_t, app) = refusing(shop(), "inner");
    let (router, next) = (app.router(), Rc::clone(&app));
    *app.on_pop.borrow_mut() = Some(Box::new(move || {
        assert_eq!(router.pop_with(9_u32), Ok(true));
        *next.on_pop.borrow_mut() = Some(Box::new(|| panic!("a later scope")));
    }));
    match app.ask(7_u32) {
        Ok(MaybePopped::PoppedByScope(refused)) => {
            assert_eq!(parts(refused), (7, Some("a later scope".to_owned())));
        }
        answer => panic!("{answer:?}"),
    }
    let mut told = heard(&["inner"], PopOutcome::Refused, 7);
    told.extend(scopes_of(&shop(), Some(9)));
    assert_eq!(app.take_heard(), told);
    assert_eq!(app.value(), Poll::Ready(Some(9)), "delivered all the same");
}

#[test]
fn a_panicking_scope_of_a_refused_maybe_pop_unwinds() {
    let (_t, app) = refusing(Picker, "outer");
    *app.on_pop.borrow_mut() = Some(Box::new(|| panic!("the first scope")));
    let page = app.asker();
    #[expect(
        clippy::disallowed_methods,
        reason = "ADR-0287: the test reads the panic the ask resumes"
    )]
    let panic = catch_unwind(AssertUnwindSafe(|| page.maybe_pop()))
        .expect_err("a bool has no place for the panic");
    assert_eq!(payload_text(panic.as_ref()), Some("the first scope"));
    let refusals = ["outer", "inner"].map(refused);
    assert_eq!(app.take_heard(), refusals, "the next scope heard it");
    assert!(page.maybe_pop(), "the veto handles the next one");
}

/// The entry above the one a shell without an `Outlet` shows has no page: it
/// has no scope to refuse, and leaves with the value.
#[test]
fn an_entry_no_page_shows_leaves_with_the_value() {
    let shell = Rc::new(RefCell::new(None));
    let seen = Rc::clone(&shell);
    let handle = Rc::new(RefCell::new(None));
    let router = Rc::clone(&handle);
    let mut t = Tester::mount(
        Router::new(Home, move |route: &Site, ctx: &dyn BuildContext| {
            if matches!(route, Site::Shop(_)) {
                *seen.borrow_mut() = PageHandle::of(ctx);
            }
            *router.borrow_mut() = Router::<Site>::of(ctx).ok();
            SizedBox::new(10.0, 10.0).boxed()
        })
        .restore(Restore::new(vec![Home, shop()])),
    );
    settle(&mut t);
    let router: RouterHandle<Site> = handle.borrow().clone().expect("a page was built");
    let sold = Site::Shop(Nested::new(Shop::Sold));
    let result = router.push_for_result::<bool>(sold).expect("the push");
    settle(&mut t);
    let shell = shell.borrow().clone().expect("the shell was built");
    assert!(matches!(
        shell.maybe_pop_with(true),
        Ok(MaybePopped::Popped)
    ));
    assert_eq!(result.try_take(), Some(Some(true)));
    assert_eq!(router.stack(), [Home, shop()]);
}
