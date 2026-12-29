//! The menus of a headless window in the simulated system's menu bar, and what
//! the window's handler hears of them (ADR-0557 §8, §9).

use std::cell::RefCell;
use std::rc::Rc;

use flui_native::testing::{HeadlessHostWindow, HeadlessPlatform};
use flui_platform::menu::{
    BarPlace, MenuBarEvent, MenuBarMenus, MenuBarPicture, MenuCommand, MenuTable,
};
use flui_platform::{WindowCapabilities, WindowCommand, WindowOptions};
use flui_testing::window_commands::AdmitAndApply as _;
use flui_testing::window_handler::HandlerCall;

use crate::Opened;

fn mock(window: &Opened) -> &HeadlessHostWindow {
    (&*window.window as &dyn std::any::Any)
        .downcast_ref::<HeadlessHostWindow>()
        .expect("the headless platform opens headless windows")
}

fn menus() -> MenuBarPicture {
    let save = MenuCommand::new("Save", "save").into();
    let menus = MenuBarMenus::try_new(None, None, [(BarPlace::File, "File".into(), vec![save])]);
    let menus = menus.expect("a well formed menu");
    MenuTable::new().draw_bar(&menus).expect("ids left")
}

fn open() -> Opened {
    let platform = HeadlessPlatform::new().with_window_capabilities(WindowCapabilities::ALL);
    Opened::on(&platform, WindowOptions::default()).expect("a headless window opens")
}

/// The bar shows what the window was asked for last, which is no change of the
/// window's state. Without a bar of the system the window refuses it.
#[test]
fn a_window_gives_the_system_its_menus() {
    let window = open();
    let before = window.window.state().revision;
    let bar = menus();
    let show = |bar: Option<&MenuBarPicture>| WindowCommand::MenuBar(bar.cloned().map(Box::new));
    window
        .window
        .admit_and_apply(show(Some(&bar)))
        .expect("the window takes it");
    assert_eq!(mock(&window).menu_bar(), Some(bar));
    window
        .window
        .admit_and_apply(show(None))
        .expect("the window takes it");
    assert_eq!(mock(&window).menu_bar(), None);
    assert_eq!(window.window.state().revision, before);

    let plain = Opened::on(&HeadlessPlatform::new(), WindowOptions::default());
    let plain = plain.expect("a headless window opens");
    assert!(!plain.window.state().capabilities.menu_bar().is_available());
    assert!(plain.window.admit_and_apply(show(None)).is_err());
}

/// The system's question is answered at once, no while the handler runs, and a
/// choice made then waits for the handler to return.
///
/// Red-check: ask the handler though a method of it runs.
/// ```diff
/// src/owner/window_delivery.rs
/// -        if self.dispatch.borrow().dispatching {
/// -            return false;
/// -        }
/// ```
#[test]
fn a_question_is_answered_no_while_the_handler_runs() {
    let window = open();
    let entry = menus().menus[0].menu.entries()[0].id;
    window.handler.react_to_menu_entry(move |id| id == entry);
    window.handler.take_calls();
    assert!(mock(&window).is_menu_entry_enabled(entry));
    assert_eq!(
        window.handler.take_calls(),
        [HandlerCall::MenuEntryAsked(entry)]
    );

    let answers = Rc::new(RefCell::new(Vec::new()));
    let (inner, answered) = (Rc::clone(&window.window), Rc::clone(&answers));
    window.handler.react_to_menu_bar(move |event| {
        if event == MenuBarEvent::Opened {
            let host = (&*inner as &dyn std::any::Any)
                .downcast_ref::<HeadlessHostWindow>()
                .expect("a headless window");
            let answer = host.is_menu_entry_enabled(entry);
            answered.borrow_mut().push(answer);
            host.simulate_menu_bar(MenuBarEvent::Chosen(entry));
            answered.borrow_mut().push(false);
        } else {
            answered.borrow_mut().push(true);
        }
    });
    mock(&window).simulate_menu_bar(MenuBarEvent::Opened);
    assert_eq!(*answers.borrow(), [false, false, true]);
    assert_eq!(
        window.handler.take_calls(),
        [
            HandlerCall::MenuBar(MenuBarEvent::Opened),
            HandlerCall::MenuBar(MenuBarEvent::Chosen(entry)),
        ],
        "not asked in between"
    );
}
