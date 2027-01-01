//! The headless host's loop: the state every position of its table reads, the
//! owner turns a test drives by hand, and the deferred window opens.
//!
//! The headless host has no event loop of its own, so a test is the owner
//! thread: [`HeadlessOwnerTurns`] runs its turns, [`HeadlessExitReevaluation`]
//! its exit-policy re-checks and [`HeadlessDeferredWindowOpens`] the window
//! opens it defers.

use std::{
    rc::Rc,
    sync::{Arc, Weak, atomic::Ordering},
    thread::{self, ThreadId},
};

use rustc_hash::FxHashMap;

use crate::host::MemoryClipboard;
use flui_foundation::geometry::Point;
use flui_foundation::sync::CrossThreadMutex;
use flui_foundation::{ClaimSlot, DataTransferId, claim_slot};
use flui_platform::transfer::drag::{
    OsDragEndHook, OsDragProvider, OsDragStart, PlatformDragSource,
};
use flui_platform::transfer::{
    DropFeedback, RepresentationDescriptor, TransferActions, TransferCompleter, TransferError,
    TransferPayload,
};

use crate::host;
use crate::owner::app_delivery::AppDelivery;
use crate::owner::call_point::CallOutcome;
use crate::platform::ExitAnswer;
use crate::{
    error::PlatformError, host_window::HostWindow, owner::DirectOwnerHooks, owner::OpenWindowError,
    owner::OpenWindows, owner::OwnerHooks, owner::OwnerPlatform, owner::PendingWindow,
    owner::ProxyTransport, owner::WindowOpen, owner::window_delivery::WindowDelivery,
    platform::AppHandler, platform::Platform,
};
#[cfg(feature = "scripted")]
use crate::{host::Host, platform::HostPlatform};
use flui_platform::{DisplayId, DisplaySnapshot, WindowHandler, WindowId, WindowOptions};

/// The value a deferred (or synchronous) window-open request resolves to,
/// the reply a [`ClaimSlot`]/[`PendingWindow`] pair completes with.
type OpenWindowResult = Result<crate::owner::OpenedWindow, OpenWindowError>;

struct HeadlessWindowEntry {
    id: WindowId,
    frames: std::rc::Weak<HeadlessFrames>,
}

thread_local! {
    /// Open headless windows on this owner thread, keyed by their global
    /// [`WindowId`] so a window's `Send + Sync` [`RedrawRequester`] can find
    /// its owner-local [`HeadlessFrames`] on a same-thread redraw without
    /// holding them or using `unsafe impl Send`. Weak handles only: dropping an
    /// entry runs no user or window code.
    #[cfg_attr(target_os = "android", allow(clippy::missing_const_for_thread_local, reason = "Const initializer; Android std macro false positive: https://github.com/rust-lang/rust-clippy/issues/13422"))]
    static HEADLESS_WINDOWS: std::cell::RefCell<Vec<HeadlessWindowEntry>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

pub(crate) fn register_window_frames(id: WindowId, frames: &Rc<HeadlessFrames>) {
    let entry = HeadlessWindowEntry {
        id,
        frames: Rc::downgrade(frames),
    };
    let _ = HEADLESS_WINDOWS.try_with(|entries| {
        let mut entries = entries.borrow_mut();
        entries.retain(|existing| existing.id != id && existing.frames.strong_count() > 0);
        entries.push(entry);
    });
}

pub(crate) fn unregister_window_frames(id: WindowId) {
    let _ = HEADLESS_WINDOWS.try_with(|entries| {
        entries
            .borrow_mut()
            .retain(|existing| existing.id != id && existing.frames.strong_count() > 0);
    });
}

pub(crate) fn frames_on_owner(id: WindowId) -> Option<Rc<HeadlessFrames>> {
    HEADLESS_WINDOWS
        .try_with(|entries| {
            entries
                .borrow()
                .iter()
                .find(|entry| entry.id == id)
                .and_then(|entry| entry.frames.upgrade())
        })
        .ok()
        .flatten()
}

/// The frames of one headless window. A window that puts nothing on the screen
/// is given none, and a request it makes meanwhile is served once it does
/// again: so have it a Wayland compositor, a browser and AppKit, and what works
/// here must not lean on the systems that give such a window frames all the
/// same.
pub(crate) struct HeadlessFrames {
    delivery: std::rc::Weak<WindowDelivery>,
    withheld: std::cell::Cell<bool>,
    /// Whether a frame asked for waits for the screen's next refresh.
    paced: bool,
    owed: std::cell::Cell<bool>,
}

impl HeadlessFrames {
    /// The frames of the window behind `delivery`: given when it asks, or at the screen's
    /// refreshes where they are `paced`.
    pub(crate) fn of(delivery: &Rc<WindowDelivery>, paced: bool) -> Rc<Self> {
        Rc::new(Self {
            delivery: Rc::downgrade(delivery),
            paced,
            withheld: std::cell::Cell::new(false),
            owed: std::cell::Cell::new(false),
        })
    }

    /// Deliver a frame now, at the screen's next refresh, or once the window has frames again.
    pub(crate) fn request(&self) {
        if self.withheld.get() || self.paced {
            self.owed.set(true);
        } else if let Some(delivery) = self.delivery.upgrade() {
            delivery.dispatch_request_frame();
        }
    }

    /// Whether the window system gives the window no frames from now on.
    pub(crate) fn withhold(&self, withheld: bool) {
        self.withheld.set(withheld);
    }

    /// Deliver the frame asked for while the window had none; a paced window's waits on for the
    /// screen's refresh.
    pub(crate) fn deliver_owed(&self) {
        if !self.withheld.get() && !self.paced && self.owed.replace(false) {
            self.request();
        }
    }

    /// The screen refreshes at `vsync`: deliver the frame a paced window asked for since the last
    /// refresh.
    /// One it asks for while that frame runs waits for the next.
    #[cfg(feature = "scripted")]
    pub(crate) fn refresh(&self, vsync: flui_platform::EventTime) {
        if self.paced
            && !self.withheld.get()
            && self.owed.replace(false)
            && let Some(delivery) = self.delivery.upgrade()
        {
            delivery.dispatch_frame(flui_platform::FrameRequest::new(vsync));
        }
    }
}

/// Builds the text-store host a headless window offers
/// ([`HeadlessPlatform::with_text_store_host`](crate::testing::HeadlessPlatform::with_text_store_host)).
/// Shared with every window, so `Send + Sync`; what it builds is owner-thread
/// state.
pub(crate) type TextStoreHostFactory =
    Arc<dyn Fn() -> std::rc::Rc<dyn flui_platform::text::store::TextStoreHost> + Send + Sync>;

/// What the headless host's table names for its loop (ADR-0151 §10): the
/// displays a platform has before a test lays out its own, the channel its
/// system notices take and the simulated pointer devices. The loop holds the
/// displays' snapshot, which is all the display double keeps, and names no
/// feature.
pub(crate) trait HeadlessHost: 'static {
    /// The snapshot of the displays every platform starts with.
    fn displays() -> DisplaySnapshot;

    /// The channel the system notices a test reports take to the application.
    fn notices(app: &Rc<AppDelivery>) -> Rc<dyn crate::owner::notices::NoticeChannel>;

    /// The simulated system's pointer devices, none attached.
    fn devices() -> Box<dyn SimulatedDevices>;

    /// The table the simulated system mints its drag offers in, empty.
    fn offers() -> Box<dyn SimulatedOffers>;

    /// The drag source a window opened now in `state`'s system hands out,
    /// reading the presses the window holds from `held`: none until a test
    /// lets the windows start sessions.
    fn drag_source(
        state: &HeadlessState,
        held: Arc<HeldPresses>,
    ) -> Option<Rc<dyn PlatformDragSource>>;
}

