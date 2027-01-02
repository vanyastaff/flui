//! The branches shown by [`Branches`], which keeps those not shown mounted.

use super::*;

/// While it lives, [`App::open`] shows the branches with `Branches`. The next
/// test of this thread has them back as they were.
pub(super) struct Keeping(bool);

impl Keeping {
    pub(super) fn set(keeps: bool) -> Self {
        Self(KEEPS.replace(keeps))
    }
}

impl Drop for Keeping {
    fn drop(&mut self) {
        KEEPS.set(self.0);
    }
}

impl App {
    /// [`App::open`] with `Branches` in place of the branches' `Outlet`s.
    fn keeping(stack: &[&str]) -> Self {
        let _keeping = Keeping::set(true);
        Self::open(stack)
    }

    /// Which mount of its state the page `name` has; `None` while it has none.
    fn mount(&self, name: &str) -> Option<u32> {
        self.page_log.mounted.borrow().get(name).copied()
    }

    /// The page last built under `name`.
    fn page(&self, name: &str) -> PageHandle {
        let pages = self.page_log.pages.borrow();
        pages[name].last().cloned().expect("the page")
    }

    /// The shells built since the last call.
    fn shells(&self) -> Vec<String> {
        self.page_log.shells.take().into_keys().collect()
    }
}

/// Runs scenarios of the module above with `Branches`.
macro_rules! hold_with_branches {
    ($($scenario:ident,)*) => {
        #[test]
        fn the_scenarios_of_an_outlet_hold_with_branches() {
            let _keeping = Keeping::set(true);
            $(
                println!("{}", stringify!($scenario));
                super::$scenario();
            )*
        }
    };
}

hold_with_branches! {
    a_branch_switch_parks_the_leaving_run_and_restores_it,
    a_go_to_the_root_of_the_branch_shown_pops_to_it,
    a_parked_entry_keeps_its_result,
    a_replace_that_switches_parks_what_is_below_the_entry_it_replaces,
    a_parked_runs_handle_is_not_current,
    the_branched_runs_handle_switches_its_branches,
    a_parked_branch_keeps_the_runs_parked_inside_it,
    a_recheck_cuts_what_is_parked,
    a_returning_branch_is_guarded_entry_by_entry,
    a_branch_with_a_prefix_parameter_comes_back_for_its_own_value,
    a_branched_run_is_taken_over_by_its_own_value_alone,
    a_router_opens_on_one_branch,
    a_switch_dismisses_the_popups_of_the_page_it_leaves,
    a_branch_that_returns_at_once_shows_its_top_page,
    a_link_into_a_parked_branch_replaces_its_run,
    a_push_for_result_of_a_branch_root_adds_its_own_page,
    a_page_that_switches_the_branch_answers_with_its_value,
    a_go_from_a_branch_to_another_nest_starts_its_run,
    a_replace_of_a_page_over_the_shell_brings_a_branch_back,
    a_go_takes_the_branches_from_over_a_page,
    a_run_under_a_page_keeps_its_branch,
    parked_runs_leave_with_their_shell,
    a_guard_that_fails_as_a_branch_returns_changes_nothing,
    a_branch_that_a_popup_brings_back_comes_back_once,
    a_branch_that_a_popup_parks_comes_back_whole,
    a_prefix_that_navigates_leaves_each_branch_once,
    a_recheck_that_cuts_a_parked_branch_tells_its_handle,
    a_branch_left_before_its_first_frame_shows_no_error,
    runs_parked_inside_a_parked_run_leave_with_the_outer_shell,
    a_go_after_a_popup_cut_what_was_parked_brings_back_what_is_left,
    a_go_after_a_popup_parked_a_newer_stack_brings_back_that_one,
    a_tab_tap_asks_the_guard_once_for_each_entry,
    a_replace_beside_a_branched_nest_inside_a_branch_brings_its_branch_back,
    a_go_keeps_the_topmost_tabs,
}

