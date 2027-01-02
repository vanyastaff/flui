//! What an AppKit window answers a drag from outside (`NSDraggingDestination`), and what it reads of
//! the drop. The drag is an object of these cases with a pasteboard of its own: AppKit's calls are
//! made by hand, since a runner has no hand on a mouse.
//!
//! These are cases of `appkit_window`, whose harness gives them the main thread.

#![expect(
    unsafe_code,
    reason = "a class of Objective-C, and the messages AppKit sends a view of a drag"
)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::task::{Context, Poll, Waker};

use flui_foundation::DataTransferId;
use flui_foundation::geometry::Point;
use flui_native::testing::data_transfer;
use flui_platform::transfer::{
    DragTransport, DropConclusion, DropFeedback, RepresentationIndex, TransferActions,
    TransferError, TransferFormat, TransferLimits, TransferPayload,
};
use flui_platform::{DragDropEvent, PlatformInput};
use flui_testing::window_handler::HandlerCall;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{NSDragOperation, NSPasteboard, NSPasteboardWriting, NSView, NSWindow};
use objc2_foundation::{NSArray, NSObject, NSPoint, NSString, NSURL};

use super::cases::{AppKitFixture, ns_view_of, run_until};
use super::popups::{PopupWindow, on_page, panel_of, view_of};

struct DragIvars {
    window: RefCell<Retained<NSWindow>>,
    /// From the bottom left of the window.
    at: Cell<NSPoint>,
    mask: Cell<NSDragOperation>,
    pasteboard: Retained<NSPasteboard>,
}

define_class!(
    // SAFETY: `NSObject` may be subclassed, and the class has no `Drop` of its own.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "FLUITestDrag"]
    #[ivars = DragIvars]
    /// The part of `NSDraggingInfo` a view reads.
    struct TestDrag;

    impl TestDrag {
        #[unsafe(method_id(draggingDestinationWindow))]
        fn destination(&self) -> Option<Retained<NSWindow>> {
            Some(self.ivars().window.borrow().clone())
        }

        #[unsafe(method(draggingLocation))]
        fn location(&self) -> NSPoint {
            self.ivars().at.get()
        }

        #[unsafe(method(draggingSourceOperationMask))]
        fn mask(&self) -> NSDragOperation {
            self.ivars().mask.get()
        }

        /// Another application's drag has no source here.
        #[unsafe(method_id(draggingSource))]
        fn source(&self) -> Option<Retained<AnyObject>> {
            None
        }

        #[unsafe(method_id(draggingPasteboard))]
        fn pasteboard(&self) -> Retained<NSPasteboard> {
            self.ivars().pasteboard.clone()
        }
    }
);

impl TestDrag {
    /// A drag of two files that its source lets go of as a copy, a link or a move.
    fn of_two_files(window: &Retained<NSWindow>) -> Retained<Self> {
        let main = MainThreadMarker::new().expect("the cases run on the main thread");
        let pasteboard = NSPasteboard::pasteboardWithUniqueName();
        let this = Self::alloc(main).set_ivars(DragIvars {
            window: RefCell::new(window.clone()),
            at: Cell::new(NSPoint::new(0.0, 0.0)),
            mask: Cell::new(NSDragOperation::Copy | NSDragOperation::Link | NSDragOperation::Move),
            pasteboard,
        });
        // SAFETY: `NSObject`'s initializer, sent once to the instance just allocated.
        let drag: Retained<Self> = unsafe { msg_send![super(this), init] };
        drag.takes_two_files();
        drag
    }

    /// A drag of the two files takes the pasteboard.
    fn takes_two_files(&self) {
        let files = ["/tmp/flui drop a", "/tmp/flui drop b"].map(|path| {
            ProtocolObject::<dyn NSPasteboardWriting>::from_retained(NSURL::fileURLWithPath(
                &NSString::from_str(path),
            ))
        });
        let pasteboard = &self.ivars().pasteboard;
        pasteboard.clearContents();
        assert!(pasteboard.writeObjects(&NSArray::from_retained_slice(&files)));
    }