/// The press sequences a headless window holds, as the input injected into it
/// opened and closed them: what its drag source checks a request's press
/// against, as a native window checks its contact registry.
#[derive(Debug, Default)]
pub(crate) struct HeldPresses(CrossThreadMutex<Vec<HeldPress>>);

/// One press sequence a headless window holds, and the contact holding it.
#[derive(Debug, Clone, Copy)]
struct HeldPress {
    pointer: flui_platform::input::pointer::PointerId,
    press: flui_platform::input::pointer::PressId,
}

impl HeldPresses {
    /// Follow `input` delivered to the window: a press that names its
    /// sequence opens it, and the release that ends it or a cancellation of
    /// its contact closes it.
    pub(crate) fn observe(&self, input: &flui_platform::PlatformInput) {
        use flui_platform::PlatformInput;
        use flui_platform::input::pointer::PointerEvent;
        let PlatformInput::Pointer(event) = input else {
            return;
        };
        let (pointer, opened) = match event {
            PointerEvent::Down(press) => (press.pointer.id, press.press()),
            PointerEvent::Up(release) => (release.pointer.id, None),
            PointerEvent::Cancel(cancel) => (cancel.pointer.id, None),
            _ => return,
        };
        let mut held = self.0.lock();
        held.retain(|open| open.pointer != pointer);
        held.extend(opened.map(|press| HeldPress { pointer, press }));
    }

    /// Whether the window holds the press sequence `press` now.
    pub(crate) fn holds(&self, press: flui_platform::input::pointer::PressId) -> bool {
        self.0.lock().iter().any(|open| open.press == press)
    }
}

/// The pointer devices of the simulated system, which the input feature
/// keeps ([`HeadlessHost::devices`]) and the loop holds with the rest of that
/// system: a test attaches and removes them, and a window reads which kinds
/// are present when it opens.
pub(crate) trait SimulatedDevices: Send {
    /// Attach a device of `kind` at `time`: the change every open window
    /// hears, or `None` once device identities are exhausted.
    fn attach(
        &mut self,
        kind: flui_platform::input::pointer::PointerKind,
        time: flui_platform::EventTime,
    ) -> Option<flui_platform::input::pointer::PointerDeviceChange>;

    /// Remove the device `id` at `time`: the change every open window hears,
    /// or `None` when no such device is attached.
    fn remove(
        &mut self,
        id: flui_platform::input::pointer::DeviceId,
        time: flui_platform::EventTime,
    ) -> Option<flui_platform::input::pointer::PointerDeviceChange>;

    /// The kinds of the devices attached now.
    fn present(&self) -> flui_platform::input::capabilities::PointerKindSet;
}

/// The table the simulated system mints its drag offers in, which the drag
/// feature keeps ([`HeadlessHost::offers`]) and the loop holds with the rest
/// of the system's drag state ([`OsDrags`]).
pub(crate) trait SimulatedOffers: Send {
    /// Mint a live offer announcing `representations`.
    #[cfg_attr(
        not(feature = "scripted"),
        expect(dead_code, reason = "read by the test controls `scripted` builds")
    )]
    fn mint(&mut self, representations: Arc<[RepresentationDescriptor]>) -> DataTransferId;

    /// Retire live offer `id`, so it is stale for good; a stale `id` is a
    /// no-op.
    fn retire(&mut self, id: DataTransferId);
}

/// The displays position is the loop's: the snapshot it holds.
impl host::Displays<HeadlessLoop> for HeadlessLoop {
    fn snapshot(owner: &HeadlessLoop) -> Result<DisplaySnapshot, PlatformError> {
        let displays = owner.with_state(|state| Arc::clone(&state.displays));
        let mut displays = displays.lock();
        match displays.failure.take() {
            Some(message) => Err(PlatformError::Displays { message }),
            None => Ok(displays.snapshot.clone()),
        }
    }
}

/// The windows the headless platform tracks, which the window feature opens
/// and keeps (ADR-0151 §10).
///
/// The loop holds them without naming them: the host builds the window
/// feature's object and hands it to [`HeadlessLoop::new`]. The loop asks it
/// whether a window is left (the exit policy) and opens a deferred window
/// through it; the simulated devices and drag sessions reach a window's
/// callbacks through it.
pub(crate) trait TrackedWindows: OpenWindows {
    /// Builds a window delivering to `handler` under the locked `state` and
    /// tracks it; `platform` is the lock `state` came from, which the window
    /// keeps to close. The caller delivers the capability snapshot once the
    /// lock is released.
    ///
    /// # Errors
    /// [`OpenWindowError::IdsExhausted`] once the platform issued every
    /// window id.
    fn open(
        self: Rc<Self>,
        state: &mut HeadlessState,
        platform: std::rc::Weak<std::cell::RefCell<HeadlessState>>,
        options: WindowOptions,
        handler: &mut Option<Rc<dyn WindowHandler>>,
    ) -> Result<Rc<dyn HostWindow>, OpenWindowError>;

    /// Keep `window`, which a deferred open built, until it closes: its
    /// opener gets its identity, never the window (ADR-0254 §4).
    #[cfg_attr(
        not(feature = "scripted"),
        expect(dead_code, reason = "read by the test controls `scripted` builds")
    )]
    fn keep_deferred(&self, window: &Rc<dyn HostWindow>);

    /// What every open window delivers to its handler, in the order they
    /// opened.
    fn deliveries_of_all(&self) -> Vec<Rc<WindowDelivery>>;

    /// What the open window `id` names delivers to its handler.
    #[cfg_attr(
        not(feature = "scripted"),
        expect(dead_code, reason = "read by the test controls `scripted` builds")
    )]
    fn delivery_of(&self, id: WindowId) -> Option<Rc<WindowDelivery>>;
}

/// The headless host's loop: the state every position of its table reads.
///
/// The headless host creates no real windows or graphics contexts; it serves
/// unit tests, CI without a display server and benchmarks without rendering.
/// [`HeadlessPlatform`](crate::testing::HeadlessPlatform) is its platform.
pub struct HeadlessLoop {
    pub(crate) signal: Arc<crate::owner::signal::OwnerSignal>,
    pub(crate) turn: std::rc::Rc<crate::owner::signal::OwnerTurnSlot>,
    #[cfg_attr(
        not(feature = "scripted"),
        expect(dead_code, reason = "read by the test controls `scripted` builds")
    )]
    wake_failure: Arc<std::sync::atomic::AtomicBool>,
    pub(crate) state: std::rc::Rc<std::cell::RefCell<HeadlessState>>,
}

/// What the simulated system keeps of drag and drop (ADR-0211): the offers it
/// holds open and the session in flight. The loop holds it as it holds the
/// rest of the simulated system; `drag::headless` plays the sessions over it
/// and is the platform's one data-transfer source over it.
pub(crate) struct OsDrags {
    pub(crate) table: Box<dyn SimulatedOffers>,
    pub(crate) session: Option<OsDragSession>,
    /// The providers behind offers still open at the system, by id, so a
    /// target may fetch after the drop until it concludes it.
    pub(crate) open: FxHashMap<DataTransferId, Rc<std::cell::RefCell<Option<OsDragProvider>>>>,
    /// The answers of a source that reads its data from another process, until
    /// the test has it give them; `None` for one that answers at once.
    pub(crate) held: Option<Vec<HeldAnswer>>,
}