#[test]
fn a_parked_branch_keeps_its_page_state() {
    let mut app = App::keeping(&[]);
    app.push("/item/1");
    let feed = [app.mount("feed/"), app.mount("feed/item/1")];
    assert!(feed.iter().all(Option::is_some));

    app.go("/search");
    assert_eq!(app.current(), ["search/"]);
    let mounts = [app.mount("feed/"), app.mount("feed/item/1")];
    assert_eq!(mounts, feed, "mounted while it is not shown");
    app.go("/");
    assert_eq!(app.current(), ["feed/item/1"]);
    let mounts = [app.mount("feed/"), app.mount("feed/item/1")];
    assert_eq!(mounts, feed, "and once it is");

    app.go("/search");
    app.go("/item/2");
    assert_eq!(
        app.mount("feed/item/1"),
        None,
        "a deeper location replaces it"
    );
    app.go("/search");
    app.replace("/about");
    assert_eq!(app.stack(), ["/about"]);
    assert!(
        app.page_log.mounted.borrow().is_empty(),
        "all leave with the run"
    );
}

/// An `Outlet` in a branch's shell shows the branch's run: an edit of the
/// branch reaches the navigator it kept, though another run was shown since.
#[test]
fn a_branch_outlet_registers_under_its_branch_run() {
    let mut app = App::keeping(&[]);
    app.go("/search");
    app.go("/");
    let feed = app.mount("feed/");
    app.run("feed")
        .push(PageRoute::Item { id: 5 })
        .expect("the run is shown");
    app.settle();
    assert_eq!(app.stack(), ["/", "/item/5"]);
    assert_eq!(app.current(), ["feed/item/5"]);
    assert_eq!(app.mount("feed/"), feed, "the page below stays");
    assert_eq!(app.run("search").stack(), [PageRoute::Index]);
}

#[test]
fn back_never_reaches_a_parked_run() {
    let mut app = App::keeping(&[]);
    app.push("/item/1");
    app.go("/search");
    app.push("/search/item/2");
    assert!(app.back());
    assert_eq!(app.stack(), ["/search"]);
    assert!(!app.back(), "nothing is left to take");
    assert_eq!(app.stack(), ["/search"]);
    assert_eq!(app.run("feed").stack().len(), 2);

    let parked = app.page_log.pages.borrow()["feed/item/1"].clone();
    assert!(parked.iter().all(|page| page.pop() != Ok(true)));
    app.settle();
    assert_eq!(app.run("feed").stack().len(), 2, "nor does its own page");
}

/// Two shells of one branch: the upper one is shown, and a pop goes back to
/// the lower, which stayed mounted.
#[test]
fn a_pop_goes_back_to_the_shell_below_in_the_branch() {
    let mut app = App::keeping(&["/about", "/user/7"]);
    let outer = app.outer();
    let below = app.mount("user/7/");
    assert!(below.is_some());
    app.push("/user/3");
    assert!(app.back());
    assert_eq!(app.stack(), ["/about", "/user/7"]);
    assert_eq!(app.outer(), outer, "the tabs' shell stays");
    assert_eq!(app.current(), ["user/7/"]);
    assert_eq!(
        app.mount("user/7/"),
        below,
        "the shell below stayed mounted"
    );

    let waits = app.push_for_result("/user/3");
    assert_eq!(app.router().pop_with(4_u32), Ok(true));
    app.settle();
    assert_eq!(resolved(waits), Poll::Ready(Some(4)));
    assert_eq!(app.stack(), ["/about", "/user/7"]);

    app.push("/user/3");
    app.push("/user/3/item/1");
    assert!(app.back(), "a page above the shell's first goes alone");
    assert_eq!(app.stack(), ["/about", "/user/7", "/user/3"]);
    assert!(app.back() && app.back());
    assert_eq!(app.stack(), ["/about"], "and the last with the tabs");
}

#[test]
fn a_page_of_an_upper_shell_may_refuse_a_back() {
    let mut app = App::keeping(&["/user/7"]);
    app.push("/user/7/item/1");
    app.page_log.vetoes.borrow_mut().push("user/3/item/1");
    app.push("/user/3/item/1");
    assert!(app.back(), "handled");
    assert_eq!(app.stack().len(), 3, "by staying");
}

/// The pages a `recheck` takes out of a branch that is not shown unmount, and
/// no blocker of the page shown is asked.
#[test]
fn a_recheck_takes_the_pages_of_a_parked_branch() {
    let mut app = App::keeping(&[]);
    app.push("/item/1");
    let below = app.mount("feed/");
    app.go("/search");
    app.page_log.refuses.borrow_mut().push("/item/1");
    app.page_log.blocks.set(true);
    assert_eq!(app.router().recheck(), Ok(Recheck::Cut));
    app.settle();
    assert_eq!(app.page_log.blocked.get(), 0);
    app.page_log.blocks.set(false);
    assert_eq!(app.mount("feed/item/1"), None);
    assert_eq!(app.mount("feed/"), below);
    app.go("/");
    assert_eq!(app.current(), ["feed/"]);
}

