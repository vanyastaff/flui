//! A headless window's popups: where its snapshot says they may go, and what
//! its screen shows of them (ADR-0536 §2, §3).

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_foundation::geometry::{Point, Rect, Size};
use flui_foundation::{IdMint, PopupId};
use flui_native::Platform as _;
use flui_native::testing::{DisplaySpec, HeadlessHostWindow, HeadlessPlatform};
use flui_platform::input::keyboard::{Code, Key, KeyEvent, KeyPress, KeyState, NamedKey};
use flui_platform::popup::{
    PlacementSide, PopupArea, PopupCommand, PopupDismissal, PopupEvent, PopupGeneration, PopupPage,
    PopupPlacement, PopupShow, PopupSurfaceChange,
};
use flui_platform::{
    DispatchEventResult, EventTime, ImeEvent, PlatformInput, WindowCapabilities, WindowCapability,
    WindowCommand, WindowExtent, WindowMode, WindowOptions, WindowPosition,
};
use flui_testing::window_commands::AdmitAndApply as _;
use flui_testing::window_handler::HandlerCall;

use crate::Opened;

fn mock(window: &Opened) -> &HeadlessHostWindow {
    (&*window.window as &dyn std::any::Any)
        .downcast_ref::<HeadlessHostWindow>()
        .expect("the headless platform opens headless windows")
}

/// Two monitors of 1000 by 800 device pixels side by side, the windows placed
/// on them.
fn desktop() -> HeadlessPlatform {
    HeadlessPlatform::new()
        .with_displays(vec![
            DisplaySpec::new("left", 1000, 800),
            DisplaySpec::new("right", 1000, 800),
        ])
        .with_window_placement()
}

fn open(platform: &HeadlessPlatform) -> Opened {
    Opened::on(platform, WindowOptions::default()).expect("a headless window opens")
}

fn areas(window: &Opened) -> Vec<Rect> {
    match window.window.state().popup_area {
        PopupArea::Screen(areas) => areas.areas().to_vec(),
        other => panic!("the window is on a screen: {other:?}"),
    }
}

fn do_it(window: &Opened, command: WindowCommand) {
    window
        .window
        .admit_and_apply(command)
        .expect("the window takes it");
}

/// Red-check: leave the window's position out of `popup_area`.
/// ```diff
/// src/window/headless.rs
/// -let content = DesktopFrame::of(on).desktop(model.position);
/// +let content = DesktopFrame::of(on).desktop(Point::new(0.0, 0.0));
/// ```
#[test]
fn a_moved_window_reports_the_screen_around_it() {
    let platform = desktop();
    let window = open(&platform);
    assert_eq!(
        areas(&window),
        [
            Rect::from_ltrb(0.0, 0.0, 1000.0, 800.0),
            Rect::from_ltrb(1000.0, 0.0, 2000.0, 800.0),
        ]
    );
    let right = platform.display_snapshot().expect("displays").displays()[1].id;
    let at = WindowPosition::try_new(right, Point::new(100.0, 50.0)).expect("finite");
    do_it(&window, WindowCommand::SetPosition(at));
    let moved = [
        Rect::from_ltrb(-1100.0, -50.0, -100.0, 750.0),
        Rect::from_ltrb(-100.0, -50.0, 900.0, 750.0),
    ];
    assert_eq!(areas(&window), moved);
    mock(&window).simulate_scale_factor_change(2.0);
    assert_eq!(
        areas(&window),
        moved.map(|area| Rect::from_ltrb(
            area.left() / 2.0,
            area.top() / 2.0,
            area.right() / 2.0,
            area.bottom() / 2.0,
        )),
        "at the window's scale, not the monitors'"
    );
}

