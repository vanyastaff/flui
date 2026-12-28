//! The keyboard follows the navigator: focus enters the current route, keys
//! reach only the route on top, and the back and dismiss keys pop the right
//! route.

use std::cell::{Cell, RefCell};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;
use std::time::Duration;

use flui_foundation::geometry::Offset;
use flui_interaction::focus::FocusNode;
use flui_painting::Alignment;
use flui_platform::TargetPlatform;
use flui_platform::input::keyboard::{Key, Modifiers, NamedKey};
use flui_platform::input::pointer::PointerButton;
use flui_testing::replay::MouseScript;
use flui_view::prelude::*;
use flui_view::{BoxedView, BuildContext};
use flui_widgets::__test_access::{Navigator, NavigatorHandle, NavigatorObserver, NavigatorRoute};
use flui_widgets::{Actions, ActivateIntent, CallbackAction, Focus};
use flui_widgets::{Align, AnimatedBuilder, Column, RawTextField, SizedBox, TextEditingController};
use flui_widgets::{
    PageRoute, PopupRoute, Route, RouteAnimation, RouteContentBuilder, RouteId, RouteSettings,
};

use super::{chord, down, press, tab, up};
use crate::common::harness::{Harness, mount};
use crate::common::{lay_out, tight};

const FRAME: Duration = Duration::from_millis(50);

/// A focusable 40 × 40 control that counts its activations.
fn control(label: &'static str, activations: &Rc<Cell<u32>>) -> BoxedView {
    let counted = Rc::clone(activations);
    Actions::new(Focus::new(SizedBox::new(40.0, 40.0)).debug_label(label))
        .action(CallbackAction::new(move |_ctx, _: &ActivateIntent| {
            counted.set(counted.get() + 1);
        }))
        .into_view()
        .boxed()
}

/// A page route whose page is one control at the bottom right.
fn page(label: &'static str, activations: &Rc<Cell<u32>>) -> PageRoute<i32> {
    let activations = Rc::clone(activations);
    PageRoute::new(
        move |_: &dyn BuildContext, _: &RouteAnimation, _: &RouteAnimation| {
            Align::new(Alignment::BOTTOM_RIGHT)
                .child(control(label, &activations))
                .into_view()
                .boxed()
        },
    )
}

/// A dismissible popup with one control at the bottom right.
fn dialog(label: &'static str, activations: &Rc<Cell<u32>>) -> PopupRoute<i32> {
    let activations = Rc::clone(activations);
    PopupRoute::new(
        move |_: &dyn BuildContext, _: &RouteAnimation, _: &RouteAnimation| {
            Align::new(Alignment::BOTTOM_RIGHT)
                .child(control(label, &activations))
                .into_view()
                .boxed()
        },
    )
    .barrier_dismissible(true)
}

/// A route content builder whose page is a "first" control and an
/// `autofocus` text field whose focus node is labelled `field`, holding
/// `text`.
fn field_page(
    text: &str,
) -> impl Fn(&dyn BuildContext, &RouteAnimation, &RouteAnimation) -> BoxedView + 'static {
    let node = FocusNode::with_debug_label("field");
    let controller = TextEditingController::with_text(text);
    move |_, _, _| {
        Column::new((
            Focus::new(SizedBox::new(40.0, 40.0)).debug_label("first"),
            SizedBox::new(200.0, 40.0).child(
                RawTextField::new(controller.clone())
                    .focus_node(Rc::clone(&node))
                    .autofocus(true),
            ),
        ))
        .into_view()
        .boxed()
    }
}

/// A navigator whose home page is one control at the top left.
fn home(activations: &Rc<Cell<u32>>) -> (NavigatorHandle, Harness) {
    let navigator = NavigatorHandle::new(flui_foundation::BuildPhase::default());
    let counted = Rc::clone(activations);
    navigator.seed_initial(PageRoute::<i32>::new(move |_, _, _| {
        control("home", &counted)
    }));
    let harness = mount(Navigator::new(navigator.clone()));
    (navigator, harness)
}

fn settle(harness: &mut Harness) {
    for _ in 0..10 {
        harness.pump_for(FRAME);
    }
}

fn focused(harness: &Harness) -> Option<String> {
    harness
        .focus_manager()
        .primary_focus()
        .and_then(|node| node.debug_label().map(str::to_owned))
}

fn enter() -> Key {
    Key::Named(NamedKey::Enter)
}

/// The platform's Back chord: Cmd+[ on Apple, Alt+Left elsewhere.
fn back_chord() -> (Key, Modifiers) {
    if matches!(
        TargetPlatform::Unknown,
        TargetPlatform::MacOS | TargetPlatform::iOS
    ) {
        (Key::character("["), Modifiers::META)
    } else {
        (Key::Named(NamedKey::ArrowLeft), Modifiers::ALT)
    }
}