/// An edit builds the shell it shows, and no shell of another branch.
#[test]
fn an_edit_builds_no_shell_of_a_branch_not_shown() {
    let mut app = App::keeping(&[]);
    app.go("/search");
    app.go("/user/7");
    app.shells();
    app.push("/user/7/item/1");
    assert_eq!(app.shells(), ["/user/7"]);
    app.go("/search");
    assert_eq!(app.shells(), ["/search"]);
}

/// Two branched runs are parked, each with a branch of its own parked in it:
/// each gets back its own.
#[test]
fn branched_runs_parked_side_by_side_keep_apart() {
    for keeps in [false, true] {
        let _keeping = Keeping::set(keeps);
        let mut app = App::open(&["/shop"]);
        app.push("/shop/item/1");
        app.go("/shop/sale/item/2");
        app.go("/library");
        app.push("/library/item/3");
        app.go("/library/sale/item/4");
        app.go("/search");
        assert_eq!(
            app.all().len(),
            9,
            "{keeps}: each of the four is parked with its stack"
        );

        app.go("/shop");
        app.go("/shop");
        assert_eq!(app.stack(), ["/shop", "/shop/item/1"], "{keeps}");
        app.go("/library");
        app.go("/library");
        assert_eq!(app.stack(), ["/library", "/library/item/3"], "{keeps}");
    }
}

/// A shell in a branch that places no `Outlet` is reported once, as one on a
/// navigator is.
#[test]
fn a_branch_with_no_outlet_is_reported_once() {
    let ((), log) = flui_testing::log_capture::capture(|| {
        let router = Router::new(at("/"), |_: &AppRoute, _: &dyn BuildContext| {
            Branches::new(|_: &TabRoute, _: &dyn BuildContext| SizedBox::shrink().boxed()).boxed()
        });
        let mut t = Tester::mount_in(router, TestWindow::new(WindowSpec::new(200, 200)));
        for _ in 0..10 {
            t.pump_for(FRAME);
        }
        t.finish();
    });
    assert_eq!(
        log.to_string().matches("mounted no `Outlet").count(),
        1,
        "{log}"
    );
}

/// A pop that takes the shell of a branch off tells the scopes of its page, as
/// a pop an `Outlet`'s navigator makes does, with the value it carries.
#[test]
fn a_page_whose_shell_leaves_its_branch_hears_the_pop() {
    type Pop = fn(&mut App);
    let pops: [(Pop, Option<u32>); 4] = [
        (|app| assert!(app.back()), None),
        (
            |app| assert_eq!(app.router().pop_with(4_u32), Ok(true)),
            Some(4),
        ),
        (
            |app| assert_eq!(app.page("user/3/").pop_with(5_u32), Ok(true)),
            Some(5),
        ),
        (
            |app| {
                let asked = app.page("user/3/").maybe_pop_with(6_u32);
                assert!(matches!(asked, Ok(MaybePopped::Popped)));
            },
            Some(6),
        ),
    ];
    for keeps in [false, true] {
        let _keeping = Keeping::set(keeps);
        for (pop, value) in pops {
            let mut app = App::open(&["/user/7"]);
            let waits = app.push_for_result("/user/3");
            pop(&mut app);
            app.settle();
            let row = format!("{keeps}, {value:?}");
            assert_eq!(
                app.page_log.told.take(),
                [("user/3/".to_owned(), PopOutcome::Popped, value)],
                "{row}"
            );
            assert_eq!(resolved(waits), Poll::Ready(value), "{row}");
            assert_eq!(app.stack(), ["/user/7"], "{row}");
        }
    }
}

/// A scope that navigates as it hears that its shell left finds the stack
/// without it, and its edit stands.
#[test]
fn a_page_whose_shell_leaves_its_branch_may_navigate() {
    let mut app = App::keeping(&["/user/7"]);
    app.push("/user/3");
    let router = app.router();
    let stack: Rc<RefCell<Vec<String>>> = Rc::default();
    *app.page_log.leaves.borrow_mut() = Some(Box::new({
        let stack = Rc::clone(&stack);
        move || {
            let left = router.stack();
            *stack.borrow_mut() = left.iter().map(|it| it.to_path().to_string()).collect();
            router.go("/search").expect("an edit");
        }
    }));
    assert!(app.back());
    assert_eq!(*stack.borrow(), ["/user/7"]);
    assert_eq!(app.stack(), ["/search"]);
    assert_eq!(app.current(), ["search/"]);
}