/// A change of a monitor reaches the window in the owner's next turn with
/// nobody reading it.
///
/// Red-check: drop `reread_windows` from the display controls.
/// ```diff
/// src/display/headless.rs
/// -reread_windows(&simulated);
/// ```
#[test]
fn a_changed_display_changes_the_area_of_an_unmoved_window() {
    let platform = desktop();
    let controls = platform.display_controls();
    let turns = platform.owner_turns();
    let displays = platform.display_snapshot().expect("displays");
    let started = Rc::new(RefCell::new(None));
    let saved = Rc::clone(&started);
    Box::new(platform)
        .run(crate::app::on_ready(move |owner| {
            *saved.borrow_mut() = Some(owner);
            Ok(())
        }))
        .expect("a headless platform runs");
    let owner = started.borrow_mut().take().expect("it started");
    let window = Opened::ready(&owner, WindowOptions::default());
    window.handler.take_calls();

    controls
        .replace(vec![displays.displays()[0].clone()])
        .expect("a revision");
    turns.drive();
    assert_eq!(window.handler.count(&HandlerCall::StateChanged), 1);
    assert_eq!(areas(&window), [Rect::from_ltrb(0.0, 0.0, 1000.0, 800.0)]);
}

#[test]
fn a_window_on_no_desktop_or_without_popups_keeps_them_inside() {
    let unplaced = open(&HeadlessPlatform::new());
    assert_eq!(unplaced.window.state().popup_area, PopupArea::Inside);

    let mut without = WindowCapabilities::ALL.into_parts();
    without.popups = WindowCapability::NOT_ON_THIS_PLATFORM;
    let window = open(&desktop().with_window_capabilities(without.into_capabilities()));
    let opened = window.window.state();
    assert_eq!(opened.popup_area, PopupArea::Inside, "as it opened");
    assert_eq!(
        opened.revision,
        flui_platform::WindowRevision::ZERO,
        "nothing to correct on the first read"
    );
    mock(&window).simulate_resize(300.0, 200.0);
    assert_eq!(window.window.state().popup_area, PopupArea::Inside);
}

fn popup(id: PopupId, width: f64) -> PopupShow {
    let page = PopupPage::new(
        WindowExtent::try_new(Size::new(width, 80.0)).expect("an extent"),
        Rect::from_ltrb(10.0, 10.0, 60.0, 30.0),
        PopupPlacement::new(PlacementSide::Below),
    );
    PopupShow::new(id, page.at(Point::new(10.0, 790.0)))
}

fn show(window: &Opened, popup: &PopupShow) {
    do_it(
        window,
        WindowCommand::Popup(PopupCommand::Show(Box::new(popup.clone()))),
    );
}

/// Red-check: take a request whose generation is not newer.
/// ```diff
/// /crates/flui-platform/src/window/popup/shown.rs
/// -Some(shown) if show.generation > shown.generation => *shown = *show,
/// +Some(shown) if true => *shown = *show,
/// ```
#[test]
fn a_window_shows_the_newest_request_of_each_popup() {
    let platform = desktop();
    let window = open(&platform);
    let ids = IdMint::<PopupId>::new();
    let (first, second) = (ids.next().expect("an id"), ids.next().expect("an id"));
    let newest = PopupGeneration::FIRST.next().next();

    let revision = window.window.state().revision;
    show(&window, &popup(first, 100.0));
    show(&window, &popup(second, 50.0));
    show(&window, &popup(first, 120.0).generation(newest));
    show(
        &window,
        &popup(first, 110.0).generation(PopupGeneration::FIRST.next()),
    );
    assert_eq!(
        mock(&window).popups(),
        [popup(first, 120.0).generation(newest), popup(second, 50.0)]
    );
    let close = |id| WindowCommand::Popup(PopupCommand::Close(id));
    do_it(&window, close(first));
    do_it(&window, close(first));
    assert_eq!(mock(&window).popups(), [popup(second, 50.0)]);
    show(&window, &popup(first, 100.0));
    assert_eq!(
        mock(&window).popups(),
        [popup(second, 50.0), popup(first, 100.0)],
        "a request after the close opens it again"
    );
    do_it(&window, close(first));
    assert_eq!(
        window.window.state().revision,
        revision,
        "a popup is no fact of the snapshot"
    );
}