/// An answer the source has and its target waits for.
pub(crate) type HeldAnswer = (TransferCompleter, Result<TransferPayload, TransferError>);

/// One drag session in flight at the simulated system.
#[cfg_attr(
    not(feature = "scripted"),
    expect(dead_code, reason = "read by the test controls `scripted` builds")
)]
pub(crate) struct OsDragSession {
    pub(crate) representations: Arc<[RepresentationDescriptor]>,
    pub(crate) allowed: TransferActions,
    pub(crate) provider: Rc<std::cell::RefCell<Option<OsDragProvider>>>,
    /// Told once how the session ended; absent for a drag from another
    /// application.
    pub(crate) on_end: Option<OsDragEndHook>,
    pub(crate) over: Option<DragOver>,
    /// The offer the drag dropped on a window and the action it resolved to, until its
    /// target concludes it.
    pub(crate) dropped: Option<(DataTransferId, TransferActions)>,
}

/// The window the simulated pointer is over.
#[cfg_attr(
    not(feature = "scripted"),
    expect(dead_code, reason = "read by the test controls `scripted` builds")
)]
pub(crate) struct DragOver {
    pub(crate) window: WindowId,
    pub(crate) offer: DataTransferId,
    pub(crate) feedback: DropFeedback,
    pub(crate) position: Point<f64>,
}

/// The displays the simulated system reports, which the OS may change from
/// any thread, as Linux's display thread does: its controls commit here and
/// wake the owner, which samples it on its next turn.
pub(crate) struct SimulatedDisplays {
    pub(crate) snapshot: DisplaySnapshot,
    /// The failure the next `Platform::display_snapshot` read reports instead
    /// of the snapshot ([`HeadlessDisplayControls::fail_next_read`](crate::testing::HeadlessDisplayControls::fail_next_read)).
    pub(crate) failure: Option<String>,
    /// The windows whose snapshot says where the displays are, each with the
    /// wake that has it read again in an owner turn: what a display change
    /// reaches them through, from any thread, until they close.
    pub(crate) windows: Vec<(WindowId, crate::owner::signal::WindowWake)>,
}

/// The preferences the simulated system reports: unknown until
/// [`HeadlessPlatform::with_preferences`](crate::testing::HeadlessPlatform::with_preferences)
/// or [`HeadlessPreferences::set`](crate::testing::HeadlessPreferences::set).
#[derive(Debug, Default)]
pub(crate) struct SimulatedPreferences {
    pub(crate) values: flui_platform::SystemPreferences,
    /// The failure the next `Platform::preferences` read reports instead of a
    /// value ([`HeadlessPreferences::fail_next_read`](crate::testing::HeadlessPreferences::fail_next_read)).
    pub(crate) failure: Option<String>,
}
pub(crate) struct HeadlessState {
    /// What the simulated system keeps of drag and drop.
    pub(crate) drags: Rc<std::cell::RefCell<OsDrags>>,
    /// When a window opened from now on may start a drag session at the
    /// system; `None`, the default: its windows have no drag source
    /// ([`HeadlessPlatform::with_os_drag`](crate::testing::HeadlessPlatform::with_os_drag)).
    pub(crate) os_drag_start: Option<OsDragStart>,
    /// The desktop's bell, `None` by default
    /// ([`HeadlessPlatform::with_bell`](crate::testing::HeadlessPlatform::with_bell)).
    pub(crate) bell: Option<flui_platform::capability::Bell>,
    pub(crate) owner_signal: Weak<crate::owner::signal::OwnerSignal>,
    pub(crate) owner_turn: std::rc::Weak<crate::owner::signal::OwnerTurnSlot>,
    /// What the platform delivers to the application's handler, which `run`
    /// binds.
    pub(crate) app: Rc<AppDelivery>,
    /// Called when a test changes the keyboard layout.
    pub(crate) layout_callback: std::rc::Rc<crate::owner::layout_callback::LayoutCallback>,
    pub(crate) clipboard: std::rc::Rc<dyn crate::NativeClipboard>,
    is_running: bool,
    /// The windows the platform tracks: the window feature's.
    pub(crate) windows: Rc<dyn TrackedWindows>,
    pub(crate) keyboard_layout: String,
    /// The application's turn deadline as [`HeadlessOwnerTurns::drive_at`]
    /// armed it.
    #[cfg_attr(
        not(feature = "scripted"),
        expect(dead_code, reason = "read by the test controls `scripted` builds")
    )]
    turn_deadline: crate::owner::wake_deadline::TurnDeadline,
    /// Deferred-window-open test mode (see
    /// [`HeadlessPlatform::enable_deferred_window_open`](crate::testing::HeadlessPlatform::enable_deferred_window_open)): when `true`,
    /// `Platform::run` installs `HeadlessDeferredOwnerHooks` instead of
    /// `DirectOwnerHooks`, so `OwnerPlatform::open_window` enqueues into
    /// `pending_opens` and returns `WindowOpen::Pending` instead of
    /// resolving synchronously — exercising the arm a backend that defers a
    /// call after `on_ready` would return.
    deferred_window_open: bool,
    /// Requests enqueued by `HeadlessDeferredOwnerHooks::open_owner_window`
    /// while `deferred_window_open` is set, awaiting a manual
    /// `HeadlessDeferredWindowOpens::resolve_next` call. FIFO order: the
    /// oldest request resolves first.
    pending_opens: Vec<PendingOpen>,
    /// Parked `Platform::request_exit_policy_reevaluation` request
    /// (coalesced). The headless host has no event loop of its own, so the
    /// embedder drives the re-check via [`HeadlessExitReevaluation::drive`],
    /// on a turn of its choosing rather than inside the call that asked.
    exit_reevaluation_requested: Arc<std::sync::atomic::AtomicBool>,
    /// What every window opened from now on offers as its text-store host
    /// ([`HeadlessPlatform::with_text_store_host`](crate::testing::HeadlessPlatform::with_text_store_host)); `None`: push-model.
    pub(crate) text_store_host: Option<TextStoreHostFactory>,
    /// What this backend reports implemented ([`HeadlessPlatform::with_input_availability`](crate::testing::HeadlessPlatform::with_input_availability)).
    pub(crate) input_availability: flui_platform::input::capabilities::InputCapabilities,
    /// Whether this process holds the name a desktop calls the application by
    /// ([`HeadlessPlatform::beside_another_instance`](crate::testing::HeadlessPlatform::beside_another_instance)).
    pub(crate) answers_the_desktop: bool,
    /// The attached input devices, as the table made them
    /// ([`HeadlessHost::devices`]).
    pub(crate) devices: Box<dyn SimulatedDevices>,
    /// The displays this platform reports, which the table lays out
    /// ([`HeadlessHost::displays`]); replaced by
    /// [`HeadlessPlatform::with_displays`](crate::testing::HeadlessPlatform::with_displays) and changed through
    /// [`HeadlessDisplayControls`](crate::testing::HeadlessDisplayControls).
    pub(crate) displays: Arc<CrossThreadMutex<SimulatedDisplays>>,
    /// The channel system notices take to the host; a wake marks every window
    /// opened here stale first.
    pub(crate) notices: Rc<dyn crate::owner::notices::NoticeChannel>,
    /// How many times the host told this platform it released a session end it
    /// had answered with a block.
    pub(crate) session_end_releases: Arc<std::sync::atomic::AtomicUsize>,
    /// How this platform stands in for the session's end: `Hold`, a desktop
    /// that waits for a block, until
    /// [`HeadlessPlatform::with_session_end_support`](crate::testing::HeadlessPlatform::with_session_end_support).
    pub(crate) session_end_support: flui_platform::SessionEndSupport,
    /// The disk root a test gave this platform
    /// ([`HeadlessPlatform::with_data_root`](crate::testing::HeadlessPlatform::with_data_root)):
    /// each application keeps its values under `<root>/roaming/<app>` and
    /// `<root>/local/<app>`. `None`, the default: they stay in `memory`.
    pub(crate) data_root: Option<std::path::PathBuf>,
    /// The values each application on this platform keeps without a root, one
    /// store per application, for as long as the platform lives; never the
    /// user's data directories.
    #[expect(
        clippy::disallowed_types,
        reason = "keyed by the data directories the application supplies"
    )]
    pub(crate) memory:
        std::collections::HashMap<flui_platform::AppDataDir, crate::storage::MemoryStore>,
    /// What `Platform::preferences` reports, which the OS may change from any
    /// thread, as Linux's portal source does.
    pub(crate) preferences: Arc<CrossThreadMutex<SimulatedPreferences>>,
    /// What makes the drag source of a window opened now, as the table names
    /// it ([`HeadlessHost::drag_source`]).
    drag_source: WindowDragSource,
}