/// A scope that panics as it hears that its shell left keeps neither the entry
/// nor the value from leaving.
#[test]
fn a_panic_of_a_page_whose_shell_leaves_its_branch_is_told_last() {
    let mut app = App::keeping(&["/user/7"]);
    let waits = app.push_for_result("/user/3");
    *app.page_log.leaves.borrow_mut() = Some(Box::new(|| panic!("the scope fails")));
    let router = app.router();
    let popped = flui_foundation::panic::catch(|| router.pop_with(4_u32));
    assert!(popped.is_err());
    app.settle();
    assert_eq!(resolved(waits), Poll::Ready(Some(4)));
    assert_eq!(app.stack(), ["/user/7"]);
    assert_eq!(app.current(), ["user/7/"]);
}

/// A `NavigationBlocker` of the page shown holds a pop of its shell, and one of
/// a page in a branch not shown holds nothing.
#[test]
fn a_blocker_holds_the_shell_of_the_branch_shown() {
    for keeps in [false, true] {
        let _keeping = Keeping::set(keeps);
        let mut app = App::open(&["/user/7"]);
        app.push("/user/3");
        app.page_log.blocks.set(true);
        assert!(app.back(), "{keeps}: handled");
        assert_eq!(app.stack(), ["/user/7", "/user/3"], "{keeps}: by staying");
        assert_eq!(app.router().pop(), Err(RouterError::Blocked), "{keeps}");
        assert_eq!(app.page_log.told.take(), [], "{keeps}");
        app.page_log.blocks.set(false);
        assert!(app.back(), "{keeps}");
        assert_eq!(app.stack(), ["/user/7"], "{keeps}");
    }

    let mut app = App::keeping(&[]);
    app.go("/about");
    app.push("/user/3");
    app.push("/search");
    app.page_log.blocks.set(true);
    let search = app.page("search/");
    assert!(search.is_current());
    assert_eq!(app.router().push(at("/")), Err(RouterError::Blocked));
    app.page_log.blocks.set(false);
    app.push("/library/detail");
    app.page_log.blocks.set(true);
    app.push("/shop/item/1");
    assert_eq!(
        app.stack().last().map(String::as_str),
        Some("/shop/item/1"),
        "only pages out of sight block"
    );
}

/// The page a slot of `Branches` shows alone does not leave by its handle, so
/// its blocker does not hear of that.
#[test]
fn the_blocker_of_a_slots_only_page_hears_of_no_dismissal() {
    let mut app = App::keeping(&["/user/7"]);
    app.push("/user/3");
    app.page_log.blocks.set(true);
    let page = app.page("user/3/");
    assert_eq!(page.dismiss(), Ok(false));
    assert_eq!(app.page_log.blocked.get(), 0);
    assert_eq!(app.stack(), ["/user/7", "/user/3"]);
}

/// An edit that changes only the `#[query]` of the bottom entry of a branch
/// builds its shell from the new one.
#[test]
fn a_query_edit_reaches_the_shell_of_the_branch_shown() {
    let mut app = App::keeping(&[]);
    app.go("/find?text=a");
    app.shells();
    app.go("/find?text=b");
    assert_eq!(app.stack(), ["/find?text=b"]);
    assert_eq!(app.shells(), ["/find?text=b"]);
}

/// Under a global key, in the shell of the tabs or in that of the settings.
#[derive(Clone, StatelessView)]
#[view(always_rebuild)]
struct Keyed {
    #[view(key)]
    key: flui_view::GlobalKey<()>,
    page_log: Rc<PageLog>,
}

impl StatelessView for Keyed {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        tabs(&self.page_log)
    }
}

