//! A drag that leaves a window: the delegate of its `UIDragInteraction`, which UIKit asks for the
//! items of a press it lifts, and what serves their data (ADR-0586 §4).

use std::cell::{Cell, RefCell};
use std::ptr::NonNull;
use std::rc::{Rc, Weak};

use block2::{DynBlock, RcBlock};
use flui_foundation::PressId;
use flui_foundation::geometry::Rect;
use flui_platform::transfer::TransferActions;
use flui_platform::transfer::drag::{
    DragError, OsDragParts, OsDragRequest, OsDragStart, PlatformDragSource,
};
use flui_platform::{Unsupported, UnsupportedReason};
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{
    AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, Message, define_class, msg_send, sel,
};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::{
    NSArray, NSData, NSError, NSItemProvider, NSItemProviderErrorCode, NSItemProviderErrorDomain,
    NSItemProviderRepresentationVisibility, NSObject, NSObjectNSThreadPerformAdditions,
    NSObjectProtocol, NSProgress, NSString, NSURL,
};
use objc2_ui_kit::{
    UIDragAnimating, UIDragDropSession, UIDragInteraction, UIDragInteractionDelegate, UIDragItem,
    UIDragPreviewParameters, UIDragPreviewTarget, UIDragSession, UIDropOperation, UIEdgeInsets,
    UIInteraction, UITargetedDragPreview, UIView, UIViewAnimatingPosition,
};

use super::super::lifts::{Lift, Lifts};
use super::super::session::{Item, OwnDrag, bytes_of, items_from};
use crate::owner::apple::NativeOwner;
use crate::owner::panic_boundary::{AfterPanic, os_entry};
use crate::owner::window_delivery::WindowDelivery;

/// How the source of a window finds the press at a point of its view.
type PressAt = Box<dyn Fn((f64, f64)) -> Option<PressId>>;

/// What asks for a representation is answered with: its bytes, or an error.
type Answer = dyn Fn(*mut NSData, *mut NSError);

/// A session of UIKit's, kept so that no other takes its address.
struct Session(Retained<ProtocolObject<dyn UIDragSession>>);

impl Session {
    fn of(session: &ProtocolObject<dyn UIDragSession>) -> Self {
        Self(session.retain())
    }
}

impl PartialEq for Session {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(&raw const *self.0, &raw const *other.0)
    }
}

/// The answer owed to whoever asks for a representation, given once: where it is let go unanswered,
/// the asker hears that there is nothing.
struct PendingReply(Cell<Option<RcBlock<Answer>>>);

impl PendingReply {
    fn answer(&self, data: &NSData) {
        if let Some(completion) = self.0.take() {
            completion.call((std::ptr::from_ref(data).cast_mut(), std::ptr::null_mut()));
        }
    }
}

impl Drop for PendingReply {
    fn drop(&mut self) {
        if let Some(completion) = self.0.take() {
            // SAFETY: the domain is Foundation's constant, and there is no user info.
            let error = unsafe {
                NSError::errorWithDomain_code_userInfo(
                    NSItemProviderErrorDomain,
                    NSItemProviderErrorCode::ItemUnavailableError.0,
                    None,
                )
            };
            completion.call((std::ptr::null_mut(), std::ptr::from_ref(&*error).cast_mut()));
        }
    }
}

struct AskIvars {
    /// The type asked for.
    name: String,
    pending_reply: PendingReply,
}

define_class!(
    // SAFETY: `NSObject` may be subclassed, and its ivars may be let go of on any thread: a
    // completion is a block that UIKit lets any thread call and release.
    #[unsafe(super(NSObject))]
    #[name = "FluiDragAsk"]
    #[ivars = AskIvars]
    /// One representation asked for, on its way to the main thread.
    struct Ask;
);

impl Ask {
    fn new(name: &str, completion: &DynBlock<Answer>) -> Retained<Self> {
        let this = Self::alloc().set_ivars(AskIvars {
            name: name.to_owned(),
            pending_reply: PendingReply(Cell::new(Some(completion.copy()))),
        });
        // SAFETY: `NSObject`'s initializer, sent once to the instance just allocated.
        unsafe { msg_send![super(this), init] }
    }
}

