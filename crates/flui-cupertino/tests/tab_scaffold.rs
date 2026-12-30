//! Integration tests for [`CupertinoTabScaffold`] — the `_TabSwitchingView`
//! contract: a tab's content is built lazily (only once visited) and its
//! state survives switching away and back (Offstage, not unmount), plus the
//! content-padding contract and the tab bar's own tap wiring.

use std::cell::Cell;
use std::rc::Rc;

use flui_cupertino::{
    CupertinoTabBar, CupertinoTabBarItem, CupertinoTabController, CupertinoTabScaffold,
};
use flui_objects::RenderErrorBox;
use flui_sdk::interaction::FocusNode;
use flui_sdk::view::prelude::*;
use flui_sdk::widgets::{Focus, Icon, IconData, SizedBox};
use flui_testing::scenario::{TestWindow, Tester, WindowSpec, find};

static_assertions::assert_not_impl_any!(CupertinoTabController: Send, Sync);

/// The window a scaffold fills.
fn scaffold_window() -> TestWindow {
    TestWindow::new(WindowSpec::new(400, 800))
}

fn two_tab_bar() -> CupertinoTabBar {
    CupertinoTabBar::new(vec![
        CupertinoTabBarItem::new(Icon::new(IconData::new(0xF3A1))).label("Home"),
        CupertinoTabBarItem::new(Icon::new(IconData::new(0xF3A2))).label("Settings"),
    ])
}

/// A leaf whose `create_state` is counted — proves whether a tab's content
/// element survived a visibility toggle (Offstage) versus being torn down
/// and rebuilt from scratch.
#[derive(Clone)]
struct Probe(Rc<Cell<u32>>);

impl View for Probe {
    fn create_element(self: std::rc::Rc<Self>) -> flui_sdk::view::element::ElementKind {
        flui_sdk::view::element::ElementKind::stateful(self)
    }
}

impl StatefulView for Probe {
    type State = ProbeState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        self.0.set(self.0.get() + 1);
        ProbeState
    }
}

struct ProbeState;

impl ViewState<Probe> for ProbeState {
    fn build(&self, _view: &Probe, _ctx: &dyn BuildContext) -> impl IntoView {
        SizedBox::new(10.0, 10.0)
    }
}

/// An inactive tab's own element state survives a switch away and back —
/// `Offstage`, not unmount. The same contract as above, proven this time via
/// a `StatefulView`'s `create_state` count rather than a builder-call count.
///
/// Red-check: build the active tab's content alone (an inactive one is an
/// empty box), and tab 0's state is created again.
/// ```diff
/// src/tab_scaffold.rs
/// -                    let content = if build_tab {
/// +                    let content = if active {
/// ```
pub fn an_inactive_tabs_state_survives_switching_away_and_back() {
    let created = Rc::new(Cell::new(0_u32));
    let created_for_closure = Rc::clone(&created);

    let controller = CupertinoTabController::new(0);
    let scaffold =
        CupertinoTabScaffold::new(two_tab_bar(), controller.clone(), move |_ctx, index| {
            if index == 0 {
                Probe(Rc::clone(&created_for_closure)).into_view().boxed()
            } else {
                SizedBox::new(10.0, 10.0).into_view().boxed()
            }
        });

    let mut t = Tester::mount_unobserved(scaffold, scaffold_window());
    t.pump();
    assert_eq!(
        created.get(),
        1,
        "tab 0's Probe must have been created once"
    );

    controller.set_index(1).expect("no build is running");
    t.pump();
    controller.set_index(0).expect("no build is running");
    t.pump();

    assert_eq!(
        created.get(),
        1,
        "switching away to tab 1 and back to tab 0 must not recreate tab 0's state"
    );
    t.finish();
}

/// Tapping a tab bar item advances the shared controller's index, which
/// rebuilds the scaffold's active tab — an end-to-end proof that
/// `CupertinoTabScaffold` actually wires the bar's `on_tap`, not just that
/// `CupertinoTabController::set_index` compiles.
pub fn tapping_a_tab_item_switches_the_active_tab() {
    let controller = CupertinoTabController::new(0);
    let scaffold = CupertinoTabScaffold::new(two_tab_bar(), controller.clone(), |_ctx, index| {
        if index == 0 {
            SizedBox::new(11.0, 11.0).into_view().boxed()
        } else {
            SizedBox::new(22.0, 22.0).into_view().boxed()
        }
    });

    let mut t = Tester::mount_in(scaffold, scaffold_window());
    assert_eq!(controller.index(), 0);

    t.tap(&find::text("Settings"));

    assert_eq!(
        controller.index(),
        1,
        "tapping the second tab item must advance the controller to index 1"
    );

    // Tab stops at each item, and Enter and Space select the one it stands on.
    let mut selected = Vec::new();
    for key in ["Enter", " "] {
        t.press_keys(&["Tab", key]);
        selected.push(controller.index());
    }
    assert_eq!(selected, [0, 1], "the keys select as a tap does");
    t.finish();
}

