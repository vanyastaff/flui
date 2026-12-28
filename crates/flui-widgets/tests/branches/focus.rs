//! Where the focus goes as [`Branches`] shows another branch.

use flui_interaction::focus::FocusNode;
use flui_testing::scenario::Tester;

use super::*;

#[derive(Routable, Debug, Clone, PartialEq)]
enum HomeRoute {
    #[nest("/", branches)]
    Tabs(Nested<HomeTab>),
}

#[derive(Routable, Debug, Clone, PartialEq)]
enum HomeTab {
    #[nest("/")]
    Feed(Nested<TabPage>),
    #[nest("/search")]
    Search(Nested<TabPage>),
    #[nest("/user/:id")]
    User { id: u32, route: Nested<TabPage> },
    /// Its pages hold nothing that takes the focus.
    #[nest("/empty")]
    Empty(Nested<TabPage>),
}

#[derive(Routable, Debug, Clone, PartialEq)]
enum TabPage {
    #[route("/")]
    Index,
    #[route("/detail")]
    Detail,
}

/// A shell of one run, without branches.
#[derive(Routable, Debug, Clone, PartialEq)]
enum ShellRoute {
    #[nest("/")]
    Pages(Nested<TabPage>),
}

/// The nodes of the application, by where they stand.
#[derive(Clone)]
struct Nodes {
    bar: Rc<FocusNode>,
    /// Above the branches while the search is shown.
    filter: Rc<FocusNode>,
    feed: [Rc<FocusNode>; 2],
    detail: Rc<FocusNode>,
    search: [Rc<FocusNode>; 2],
    users: [Rc<FocusNode>; 2],
}

impl Nodes {
    fn new() -> Self {
        let node = FocusNode::with_debug_label;
        Self {
            bar: node("bar"),
            filter: node("filter"),
            feed: [node("feed 1"), node("feed 2")],
            detail: node("detail"),
            search: [node("search 1"), node("search 2")],
            users: [node("user 0"), node("user 1")],
        }
    }

    /// Which of them holds the focus.
    fn focused(&self) -> Option<&str> {
        let nodes = [&self.bar, &self.filter, &self.detail];
        let mut nodes = nodes
            .into_iter()
            .chain(&self.feed)
            .chain(&self.search)
            .chain(&self.users);
        nodes
            .find(|node| node.has_primary_focus())
            .and_then(|node| node.debug_label())
    }
}

fn field(node: &Rc<FocusNode>) -> BoxedView {
    Focus::new(SizedBox::new(40.0, 20.0))
        .focus_node(Rc::clone(node))
        .boxed()
}

fn fields(nodes: &[Rc<FocusNode>]) -> BoxedView {
    Column::new(nodes.iter().map(field).collect::<Vec<_>>()).boxed()
}

struct Home {
    tester: Tester,
    router: RouterHandle<HomeRoute>,
    nodes: Nodes,
}

impl Home {
    /// The feed's page, with a tab bar above the branches.
    fn open() -> Self {
        let nodes = Nodes::new();
        let held: Rc<RefCell<Option<RouterHandle<HomeRoute>>>> = Rc::default();
        let (shown, all) = (Rc::clone(&held), nodes.clone());
        let feed = HomeTab::Feed(Nested::new(TabPage::Index));
        let router = Router::new(
            HomeRoute::Tabs(Nested::new(feed)),
            move |route: &HomeRoute, ctx: &dyn BuildContext| {
                *shown.borrow_mut() = Router::<HomeRoute>::of(ctx).ok();
                let nodes = all.clone();
                let branches = Branches::new(move |tab: &HomeTab, _| {
                    let nodes = nodes.clone();
                    let tab = tab.clone();
                    Outlet::new(move |page: &TabPage, _| match (&tab, page) {
                        (HomeTab::Empty(_), _) => SizedBox::shrink().boxed(),
                        (HomeTab::User { id, .. }, _) => field(&nodes.users[*id as usize]),
                        (_, TabPage::Detail) => field(&nodes.detail),
                        (HomeTab::Feed(_), TabPage::Index) => fields(&nodes.feed),
                        (HomeTab::Search(_), TabPage::Index) => fields(&nodes.search),
                    })
                    .boxed()
                });
                let HomeRoute::Tabs(tab) = route;
                let filter = match &**tab {
                    HomeTab::Search(_) => field(&all.filter),
                    _ => SizedBox::shrink().boxed(),
                };
                Column::new((field(&all.bar), filter, Expanded::new(branches))).boxed()
            },
        );
        let mut tester = Tester::mount(router);
        tester.settle();
        let router = held.take().expect("the page read its router");
        Self {
            tester,
            router,
            nodes,
        }
    }