define_class!(
    // SAFETY: `NSObject` may be subclassed; an item provider may let go of it on any thread, from
    // which `NativeOwner` hands the drag to the main one.
    #[unsafe(super(NSObject))]
    #[name = "FluiDragServer"]
    #[ivars = NativeOwner<Rc<OwnDrag>>]
    /// What serves the data of one drag: its items hold it, and its session names it, by which a window
    /// of the application knows the drag as its own.
    pub(super) struct DragServer;

    impl DragServer {
        #[unsafe(method(answer:))]
        fn answer(&self, ask: &Ask) {
            os_entry("the data of a drag", (), AfterPanic::Answer(|()| ()), || {
                let AskIvars { name, pending_reply } = ask.ivars();
                let drag = MainThreadMarker::new().map(|main| self.drag(main));
                if let Some(payload) = drag.and_then(|drag| drag.serve_type(name)) {
                    pending_reply.answer(&NSData::with_bytes(&bytes_of(&payload)));
                }
            });
        }
    }
);

impl DragServer {
    fn new(drag: Rc<OwnDrag>, main: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc().set_ivars(NativeOwner::new(drag, main));
        // SAFETY: `NSObject`'s initializer, sent once to the instance just allocated.
        unsafe { msg_send![super(this), init] }
    }

    fn drag(&self, main: MainThreadMarker) -> &Rc<OwnDrag> {
        self.ivars().get(main)
    }

    /// The drag of the application `session` is; `None` for one of another application.
    pub(super) fn drag_of(session: &ProtocolObject<dyn UIDragSession>) -> Option<Rc<OwnDrag>> {
        let server = session.localContext()?.downcast::<Self>().ok()?;
        Some(Rc::clone(server.drag(MainThreadMarker::new()?)))
    }

    /// Let `provider` ask this for the type `name`.
    fn promise(this: &Retained<Self>, provider: &NSItemProvider, name: &str) {
        let (server, kind) = (Retained::clone(this), name.to_owned());
        let load = RcBlock::new(
            move |completion: NonNull<DynBlock<Answer>>| -> *mut NSProgress {
                os_entry(
                    "the load of a drag's representation",
                    (),
                    AfterPanic::Answer(|()| std::ptr::null_mut()),
                    || {
                        // SAFETY: the provider lends the block a live completion for the length of the call.
                        let ask = Ask::new(&kind, unsafe { completion.as_ref() });
                        // The source is the owner thread's, and a load may be asked for on any.
                        // SAFETY: the server declares `answer:`, which takes an `Ask`.
                        unsafe {
                            server.performSelectorOnMainThread_withObject_waitUntilDone(
                                sel!(answer:),
                                Some(&*ask),
                                false,
                            );
                        }
                        std::ptr::null_mut()
                    },
                )
            },
        );
        // SAFETY: the block may run on any thread: it reads its own name, and only messages the
        // server, which answers on the main thread.
        unsafe {
            provider.registerDataRepresentationForTypeIdentifier_visibility_loadHandler(
                &NSString::from_str(name),
                NSItemProviderRepresentationVisibility::All,
                &load,
            );
        }
    }
}

/// The provider of the file or link `item` is, empty where it is neither.
fn provider_of(item: &Item) -> Retained<NSItemProvider> {
    let url = (item.uri.as_ref())
        .and_then(|(kind, uri)| Some((*kind, NSURL::URLWithString(&NSString::from_str(uri))?)));
    let made = url.and_then(|(kind, url)| {
        if kind == "public.file-url" {
            // Another application reads the contents: a path names nothing outside this one's
            // sandbox.
            // SAFETY: the item copies the URL and registers a representation that reads the file later, on
            // a thread of its own; it borrows nothing of this call.
            unsafe { NSItemProvider::initWithContentsOfURL(NSItemProvider::alloc(), Some(&url)) }
        } else {
            let url = ProtocolObject::from_ref(&*url);
            Some(NSItemProvider::initWithObject(NSItemProvider::alloc(), url))
        }
    });
    made.unwrap_or_else(|| NSItemProvider::init(NSItemProvider::alloc()))
}

/// What a window's delegate keeps. Shared, since a window may close as it is asked for the items, and
/// let go of its delegate.
struct Source {
    window: Weak<WindowDelivery>,
    press_at: PressAt,
    lifts: RefCell<Lifts<Session>>,
    /// The first item of the last lift and its picture, until UIKit asks for it.
    picture: RefCell<Option<(Retained<UIDragItem>, Retained<UITargetedDragPreview>)>>,
}

