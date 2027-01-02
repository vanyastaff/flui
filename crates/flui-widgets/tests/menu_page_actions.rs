//! The actions a page says are its own (`Actions::of_page`, ADR-0557 §5):
//! what a menu bar performs a command with where nobody has the focus.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use flui_foundation::BuildPhase;
use flui_interaction::focus::{FocusNode, FocusRequestOutcome, FocusScopeNode};
use flui_protocol::locator::Locator;
use flui_protocol::wire::Role;
use flui_testing::fixture::SharedSignal;
use flui_testing::scenario::{Find, TestWindow, Tester, WindowSpec, find};
use flui_view::BoxedView;
use flui_view::prelude::*;
use flui_widgets::__test_access::{Navigator, NavigatorHandle};
use flui_widgets::{
    Actions, CallbackAction, Column, Focus, FocusScope, GestureCommand, Intent, MenuBar,
    PageHandle, PageRoute, PopupRoute, RawButton, SingleActivator, SizedBox, Text, Visibility,
    WidgetsApp,
};

#[derive(Clone, Copy, Debug)]
struct Save;
impl Intent for Save {}

#[derive(Clone, Copy, Debug)]
struct Leave;
impl Intent for Leave {}

type Log = Rc<RefCell<Vec<&'static str>>>;

/// A scope that saves as `word`, around a node that takes the focus.
fn editor(log: &Log, word: &'static str, node: &Rc<FocusNode>) -> Actions {
    let log = Rc::clone(log);
    let body = Focus::new(SizedBox::new(120.0, 40.0)).focus_node(Rc::clone(node));
    Actions::new(body).action(CallbackAction::new(move |_ctx, _: &Save| {
        log.borrow_mut().push(word);
    }))
}

/// `page` below a bar whose File has Save with its key.
fn mount(page: impl IntoView) -> Tester {
    let app = WidgetsApp::new(page).builder(|_ctx, pages| {
        let save = GestureCommand::new("Save", Save).command_key(SingleActivator::character("s"));
        MenuBar::new(pages.expect("the application has pages"))
            .file([save.into()])
            .boxed()
    });
    let mut t = Tester::mount_in(app, TestWindow::new(WindowSpec::new(500, 300)));
    settle(&mut t);
    t
}

fn settle(t: &mut Tester) {
    for _ in 0..4 {
        t.pump_for(Duration::from_millis(16));
    }
}

fn save_by_key(t: &mut Tester) {
    t.press_keys(&["Control+s"]);
    settle(t);
}

fn choose_save(t: &mut Tester) {
    for title in ["File", "Save"] {
        t.tap(&item(title));
        settle(t);
    }
}

fn item(label: &str) -> Find {
    Find::from_locator(Locator::role(Role::MenuItem).name(label))
}

fn log(log: &Log) -> Vec<&'static str> {
    std::mem::take(&mut *log.borrow_mut())
}

/// In a window nobody has clicked into, Save is the page's, by its key and by
/// its entry; without the mark it is nobody's.
#[test]
fn a_page_saves_in_a_window_nobody_clicked_into() {
    let written = Log::default();
    let node = FocusNode::with_debug_label("editor");
    let mut t = mount(editor(&written, "saved", &node).of_page());
    save_by_key(&mut t);
    assert_eq!(log(&written), ["saved"]);
    choose_save(&mut t);
    assert_eq!(log(&written), ["saved"], "though the menu covers the page");
    t.finish();

    let mut t = mount(editor(&written, "saved", &node));
    save_by_key(&mut t);
    assert_eq!(log(&written), [""; 0]);
    t.finish();
}

