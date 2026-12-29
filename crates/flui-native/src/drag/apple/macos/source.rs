//! A drag that starts in a window (`NSDraggingSource`): AppKit's session, and what serves its data.

#![expect(
    unsafe_code,
    reason = "a class of Objective-C, and the messages that make one and picture a drag"
)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_foundation::panic::{FirstPanic, catch};
use flui_platform::transfer::data::{
    DropConclusion, RepresentationDescriptor, RepresentationIndex, TransferActions, TransferError,
    TransferFormat, TransferLimits, TransferPayload,
};
use flui_platform::transfer::drag::{
    DragError, DragImage, OsDragParts, OsDragProvider, OsDragRequest, OsDragStart,
    PlatformDragSource,
};
use flui_platform::{Unsupported, UnsupportedReason};
use objc2::rc::{Retained, Weak};
use objc2::runtime::{NSObjectProtocol, ProtocolObject};
use objc2::{AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSDragOperation, NSDraggingContext, NSDraggingItem, NSDraggingSession, NSDraggingSource,
    NSEvent, NSPasteboard, NSPasteboardItem, NSPasteboardItemDataProvider, NSPasteboardType,
    NSPasteboardWriting, NSView,
};
use objc2_foundation::{NSArray, NSData, NSObject, NSPoint, NSRect, NSSize, NSString};

use super::super::session::{Ending, Told, items};
use super::MARK;
use crate::owner::apple::NativeOwner;
use crate::owner::apple::macos::bitmap;
use crate::owner::apple::macos::content_view::FluiContentView;
use crate::owner::panic_boundary::{AfterPanic, contain_owner_callback, os_entry};

/// The side of the frame a drag without a picture is measured by, in points.
const NO_PICTURE: f64 = 32.0;

/// A drag of the application: what it offers and who hears of its end. The views it passes over
/// know it by its [`DragSession`], so its data never crosses the pasteboard to them.
pub(super) struct OwnDrag {
    pub(super) formats: Vec<TransferFormat>,
    pub(super) allowed: TransferActions,
    /// Taken while it serves, since it is user code that may ask again.
    provider: RefCell<Option<OsDragProvider>>,
    /// By the type of an item it is asked for.
    promised: Vec<(String, RepresentationIndex)>,
    ending: RefCell<Ending>,
}

impl OwnDrag {
    /// The payload of representation `index`, from the source.
    pub(super) fn serve(
        &self,
        index: RepresentationIndex,
        limits: TransferLimits,
    ) -> Result<TransferPayload, TransferError> {
        let mut provider = self.provider.take().ok_or(TransferError::Busy)?;
        let served = catch(|| provider(index));
        self.provider.replace(Some(provider));
        let payload = served.unwrap_or_else(|failure| {
            contain_owner_callback(|| drop(failure));
            contain_owner_callback(|| tracing::error!("a drag's provider panicked"));
            Err(TransferError::SourceGone)
        })?;
        limits.enforce(payload.byte_len())?;
        Ok(payload)
    }

    /// Nobody asks for the data any more.
    fn let_go(&self) {
        let provider = self.provider.take();
        contain_owner_callback(|| drop(provider));
    }

    pub(super) fn dropped_here(&self, action: TransferActions) {
        self.ending.borrow_mut().dropped_here(action);
    }

    pub(super) fn concluded(&self, conclusion: DropConclusion) {
        self.let_go();
        let told = self.ending.borrow_mut().concluded(conclusion);
        tell(told);
    }

    fn session_ended(&self, action: Option<TransferActions>) {
        if action.is_none() {
            // No target asks for the data of a drag that dropped on nothing.
            self.let_go();
        }
        let told = self.ending.borrow_mut().session_ended(action);
        tell(told);
    }
}

impl Drop for OwnDrag {
    fn drop(&mut self) {
        let told = self.ending.get_mut().abandoned();
        tell(told);
        let provider = self.provider.take();
        contain_owner_callback(|| drop(provider));
    }
}

