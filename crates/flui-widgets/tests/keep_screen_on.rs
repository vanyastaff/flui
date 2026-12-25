//! `KeepScreenOn` holds the screen of the window it is presented in for as long
//! as its child is shown, through a headless host's window.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use flui_foundation::{ChangeNotifier, Listenable};
use flui_testing::host::{HeadlessHost, HeadlessWindow};
use flui_widgets::prelude::*;
use flui_widgets::{AnimatedBuilder, InsertPosition};

const FRAME: Duration = Duration::from_millis(16);

/// A host showing what `build` builds, and what builds it again.
fn shown(build: impl Fn() -> BoxedView + 'static) -> (HeadlessHost, Rc<ChangeNotifier>) {
    let changed = Rc::new(ChangeNotifier::new());
    let app = AnimatedBuilder::new(Rc::clone(&changed) as Rc<dyn Listenable>, build);
    let mut host = HeadlessHost::new(HeadlessWindow::new(64, 64));
    host.attach(&app).expect("a fresh window");
    let _ = host.pump(FRAME);
    (host, changed)
}

/// The next frame, and whether the window keeps its screen on after it.
fn stays_on(host: &mut HeadlessHost) -> bool {
    let _ = host.pump(FRAME);
    host.window().keeps_screen_on()
}

fn film() -> KeepScreenOn {
    KeepScreenOn::new(SizedBox::shrink())
}

#[test]
fn the_screen_stays_on_while_the_widget_is_mounted_and_enabled() {
    let film_of: Rc<Cell<Option<bool>>> = Rc::new(Cell::new(Some(false)));
    let given = Rc::clone(&film_of);
    let (mut host, changed) = shown(move || match given.get() {
        Some(playing) => film().enabled(playing).boxed(),
        None => SizedBox::shrink().boxed(),
    });
    assert!(!host.window().keeps_screen_on(), "paused from the start");
    for (film, on) in [
        (Some(true), true),
        (Some(false), false),
        (Some(true), true),
        (None, false),
    ] {
        film_of.set(film);
        changed.notify_listeners();
        assert_eq!(stays_on(&mut host), on, "{film:?}");
    }
}

/// A film in the tab that is not in front keeps nothing on, and does again once
/// its tab is.
#[test]
fn a_hidden_tab_lets_the_screen_go() {
    let tab = Rc::new(Cell::new(0));
    let given = Rc::clone(&tab);
    let (mut host, changed) = shown(move || {
        IndexedStack::new(vec![film().boxed(), SizedBox::shrink().boxed()])
            .index(Some(given.get()))
            .boxed()
    });
    assert!(host.window().keeps_screen_on());
    for (index, on) in [(1, false), (0, true)] {
        tab.set(index);
        changed.notify_listeners();
        assert_eq!(stays_on(&mut host), on, "tab {index}");
    }
}

/// A film mounted in a tab that was never in front waits for the tab.
#[test]
fn a_film_mounted_out_of_sight_keeps_nothing_on() {
    let tab = Rc::new(Cell::new(1));
    let given = Rc::clone(&tab);
    let (mut host, changed) = shown(move || {
        IndexedStack::new(vec![film().boxed(), SizedBox::shrink().boxed()])
            .index(Some(given.get()))
            .boxed()
    });
    assert!(!host.window().keeps_screen_on());
    tab.set(0);
    changed.notify_listeners();
    assert!(stays_on(&mut host));
}

#[derive(Routable, Debug, Clone, PartialEq)]
enum Page {
    #[route("/")]
    Film,
    #[route("/about")]
    About,
}

/// A router's page, which its route shows or hides itself, is covered by the
/// page pushed over it.
#[test]
fn a_route_under_another_lets_the_screen_go() {
    let router: Rc<RefCell<Option<RouterHandle<Page>>>> = Rc::default();
    let given = Rc::clone(&router);
    let (mut host, _) = shown(move || {
        let captured = Rc::clone(&given);
        Router::new(Page::Film, move |page: &Page, ctx: &dyn BuildContext| {
            *captured.borrow_mut() = Router::<Page>::of(ctx).ok();
            match page {
                Page::Film => film().boxed(),
                Page::About => SizedBox::shrink().boxed(),
            }
        })
        .boxed()
    });
    let settled = |host: &mut HeadlessHost| {
        for _ in 0..60 {
            let _ = host.pump(FRAME);
        }
        stays_on(host)
    };
    assert!(settled(&mut host));
    let router = router.borrow().clone().expect("the router built a page");
    router.push(Page::About).expect("the router takes the push");
    assert!(!settled(&mut host), "covered");
    let window = host.primary_window();
    assert!(host.simulate_system_back(window));
    assert!(settled(&mut host), "uncovered");
}

/// A page under an opaque one stays mounted, as a navigator keeps it, and lets
/// the screen go until it is uncovered.
#[test]
fn a_page_under_another_lets_the_screen_go() {
    let pages = OverlayHandle::new();
    let page = OverlayEntry::new(|_ctx| film().boxed());
    page.set_maintain_state(true);
    pages.insert(&page, &InsertPosition::Top);
    let shown_pages = pages.clone();
    let (mut host, _) = shown(move || Overlay::new(shown_pages.clone()).boxed());
    assert!(host.window().keeps_screen_on());

    let above = OverlayEntry::new(|_ctx| SizedBox::shrink().boxed());
    above.set_opaque(true);
    pages.insert(&above, &InsertPosition::Top);
    assert!(!stays_on(&mut host), "covered");
    above.remove();
    assert!(stays_on(&mut host), "uncovered");
}

/// Out of sight, the window itself lets the screen go.
#[test]
fn a_covered_window_lets_the_screen_go() {
    let (mut host, _) = shown(|| film().boxed());
    let window = host.primary_window();
    for (occluded, on) in [(true, false), (false, true)] {
        host.set_window_occluded(window, occluded);
        assert_eq!(stays_on(&mut host), on, "occluded: {occluded}");
    }
}