/// The action at the focused widget comes first, and the page's counts beside
/// it.
#[test]
fn the_focused_widget_comes_before_its_page() {
    let written = Log::default();
    let (page, part, plain) = (
        FocusNode::with_debug_label("page"),
        FocusNode::with_debug_label("part"),
        FocusNode::with_debug_label("plain"),
    );
    let mut t = mount(Column::new(vec![
        editor(&written, "page saved", &page).of_page().boxed(),
        editor(&written, "part saved", &part).boxed(),
        Focus::new(SizedBox::new(120.0, 40.0))
            .focus_node(Rc::clone(&plain))
            .boxed(),
    ]));
    let _ = part.request_focus();
    save_by_key(&mut t);
    assert_eq!(log(&written), ["part saved"]);
    let _ = plain.request_focus();
    save_by_key(&mut t);
    choose_save(&mut t);
    assert_eq!(log(&written), ["page saved", "page saved"]);
    assert!(plain.has_primary_focus());
    t.finish();
}

/// Of two scopes of one page the one that had the focus last counts, and
/// before either had it neither does.
#[test]
fn of_two_scopes_the_one_that_had_the_focus_last_counts() {
    let written = Log::default();
    let (left, right) = (
        FocusNode::with_debug_label("left"),
        FocusNode::with_debug_label("right"),
    );
    let mut t = mount(Column::new(vec![
        editor(&written, "left saved", &left).of_page().boxed(),
        editor(&written, "right saved", &right).of_page().boxed(),
    ]));
    save_by_key(&mut t);
    assert_eq!(log(&written), [""; 0], "either would be a guess");
    for (node, word) in [(&right, "right saved"), (&left, "left saved")] {
        let _ = node.request_focus();
        node.unfocus();
        settle(&mut t);
        save_by_key(&mut t);
        assert_eq!(log(&written), [word]);
    }
    t.finish();
}

/// Of two scopes, one in the other, the inner one had the focus.
#[test]
fn of_a_scope_in_another_the_inner_counts() {
    let written = Log::default();
    let node = FocusNode::with_debug_label("part");
    let part = editor(&written, "part saved", &node).of_page();
    let word = Rc::clone(&written);
    let page = Actions::new(part)
        .action(CallbackAction::new(move |_ctx, _: &Save| {
            word.borrow_mut().push("page saved");
        }))
        .of_page();
    let mut t = mount(page);
    let _ = node.request_focus();
    node.unfocus();
    settle(&mut t);
    save_by_key(&mut t);
    assert_eq!(log(&written), ["part saved"]);
    t.finish();
}

/// A page inside the page of a shell is the nearer one, with the focus
/// nowhere and with it on the inner page's own scope, where the shell's action
/// is around it.
#[test]
fn the_page_in_a_shell_comes_before_the_shell() {
    let written = Log::default();
    let node = FocusNode::with_debug_label("editor");
    for is_marked in [true, false] {
        let inner = NavigatorHandle::new(BuildPhase::default());
        let page = editor(&written, "page saved", &node).of_page();
        inner.seed_initial(PageRoute::<()>::new(move |_ctx, _, _| page.clone().boxed()));
        let word = Rc::clone(&written);
        let shell = Actions::new(Navigator::new(inner)).action(CallbackAction::new(
            move |_ctx, _: &Save| {
                word.borrow_mut().push("shell saved");
            },
        ));
        let mut t = mount(if is_marked { shell.of_page() } else { shell });
        save_by_key(&mut t);
        assert_eq!(log(&written), ["page saved"], "nobody was focused yet");
        let _ = node.request_focus();
        let scope = node.enclosing_scope().expect("a route has a scope");
        node.unfocus();
        let _ = scope.as_focus_node().request_focus();
        settle(&mut t);
        assert!(scope.as_focus_node().has_primary_focus());
        save_by_key(&mut t);
        assert_eq!(log(&written), ["page saved"]);
        t.finish();
    }
}