/// The first Tab of a fresh window lands in the current route, and with a
/// popup open it lands in the popup, not in the page the popup covers. The
/// first Shift+Tab lands on the current route's last control, again never
/// on the covered page.
pub(crate) fn first_tab_enters_the_current_route() {
    let (home_count, popup_count) = (Rc::new(Cell::new(0)), Rc::new(Cell::new(0)));
    let (navigator, mut harness) = home(&home_count);
    harness.tick();
    let manager = harness.focus_manager();
    assert_eq!(focused(&harness), None, "mounting takes no focus");
    assert!(tab(&manager));
    assert_eq!(focused(&harness).as_deref(), Some("home"));

    drop(navigator.push(dialog("dialog", &popup_count)));
    settle(&mut harness);
    manager.unfocus();
    assert!(tab(&manager));
    assert_eq!(
        focused(&harness).as_deref(),
        Some("dialog"),
        "the covered page is not a Tab stop"
    );

    // A route of two controls: Tab enters at the first, Shift+Tab at the last.
    drop(navigator.push(PopupRoute::<i32>::new(|_, _, _| {
        Column::new((
            Focus::new(SizedBox::new(40.0, 40.0)).debug_label("first"),
            Focus::new(SizedBox::new(40.0, 40.0)).debug_label("last"),
        ))
        .into_view()
        .boxed()
    })));
    settle(&mut harness);
    for (entry, shift, expected) in [("Tab", false, "first"), ("Shift+Tab", true, "last")] {
        manager.unfocus();
        let modifiers = if shift {
            Modifiers::SHIFT
        } else {
            Modifiers::NONE
        };
        assert!(chord(&manager, &Key::Named(NamedKey::Tab), modifiers));
        assert_eq!(
            focused(&harness).as_deref(),
            Some(expected),
            "{entry} with nothing focused enters the top route at its {expected} control"
        );
    }
}

/// A push moves the focus out of the page below into the new route: the first
/// control by default, and the route's `autofocus` control when it has one,
/// until the user moves the focus themselves.
pub(crate) fn push_moves_focus_into_the_new_route() {
    let home_count = Rc::new(Cell::new(0));
    let (navigator, mut harness) = home(&home_count);
    harness.tick();
    assert!(tab(&harness.focus_manager()));
    assert_eq!(focused(&harness).as_deref(), Some("home"));

    drop(navigator.push(PopupRoute::<i32>::new(|_, _, _| {
        Column::new((
            Focus::new(SizedBox::new(40.0, 40.0)).debug_label("first"),
            Focus::new(SizedBox::new(40.0, 40.0)).debug_label("second"),
        ))
        .into_view()
        .boxed()
    })));
    settle(&mut harness);
    assert_eq!(
        focused(&harness).as_deref(),
        Some("first"),
        "the new route takes the focus from the page below"
    );

    drop(navigator.push(PopupRoute::<i32>::new(|_, _, _| {
        Column::new((
            Focus::new(SizedBox::new(40.0, 40.0)).debug_label("first"),
            Focus::new(SizedBox::new(40.0, 40.0))
                .debug_label("title")
                .autofocus(true),
        ))
        .into_view()
        .boxed()
    })));
    settle(&mut harness);
    assert_eq!(
        focused(&harness).as_deref(),
        Some("title"),
        "the autofocus control replaces the route's provisional first focus"
    );

    drop(navigator.push(PopupRoute::<i32>::new(field_page(""))));
    settle(&mut harness);
    assert_eq!(
        focused(&harness).as_deref(),
        Some("field"),
        "a text field's autofocus replaces it too"
    );

    let late = LateAutofocus::new();
    drop(navigator.push(late.route()));
    settle(&mut harness);
    assert_eq!(focused(&harness).as_deref(), Some("opening"));
    assert!(tab(&harness.focus_manager()));
    assert_eq!(focused(&harness).as_deref(), Some("next"));
    late.show();
    settle(&mut harness);
    assert_eq!(
        focused(&harness).as_deref(),
        Some("next"),
        "once the user moved the focus, an autofocus no longer replaces it"
    );
}

/// A page whose `autofocus` control appears only when [`show`](Self::show) is
/// called, after the route has taken its first focus.
struct LateAutofocus {
    changed: Rc<flui_foundation::ChangeNotifier>,
    shown: Rc<Cell<bool>>,
}

impl LateAutofocus {
    fn new() -> Self {
        Self {
            changed: Rc::new(flui_foundation::ChangeNotifier::new()),
            shown: Rc::new(Cell::new(false)),
        }
    }

