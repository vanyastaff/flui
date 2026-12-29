//! The menus of a running application in the system's own menu bar (ADR-0557
//! §3, §8, §9): what the window is given, what the system is answered as it asks
//! about an entry, and what a choice does.

use std::cell::RefCell;
use std::rc::Rc;

use flui_app::Application;
use flui_app::testing::{HeadlessPlatform, HeadlessRun};
use flui_platform::WindowCapabilities;
use flui_platform::menu::{MenuBarEvent, MenuEntryId};
use flui_view::prelude::*;
use flui_widgets::{
    Actions, CallbackAction, GestureCommand, Intent, MenuBar, SizedBox, WidgetsApp,
};

#[derive(Clone, Copy, Debug)]
struct Open;
impl Intent for Open {}

#[derive(Clone, Copy, Debug)]
struct Close;
impl Intent for Close {}

/// Runs in the action of [`Open`].
type Opens = Rc<RefCell<Box<dyn FnMut()>>>;

fn app(opens: &Opens) -> WidgetsApp {
    let opens = Rc::clone(opens);
    WidgetsApp::new(SizedBox::new(10.0, 10.0)).builder(move |_ctx, pages| {
        let opens = Rc::clone(&opens);
        let bar = MenuBar::new(pages.expect("the application has pages")).file([
            GestureCommand::new("Open", Open).into(),
            GestureCommand::new("Close", Close).into(),
        ]);
        Actions::new(bar)
            .action(CallbackAction::new(move |_ctx, _: &Open| {
                (opens.borrow_mut())();
            }))
            .boxed()
    })
}

/// Red-check: answer every question no.
/// ```diff
/// src/app/runner/window_install.rs
/// -            move |id| super::owner_dispatch::is_menu_entry_enabled(dispatcher, id),
/// +            move |_| false,
/// ```
#[test]
fn the_system_works_the_menus_of_the_window() {
    let platform = HeadlessPlatform::new().with_window_capabilities(WindowCapabilities::ALL);
    let opens: Opens = Rc::new(RefCell::new(Box::new(|| {})));
    let run = HeadlessRun::start_on(Application::new(), app(&opens), platform);
    for _ in 0..3 {
        run.run_owner_turn();
    }
    let [native] = &run.open_windows()[..] else {
        panic!("the application opened one window");
    };
    let bar = native.menu_bar().expect("the window gave its menus");
    let ids: Vec<MenuEntryId> = bar.menus[0]
        .menu
        .entries()
        .iter()
        .map(|entry| entry.id)
        .collect();
    let [open, close] = ids[..] else {
        panic!("two entries: {bar:?}");
    };
    native.simulate_menu_bar(MenuBarEvent::Opened);
    assert!(native.is_menu_entry_enabled(open));
    assert!(!native.is_menu_entry_enabled(close), "nothing performs it");

    // The question while the application runs the action is answered no, and
    // the answer is not left behind for the next one.
    let answers = Rc::new(RefCell::new(Vec::new()));
    let (asked, answered) = (native.clone(), Rc::clone(&answers));
    drop(opens.replace(Box::new(move || {
        answered
            .borrow_mut()
            .push(asked.is_menu_entry_enabled(open));
    })));
    native.simulate_menu_bar(MenuBarEvent::Chosen(open));
    run.run_owner_turn();
    assert_eq!(*answers.borrow(), [false], "performed once");
    assert!(native.is_menu_entry_enabled(open));
}
