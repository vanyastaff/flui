//! The Android host's loop.
//!
//! Native Android loop using the `android-activity` crate for NativeActivity
//! integration. It polls the Activity's events on the owner thread and drives
//! window management, event handling, and lifecycle support via
//! ANativeWindow + Vulkan.
//!
//! # Architecture
//!
//! ```text
//! android_main(AndroidApp)
//!   -> flui_native::android_platform(app)
//!   -> Platform::run()  [poll_events loop]
//!     -> MainEvent::Start / Stop     -> visibility: the execution state and the
//!                                       frame, input and surface gate
//!     -> MainEvent::Resume / Pause   -> foreground: the window's focus
//!     -> MainEvent::Gained/LostFocus -> focus, nothing else
//!     -> MainEvent::InitWindow       -> on_ready(), create surface
//!     -> MainEvent::TerminateWindow  -> surface released
//!     -> MainEvent::LowMemory        -> memory pressure `Critical`
//!     -> FluiHost's queue (onTrimMemory) -> memory pressure from the level
//!     -> MainEvent::Stop/SaveState   -> session end notice (once per start-to-stop cycle)
//!     -> MainEvent::Destroy          -> break loop
//!     -> the choreographer's frame  -> dispatch_frame() (ADR-0269), or the turn's input
//!        while none is posted   -> dispatch_frame() now (ADR-0426)
//!   -> loop exit                     -> window released, callbacks cleared, quit hook
//! ```
//!
//! # Surface Lifecycle
//!
//! The native window (ANativeWindow) is valid between `InitWindow` and
//! `TerminateWindow`, and nowhere else: `AppCmd::InitWindow` is applied before
//! its callback runs, `AppCmd::TermWindow` is applied after its callback
//! returns, and neither `MainEvent::Pause` nor `MainEvent::Stop` touches the
//! window at all. A wgpu surface built from a handle into that window
//! therefore has to be gone before the handle is, which is what the `false`
//! edge of [`WindowHandler::surface_changed`] asks the presentation to do.
//!
//! Both ends of the pair carry the signal: `Stop` and `TerminateWindow` emit
//! `false`, `Start` and `InitWindow` emit `true`. `Stop` alone would be the
//! wrong place to stop, because the handle it would protect outlives it;
//! `TerminateWindow` is the event that actually ends the handle's life, so
//! dropping the surface inside that callback is the first moment the
//! surface's lifetime has a defined end at all. Emitting on `Stop` as well
//! moves the drop off it in the ordinary cycle, where the release is then an
//! idempotent no-op at `TerminateWindow`. `Pause` keeps the surface: a paused
//! Activity that stays on screen keeps drawing (ADR-0366).
//!
//! The initial `on_ready` waits for the first `InitWindow`, not the first
//! `Start`: `native_window()` is `None` until then, so a bootstrap that
//! needs a window has nothing to build a surface from before it.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
    },
};

use android_activity::{AndroidApp, InputStatus, MainEvent, PollEvent};
use flui_platform::{MemoryPressureLevel, SessionEndPhase, SystemNotice};

use crate::host;
use crate::owner::android::captures::CaptureExclusion;
use crate::owner::android::{
    ActivityInput, ActivityPreferences, ActivityWindowId, ActivityWindowIds, AndroidHost,
    HostDisplays,
};
use crate::owner::android::{java_host, java_view};
use crate::window::activity_screen::ActivityScreen;

use crate::{
    error::BootstrapError,
    error::PlatformError,
    owner::DirectOwnerHooks,
    owner::OwnerHooks,
    owner::OwnerPlatform,
    owner::android::activity_callbacks::ActivityCallbacks,
    owner::android::activity_callbacks::ActivityEvent,
    owner::android::activity_callbacks::ActivitySignal,
    owner::android::activity_callbacks::ActivityStanding,
    owner::android::activity_callbacks::ActivityTarget,
    owner::android::activity_callbacks::InputDelivery,
    owner::android::activity_callbacks::Reaction,
    owner::android::frame_clock::{FrameClock, FrameStamp},
    owner::android::ndk::{FrameCallbacks, SymbolSource},
    owner::android::poll::LoopReads,
    owner::android::poll::LoopTurn,
    owner::android::poll::PreferenceNotice,
    owner::android::poll::poll_timeout,
    owner::app_delivery::AppDelivery,
    owner::notices::{LifecycleHooks, NoticeChannel},
    owner::redraw_poll::RedrawPoll,
    owner::signal::OwnerSignal,
    owner::wake_deadline::{FrameCount, WakeDeadline},
    platform::AppHandler,
    platform::Platform,
    version::gate::android::AndroidApi,
    version::gate::android::StylusHandwriting,
};

/// The Activity's lifecycle as its callbacks reported it, shared by the
/// platform's event loop and the window it opened.
///
/// Three independent facts (see `lifecycle::android`): the Activity is on
/// screen (`onStart` to `onStop`), it is in the foreground (`onResume` to
/// `onPause`), and its window has input focus. None implies another: a dialog
/// takes focus from a running, visible Activity. All three are false until
/// their first callback, and are held in one byte, so the window never reads
/// half of a change.
#[derive(Debug, Default)]
pub(crate) struct ActivityFlags {
    standing: AtomicU8,
}

impl ActivityFlags {
    /// The facts as last recorded.
    pub(crate) fn standing(&self) -> ActivityStanding {
        ActivityStanding::from_bits(self.standing.load(Ordering::SeqCst))
    }

    /// Record the fact `signal` reports. The loop's thread is the only one
    /// that writes, so reading and storing apart loses no other write.
    fn record(&self, signal: ActivitySignal) {
        self.standing
            .store(self.standing().with(signal).to_bits(), Ordering::SeqCst);
    }

    /// The loop ends: nothing it delivers runs any more.
    fn retire(&self) {
        self.standing
            .store(ActivityStanding::RETIRED.to_bits(), Ordering::SeqCst);
    }
}

/// One window of the Activity as its window-level positions are made for it
/// (`host::Window::Ref`): the Activity it shows, `FluiView`, the device's API
/// level, the owner thread that runs it and the signal that wakes it, and its
/// identity. Public where it is defined, as the host's table names it, and
/// nameable only inside the crate.
#[derive(Clone)]
pub struct ActivityRef {
    /// The window's identity.
    pub(crate) id: ActivityWindowId,
    /// The Activity the window shows.
    pub(crate) app: AndroidApp,
    /// `FluiView`: the input method's editor, the drop target and the drag
    /// source (ADR-0348).
    pub(crate) view: Arc<java_view::JavaView>,
    /// The device's API level.
    pub(crate) api: AndroidApi,
    /// The owner thread, the only one a window-level object acts on.
    pub(crate) owner: std::thread::ThreadId,
    /// Wakes the owner.
    pub(crate) signal: std::sync::Weak<OwnerSignal>,
    /// The owner's turn slot, where window wakes register.
    pub(crate) turn: Rc<crate::owner::signal::OwnerTurnSlot>,
    /// What the Activity's windows asked of the flag that keeps them out of
    /// captures.
    pub(crate) captures: Arc<CaptureExclusion>,
    /// What the Activity's windows ask of its screen: the system bars and the
    /// orientation.
    pub(crate) screen: Arc<ActivityScreen>,
}