/// A `Branches` moved under a shell of another run keeps nothing of the
/// branches it showed.
#[test]
fn branches_moved_under_another_run_leave_their_pages() {
    let page_log = Rc::new(PageLog::default());
    page_log.keeps.set(true);
    let on_second = Rc::new(Cell::new(false));
    let rebuild = Rc::new(ValueNotifier::new(0_u32));
    let app = {
        let (page_log, on_second) = (Rc::clone(&page_log), Rc::clone(&on_second));
        let key = flui_view::GlobalKey::<()>::new();
        let router = move |second: bool, location: &str| {
            let (page_log, on_second, key) =
                (Rc::clone(&page_log), Rc::clone(&on_second), key.clone());
            Router::new(
                at(location),
                move |route: &AppRoute, _: &dyn BuildContext| {
                    // The second router has the tabs' page under the settings: a
                    // global key is in one place at a time.
                    let settings = matches!(route, AppRoute::Settings(_));
                    if on_second.get() == second && settings == second {
                        let (key, page_log) = (key.clone(), Rc::clone(&page_log));
                        Keyed { key, page_log }.boxed()
                    } else {
                        SizedBox::new(10.0, 10.0).boxed()
                    }
                },
            )
        };
        ValueListenableBuilder::new(
            Rc::clone(&rebuild) as Rc<dyn ValueListenable<u32>>,
            move |_, _, _| {
                Column::new(vec![
                    Expanded::new(router(false, "/search")).boxed(),
                    Expanded::new(router(true, "/settings")).boxed(),
                ])
                .boxed()
            },
        )
    };
    let mut t = Tester::mount_in(app, TestWindow::new(WindowSpec::new(200, 200)));
    let mut settle = || {
        for _ in 0..10 {
            t.pump_for(FRAME);
        }
    };
    settle();
    assert!(page_log.mounted.borrow().contains_key("search/"));
    on_second.set(true);
    rebuild.notify();
    settle();
    assert_eq!(*page_log.mounted.borrow(), BTreeMap::new());
}

/// The scopes in a branch's shell are asked and told as those of a shell with a
/// page of its own: with the branch they stand in.
#[test]
fn a_scope_of_a_shell_answers_for_its_own_branch() {
    for keeps in [false, true] {
        let _keeping = Keeping::set(keeps);
        let mut app = App::open(&["/about"]);
        app.page_log.vetoes.borrow_mut().push("feed");
        app.push("/");
        assert!(app.back(), "{keeps}: handled");
        assert_eq!(app.stack(), ["/about", "/"], "{keeps}: refused");
        app.push("/search");
        app.page_log.shells_told.take();
        assert!(app.back(), "{keeps}");
        assert_eq!(app.stack(), ["/about"], "{keeps}: feed is out of sight");
        let told = app.page_log.shells_told.take();
        let left = [("search".to_owned(), PopOutcome::Popped, None)];
        assert_eq!(told, left, "{keeps}");

        let mut app = App::open(&["/user/7"]);
        app.page_log.vetoes.borrow_mut().push("user/3");
        let waits = app.push_for_result("/user/3");
        assert!(app.back(), "{keeps}: handled");
        assert_eq!(app.stack(), ["/user/7", "/user/3"], "{keeps}: refused");
        let asked = app.page("user/3/").maybe_pop_with(5_u32);
        assert!(matches!(asked, Ok(MaybePopped::Refused(_))), "{keeps}");
        let refused = |value| ("user/3".to_owned(), PopOutcome::Refused, value);
        let told = app.page_log.shells_told.take();
        assert_eq!(told, [refused(None), refused(Some(5))], "{keeps}");
        assert_eq!(app.router().pop_with(4_u32), Ok(true), "{keeps}");
        app.settle();
        let told = app.page_log.shells_told.take();
        let left = [("user/3".to_owned(), PopOutcome::Popped, Some(4))];
        assert_eq!(told, left, "{keeps}");
        assert_eq!(resolved(waits), Poll::Ready(Some(4)), "{keeps}");
        assert_eq!(app.stack(), ["/user/7"], "{keeps}");
    }
}

/// Two edits before a build: the second is asked of the shell the first one
/// showed, and of no other.
#[test]
fn a_back_right_after_a_switch_asks_the_branch_now_shown() {
    let mut app = App::keeping(&["/about"]);
    app.push("/search");
    app.page_log.vetoes.borrow_mut().push("feed");
    app.push("/");
    app.router().push(at("/search")).expect("an edit");
    assert!(app.back());
    assert_eq!(app.stack(), ["/about"], "the veto left with its branch");
}