impl Drop for HeadlessState {
    /// A request nobody resolved drops its handler here, application code, under the owner's
    /// containment as a resolved window's handler is (ADR-0281).
    fn drop(&mut self) {
        for open in self.pending_opens.drain(..) {
            super::panic_boundary::contain_owner_callback(|| drop(open));
        }
    }
}

/// What makes a window's drag source from the system and the presses the
/// window holds ([`HeadlessHost::drag_source`]).
type WindowDragSource = fn(&HeadlessState, Arc<HeldPresses>) -> Option<Rc<dyn PlatformDragSource>>;

/// What the simulated system tells a window that opens in it: the displays
/// it lays out and the drag source it hands out, read from the system's state
/// so the window names neither feature.
impl HeadlessState {
    /// The display a new window opens on: the primary, or the first when
    /// none is.
    pub(crate) fn window_display(&self) -> Option<DisplayId> {
        let displays = self.displays.lock();
        displays
            .snapshot
            .primary()
            .or_else(|| displays.snapshot.displays().first())
            .map(|display| display.id)
    }

    /// Whether the system holds display `id`.
    pub(crate) fn holds_display(&self, id: DisplayId) -> bool {
        self.displays.lock().snapshot.get(id).is_some()
    }

    /// Display `id` as the system describes it now: its bounds in its own
    /// logical pixels, its place on the simulated desktop (device pixels,
    /// displays laid left to right) and its scale.
    pub(crate) fn display(&self, id: DisplayId) -> Option<flui_platform::DisplayDescription> {
        self.displays.lock().snapshot.get(id).cloned()
    }

    /// The drag source a window opened now hands out, reading the presses
    /// the window holds from `held`.
    pub(crate) fn window_drag_source(
        &self,
        held: Arc<HeldPresses>,
    ) -> Option<Rc<dyn PlatformDragSource>> {
        (self.drag_source)(self, held)
    }
}

impl HeadlessLoop {
    /// The loop of host `H`, whose table makes the displays, the notice
    /// channel and the simulated devices, and whose windows are `windows`, the
    /// window feature's.
    pub(crate) fn new<H: HeadlessHost>(windows: Rc<dyn TrackedWindows>) -> Self {
        let app = Rc::new(AppDelivery::new());
        let state = HeadlessState {
            drags: Rc::new(std::cell::RefCell::new(OsDrags {
                table: H::offers(),
                session: None,
                open: FxHashMap::default(),
                held: None,
            })),
            os_drag_start: None,
            bell: None,
            owner_signal: Weak::new(),
            owner_turn: std::rc::Weak::new(),
            notices: H::notices(&app),
            app,
            layout_callback: std::rc::Rc::default(),
            clipboard: std::rc::Rc::new(MemoryClipboard::new()),
            is_running: false,
            windows,
            keyboard_layout: "en-US".to_string(),
            turn_deadline: crate::owner::wake_deadline::TurnDeadline::default(),
            deferred_window_open: false,
            pending_opens: Vec::new(),
            exit_reevaluation_requested: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            text_store_host: None,
            input_availability: default_input_availability(),
            answers_the_desktop: true,
            devices: H::devices(),
            displays: Arc::new(CrossThreadMutex::new(SimulatedDisplays {
                snapshot: H::displays(),
                failure: None,
                windows: Vec::new(),
            })),
            session_end_releases: Arc::default(),
            session_end_support: flui_platform::SessionEndSupport::Hold,
            data_root: None,
            #[expect(
                clippy::disallowed_types,
                reason = "keyed by the data directories the application supplies"
            )]
            memory: std::collections::HashMap::default(),
            preferences: Arc::default(),
            drag_source: H::drag_source,
        };

        let wake_failure = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let failure = Arc::clone(&wake_failure);
        let platform = Self {
            wake_failure,
            signal: crate::owner::signal::OwnerSignal::new(Arc::new(move || {
                if failure.swap(false, Ordering::AcqRel) {
                    Err(PlatformError::EventLoop {
                        message: "injected headless owner wake failure".into(),
                    })
                } else {
                    Ok(())
                }
            })),
            state: std::rc::Rc::new(std::cell::RefCell::new(state)),
            turn: std::rc::Rc::default(),
        };
        {
            let mut state = platform.state.borrow_mut();
            state.owner_signal = Arc::downgrade(&platform.signal);
            state.owner_turn = std::rc::Rc::downgrade(&platform.turn);
        }
        platform
    }

    pub(crate) fn with_state<F, R>(&self, f: F) -> R
    where
        F: FnOnce(&mut HeadlessState) -> R,
    {
        let mut state = self.state.borrow_mut();
        f(&mut state)
    }
}

/// Stop the platform and tell the application's handler it quits; the
/// delivery hears the quit once per run. The signal, when there is one,
/// closes first.
fn finish_quit(state: &std::cell::RefCell<HeadlessState>) {
    let (signal, turn, app, pending_opens) = {
        let mut state = state.borrow_mut();
        state.is_running = false;
        (
            state.owner_signal.upgrade(),
            state.owner_turn.upgrade(),
            Rc::clone(&state.app),
            std::mem::take(&mut state.pending_opens),
        )
    };
    if let Some(signal) = signal {
        signal.close();
    }
    // The application's wake callback and any unresolved deferred opens are
    // dropped with the state released: their captures' destructors may call
    // back into this platform.
    if let Some(turn) = turn {
        turn.clear();
    }
    for pending in pending_opens {
        crate::owner::panic_boundary::contain_owner_callback(|| drop(pending));
    }
    // A terminal failure the run parked (an exit policy that panicked) is
    // the first: it resumes here, after the quit was delivered, ahead of the
    // quit's own panic.
    let mut failure = flui_foundation::panic::FirstPanic::new();
    if let CallOutcome::Panicked(quit) = app.quit_requested() {
        failure.record(quit.into_payload());
    }
    app.release();
    app.resume_after_run(failure);
}