    /// The drag is at `at` of `window`, from its bottom left.
    fn moves_to(&self, window: &Retained<NSWindow>, at: NSPoint) {
        self.ivars().window.replace(window.clone());
        self.ivars().at.set(at);
    }

    fn enters(&self, view: &NSView) -> NSDragOperation {
        // SAFETY: as AppKit sends it: the drag, alive through the call.
        unsafe { msg_send![view, draggingEntered: self] }
    }

    fn rests(&self, view: &NSView) -> NSDragOperation {
        // SAFETY: as above.
        unsafe { msg_send![view, draggingUpdated: self] }
    }

    fn leaves(&self, view: &NSView) {
        // SAFETY: as above.
        unsafe { msg_send![view, draggingExited: self] }
    }

    fn drops(&self, view: &NSView) -> bool {
        // SAFETY: as above.
        unsafe { msg_send![view, performDragOperation: self] }
    }
}

/// AppKit sends a view the drags of the types it registered, so it registers files.
fn takes_files(view: &NSView) -> bool {
    let types = view.registeredDraggedTypes();
    types.iter().any(|one| one.to_string() == "public.file-url")
}

/// What the window heard of drags since it was asked last.
fn heard(fixture: &AppKitFixture) -> Vec<DragDropEvent> {
    let calls = fixture.handler.take_calls().into_iter();
    calls
        .filter_map(|call| match call {
            HandlerCall::Input(PlatformInput::DragDrop(event)) => Some(event),
            HandlerCall::PopupInput(_, PlatformInput::DragDrop(event)) => {
                panic!("a drag over a popup is its window's: {event:?}")
            }
            _ => None,
        })
        .collect()
}

fn accept(transport: &Rc<dyn DragTransport>, id: DataTransferId, action: TransferActions) {
    let accept = Some(action);
    transport.update_drop_feedback(id, DropFeedback { accept });
}

/// The answer to a request for the one representation of `id`.
fn read(
    transport: &Rc<dyn DragTransport>,
    id: DataTransferId,
    limits: TransferLimits,
) -> Result<TransferPayload, TransferError> {
    let mut request = std::pin::pin!(transport.request(id, RepresentationIndex(0), limits));
    let answer = RefCell::new(None);
    let request = RefCell::new(&mut request);
    run_until(|| {
        let mut answer = answer.borrow_mut();
        if answer.is_none()
            && let Poll::Ready(read) = request
                .borrow_mut()
                .as_mut()
                .poll(&mut Context::from_waker(Waker::noop()))
        {
            *answer = Some(read);
        }
        answer.is_some()
    });
    answer.into_inner().expect("the read is answered in time")
}