    /// A page route with "opening" and "next" controls, then the late one.
    fn route(&self) -> PageRoute<i32> {
        let (changed, shown) = (Rc::clone(&self.changed), Rc::clone(&self.shown));
        PageRoute::new(move |_, _, _| {
            let shown = Rc::clone(&shown);
            Column::new((
                Focus::new(SizedBox::new(40.0, 40.0)).debug_label("opening"),
                Focus::new(SizedBox::new(40.0, 40.0)).debug_label("next"),
                AnimatedBuilder::new(changed.clone(), move || -> BoxedView {
                    if shown.get() {
                        Focus::new(SizedBox::new(40.0, 40.0))
                            .debug_label("late")
                            .autofocus(true)
                            .into_view()
                            .boxed()
                    } else {
                        SizedBox::new(0.0, 0.0).into_view().boxed()
                    }
                }),
            ))
            .into_view()
            .boxed()
        })
    }

    fn show(&self) {
        self.shown.set(true);
        self.changed.notify_listeners();
    }
}

/// Closing a route restores the focus its page had, and an `autofocus` control
/// that appears in the page afterwards does not take it back.
pub(crate) fn late_autofocus_does_not_override_the_restored_focus() {
    let counts = Rc::new(Cell::new(0));
    let navigator = NavigatorHandle::new(flui_foundation::BuildPhase::default());
    navigator.seed_initial(page("base", &counts));
    let mut harness = mount(Navigator::new(navigator.clone()));
    harness.tick();

    let late = LateAutofocus::new();
    drop(navigator.push(late.route()));
    settle(&mut harness);
    assert_eq!(focused(&harness).as_deref(), Some("opening"));

    drop(navigator.push(dialog("dialog", &counts)));
    settle(&mut harness);
    assert!(navigator.pop());
    settle(&mut harness);
    assert_eq!(focused(&harness).as_deref(), Some("opening"));

    late.show();
    settle(&mut harness);
    assert_eq!(
        focused(&harness).as_deref(),
        Some("opening"),
        "the restored focus is final"
    );
}

/// Closing the top route returns the focus to the control that was focused
/// when the route opened, not to the first control of the page.
pub(crate) fn pop_restores_the_opening_element() {
    let counts = Rc::new(Cell::new(0));
    let navigator = NavigatorHandle::new(flui_foundation::BuildPhase::default());
    let shared = Rc::clone(&counts);
    navigator.seed_initial(PageRoute::<i32>::new(move |_, _, _| {
        Column::new((control("first", &shared), control("second", &shared)))
            .into_view()
            .boxed()
    }));
    let mut harness = mount(Navigator::new(navigator.clone()));
    harness.tick();
    let manager = harness.focus_manager();
    assert!(tab(&manager));
    assert!(tab(&manager));
    assert_eq!(focused(&harness).as_deref(), Some("second"));

    drop(navigator.push(dialog("dialog", &counts)));
    settle(&mut harness);
    assert_eq!(focused(&harness).as_deref(), Some("dialog"));

    assert!(navigator.pop());
    settle(&mut harness);
    assert_eq!(
        focused(&harness).as_deref(),
        Some("second"),
        "the focus returns to the element that opened the route"
    );

    // A row of a focusable list, moved to by the arrow keys, is the opening
    // element as any other control is.
    let navigator = NavigatorHandle::new(flui_foundation::BuildPhase::default());
    let shared = Rc::clone(&counts);
    navigator.seed_initial(PageRoute::<i32>::new(move |_, _, _| {
        let shared = Rc::clone(&shared);
        SizedBox::new(300.0, 200.0)
            .child(
                flui_widgets::ListView::builder(ROWS.len(), 40.0, move |index| {
                    ROWS.get(index).map(|label| control(label, &shared))
                })
                .focusable(true),
            )
            .into_view()
            .boxed()
    }));
    let mut harness = mount(Navigator::new(navigator.clone()));
    harness.tick();
    let manager = harness.focus_manager();
    assert!(tab(&manager));
    settle(&mut harness);
    assert_eq!(focused(&harness).as_deref(), Some("row0"));
    for _ in 0..3 {
        assert!(press(&manager, &Key::Named(NamedKey::ArrowDown)));
        settle(&mut harness);
    }
    assert_eq!(focused(&harness).as_deref(), Some("row3"));

    drop(navigator.push(dialog("dialog", &counts)));
    settle(&mut harness);
    assert_eq!(focused(&harness).as_deref(), Some("dialog"));
    assert!(navigator.pop());
    settle(&mut harness);
    assert_eq!(
        focused(&harness).as_deref(),
        Some("row3"),
        "the focus returns to the list row that opened the route"
    );
}

/// The labels of the list rows in `pop_restores_the_opening_element`.
const ROWS: [&str; 12] = [
    "row0", "row1", "row2", "row3", "row4", "row5", "row6", "row7", "row8", "row9", "row10",
    "row11",
];

/// Records the routes a navigator reports removed.
#[derive(Default)]
struct Removals(RefCell<Vec<RouteId>>);

impl NavigatorObserver for Removals {
    fn did_remove(&self, route: RouteId, _previous: Option<RouteId>) {
        self.0.borrow_mut().push(route);
    }
}