/// A changed controller is checked against the live bar, and a later valid
/// selection can build content again after the error boundary recovers.
pub fn out_of_range_controller_selection_reports_error_and_recovers() {
    let controller = CupertinoTabController::new(0);
    let scaffold = CupertinoTabScaffold::new(two_tab_bar(), controller.clone(), |_ctx, _index| {
        SizedBox::new(11.0, 11.0).boxed()
    });
    let mut t = Tester::mount_in(
        // Keep the root's render object mounted while the scaffold replaces
        // its own subtree with ErrorView, then builds valid tabs again.
        SizedBox::new(400.0, 800.0).child(scaffold),
        scaffold_window(),
    );
    assert_eq!(t.frame().render_all::<RenderErrorBox>(), []);

    controller.set_index(2).expect("no build is running");
    t.pump();
    assert!(
        !t.frame().render_all::<RenderErrorBox>().is_empty(),
        "invalid selection must report the build failure, including in release"
    );

    controller.set_index(1).expect("no build is running");
    t.pump();
    assert_eq!(t.frame().render_all::<RenderErrorBox>(), []);
    t.tap(&find::text("Home"));
    assert_eq!(controller.index(), 0, "recovered content accepts tab taps");
    t.finish();
}

pub fn standalone_bar_rejects_an_out_of_range_selection() {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        two_tab_bar().current_index(2)
    }));
    assert!(
        result.is_err(),
        "a bar cannot publish a selection outside its items"
    );
}

/// A relay on the tab controller runs inside the enclosing delivery's
/// recovery scope: after an earlier listener panics, it sees that failure.
pub fn tab_controller_relays_keep_failure_custody() {
    use flui_sdk::foundation::Listenable;
    let controller = CupertinoTabController::new(0);
    let first = controller.listen(Rc::new(|| panic!("first listener")));
    let seen = Rc::new(Cell::new(None));
    let relay = {
        let seen = Rc::clone(&seen);
        controller.listen_with_recovery(Rc::new(move |recovery| {
            seen.set(Some(recovery.has_failure()));
        }))
    };
    let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        controller.set_index(1).expect("no build is running");
    }))
    .is_err();
    first.detach();
    relay.detach();
    assert!(unwound, "the first listener's panic propagates");
    assert_eq!(seen.get(), Some(true));
}

/// `set_index` called from the scaffold's build (here, its tab builder) is
/// refused with a typed error: the index stays and no listener hears of it.
/// The same call from outside a build lands (ADR-0074 §5.2).
pub fn controller_mutation_during_build_is_refused() {
    let controller = CupertinoTabController::new(0);
    let outcome = Rc::new(std::cell::RefCell::new(Vec::new()));
    let notified = Rc::new(Cell::new(0_u32));
    let heard = Rc::clone(&notified);
    let _listening = flui_sdk::foundation::Listenable::listen(
        &controller,
        Rc::new(move || heard.set(heard.get() + 1)),
    );
    let in_build = controller.clone();
    let recorded = Rc::clone(&outcome);
    let scaffold = CupertinoTabScaffold::new(two_tab_bar(), controller.clone(), move |_ctx, _| {
        recorded.borrow_mut().push(in_build.set_index(1));
        SizedBox::new(10.0, 10.0).into_view().boxed()
    });

    let mut t = Tester::mount_unobserved(scaffold, scaffold_window());
    t.pump();

    let refused = flui_sdk::foundation::MutatedDuringBuild {
        controller: "CupertinoTabController",
    };
    assert_eq!(outcome.borrow().first(), Some(&Err(refused)));
    assert!(
        outcome
            .borrow()
            .iter()
            .all(|result| *result == Err(refused))
    );
    assert_eq!((controller.index(), notified.get()), (0, 0));

    controller
        .set_index(1)
        .expect("a change outside build is accepted");
    assert_eq!((controller.index(), notified.get()), (1, 1));
    t.finish();
}