/// Red-check: leave `popups` alone in one of the three.
/// ```diff
/// src/window/headless.rs
/// -state.popups.leave();
///  state.cursor_grab = CursorGrab::None;
/// ```
/// ```diff
/// src/window/headless.rs
/// -self.popups.leave();
/// ```
/// ```diff
/// src/window/headless.rs
/// -state.popups.clear();
/// ```
#[test]
fn popups_leave_the_screen_with_their_window() {
    let id = IdMint::<PopupId>::new().next().expect("an id");
    let away: [(&str, WindowCommand); 3] = [
        ("hidden", WindowCommand::Hide),
        ("minimized", WindowCommand::SetMode(WindowMode::Minimized)),
        ("closed", WindowCommand::Close),
    ];
    for (case, command) in away {
        let platform = desktop();
        let window = open(&platform);
        show(&window, &popup(id, 100.0));
        assert_eq!(mock(&window).popups().len(), 1, "{case}");
        let gone = matches!(command, WindowCommand::Close);
        window.handler.take_calls();
        do_it(&window, command);
        assert!(mock(&window).popups().is_empty(), "{case}");
        let left = HandlerCall::Popup(id, PopupEvent::Dismissed(PopupDismissal::WindowChanged));
        let told = window.handler.take_calls().contains(&left);
        assert_eq!(
            told, !gone,
            "{case}: reported, unless nobody is left to hear"
        );
        if !gone {
            show(&window, &popup(id, 100.0));
            assert!(
                mock(&window).popups().is_empty(),
                "{case}: shown while away"
            );
            assert_eq!(
                window.handler.take_calls(),
                [left],
                "{case}: a request made while away is told of"
            );
        }
    }
}

/// Red-check: leave `popups` alone in `simulate_capabilities`.
/// ```diff
/// src/window/headless.rs
///  if !capabilities.popups().is_available() {
/// -    state.popups.leave();
/// ```
#[test]
fn a_window_that_loses_the_capability_takes_its_popups_away() {
    let platform = desktop();
    let window = open(&platform);
    let id = IdMint::<PopupId>::new().next().expect("an id");
    show(&window, &popup(id, 100.0));
    assert_eq!(mock(&window).popups().len(), 1);

    let mut without = window.window.state().capabilities.into_parts();
    without.popups = WindowCapability::NOT_ON_THIS_PLATFORM;
    mock(&window).simulate_capabilities(without.into_capabilities());
    assert_eq!(window.window.state().popup_area, PopupArea::Inside);
    assert_eq!(mock(&window).popups(), []);
}

/// Red-check: report a popup the window does not show, or leave a dismissed
/// one on the screen.
/// ```diff
/// src/window/headless.rs
/// -if !self.state.borrow_mut().popups.report(id, &event) {
/// -    return;
/// -}
/// +let _ = self.state.borrow_mut().popups.report(id, &event);
/// ```
/// ```diff
/// /crates/flui-platform/src/window/popup/shown.rs
/// -self.popups.remove(at);
/// ```
#[test]
fn a_window_says_what_became_of_the_popups_it_shows() {
    let platform = desktop();
    let window = open(&platform);
    let ids = IdMint::<PopupId>::new();
    let (shown, never) = (ids.next().expect("an id"), ids.next().expect("an id"));
    show(&window, &popup(shown, 100.0));
    window.handler.take_calls();

    let placed = PopupEvent::Placed {
        generation: PopupGeneration::FIRST,
        rect: Rect::from_ltrb(10.0, 30.0, 110.0, 110.0),
        side: PlacementSide::Below,
    };
    let gone = PopupEvent::Dismissed(PopupDismissal::PressOutside);
    let mock = mock(&window);
    mock.simulate_popup(shown, placed);
    assert_eq!(mock.popups().len(), 1, "placed, and still there");
    mock.simulate_popup(shown, gone);
    assert_eq!(mock.popups(), []);
    mock.simulate_popup(shown, gone);
    mock.simulate_popup(never, gone);
    assert_eq!(
        window.handler.take_calls(),
        [
            HandlerCall::Popup(shown, placed),
            HandlerCall::PopupSurfaceChanged(shown, PopupSurfaceChange::Release),
            HandlerCall::Popup(shown, gone)
        ],
        "each once, and nothing of a popup not shown"
    );
}

