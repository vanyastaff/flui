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
    /// Ask the page built last on the outer navigator to leave with `value`.
    fn ask<T: 'static>(&self, value: T) -> Result<MaybePopped<T>, PageError> {
        let page = self.page.borrow().clone().expect("a page was built");
        page.maybe_pop_with(value)
    }

    /// The value and the panic's text of a refusal.
    fn refusal(&self, value: u32) -> (u32, Option<String>) {
        match self.ask(value) {
            Ok(MaybePopped::Refused(refused)) => parts(refused),
            answer => panic!("not a refusal: {answer:?}"),
        }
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
        assert_eq!(app.router().stack(), [Home, route.clone()]);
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
    assert!(matches!(app.ask(7_u32), Ok(MaybePopped::Stayed(7))));
    assert_eq!(app.take_heard(), []);
    assert_eq!(app.router().stack(), [Home, Picker]);

    // A popup covers it.
    let page = app.page.borrow().clone().expect("a page was built");
    push_popup(&mut t, &app);
    assert!(matches!(
        page.maybe_pop_with(7_u32),
        Ok(MaybePopped::Stayed(7))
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
    assert!(matches!(app.ask(()), Ok(MaybePopped::Stayed(()))));
}