/// Ask the application's handler whether the platform may quit now that no
/// window is tracked, and quit when it may. With no handler bound it never
/// quits.
///
/// The handler runs with the state lock released: it drops removed UI runtime
/// state, whose destructors may call back into this platform (a dispose hook
/// opening another window, say). Emptiness is checked before the question and
/// again before quitting, so a window opened meanwhile — by the handler itself
/// too — keeps the platform running. `true` when it quit.
pub(crate) fn consult_exit_policy(state: &std::cell::RefCell<HeadlessState>) -> bool {
    let app = {
        let state = state.borrow_mut();
        if !state.windows.is_empty() {
            return false;
        }
        Rc::clone(&state.app)
    };
    // `false` with no handler, not `true`: a headless platform before or
    // after its run never quits on its own, the opposite of the desktop
    // hosts, whose loop ends with its last window when nothing says
    // otherwise.
    let allowed = app
        .exit_policy()
        .or_resume(ExitAnswer::HostDecides)
        .ends_loop(false);
    if !allowed || !state.borrow_mut().windows.is_empty() {
        // The answer is carried out (the platform keeps running); a policy
        // that panicked resumes into the caller now, the headless run's
        // Rust frame.
        app.resume_terminal();
        return false;
    }
    finish_quit(state);
    true
}

/// The headless platform's owner-turn handles: taken before [`Platform::run`]
/// consumes it.
#[cfg(feature = "scripted")]
impl<H: Host<Loop = HeadlessLoop>> HostPlatform<H> {
    /// Obtain the manual owner-turn driver before `run` consumes this platform.
    #[must_use]
    pub fn owner_turns(&self) -> HeadlessOwnerTurns {
        let owner = self.owner();
        HeadlessOwnerTurns {
            signal: Arc::downgrade(&owner.signal),
            wake_failure: Arc::downgrade(&owner.wake_failure),
            state: std::rc::Rc::downgrade(&owner.state),
            turn: std::rc::Rc::downgrade(&owner.turn),
            owner_affinity: std::marker::PhantomData,
        }
    }

    /// A probe/drive handle for `Platform::request_exit_policy_reevaluation`
    /// requests, valid across `Platform::run` (which consumes the boxed
    /// platform) — the same take-a-handle-before-run shape as
    /// [`Self::enable_deferred_window_open`]. See
    /// [`HeadlessExitReevaluation`].
    #[must_use]
    pub fn exit_reevaluation(&self) -> HeadlessExitReevaluation {
        HeadlessExitReevaluation {
            state: std::rc::Rc::downgrade(&self.owner().state),
        }
    }

    /// Switches this platform's `OwnerPlatform::open_window` behavior from
    /// the default synchronous `Ready` resolution to the deferred
    /// `Pending` arm a backend that defers a call after
    /// `on_ready` would return — a test-only seam for exercising Pending-arm completion
    /// paths (e.g. `flui-app`'s main window) without a real
    /// event loop. Must be called before [`Platform::run`]; the returned
    /// [`HeadlessDeferredWindowOpens`] resolves each request in FIFO order,
    /// on demand, via [`HeadlessDeferredWindowOpens::resolve_next`].
    #[must_use]
    pub fn enable_deferred_window_open(&self) -> HeadlessDeferredWindowOpens {
        self.owner()
            .with_state(|state| state.deferred_window_open = true);
        HeadlessDeferredWindowOpens {
            state: std::rc::Rc::downgrade(&self.owner().state),
        }
    }
}

impl std::fmt::Debug for HeadlessLoop {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HeadlessLoop").finish_non_exhaustive()
    }
}

impl host::Loop for HeadlessLoop {
    fn run(
        self: Rc<Self>,
        platform: Rc<dyn Platform>,
        handler: Rc<dyn AppHandler>,
    ) -> Result<(), PlatformError> {
        tracing::info!("Starting headless platform (no event loop)");

        let state_handle = std::rc::Rc::clone(&self.state);
        let signal = Arc::clone(&self.signal);
        signal.bind_owner();
        struct BootstrapGuard(
            Option<(
                Arc<crate::owner::signal::OwnerSignal>,
                std::rc::Rc<crate::owner::signal::OwnerTurnSlot>,
            )>,
        );
        impl Drop for BootstrapGuard {
            fn drop(&mut self) {
                if let Some((signal, turn)) = self.0.take() {
                    signal.close_in(&turn);
                }
            }
        }
        let mut bootstrap_guard =
            BootstrapGuard(Some((Arc::clone(&signal), std::rc::Rc::clone(&self.turn))));

        self.with_state(|state| {
            state.is_running = true;
        });

        // Default: no owner lane on this backend, every
        // `OwnerPlatform::open_window` call creates directly and is always
        // `Ready` (ADR-0039 §1). "For the loop's life" means "until the
        // value is dropped" here, since `run` returns immediately (ADR-0039
        // §1) -- there is no later point on this thread to defer to. Test
        // mode (`enable_deferred_window_open`) opts into the `Pending` arm
        // instead, so a probe can exercise the completion path of a backend
        // that defers, without a real event loop.
        let (deferred_window_open, exit_flag) = {
            let state = state_handle.borrow();
            (
                state.deferred_window_open,
                Arc::clone(&state.exit_reevaluation_requested),
            )
        };
        let immediate_exit: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            exit_flag.store(true, Ordering::Release);
        });
        let owner_thread = thread::current().id();

        let hooks: Rc<dyn OwnerHooks> = if deferred_window_open {
            signal.serve_platform_in(&self.turn, &platform, immediate_exit);
            Rc::new(HeadlessDeferredOwnerHooks {
                state: state_handle,
                signal: Arc::clone(&signal),
                turn: std::rc::Rc::clone(&self.turn),
                owner_thread,
            })
        } else {
            Rc::new(DirectOwnerHooks::with_signal(
                Rc::clone(&platform),
                Arc::clone(&signal),
                &self.turn,
                immediate_exit,
            ))
        };

        // In headless mode, just run the bootstrap and return immediately. A
        // failed bootstrap has nowhere else to go on this backend since there
        // is no loop to keep running with a half-built app -- propagate
        // straight out of `run`. The handler stays bound for the platform's
        // life: a test reports to it after `run` returned.
        let app = Rc::clone(&self.state.borrow().app);
        app.bind(handler, &platform, &hooks);
        if let Err(error) = app.ready(OwnerPlatform::new(platform, hooks)) {
            self.with_state(|state| state.is_running = false);
            signal.close();
            app.release();
            return Err(PlatformError::bootstrap(error));
        }
        if let Err(error) = signal.start() {
            self.with_state(|state| state.is_running = false);
            signal.close();
            app.release();
            return Err(PlatformError::EventLoop {
                message: error.to_string(),
            });
        }

        bootstrap_guard.0 = None;
        tracing::info!("Headless platform ready");
        Ok(())
    }

    fn quit(&self) {
        self.signal.close();
        tracing::info!("Quitting headless platform");
        // The handler and its captures' destructors may re-enter the
        // platform. Matches the close/reevaluation quit paths.
        finish_quit(&self.state);
    }

    fn request_exit_policy_reevaluation(&self) {
        // Park only (coalesced): the headless host has no event loop, so the
        // re-check runs when the embedder calls
        // `HeadlessExitReevaluation::drive` — see that method's doc.
        self.with_state(|state| {
            state
                .exit_reevaluation_requested
                .store(true, Ordering::Release);
        });
    }
}

