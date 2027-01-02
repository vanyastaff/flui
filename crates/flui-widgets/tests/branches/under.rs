//! Tabs under a prefix of their own, over the page their location puts under them.

use flui_interaction::focus::FocusNode;
use flui_widgets::Focus;

use super::*;

#[derive(Routable, Debug, Clone, PartialEq)]
enum Site {
    #[route("/")]
    Home,
    #[route("/about")]
    About,
    #[nest("/app", branches)]
    Tabs(Nested<SiteTab>),
}

#[derive(Routable, Debug, Clone, PartialEq)]
enum SiteTab {
    #[nest("/")]
    Feed(Nested<PageRoute>),
    #[nest("/search")]
    Search(Nested<PageRoute>),
}

/// The tabs' page stays with the pages of every tab as a `go` puts another page
/// under it, and that one is there once the tabs leave.
#[test]
fn a_go_that_puts_another_page_under_the_tabs_keeps_their_pages() {
    let page_log = Rc::new(PageLog::default());
    let router: Rc<RefCell<Option<RouterHandle<Site>>>> = Rc::default();
    let home = FocusNode::new();
    let page = {
        let field = Rc::clone(&home);
        let (page_log, router) = (Rc::clone(&page_log), Rc::clone(&router));
        move |route: &Site, ctx: &dyn BuildContext| {
            *router.borrow_mut() = Router::<Site>::of(ctx).ok();
            let named = |name: &str| Mounted {
                name: name.into(),
                page_log: Rc::clone(&page_log),
            };
            match route {
                Site::Home => Focus::new(named("home"))
                    .focus_node(Rc::clone(&field))
                    .autofocus(true)
                    .boxed(),
                Site::About => named("about").boxed(),
                Site::Tabs(_) => {
                    let page_log = Rc::clone(&page_log);
                    Branches::new(move |tab: &SiteTab, _: &dyn BuildContext| match tab {
                        SiteTab::Feed(_) => pages(&page_log, "feed"),
                        SiteTab::Search(_) => pages(&page_log, "search"),
                    })
                    .boxed()
                }
            }
        }
    };
    let window = TestWindow::new(WindowSpec::new(200, 200));
    let mut t = Tester::mount_in(Router::new(Site::Home, page), window);
    let router = || router.borrow().clone().expect("a page was built");
    let tabs = Site::Tabs(Nested::new(SiteTab::Feed(Nested::new(PageRoute::Index))));
    router().replace(Site::About).expect("an edit");
    router().push(tabs).expect("an edit");
    t.pump_for(FRAME * 10);
    let feed = page_log.mounted.borrow()["feed/"];

    router().go("/app/search").expect("an edit");
    t.pump_for(FRAME * 10);
    let stack = router().stack();
    let stack: Vec<_> = stack.iter().map(|it| it.to_path().to_string()).collect();
    assert_eq!(stack, ["/", "/app/search"]);
    let mounted = page_log.mounted.borrow().clone();
    assert_eq!(mounted.get("feed/"), Some(&feed), "as it was");
    assert!(!mounted.contains_key("about"), "the page under them left");
    assert!(mounted.contains_key("home"), "and another took its place");
    assert!(!home.has_focus(), "with no focus while it is covered");

    assert!(t.platform().system_back());
    t.pump_for(FRAME * 10);
    assert_eq!(router().stack(), [Site::Home]);
    assert!(home.has_focus(), "which it has once it is on top");
    let mounted = page_log.mounted.borrow();
    assert_eq!(mounted.keys().collect::<Vec<_>>(), ["home"]);
}