/// Closing a route whose page's restored control has a focus listener that
/// panics still closes it: the panic reaches the caller, and the observers
/// hear the removal, the route leaves the overlay, and the keyboard reaches
/// only the page below.
pub(crate) fn a_panicking_restored_focus_listener_still_closes_the_route() {
    let counts = Rc::new(Cell::new(0));
    let armed = Rc::new(Cell::new(false));
    let navigator = NavigatorHandle::new(flui_foundation::BuildPhase::default());
    let trap = Rc::clone(&armed);
    navigator.seed_initial(PageRoute::<i32>::new(move |_, _, _| {
        let trap = Rc::clone(&trap);
        Focus::new(SizedBox::new(40.0, 40.0))
            .debug_label("home")
            .on_focus_change(move |_, focused| {
                let trapped = focused && trap.replace(false);
                assert!(!trapped, "restored focus listener");
            })
            .into_view()
            .boxed()
    }));
    let removals = Rc::new(Removals::default());
    navigator.add_observer(Rc::clone(&removals) as Rc<dyn NavigatorObserver>);
    let mut harness = mount(Navigator::new(navigator.clone()));
    harness.tick();
    let manager = harness.focus_manager();
    assert!(tab(&manager));
    drop(navigator.push(dialog("dialog", &counts)));
    settle(&mut harness);
    assert_eq!(focused(&harness).as_deref(), Some("dialog"));

    let dialog = *navigator.route_ids().last().expect("the dialog is on top");
    armed.set(true);
    let payload = catch_unwind(AssertUnwindSafe(|| navigator.remove_route(dialog)))
        .expect_err("the listener's panic reaches the caller");
    assert_eq!(
        payload.downcast_ref::<&str>(),
        Some(&"restored focus listener")
    );
    assert_eq!(
        *removals.0.borrow_mut(),
        [dialog],
        "observers hear the removal"
    );
    settle(&mut harness);
    assert_eq!(navigator.route_ids().len(), 1);
    manager.unfocus();
    for _ in 0..3 {
        assert!(tab(&manager));
        assert_eq!(
            focused(&harness).as_deref(),
            Some("home"),
            "the closed dialog is no Tab stop"
        );
    }
}

/// A capture whose destructor panics unless a panic is already unwinding.
struct Bomb;

impl Drop for Bomb {
    fn drop(&mut self) {
        assert!(std::thread::panicking(), "route capture destructor");
    }
}

/// A route whose overlay entry's builder alone owns a [`Bomb`]: the route
/// hands it over when the navigator asks for its content, and counts its
/// disposals.
struct BombRoute {
    settings: RouteSettings,
    bomb: RefCell<Option<Bomb>>,
    disposals: Rc<Cell<u32>>,
}

impl Route for BombRoute {
    type Output = ();

    fn settings(&self) -> &RouteSettings {
        &self.settings
    }

    fn dispose(&mut self) {
        self.disposals.set(self.disposals.get() + 1);
    }
}

impl NavigatorRoute for BombRoute {
    fn content_builder(&self) -> RouteContentBuilder {
        let bomb = self.bomb.borrow_mut().take();
        Rc::new(move |_| {
            let _held = &bomb;
            SizedBox::new(40.0, 40.0).into_view().boxed()
        })
    }
}

/// An observer that panics at a removal does not keep the removed route from
/// being retired: its overlay entry, the last owner of a capture whose
/// destructor panics too, is retained rather than replacing the observer's
/// failure, and the route is still disposed.
pub(crate) fn a_panicking_observer_keeps_the_removal_failure_first() {
    struct PanicsOnRemove;
    impl NavigatorObserver for PanicsOnRemove {
        fn did_remove(&self, _route: RouteId, _previous: Option<RouteId>) {
            panic!("remove observer");
        }
    }
    let counts = Rc::new(Cell::new(0));
    let (navigator, mut harness) = home(&counts);
    harness.tick();
    let disposals = Rc::new(Cell::new(0));
    drop(navigator.push(BombRoute {
        settings: RouteSettings::default(),
        bomb: RefCell::new(Some(Bomb)),
        disposals: Rc::clone(&disposals),
    }));
    settle(&mut harness);
    let route = *navigator.route_ids().last().expect("the route is on top");
    navigator.add_observer(Rc::new(PanicsOnRemove));
    harness.swap_root(SizedBox::new(1.0, 1.0));
    settle(&mut harness);

    let payload = catch_unwind(AssertUnwindSafe(|| navigator.remove_route(route)))
        .expect_err("the observer's panic reaches the caller");
    assert_eq!(payload.downcast_ref::<&str>(), Some(&"remove observer"));
    assert_eq!(navigator.route_ids().len(), 1, "the route is gone");
    assert_eq!(disposals.get(), 1, "and disposed");
}

