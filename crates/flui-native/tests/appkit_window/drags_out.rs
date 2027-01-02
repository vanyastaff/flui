//! A drag that leaves an AppKit window (`NSDraggingSource`): what starts one, what its pasteboard
//! holds and how its source hears of the end. No hand holds a mouse here, so the release the
//! session waits for is posted.
//!
//! These are cases of `appkit_window`, whose harness gives them the main thread.

use std::cell::{Cell, RefCell};
use std::num::NonZeroU64;
use std::rc::Rc;
use std::sync::Arc;

use flui_foundation::generation::Generation;
use flui_foundation::{DragSessionId, UiRuntimeId};
use flui_platform::input::pointer::PointerEvent;
use flui_platform::transfer::drag::{
    DragError, DragSessionKey, OsDragEnd, OsDragRequest, OsDragTerms, ProcessNonce,
};
use flui_platform::transfer::{
    Mime, RepresentationDescriptor, TransferActions, TransferFormat, TransferPayload,
};
use flui_platform::{PlatformInput, UnsupportedReason};
use flui_testing::window_handler::HandlerCall;
use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplication, NSEventType, NSPasteboard, NSPasteboardNameDrag};
use objc2_foundation::{NSPoint, NSString};

use super::cases::{ns_view_of, run_until};
use super::popups::{PopupWindow, mouse};

/// What the source heard of the end of its drag.
type Ends = Rc<RefCell<Vec<OsDragEnd>>>;

/// A drag of a text and of two files, how often its source was asked, and how it ended.
fn request() -> (OsDragRequest, Rc<Cell<usize>>, Ends) {
    let key = DragSessionKey::new(
        ProcessNonce::mint(),
        UiRuntimeId::new_gen(1, Generation::FIRST),
        DragSessionId::from_wire(NonZeroU64::MIN),
    );
    let offered =
        [TransferFormat::Text, TransferFormat::UriList].map(|format| RepresentationDescriptor {
            format,
            declared_len: None,
        });
    let terms = OsDragTerms::try_new(key, offered.into(), TransferActions::COPY).expect("terms");
    let texts = Rc::new(Cell::new(0));
    let ends = Rc::new(RefCell::new(Vec::new()));
    let (asked, ended) = (Rc::clone(&texts), Rc::clone(&ends));
    let request = OsDragRequest::new(
        terms,
        None,
        Box::new(move |index| {
            Ok(if index.0 == 0 {
                asked.set(asked.get() + 1);
                TransferPayload::Text("dragged".into())
            } else {
                TransferPayload::Custom {
                    mime: Mime::new("text/uri-list"),
                    bytes: Arc::from(*b"file:///tmp/a%20b\r\nfile:///tmp/c\r\n"),
                }
            })
        }),
        Box::new(move |end| ended.borrow_mut().push(end)),
    );
    (request, texts, ends)
}

pub(super) fn a_drag_out_of_a_window_starts_from_its_press_and_ends_once() {
    let popup_window = PopupWindow::open();
    let window = &popup_window.0.ns_window;
    let view = ns_view_of(&*popup_window.0.window);
    let source = popup_window
        .0
        .window
        .drag_source()
        .expect("a window drags out");
    let at = NSPoint::new(60.0, 60.0);

    let refused = |state: &str| {
        let (request, _, ends) = request();
        assert!(
            matches!(
                source.start(request),
                Err(DragError::Unsupported(why)) if why.reason == UnsupportedReason::Unavailable
            ),
            "{state}"
        );
        assert!(ends.borrow().is_empty(), "a drag that never began, {state}");
    };
    refused("with nothing pressed");
    view.mouseDown(&mouse(NSEventType::LeftMouseDown, window, at));
    view.mouseUp(&mouse(NSEventType::LeftMouseUp, window, at));
    refused("after the release");

    view.mouseDown(&mouse(NSEventType::LeftMouseDown, window, at));
    view.mouseDragged(&mouse(NSEventType::LeftMouseDragged, window, at));
    popup_window.0.handler.take_calls();
    let (first, texts, ends) = request();
    source.start(first).expect("AppKit starts the drag");
    refused("while a drag runs");
    // SAFETY: AppKit's immutable pasteboard-name constant.
    #[expect(unsafe_code, reason = "a constant of AppKit is an extern static")]
    let name = unsafe { NSPasteboardNameDrag };
    let items = NSPasteboard::pasteboardWithName(name)
        .pasteboardItems()
        .expect("the drag's items");
    let held = |kind: &str| -> Vec<String> {
        let kind = NSString::from_str(kind);
        let held = items.iter().filter_map(|item| item.stringForType(&kind));
        held.map(|value| value.to_string()).collect()
    };
    let files = ["file:///tmp/a%20b", "file:///tmp/c"];
    assert_eq!(held("public.file-url"), files);
    assert_eq!(texts.get(), 0, "a text nobody read was not asked for");
    assert_eq!(held("public.utf8-plain-text"), ["dragged"]);
    assert_eq!(texts.get(), 1);

    let main = MainThreadMarker::new().expect("the cases run on the main thread");
    let release = mouse(NSEventType::LeftMouseUp, window, at);
    NSApplication::sharedApplication(main).postEvent_atStart(&release, false);
    assert!(run_until(|| !ends.borrow().is_empty()), "the drag ends");
    assert_eq!(*ends.borrow(), [OsDragEnd::Cancelled], "nobody took it");
    let cancelled = popup_window.0.handler.take_calls().into_iter().any(|call| {
        matches!(
            call,
            HandlerCall::Input(PlatformInput::Pointer(PointerEvent::Cancel(_)))
        )
    });
    assert!(cancelled, "the session took the press");
}