pub(super) fn a_drop_is_answered_by_the_target_and_read_after_it() {
    let popup_window = PopupWindow::open();
    let fixture = &popup_window.0;
    let window = &fixture.ns_window;
    let view = ns_view_of(&*fixture.window);
    assert!(takes_files(&view));
    let height = view.bounds().size.height;
    let transport = data_transfer(&fixture.platform);
    let drag = TestDrag::of_two_files(window);
    fixture.handler.take_calls();

    drag.moves_to(window, NSPoint::new(30.0, height - 40.0));
    assert_eq!(drag.enters(&view), NSDragOperation::None, "nobody took it");
    let events = heard(fixture);
    let [
        DragDropEvent::Entered {
            offer,
            allowed,
            position,
        },
    ] = events.as_slice()
    else {
        panic!("the drag entered: {events:?}");
    };
    let formats: Vec<_> = offer
        .representations()
        .iter()
        .map(|one| &one.format)
        .collect();
    assert_eq!(formats, [&TransferFormat::UriList]);
    let both = TransferActions::COPY | TransferActions::LINK;
    assert_eq!(*allowed, both, "a move is told before the data is read");
    assert_eq!(*position, Some(Point::new(30.0, 40.0)));
    let id = offer.id();

    accept(&transport, id, TransferActions::LINK);
    assert_eq!(drag.rests(&view), NSDragOperation::Link);
    accept(&transport, id, TransferActions::COPY);
    assert_eq!(drag.rests(&view), NSDragOperation::Copy);
    assert!(heard(fixture).is_empty(), "a drag at rest says nothing");
    // The user holds Command, which leaves what the target makes of it.
    drag.ivars().mask.set(NSDragOperation::Generic);
    assert_eq!(drag.rests(&view), NSDragOperation::Generic);

    assert!(drag.drops(&view));
    drag.leaves(&view);
    let events = heard(fixture);
    assert!(
        matches!(
            events.as_slice(),
            [DragDropEvent::Moved { .. }, DragDropEvent::Dropped { action, .. }]
                if *action == TransferActions::COPY
        ),
        "{events:?}"
    );

    let limits = TransferLimits::default();
    let files = read(&transport, id, limits).expect("the files are read");
    let TransferPayload::Custom { mime, bytes } = &files else {
        panic!("a list: {files:?}");
    };
    assert_eq!(mime.as_str(), "text/uri-list");
    assert_eq!(
        std::str::from_utf8(bytes),
        Ok("file:///tmp/flui%20drop%20a\r\nfile:///tmp/flui%20drop%20b\r\n")
    );
    let small = read(&transport, id, limits.with_max_bytes(8));
    assert!(
        matches!(small, Err(TransferError::TooLarge { limit: 8, .. })),
        "{small:?}"
    );

    // Another drag takes the pasteboard before the target asks again.
    drag.takes_two_files();
    let late = read(&transport, id, limits);
    assert!(matches!(late, Err(TransferError::SourceGone)), "{late:?}");
    transport.conclude_drop(id, DropConclusion::Taken);
    let stale = read(&transport, id, limits);
    assert!(
        matches!(stale, Err(TransferError::StaleOffer(_))),
        "{stale:?}"
    );
}

/// A drag over a menu past the window's edge is the window's, where the menu's page is.
pub(super) fn a_drag_over_a_menu_is_its_windows() {
    let popup_window = PopupWindow::open();
    let fixture = &popup_window.0;
    let window = &fixture.ns_window;
    let content = ns_view_of(&*fixture.window);
    let surface = popup_window.show(7);
    let menu = view_of(&surface);
    assert!(takes_files(&menu));
    let panel = panel_of(&menu);
    let drag = TestDrag::of_two_files(window);
    fixture.handler.take_calls();

    drag.moves_to(window, NSPoint::new(5.0, 5.0));
    drag.enters(&content);
    drag.moves_to(&panel, on_page(&menu, &surface, 130.0, 70.0));
    // AppKit may tell the window of its loss after the menu of its gain.
    drag.enters(&menu);
    drag.leaves(&content);
    let events = heard(fixture);
    let [
        DragDropEvent::Entered { offer: first, .. },
        DragDropEvent::Exited { id: left },
        DragDropEvent::Entered {
            offer, position, ..
        },
    ] = events.as_slice()
    else {
        panic!("from the window to the menu: {events:?}");
    };
    assert_eq!(first.id(), *left);
    let at = position.expect("AppKit says where");
    let page = Point::new(super::popups::AT.x + 130.0, super::popups::AT.y + 70.0);
    assert!(
        (at.x - page.x).abs() <= 1.0 && (at.y - page.y).abs() <= 1.0,
        "the drag is at {at:?}, the page's point at {page:?}"
    );

    // The menu goes from under the drag.
    popup_window.close(7);
    let on_the_menu = offer.id();
    let ended = || {
        let calls = fixture.handler.calls();
        calls.iter().any(|call| {
            matches!(call, HandlerCall::Input(PlatformInput::DragDrop(DragDropEvent::Exited { id }))
                if *id == on_the_menu)
        })
    };
    assert!(run_until(ended), "the drag leaves with the menu");
    assert_eq!(drag.enters(&menu), NSDragOperation::None);
    assert!(!drag.drops(&menu));
}