impl Source {
    /// The items of the press of `session` on `view`; none leaves the press to the view.
    fn lift(
        &self,
        view: &UIView,
        session: &ProtocolObject<dyn UIDragSession>,
        main: MainThreadMarker,
    ) -> Vec<Retained<UIDragItem>> {
        let over = self.lifts.borrow_mut().asked(&Session::of(session));
        if !over.is_empty() {
            self.forget_picture();
        }
        for lift in over {
            lift.drag.abandon();
        }
        let at = session.locationInView(view);
        let request =
            (self.press_at)((at.x, at.y)).and_then(|press| self.window.upgrade()?.lift(press));
        let Some(request) = request else {
            return Vec::new();
        };
        let press = request.press();
        // Before the application runs again, which may draw the drag.
        let picture = request
            .bounds()
            .and_then(|bounds| picture_of(view, bounds, main));
        let OsDragParts {
            terms,
            mut provider,
            on_end,
            on_begin,
            ..
        } = request.into_parts();
        let mut items = items_from(&terms, &mut provider);
        let promised = std::mem::take(&mut items[0].promised);
        let drag = Rc::new(OwnDrag::new(&terms, promised, provider, on_end));
        // The window may have closed, or left its scene, as the source ran.
        if view.window().is_none() {
            drag.abandon();
            return Vec::new();
        }
        let server = DragServer::new(Rc::clone(&drag), main);
        let dragged: Vec<_> = items
            .iter()
            .enumerate()
            .map(|(place, item)| {
                let provider = provider_of(item);
                if place == 0 {
                    for name in drag.promised() {
                        DragServer::promise(&server, &provider, name);
                    }
                }
                UIDragItem::initWithItemProvider(main.alloc(), &provider)
            })
            .collect();
        // SAFETY: the context is an object, which `DragServer::drag_of` reads by its class.
        unsafe { session.setLocalContext(Some(&***server)) };
        self.picture
            .replace(picture.map(|picture| (dragged[0].clone(), picture)));
        (self.lifts.borrow_mut()).lifted(Session::of(session), press, drag, on_begin);
        dragged
    }

    fn on_session_started(&self, session: &ProtocolObject<dyn UIDragSession>) {
        let hook = self
            .lifts
            .borrow_mut()
            .on_session_started(&Session::of(session));
        if let Some(hook) = hook {
            hook();
        }
    }

    fn returned(&self, session: &Session) {
        let lift = self.lifts.borrow_mut().returned(session);
        self.over(lift);
    }

    fn released(&self, press: PressId) {
        let lift = self.lifts.borrow_mut().released(press);
        self.over(lift);
    }

    /// `lift` ended before it was a drag.
    fn over(&self, lift: Option<Lift<Session>>) {
        if let Some(lift) = lift {
            self.forget_picture();
            lift.drag.abandon();
        }
    }

    fn ended(&self, session: &ProtocolObject<dyn UIDragSession>, answer: UIDropOperation) {
        self.forget_picture();
        let lift = self.lifts.borrow_mut().ended(&Session::of(session));
        if let Some(lift) = lift {
            lift.drag.session_ended(action_of(answer));
        }
    }

    /// UIKit does not always ask for it, and its item holds the data of its drag.
    fn forget_picture(&self) {
        let picture = self.picture.take();
        drop(picture);
    }

    fn retire(&self) {
        self.forget_picture();
        let lifts = self.lifts.borrow_mut().retire();
        for lift in lifts {
            lift.drag.abandon();
        }
    }
}

/// The action the target of another application answered with; `None` where it took nothing. A move there
/// is told as a copy: UIKit says so before the target has the data, and a source deletes the original of a
/// move (ADR-0312 §4). A target of this application tells of its own.
fn action_of(answer: UIDropOperation) -> Option<TransferActions> {
    match answer {
        UIDropOperation::Copy | UIDropOperation::Move => Some(TransferActions::COPY),
        _ => None,
    }
}