/// A nested navigator whose top changed while a dialog covered its page does
/// not take the focus when the dialog closes: it returns to the control that
/// opened the dialog.
pub(crate) fn a_covered_nested_navigator_does_not_take_the_restored_focus() {
    let counts = Rc::new(Cell::new(0));
    let outer = NavigatorHandle::new(flui_foundation::BuildPhase::default());
    let inner = NavigatorHandle::new(flui_foundation::BuildPhase::default());
    inner.seed_initial(page("inner-home", &counts));
    let (nested, shared) = (inner.clone(), Rc::clone(&counts));
    outer.seed_initial(PageRoute::<i32>::new(move |_, _, _| {
        Column::new((
            control("opener", &shared),
            SizedBox::new(200.0, 200.0).child(Navigator::new(nested.clone())),
        ))
        .into_view()
        .boxed()
    }));
    let mut harness = mount(Navigator::new(outer.clone()));
    harness.tick();
    let manager = harness.focus_manager();
    assert!(tab(&manager));
    assert_eq!(focused(&harness).as_deref(), Some("opener"));

    drop(outer.push(dialog("dialog", &counts)));
    settle(&mut harness);
    assert_eq!(focused(&harness).as_deref(), Some("dialog"));
    drop(inner.push(page("inner-detail", &counts)));
    settle(&mut harness);
    assert_eq!(
        focused(&harness).as_deref(),
        Some("dialog"),
        "the covered page's navigator takes no focus from the dialog"
    );

    assert!(outer.pop());
    settle(&mut harness);
    assert_eq!(
        focused(&harness).as_deref(),
        Some("opener"),
        "the focus returns to the control that opened the dialog"
    );
}

/// While a route enters or leaves, a key reaches only the route on top: the
/// page it covers or uncovers is neither focused nor activated by it.
pub(crate) fn keys_during_transition_reach_only_the_top_route() {
    let (home_count, popup_count) = (Rc::new(Cell::new(0)), Rc::new(Cell::new(0)));
    let (navigator, mut harness) = home(&home_count);
    harness.tick();
    let manager = harness.focus_manager();
    assert!(tab(&manager));

    // The push has just begun: the popup has not built yet, so the page it
    // covers is the only thing that could take the key.
    drop(navigator.push(dialog("dialog", &popup_count)));
    let _ = press(&manager, &enter());
    assert_eq!(home_count.get(), 0, "the covered page ignores the key");

    harness.pump_for(FRAME);
    assert_eq!(focused(&harness).as_deref(), Some("dialog"));
    for _ in 0..3 {
        let _ = tab(&manager);
        assert_eq!(focused(&harness).as_deref(), Some("dialog"));
    }
    let _ = press(&manager, &enter());
    assert_eq!((home_count.get(), popup_count.get()), (0, 1));
    settle(&mut harness);

    // The popup is leaving: the page below is current again.
    assert!(navigator.pop());
    harness.pump_for(FRAME);
    let _ = press(&manager, &enter());
    assert_eq!(
        (home_count.get(), popup_count.get()),
        (1, 1),
        "the leaving popup does not take the key"
    );
    settle(&mut harness);

    // A push cancelled by Back mid-transition hands the focus back to the
    // element that opened it, and the cancelled page takes no key.
    let (back, modifiers) = back_chord();
    drop(navigator.push(page("detail", &popup_count)));
    harness.pump_for(FRAME);
    assert_eq!(focused(&harness).as_deref(), Some("detail"));
    assert!(chord(&manager, &back, modifiers), "Back cancels the push");
    harness.pump_for(FRAME);
    assert_eq!(
        focused(&harness).as_deref(),
        Some("home"),
        "the cancelled push restores the opening element"
    );
    let _ = press(&manager, &enter());
    assert_eq!(
        (home_count.get(), popup_count.get()),
        (2, 1),
        "the cancelled page does not take the key"
    );

    // Space held on the page while a push moves the focus into the popup:
    // its release activates neither the covered page nor the popup.
    let space = Key::character(" ");
    let _ = down(&manager, &space);
    drop(navigator.push(dialog("dialog", &popup_count)));
    harness.pump_for(FRAME);
    assert_eq!(focused(&harness).as_deref(), Some("dialog"));
    up(&manager, &space);
    assert_eq!(
        (home_count.get(), popup_count.get()),
        (2, 1),
        "a release whose press the covered page took activates nothing"
    );
}