/// The focus on the scope of one pane says which of two panes it is, and in a
/// pane without a page of its own the action around it counts, not the page
/// beside it.
#[test]
fn the_page_inside_the_focused_scope_counts() {
    let written = Log::default();
    let (left, right) = (
        FocusNode::with_debug_label("left"),
        FocusNode::with_debug_label("right"),
    );
    let side = FocusScopeNode::with_debug_label("side");
    let empty = FocusScopeNode::with_debug_label("empty");
    let word = Rc::clone(&written);
    let mut t = mount(
        Actions::new(Column::new(vec![
            editor(&written, "left saved", &left).of_page().boxed(),
            FocusScope::with_external_node(
                Rc::clone(&side),
                editor(&written, "right saved", &right).of_page(),
            )
            .boxed(),
            FocusScope::with_external_node(Rc::clone(&empty), SizedBox::new(120.0, 40.0)).boxed(),
        ]))
        .action(CallbackAction::new(move |_ctx, _: &Save| {
            word.borrow_mut().push("all saved");
        })),
    );
    let _ = left.request_focus();
    for (scope, word) in [(&side, "right saved"), (&empty, "all saved")] {
        let _ = scope.as_focus_node().request_focus();
        settle(&mut t);
        assert!(scope.as_focus_node().has_primary_focus());
        save_by_key(&mut t);
        assert_eq!(log(&written), [word]);
    }
    t.finish();
}

/// A widget that had the focus as it mounted had it, also one that was asked
/// to take it before that and has no bindings yet as it does.
#[test]
fn the_focus_a_page_begins_with_counts() {
    for is_asked_before in [false, true] {
        let written = Log::default();
        let node = FocusNode::with_debug_label("first");
        if is_asked_before {
            assert_eq!(node.request_focus(), FocusRequestOutcome::Queued);
        }
        let word = Rc::clone(&written);
        let first = Focus::new(SizedBox::new(120.0, 40.0))
            .focus_node(Rc::clone(&node))
            .autofocus(!is_asked_before);
        let first = Actions::new(first).action(CallbackAction::new(move |_ctx, _: &Save| {
            word.borrow_mut().push("first saved");
        }));
        let other = FocusNode::with_debug_label("other");
        let mut t = mount(Column::new(vec![
            first.of_page().boxed(),
            editor(&written, "other saved", &other).of_page().boxed(),
        ]));
        assert!(node.has_primary_focus());
        node.unfocus();
        settle(&mut t);
        save_by_key(&mut t);
        assert_eq!(
            log(&written),
            ["first saved"],
            "asked before: {is_asked_before}"
        );
        t.finish();
    }
}

/// A menu opened from another one acts on the page both of them cover.
#[test]
fn a_menu_after_another_acts_on_the_page_under_them() {
    let written = Log::default();
    let node = FocusNode::with_debug_label("editor");
    let page = editor(&written, "saved", &node).of_page();
    let app = WidgetsApp::new(page).builder(|_ctx, pages| {
        MenuBar::new(pages.expect("the application has pages"))
            .file([GestureCommand::new("Leave", Leave).into()])
            .menu("Tools", [GestureCommand::new("Save", Save).into()])
            .boxed()
    });
    let mut t = Tester::mount_in(app, TestWindow::new(WindowSpec::new(500, 300)));
    settle(&mut t);
    for key in ["F10", "ArrowDown", "ArrowRight", "Enter"] {
        t.press_keys(&[key]);
        settle(&mut t);
    }
    assert_eq!(log(&written), ["saved"]);
    t.finish();
}

/// A page that went away with no menu open is no page any more, though it had
/// the focus last: Save is the other's.
#[test]
fn a_page_that_went_away_leaves_the_menus_to_the_other() {
    let written = Log::default();
    let shown = SharedSignal::new(true);
    let (left, right) = (
        FocusNode::with_debug_label("left"),
        FocusNode::with_debug_label("right"),
    );
    let mut t = mount(Column::new(vec![
        Pane {
            shown: shown.clone(),
            editor: editor(&written, "left saved", &left).of_page().boxed(),
        }
        .boxed(),
        editor(&written, "right saved", &right).of_page().boxed(),
    ]));
    let _ = left.request_focus();
    left.unfocus();
    settle(&mut t);
    shown.set(false);
    settle(&mut t);
    save_by_key(&mut t);
    choose_save(&mut t);
    assert_eq!(log(&written), ["right saved", "right saved"]);
    t.finish();
}