/// A scaffold that a rebuild hands a controller no scaffold has used binds it
/// before the build that reads it: the new controller's write from the tab
/// builder is refused, as the first controller's would be.
pub fn a_swapped_in_controller_refuses_writes_during_build() {
    let first = CupertinoTabController::new(0);
    let scaffold = |controller: CupertinoTabController, write: bool| {
        let in_build = controller.clone();
        let outcome = Rc::new(std::cell::RefCell::new(Vec::new()));
        let recorded = Rc::clone(&outcome);
        let view = CupertinoTabScaffold::new(two_tab_bar(), controller, move |_ctx, _| {
            if write {
                recorded.borrow_mut().push(in_build.set_index(1));
            }
            SizedBox::new(10.0, 10.0).into_view().boxed()
        });
        (view, outcome)
    };
    let (root, _) = scaffold(first, false);
    let mut t = Tester::mount_unobserved(root, scaffold_window());
    t.pump();

    let second = CupertinoTabController::new(0);
    let (root, outcome) = scaffold(second.clone(), true);
    t.replace_root(root);
    t.pump();

    let refused = flui_sdk::foundation::MutatedDuringBuild {
        controller: "CupertinoTabController",
    };
    assert!(!outcome.borrow().is_empty(), "the tab builder ran");
    assert!(
        outcome
            .borrow()
            .iter()
            .all(|result| *result == Err(refused)),
        "{:?}",
        outcome.borrow()
    );
    assert_eq!(second.index(), 0);
    t.finish();
}

/// The controls of a tab out of sight are not to be focused, and the tab that
/// comes back has the focus it was left with, unless the user moved it away.
pub fn a_tab_keeps_its_focus_to_itself() {
    let nodes = ["first", "second"].map(FocusNode::with_debug_label);
    let held = nodes.clone();
    let controller = CupertinoTabController::new(0);
    let scaffold = CupertinoTabScaffold::new(two_tab_bar(), controller.clone(), move |_, index| {
        Focus::new(SizedBox::new(10.0, 10.0))
            .focus_node(Rc::clone(&held[index]))
            .boxed()
    });
    let mut t = Tester::mount_unobserved(scaffold, scaffold_window());
    t.pump();
    let show = |t: &mut Tester<_>, index: usize| {
        controller.set_index(index).expect("no build is running");
        t.pump();
    };

    let _ = nodes[0].request_focus();
    assert!(nodes[0].has_primary_focus());
    show(&mut t, 1);
    assert!(!nodes[0].has_primary_focus(), "the tab is out of sight");
    assert!(!nodes[0].can_request_focus());
    let _ = nodes[1].request_focus();
    assert!(nodes[1].has_primary_focus());

    show(&mut t, 0);
    assert!(nodes[0].has_primary_focus());
    nodes[0].unfocus();
    show(&mut t, 1);
    assert!(nodes[1].has_primary_focus());
    show(&mut t, 0);
    assert!(!nodes[0].has_primary_focus(), "it was left without it");
    t.finish();
}

/// The tab shown leaves with the bar's last item, and the one that takes its
/// place has the focus it was left with.
pub fn a_tab_that_leaves_with_the_focus_gives_it_back() {
    let nodes = ["first", "second", "third"].map(FocusNode::with_debug_label);
    let controller = CupertinoTabController::new(0);
    let scaffold = |tabs: usize| {
        let items = (0..tabs).map(|_| CupertinoTabBarItem::new(Icon::new(IconData::new(0xF3A1))));
        let held = nodes.clone();
        CupertinoTabScaffold::new(
            CupertinoTabBar::new(items.collect::<Vec<_>>()),
            controller.clone(),
            move |_, index| {
                Focus::new(SizedBox::new(10.0, 10.0))
                    .focus_node(Rc::clone(&held[index]))
                    .boxed()
            },
        )
    };
    let mut t = Tester::mount_unobserved(scaffold(3), scaffold_window());
    t.pump();
    let _ = nodes[0].request_focus();
    controller.set_index(2).expect("no build is running");
    t.pump();
    let _ = nodes[2].request_focus();
    assert!(nodes[2].has_primary_focus());

    controller.set_index(0).expect("no build is running");
    t.replace_root(scaffold(2));
    t.pump();
    assert!(nodes[0].has_primary_focus());
    t.finish();
}
