//! The UIKit side of the drops: what a window's `UIDropInteraction` asks, and the loads of what the
//! window took.

#![expect(
    unsafe_code,
    reason = "the delegate of a `UIDropInteraction` and the block of a load have no safe form"
)]

use std::cell::RefCell;
use std::num::NonZeroU64;
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::time::Instant;

use block2::RcBlock;
use flui_foundation::DataTransferId;
use flui_foundation::geometry::Point;
use flui_foundation::panic::FirstPanic;
use flui_foundation::sync::CrossThreadMutex;
use flui_platform::transfer::data::{
    DragTransport, DropConclusion, DropFeedback, RepresentationIndex, TransferActions,
    TransferError, TransferFormat, TransferLimits, TransferPayload, TransferRequest,
};
use flui_platform::{DragDropEvent, PlatformInput};
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, Message, define_class, msg_send};
use objc2_foundation::{
    NSArray, NSData, NSError, NSObject, NSObjectProtocol, NSProgress, NSString,
};
use objc2_ui_kit::{
    UIDragDropSession, UIDragItem, UIDropInteraction, UIDropInteractionDelegate, UIDropOperation,
    UIDropProposal, UIDropSession, UIInteraction, UIView,
};

use super::drops::{At, Drops, Event};
use super::items::{Arrivals, Part, offered, parts_of, payload};
use crate::drag::reads::{self, After, ReadSource, Reads};
use crate::host::{MAX_OFFERED_TYPES, MAX_TYPE_LEN, TRANSFER_TIMEOUT};
use crate::owner::apple::NativeOwner;
use crate::owner::panic_boundary::{AfterPanic, os_entry};
use crate::owner::window_delivery::WindowDelivery;

/// The items of one drag that are read: a drag of more offers what these hold.
const MAX_ITEMS: usize = 1000;

/// A drag over a window. An iPad runs several at once, each a session, which is kept so that no other
/// takes its address.
#[derive(Clone)]
struct Over {
    window: Weak<WindowDelivery>,
    session: Retained<ProtocolObject<dyn UIDropSession>>,
}

impl PartialEq for Over {
    fn eq(&self, other: &Self) -> bool {
        Weak::ptr_eq(&self.window, &other.window)
            && std::ptr::eq(&raw const *self.session, &raw const *other.session)
    }
}

/// What a drop is read from: its representations as they arrive, and UIKit's loads of them.
struct Dropped {
    arrivals: Arc<Arrivals>,
    loads: RefCell<Vec<Retained<NSProgress>>>,
}

/// The iOS host's drops: the drags over its windows and what was dropped on them.
#[derive(Default)]
pub(crate) struct UIKitDrops {
    drops: RefCell<Drops<Over, Rc<Dropped>>>,
    reads: ArrivalReads,
}

impl std::fmt::Debug for UIKitDrops {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UIKitDrops").finish_non_exhaustive()
    }
}

impl UIKitDrops {
    /// Hand each window what it hears, with no borrow held: a target answers through this transport.
    fn deliver(events: impl IntoIterator<Item = Event<Over>>) {
        let mut failure = FirstPanic::new();
        for (over, event) in events {
            if let Some(window) = over.window.upgrade() {
                // One window that panics on the drag leaving it takes nothing from the next.
                failure.contain(|| {
                    let _result = window.dispatch_input(PlatformInput::DragDrop(event));
                });
            }
        }
        failure.resume();
    }

    fn entered(&self, over: Over, at: At, types: &[Vec<String>]) {
        let formats: Vec<TransferFormat> =
            offered(types).into_iter().map(|one| one.format).collect();
        let events = self.drops.borrow_mut().enter(over, formats, at);
        Self::deliver(events);
    }

    fn updated(&self, over: &Over, at: At) -> UIDropOperation {
        let event = self.drops.borrow_mut().update(over, at);
        Self::deliver(event);
        // UIKit knows no links, and a move is not permitted (`allowed`).
        match self.drops.borrow().answer(over) {
            Some(_) => UIDropOperation::Copy,
            None => UIDropOperation::Cancel,
        }
    }

