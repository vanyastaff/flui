//! What a frame owes the window around it: a text store's locks wait for the frame's end, an
//! action assistive technology asks for on its own thread waits for the next frame, and a region's
//! cursor reaches the window.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_foundation::geometry::{Offset, Size};
use flui_interaction::events::{
    CursorIcon, PointerButtons, PointerEvent, PointerKind, make_move_event_for_id,
};
use flui_interaction::focus::FocusNode;
use flui_interaction::ids::PointerId;
use flui_platform::text::store::{
    LockGrant, LockOutcome, LockTiming, SelectionUi, TextStore, TextStoreError, TextStoreRead,
    utf16::Utf16Offset,
};
use flui_platform::{Cursor, PlatformInput};
use flui_testing::a11y::{Action, ActionRequest, TreeId};
use flui_testing::fixture::Constrain;
use flui_testing::host::{HeadlessHost, HeadlessWindow};
use flui_testing::scenario::{TestWindow, Tester, WindowSpec};

use flui_widgets::{
    EditableText, GestureDetector, MouseRegion, Row, Semantics, SizedBox, Text,
    TextEditingController,
};

/// A window whose focused field holds "abc", and the store it serves to the input method.
fn focused_field() -> (Tester, Rc<dyn TextStore>) {
    let focus = FocusNode::with_debug_label("field");
    let mut t = Tester::mount_in(
        Semantics::new().label("Field").child(EditableText::new(
            TextEditingController::with_text("abc"),
            Rc::clone(&focus),
        )),
        TestWindow::new(WindowSpec::new(200, 60)).text_services(SelectionUi::Field),
    );
    let _ = focus.request_focus();
    t.pump();
    let store = t
        .platform()
        .text_services()
        .focused_store()
        .expect("the focused field serves its store");
    (t, store)
}

/// What a test heard, in order.
type Heard = Rc<RefCell<Vec<&'static str>>>;

/// A lock of `store` for a reader that says when it runs.
fn read_lock(
    store: &Rc<dyn TextStore>,
    timing: LockTiming,
    heard: &Heard,
) -> Result<LockOutcome, TextStoreError> {
    let heard = Rc::clone(heard);
    store.request_lock(
        LockGrant::read(move |document: &dyn TextStoreRead| {
            assert_eq!(document.document_len(), Utf16Offset::new(3));
            heard.borrow_mut().push("granted");
        }),
        timing,
    )
}

/// A lock asked for inside a frame is refused when its caller cannot wait, and otherwise waits for
/// the frame to end: the input method never reads a document the frame is still writing.
#[test]
fn a_text_lock_asked_for_inside_a_frame_waits_for_its_end() {
    let (mut t, store) = focused_field();
    let heard = Heard::default();
    let asked = Rc::new(RefCell::new(None));
    let (events, outcomes) = (Rc::clone(&heard), Rc::clone(&asked));
    let lane = t.platform().post_frame_handle();
    lane.schedule(move |_timing| {
        *outcomes.borrow_mut() = Some((
            read_lock(&store, LockTiming::Sync, &events),
            read_lock(&store, LockTiming::Async, &events),
        ));
        events.borrow_mut().push("the callback returns");
    })
    .expect("the window's post-frame queue takes callbacks");
    lane.schedule_frame().expect("the window draws");
    t.pump();

    assert_eq!(
        *asked.borrow(),
        Some((
            Err(TextStoreError::SyncLockUnavailable),
            Ok(LockOutcome::Deferred)
        ))
    );
    assert_eq!(*heard.borrow(), ["the callback returns", "granted"]);
    t.finish();
}

/// A lock that waited in a frame which then unwound is granted at the end of the next frame: it is
/// neither lost nor granted inside the failing one.
#[test]
fn a_text_lock_that_waited_in_an_unwound_frame_is_granted_after_the_next() {
    let (mut t, store) = focused_field();
    let heard = Heard::default();
    let events = Rc::clone(&heard);
    let lane = t.platform().post_frame_handle();
    lane.schedule(move |_timing| {
        let asked = read_lock(&store, LockTiming::Async, &events);
        assert_eq!(asked, Ok(LockOutcome::Deferred));
        panic!("the callback fails");
    })
    .expect("the window's post-frame queue takes callbacks");
    lane.schedule_frame().expect("the window draws");
    let raised =
        flui_foundation::panic::catch(|| t.pump()).expect_err("the callback's failure is raised");
    let text = raised.text().unwrap_or_default();
    assert!(text.contains("the callback fails"), "{text}");
    assert!(heard.borrow().is_empty(), "granted inside the failed frame");

    t.pump();
    assert_eq!(*heard.borrow(), ["granted"]);
    t.finish_unchecked("the test makes a callback fail");
}