impl std::fmt::Debug for ActivityRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ActivityRef")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

/// The Activity's window as the looper drives it: the window feature's, which
/// the loop holds without naming it (ADR-0151 §10). The looper hands it what
/// the Activity reports — a native window that comes or goes, a resize, a
/// configuration change, the Java view's events — and asks it for a frame.
pub(crate) trait ActivityWindow: crate::host_window::HostWindow {
    /// The window's identity, which what features keep of it is keyed by.
    fn activity_id(&self) -> ActivityWindowId;

    /// The window's text facet, type-erased so `owner` names no feature module
    /// (ADR-0151 §10).
    fn window_text(&self) -> &dyn std::any::Any;

    /// Publishes the window's state if the Activity's changed it.
    fn publish_state(&self);

    /// The ratio of device to logical pixels the window's display has, read
    /// now: the input translation and the Java view take it.
    fn scale(&self) -> flui_foundation::geometry::DevicePixelRatio;

    /// Reads the input capabilities again (the Java view became ready).
    fn refresh_capabilities(&self);

    /// The outgoing drag the window started ended; `result` is whether a
    /// target took it.
    fn drag_ended(&self, result: bool);

    /// Asks the Java view for the system-bar and cutout insets.
    fn request_insets(&self);

    /// Delivers the insets the Java view answered with.
    fn settle_insets(&self);

    /// Publishes what the window's captures are at `now`, once the system
    /// answered, or let its time pass.
    fn settle_captures(&self, now: web_time::Instant);

    /// Publishes the mode the system bars left the window in.
    fn settle_screen(&self);

    /// The keyboard began to move, or its motion was reported again.
    fn keyboard_motion(&self, report: java_view::KeyboardReport);

    /// The keyboard's motion ended: read it at rest again.
    fn keyboard_settled(&self);

    /// The system gave the window the mouse (`held`) or took it back: the
    /// snapshot's grab follows.
    fn pointer_capture_changed(&self, held: bool);

    /// Delivers the night mode the configuration reports.
    fn settle_appearance(&self);

    /// The text sizing captured so far is stale.
    fn invalidate_text_sizing(&self);

    /// No text sizing is captured until the window has a surface again.
    fn fence_text_sizing(&self);

    /// The native window is gone: its geometry is no longer read.
    fn revoke_geometry(&self);

    /// The Java view is retired with the window it served.
    fn retire_java_view(&self);

    /// Sends the system the refresh-rate request the window last made.
    fn apply_frame_rate_hint(&self);

    /// Whether a frame was asked for.
    fn has_redraw_request(&self) -> bool;

    /// Takes the frame request when the window may run.
    fn take_deliverable_redraw_request(&self) -> bool;

    /// Delivers what the callback for system Back was told, on the owner
    /// thread, through the window's FIFO.
    fn deliver_system_back(&self);

    /// The Activity gained (`true`, `InitWindow`) or lost (`false`,
    /// `TerminateWindow`) its native window: the Back callback is registered
    /// only while one is attached.
    fn set_activity_attached(&self, attached: bool);
}

/// The Android host's loop, over `android-activity`: the state every
/// position of its table reads.
///
/// Wraps the `AndroidApp` provided by `android_main()`.
/// The platform over it is the one `android_platform` (the crate root) starts.
pub struct AndroidLoop {
    pub(crate) app: AndroidApp,
    /// What the loop delivers to the application's handler, which `run`
    /// binds at the first window.
    app_delivery: Rc<AppDelivery>,
    running: Cell<bool>,
    pub(crate) activity: Arc<ActivityFlags>,
    /// What each of the Activity's lifecycle callbacks means, as the table
    /// made it ([`AndroidHost::activity`]).
    activity_callbacks: Box<dyn ActivityCallbacks>,
    /// Where the system's memory calls hand system notices.
    notices: Rc<dyn NoticeChannel>,
    pub(crate) window: RefCell<Option<Rc<dyn ActivityWindow>>>,
    pub(crate) clipboard: Rc<dyn crate::NativeClipboard>,
    /// The input of the Activity's queue, as the table made it
    /// ([`AndroidHost::input`]).
    pub(crate) input: Rc<dyn ActivityInput>,
    pub(crate) owner_signal: Arc<OwnerSignal>,
    /// The application's wake callback between owner turns.
    pub(crate) turn: Rc<crate::owner::signal::OwnerTurnSlot>,
    /// When the loop reads preferences, scroll factors and insets on its own;
    /// every other read follows a notice (ADR-0378).
    loop_reads: Cell<LoopReads>,
    /// The system preference source the table made
    /// ([`AndroidHost::preferences`]).
    pub(crate) preferences: Arc<dyn ActivityPreferences>,
    /// The owner's end of `FluiHost`'s queue, bound on the Java main thread
    /// at start (ADR-0255 decision 2).
    host_queue: Arc<java_host::HostQueue>,
    /// The intents waiting for their `content:` documents, which a worker
    /// opens off this thread.
    documents: RefCell<super::documents::Documents<java_host::JavaSignal>>,
    /// The Activity's requests for results, which providers reach through
    /// the bridge `android_platform` hands out.
    results: Rc<super::result_bridge::ResultBridge>,
    /// `FluiView`, installed on the Java main thread at start (ADR-0348).
    pub(crate) java_view: Arc<java_view::JavaView>,
    /// The displays, as the table made them; shared with the window.
    pub(crate) displays: Arc<dyn HostDisplays>,
    pub(crate) api: AndroidApi,
    /// The NDK the level was read from, where the choreographer's frame
    /// callback is looked up.
    library: Arc<dyn SymbolSource>,
    /// The identities of the windows it opens.
    pub(crate) window_ids: ActivityWindowIds,
    /// What its windows asked of the Activity's flag that keeps them out of
    /// captures, which outlasts a window.
    pub(crate) captures: Arc<CaptureExclusion>,
    /// What its windows ask of the Activity's screen, which outlasts a window.
    pub(crate) screen: Arc<ActivityScreen>,
    /// The frames its windows' handlers ran, which tell the wake deadline a
    /// frame left due again from one nothing serviced.
    pub(crate) frames: FrameCount,
    /// Keeps the loop off other threads where every field would allow it
    /// (ADR-0327 §5).
    _owner_local: std::marker::PhantomData<Rc<()>>,
}

// Owner-local (ADR-0327 §5): the loop's window slot and stop flag are its
// thread's cells and the loop never leaves the thread that runs it, so it is
// neither `Send` nor `Sync`.
static_assertions::assert_not_impl_any!(AndroidLoop: Send, Sync);

// Opaque on purpose, matching `HeadlessLoop`. A
// derived `Debug` here would format the clipboard, whose contents are the
// user's, into whatever sink formatted the platform — a log line, a panic
// message, a bug report. None of the remaining fields are useful to a reader
// either: handles, an executor, and a capability set.
impl std::fmt::Debug for AndroidLoop {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AndroidLoop").finish_non_exhaustive()
    }
}

impl AndroidLoop {
    /// Tell the application's handler the platform quits, through the call
    /// point with no lock held: it may call back into the platform. The
    /// handler is let go after.
    fn invoke_quit(&self) {
        self.app_delivery.quit_requested().or_resume(());
        self.app_delivery.release();
    }