    fn left(&self, over: &Over) {
        let event = self.drops.borrow_mut().leave(|hover| hover == over);
        Self::deliver(event);
    }

    /// The drop on `over`. UIKit loads only what is asked of it before this returns, and a target may
    /// ask later, so once the target heard of the drop every representation of it begins to load,
    /// unless the target is done with it already.
    fn performed(&self, over: &Over, at: At) {
        let Some(formats) = self.drops.borrow().formats(over) else {
            return;
        };
        // Read once: a target that hears of the drop may run anything.
        let items = over.session.items();
        let parts = parts_of(&formats, &types_of(&items));
        let dropped = Rc::new(Dropped {
            arrivals: Arc::new(Arrivals::new(parts.iter().map(Vec::len))),
            loads: RefCell::default(),
        });
        let performed = self
            .drops
            .borrow_mut()
            .perform(over, at, Rc::clone(&dropped));
        let Some(event) = performed else {
            return;
        };
        let taken = match event.1 {
            DragDropEvent::Dropped { id, .. } => Some(id),
            _ => None,
        };
        let heard = event.0.window.strong_count() > 0;
        let mut failure = FirstPanic::new();
        failure.contain(|| Self::deliver([event]));
        if let Some(id) = taken {
            if heard && !failure.is_held() {
                dropped.load(&parts, &items);
            } else {
                // Its target will not conclude it.
                self.conclude_drop(id, DropConclusion::Failed);
            }
        }
        failure.resume();
    }
}

impl Dropped {
    fn load(&self, parts: &[Vec<Part>], items: &NSArray<UIDragItem>) {
        for (index, parts) in parts.iter().enumerate() {
            for (part, (item, name)) in parts.iter().enumerate() {
                // A load may answer before it returns, and the target may be done by then.
                if self.arrivals.is_closed() {
                    return;
                }
                let arrivals = Arc::clone(&self.arrivals);
                let arrived = RcBlock::new(move |data: *mut NSData, _error: *mut NSError| {
                    os_entry(
                        "loadDataRepresentation",
                        (),
                        AfterPanic::Answer(|()| ()),
                        || {
                            // SAFETY: UIKit lends the block a live `NSData`, or null where the load
                            // failed, for the length of the call.
                            let data = unsafe { data.as_ref() };
                            let bytes = data.map(|data| (data.len() as u64, || copied(data)));
                            arrivals.arrive(index, part, bytes);
                        },
                    );
                });
                let provider = items.objectAtIndex(*item).itemProvider();
                // SAFETY: the block may run on any thread: it captures an `Arc` of `Sync` state and
                // two numbers.
                let load = unsafe {
                    provider.loadDataRepresentationForTypeIdentifier_completionHandler(
                        &NSString::from_str(name),
                        &arrived,
                    )
                };
                self.loads.borrow_mut().push(load);
            }
        }
    }

    /// The target is done: the loads still running stop. A load may answer as it is cancelled, so
    /// no borrow is held.
    fn conclude(&self) {
        self.arrivals.close();
        for load in self.loads.take() {
            load.cancel();
        }
    }
}

/// The host may go with a drop nobody concluded.
impl Drop for Dropped {
    fn drop(&mut self) {
        self.conclude();
    }
}

/// The types each of `items` holds, in the source's order.
fn types_of(items: &NSArray<UIDragItem>) -> Vec<Vec<String>> {
    items
        .iter()
        .take(MAX_ITEMS)
        .map(|item| {
            item.itemProvider()
                .registeredTypeIdentifiers()
                .iter()
                .take(MAX_OFFERED_TYPES)
                // Measured before it is copied: a UTF-16 unit is a byte of the name or more.
                .filter(|name| name.length() <= MAX_TYPE_LEN)
                .map(|name| name.to_string())
                .collect()
        })
        .collect()
}