/// What `view` shows within `bounds` now, lifted from its place.
fn picture_of(
    view: &UIView,
    bounds: Rect,
    main: MainThreadMarker,
) -> Option<Retained<UITargetedDragPreview>> {
    let (left, top) = (bounds.left(), bounds.top());
    let (width, height) = (bounds.width(), bounds.height());
    // A container out of its window, as after the application closed it, is refused by an exception.
    let sized = width > 0.0 && height > 0.0 && width.is_finite() && height.is_finite();
    if !sized || !bounds.is_finite() || view.window().is_none() {
        return None;
    }
    let frame = CGRect::new(CGPoint::new(left, top), CGSize::new(width, height));
    let whole = UIEdgeInsets {
        top: 0.0,
        left: 0.0,
        bottom: 0.0,
        right: 0.0,
    };
    let shown =
        view.resizableSnapshotViewFromRect_afterScreenUpdates_withCapInsets(frame, false, whole)?;
    let center = CGPoint::new(left + width / 2.0, top + height / 2.0);
    let target = UIDragPreviewTarget::initWithContainer_center(main.alloc(), view, center);
    Some(UITargetedDragPreview::initWithView_parameters_target(
        main.alloc(),
        &shown,
        &UIDragPreviewParameters::new(main),
        &target,
    ))
}

define_class!(
    // SAFETY: `NSObject` may be subclassed; UIKit may let go of it on any thread, from which
    // `NativeOwner` hands the ivars to the main one.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "FluiDragDelegate"]
    #[ivars = NativeOwner<Rc<Source>>]
    /// What a window's `UIDragInteraction` asks.
    struct DragDelegate;

    // SAFETY: `NSObjectProtocol` has no requirements of its own.
    unsafe impl NSObjectProtocol for DragDelegate {}

    // SAFETY: each method has the signature `UIDragInteractionDelegate` declares for its selector.
    unsafe impl UIDragInteractionDelegate for DragDelegate {
        #[unsafe(method_id(dragInteraction:itemsForBeginningSession:))]
        fn items(
            &self,
            interaction: &UIDragInteraction,
            session: &ProtocolObject<dyn UIDragSession>,
        ) -> Retained<NSArray<UIDragItem>> {
            os_entry(
                "dragInteraction:itemsForBeginningSession:",
                (),
                AfterPanic::Answer(|()| NSArray::new()),
                || {
                    let (source, main) = (self.source(), self.mtm());
                    let items = interaction
                        .view()
                        .map_or_else(Vec::new, |view| source.lift(&view, session, main));
                    NSArray::from_retained_slice(&items)
                },
            )
        }

        #[unsafe(method_id(dragInteraction:previewForLiftingItem:session:))]
        fn preview(
            &self,
            _interaction: &UIDragInteraction,
            item: &UIDragItem,
            _session: &ProtocolObject<dyn UIDragSession>,
        ) -> Option<Retained<UITargetedDragPreview>> {
            os_entry(
                "dragInteraction:previewForLiftingItem:session:",
                (),
                AfterPanic::Answer(|()| None),
                || {
                    let source = self.source();
                    let picture = (source.picture.borrow_mut())
                        .take_if(|(first, _)| std::ptr::eq(&raw const **first, item));
                    picture.map(|(_, picture)| picture)
                },
            )
        }

        #[unsafe(method(dragInteraction:willAnimateLiftWithAnimator:session:))]
        fn animates_lift(
            &self,
            _interaction: &UIDragInteraction,
            animator: &ProtocolObject<dyn UIDragAnimating>,
            session: &ProtocolObject<dyn UIDragSession>,
        ) {
            os_entry(
                "dragInteraction:willAnimateLiftWithAnimator:session:",
                (),
                AfterPanic::Answer(|()| ()),
                || {
                    let (source, session) = (self.source(), Session::of(session));
                    let done = RcBlock::new(move |at: UIViewAnimatingPosition| {
                        os_entry("the lift of a drag", (), AfterPanic::Answer(|()| ()), || {
                            if at == UIViewAnimatingPosition::Start {
                                source.returned(&session);
                            }
                        });
                    });
                    animator.addCompletion(&done);
                },
            );
        }

        #[unsafe(method(dragInteraction:sessionWillBegin:))]
        fn begins(
            &self,
            _interaction: &UIDragInteraction,
            session: &ProtocolObject<dyn UIDragSession>,
        ) {
            os_entry("dragInteraction:sessionWillBegin:", (), AfterPanic::Answer(|()| ()), || {
                self.source().on_session_started(session);
            });
        }

        #[unsafe(method(dragInteraction:sessionAllowsMoveOperation:))]
        fn allows_move(
            &self,
            _interaction: &UIDragInteraction,
            session: &ProtocolObject<dyn UIDragSession>,
        ) -> bool {
            os_entry(
                "dragInteraction:sessionAllowsMoveOperation:",
                (),
                AfterPanic::Answer(|()| false),
                || {
                    DragServer::drag_of(session)
                        .is_some_and(|drag| drag.allowed.contains(TransferActions::MOVE))
                },
            )
        }

        #[unsafe(method(dragInteraction:sessionIsRestrictedToDraggingApplication:))]
        fn stays(
            &self,
            _interaction: &UIDragInteraction,
            session: &ProtocolObject<dyn UIDragSession>,
        ) -> bool {
            os_entry(
                "dragInteraction:sessionIsRestrictedToDraggingApplication:",
                (),
                AfterPanic::Answer(|()| true),
                || DragServer::drag_of(session).is_none_or(|drag| drag.is_of_the_application()),
            )
        }

        #[unsafe(method(dragInteraction:session:didEndWithOperation:))]
        fn ended(
            &self,
            _interaction: &UIDragInteraction,
            session: &ProtocolObject<dyn UIDragSession>,
            answer: UIDropOperation,
        ) {
            os_entry(
                "dragInteraction:session:didEndWithOperation:",
                (),
                AfterPanic::Answer(|()| ()),
                || self.source().ended(session, answer),
            );
        }
    }
);