    /// The loop of host `H`, whose table makes the displays, the preference
    /// source, the notice channel, the meaning of the Activity's callbacks, the
    /// input, the clipboard and the drag-and-drop transport, and names what
    /// `FluiView` reports to. `library` is the NDK the level `api` was read
    /// from, kept for the platform's life: every function pointer looked up in
    /// it is valid until the last handle to it is gone. `epoch` is the one
    /// `FluiHost.nextEpoch` gave this platform's requests for results.
    pub(crate) fn new<H: AndroidHost>(
        app: AndroidApp,
        library: Arc<dyn SymbolSource>,
        api: AndroidApi,
        epoch: std::num::NonZeroU64,
    ) -> Self {
        let waker = app.create_waker();
        let owner_signal = OwnerSignal::new(Arc::new(move || {
            waker.wake();
            Ok(())
        }));
        // Made before the view, which tells it of each setting it reports
        // changed before it wakes the owner.
        let preferences = H::preferences(&app, api, &owner_signal);
        let settings_notice: Box<dyn Fn() + Send + Sync> = {
            let preferences = Arc::downgrade(&preferences);
            Box::new(move || {
                if let Some(preferences) = preferences.upgrade() {
                    preferences.notice();
                }
            })
        };
        let java_view = java_view::JavaView::start(
            app.clone(),
            Arc::downgrade(&owner_signal),
            H::input_method(),
            settings_notice,
            H::transfer,
        );
        let host_queue = java_host::HostQueue::start(app.clone(), Arc::downgrade(&owner_signal));
        let results =
            super::result_bridge::ResultBridge::new(&app, epoch, Arc::downgrade(&owner_signal));
        let owner = Arc::downgrade(&owner_signal);
        let clipboard = H::clipboard(&app, api);
        let activity_callbacks = H::activity();
        let app_delivery = Rc::new(AppDelivery::new());
        let (documents_app, documents_signal) = (app.clone(), Arc::downgrade(&owner_signal));
        let documents = super::documents::Documents::new(Box::new(move |opener| {
            java_host::spawn_documents(
                documents_app.clone(),
                opener,
                std::sync::Weak::clone(&documents_signal),
            )
        }));
        Self {
            java_view,
            host_queue,
            documents: RefCell::new(documents),
            results,
            app,
            notices: H::notices(&app_delivery),
            app_delivery,
            running: Cell::new(true),
            activity: Arc::new(ActivityFlags::default()),
            activity_callbacks,
            window: RefCell::new(None),
            clipboard,
            input: H::input(api),
            owner_signal,
            turn: Rc::default(),
            loop_reads: Cell::new(LoopReads::first()),
            preferences,
            displays: H::displays(api, Arc::clone(&library), owner),
            api,
            library,
            window_ids: ActivityWindowIds::default(),
            captures: Arc::default(),
            screen: Arc::default(),
            frames: FrameCount::default(),
            _owner_local: std::marker::PhantomData,
        }
    }

    /// Record one fact of the Activity's lifecycle and tell the window: its
    /// state is published first, so an observer reads the new value.
    fn publish_activity_fact(&self, signal: ActivitySignal) {
        self.activity.record(signal);
        let window = self.window.borrow().clone();
        if let Some(window) = window {
            window.publish_state();
        }
    }

    /// Read the system preferences on the live owner thread, through the source
    /// the table made.
    fn refresh_preferences(&self) -> Result<flui_platform::SystemPreferences, PlatformError> {
        if !self.owner_signal.accepting() {
            return Err(PlatformError::Preferences {
                message: "the Android preference owner has stopped".into(),
            });
        }
        if self.owner_signal.owner() != std::thread::current().id() {
            return Err(PlatformError::Preferences {
                message: "Android preferences require the activity owner thread".into(),
            });
        }
        self.preferences.sample()
    }

    /// The loop heard `heard`: the source is told, and the scroll factors and
    /// preferences are read as `LoopReads::hear` decides. A read here is
    /// outside the owner's turn, so a change it finds wakes the owner, whose
    /// turn delivers it.
    fn hear_preference_notice(&self, heard: PreferenceNotice) {
        let mut reads = self.loop_reads.get();
        reads.hear(
            heard,
            || self.preferences.notice(),
            || {
                self.refresh_scroll_factors();
                if let Err(error) = self.refresh_preferences() {
                    tracing::warn!(%error, ?heard, "Android preference query failed");
                }
            },
        );
        self.loop_reads.set(reads);
    }

    fn refresh_scroll_factors(&self) {
        self.input.refresh_scroll_factors(&self.app, self.api);
    }

    /// Deliver the cancellations of the contacts the input ended to the
    /// window, if there is one.
    fn end_input_contacts(&self, events: super::EventInputs) {
        let window = self.window.borrow().clone();
        if let Some(window) = window {
            for event in events {
                window.delivery().dispatch_input(event);
            }
        }
    }

    /// The loop ended: the window's field and drag are detached, and the view
    /// stops calling native code and leaves the Activity.
    fn retire_java_view(&self) {
        let retiring = self.window.borrow().clone();
        if let Some(retiring) = retiring {
            retiring.retire_java_view();
        }
        self.java_view.detach();
        self.host_queue.detach();
        // The documents still opening are refused; nobody is left to hear
        // their intents.
        let retired = self.documents.borrow_mut().retire();
        for signal in retired.cancel {
            super::documents::CancelSignal::cancel(&*signal);
        }
        for ready in retired.ready {
            log_refusals(&ready.refused);
        }
        // The requests still open end, and a provider's later ones are
        // refused: the Activity is gone with this loop.
        self.results.end();
    }

    /// Deliver what `FluiView` reported since the last turn, in order, on the
    /// owner thread (ADR-0348).
    fn deliver_view_events(&self) {
        let events = self.java_view.take_events();
        if events.is_empty() {
            return;
        }
        let window = self.window.borrow().clone();
        for event in events {
            match event {
                java_view::ViewEvent::Installed(outcome) => {
                    if let Some(window) = &window {
                        window.refresh_capabilities();
                    }
                    // Said once, here: nothing retries the installation and
                    // nothing samples in its place. The view's own report
                    // as it enters the window reads the settings when it
                    // works.
                    if let Err(missing) = outcome {
                        tracing::error!(
                            target: "flui_native::android",
                            %missing,
                            "FluiView is not in the window: settings the configuration does not \
                             carry go unreported, and the window has no text input, drag and drop \
                             or TalkBack tree"
                        );
                    }
                }
                java_view::ViewEvent::RunOnWindow(work) => {
                    if let Some(window) = &window {
                        work(&**window);
                    }
                }
                java_view::ViewEvent::Drag(event) => match &window {
                    Some(window) => {
                        window
                            .delivery()
                            .dispatch_input(flui_platform::PlatformInput::DragDrop(event));
                        window.request_redraw();
                    }
                    None => {
                        if let flui_platform::DragDropEvent::Dropped { id, .. } = event {
                            let failed = flui_platform::transfer::DropConclusion::Failed;
                            self.java_view.transfer().conclude_drop(id, failed);
                        }
                    }
                },
                java_view::ViewEvent::DragEnded { result } => {
                    if let Some(window) = &window {
                        window.drag_ended(result);
                    }
                }
                java_view::ViewEvent::SettingsChanged => {
                    self.hear_preference_notice(PreferenceNotice::SettingsReported);
                }
                java_view::ViewEvent::InsetsChanged => {
                    if let Some(window) = &window {
                        window.request_insets();
                    }
                }
                java_view::ViewEvent::KeyboardMotion(report) => {
                    if let Some(window) = &window {
                        window.keyboard_motion(report);
                    }
                }
                java_view::ViewEvent::KeyboardSettled => {
                    if let Some(window) = &window {
                        window.keyboard_settled();
                    }
                }
                // The capture owner attributed it: a window replaced since
                // is reached no more.
                java_view::ViewEvent::PointerCaptureChanged {
                    window: changed,
                    held,
                } => {
                    let current = window
                        .as_ref()
                        .filter(|window| window.activity_id() == changed);
                    // A held button is let go before the lock is published gone.
                    let ended = self
                        .input
                        .pointer_capture_changed(held && current.is_some());
                    self.end_input_contacts(ended);
                    if let Some(window) = current {
                        window.pointer_capture_changed(held);
                    }
                }
            }
        }
    }