impl DragTransport for UIKitDrops {
    fn request(
        &self,
        id: DataTransferId,
        representation: RepresentationIndex,
        limits: TransferLimits,
    ) -> TransferRequest {
        let now = Instant::now();
        let read = match self.drops.borrow().source(id, representation) {
            Ok((dropped, format)) => ArrivalRead {
                arrivals: Arc::clone(&dropped.arrivals),
                index: usize::from(representation.0),
                format: format.clone(),
                limits,
                deadline: now + TRANSFER_TIMEOUT,
            },
            Err(error) => return TransferRequest::ready(Err(error)),
        };
        read.arrivals.ask(read.index, limits);
        let mut after = After::default();
        let request = (self.reads.0.lock()).ask(id, read, now, &mut after);
        reads::run(&self.reads, after);
        request
    }

    fn update_drop_feedback(&self, id: DataTransferId, feedback: DropFeedback) {
        self.drops.borrow_mut().update_feedback(id, feedback);
    }

    /// UIKit tells the source nothing of what became of a copy.
    fn conclude_drop(&self, id: DataTransferId, _conclusion: DropConclusion) {
        let dropped = self.drops.borrow_mut().conclude(id);
        if let Some(dropped) = dropped {
            dropped.conclude();
        }
        let mut after = After::default();
        self.reads.0.lock().retire(id, &mut after);
        reads::run(&self.reads, after);
    }
}

/// A read of one representation of a drop.
struct ArrivalRead {
    arrivals: Arc<Arrivals>,
    index: usize,
    format: TransferFormat,
    limits: TransferLimits,
    /// From the request, which may have waited for a turn.
    deadline: Instant,
}

/// The reads of the drops, each on a thread of its own that waits for UIKit's load.
#[derive(Clone, Default)]
struct ArrivalReads(Arc<CrossThreadMutex<Reads<ArrivalRead>>>);

impl ReadSource for ArrivalReads {
    type Held = Reads<ArrivalRead>;

    fn held(&self) -> &CrossThreadMutex<Reads<ArrivalRead>> {
        &self.0
    }

    fn read(&self, _: NonZeroU64, read: ArrivalRead) -> Result<TransferPayload, TransferError> {
        let parts = read.arrivals.wait(read.index, read.limits, read.deadline)?;
        payload(&read.format, &parts, read.limits)
    }

    /// A read waits for its load no longer than its deadline, and a concluded drop ends the wait.
    fn cancel(&self, _: NonZeroU64) {}
}

fn proposal(main: MainThreadMarker, operation: UIDropOperation) -> Retained<UIDropProposal> {
    UIDropProposal::initWithDropOperation(main.alloc(), operation)
}

struct DelegateIvars {
    window: Weak<WindowDelivery>,
    drops: Rc<UIKitDrops>,
}

