//! The AppKit side of the drops: what a view is asked, and the reads of what it took.

use std::cell::{Cell, RefCell};
use std::num::NonZeroU64;
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::time::Instant;

use flui_foundation::panic::FirstPanic;
use flui_foundation::sync::CrossThreadMutex;
use flui_foundation::{DataTransferId, PopupId};
use flui_platform::transfer::drag::PlatformDragSource;
use flui_platform::transfer::{
    DragTransport, DropConclusion, DropFeedback, Mime, RepresentationIndex, TransferActions,
    TransferError, TransferFormat, TransferLimits, TransferPayload, TransferRequest,
};
use flui_platform::{ClipboardError, ClipboardFormat, DragDropEvent, PlatformInput};
use objc2::rc::Weak as ViewWeak;
use objc2::runtime::ProtocolObject;
use objc2_app_kit::{NSDragOperation, NSDraggingInfo, NSPasteboard, NSPasteboardType, NSView};
use objc2_foundation::NSArray;

use super::drops::{At, Drops, Event, offered};
use crate::clipboard::apple::{DroppedBoard, named_utis};
use crate::drag::reads::{self, After, ReadSource, Reads};
use crate::owner::apple::macos::content_view::{
    ContentView, FluiContentView, HostDrops, ViewDrops,
};
use crate::owner::window_delivery::WindowDelivery;

mod source;

use source::{DragSession, WindowDragSource};

use super::session::OwnDrag;

/// The type every drag of FLUI carries and every view takes, so that a view hears a drag that offers
/// nothing but media types of an application's own.
const MARK: &str = "dev.flui.drag-session";

/// What a drop is read from.
enum DropContents {
    /// The pasteboard of a drag of another application.
    Board(Arc<DroppedBoard>),
    /// The source, where the drag began in a window of the application.
    Own(Rc<OwnDrag>),
}

/// A view of the application a drag is over: a window's, or that of a popup of it, which its window
/// hears (ADR-0536 §6).
#[derive(Clone, Debug)]
struct Surface {
    window: Weak<WindowDelivery>,
    popup: Option<PopupId>,
}

impl PartialEq for Surface {
    fn eq(&self, other: &Self) -> bool {
        self.popup == other.popup && Weak::ptr_eq(&self.window, &other.window)
    }
}

impl Surface {
    fn of(view: &ContentView<'_>, popup: Option<PopupId>) -> Self {
        Self {
            window: view.delivery(),
            popup,
        }
    }
}

/// The macOS host's drag and drop: the drags over its windows and what was dropped on them.
#[derive(Default)]
pub(crate) struct AppKitDrops {
    drops: RefCell<Drops<Surface, DropContents>>,
    reads: BoardReads,
    /// Whether AppKit runs a drag of the application, which has one at a time.
    dragging: Rc<Cell<bool>>,
}

impl std::fmt::Debug for AppKitDrops {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppKitDrops").finish_non_exhaustive()
    }
}

impl AppKitDrops {
    /// Hand each window what it hears, with no borrow held: a target answers through this transport.
    fn deliver(events: impl IntoIterator<Item = Event<Surface>>) {
        let mut failure = FirstPanic::new();
        for (surface, event) in events {
            if let Some(window) = surface.window.upgrade() {
                // One window that panics on the drag leaving it takes nothing from the next.
                failure.contain(|| {
                    let _result = window.dispatch_input(PlatformInput::DragDrop(event));
                });
            }
        }
        failure.resume();
    }

    fn answer(&self, over: &Surface, drag: &ProtocolObject<dyn NSDraggingInfo>) -> NSDragOperation {
        let mask = drag.draggingSourceOperationMask();
        let action = self.drops.borrow().answer(over);
        action.map_or(NSDragOperation::None, |action| operation(action, mask))
    }
}

impl HostDrops for AppKitDrops {
    fn drag_source(self: Rc<Self>, view: ViewWeak<FluiContentView>) -> Rc<dyn PlatformDragSource> {
        Rc::new(WindowDragSource::new(view, Rc::clone(&self.dragging)))
    }
}

/// The drag of the application `drag` is; `None` for one of another application.
fn own(drag: &ProtocolObject<dyn NSDraggingInfo>) -> Option<Rc<OwnDrag>> {
    let session = drag.draggingSource()?.downcast::<DragSession>().ok()?;
    Some(Rc::clone(session.drag()))
}