/// What the desktop around the headless platform has.
#[cfg(feature = "scripted")]
impl<H: Host<Loop = HeadlessLoop>> HostPlatform<H> {
    /// Give the desktop a bell, as an X server has one. Without it the
    /// platform has none.
    #[must_use]
    pub fn with_bell(self, bell: flui_platform::capability::Bell) -> Self {
        self.owner().with_state(|state| state.bell = Some(bell));
        self
    }
}

impl host::Launch for HeadlessLoop {
    /// Only a page has an origin.
    fn page_origin(&self) -> Option<String> {
        None
    }

    fn answers_the_desktop(&self) -> bool {
        self.with_state(|state| state.answers_the_desktop)
    }

    fn launch_value(&self, key: flui_platform::LaunchKey) -> Option<String> {
        host::environment_launch_value(key)
    }

    fn bell(&self) -> Option<flui_platform::capability::Bell> {
        self.with_state(|state| state.bell.clone())
    }
}

/// What the headless backend implements unless a test says otherwise.
const fn default_input_availability() -> flui_platform::input::capabilities::InputCapabilities {
    use flui_platform::Availability::Native;
    flui_platform::input::capabilities::InputCapabilities::builder()
        .pen(Native)
        .precise_scroll(Native)
        .trackpad_gestures(Native)
        .touchpad_hold(Native)
        .touchpad_swipe(Native)
        .system_gesture_exclusion(Native)
        .window_move(Native)
        .window_resize(Native)
        .caption_buttons(Native)
        .build()
}

/// [`OwnerHooks`] for the headless backend's deferred-open test mode
/// (installed by `Platform::run` in place of `DirectOwnerHooks` when
/// [`HeadlessPlatform::enable_deferred_window_open`](crate::testing::HeadlessPlatform::enable_deferred_window_open) was called first).
/// Exercises the `WindowOpen::Pending` arm of the owner-lane contract
/// without needing a real event loop: every `open_owner_window` call
/// enqueues a [`ClaimSlot`] request into `HeadlessState::pending_opens`
/// instead of creating synchronously, and
/// [`HeadlessDeferredWindowOpens::resolve_next`] completes the oldest one on
/// demand.
/// A deferred open waiting for [`HeadlessDeferredWindowOpens::resolve_next`]:
/// where its window goes, its options, and its handler, which stays on the
/// owner thread that made it.
#[cfg_attr(
    not(feature = "scripted"),
    expect(dead_code, reason = "read by the test controls `scripted` builds")
)]
pub(crate) struct PendingOpen {
    slot: ClaimSlot<OpenWindowResult>,
    options: WindowOptions,
    handler: Rc<dyn WindowHandler>,
}

struct HeadlessDeferredOwnerHooks {
    signal: Arc<crate::owner::signal::OwnerSignal>,
    turn: std::rc::Rc<crate::owner::signal::OwnerTurnSlot>,
    state: std::rc::Rc<std::cell::RefCell<HeadlessState>>,
    owner_thread: ThreadId,
}

impl OwnerHooks for HeadlessDeferredOwnerHooks {
    fn on_wake(&self, callback: Box<dyn FnMut()>) {
        self.signal.register_in(&self.turn, callback);
    }

    fn open_owner_window(
        &self,
        options: WindowOptions,
        handler: Rc<dyn WindowHandler>,
    ) -> Result<WindowOpen, OpenWindowError> {
        // No wake-worthy event loop to notify on abandonment (this backend
        // never parks a real loop on the request) -- see `claim_slot`'s own
        // doc for why a no-op wake is the correct choice for a generic
        // caller like this one.
        if !self.signal.accepting() {
            crate::owner::call_point::retire(Some(handler));
            return Err(OpenWindowError::OwnerGone {
                rejected: Some(Box::new(options)),
            });
        }
        if let Err(exhausted) = self.turn.owner_id() {
            crate::owner::call_point::retire(Some(handler));
            return Err(OpenWindowError::IdsExhausted(exhausted));
        }
        let mut abandoned = Vec::new();
        let mut options_slot = Some(options);
        let mut handler_slot = Some(handler);
        let outcome = {
            let mut state = self.state.borrow_mut();
            if state.pending_opens.len() >= crate::owner::signal::OPEN_LANE_CAPACITY {
                let mut retained = Vec::with_capacity(state.pending_opens.len());
                for pending in std::mem::take(&mut state.pending_opens) {
                    if pending.slot.is_abandoned() {
                        abandoned.push(pending);
                    } else {
                        retained.push(pending);
                    }
                }
                state.pending_opens = retained;
            }
            if state.pending_opens.len() >= crate::owner::signal::OPEN_LANE_CAPACITY {
                Err(OpenWindowError::LaneFull {
                    capacity: crate::owner::signal::OPEN_LANE_CAPACITY,
                    rejected: Box::new(options_slot.take().expect("options present")),
                })
            } else {
                let (slot, handle) = claim_slot::<OpenWindowResult>(Arc::new(|| {}));
                state.pending_opens.push(PendingOpen {
                    slot,
                    options: options_slot.take().expect("options present"),
                    handler: handler_slot.take().expect("handler present"),
                });
                Ok(WindowOpen::Pending(PendingWindow::new(
                    handle,
                    self.owner_thread,
                )))
            }
        };
        for pending in abandoned {
            crate::owner::panic_boundary::contain_owner_callback(|| drop(pending));
        }
        crate::owner::call_point::retire(handler_slot);
        outcome
    }

    fn opened_window(&self, opened: &crate::owner::OpenedWindow) -> Option<Rc<dyn HostWindow>> {
        self.turn.opened_window(opened)
    }

    fn transport(&self) -> Arc<dyn ProxyTransport> {
        Arc::new(crate::owner::signal::SignalTransport::new(&self.signal))
    }
}

/// Deterministic headless owner-turn driver. `run` returning does not close it.
#[derive(Clone)]
#[cfg(feature = "scripted")]
pub struct HeadlessOwnerTurns {
    wake_failure: Weak<std::sync::atomic::AtomicBool>,
    owner_affinity: std::marker::PhantomData<std::rc::Rc<()>>,
    signal: Weak<crate::owner::signal::OwnerSignal>,
    turn: std::rc::Weak<crate::owner::signal::OwnerTurnSlot>,
    state: std::rc::Weak<std::cell::RefCell<HeadlessState>>,
}
#[cfg(feature = "scripted")]
static_assertions::assert_not_impl_any!(HeadlessOwnerTurns: Send, Sync);
#[cfg(feature = "scripted")]
impl std::fmt::Debug for HeadlessOwnerTurns {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HeadlessOwnerTurns").finish_non_exhaustive()
    }
}
#[cfg(feature = "scripted")]
impl HeadlessOwnerTurns {
    /// Inject one physical notification failure for deterministic recovery tests.
    /// The following post succeeds normally; this does not close the owner.
    pub fn fail_next_wake(&self) {
        if let Some(failure) = self.wake_failure.upgrade() {
            failure.store(true, Ordering::Release);
        }
    }
    /// Whether the platform still runs: `false` once it quit, or once it is
    /// gone.
    #[must_use]
    pub fn is_running(&self) -> bool {
        self.state
            .upgrade()
            .is_some_and(|state| state.borrow_mut().is_running)
    }