/// The exit of a page popped in a branch out of sight has nobody to see it and
/// a ticker that stands still: the page leaves all the same.
#[test]
fn a_page_popped_as_its_branch_is_hidden_leaves() {
    let mut app = App::keeping(&[]);
    app.push("/item/1");
    app.router().pop().expect("an edit");
    app.go("/search");
    assert_eq!(app.mount("feed/item/1"), None, "popped before the switch");
    let feed = app.mount("feed/");
    assert!(feed.is_some(), "the page under it stays");

    app.go("/");
    app.push("/item/1");
    app.go("/search");
    app.router().go("/").expect("an edit");
    app.router().pop().expect("an edit");
    app.go("/search");
    assert_eq!(
        app.mount("feed/item/1"),
        None,
        "popped between two switches"
    );
    assert_eq!(app.mount("feed/"), feed);
}

/// The tabs a `go` keeps from over other pages stay as they are, with what the
/// branches not shown hold, though the page under them leaves.
#[test]
fn a_go_that_takes_the_page_under_the_tabs_keeps_their_pages() {
    let mut app = App::keeping(&["/about", "/"]);
    app.push("/item/1");
    let feed = [app.mount("feed/"), app.mount("feed/item/1")];
    assert!(feed.iter().all(Option::is_some));
    app.go("/search");
    assert_eq!(app.stack(), ["/search"]);
    let mounts = [app.mount("feed/"), app.mount("feed/item/1")];
    assert_eq!(mounts, feed, "as they were");
    app.go("/");
    assert_eq!(app.current(), ["feed/item/1"]);
}

/// A popup under the tabs is of the page there, and leaves with it.
#[test]
fn a_go_takes_the_popup_of_the_page_under_the_tabs() {
    let mut app = App::keeping(&["/about"]);
    let popup = PopupRoute::<()>::new(|_, _, _| SizedBox::new(5.0, 5.0).boxed());
    let page = app.page_log.between.borrow().clone();
    let shown = page.expect("the page").push_popup(popup);
    let shown = shown.expect("a popup");
    app.settle();
    app.push("/");
    let feed = app.mount("feed/");
    assert_eq!(app.outer().len(), 3, "the page, its popup, the tabs");
    app.go("/search");
    assert_eq!(resolved(shown), Poll::Ready(None));
    assert_eq!(app.outer().len(), 1, "the tabs alone");
    assert_eq!(app.mount("feed/"), feed);
}

/// A location in a branch kept replaces its pages: a Back before the build is for the new ones,
/// not for those still on the navigator.
#[test]
fn a_back_before_the_build_of_a_replaced_branch_takes_its_page() {
    let mut app = App::keeping(&[]);
    app.push("/item/1");
    app.router().go("/search").expect("an edit");
    app.router().go("/item/2").expect("an edit");
    assert!(app.back());
    assert_eq!(app.stack(), ["/"]);
    assert_eq!(app.current(), ["feed/"]);
}

/// A page kept in a branch out of sight leaves by its own handle for good, with
/// the value it leaves with.
#[test]
fn a_page_out_of_sight_dismisses_itself() {
    // Under an `Outlet`, or on the stack under another page, as well.
    for keeps in [false, true] {
        let _keeping = Keeping::set(keeps);
        let mut app = App::open(&[]);
        let waits = app.push_for_result("/item/1");
        app.push("/item/2");
        assert_eq!(app.page("feed/item/1").dismiss_with(9_u32), Ok(true));
        app.settle();
        assert_eq!(resolved(waits), Poll::Ready(Some(9)), "{keeps}");
        assert_eq!(app.stack(), ["/", "/item/2"], "{keeps}");
    }

    let mut app = App::keeping(&[]);
    let waits = app.push_for_result("/item/1");
    app.go("/search");
    let page = app.page("feed/item/1");
    let refused = page.dismiss_with("text");
    assert!(matches!(refused, Err(PageError::ResultType { .. })));
    assert_eq!(page.dismiss_with(9_u32), Ok(true));
    app.settle();
    assert_eq!(resolved(waits), Poll::Ready(Some(9)));
    assert_eq!(app.mount("feed/item/1"), None);
    assert_eq!(app.all(), ["/search", "/"]);
    assert_eq!(app.page("feed/").dismiss(), Ok(false), "a branch keeps one");
    app.go("/");
    assert_eq!(app.stack(), ["/"]);
    assert_eq!(app.current(), ["feed/"]);
}