/// The place of the one drag AppKit runs for the loop, given back however the drag goes.
struct Running(Rc<Cell<bool>>);

impl Running {
    /// `None` while another drag runs.
    fn take(place: &Rc<Cell<bool>>) -> Option<Self> {
        (!place.replace(true)).then(|| Self(Rc::clone(place)))
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.0.set(false);
    }
}

/// The hook is the runtime's, told with no borrow held.
fn tell(told: Told) {
    if let Some((hook, end)) = told {
        contain_owner_callback(|| hook(end));
    }
}

pub(super) struct SessionIvars {
    drag: Rc<OwnDrag>,
    /// The view of the window the drag began in.
    view: Weak<FluiContentView>,
    /// Held while AppKit runs the session.
    running: RefCell<Option<Running>>,
}

define_class!(
    // SAFETY: `NSObject` may be subclassed; a pasteboard may let go of it on any
    // thread, from which `NativeOwner` hands the ivars to the main one.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "FLUIDragSession"]
    #[ivars = NativeOwner<SessionIvars>]
    /// AppKit's side of one drag of the application, which its session and the items on its
    /// pasteboard hold.
    pub(super) struct DragSession;

    // SAFETY: `NSObjectProtocol` has no requirements of its own.
    unsafe impl NSObjectProtocol for DragSession {}

    // SAFETY: each method has the signature `NSDraggingSource` declares for its selector.
    unsafe impl NSDraggingSource for DragSession {
        #[unsafe(method(draggingSession:sourceOperationMaskForDraggingContext:))]
        fn operations(
            &self,
            _session: &NSDraggingSession,
            _context: NSDraggingContext,
        ) -> NSDragOperation {
            mask_of(self.drag().allowed)
        }

        /// The session takes the mouse: no view hears the release of the press that began it.
        #[unsafe(method(draggingSession:willBeginAtPoint:))]
        fn begins(&self, _session: &NSDraggingSession, _at: NSPoint) {
            os_entry("draggingSession:willBeginAtPoint:", (), AfterPanic::Answer(|()| ()), || {
                if let Some(view) = self.parts().view.load() {
                    view.press_taken();
                }
            });
        }

        #[unsafe(method(draggingSession:endedAtPoint:operation:))]
        fn ended(&self, _session: &NSDraggingSession, _at: NSPoint, answer: NSDragOperation) {
            os_entry("draggingSession:endedAtPoint:operation:", (), AfterPanic::Answer(|()| ()), || {
                self.parts().running.take();
                self.drag().session_ended(action_of(answer));
            });
        }
    }

    // SAFETY: each method has the signature `NSPasteboardItemDataProvider` declares for its selector.
    unsafe impl NSPasteboardItemDataProvider for DragSession {
        #[unsafe(method(pasteboard:item:provideDataForType:))]
        fn provide(
            &self,
            _pasteboard: Option<&NSPasteboard>,
            item: &NSPasteboardItem,
            name: &NSPasteboardType,
        ) {
            // The source is the owner thread's. AppKit asks there for another application; what is
            // asked on any other thread is left without data.
            if MainThreadMarker::new().is_none() {
                return;
            }
            os_entry("pasteboard:item:provideDataForType:", (), AfterPanic::Answer(|()| ()), || {
                if let Some(data) = self.data_of(&name.to_string()) {
                    item.setData_forType(&data, name);
                }
            });
        }

        /// The pasteboard asks for nothing more: another drag took it, or it has everything.
        #[unsafe(method(pasteboardFinishedWithDataProvider:))]
        fn finished(&self, _pasteboard: &NSPasteboard) {
            if MainThreadMarker::new().is_none() {
                return;
            }
            os_entry("pasteboardFinishedWithDataProvider:", (), AfterPanic::Answer(|()| ()), || {
                self.drag().let_go();
            });
        }
    }
);

impl DragSession {
    fn new(ivars: SessionIvars, main: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(main).set_ivars(NativeOwner::new(ivars, main));
        // SAFETY: `NSObject`'s initializer, sent once to the instance just allocated.
        unsafe { msg_send![super(this), init] }
    }

