//! The branches shown by [`Branches`], which keeps those not shown mounted.

use super::*;

impl App {
    /// [`App::open`] with `Branches` in place of the branches' `Outlet`s.
    fn keeping(stack: &[&str]) -> Self {
        KEEPS.set(true);
        Self::open(stack)
    }

    /// Which mount of its state the page `name` has; `None` while it has none.
    fn mount(&self, name: &str) -> Option<u32> {
        self.seen.mounted.borrow().get(name).copied()
    }

    /// The shells built since the last call.
    fn shells(&self) -> Vec<String> {
        self.seen.shells.take().into_keys().collect()
    }
}

/// Runs scenarios of the module above with `Branches`.
macro_rules! hold_with_branches {
    ($($scenario:ident,)*) => {
        #[test]
        fn the_scenarios_of_an_outlet_hold_with_branches() {
            KEEPS.set(true);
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
        app.seen.mounted.borrow().is_empty(),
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

    let parked = app.seen.pages.borrow()["feed/item/1"].clone();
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
    app.push("/user/3");
    let below = app.mount("user/");
    assert!(app.back());
    assert_eq!(app.stack(), ["/about", "/user/7"]);
    assert_eq!(app.outer(), outer, "the tabs' shell stays");
    assert!(app.current() == ["user/"] && below.is_some());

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
    app.seen.vetoes.borrow_mut().push("user/item/1");
    app.push("/user/3/item/1");
    assert!(app.back(), "handled");
    assert_eq!(app.stack().len(), 3, "by staying");
}

/// The pages a `recheck` takes out of a branch that is not shown unmount.
#[test]
fn a_recheck_takes_the_pages_of_a_parked_branch() {
    let mut app = App::keeping(&[]);
    app.push("/item/1");
    let below = app.mount("feed/");
    app.go("/search");
    app.seen.refuses.borrow_mut().push("/item/1");
    assert_eq!(app.router().recheck(), Ok(Recheck::Cut));
    app.settle();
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
        KEEPS.set(keeps);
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
        let mut host = HeadlessHost::new(HeadlessWindow::new(200, 200));
        host.attach(&router).expect("a fresh window");
        for _ in 0..10 {
            let _ = host.pump(FRAME);
        }
    });
    assert_eq!(
        log.to_string().matches("mounted no `Outlet").count(),
        1,
        "{log}"
    );
}
