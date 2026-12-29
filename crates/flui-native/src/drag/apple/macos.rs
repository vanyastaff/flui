//! The AppKit side of the drops: what a view is asked, and the reads of what it took.

use std::cell::RefCell;
use std::num::NonZeroU64;
use std::rc::Weak;
use std::sync::Arc;
use std::time::Instant;

use flui_foundation::panic::FirstPanic;
use flui_foundation::sync::CrossThreadMutex;
use flui_foundation::{DataTransferId, PopupId};
use flui_platform::transfer::data::{
    DragTransport, DropConclusion, DropFeedback, Mime, RepresentationIndex, TransferActions,
    TransferError, TransferFormat, TransferLimits, TransferPayload, TransferRequest,
};
use flui_platform::{ClipboardError, ClipboardFormat, PlatformInput};
use objc2::runtime::ProtocolObject;
use objc2_app_kit::{NSDragOperation, NSDraggingInfo, NSPasteboardType, NSView};
use objc2_foundation::NSArray;

use super::drops::{At, Drops, Event, offered};
use crate::clipboard::apple::{DroppedBoard, named_utis};
use crate::drag::reads::{self, After, ReadSource, Reads};
use crate::owner::apple::macos::content_view::{ContentView, HostDrops, ViewDrops};
use crate::owner::window_delivery::WindowDelivery;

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
    drops: RefCell<Drops<Surface, Arc<DroppedBoard>>>,
    reads: BoardReads,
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

impl HostDrops for AppKitDrops {}

impl ViewDrops for AppKitDrops {
    fn register(&self, view: &NSView) {
        let types: Vec<_> = named_utis().map(NSPasteboardType::from_str).collect();
        view.registerForDraggedTypes(&NSArray::from_retained_slice(&types));
    }

    fn entered(
        &self,
        view: &ContentView<'_>,
        popup: Option<PopupId>,
        drag: &ProtocolObject<dyn NSDraggingInfo>,
    ) -> NSDragOperation {
        let over = Surface::of(view, popup);
        let names: Vec<String> = drag
            .draggingPasteboard()
            .types()
            .iter()
            .flatten()
            .take(crate::host::MAX_OFFERED_TYPES)
            // Measured before it is copied: a UTF-16 unit is a byte of the name or more.
            .filter(|name| name.length() <= crate::host::MAX_TYPE_LEN)
            .map(|name| name.to_string())
            .collect();
        let formats = offered(names.iter().map(String::as_str));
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
        let pasteboard = drag.draggingPasteboard();
        let board = DroppedBoard::new(pasteboard.name().to_string(), pasteboard.changeCount());
        let at = at(view, drag);
        let performed = self.drops.borrow_mut().perform(&over, at, Arc::new(board));
        let Some((event, taken)) = performed else {
            return false;
        };
        Self::deliver([event]);
        taken
    }
}

/// Where `drag` is on the window of `view`, and what its source permits.
fn at(view: &ContentView<'_>, drag: &ProtocolObject<dyn NSDraggingInfo>) -> At {
    At {
        position: view.position_of(drag),
        allowed: permitted(drag.draggingSourceOperationMask()),
    }
}

/// The actions of a source's `mask` a drop may take. A source permits `Generic` for what the
/// target makes of it, here a copy; a move is never permitted ([`apple`](super)).
fn permitted(mask: NSDragOperation) -> TransferActions {
    let mut allowed = TransferActions::empty();
    if mask.intersects(NSDragOperation::Copy | NSDragOperation::Generic) {
        allowed |= TransferActions::COPY;
    }
    if mask.contains(NSDragOperation::Link) {
        allowed |= TransferActions::LINK;
    }
    allowed
}

/// `action`, one of those [`permitted`] by `mask`, as AppKit is answered with it.
fn operation(action: TransferActions, mask: NSDragOperation) -> NSDragOperation {
    if action == TransferActions::LINK {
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
            Ok((board, format)) => BoardRead {
                board: Arc::clone(board),
                format: asked_as(format),
                limits,
            },
            Err(error) => return TransferRequest::ready(Err(error)),
        };
        let mut after = After::default();
        let request = (self.reads.0.lock()).ask(id, read, Instant::now(), &mut after);
        reads::run(&self.reads, after);
        request
    }

    fn update_drop_feedback(&self, id: DataTransferId, feedback: DropFeedback) {
        self.drops.borrow_mut().update_feedback(id, feedback);
    }

    /// The source was told as `performDragOperation:` returned.
    fn conclude_drop(&self, id: DataTransferId, _: DropConclusion) {
        let board = self.drops.borrow_mut().conclude(id);
        if let Some(board) = board {
            board.conclude();
        }
        let mut after = After::default();
        self.reads.0.lock().retire(id, &mut after);
        reads::run(&self.reads, after);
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