/// A report made while the handler hears another waits for it to return.
#[test]
fn a_popup_report_made_inside_another_follows_it() {
    let platform = desktop();
    let window = open(&platform);
    let ids = IdMint::<PopupId>::new();
    let (first, second) = (ids.next().expect("an id"), ids.next().expect("an id"));
    show(&window, &popup(first, 100.0));
    show(&window, &popup(second, 50.0));
    let gone = PopupEvent::Dismissed(PopupDismissal::System);
    let host = Rc::downgrade(&window.window);
    let heard = Rc::new(RefCell::new(Vec::new()));
    let log = Rc::clone(&heard);
    window.handler.react_to_popup(move |id, _| {
        log.borrow_mut().push(("in", id));
        if id == first {
            let host = host.upgrade().expect("the window is open");
            (&*host as &dyn std::any::Any)
                .downcast_ref::<HeadlessHostWindow>()
                .expect("a headless window")
                .simulate_popup(second, gone);
        }
        log.borrow_mut().push(("out", id));
    });

    mock(&window).simulate_popup(first, gone);
    assert_eq!(
        *heard.borrow(),
        [
            ("in", first),
            ("out", first),
            ("in", second),
            ("out", second)
        ]
    );
}

/// Every popup a window took away is told of, though the window's handler fails to hear of its
/// state and of each popup, and the first failure is the one raised.
///
/// Red-check: report the popups, or the state before them, outside the containment.
/// ```diff
/// src/window/headless.rs
/// -first.contain(|| self.delivery.dispatch_popup(popup, gone));
/// +self.delivery.dispatch_popup(popup, gone);
/// ```
/// ```diff
/// src/window/headless.rs
/// -first.contain(|| {
/// -    self.source
/// -        .cell
/// -        .publish_report(&self.delivery, sample_of(&self.source, &self.delivery));
/// -});
/// +self.source
/// +    .cell
/// +    .publish_report(&self.delivery, sample_of(&self.source, &self.delivery));
/// ```
#[test]
fn a_handler_that_fails_still_hears_of_every_popup_taken_away() {
    let platform = desktop();
    let window = open(&platform);
    let ids = IdMint::<PopupId>::new();
    let (first, second) = (ids.next().expect("an id"), ids.next().expect("an id"));
    show(&window, &popup(first, 100.0));
    show(&window, &popup(second, 50.0));
    let heard = Rc::new(RefCell::new(Vec::new()));
    let log = Rc::clone(&heard);
    window.handler.react_to_popup(move |id, _| {
        log.borrow_mut().push(id);
        std::panic::panic_any("a popup");
    });
    window
        .handler
        .react_to_state_change(|| std::panic::panic_any("the state"));

    let hide = std::panic::AssertUnwindSafe(|| do_it(&window, WindowCommand::Hide));
    let raised = std::panic::catch_unwind(hide).expect_err("it is raised");
    assert_eq!(raised.downcast_ref(), Some(&"the state"));
    assert_eq!(*heard.borrow(), [first, second]);
}