/// The bottom page of a branch that leaves from under another gives its shell
/// the next one's value.
#[test]
fn a_shell_is_built_again_from_the_page_that_becomes_its_first() {
    let mut app = App::keeping(&[]);
    app.push("/item/1");
    app.shells();
    assert_eq!(app.page("feed/").dismiss(), Ok(true));
    app.settle();
    assert_eq!(app.stack(), ["/item/1"]);
    assert_eq!(app.shells(), ["/item/1"]);
}

/// What a page reads of itself is that of the branch it is in, also when it
/// was built out of sight.
#[test]
fn a_page_that_comes_into_sight_reads_its_answers_again() {
    let mut app = App::keeping(&["/about", "/user/7", "/user/3"]);
    let answers = |app: &App, name: &str| app.page_log.answers.borrow()[name];
    let shown = Answers {
        is_current: true,
        can_pop: true,
        ticks: true,
    };
    let hidden = Answers {
        is_current: false,
        ticks: false,
        ..shown
    };
    assert_eq!(answers(&app, "user/3/"), shown);
    assert_eq!(answers(&app, "user/7/"), hidden);
    assert!(app.back());
    assert_eq!(answers(&app, "user/7/"), shown);
    app.push("/search");
    assert_eq!(answers(&app, "user/7/"), hidden);
    assert!(
        app.page("user/7/").can_pop(),
        "over the page below the tabs"
    );

    let mut app = App::keeping(&[]);
    app.push("/item/1");
    app.go("/search");
    assert!(app.page("feed/item/1").can_pop());
    assert!(!app.page("feed/").can_pop());

    // The shop's sections are branches inside a branch.
    app.go("/shop/item/1");
    app.go("/shop/sale");
    app.go("/search");
    assert!(app.page("new/item/1").can_pop());
    assert!(!app.page("sale/").can_pop());
}

/// A pointer reaches the page of the branch shown, of the pages that lie at
/// one place.
#[test]
fn a_pointer_reaches_the_branch_shown_alone() {
    let mut app = App::keeping(&[]);
    app.go("/search");
    for (location, name) in [("/", "feed/"), ("/search", "search/")] {
        app.go(location);
        app.t.perform(&tap_at(LogicalPoint::new(5.0, 5.0)));
        assert_eq!(app.page_log.pressed.take(), [name]);
    }
}

/// A new page function builds the shell shown, and each other one when its
/// branch comes back.
#[test]
fn branches_take_a_new_page_function_to_their_shells() {
    let mut app = App::keeping(&[]);
    app.go("/search");
    app.shells();
    app.page_log.rebuild().notify();
    app.settle();
    assert_eq!(app.shells(), ["/search"]);
    app.go("/");
    assert_eq!(app.shells(), ["/"]);
}

/// A page that switches the branch as it hears a refusal leaves the rest of the
/// telling to the shell that refused: the one it brought back was not asked.
#[test]
fn a_refusal_is_told_to_the_shell_that_refused() {
    for keeps in [false, true] {
        let _keeping = Keeping::set(keeps);
        let mut app = App::open(&["/about", "/"]);
        app.page_log.vetoes.borrow_mut().push("search");
        app.push("/search");
        let router = app.router();
        *app.page_log.leaves.borrow_mut() = Some(Box::new(move || {
            router.push(at("/")).expect("an edit");
        }));
        app.page_log.shells_told.take();
        assert!(app.back(), "{keeps}");
        assert_eq!(app.current(), ["feed/"], "{keeps}");
        let told = app.page_log.shells_told.take();
        let refused = [("search".to_owned(), PopOutcome::Refused, None)];
        assert_eq!(told, refused, "{keeps}");
    }
}

/// A shell dismissed with several entries hands the value to the one whose type
/// it was checked against, its first.
#[test]
fn a_dismissed_shell_answers_for_its_first_entry() {
    for keeps in [false, true] {
        let _keeping = Keeping::set(keeps);
        let mut app = App::open(&["/about"]);
        let first = app.push_for_result("/user/7");
        let second = app.push_for_result("/user/3");
        let shell = app.page_log.tabs_page.borrow().clone().expect("the shell");
        assert_eq!(shell.dismiss_with(4_u32), Ok(true), "{keeps}");
        app.settle();
        assert_eq!(app.stack(), ["/about"], "{keeps}");
        assert_eq!(resolved(first), Poll::Ready(Some(4)), "{keeps}");
        assert_eq!(resolved(second), Poll::Ready(None), "{keeps}");
    }
}