    fn parts(&self) -> &SessionIvars {
        self.ivars().get(self.mtm())
    }

    pub(super) fn drag(&self) -> &Rc<OwnDrag> {
        &self.parts().drag
    }

    fn data_of(&self, name: &str) -> Option<Retained<NSData>> {
        let drag = self.drag();
        let (_, index) = drag.promised.iter().find(|(kind, _)| kind == name)?;
        // The target's application bounds what it reads.
        let everything = TransferLimits::default().with_max_bytes(u64::MAX);
        Some(match drag.serve(*index, everything).ok()? {
            TransferPayload::Text(text) | TransferPayload::Html(text) => {
                NSData::with_bytes(text.as_bytes())
            }
            TransferPayload::Custom { bytes, .. } => NSData::with_bytes(&bytes),
        })
    }
}

fn mask_of(actions: TransferActions) -> NSDragOperation {
    [
        // With Command held AppKit asks for `Generic` alone, which a target makes a copy of.
        (
            TransferActions::COPY,
            NSDragOperation::Copy.union(NSDragOperation::Generic),
        ),
        (TransferActions::MOVE, NSDragOperation::Move),
        (TransferActions::LINK, NSDragOperation::Link),
    ]
    .into_iter()
    .filter(|(action, _)| actions.contains(*action))
    .fold(NSDragOperation::None, |mask, (_, operation)| {
        mask | operation
    })
}

/// The action a target answered with; `None` where it took nothing.
fn action_of(answer: NSDragOperation) -> Option<TransferActions> {
    if answer.contains(NSDragOperation::Move) {
        Some(TransferActions::MOVE)
    } else if answer.intersects(NSDragOperation::Copy | NSDragOperation::Generic) {
        Some(TransferActions::COPY)
    } else if answer.contains(NSDragOperation::Link) {
        Some(TransferActions::LINK)
    } else {
        None
    }
}

/// Starts the drags of one window.
pub(super) struct WindowDragSource {
    view: Weak<FluiContentView>,
    /// Whether AppKit runs a drag of the loop.
    running: Rc<Cell<bool>>,
}

impl WindowDragSource {
    pub(super) fn new(view: Weak<FluiContentView>, running: Rc<Cell<bool>>) -> Self {
        Self { view, running }
    }
}

impl PlatformDragSource for WindowDragSource {
    fn start_timing(&self) -> OsDragStart {
        crate::input::availability::DESKTOP_DRAG_START
    }

    fn start(&self, request: OsDragRequest) -> Result<(), DragError> {
        // A press the window no longer holds starts nothing: AppKit would drag from its event with
        // no button held.
        let began = self.view.load().and_then(|view| {
            let event = view.press_event(request.press())?;
            Some((view, event))
        });
        let (view, event) = began.ok_or_else(unavailable)?;
        start(&self.running, &view, &event, request)
    }
}

fn unavailable() -> DragError {
    Unsupported::new(UnsupportedReason::Unavailable).into()
}