impl ViewDrops for AppKitDrops {
    fn register(&self, view: &NSView) {
        let types: Vec<_> = named_utis()
            .chain([MARK])
            .map(NSPasteboardType::from_str)
            .collect();
        view.registerForDraggedTypes(&NSArray::from_retained_slice(&types));
    }

    fn entered(
        &self,
        view: &ContentView<'_>,
        popup: Option<PopupId>,
        drag: &ProtocolObject<dyn NSDraggingInfo>,
    ) -> NSDragOperation {
        let over = Surface::of(view, popup);
        let formats = own(drag).map_or_else(
            || offered_on(&drag.draggingPasteboard()),
            |own| own.formats.clone(),
        );
        let at = at(view, drag);
        let events = self.drops.borrow_mut().enter(over.clone(), formats, at);
        Self::deliver(events);
        self.answer(&over, drag)
    }

    fn updated(
        &self,
        view: &ContentView<'_>,
        popup: Option<PopupId>,
        drag: &ProtocolObject<dyn NSDraggingInfo>,
    ) -> NSDragOperation {
        let over = Surface::of(view, popup);
        let event = self.drops.borrow_mut().update(&over, at(view, drag));
        Self::deliver(event);
        self.answer(&over, drag)
    }

    fn left(&self, view: &ContentView<'_>, popup: Option<PopupId>) {
        let gone = Surface::of(view, popup);
        let event = self.drops.borrow_mut().leave(|over| *over == gone);
        Self::deliver(event);
    }

    fn performed(
        &self,
        view: &ContentView<'_>,
        popup: Option<PopupId>,
        drag: &ProtocolObject<dyn NSDraggingInfo>,
    ) -> bool {
        let over = Surface::of(view, popup);
        let own = own(drag);
        let dropped = if let Some(own) = &own {
            DropContents::Own(Rc::clone(own))
        } else {
            let board = drag.draggingPasteboard();
            let board = DroppedBoard::new(board.name().to_string(), board.changeCount());
            DropContents::Board(Arc::new(board))
        };
        let at = at(view, drag);
        let performed = self.drops.borrow_mut().perform(&over, at, dropped);
        let Some(event) = performed else {
            return false;
        };
        let DragDropEvent::Dropped { id, action, .. } = &event.1 else {
            Self::deliver([event]);
            return false;
        };
        let id = *id;
        // Before the target hears of the drop, which it may conclude at once.
        if let Some(own) = own {
            own.dropped_here(*action);
        }
        let mut failure = FirstPanic::new();
        let heard = failure.contain(|| {
            let window = event.0.window.upgrade()?;
            let _result = window.dispatch_input(PlatformInput::DragDrop(event.1));
            Some(())
        });
        let taken = heard.flatten().is_some();
        if !taken {
            // Its target will not conclude it, and the source would wait for its end.
            self.conclude_drop(id, DropConclusion::Failed);
        }
        failure.resume();
        taken
    }
}

/// What a drag of another application whose data `pasteboard` holds offers.
fn offered_on(pasteboard: &NSPasteboard) -> Vec<TransferFormat> {
    let names: Vec<String> = pasteboard
        .types()
        .iter()
        .flatten()
        .take(crate::host::MAX_OFFERED_TYPES)
        // Measured before it is copied: a UTF-16 unit is a byte of the name or more.
        .filter(|name| name.length() <= crate::host::MAX_TYPE_LEN)
        .map(|name| name.to_string())
        .collect();
    offered(names.iter().map(String::as_str))
}

/// Where `drag` is on the window of `view`, and what its source permits.
fn at(view: &ContentView<'_>, drag: &ProtocolObject<dyn NSDraggingInfo>) -> At {
    At {
        position: view.position_of(drag),
        allowed: permitted(drag.draggingSourceOperationMask(), own(drag).as_deref()),
    }
}

/// The actions of a source's `mask` a drop may take. A source permits `Generic` for what the
/// target makes of it, here a copy; a move is permitted by a drag of the application alone, which hears
/// of its end once the target has the data ([`apple`](super)).
fn permitted(mask: NSDragOperation, own: Option<&OwnDrag>) -> TransferActions {
    let mut allowed = TransferActions::empty();
    if mask.intersects(NSDragOperation::Copy | NSDragOperation::Generic) {
        allowed |= TransferActions::COPY;
    }
    if mask.contains(NSDragOperation::Link) {
        allowed |= TransferActions::LINK;
    }
    match own {
        None => allowed,
        Some(own) => {
            allowed.set(TransferActions::MOVE, mask.contains(NSDragOperation::Move));
            allowed & own.allowed
        }
    }
}

