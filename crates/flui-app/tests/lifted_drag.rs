//! A platform that starts drags itself reaches the drag of a running application's window
//! (ADR-0577 §1).

use std::cell::RefCell;
use std::rc::Rc;

use flui_app::Application;
use flui_app::testing::{AppRun as _, HeadlessPlatform, HeadlessRun};
use flui_foundation::geometry::Offset;
use flui_interaction::events::{PointerEvent, PointerKind, make_down_event};
use flui_platform::PlatformInput;
use flui_platform::transfer::data::TransferActions;
use flui_platform::transfer::drag::{AllowedActions, OsDragEnd, OsDragStart};
use flui_widgets::{
    CommandAppearance, DragCommands, DragItem, Draggable, SizedBox, Text, WidgetsApp,
};

/// The press that went down is the one whose drag is lifted, and its source hears how it ended.
///
/// Red-check: leave `lift` of the application's window handler at `None`.
#[test]
fn the_drag_of_a_window_is_lifted_by_the_platform() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let ended = Rc::clone(&log);
    let card = Draggable::try_new(
        DragCommands::new(CommandAppearance::new("Cut", Text::new("x"))),
        || vec![DragItem::new().with_text("card")],
        SizedBox::new(4000.0, 4000.0),
    )
    .expect("a labelled command")
    .allowed_actions(AllowedActions::new(
        TransferActions::COPY,
        TransferActions::COPY,
    ))
    .on_drag_end(move |_, outcome| ended.borrow_mut().push(format!("{outcome:?}")));
    let platform = HeadlessPlatform::new().with_os_drag(OsDragStart::AtLift);
    let run = HeadlessRun::start_on(Application::new(), WidgetsApp::new(card), platform);
    run.run_owner_turn();
    let [window] = &run.open_windows()[..] else {
        panic!("the application opened one window");
    };

    let down = make_down_event(Offset::new(100.0, 100.0), PointerKind::Touch).expect("finite");
    let PointerEvent::Down(pressed) = &down else {
        panic!("a down event is one");
    };
    let press = pressed.press().expect("a press has its id");
    window.inject_event(PlatformInput::Pointer(down));
    let request = window.simulate_lift(press).expect("the card is lifted");
    assert_eq!(request.press(), Some(press));
    assert!(window.simulate_lift(press).is_none(), "it is lifted once");

    (request.into_parts().on_end)(OsDragEnd::Dropped(TransferActions::COPY));
    run.run_owner_turn();
    assert_eq!(*log.borrow(), ["Dropped { action: TransferActions(COPY) }"]);
}