/// A page that went away while the menu was open saves nothing, and neither
/// does another in its place.
#[test]
fn an_entry_for_a_page_that_went_away_does_nothing() {
    for is_by_key in [true, false] {
        let written = Log::default();
        let shown = SharedSignal::new(true);
        let (left, right) = (
            FocusNode::with_debug_label("left"),
            FocusNode::with_debug_label("right"),
        );
        let mut t = mount(Column::new(vec![
            Pane {
                shown: shown.clone(),
                editor: editor(&written, "left saved", &left).of_page().boxed(),
            }
            .boxed(),
            editor(&written, "right saved", &right).of_page().boxed(),
        ]));
        let _ = left.request_focus();
        left.unfocus();
        settle(&mut t);
        t.tap(&item("File"));
        settle(&mut t);
        shown.set(false);
        settle(&mut t);
        if is_by_key {
            save_by_key(&mut t);
        } else {
            t.tap(&item("Save"));
            settle(&mut t);
        }
        assert_eq!(log(&written), [""; 0], "by the key: {is_by_key}");
        t.finish();
    }
}

#[derive(Clone, StatefulView)]
struct Pane {
    shown: SharedSignal<bool>,
    editor: BoxedView,
}

struct PaneState(Signal<bool>);

impl StatefulView for Pane {
    type State = PaneState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        PaneState(self.shown.bind(ctx))
    }
}

impl ViewState<Pane> for PaneState {
    fn build(&self, view: &Pane, ctx: &dyn BuildContext) -> impl IntoView {
        if self.0.get(ctx) {
            view.editor.clone()
        } else {
            SizedBox::shrink().boxed()
        }
    }
}

/// A page under a dialog and one that is hidden are not the page the user
/// sees.
#[test]
fn a_page_out_of_sight_does_not_save() {
    let written = Log::default();
    let shown = SharedSignal::new(true);
    let node = FocusNode::with_debug_label("editor");
    let page = Page {
        shown: shown.clone(),
        editor: editor(&written, "saved", &node).of_page().boxed(),
    };
    let mut t = mount(page);
    t.tap(&find::button("Ask"));
    settle(&mut t);
    save_by_key(&mut t);
    assert_eq!(log(&written), [""; 0], "under a dialog");
    t.press_keys(&["Escape"]);
    settle(&mut t);
    save_by_key(&mut t);
    assert_eq!(log(&written), ["saved"]);
    shown.set(false);
    settle(&mut t);
    save_by_key(&mut t);
    assert_eq!(log(&written), [""; 0], "hidden");
    t.finish();
}

#[derive(Clone, StatefulView)]
struct Page {
    shown: SharedSignal<bool>,
    editor: BoxedView,
}

struct PageState(Signal<bool>);

impl StatefulView for Page {
    type State = PageState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        PageState(self.shown.bind(ctx))
    }
}

impl ViewState<Page> for PageState {
    fn build(&self, view: &Page, ctx: &dyn BuildContext) -> impl IntoView {
        let page = PageHandle::of(ctx);
        let ask = RawButton::new(Text::new("Ask")).on_pressed(move |_ctx| {
            let dialog = PopupRoute::<()>::new(|_ctx, _animation, _secondary| {
                SizedBox::new(40.0, 40.0).child(Text::new("Sure?")).boxed()
            })
            .barrier_dismissible(true);
            let _ = page.as_ref().map(|page| page.push_popup(dialog));
        });
        Column::new(vec![
            SizedBox::new(120.0, 40.0).child(ask).boxed(),
            Visibility::new(view.editor.clone())
                .visible(self.0.get(ctx))
                .maintain_state(true)
                .boxed(),
        ])
    }
}