/// `action`, one of those [`permitted`] by `mask`, as AppKit is answered with it.
fn operation(action: TransferActions, mask: NSDragOperation) -> NSDragOperation {
    if action == TransferActions::MOVE {
        NSDragOperation::Move
    } else if action == TransferActions::LINK {
        NSDragOperation::Link
    } else if mask.contains(NSDragOperation::Copy) {
        NSDragOperation::Copy
    } else {
        NSDragOperation::Generic
    }
}

impl DragTransport for AppKitDrops {
    fn request(
        &self,
        id: DataTransferId,
        representation: RepresentationIndex,
        limits: TransferLimits,
    ) -> TransferRequest {
        let read = match self.drops.borrow().source(id, representation) {
            Ok((DropContents::Board(board), format)) => Ok(BoardRead {
                board: Arc::clone(board),
                format: asked_as(format),
                limits,
            }),
            Ok((DropContents::Own(own), _)) => Err(Rc::clone(own)),
            Err(error) => return TransferRequest::ready(Err(error)),
        };
        let read = match read {
            Ok(read) => read,
            // The source is asked with no borrow held: it is user code.
            Err(own) => return TransferRequest::ready(own.serve(representation, limits)),
        };
        let mut after = After::default();
        let request = (self.reads.0.lock()).ask(id, read, Instant::now(), &mut after);
        reads::run(&self.reads, after);
        request
    }

    fn update_drop_feedback(&self, id: DataTransferId, feedback: DropFeedback) {
        self.drops.borrow_mut().update_feedback(id, feedback);
    }

    /// A source of another application was told as `performDragOperation:` returned; one of this
    /// application is told now.
    fn conclude_drop(&self, id: DataTransferId, conclusion: DropConclusion) {
        let dropped = self.drops.borrow_mut().conclude(id);
        if let Some(DropContents::Board(board)) = &dropped {
            board.conclude();
        }
        let mut after = After::default();
        self.reads.0.lock().retire(id, &mut after);
        reads::run(&self.reads, after);
        if let Some(DropContents::Own(own)) = dropped {
            own.concluded(conclusion);
        }
    }
}

/// The format a representation is asked of the pasteboard as.
fn asked_as(format: &TransferFormat) -> ClipboardFormat {
    match format {
        TransferFormat::Text => ClipboardFormat::Text,
        TransferFormat::Html => ClipboardFormat::Html,
        TransferFormat::UriList => ClipboardFormat::Media(Mime::new("text/uri-list")),
        TransferFormat::Image { mime } | TransferFormat::Custom { mime } => {
            ClipboardFormat::Media(mime.clone())
        }
    }
}

/// A read of one representation of a drop.
struct BoardRead {
    board: Arc<DroppedBoard>,
    format: ClipboardFormat,
    limits: TransferLimits,
}

/// The reads of the drops, each on a thread of its own that waits for the pasteboard thread.
#[derive(Clone, Default)]
struct BoardReads(Arc<CrossThreadMutex<Reads<BoardRead>>>);

impl ReadSource for BoardReads {
    type Held = Reads<BoardRead>;

    fn held(&self) -> &CrossThreadMutex<Reads<BoardRead>> {
        &self.0
    }

    fn read(&self, _: NonZeroU64, read: BoardRead) -> Result<TransferPayload, TransferError> {
        let limits = read.limits;
        match read.board.wait_for(read.format, limits) {
            Ok(Some(payload)) => Ok(payload),
            Err(ClipboardError::TooLarge) => Err(TransferError::TooLarge {
                // The pasteboard thread counts no further than the limit.
                actual: limits.max_bytes.saturating_add(1),
                limit: limits.max_bytes,
            }),
            Err(ClipboardError::Unavailable) => Err(TransferError::Busy),
            Err(ClipboardError::Timeout) => Err(TransferError::TimedOut),
            Ok(None) | Err(_) => Err(TransferError::SourceGone),
        }
    }

    /// AppKit has no way to stop a source that renders: the read keeps its place until it answers. One
    /// that still waits for the pasteboard thread is skipped there once its drop is concluded.
    fn cancel(&self, _: NonZeroU64) {}
}