/// The surface of each popup reaches the handler as the popup is shown and again at another size
/// or scale, and is taken back, the last shown first, before the popup is reported gone and before
/// the window is.
///
/// Red-check: leave `follow_popup_surfaces` out of `report_left_popups` or of `simulate_popup`.
/// ```diff
/// src/window/headless.rs
/// -self.follow_popup_surfaces(first);
/// ```
/// ```diff
/// src/window/headless.rs
/// -self.follow_popup_surfaces(&mut first);
/// ```
#[test]
fn a_popup_has_a_surface_for_as_long_as_it_is_shown() {
    let platform = desktop();
    let ids = IdMint::<PopupId>::new();
    let (first, second) = (ids.next().expect("an id"), ids.next().expect("an id"));
    let gone = PopupEvent::Dismissed(PopupDismissal::PressOutside);
    let moved = |id, by: f64| {
        let mut show = popup(id, 120.0).generation(PopupGeneration::FIRST.next().next());
        show.page.at = Some(Point::new(by, 0.0));
        show
    };
    let said = |window: &Opened| {
        let calls = window.handler.take_calls().into_iter();
        let said = calls.filter_map(|call| match call {
            HandlerCall::PopupSurfaceChanged(id, PopupSurfaceChange::Shown(surface)) => {
                let (size, scale) = (surface.size, surface.scale.get());
                Some((id, Said::Has(size.width, size.height, scale)))
            }
            HandlerCall::PopupSurfaceChanged(id, PopupSurfaceChange::Release) => {
                Some((id, Said::Loses))
            }
            HandlerCall::Popup(id, PopupEvent::Dismissed(_)) => Some((id, Said::Gone)),
            HandlerCall::Closed => Some((first, Said::Closed)),
            _ => None,
        });
        said.collect::<Vec<_>>()
    };

    let window = open(&platform);
    show(&window, &popup(first, 100.0));
    assert_eq!(said(&window), [(first, Said::Has(100, 80, 1.0))]);
    let wider = popup(first, 120.0).generation(PopupGeneration::FIRST.next());
    show(&window, &wider);
    assert_eq!(said(&window), [(first, Said::Has(120, 80, 1.0))]);
    show(&window, &moved(first, 5.0));
    assert_eq!(said(&window), [], "the same surface at another place");
    mock(&window).simulate_scale_factor_change(2.0);
    assert_eq!(said(&window), [(first, Said::Has(240, 160, 2.0))]);
    mock(&window).simulate_popup(first, gone);
    assert_eq!(said(&window), [(first, Said::Loses), (first, Said::Gone)]);
    show(&window, &popup(first, 100.0));
    do_it(&window, WindowCommand::Popup(PopupCommand::Close(first)));
    let last = said(&window);
    assert_eq!(last.last(), Some(&(first, Said::Loses)), "{last:?}");

    for (away, told) in [(WindowCommand::Hide, true), (WindowCommand::Close, false)] {
        let window = open(&platform);
        show(&window, &popup(first, 100.0));
        show(&window, &popup(second, 50.0));
        said(&window);
        do_it(&window, away);
        let mut expected = vec![(second, Said::Loses), (first, Said::Loses)];
        if told {
            expected.extend([(first, Said::Gone), (second, Said::Gone)]);
        } else {
            expected.push((first, Said::Closed));
        }
        assert_eq!(said(&window), expected);
    }
}

/// What a handler heard of a popup: its surface's size and scale, that it loses it, that the
/// popup is gone, or that the window is closed.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Said {
    Has(i32, i32, f64),
    Loses,
    Gone,
    Closed,
}