    /// Deliver what `FluiActivity` queued since the last turn, in order, on
    /// the owner thread, whether or not the Activity runs: a trim level
    /// matters most in the background. An intent is accepted in its place
    /// and heard once its documents have outcomes, after the intents before
    /// it and after the trim levels of the same turn: a trim level never
    /// waits for another application's provider.
    fn deliver_host_entries(&self) {
        let (entries, answers) = self.host_queue.take();
        self.results.answer(answers);
        for entry in entries {
            let event = match entry {
                java_host::HostEntry::TrimMemory(level) => ActivityEvent::TrimMemory(level),
                java_host::HostEntry::Intent(intent) => {
                    self.accept_intent(super::intent::Opening::of(intent));
                    continue;
                }
            };
            self.activity_callbacks.react(event).deliver(self);
        }
        self.deliver_opened();
    }

    /// Accept what an intent opens: its `content:` documents are opened off
    /// this thread, and it is delivered, after the intents before it, once
    /// each has an outcome ([`Self::deliver_opened`]).
    fn accept_intent(&self, opening: super::intent::Opening) {
        let accepted = self
            .documents
            .borrow_mut()
            .accept(opening, std::time::Instant::now());
        match accepted {
            Ok(None) => {}
            Ok(Some(error)) => log_not_started(&error),
            Err(super::documents::Busy) => tracing::warn!(
                target: "flui_native::android",
                waiting = super::documents::MAX_WAITING_INTENTS,
                "an intent arrived while as many wait for their documents as may; it is dropped"
            ),
        }
    }

    /// Deliver the intents whose documents all have an outcome, in the order
    /// they arrived, logging why each document left out was not opened, and
    /// cancel the open of a document past its deadline.
    fn deliver_opened(&self) {
        let turn = self.documents.borrow_mut().turn(std::time::Instant::now());
        for signal in turn.cancel {
            super::documents::CancelSignal::cancel(&*signal);
        }
        if let Some(error) = turn.not_started {
            log_not_started(&error);
        }
        for ready in turn.ready {
            log_refusals(&ready.refused);
            if !ready.opened_items.is_empty() {
                // Before `ready` the delivery holds it, and a cold one joins
                // the launch.
                self.app_delivery
                    .opened(ready.opened_items)
                    .or_contain((), "what an intent opened");
            }
        }
    }

    /// A pen tip that touches down is offered to the input method, whose
    /// handwriting takes a stroke inside the focused field (API 33+):
    /// Android's own initiation sees only the stylus events native code
    /// leaves unhandled.
    fn offer_handwriting(
        &self,
        window: &dyn ActivityWindow,
        events: &[flui_platform::PlatformInput],
    ) {
        use flui_platform::input::pointer::{PenTool, PointerEvent, PointerKind};
        if self.api.since::<StylusHandwriting>().is_none() {
            return;
        }
        for event in events {
            let flui_platform::PlatformInput::Pointer(PointerEvent::Down(press)) = event else {
                continue;
            };
            if press.pointer.kind == (PointerKind::Pen { tool: PenTool::Tip }) {
                self.java_view
                    .input_method()
                    .pen_down(window, press.sample.position.get());
            }
        }
    }

    /// Process pending input events from the Android event queue.
    ///
    /// Drains all buffered input events via `input_events_iter()`, has the
    /// input the table made ([`AndroidHost::input`]) read each, and
    /// dispatches what it means through the window's callbacks. Every event
    /// is answered: with no window, or as `delivery` says while the Activity
    /// is off screen ([`InputDelivery::AnswerUnhandled`]), each is drained as
    /// unhandled; the contacts were ended at `Pause` and `Stop`. True when it handed the window
    /// any input, whose frame may then run in this turn (ADR-0426).
    fn process_input_events(&self, delivery: InputDelivery) -> bool {
        let window = self.window.borrow().clone();
        let Some(window) = window.filter(|_| delivery == InputDelivery::Dispatch) else {
            if let Ok(mut iter) = self.app.input_events_iter() {
                while iter.next(|_event| InputStatus::Unhandled) {}
            }
            return false;
        };

        let scale_factor = window.scale();
        let delivery = window.delivery();
        let dispatched = std::cell::Cell::new(false);

        match self.app.input_events_iter() {
            Ok(mut iter) => loop {
                let read = iter.next(|event| {
                    use android_activity::input::{InputEvent, Source, ToolType};

                    let handled = match event {
                        InputEvent::MotionEvent(motion) => {
                            // TalkBack's explore by touch goes to the window's
                            // accessibility bridge, not to the app as input.
                            let explored = self.input.touch_exploration(motion).is_some_and(
                                |(action, x, y)| self.java_view.explore_by_touch(action, x, y),
                            );
                            if explored {
                                return InputStatus::Handled;
                            }
                            let events = self.input.motion(&self.app, motion, scale_factor);
                            let mut any_handled = false;
                            self.offer_handwriting(window.as_ref(), &events);
                            for platform_input in events {
                                dispatched.set(true);
                                let result = delivery.dispatch_input(platform_input);
                                if result.default_prevented {
                                    any_handled = true;
                                }
                            }
                            // Request redraw on touch input
                            if any_handled {
                                window.request_redraw();
                            }
                            // A finger's touch goes on to the view tree, whose
                            // `FluiView` takes it: from Android 15 the decor view
                            // reads a back swipe's progress there (ADR-0547). A pen's stays,
                            // which the system could start handwriting from.
                            let by_finger = motion.source() == Source::Touchscreen
                                && motion.pointers().all(|p| p.tool_type() == ToolType::Finger);
                            any_handled && !by_finger
                        }
                        InputEvent::KeyEvent(key) => {
                            if self.java_view.composing() && self.input.edits_text(key) {
                                // What the input method reported before it
                                // declined the key is text the key acts after.
                                self.deliver_view_events();
                                if self.java_view.composing()
                                    && !self.java_view.input_method().key_declined(&*window)
                                {
                                    return InputStatus::Handled;
                                }
                            }
                            if let Some(platform_input) =
                                self.input.key(&self.app, key, self.java_view.composing())
                            {
                                dispatched.set(true);
                                let result = delivery.dispatch_input(platform_input);
                                result.default_prevented
                            } else {
                                false
                            }
                        }
                        _ => false,
                    };

                    if handled {
                        InputStatus::Handled
                    } else {
                        InputStatus::Unhandled
                    }
                });

                if !read {
                    break;
                }
            },
            Err(e) => {
                tracing::error!(error = ?e, "Android: the input events could not be read");
            }
        }
        // A hover exit no press continued in this drain was a leave.
        let held = self.input.finish_drain();
        for event in held {
            dispatched.set(true);
            delivery.dispatch_input(event);
        }
        dispatched.get()
    }
}