/// An action assistive technology asks for on a thread of its own waits for the window's next
/// frame, which runs the tap.
#[test]
fn an_action_asked_for_on_another_thread_runs_with_the_next_frame() {
    let taps = Rc::new(Cell::new(0));
    let tapped = Rc::clone(&taps);
    let mut t = Tester::mount_in(
        Semantics::new().container(true).child(
            GestureDetector::new()
                .on_tap(move |_ctx| tapped.set(tapped.get() + 1))
                .child(Text::new("Tap")),
        ),
        TestWindow::new(WindowSpec::new(100, 100)),
    );
    let node = t
        .platform()
        .accessibility_tree()
        .find_by_label("Tap")
        .expect("one node says Tap")
        .id();
    let listener = t.platform().accessibility_listener();
    std::thread::spawn(move || {
        listener(ActionRequest {
            action: Action::Click,
            target_tree: TreeId::ROOT,
            target_node: node,
            data: None,
        });
    })
    .join()
    .expect("the adapter's thread ran");
    assert_eq!(taps.get(), 0, "the request waits for the window's owner");

    t.pump();
    assert_eq!(taps.get(), 1);
    t.expect_finding(
        flui_protocol::audit::AuditRule::NoKeyboard,
        "the tap of the test is for assistive technology alone",
    );
    t.finish();
}

/// A mouse at `(x, y)` with no button held.
fn mouse_over(x: f64, y: f64) -> PlatformInput {
    let mouse = PointerId::try_from(1).expect("nonzero pointer id");
    let mut event = make_move_event_for_id(mouse, Offset::new(x, y), PointerKind::Mouse)
        .expect("a finite position");
    if let PointerEvent::Move(update) = &mut event {
        update.buttons = PointerButtons::NONE;
    }
    PlatformInput::Pointer(event)
}

/// The window shows the cursor of the region under the mouse, be it a system icon, an
/// application's image or none at all, and the arrow once the mouse has left the region.
///
/// Fails for the image and the hidden cursor where a region's request carries only an icon.
#[test]
fn the_window_shows_the_cursor_of_the_region_under_the_mouse() {
    let image = flui_platform::CursorImage::try_new(2, 2, (1, 1), vec![255; 16])
        .expect("a 2x2 image with its hotspot inside");
    for asked in [
        Cursor::Icon(CursorIcon::Pointer),
        Cursor::Image(image),
        Cursor::Hidden,
    ] {
        let region = MouseRegion::new()
            .cursor(asked.clone())
            .child(SizedBox::new(40.0, 40.0));
        let mut t = Tester::mount_in(
            Constrain::loose(Size::new(100.0, 100.0)).child(region),
            TestWindow::new(WindowSpec::new(100, 100)),
        );
        let arrow = Cursor::Icon(CursorIcon::Default);
        assert_eq!(t.platform().cursor(), arrow, "{asked:?}: before the mouse");

        t.platform().deliver(mouse_over(20.0, 20.0));
        assert_eq!(t.platform().cursor(), asked, "over the region");

        t.platform().deliver(mouse_over(80.0, 80.0));
        assert_eq!(t.platform().cursor(), arrow, "{asked:?}: off the region");
        t.finish();
    }
}

/// A region asking for an image over a window that refuses it gets the arrow,
/// not the cursor of the region the pointer came from, whichever refusal: a
/// window that shows no image (`Unsupported`, as its `cursor_image`
/// capability says) and one whose window system fails to make the cursor
/// (`Platform`). Back over the hand, the hand shows again.
///
/// Fails without the fallback: the window keeps the pointing hand; and, with
/// a fallback for `Unsupported` alone, in the `Platform` case.
#[test]
fn a_refused_image_cursor_shows_the_arrow() {
    let windows = [
        (
            "shows no image",
            HeadlessWindow::new(100, 100).without_cursor_images(),
        ),
        (
            "fails to make one",
            HeadlessWindow::new(100, 100).failing_cursor_images(),
        ),
    ];
    for (case, window) in windows {
        let image = flui_platform::CursorImage::try_new(2, 2, (0, 0), vec![255; 16])
            .expect("a 2x2 image with its hotspot inside");
        let mut host = HeadlessHost::new(window);
        host.attach(&Row::new((
            MouseRegion::new()
                .cursor(CursorIcon::Pointer)
                .child(SizedBox::new(40.0, 40.0)),
            MouseRegion::new()
                .cursor(Cursor::Image(image))
                .child(SizedBox::new(40.0, 40.0)),
        )))
        .expect("the tree attaches");
        let _ = host.pump(std::time::Duration::from_millis(16));
        // The row centres its 40 by 40 regions across its 100 pixels.
        let hover = |x: f64| host.dispatch(mouse_over(x, 50.0));

        hover(20.0);
        assert_eq!(
            host.window().cursor(),
            Cursor::Icon(CursorIcon::Pointer),
            "{case}"
        );

        hover(60.0);
        assert_eq!(
            host.window().cursor(),
            Cursor::Icon(CursorIcon::Default),
            "{case}: the image refused"
        );

        hover(20.0);
        assert_eq!(
            host.window().cursor(),
            Cursor::Icon(CursorIcon::Pointer),
            "{case}: back over the hand"
        );
    }
}