/// A popup that the handler closes while it hears of the surface of another is given none, so
/// every surface handed out is taken back.
///
/// Red-check: hand out the surfaces listed before the handler ran, whatever it did since.
/// ```diff
/// src/window/headless.rs
/// -if !self.state.borrow().popup_surfaces.contains(&key) {
/// -    continue;
/// -}
/// ```
#[test]
fn a_popup_closed_as_another_gets_its_surface_is_given_none() {
    let platform = desktop();
    let window = open(&platform);
    let ids = IdMint::<PopupId>::new();
    let (first, second) = (ids.next().expect("an id"), ids.next().expect("an id"));
    show(&window, &popup(first, 100.0));
    show(&window, &popup(second, 50.0));
    window.handler.take_calls();
    let host = Rc::downgrade(&window.window);
    window.handler.react_to_popup_surface(move |id, change| {
        let shown = matches!(change, PopupSurfaceChange::Shown(_));
        if let Some(host) = host.upgrade().filter(|_| id == first && shown) {
            let close = WindowCommand::Popup(PopupCommand::Close(second));
            host.admit_and_apply(close).expect("the window takes it");
        }
    });

    // Both get another surface at another scale.
    mock(&window).simulate_scale_factor_change(2.0);
    let calls = window.handler.take_calls().into_iter();
    let mut last = calls.filter_map(|call| match call {
        HandlerCall::PopupSurfaceChanged(id, change) if id == second => Some(change),
        _ => None,
    });
    assert!(matches!(
        last.next_back(),
        Some(PopupSurfaceChange::Release)
    ));
}

/// Input of a popup is heard as the popup's, behind the window's own that runs, until the popup is
/// taken away. A key is answered as a key of the window is: not taken while it waits.
///
/// Red-check: hand it to the handler's `input`, call the handler past the window's FIFO, or ask
/// nothing of the popup in `inject_popup_event`.
/// ```diff
/// src/window/headless.rs
/// -self.delivery.dispatch_popup_input(id, event)
/// +self.delivery.dispatch_input(event)
/// ```
/// ```diff
/// src/owner/window_delivery.rs
/// -self.dispatch_input_of(Some(id), event)
/// +let mut first = None;
/// +let called = call(&self.handler(), |handler| handler.popup_input(id, event));
/// +answer_or_keep(called, &mut first)
/// ```
/// ```diff
/// src/window/headless.rs
/// -if shown {
/// +if true {
/// ```
#[test]
fn a_popup_reports_its_input_while_it_is_shown() {
    let window = open(&desktop());
    let id = IdMint::<PopupId>::new().next().expect("an id");
    let key = || {
        let down = KeyState::Down(KeyPress::First);
        let enter = Key::Named(NamedKey::Enter);
        PlatformInput::Keyboard(KeyEvent::new(
            down,
            enter,
            Code::Enter,
            EventTime::from_nanos(1),
        ))
    };
    let inputs = || -> Vec<HandlerCall> {
        (window.handler.take_calls().into_iter())
            .filter(|call| matches!(call, HandlerCall::Input(_) | HandlerCall::PopupInput(..)))
            .collect()
    };
    let window_input = || PlatformInput::Ime(ImeEvent::Enabled);
    let on_popup = || HandlerCall::PopupInput(id, key());
    show(&window, &popup(id, 120.0));
    mock(&window).inject_event(window_input());
    inputs();

    let (opened, answer) = (Rc::clone(&window.window), Rc::new(Cell::new(None)));
    let answered = Rc::clone(&answer);
    window.handler.react_to_input(move |_| {
        let native = (&*opened as &dyn std::any::Any).downcast_ref::<HeadlessHostWindow>();
        let native = native.expect("headless");
        // Once: a popup's input heard as the window's would ask for another without end.
        if answered.get().is_none() {
            answered.set(Some(native.inject_popup_event(id, key())));
        }
        DispatchEventResult::default()
    });
    mock(&window).inject_event(window_input());
    assert_eq!(answer.get(), Some(DispatchEventResult::DEFERRED_UNHANDLED));
    assert_eq!(inputs(), [HandlerCall::Input(window_input()), on_popup()]);
    mock(&window).inject_popup_event(id, key());
    assert_eq!(inputs(), [on_popup()], "another key");

    do_it(&window, WindowCommand::Popup(PopupCommand::Close(id)));
    inputs();
    mock(&window).inject_popup_event(id, key());
    assert_eq!(inputs(), [], "the popup is gone");
}