/// Log that no worker could start to open an intent's documents.
fn log_not_started(error: &std::io::Error) {
    tracing::warn!(
        target: "flui_native::android",
        %error,
        "no thread to open an intent's documents; the ones no worker takes are refused"
    );
}

/// Log why each document an intent named was not opened.
fn log_refusals(refused: &[super::documents::OpenRefusal]) {
    for refusal in refused {
        tracing::warn!(
            target: "flui_native::android",
            ?refusal,
            "a document an intent named was not opened"
        );
    }
}

impl ActivityTarget for AndroidLoop {
    fn fact_changed(&self, signal: ActivitySignal) {
        self.publish_activity_fact(signal);
    }

    /// [`SessionEndPhase::Ending`] only, with no query. An answer of
    /// `Block` (the application's writes still running) needs nothing held:
    /// the process keeps running after `onStop` until the system reclaims it
    /// (`SessionEndSupport::Background`).
    fn session_ended(&self) {
        // A stopped process runs on: whatever the answer, nothing is held.
        let _answer = self
            .app_delivery
            .session_end(SessionEndPhase::Ending)
            .or_resume(flui_platform::SessionEndAnswer::Proceed);
    }

    fn memory_pressure_raised(&self, level: MemoryPressureLevel) {
        self.notices.dispatch(SystemNotice::MemoryPressure(level));
    }
}