    fn focus(&mut self, node: impl Fn(&Nodes) -> &Rc<FocusNode>) {
        let _ = node(&self.nodes).request_focus();
        self.tester.settle();
    }

    /// What has the focus once `location` is shown.
    fn go(&mut self, location: &str) -> Option<&str> {
        self.router.go(location).expect("the location is known");
        self.tester.settle();
        self.nodes.focused()
    }

    fn press(&mut self, keys: &str) -> Option<&str> {
        self.tester.press_keys(&[keys]);
        self.tester.settle();
        self.nodes.focused()
    }
}

#[test]
fn a_branch_that_comes_back_has_the_focus_it_had() {
    let mut home = Home::open();
    home.focus(|nodes| &nodes.feed[1]);

    assert_eq!(home.go("/search"), None, "Tab enters a new branch");
    home.focus(|nodes| &nodes.search[1]);
    assert_eq!(home.go("/"), Some("feed 2"));
    assert_eq!(home.go("/search"), Some("search 2"));

    assert_eq!(home.go("/empty"), None, "nothing there takes it");
    assert_eq!(home.press("Tab"), Some("bar"));
    home.nodes.bar.unfocus();
    assert_eq!(home.go("/search"), Some("search 2"), "and it is not lost");
    home.tester.finish();
}

/// A field left by a tap outside it does not open the keyboard again.
#[test]
fn a_branch_left_without_the_focus_comes_back_without_it() {
    let mut home = Home::open();
    home.focus(|nodes| &nodes.feed[1]);
    home.nodes.feed[1].unfocus();
    home.go("/search");
    home.focus(|nodes| &nodes.search[1]);
    assert_eq!(home.go("/"), None);
    home.tester.finish();
}

/// The page pushed holds the focus, with no control to give it to.
#[test]
fn tab_leaves_a_page_with_nothing_to_focus() {
    for (keys, reached) in [("Tab", "bar"), ("Shift+Tab", "bar"), ("ArrowUp", "bar")] {
        let mut home = Home::open();
        home.go("/empty");
        let detail = HomeTab::Empty(Nested::new(TabPage::Detail));
        let pushed = home.router.push(HomeRoute::Tabs(Nested::new(detail)));
        pushed.expect("the page is pushed");
        home.tester.settle();
        assert_eq!(home.press(keys), Some(reached), "{keys}");
        home.tester.finish();
    }
}

#[test]
fn a_focus_outside_the_branches_stays_as_they_switch() {
    let mut home = Home::open();
    assert_eq!(home.go("/search"), None, "nothing had it");
    assert_eq!(home.go("/"), None);

    home.focus(|nodes| &nodes.feed[1]);
    home.focus(|nodes| &nodes.bar);
    assert_eq!(home.go("/search"), Some("bar"));
    assert_eq!(home.go("/"), Some("bar"));
    home.tester.finish();
}

/// A location inside a branch replaces what the user left there: the new page is
/// entered with Tab, as a branch shown for the first time.
#[test]
fn a_page_new_in_a_branch_that_comes_back_waits_for_tab() {
    let mut home = Home::open();
    home.focus(|nodes| &nodes.feed[1]);
    home.go("/search");

    assert_eq!(home.go("/detail"), None);
    assert_eq!(home.press("Shift+Tab"), Some("detail"));
    home.tester.finish();
}

#[test]
fn tab_goes_from_a_branch_to_what_is_around_it() {
    let mut home = Home::open();
    home.focus(|nodes| &nodes.feed[1]);
    assert_eq!(home.press("Tab"), Some("bar"));
    assert_eq!(home.press("Tab"), Some("feed 1"));
    assert_eq!(home.press("Shift+Tab"), Some("bar"));
    home.tester.finish();
}