impl DragDelegate {
    fn new(source: Rc<Source>, main: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(main).set_ivars(NativeOwner::new(source, main));
        // SAFETY: `NSObject`'s initializer, sent once to the instance just allocated.
        unsafe { msg_send![super(this), init] }
    }

    fn source(&self) -> Rc<Source> {
        Rc::clone(self.ivars().get(self.mtm()))
    }
}

/// The drags out of one window's view: the interaction installed on it, which holds its delegate
/// weakly.
pub(crate) struct DragOut {
    _delegate: Retained<DragDelegate>,
    source: Rc<Source>,
}

impl DragOut {
    /// Let UIKit lift what is dragged out of `view`, which `delivery` answers for the press
    /// `press_at` finds at a point of the view.
    pub(crate) fn install(
        view: &UIView,
        delivery: &Rc<WindowDelivery>,
        press_at: impl Fn((f64, f64)) -> Option<PressId> + 'static,
        main: MainThreadMarker,
    ) -> Self {
        let source = Rc::new(Source {
            window: Rc::downgrade(delivery),
            press_at: Box::new(press_at),
            lifts: RefCell::default(),
            picture: RefCell::default(),
        });
        let delegate = DragDelegate::new(Rc::clone(&source), main);
        let interaction =
            UIDragInteraction::initWithDelegate(main.alloc(), ProtocolObject::from_ref(&*delegate));
        // On an iPhone it is off unless it is asked for.
        interaction.setEnabled(true);
        view.addInteraction(ProtocolObject::from_ref(&*interaction));
        Self {
            _delegate: delegate,
            source,
        }
    }

    /// What the view tells of each press whose finger came up, which ends a lift that never began: UIKit
    /// does not document that such a lift always returns.
    pub(crate) fn release_hook(&self) -> impl Fn(PressId) + 'static {
        let source = Rc::downgrade(&self.source);
        move |press| {
            if let Some(source) = source.upgrade() {
                source.released(press);
            }
        }
    }

    /// The window leaves its scene: every drag of it ends.
    pub(crate) fn retire(&self) {
        self.source.retire();
    }
}

impl Drop for DragOut {
    fn drop(&mut self) {
        self.source.retire();
    }
}

/// The source of a window whose drags leave as UIKit lifts them and at no other time.
pub(crate) struct LiftedDragSource;

impl PlatformDragSource for LiftedDragSource {
    fn start_timing(&self) -> OsDragStart {
        crate::input::availability::IOS_DRAG_START
    }

    fn start(&self, _request: OsDragRequest) -> Result<(), DragError> {
        Err(Unsupported::new(UnsupportedReason::Unavailable).into())
    }
}