    /// Perform one owner turn, including a pending explicit quit. No worker callback execution.
    pub fn drive(&self) {
        let Some(signal) = self.signal.upgrade() else {
            return;
        };
        assert_eq!(
            signal.owner(),
            thread::current().id(),
            "headless owner turn must run on its owner"
        );
        let Some(turn) = self.turn.upgrade() else {
            return;
        };
        if signal.drive_in(&turn) {
            signal.close();
            if let Some(state) = self.state.upgrade() {
                finish_quit(&state);
            }
        }
    }

    /// The turn a desktop loop's idle wait gives when it wakes at `now`: the
    /// application's turn deadline (`AppHandler::turn_deadline`) is asked
    /// and, when it is due by `now`, gives the owner its turn, by the rule the
    /// native loops deliver it by: that turn serves every deadline not later
    /// than `now`, so an instant it served is not delivered again. Then one
    /// owner turn runs, as [`drive`](Self::drive) runs it. A test passes the
    /// time of its manual clock, so a deadline is served with no real wait.
    pub fn drive_at(&self, now: web_time::Instant) {
        let (Some(state), Some(signal)) = (self.state.upgrade(), self.signal.upgrade()) else {
            return;
        };
        // The handler is asked with no borrow of the state held.
        let app = Rc::clone(&state.borrow().app);
        let answer = if signal.accepting() {
            app.turn_deadline().or_resume(None)
        } else {
            None
        };
        let due = {
            let mut state = state.borrow_mut();
            let _: Option<web_time::Instant> = state.turn_deadline.arm(answer);
            state.turn_deadline.take_due(now)
        };
        if due {
            let _ = signal.wake();
        }
        self.drive();
    }

    /// The turn deadline the application asks for now
    /// (`AppHandler::turn_deadline`), as a desktop loop asks it before it
    /// waits: what a test advances its manual clock to before
    /// [`drive_at`](Self::drive_at).
    #[must_use]
    pub fn turn_deadline(&self) -> Option<web_time::Instant> {
        let state = self.state.upgrade()?;
        let app = Rc::clone(&state.borrow().app);
        app.turn_deadline().or_resume(None)
    }
}

/// Probe/drive handle for parked
/// `Platform::request_exit_policy_reevaluation` requests on the headless
/// host — obtained via [`HeadlessPlatform::exit_reevaluation`](crate::testing::HeadlessPlatform::exit_reevaluation) BEFORE
/// `Platform::run` consumes the platform. The headless host has no event
/// loop of its own, so the owner-thread half of a re-evaluation request (the
/// owner loop's control arm) is driven explicitly by the
/// embedding test through [`drive`](Self::drive).
#[cfg(feature = "scripted")]
pub struct HeadlessExitReevaluation {
    state: std::rc::Weak<std::cell::RefCell<HeadlessState>>,
}

#[cfg(feature = "scripted")]
impl std::fmt::Debug for HeadlessExitReevaluation {
    // Manual impl: `HeadlessState` carries no blanket `Debug`.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HeadlessExitReevaluation")
            .field("platform_alive", &(self.state.upgrade().is_some()))
            .finish()
    }
}

#[cfg(feature = "scripted")]
impl HeadlessExitReevaluation {
    /// Whether a re-evaluation request is parked, awaiting
    /// [`drive`](Self::drive) — the bounded-wait probe for tests
    /// observing a request that originated on a worker thread. `false`
    /// once the platform is gone.
    #[must_use]
    pub fn requested(&self) -> bool {
        let Some(state) = self.state.upgrade() else {
            return false;
        };
        let requested = state
            .borrow()
            .exit_reevaluation_requested
            .load(Ordering::Acquire);
        drop(state);
        requested
    }

    /// Runs the owner-thread half of a parked re-evaluation request: if
    /// one is parked AND no window is tracked, consult the exit-policy
    /// hook exactly as the window-close path does
    /// (`HeadlessHostWindow::notify_closed`, including its "no hook -> never
    /// quit" headless default and its call outside the lock) and quit if
    /// the hook now allows it. Returns `true` iff a quit was actually
    /// issued.
    ///
    /// Call on the thread that owns the platform's runtime state (in a
    /// test: the test thread) — the whole reason requests park instead of
    /// running inline is that the requesting worker thread's own
    /// thread-local runtime state is the WRONG state for the hook to
    /// consult.
    ///
    /// # Why the request is consumed even when a window remains
    ///
    /// This reads like the lost-wakeup shape — clear the flag, then discover
    /// the work cannot be done — and it is not, because the request *is*
    /// answered: it asks "can we exit now?", a tracked window makes that a
    /// definite no, and the only thing that empties the registry is a close,
    /// which consults the hook on its own path. There is no state reachable
    /// from here where dropping the request loses an exit.
    ///
    /// That argument rests on one thing: `windows` being non-empty means a
    /// window is genuinely open. A deferred close — parked, so the window is
    /// still tracked but no longer open — would break it, and then this must
    /// become check-then-consume.
    pub fn drive(&self) -> bool {
        let Some(platform_state) = self.state.upgrade() else {
            return false;
        };
        {
            let state = platform_state.borrow();
            if !state
                .exit_reevaluation_requested
                .swap(false, Ordering::AcqRel)
            {
                return false;
            }
        }
        // The hook is not one-shot: a veto leaves it in place for the next
        // consult (same rule as `HeadlessHostWindow::notify_closed`).
        consult_exit_policy(&platform_state)
    }
}

/// Test handle returned by [`HeadlessPlatform::enable_deferred_window_open`](crate::testing::HeadlessPlatform::enable_deferred_window_open)
/// — resolves the oldest still-pending deferred window-open request,
/// completing the [`PendingWindow`] a `HeadlessDeferredOwnerHooks` call
/// returned. `Weak`: this handle must never keep the platform state alive
/// past the platform's own lifetime (same rationale as
/// `HeadlessHostWindow::platform_state`).
#[cfg(feature = "scripted")]
pub struct HeadlessDeferredWindowOpens {
    state: std::rc::Weak<std::cell::RefCell<HeadlessState>>,
}

#[cfg(feature = "scripted")]
impl std::fmt::Debug for HeadlessDeferredWindowOpens {
    // Manual impl: `HeadlessState` carries no blanket `Debug` (its own
    // `windows`/`handlers` fields don't derive it either).
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HeadlessDeferredWindowOpens")
            .field("platform_alive", &(self.state.upgrade().is_some()))
            .finish()
    }
}

