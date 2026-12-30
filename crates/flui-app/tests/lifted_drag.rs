//! A platform that starts drags itself reaches the drag of a running application's window
//! (ADR-0586 §1).

use std::cell::RefCell;
use std::rc::Rc;

use flui_app::Application;
use flui_app::testing::{HeadlessPlatform, HeadlessRun};
use flui_foundation::geometry::Offset;
use flui_foundation::{IdMint, PressId};
use flui_interaction::drag::DragItem;
use flui_interaction::events::{PointerEvent, PointerKind, make_down_event};
use flui_painting::styling::Color;
use flui_platform::PlatformInput;
use flui_platform::transfer::data::TransferActions;
use flui_platform::transfer::drag::{AllowedActions, OsDragEnd, OsDragStart};
use flui_widgets::{
    ColoredBox, CommandAppearance, DragCommands, Draggable, SizedBox, Text, WidgetsApp,
};

/// The press that went down is the one whose drag is lifted, and its source hears how it ended.
///
/// Red-check: route no lift to the runtime.
/// ```diff
/// src/app/runner/window_routes.rs
/// -        contained(None, "window lift", || self.lift.call(press).flatten())
/// +        contained(None, "window lift", || self.lift.call(press).flatten().filter(|_| false))
/// ```
#[test]
fn the_drag_of_a_window_is_lifted_by_the_platform() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let ended = Rc::clone(&log);
    let card = Draggable::try_new(
        DragCommands::new(CommandAppearance::new("Cut", Text::new("x"))),
        || vec![DragItem::new().with_text("card")],
        SizedBox::new(4000.0, 4000.0).child(ColoredBox::new(Color::RED)),
    )
    .expect("a labelled command")
    .allowed_actions(AllowedActions::new(
        TransferActions::COPY,
        TransferActions::COPY,
    ))
    .on_drag_end(move |_, outcome| ended.borrow_mut().push(format!("{outcome:?}")));
    let platform = HeadlessPlatform::new().with_os_drag(OsDragStart::AtLift);
    let run = HeadlessRun::start_on(Application::new(), WidgetsApp::new(card), platform);
    (0..30).for_each(|_| run.run_owner_turn());
    let [window] = &run.open_windows()[..] else {
        panic!("the application opened one window");
    };

    let down = make_down_event(Offset::new(100.0, 100.0), PointerKind::Touch).expect("finite");
    let PointerEvent::Down(down) = down else {
        panic!("a down event is one");
    };
    let press = IdMint::<PressId>::new().next().expect("a fresh mint");
    let down = PointerEvent::Down(down.with_press(press));
    window.inject_event(PlatformInput::Pointer(down));
    let request = window.simulate_lift(press).expect("the card is lifted");
    assert_eq!(request.press(), Some(press));
    assert!(window.simulate_lift(press).is_none(), "it is lifted once");

    (request.into_parts().on_end)(OsDragEnd::Dropped(TransferActions::COPY));
    run.run_owner_turn();
    assert_eq!(*log.borrow(), ["Dropped { action: TransferActions(COPY) }"]);
}