/// Start AppKit's session of `request` from the press `event` of the window of `view`.
fn start(
    running: &Rc<Cell<bool>>,
    view: &Retained<FluiContentView>,
    event: &NSEvent,
    request: OsDragRequest,
) -> Result<(), DragError> {
    let main = MainThreadMarker::new().ok_or_else(unavailable)?;
    // Of a popup, where the press was on one.
    let over = event.window(main).and_then(|window| window.contentView());
    let Some(over) = over.filter(|_| !running.get()) else {
        return Err(unavailable());
    };
    let OsDragParts {
        terms,
        mut provider,
        on_end,
        image,
        ..
    } = request.into_parts();
    // Read now: AppKit counts files by the items it is given.
    let mut failure = FirstPanic::new();
    let list = terms
        .indexed()
        .find(|(_, one)| one.format == TransferFormat::UriList)
        .and_then(|(index, _)| failure.contain(|| provider(index).ok()).flatten());
    if failure.is_held() {
        contain_owner_callback(|| drop(failure));
        contain_owner_callback(|| tracing::error!("a drag's provider panicked"));
    }
    // Another drag began while the source served its list.
    let Some(running) = Running::take(running) else {
        contain_owner_callback(|| drop((provider, on_end)));
        return Err(unavailable());
    };
    let items = items(&terms, list.as_ref());
    let session = DragSession::new(
        SessionIvars {
            drag: Rc::new(OwnDrag {
                formats: (terms.representations().iter())
                    .map(|one: &RepresentationDescriptor| one.format.clone())
                    .collect(),
                allowed: terms.allowed(),
                provider: RefCell::new(Some(provider)),
                promised: items[0].promised.clone(),
                ending: RefCell::new(Ending::new(terms.allowed(), on_end)),
            }),
            view: Weak::from_retained(view),
            running: RefCell::new(Some(running)),
        },
        main,
    );
    let (frame, picture) = picture(&over, event, image.as_ref());
    let dragged: Vec<_> = items
        .iter()
        .enumerate()
        .map(|(place, one)| {
            let written = NSPasteboardItem::new();
            if place == 0 {
                written.setString_forType(&NSString::new(), &NSPasteboardType::from_str(MARK));
                let types: Vec<_> = (one.promised.iter())
                    .map(|(name, _)| NSPasteboardType::from_str(name))
                    .collect();
                if !types.is_empty() {
                    written.setDataProvider_forTypes(
                        ProtocolObject::from_ref(&*session),
                        &NSArray::from_retained_slice(&types),
                    );
                }
            }
            if let Some((kind, uri)) = &one.uri {
                written
                    .setString_forType(&NSString::from_str(uri), &NSPasteboardType::from_str(kind));
            }
            let writer: Retained<ProtocolObject<dyn NSPasteboardWriting>> =
                ProtocolObject::from_retained(written);
            let item = NSDraggingItem::initWithPasteboardWriter(NSDraggingItem::alloc(), &writer);
            // The first carries the picture of them all.
            let contents = picture.as_deref().filter(|_| place == 0);
            // SAFETY: the contents are an `NSImage` or nothing, as an item takes.
            unsafe { item.setDraggingFrame_contents(frame, contents.map(AsRef::as_ref)) };
            item
        })
        .collect();
    over.beginDraggingSessionWithItems_event_source(
        &NSArray::from_retained_slice(&dragged),
        event,
        ProtocolObject::from_ref(&*session),
    );
    Ok(())
}

/// Where the drag's picture is on `over`, under the press `event` by its hotspot, and the picture.
fn picture(
    over: &NSView,
    event: &NSEvent,
    image: Option<&DragImage>,
) -> (NSRect, Option<Retained<objc2_app_kit::NSImage>>) {
    let at = over.convertPoint_fromView(event.locationInWindow(), None);
    let scale = over
        .window()
        .map_or(1.0, |window| window.backingScaleFactor());
    let made = image.and_then(|image| {
        let size = NSSize::new(
            f64::from(image.width()) / scale,
            f64::from(image.height()) / scale,
        );
        let picture = bitmap::image(
            image.rgba(),
            (image.width(), image.height()),
            size,
            bitmap::Alpha::Premultiplied,
        )
        .inspect_err(|what| tracing::warn!("AppKit made no {what} of a drag's picture"))
        .ok()?;
        let hotspot = (
            f64::from(image.hotspot_x()) / scale,
            f64::from(image.hotspot_y()) / scale,
        );
        Some((size, hotspot, picture))
    });
    let (size, (x, y), picture) = made.map_or(
        (
            NSSize::new(NO_PICTURE, NO_PICTURE),
            (NO_PICTURE / 2.0, NO_PICTURE / 2.0),
            None,
        ),
        |(size, hotspot, picture)| (size, hotspot, Some(picture)),
    );
    let down = if over.isFlipped() { y } else { size.height - y };
    let origin = NSPoint::new(at.x - x, at.y - down);
    (NSRect::new(origin, size), picture)
}