#[cfg(feature = "scripted")]
impl HeadlessDeferredWindowOpens {
    /// Resolves the oldest still-pending deferred open by constructing a
    /// real headless window and delivering it through that request's
    /// [`ClaimSlot`] — the same registration/activation/`Created`-event
    /// bookkeeping the synchronous `Platform::open_window` path performs
    /// (`HeadlessWindows::open`), so a test cannot tell the two paths apart
    /// except by timing. Returns the same window handle that was delivered
    /// (a real, live [`PlatformWindow`](flui_platform::PlatformWindow) a test can drive further — including
    /// a genuine `.close()` — since the whole point of this test seam is
    /// that nothing else in the framework hands that handle back once a
    /// request defers), or `None` if there was nothing pending (the platform
    /// was dropped, or every request so far has already been resolved), when
    /// the platform refused the open, whose requester hears the refusal, or
    /// when the call is not on the owner thread whose handler the oldest
    /// request carries, which it leaves pending. The window's handler hears the
    /// capability snapshot before this returns.
    pub fn resolve_next(&self) -> Option<Rc<dyn HostWindow>> {
        let platform_state = self.state.upgrade()?;

        // Pop the request and build its window under one lock acquisition,
        // then deliver OUTSIDE the lock (same discipline `HeadlessHostWindow::
        // notify_closed` uses) -- `deliver`'s injected wake callback is a
        // no-op here, but a future caller reusing this pattern must not
        // rely on that.
        let mut retired_handler = None;
        let outcome = {
            let mut state = platform_state.borrow_mut();
            if state.pending_opens.is_empty() {
                return None;
            }
            let PendingOpen {
                slot,
                options,
                handler,
            } = state.pending_opens.remove(0);
            let mut handler_slot = Some(handler);
            let turn = state.owner_turn.upgrade();
            let owner_id = match turn.as_ref().map(|turn| turn.owner_id()).transpose() {
                Ok(owner_id) => Ok((slot, owner_id)),
                Err(exhausted) => {
                    retired_handler = handler_slot.take();
                    Err((slot, OpenWindowError::IdsExhausted(exhausted)))
                }
            };
            match owner_id {
                Ok((slot, owner_id)) => {
                    let windows = Rc::clone(&state.windows);
                    let opened = Rc::clone(&windows).open(
                        &mut state,
                        std::rc::Rc::downgrade(&platform_state),
                        options,
                        &mut handler_slot,
                    );
                    retired_handler = handler_slot;
                    match opened {
                        Ok(window) => {
                            windows.keep_deferred(&window);
                            let recorded = match (turn, owner_id) {
                                (Some(turn), Some(owner_id)) => {
                                    Some(turn.record_opened_window(owner_id, Rc::clone(&window)))
                                }
                                _ => None,
                            };
                            Ok((slot, window, recorded))
                        }
                        Err(refused) => Err((slot, refused)),
                    }
                }
                Err(refused) => Err(refused),
            }
        };
        crate::owner::call_point::retire(retired_handler);
        let (slot, window, recorded) = match outcome {
            Ok(opened) => opened,
            Err((slot, refused)) => {
                // A requester that abandoned the request has nothing to hear.
                let _abandoned = slot.deliver(Err(refused));
                return None;
            }
        };
        // The lock is released: the handler hears its window's capabilities
        // before anything later.
        window.delivery().deliver_capability_snapshot();

        // The requester may have already abandoned the request (dropped its
        // `PendingWindow` before this call) -- `deliver`'s `Err` hands the
        // freshly created window back so it is dropped/unwound instead of
        // silently leaking a window nothing will ever claim. Either way this
        // method still returns the SAME window handle to its own caller: a
        // test driving `resolve_next` directly (rather than through a real
        // `PendingWindow`) legitimately wants it regardless of whether some
        // OTHER requester abandoned their own claim to it.
        if let Some(opened) = recorded
            && let Err(_unclaimed) = slot.deliver(Ok(opened))
        {
            tracing::debug!(
                "resolved a deferred window open whose PendingWindow was \
                 already abandoned by the requester; the created headless window \
                 is still handed back to resolve_next's own caller"
            );
        }
        Some(window)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::Loop as _;
    use crate::owner::notices::testing::NoNotices;

    /// A host with no display, notice or device, for a loop whose test reads
    /// none of them.
    struct EmptyHost;

    impl HeadlessHost for EmptyHost {
        fn displays() -> DisplaySnapshot {
            DisplaySnapshot::empty()
        }

        fn notices(_: &Rc<AppDelivery>) -> Rc<dyn crate::owner::notices::NoticeChannel> {
            Rc::new(NoNotices)
        }

        fn devices() -> Box<dyn SimulatedDevices> {
            Box::new(NoDevices)
        }

        fn offers() -> Box<dyn SimulatedOffers> {
            Box::new(crate::drag::offers::OfferTable::default())
        }

        fn drag_source(
            _: &HeadlessState,
            _: Arc<HeldPresses>,
        ) -> Option<Rc<dyn flui_platform::transfer::drag::PlatformDragSource>> {
            None
        }
    }

    /// A system no device attaches to.
    struct NoDevices;

    impl SimulatedDevices for NoDevices {
        fn attach(
            &mut self,
            _: flui_platform::input::pointer::PointerKind,
            _: flui_platform::EventTime,
        ) -> Option<flui_platform::input::pointer::PointerDeviceChange> {
            None
        }

        fn remove(
            &mut self,
            _: flui_platform::input::pointer::DeviceId,
            _: flui_platform::EventTime,
        ) -> Option<flui_platform::input::pointer::PointerDeviceChange> {
            None
        }

        fn present(&self) -> flui_platform::input::capabilities::PointerKindSet {
            flui_platform::input::capabilities::PointerKindSet::empty()
        }
    }

    /// No window, for a loop whose test opens none.
    struct NoWindows;

    impl OpenWindows for NoWindows {
        fn is_empty(&self) -> bool {
            true
        }
    }

    impl TrackedWindows for NoWindows {
        fn open(
            self: Rc<Self>,
            _: &mut HeadlessState,
            _: std::rc::Weak<std::cell::RefCell<HeadlessState>>,
            _: WindowOptions,
            _: &mut Option<Rc<dyn WindowHandler>>,
        ) -> Result<Rc<dyn HostWindow>, OpenWindowError> {
            unreachable!("the test opens no window")
        }

        fn keep_deferred(&self, _: &Rc<dyn HostWindow>) {
            unreachable!("the test opens no window")
        }

        fn deliveries_of_all(&self) -> Vec<Rc<WindowDelivery>> {
            Vec::new()
        }

        fn delivery_of(&self, _: WindowId) -> Option<Rc<WindowDelivery>> {
            None
        }
    }

    /// The quit reaches the handler once, outside the state lock, and a quit
    /// the handler issues from inside it is the same quit.
    #[test]
    fn explicit_quit_reenters_and_reaches_the_handler_outside_the_state_lock() {
        use std::cell::Cell;

        use crate::owner::app_delivery::testing::{AppCall, AppLog, bind};

        let platform = Rc::new(HeadlessLoop::new::<EmptyHost>(Rc::new(NoWindows)));
        platform.state.borrow_mut().is_running = true;
        let app = AppLog::new();
        let delivery = Rc::clone(&platform.state.borrow().app);
        let run = bind(delivery, app.clone());
        run.delivery.ready(run.owner()).expect("bootstrap");
        let unlocked = Rc::new(Cell::new(false));
        let (seen, reentered) = (Rc::clone(&unlocked), Rc::clone(&platform));
        app.react(move |call, _| {
            if call == AppCall::Quit {
                seen.set(reentered.state.try_borrow_mut().is_ok());
                reentered.quit();
            }
        });
        platform.quit();
        platform.quit();
        assert_eq!(app.calls(), [AppCall::Ready, AppCall::Quit]);
        assert!(
            unlocked.get(),
            "the handler heard the quit outside the state lock"
        );
        assert!(!platform.state.borrow().is_running);
        run.delivery.release();
    }
}