impl host::Loop for AndroidLoop {
    fn run(
        self: Rc<Self>,
        platform: Rc<dyn Platform>,
        handler: Rc<dyn AppHandler>,
    ) -> Result<(), PlatformError> {
        tracing::info!("Starting Android platform event loop");

        self.owner_signal.bind_owner();
        self.owner_signal
            .start()
            .map_err(|error| PlatformError::Preferences {
                message: error.to_string(),
            })?;
        self.loop_reads.set(LoopReads::first());
        let mut wake_deadline = WakeDeadline::default();
        let mut turn_deadline = crate::owner::wake_deadline::TurnDeadline::default();
        // The choreographer is the loop thread's own: register here, take down
        // at the loop's exit.
        let refresh_rate = self.displays.observe();
        // The choreographer paces the frames where the system can post a
        // callback for its next one; elsewhere a frame runs on the turn that
        // has one (ADR-0269).
        let frame_clock = FrameCallbacks::resolve(&self.library, self.api)
            .and_then(|callbacks| FrameClock::start(callbacks, self.app.create_waker()));
        if frame_clock.is_none() {
            tracing::debug!(
                api = %self.api,
                "Android: no choreographer frame callback; frames are not paced by vsync"
            );
        }

        let mut handler = Some(handler);
        // No owner lane on this backend: every `OwnerPlatform::open_window`
        // call creates directly and is always `Ready`.
        let hooks: Rc<dyn OwnerHooks> = Rc::new(DirectOwnerHooks::with_signal(
            Rc::clone(&platform),
            Arc::clone(&self.owner_signal),
            &self.turn,
            Arc::new(|| {}),
        ));
        // Set when `on_ready` returns `Err`: a fallible bootstrap
        // failure (window creation, GPU init, root-widget attach) has no
        // other return path back to `run`'s caller. Stopping `running` and
        // `continue`-ing to the loop's top-of-iteration check exits
        // promptly instead of continuing to pump input/frame dispatch for
        // an app that never finished bootstrapping.
        let mut bootstrap_error: Option<BootstrapError> = None;
        // `running` is the loop's stop flag, which the loop re-reads every
        // iteration; only the owner thread sets it (ADR-0327 §5).
        self.running.set(true);

        loop {
            if !self.running.get() {
                break;
            }

            // `FluiView` reports setting and inset changes, once more as it
            // enters the window after its observers are registered, and
            // configuration changes arrive as `ConfigChanged`; each reads them
            // again. A running Activity reads them on its own only on its
            // first turn, after `Start` and at the retry a failed read owes
            // (`LoopReads`): no cadence stands in for a notice, and a view
            // that never gets into the window is reported once
            // (`ViewEvent::Installed`).
            let now = web_time::Instant::now();
            let window = self.window.borrow().clone();
            if let Some(window) = window.as_ref() {
                window.settle_insets();
                window.settle_captures(now);
                window.settle_screen();
            }
            let mut loop_reads = self.loop_reads.get();
            let read_due = self.activity.standing().gate().frames
                && loop_reads.take_due(self.preferences.retry_deadline(), now);
            self.loop_reads.set(loop_reads);
            if read_due {
                if let Some(window) = window.as_ref() {
                    window.request_insets();
                }
                self.refresh_scroll_factors();
                if let Err(error) = self.refresh_preferences() {
                    tracing::warn!(%error, "Android preference query failed");
                }
            }
            if self.owner_signal.drive_in(&self.turn) {
                self.running.set(false);
                continue;
            }

            // Wall-clock wake:
            // ask the application's handler for its deadline fresh on EVERY
            // iteration -- a deadline that fires, a new one getting armed,
            // or every deadline clearing must all be reflected immediately.
            // The handler re-enters `flui-app`, so it is asked through the
            // call point with no lock held (ADR-0287).
            let wake_answer = self.app_delivery.wake_deadline().or_resume(None);
            let now = web_time::Instant::now();
            // The turn deadline: the owner's turn at its instant, whether the
            // Activity shows a window or not, and no frame asked for.
            let turn_answer = if self.owner_signal.accepting() {
                self.app_delivery.turn_deadline().or_resume(None)
            } else {
                None
            };
            let turn_armed = turn_deadline.arm(turn_answer);
            if turn_deadline.take_due(now) {
                let _ = self.owner_signal.wake();
                if self.owner_signal.drive_in(&self.turn) {
                    self.running.set(false);
                    continue;
                }
            }
            let turn_wait = turn_armed.filter(|at| *at > now);
            // The wake deadline, by the rule every native host shares: a due
            // instant is delivered once, as a frame request to the window,
            // and the same instant is armed again only after a frame ran, so
            // a deadline whose frames the handler declines does not keep the
            // loop turning. The request waits for a turn that can deliver it
            // (a running Activity, the choreographer's next frame), and the
            // owner is woken with it, so its services run while frames are
            // gated. The window is cloned out of its cell: a redraw request
            // runs no user code, but the cell is the loop's.
            let wake_turn = wake_deadline.turn(wake_answer, now, self.frames.get());
            if wake_turn.is_due() {
                let window = self.window.borrow().clone();
                if let Some(window) = window {
                    window.request_redraw();
                }
                let _ = self.owner_signal.wake();
                if self.owner_signal.drive_in(&self.turn) {
                    self.running.set(false);
                    continue;
                }
            }

            // Check if we should render before polling. A pending redraw is
            // gated on the Activity running: the backgrounded app cannot
            // consume it, and it would turn the poll into a 0ms busy loop.
            // The redraw is observed without consumption because `poll_events`
            // may suspend execution before the callback can be delivered.
            let redraw_requested = self
                .window
                .borrow()
                .as_ref()
                .is_some_and(|w| w.has_redraw_request());
            let running = self.activity.standing().gate().frames;
            let mut should_call_ready = false;
            let ((), redraw_after_poll) =
                RedrawPoll::new(redraw_requested).poll(running, |should_render| {
                    // Where the choreographer paces the frames, the frame waits
                    // for its next one, whose callback wakes the poll.
                    let awaiting_vsync = match frame_clock.as_ref() {
                        Some(clock) if should_render => {
                            clock.arm();
                            true
                        }
                        _ => false,
                    };
                    let timeout = poll_timeout(
                        LoopTurn {
                            should_render: should_render && !awaiting_vsync,
                            running,
                            wake: wake_turn,
                            turn_deadline: turn_wait,
                            next_preference_sample: self.loop_reads.get().next(
                                self.preferences.retry_deadline(),
                                web_time::Instant::now(),
                            ),
                            hand_off_deadline: [
                                self.results.next_deadline(),
                                self.captures.deadline(),
                            ]
                            .into_iter()
                            .flatten()
                            .min(),
                            open_deadline: self.documents.borrow().next_deadline(),
                        },
                        web_time::Instant::now(),
                    );
                    self.app.poll_events(timeout, |event| {
                if let PollEvent::Main(main_event) = event {
                    // What the Activity callback means, as the table's hook
                    // answers. An arm that must act around its signal takes and
                    // delivers it itself; what is left of the reaction (the signal
                    // of every other callback, then the memory pressure) is
                    // delivered after the match.
                    let mut reaction = ActivityEvent::from_main_event(&main_event)
                        .map_or_else(Reaction::default, |event| {
                            self.activity_callbacks.react(event)
                        });
                    match main_event {
                        // The foreground, focus gained and the end of the
                        // session have nothing to do besides delivering their
                        // signal: a paused Activity stays on screen, drawing,
                        // until `Stop` (ADR-0366).
                        MainEvent::GainedFocus => {
                            tracing::debug!("Android: Gained focus");
                            // A window over this one may have brought the system
                            // bars back; the read of the insets hides them again.
                            let window = self.window.borrow().clone();
                            if let Some(window) = window {
                                window.request_insets();
                            }
                        }
                        MainEvent::Resume { .. } | MainEvent::SaveState { .. } => {
                            tracing::debug!(event = ?main_event, "Android: lifecycle callback");
                        }
                        MainEvent::Start => {
                            tracing::info!(
                                "Android: Started — on screen, native window untouched"
                            );
                            // The Activity may have come back on another display.
                            self.displays.invalidate();
                            // Nothing was sampled while stopped: read the
                            // preferences and insets again on the next turn,
                            // a source whose retries ran out included.
                            self.hear_preference_notice(PreferenceNotice::Started);

                            // The execution state first, then the surface: a
                            // presentation rebuilt on `true` below already runs.
                            // The surface signal rides along: a `Start` with
                            // no window yet (the startup order) or with the
                            // previous surface still released asks for one, and
                            // a `true` that finds a live surface simply
                            // replaces it — see
                            // `WindowHandler::surface_changed`.
                            if let Some(signal) = reaction.signal.take() {
                                signal.deliver(&*self);
                            }
                            // The window is cloned out of its cell: the surface
                            // observer runs embedder code that may call back
                            // into the platform.
                            let window = self.window.borrow().clone();
                            if let Some(w) = window {
                                w.delivery().dispatch_surface_change(flui_platform::SurfaceChange::Rebuild);
                                w.request_redraw();
                            }
                        }
                        MainEvent::Pause => {
                            tracing::debug!(
                                "Android: Paused — still on screen until Stop; the surface stays"
                            );
                            // The contacts of the foreground end with it; the
                            // focus the window reports goes with the signal.
                            self.end_input_contacts(self.input.focus_lost());
                        }
                        MainEvent::Stop => {
                            tracing::info!(
                                "Android: Stopped — releasing the surface; the native window \
                                 outlives this"
                            );
                            // Record the suspension before any embedder
                            // callback runs: a nested continuation request must
                            // not acknowledge a redraw this loop will refuse to
                            // dispatch. Then release BEFORE telling the window:
                            // the drop is the one step here with a validity
                            // window behind it, and the execution observer
                            // runs arbitrary embedder code.
                            self.activity.record(ActivitySignal::Visibility(false));
                            self.end_input_contacts(self.input.capture_lost());
                            let window = self.window.borrow().clone();
                            if let Some(w) = window {
                                w.delivery().dispatch_surface_change(flui_platform::SurfaceChange::Release);
                            }
                            if let Some(signal) = reaction.signal.take() {
                                signal.deliver(&*self);
                            }
                        }
                        MainEvent::InitWindow { .. } => {
                            tracing::debug!(
                                "Android: InitWindow — a new native window is ready, \
                                 requesting a surface"
                            );

                            // The bootstrap waits for the WINDOW, not for the
                            // resume: `native_window()` is `None` until this
                            // event, so an `on_ready` keyed on `Resume` would
                            // build its surface from nothing. On the first
                            // `InitWindow` no window exists yet, so the
                            // dispatch below finds no registrant — the
                            // bootstrap's own acquire is that acquire.
                            if handler.is_some() {
                                should_call_ready = true;
                            }

                            let window = self.window.borrow().clone();
                            if let Some(w) = window {
                                w.set_activity_attached(true);
                                w.invalidate_text_sizing();
                                // The new native window may have a size the
                                // old one never had (rotated while in the
                                // background), and no `WindowResized` has to
                                // follow it. Published before the surface is
                                // asked for, so the recreated surface is
                                // configured at this size, not the old one.
                                w.publish_state();
                                w.request_insets();
                                // The request rode on the window that is gone. The
                                // host sends its demand again on
                                // `SurfaceRestored` as well: this one covers
                                // a window that is replaced without the host
                                // noticing, that one covers hosts whose windows
                                // do not remember. Sending twice is idempotent.
                                w.apply_frame_rate_hint();
                                w.delivery().dispatch_surface_change(flui_platform::SurfaceChange::Rebuild);
                            }
                        }
                        MainEvent::TerminateWindow { .. } => {
                            self.end_input_contacts(self.input.capture_lost());
                            tracing::debug!(
                                "Android: TerminateWindow — the native window is going away, \
                                 releasing the surface"
                            );

                            // The last moment the handle behind a surface is
                            // still valid: `AppCmd::TermWindow` is applied
                            // after this callback returns, so a surface that
                            // outlives it does too.
                            let window = self.window.borrow().clone();
                            if let Some(w) = window {
                                w.set_activity_attached(false);
                                w.invalidate_text_sizing();
                                w.delivery().dispatch_surface_change(flui_platform::SurfaceChange::Release);
                            }
                        }
                        MainEvent::Destroy => {
                            self.end_input_contacts(self.input.focus_lost());
                            tracing::info!("Android: Destroy — shutting down");
                            self.activity.retire();

                            // A window that never arrived leaves `on_ready`
                            // untaken, and exiting clean here would report a
                            // presentation that never started as success.
                            if handler.is_some() {
                                bootstrap_error = Some(
                                    "Android: the event loop shut down before any \
                                     MainEvent::InitWindow, so the presentation was never \
                                     bootstrapped"
                                        .into(),
                                );
                            }

                            // Dispatch close before stopping
                            let window = self.window.borrow().clone();
                            if let Some(w) = window {
                                w.revoke_geometry();
                                w.delivery().dispatch_close();
                            }

                            self.running.set(false);
                        }
                        MainEvent::WindowResized { .. } => {
                            tracing::debug!("window resized");
                            // Cloned out of its cell: the resize observer runs
                            // embedder code that may call back into the platform.
                            let window = self.window.borrow().clone();
                            if let Some(w) = window {
                                w.publish_state();
                                // The insets of the old size no longer apply.
                                w.request_insets();
                                w.request_redraw();
                            }
                        }
                        MainEvent::LostFocus => {
                            self.end_input_contacts(self.input.focus_lost());
                            tracing::debug!("Android: Lost focus");
                        }
                        MainEvent::ConfigChanged { .. } => {
                            tracing::debug!("Android: Config changed");
                            self.displays.invalidate();
                            let window = self.window.borrow().clone();
                            if let Some(window) = window {
                                window.invalidate_text_sizing();
                                window.settle_appearance();
                            }
                            self.hear_preference_notice(PreferenceNotice::ConfigurationChanged);
                            let window = self.window.borrow().clone();
                            if let Some(window) = window {
                                window.publish_state();
                                window.request_insets();
                            }
                        }
                        MainEvent::LowMemory => {
                            tracing::warn!("Android: Low memory warning");
                        }
                        _ => {}
                    }
                    reaction.deliver(&*self);
                }
                    });
                });

            // Call on_ready outside of poll_events (FnOnce can't be called in
            // closure). Fires once, at the first `MainEvent::InitWindow` — the
            // module doc's `InitWindow -> on_ready() -> create surface`
            // sequence (ADR-0039 §1: the pre-run bootstrap that used to
            // run before this loop started now runs from here, in `flui-app`'s
            // `on_ready` migration). The `InitWindow` arm is what makes that
            // acquire legal: it is the first event at which
            // `AndroidApp::native_window()` returns a window, and `Resume`
            // precedes it at startup. No owner lane on this backend: every
            // `OwnerPlatform::open_window` call creates directly and is
            // always `Ready`.
            if should_call_ready && let Some(handler) = handler.take() {
                // The delivery holds the platform and the hooks weakly: they
                // live in this frame until the loop ends.
                self.app_delivery.bind(handler, &platform, &hooks);
                let ready = self
                    .app_delivery
                    .ready(OwnerPlatform::new(Rc::clone(&platform), Rc::clone(&hooks)));
                if let Err(error) = ready {
                    tracing::error!(%error, "on_ready bootstrap failed; stopping the event loop");
                    bootstrap_error = Some(error);
                    self.running.set(false);
                    // Skip input/frame dispatch below for this iteration --
                    // the top-of-loop check exits on the next pass.
                    continue;
                }
            }

            // Process input events (touch, key) and dispatch through callbacks
            // Install accepted preference/configuration changes before the
            // first input packet translated in the new context.
            if self.owner_signal.drive_in(&self.turn) {
                self.running.set(false);
                continue;
            }
            let window = self.window.borrow().clone();
            if let Some(ref w) = window
                && self.java_view.set_scale(w.scale())
            {
                self.java_view.input_method().scale_changed(&**w);
            }
            self.deliver_view_events();
            self.deliver_host_entries();
            let gate = self.activity.standing().gate();
            let input_dispatched = self.process_input_events(gate.input);
            if gate.input == InputDelivery::Dispatch
                && let Some(ref w) = window
            {
                w.deliver_system_back();
            }
            let running = gate.frames;

            // Consume the redraw only after polling confirms this turn can
            // deliver it. A queued Stop therefore preserves the request for
            // Start rather than stranding an acknowledged continuation. The
            // window is cloned out of its cell: the frame runs embedder code
            // that may call back into the platform.
            // Where the choreographer paces the frames, only the turn whose
            // poll ran its callback delivers one, stamped with its vsync, or,
            // while none is posted, the turn whose input asked for one; a
            // tick this turn cannot deliver is dropped (ADR-0269).
            let window = self.window.borrow().clone();
            // Each frame is followed by one more callback, so a choreographer
            // with none posted passed a whole frame with nothing asked for: a
            // frame this turn's input asked for then runs now, stamped with
            // the reading, and aims at a refresh no other frame holds
            // (ADR-0426).
            let stamp = match frame_clock.as_ref() {
                Some(clock) => clock.take().or_else(|| {
                    (input_dispatched && !clock.is_posted()).then_some(FrameStamp::Now)
                }),
                None => Some(FrameStamp::Now),
            };
            if let Some(ref w) = window
                && let Some(stamp) = stamp
                && redraw_after_poll
                    .take_if_deliverable(running, || w.take_deliverable_redraw_request())
            {
                w.delivery().dispatch_frame(stamp.request());
                if let Some(clock) = frame_clock.as_ref() {
                    clock.arm();
                }
            }
        }

        self.activity.retire();
        // Unregister the choreographer callback on the thread it was registered
        // on, before its data can be freed with the loop.
        drop(refresh_rate);
        self.owner_signal.close_in(&self.turn);

        // The loop's one exit, reached by its three returning routes: a
        // `MainEvent::Destroy`, a `quit()` from any thread, a bootstrap
        // that returned `Err`. A panic that unwinds out of this function
        // skips it, by decision (ADR-0063 decision 5): a clear during
        // unwind would drop a configured surface on a device that may be
        // the panic's cause, and a second panic there aborts the process
        // instead of letting `android-activity`'s `catch_unwind` finish the
        // activity. This is where the window this backend tracked is
        // released, in the order the headless close body uses:
        // the platform's own reference first, then the callback slots.
        //
        // The slots are the platform's only owning path into the embedder's
        // presentation. `flui-app` registers a frame callback and a
        // surface-status callback that own the raster lane, which owns the
        // renderer, whose surface lease holds an `Arc` of this window
        // (ADR-0063 decision 5): window -> slot -> closure -> lane ->
        // renderer -> `Arc<AndroidWindow>`. Only a clear breaks that cycle;
        // without it every activity recreation strands one window, lane and
        // renderer for the process's life.
        //
        // After the loop rather than in the `Destroy` arm, because `Destroy`
        // is not the only way out: a `quit()` returns from `android_main`,
        // and `android-activity` then finishes the activity without ever
        // delivering `Destroy` here. Before `invoke_quit`, so a quit hook
        // that panics still leaves the cycle broken. Outside the `window`
        // lock, because it drops embedder closures (ADR-0287); the
        // `take()` is its own statement so its guard is gone before the
        // clear runs. At the top level of the window's FIFO, because no
        // `poll_events` callback is on the stack here, so no lease can
        // restore what it takes (issue #919).
        //
        // The surface is safe on every returning route. On `Destroy` it is
        // already gone: `NativeActivity.onDestroy` destroys the surface
        // before it unloads the native code, and `android-activity`'s
        // `set_window(None)` parks the JVM thread until `TermWindow` has
        // been applied, so the `TerminateWindow` arm above released it
        // before `Destroy` was even written. On a `quit()` the native
        // window is still live, so the surface dies here, before it, which
        // is the order issue #713 requires.
        //
        // No registration can land on the cleared set afterwards: `on_ready`
        // is `FnOnce`, so the bootstrap runs once per platform, and a
        // recreated activity gets a new `android_main`, a new `AndroidApp`,
        // a new platform and a new window (`ANativeActivity_onCreate`
        // spawns one thread per activity).
        self.retire_java_view();
        let window = self.window.borrow_mut().take();
        if let Some(window) = window {
            window.revoke_geometry();
            window.delivery().clear();
            tracing::debug!("Android: loop exited; window released and its delivery cleared");
        }

        // The quit handler runs with no lock held: it may install another
        // handler or call back into the platform.
        self.invoke_quit();
        tracing::info!("Android platform event loop finished");

        if let Some(source) = bootstrap_error {
            return Err(PlatformError::bootstrap(source));
        }
        Ok(())
    }