/// Back pops the current page and nothing at the bottom of the stack;
/// Escape pops a dismissible popup and never a page.
pub(crate) fn back_keys_pop_only_the_current_page() {
    let counts = Rc::new(Cell::new(0));
    let (navigator, mut harness) = home(&counts);
    harness.tick();
    let manager = harness.focus_manager();
    let (back, modifiers) = back_chord();
    let escape = Key::Named(NamedKey::Escape);

    assert!(tab(&manager));
    assert!(
        !chord(&manager, &back, modifiers),
        "nothing to go back to: the key reaches the host"
    );
    assert_eq!(navigator.route_ids().len(), 1);

    drop(navigator.push(page("detail", &counts)));
    settle(&mut harness);
    assert_eq!(focused(&harness).as_deref(), Some("detail"));
    assert!(!press(&manager, &escape), "Escape never pops a page");
    settle(&mut harness);
    assert_eq!(navigator.route_ids().len(), 2);

    assert!(chord(&manager, &back, modifiers));
    settle(&mut harness);
    assert_eq!(navigator.route_ids().len(), 1, "Back popped the page");
    assert_eq!(focused(&harness).as_deref(), Some("home"));

    drop(navigator.push(PageRoute::<i32>::new(field_page("draft"))));
    settle(&mut harness);
    assert_eq!(focused(&harness).as_deref(), Some("field"));
    assert!(chord(&manager, &back, modifiers));
    settle(&mut harness);
    assert_eq!(
        navigator.route_ids().len(),
        1,
        "Back from inside a text field pops the page; the field does not take it"
    );
    assert_eq!(focused(&harness).as_deref(), Some("home"));

    drop(navigator.push(dialog("dialog", &counts)));
    settle(&mut harness);
    assert!(press(&manager, &escape), "Escape dismisses the popup");
    settle(&mut harness);
    assert_eq!(navigator.route_ids().len(), 1);

    drop(navigator.push(dialog("dialog", &counts)));
    settle(&mut harness);
    assert!(press(&manager, &Key::Named(NamedKey::BrowserBack)));
    settle(&mut harness);
    assert_eq!(
        navigator.route_ids().len(),
        1,
        "BrowserBack pops a popup too"
    );

    // The mouse's back button (XButton1), through the runtime's pointer
    // input, pops the current page and nothing at the bottom of the stack.
    let navigator = NavigatorHandle::new(flui_foundation::BuildPhase::default());
    let counted = Rc::clone(&counts);
    navigator.seed_initial(PageRoute::<i32>::new(move |_, _, _| {
        control("home", &counted)
    }));
    let mut laid = lay_out(Navigator::new(navigator.clone()), tight(800.0, 600.0));
    let back_button = || {
        MouseScript::new("back button")
            .press_button(Offset::new(10.0, 10.0), PointerButton::BACK)
            .release()
            .build()
            .expect("the back button is released")
    };
    drop(navigator.push(page("detail", &counts)));
    laid.pump_for(Duration::from_millis(500));
    assert_eq!(navigator.route_ids().len(), 2);
    laid.replay(&back_button());
    laid.pump_for(Duration::from_millis(500));
    assert_eq!(
        navigator.route_ids().len(),
        1,
        "the back button popped the page"
    );
    laid.replay(&back_button());
    laid.pump_for(Duration::from_millis(500));
    assert_eq!(
        navigator.route_ids().len(),
        1,
        "and does nothing at the bottom of the stack"
    );
}

/// Back from inside a nested navigator pops the nested navigator while it has
/// a route to pop, then the enclosing navigator's route; with nothing to pop in
/// either, the key reaches the host.
pub(crate) fn back_keys_pop_the_enclosing_navigator_at_a_nested_root() {
    let counts = Rc::new(Cell::new(0));
    let (outer, mut harness) = home(&counts);
    let inner = NavigatorHandle::new(flui_foundation::BuildPhase::default());
    inner.seed_initial(page("inner-home", &counts));
    let nested = inner.clone();
    drop(outer.push(PageRoute::<i32>::new(move |_, _, _| {
        SizedBox::new(200.0, 200.0)
            .child(Navigator::new(nested.clone()))
            .into_view()
            .boxed()
    })));
    settle(&mut harness);
    let manager = harness.focus_manager();
    if focused(&harness).as_deref() != Some("inner-home") {
        assert!(tab(&manager));
    }
    assert_eq!(focused(&harness).as_deref(), Some("inner-home"));
    let (back, modifiers) = back_chord();

    drop(inner.push(page("inner-detail", &counts)));
    settle(&mut harness);
    assert_eq!(focused(&harness).as_deref(), Some("inner-detail"));
    assert!(chord(&manager, &back, modifiers));
    settle(&mut harness);
    assert_eq!(
        (inner.route_ids().len(), outer.route_ids().len()),
        (1, 2),
        "Back pops the nested navigator first"
    );

    assert_eq!(focused(&harness).as_deref(), Some("inner-home"));
    assert!(
        chord(&manager, &back, modifiers),
        "the nested navigator's first route lets Back reach the enclosing one"
    );
    settle(&mut harness);
    assert_eq!(outer.route_ids().len(), 1, "Back popped the enclosing page");
    assert_eq!(focused(&harness).as_deref(), Some("home"));

    assert!(
        !chord(&manager, &back, modifiers),
        "nothing to go back to: the key reaches the host"
    );
}