define_class!(
    // SAFETY: `NSObject` may be subclassed; UIKit may let go of it on any thread, from which
    // `NativeOwner` hands the ivars to the main one.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "FluiDropDelegate"]
    #[ivars = NativeOwner<DelegateIvars>]
    /// What a window's `UIDropInteraction` asks.
    struct DropDelegate;

    // SAFETY: `NSObjectProtocol` has no requirements of its own.
    unsafe impl NSObjectProtocol for DropDelegate {}

    // SAFETY: each method has the signature `UIDropInteractionDelegate` declares for its selector.
    unsafe impl UIDropInteractionDelegate for DropDelegate {
        #[unsafe(method(dropInteraction:canHandleSession:))]
        fn can_handle(
            &self,
            _interaction: &UIDropInteraction,
            session: &ProtocolObject<dyn UIDropSession>,
        ) -> bool {
            os_entry("dropInteraction:canHandleSession:", (), AfterPanic::Answer(|()| false), || {
                !offered(&types_of(&session.items())).is_empty()
            })
        }

        #[unsafe(method(dropInteraction:sessionDidEnter:))]
        fn entered(
            &self,
            interaction: &UIDropInteraction,
            session: &ProtocolObject<dyn UIDropSession>,
        ) {
            os_entry("dropInteraction:sessionDidEnter:", (), AfterPanic::Answer(|()| ()), || {
                let (over, drops) = self.parts(session);
                drops.entered(over, at(interaction, session), &types_of(&session.items()));
            });
        }

        #[unsafe(method_id(dropInteraction:sessionDidUpdate:))]
        fn updated(
            &self,
            interaction: &UIDropInteraction,
            session: &ProtocolObject<dyn UIDropSession>,
        ) -> Retained<UIDropProposal> {
            os_entry(
                "dropInteraction:sessionDidUpdate:",
                self.mtm(),
                AfterPanic::Answer(|main| proposal(main, UIDropOperation::Cancel)),
                || {
                    let (over, drops) = self.parts(session);
                    proposal(self.mtm(), drops.updated(&over, at(interaction, session)))
                },
            )
        }

        #[unsafe(method(dropInteraction:sessionDidExit:))]
        fn exited(
            &self,
            _interaction: &UIDropInteraction,
            session: &ProtocolObject<dyn UIDropSession>,
        ) {
            os_entry("dropInteraction:sessionDidExit:", (), AfterPanic::Answer(|()| ()), || {
                let (over, drops) = self.parts(session);
                drops.left(&over);
            });
        }

        /// A drag that ends over the window without a drop, which never left it.
        #[unsafe(method(dropInteraction:sessionDidEnd:))]
        fn ended(
            &self,
            _interaction: &UIDropInteraction,
            session: &ProtocolObject<dyn UIDropSession>,
        ) {
            os_entry("dropInteraction:sessionDidEnd:", (), AfterPanic::Answer(|()| ()), || {
                let (over, drops) = self.parts(session);
                drops.left(&over);
            });
        }

        #[unsafe(method(dropInteraction:performDrop:))]
        fn performed(
            &self,
            interaction: &UIDropInteraction,
            session: &ProtocolObject<dyn UIDropSession>,
        ) {
            os_entry("dropInteraction:performDrop:", (), AfterPanic::Answer(|()| ()), || {
                let (over, drops) = self.parts(session);
                drops.performed(&over, at(interaction, session));
            });
        }
    }
);

impl DropDelegate {
    fn new(ivars: DelegateIvars, main: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(main).set_ivars(NativeOwner::new(ivars, main));
        // SAFETY: `NSObject`'s initializer, sent once to the instance just allocated.
        unsafe { msg_send![super(this), init] }
    }

    /// Owned, since a window may close as it hears of the drag and let go of its delegate.
    fn parts(&self, session: &ProtocolObject<dyn UIDropSession>) -> (Over, Rc<UIKitDrops>) {
        let DelegateIvars { window, drops } = self.ivars().get(self.mtm());
        let over = Over {
            window: Weak::clone(window),
            session: session.retain(),
        };
        (over, Rc::clone(drops))
    }
}

/// The bytes of `data`, copied once.
fn copied(data: &NSData) -> Arc<[u8]> {
    // SAFETY: a load answers with data of its own, which nobody changes while the block runs.
    Arc::from(unsafe { data.as_bytes_unchecked() })
}

/// Where `session` is on the view of `interaction`. A copy alone is permitted: the source of a move
/// deletes its original, which the target may not get (ADR-0312 §4), and UIKit knows no links.
fn at(interaction: &UIDropInteraction, session: &ProtocolObject<dyn UIDropSession>) -> At {
    let position = interaction.view().map_or(Point::new(0.0, 0.0), |view| {
        let at = session.locationInView(&view);
        Point::new(at.x, at.y)
    });
    At {
        position,
        allowed: TransferActions::COPY,
    }
}

/// The drops of one window's view: the interaction installed on it, which holds its delegate weakly.
pub(crate) struct DropTarget {
    _delegate: Retained<DropDelegate>,
}

impl DropTarget {
    /// Let `view` take drops, which `delivery` hears of.
    pub(crate) fn install(
        view: &UIView,
        delivery: &Rc<WindowDelivery>,
        drops: &Rc<UIKitDrops>,
        main: MainThreadMarker,
    ) -> Self {
        let delegate = DropDelegate::new(
            DelegateIvars {
                window: Rc::downgrade(delivery),
                drops: Rc::clone(drops),
            },
            main,
        );
        let interaction =
            UIDropInteraction::initWithDelegate(main.alloc(), ProtocolObject::from_ref(&*delegate));
        view.addInteraction(ProtocolObject::from_ref(&*interaction));
        Self {
            _delegate: delegate,
        }
    }
}