    fn quit(&self) {
        tracing::info!("Android: quit requested");
        let window = self.window.borrow().clone();
        if let Some(window) = window {
            // A quit fences leases immediately; native retirement stays
            // on the app owner when its loop exits.
            window.fence_text_sizing();
        }
        self.activity.retire();
        self.running.set(false);
        let _ = self.owner_signal.request_quit();
    }

    fn request_exit_policy_reevaluation(&self) {
        // No exit policy is consulted, so there is nothing to re-evaluate.
    }
}

impl AndroidLoop {
    /// The Activity a capability provider is offered (ADR-0154 §9). Valid
    /// while this loop runs: once it ends, the Activity refuses every
    /// request.
    pub(crate) fn activity(&self) -> Rc<dyn flui_platform::capability::ActivityBridge> {
        self.results.bridge()
    }
}

impl host::Launch for AndroidLoop {
    /// Only a page has an origin.
    fn page_origin(&self) -> Option<String> {
        None
    }

    fn answers_the_desktop(&self) -> bool {
        true
    }

    fn launch_value(&self, key: flui_platform::LaunchKey) -> Option<String> {
        super::launch::string_extra(&self.app, key)
    }
}

/// The displays position is the loop's: it answers from the displays the table
/// made ([`AndroidHost::displays`]).
impl host::Displays<AndroidLoop> for AndroidLoop {
    fn snapshot(owner: &AndroidLoop) -> Result<flui_platform::DisplaySnapshot, PlatformError> {
        let snapshot = owner.displays.snapshot(&owner.app)?;
        if owner.displays.take_max_rate_change() {
            // A `High` hint skipped while the display's highest rate was
            // unknown (or sent with an older one) is asked again.
            let window = owner.window.borrow().clone();
            if let Some(window) = window {
                window.apply_frame_rate_hint();
            }
        }
        Ok(snapshot)
    }
}