/// A page whose build fails while `fails` is set, so the page is an error
/// view with nothing focusable.
#[derive(Clone)]
struct FailingPage {
    fails: bool,
}

impl flui_view::StatelessView for FailingPage {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        assert!(!self.fails, "the page failed");
        SizedBox::new(40.0, 40.0)
    }
}

impl flui_view::View for FailingPage {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateless(self)
    }
}

/// With nothing focusable on the page (an error view in place of a page
/// whose build failed, or a page of plain content), focus rests on the
/// route's own scope, and the back key still pops the page and Escape a
/// dismissible popup.
pub(crate) fn back_keys_leave_a_page_with_nothing_focusable() {
    let counts = Rc::new(Cell::new(0));
    let (navigator, mut harness) = home(&counts);
    harness.tick();
    let manager = harness.focus_manager();
    let (back, modifiers) = back_chord();
    let route_scope = || {
        manager
            .primary_focus()
            .expect("the route's scope holds focus")
            .debug_label()
            .map(str::to_owned)
    };

    for (page, fails) in [("failed page", true), ("plain page", false)] {
        drop(navigator.push(PageRoute::<i32>::new(move |_, _, _| {
            FailingPage { fails }.into_view().boxed()
        })));
        settle(&mut harness);
        let pushed = navigator.route_ids().len();
        assert_eq!(pushed, 2, "{page}");
        assert_eq!(
            route_scope().as_deref(),
            Some("ModalRoute Focus Scope"),
            "{page}"
        );
        assert!(chord(&manager, &back, modifiers), "{page}: Back is handled");
        settle(&mut harness);
        assert_eq!(navigator.route_ids().len(), 1, "{page}: Back popped it");
    }

    drop(
        navigator.push(
            PopupRoute::<i32>::new(|_, _, _| FailingPage { fails: true }.into_view().boxed())
                .barrier_dismissible(true),
        ),
    );
    settle(&mut harness);
    assert!(press(&manager, &Key::Named(NamedKey::Escape)));
    settle(&mut harness);
    assert_eq!(
        navigator.route_ids().len(),
        1,
        "Escape dismissed the failed popup"
    );
}

/// `GoBack` pops a second page, invokes a root route's `PopScope(can_pop: false)`
/// while consuming the key, and leaves the key to the host at an unguarded root.
pub(crate) fn go_back_pops_and_honours_root_pop_scope() {
    use flui_foundation::ChangeNotifier;
    use flui_widgets::{PopOutcome, PopScope};

    let counts = Rc::new(Cell::new(0));
    let can_pop = Rc::new(Cell::new(false));
    let toggle = ChangeNotifier::new();
    let outcomes: Rc<RefCell<Vec<PopOutcome>>> = Rc::new(RefCell::new(Vec::new()));

    let navigator = NavigatorHandle::new(flui_foundation::BuildPhase::default());
    let home_counts = Rc::clone(&counts);
    let scope_can_pop = Rc::clone(&can_pop);
    let scope_outcomes = Rc::clone(&outcomes);
    let page_toggle = toggle.clone();
    navigator.seed_initial(PageRoute::<i32>::new(move |_, _, _| {
        let recorded = Rc::clone(&scope_outcomes);
        let counts = Rc::clone(&home_counts);
        let allow_pop = Rc::clone(&scope_can_pop);
        let listenable: Rc<dyn flui_foundation::Listenable> = Rc::new(page_toggle.clone());
        AnimatedBuilder::new(listenable, move || {
            let recorded = Rc::clone(&recorded);
            PopScope::new(control("home", &counts))
                .can_pop(allow_pop.get())
                .on_pop_invoked(move |_ctx, pop| {
                    recorded.borrow_mut().push(pop.outcome());
                })
                .into_view()
                .boxed()
        })
        .into_view()
        .boxed()
    }));
    let mut harness = mount(Navigator::new(navigator.clone()));
    settle(&mut harness);
    let manager = harness.focus_manager();
    assert!(tab(&manager));
    assert!(
        navigator.handles_back(),
        "root PopScope(can_pop: false) claims system Back"
    );

    drop(navigator.push(page("detail", &counts)));
    settle(&mut harness);
    assert_eq!(navigator.route_ids().len(), 2);
    assert!(
        press(&manager, &Key::Named(NamedKey::GoBack)),
        "GoBack pops the second page"
    );
    settle(&mut harness);
    assert_eq!(navigator.route_ids().len(), 1);
    assert!(outcomes.borrow().is_empty());

    assert!(
        press(&manager, &Key::Named(NamedKey::GoBack)),
        "GoBack on a root route with PopScope(can_pop: false) is consumed"
    );
    settle(&mut harness);
    assert_eq!(navigator.route_ids().len(), 1);
    assert_eq!(*outcomes.borrow(), [PopOutcome::Refused]);

    can_pop.set(true);
    toggle.notify_listeners();
    settle(&mut harness);
    assert!(
        !navigator.handles_back(),
        "unguarded root route releases system Back to the host"
    );
    assert!(
        !press(&manager, &Key::Named(NamedKey::GoBack)),
        "GoBack at an unguarded root route reaches the host"
    );
}