/// An `Outlet` lets the focus out as well: its pages stand inside the shell.
#[test]
fn tab_goes_from_an_outlet_to_what_is_around_it() {
    let (bar, field_node) = (
        FocusNode::with_debug_label("bar"),
        FocusNode::with_debug_label("page"),
    );
    let (shell, page) = (Rc::clone(&bar), Rc::clone(&field_node));
    let index = ShellRoute::Pages(Nested::new(TabPage::Index));
    let router = Router::new(index, move |_: &ShellRoute, _: &dyn BuildContext| {
        let page = Rc::clone(&page);
        let outlet = Outlet::new(move |_: &TabPage, _| field(&page));
        Column::new((field(&shell), Expanded::new(outlet))).boxed()
    });
    let mut tester = Tester::mount(router);
    let _ = field_node.request_focus();
    tester.settle();
    tester.press_keys(&["Tab"]);
    tester.settle();
    assert!(bar.has_primary_focus(), "the page does not keep it");
    tester.finish();
}

/// Two shells of one branch: the upper one leaves with the focus, which goes to
/// the one below as it was left.
#[test]
fn a_shell_that_leaves_gives_the_focus_to_the_one_below() {
    let mut home = Home::open();
    home.go("/user/0");
    home.focus(|nodes| &nodes.users[0]);
    let upper = HomeTab::User {
        id: 1,
        route: Nested::new(TabPage::Index),
    };
    let pushed = home.router.push(HomeRoute::Tabs(Nested::new(upper)));
    pushed.expect("the page is pushed");
    home.tester.settle();
    home.focus(|nodes| &nodes.users[1]);

    assert_eq!(home.router.pop(), Ok(true));
    home.tester.settle();
    assert_eq!(home.nodes.focused(), Some("user 0"));
    home.tester.finish();
}

/// Tab skips a `SelectionArea`, which holds the focus for its selection.
#[test]
fn a_control_tab_skips_has_its_focus_back() {
    let mut home = Home::open();
    for node in &home.nodes.search {
        node.set_skip_traversal(true);
    }
    home.go("/search");
    home.focus(|nodes| &nodes.search[1]);
    home.go("/");
    assert_eq!(home.go("/search"), Some("search 2"));
    home.tester.finish();
}

/// A control of the shell that leaves in the build that shows a branch no longer
/// has the focus, though the focus is settled only after the build.
#[test]
fn a_branch_takes_the_focus_back_from_a_control_that_leaves_as_it_is_shown() {
    let mut home = Home::open();
    home.focus(|nodes| &nodes.feed[1]);
    home.go("/search");
    home.focus(|nodes| &nodes.filter);
    assert_eq!(home.nodes.focused(), Some("filter"));
    assert_eq!(home.go("/"), Some("feed 2"));
    home.tester.finish();
}

/// A page lets Tab out, and a popup over it does not.
#[test]
fn tab_stays_in_a_popup() {
    let node = FocusNode::with_debug_label;
    let (bar, page, popup) = (node("bar"), node("page"), node("popup"));
    let held: Rc<RefCell<Option<PageHandle>>> = Rc::default();
    let (sink, shown) = (Rc::clone(&held), Rc::clone(&page));
    let router = Router::new(
        TabPage::Index,
        move |_: &TabPage, ctx: &dyn BuildContext| {
            *sink.borrow_mut() = PageHandle::of(ctx);
            field(&shown)
        },
    );
    let mut tester = Tester::mount(Column::new((field(&bar), Expanded::new(router))));
    let _ = page.request_focus();
    tester.settle();
    tester.press_keys(&["Tab"]);
    tester.settle();
    assert!(bar.has_primary_focus());

    let inside = Rc::clone(&popup);
    let menu = PopupRoute::<()>::new(move |_, _, _| field(&inside));
    let page = held.take().expect("the page has a handle");
    let _shown = page.push_popup(menu).expect("the page is mounted");
    tester.settle();
    let _ = popup.request_focus();
    tester.settle();
    for keys in ["Tab", "Shift+Tab"] {
        tester.press_keys(&[keys]);
        tester.settle();
        assert!(popup.has_primary_focus(), "{keys}");
    }
    tester.finish();
}