impl host::Preferences<AndroidLoop> for AndroidLoop {
    fn sample(owner: &AndroidLoop) -> Result<flui_platform::SystemPreferences, PlatformError> {
        owner.refresh_preferences()
    }

    fn delivered(owner: &AndroidLoop, values: &flui_platform::SystemPreferences) {
        owner.preferences.delivered(values);
    }
}

/// The clipboard position: the clipboard the host's
/// [`AndroidHost::clipboard`] made, which the loop holds.
impl host::Clipboard<AndroidLoop> for AndroidLoop {
    fn clipboard(owner: &AndroidLoop) -> Rc<dyn crate::NativeClipboard> {
        Rc::clone(&owner.clipboard)
    }
}

struct SharedDragTransport(Arc<dyn java_view::ViewTransfer>);

impl flui_platform::transfer::DragTransport for SharedDragTransport {
    fn request(
        &self,
        id: flui_foundation::DataTransferId,
        representation: flui_platform::transfer::RepresentationIndex,
        limits: flui_platform::transfer::TransferLimits,
    ) -> flui_platform::transfer::TransferRequest {
        self.0.request(id, representation, limits)
    }

    fn update_drop_feedback(
        &self,
        id: flui_foundation::DataTransferId,
        feedback: flui_platform::transfer::DropFeedback,
    ) {
        self.0.update_drop_feedback(id, feedback);
    }

    fn conclude_drop(
        &self,
        id: flui_foundation::DataTransferId,
        conclusion: flui_platform::transfer::DropConclusion,
    ) {
        self.0.conclude_drop(id, conclusion);
    }
}

/// The drag position: `FluiView`'s drag and drop (ADR-0211, ADR-0348), the
/// transport the host's [`AndroidHost::transfer`] made for the view.
impl host::Drag<AndroidLoop> for AndroidLoop {
    fn data_transfer(
        owner: &AndroidLoop,
    ) -> std::rc::Rc<dyn flui_platform::transfer::DragTransport> {
        std::rc::Rc::new(SharedDragTransport(Arc::clone(owner.java_view.transfer())))
    }
}

/// The Activity's callbacks arrive at the looper: a stop or a saved state ends
/// the session, the system does not wait for an answer, and it starts or
/// recreates an Activity itself rather than reopening one. The lifecycle
/// feature's position reaches the hooks through this.
impl LifecycleHooks for AndroidLoop {
    fn release_session_end(&self) {
        // A stopped Activity's process runs on until the system reclaims
        // it: the writes a session end's answer held need nothing released.
    }
}

impl host::Storage<AndroidLoop> for AndroidLoop {
    /// The app's private `files` directory, which Auto Backup copies, for
    /// data that follows the user; its sibling `no_backup`, which Android
    /// never backs up, for state that belongs to this device.
    fn data_store(
        owner: &AndroidLoop,
        app: &flui_platform::AppDataDir,
    ) -> Option<crate::storage::DataStore> {
        let files = owner.app.internal_data_path()?;
        let no_backup = files.parent()?.join("no_backup");
        Some(crate::storage::DataStore::on_disk(
            crate::storage::DataDirs {
                roaming: files.join(app.as_str()),
                local: no_backup.join(app.as_str()),
            },
        ))
    }

    /// The app's `cache` directory (`Context.getCacheDir`), a sibling of
    /// `files`: no backup takes it, and Android empties it when it is short of
    /// room.
    fn cache_folder(
        owner: &AndroidLoop,
        app: &flui_platform::AppDataDir,
    ) -> Option<crate::storage::CacheFolder> {
        let files = owner.app.internal_data_path()?;
        let cache = files.parent()?.join("cache");
        Some(crate::storage::CacheFolder::at(cache.join(app.as_str())))
    }
}