/// A page a callback opens while another leaves keeps the keyboard: a scope of
/// the leaving page, or a control of the page below as the focus returns to it.
/// The route the pop uncovered takes no focus from it.
pub(crate) fn a_page_pushed_as_another_leaves_takes_the_focus() {
    use flui_widgets::PopScope;

    for from_scope in [true, false] {
        let counts = Rc::new(Cell::new(0));
        let navigator = NavigatorHandle::new(flui_foundation::BuildPhase::default());
        let opens = Rc::new(Cell::new(false));
        let open = {
            let (navigator, counts, opens) = (navigator.clone(), Rc::clone(&counts), opens.clone());
            Rc::new(move || {
                if opens.take() {
                    drop(navigator.push(page("opened", &counts)));
                }
            })
        };
        let returned = Rc::clone(&open);
        navigator.seed_initial(PageRoute::<i32>::new(move |_, _, _| {
            let returned = Rc::clone(&returned);
            Focus::new(SizedBox::new(40.0, 40.0))
                .debug_label("home")
                .on_focus_change(move |_ctx, focused| {
                    if focused && !from_scope {
                        returned();
                    }
                })
                .into_view()
                .boxed()
        }));
        let mut harness = mount(Navigator::new(navigator.clone()));
        settle(&mut harness);
        assert!(tab(&harness.focus_manager()));
        assert_eq!(focused(&harness).as_deref(), Some("home"));

        let left = Rc::clone(&open);
        let detail = Rc::clone(&counts);
        drop(navigator.push(PageRoute::<i32>::new(move |_, _, _| {
            let left = Rc::clone(&left);
            PopScope::new(control("detail", &detail))
                .on_pop_invoked(move |_ctx, _| {
                    if from_scope {
                        left();
                    }
                })
                .into_view()
                .boxed()
        })));
        settle(&mut harness);
        assert_eq!(focused(&harness).as_deref(), Some("detail"));

        opens.set(true);
        assert!(navigator.pop());
        settle(&mut harness);
        assert_eq!(navigator.route_ids().len(), 2, "the callback opened a page");
        assert_eq!(
            focused(&harness).as_deref(),
            Some("opened"),
            "from a scope: {from_scope}"
        );
        let manager = harness.focus_manager();
        manager.unfocus();
        assert!(tab(&manager));
        assert_eq!(
            focused(&harness).as_deref(),
            Some("opened"),
            "the opened page is a Tab stop, from a scope: {from_scope}"
        );
    }
}

/// A Back pressed while the scopes of a nested navigator's page hear a refusal
/// is taken there: the page around the navigator is not popped in its place.
pub(crate) fn a_back_during_a_refusal_goes_no_further() {
    use flui_widgets::{PopOutcome, PopScope};

    let counts = Rc::new(Cell::new(0));
    let (outer, mut harness) = home(&counts);
    let manager = harness.focus_manager();
    let inner = NavigatorHandle::new(flui_foundation::BuildPhase::default());
    inner.seed_initial(page("inner-home", &counts));
    let nested = inner.clone();
    drop(outer.push(PageRoute::<i32>::new(move |_, _, _| {
        Navigator::new(nested.clone()).into_view().boxed()
    })));
    settle(&mut harness);
    let heard = Rc::new(RefCell::new(Vec::new()));
    let taken = Rc::new(Cell::new(None));
    let (told, answer, keys) = (Rc::clone(&heard), Rc::clone(&taken), Rc::clone(&manager));
    drop(inner.push(PageRoute::<i32>::new(move |_, _, _| {
        let (told, answer, keys) = (Rc::clone(&told), Rc::clone(&answer), Rc::clone(&keys));
        PopScope::new(control("guarded", &counts))
            .can_pop(false)
            .on_pop_invoked(move |_ctx, pop| {
                told.borrow_mut().push(pop.outcome());
                if answer.get().is_none() {
                    answer.set(Some(press(&keys, &Key::Named(NamedKey::GoBack))));
                }
            })
            .into_view()
            .boxed()
    })));
    settle(&mut harness);
    assert_eq!(focused(&harness).as_deref(), Some("guarded"));

    assert!(inner.maybe_pop(), "the veto handles it");
    settle(&mut harness);
    assert_eq!(*heard.borrow(), [PopOutcome::Refused], "heard once");
    assert_eq!(taken.get(), Some(true), "the key is consumed");
    assert_eq!(outer.route_ids().len(), 2, "the page around it stays");
}
