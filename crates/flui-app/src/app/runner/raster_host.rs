//! The loop's raster host (ADR-0305 §12): one [`RasterExecutor`] over the
//! application's one GPU context, a slot for each window that draws, turned
//! inline on the owner thread or on its own raster thread (ADR-0305 §10).
//!
//! The first window to attach places the executor: its surface picks the
//! adapter (ADR-0305 §2). Every later window is a slot on the same device.
//! Inline, a frame is sent to the window's slot and the executor turns at
//! once, so the frame's verdict is in hand before the UI runtime's frame
//! transaction returns. A frame dispatched while the host is already turning
//! (a platform callback re-entering from inside the GPU work) is answered
//! [`SubmitVerdict::Retry`](flui_runtime::sink::SubmitVerdict::Retry) and keeps its work for the next wake. Threaded,
//! the frame is answered queued and settles later: the thread's wake asks
//! every window for a frame, and each window's wake drains its own slot's
//! settlements into its UI runtime ([`RasterSlot::settle`]).
//!
//! The host also keeps what only the owner knows about each slot: the size
//! it last sent, what the window's surfaces are made over, the version on
//! screen that damage is measured from, and the presentation's external
//! textures, whose updates ride each frame. A frame is stamped with the
//! configuration generation the executor's record requires at that moment.

#[cfg(not(target_arch = "wasm32"))]
use std::cell::RefCell;
use std::num::NonZeroUsize;
#[cfg(not(target_arch = "wasm32"))]
use std::rc::Rc;
use std::sync::Arc;

use web_time::Instant;

use flui_engine::{
    Error as EngineError, RasterExecutor, RasterPlacement, RasterSender, SurfaceFactory,
    executor::StepOutcome,
    executor::{
        PainterEpoch, RasterBackend, RasterOutcome, RasterSendError, SlotId, SlotSize,
        SlotVisibility, Ticks,
    },
    surface::SurfaceState,
};
use flui_foundation::geometry::DeviceSize;
use flui_foundation::panic::FirstPanic;
use flui_foundation::sync::CrossThreadMutex;
use flui_foundation::{FrameEpoch, PresentationAddress};
use flui_layer::{DamageBaseline, DamageMode, SurfaceKey, TrackTime};
use flui_platform::{DisplayColor, FramePacing, RedrawRequester, SubpixelOrder, SurfaceTarget};
use flui_runtime::sink::{TracksDrawn, TracksRedraw};

/// Which backend the loop's executor is placed on.
#[derive(Clone, Default)]
pub(crate) enum RasterFactory {
    /// The application's GPU context, bootstrapped on the first window.
    #[default]
    Gpu,
    /// A GPU-free stand-in, for an application run on the headless platform.
    #[cfg(all(
        feature = "testing",
        not(any(target_os = "android", target_os = "ios", target_arch = "wasm32"))
    ))]
    StandIn(super::stand_in_renderer::StandInRenderers),
    /// The engine's scripted slots, which record what each command asked,
    /// for this module's tests.
    #[cfg(all(test, feature = "testing"))]
    Scripted(flui_engine::testing::ScriptedSlots),
}

impl std::fmt::Debug for RasterFactory {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Gpu => f.write_str("Gpu"),
            #[cfg(all(
                feature = "testing",
                not(any(target_os = "android", target_os = "ios", target_arch = "wasm32"))
            ))]
            Self::StandIn(_) => f.write_str("StandIn"),
            #[cfg(all(test, feature = "testing"))]
            Self::Scripted(_) => f.write_str("Scripted"),
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod bounded_wait;
mod device_reports;
#[cfg(not(target_arch = "wasm32"))]
mod device_return;
mod executor_turn;
mod frame_submit;
mod popup_slots;
mod programs;
mod raster_slot;
mod shared_host;
pub(super) mod slot_lifecycle;
mod slot_surface;
mod snapshot;
#[cfg(not(target_arch = "wasm32"))]
mod thread_link;
pub(crate) use device_reports::DeviceReports;
pub(crate) use programs::HostPrograms;
pub(crate) use raster_slot::RasterSlot;
#[cfg(all(test, feature = "testing"))]
use raster_slot::SlotFrame;
#[cfg(not(any(target_os = "android", target_os = "ios", target_arch = "wasm32")))]
pub(crate) use raster_slot::ThreadSettled;
pub(crate) use shared_host::SharedRasterHost;
#[cfg(not(target_arch = "wasm32"))]
use thread_link::{SlotWait, ThreadLink};

/// What a window's slot on a retired executor leaves to its next one.
#[derive(Default)]
struct CarriedSlot {
    /// The textures it kept.
    textures: flui_layer::TextureUpdates,
    /// The ticks of its motion tracks, those of the slots before it among them.
    ticks: flui_layer::TrackTicks,
}

/// The executor, once placed, and every window's slot on it.
#[derive(Default)]
pub(crate) struct RasterHost {
    factory: RasterFactory,
    placement: RasterPlacement,
    memory_budget: Option<u64>,
    placed: Option<PlacedExecutor>,
    /// The report of the placed executor's device, which the application's
    /// handle reads, shared with the [`SharedRasterHost`].
    device_reports: DeviceReports,
    /// Fragment programs registered before or during the run, shared with
    /// [`SharedRasterHost`] and the application handle.
    programs: HostPrograms,
    /// The first panic caught while syncing host-wide state during a turn where
    /// no inline slot owned it; transferred to [`SharedRasterHost`] once its
    /// borrow is released.
    deferred_panic: FirstPanic,
    /// What each window's slot leaves of an executor its owner retired, for
    /// the slot attached for it next (the web, ADR-0305 §8).
    carried: rustc_hash::FxHashMap<PresentationAddress, CarriedSlot>,
    /// The slots and surfaces a raster thread is to let go of, which the shared host waits for
    /// once its borrow is released.
    #[cfg(not(target_arch = "wasm32"))]
    leaving: Vec<SlotWait>,
    /// The windows a death an attach found wakes, once the shared host's
    /// borrow is released (ADR-0305 §9).
    #[cfg(not(target_arch = "wasm32"))]
    death_wake: Option<Redraws>,
    /// What a window's detach needs of the raster thread when this host is
    /// busy, shared with the [`SharedRasterHost`].
    #[cfg(not(target_arch = "wasm32"))]
    link: Rc<RefCell<ThreadLink>>,
    /// Snapshot callbacks ready to be invoked once `SharedRasterHost` releases
    /// its borrow of `RasterHost` (ADR-0472 §1, ADR-0287).
    snapshot_deliveries: Vec<snapshot::SnapshotDelivery>,
    /// Windows that need a redraw for a `keep_image` snapshot retry, woken
    /// once `SharedRasterHost` releases its borrow of `RasterHost`.
    snapshot_redraws: Vec<Arc<dyn RedrawRequester>>,
}

struct PlacedExecutor {
    executor: Executor,
    sender: RasterSender,
    surfaces: SurfaceFactory,
    slots: rustc_hash::FxHashMap<PresentationAddress, HostSlot>,
    /// The popups of those windows that have a surface, in the order they got it.
    popups: Vec<popup_slots::PopupSlot>,
    /// Scratch for a slot's settlements, kept between frames.
    settlements: Vec<RasterOutcome>,
    /// The windows a raster thread's settlement wakes: every attached
    /// window's redraw requester, read by the thread's wake.
    redraws: Redraws,
    /// The return of a device the executor gave up on (ADR-0602).
    #[cfg(not(target_arch = "wasm32"))]
    device_return: device_return::DeviceReturn,
    /// The working vectors of a texture frame's damage, kept between
    /// frames.
    texture_damage: flui_layer::RedrawScratch,
    /// Whether an inline executor owed its idle release after the last turn.
    idle_owed: bool,
    /// When a full threaded lifecycle queue should next retry syncing desired
    /// fragment programs (`RasterHost::program_retry_at`).
    program_retry_at: Option<Instant>,
    /// Whether `sync_programs` already ran in the current `SharedRasterHost::try_with`
    /// turn, avoiding a duplicate attempt in `run_deferred`.
    programs_attempted_in_turn: bool,
    /// Latched once the placed sender reports `ShutDown`, `Died`, or `Gone`, so
    /// unsynced fragment programs neither schedule retries nor repeat warnings.
    sender_closed: bool,
    /// An idle release or initial program-sync retry became owed since the loop
    /// was last asked for an owner turn: a loop that reads its turn deadline
    /// only after such a turn (AppKit) has not read this one.
    owner_turn_owed: bool,
}

/// The executor as the owner holds it in each placement (ADR-0305 §10). Both are over one backend
/// type, so that the executor is compiled once.
enum Executor {
    /// Turned by the owner, within the call that sent it work.
    Inline(RasterExecutor<Box<dyn RasterBackend + Send>>),
    /// Turned by its own raster thread, which the handle stops. Shared so
    /// a window's detach waits for the thread with no borrow of the host
    /// held.
    #[cfg(not(target_arch = "wasm32"))]
    Threaded(Rc<flui_engine::ExecutorHandle>),
}

impl Executor {
    /// Turn an inline executor, which draws the `ticks` of moving scenes asked for, and answer
    /// what it did; a raster thread turns on its own, rung by every send, and draws its
    /// ticks itself (ADR-0439 §3).
    fn turn(&mut self, ticks: Ticks) -> StepOutcome {
        match self {
            Self::Inline(executor) => executor.step_with(ticks),
            #[cfg(not(target_arch = "wasm32"))]
            Self::Threaded(_) => StepOutcome::default(),
        }
    }

    #[cfg_attr(
        target_arch = "wasm32",
        expect(
            clippy::unnecessary_wraps,
            reason = "the web turns inline only; every other target may hold a raster thread"
        )
    )]
    fn inline(&self) -> Option<&RasterExecutor<Box<dyn RasterBackend + Send>>> {
        match self {
            Self::Inline(executor) => Some(executor),
            #[cfg(not(target_arch = "wasm32"))]
            Self::Threaded(_) => None,
        }
    }

    #[cfg_attr(
        target_arch = "wasm32",
        expect(
            clippy::unnecessary_wraps,
            reason = "the web turns inline only; every other target may hold a raster thread"
        )
    )]
    fn inline_mut(&mut self) -> Option<&mut RasterExecutor<Box<dyn RasterBackend + Send>>> {
        match self {
            Self::Inline(executor) => Some(executor),
            #[cfg(not(target_arch = "wasm32"))]
            Self::Threaded(_) => None,
        }
    }
}

/// The redraw requesters a raster thread's wake or a device request's answer
/// calls, as one list it clones
/// out under the lock and calls with the lock released: a requester is the
/// platform's code.
#[derive(Clone, Default)]
struct Redraws(Arc<CrossThreadMutex<RedrawList>>);

/// The redraw requesters of every attached window, shared with the wake.
type RedrawList = Arc<[Arc<dyn RedrawRequester>]>;

impl Redraws {
    /// Ask every listed window for a frame.
    fn wake(&self) {
        let listed = Arc::clone(&*self.0.lock());
        // Every window is asked whatever an earlier requester did; the first
        // panic goes on to the thread, which hands it to the owner.
        let mut caught = FirstPanic::new();
        for redraw in listed.iter() {
            let _asked = caught.contain(|| redraw.request_redraw());
        }
        caught.resume();
    }

    /// List the requesters of `slots`; the list replaced is dropped with the
    /// lock released.
    fn follow(&self, slots: &rustc_hash::FxHashMap<PresentationAddress, HostSlot>) {
        let listed: RedrawList = slots
            .values()
            .filter_map(|slot| slot.redraw.clone())
            .collect();
        let replaced = std::mem::replace(&mut *self.0.lock(), listed);
        drop(replaced);
    }
}

/// What the owner keeps about one window's slot.
struct HostSlot {
    slot: SlotId,
    /// What the slot was attached with, which a popup's slot starts from.
    config: flui_engine::executor::SlotConfig,
    /// The scene last sent, for the surfaces of the popups in it.
    popup_scene: Option<popup_slots::PopupScene>,
    /// What the window's surfaces are made over: a surface the executor
    /// dropped (a device rebuild the window's surface did not survive) is
    /// made again over it.
    surface_target: Arc<dyn SurfaceTarget>,
    /// The version on screen, which a publication's damage starts from
    /// (ADR-0304 §7). Moved only by a frame the slot showed.
    base: DamageBaseline,
    /// Whether the platform gives the window a surface: `false` from the
    /// platform's release (Android's `Stop` and `TerminateWindow`, a UIKit
    /// scene's backgrounding) until it gives one back. Only then is a
    /// surface the owner released made again.
    available: bool,
    /// When the window's next surface may be made, after attempts that did
    /// not give it one.
    restore: RestorePace,
    textures: Option<flui_layer::TextureRegistry>,
    /// The newest image of each texture the context this slot replaced
    /// kept, given to the slot with its first frame.
    carried: flui_layer::TextureUpdates,
    /// The ticks of the slots this one replaced.
    ticks_before: flui_layer::TrackTicks,
    display: Option<DisplayColor>,
    /// The stripes the slot was last told its text takes.
    text_stripes: Option<SubpixelOrder>,
    debug_overlays: flui_engine::DebugOverlays,
    /// Whether the slot was last told to keep the time lines of its frames (ADR-0603 §3).
    time_line: bool,
    swap_mode: flui_foundation::SwapMode,
    frame_latency: flui_foundation::FrameLatency,
    visibility: SlotVisibility,
    /// The size the window's frames last asked for: a surface owed at a
    /// size the device refused waits for the window's next size, not its
    /// pace.
    wanted: Option<DeviceSize>,
    /// The surface a frame of the slot last settled stale on with the slot's
    /// panic (its own mark, or a taint): the first such frame is retried, and
    /// another on that surface is refused, the size's or the driver's failure
    /// rather than the moment's. Any other settlement but a panicked render's
    /// ends it. Kept by surface, not by frame, so a frame queued behind the
    /// panicked one and the retry count as one retry, in whatever order they
    /// settle.
    stale_panic: Option<SurfaceKey>,
    /// The first panic of the slot's frames since the window last reported
    /// one to its UI runtime ([`RasterSlot::report_frame_panic`]).
    panic: flui_foundation::panic::FirstPanic,
    /// The window's redraw requester, which a raster thread's settlement
    /// calls so the window's next wake drains it.
    redraw: Option<Arc<dyn RedrawRequester>>,
    /// How many frames of the window the executor may hold unsettled
    /// ([`in_flight_limit`]), by who paces the surface target, which says so
    /// once, when the slot is attached.
    in_flight_limit: NonZeroUsize,
    /// Who paces the window's surface, as its target said when the slot was
    /// attached: with the grant, whether the host paces the window's frames
    /// by the refresh period (`RasterHost::paces_by_refresh`).
    #[cfg_attr(
        any(target_os = "android", target_os = "ios", target_arch = "wasm32"),
        expect(
            dead_code,
            reason = "only the desktop loop paces by the refresh deadline; a mobile display link and a browser's animation frame come once a refresh"
        )
    )]
    pacing: flui_platform::FramePacing,
    /// The frames a raster thread holds for the slot, oldest first: what the
    /// verdict of each needs once it settles (ADR-0305 §4).
    pending: Vec<PendingFrame>,
    /// The executor's painter resets as the window's last frame found them:
    /// a frame that finds another count repaints in full
    /// ([`RasterHost::before_frame`]).
    painters: PainterEpoch,
    /// Raster counters from the last inline frame settled on this slot, until
    /// `SlotFrame`'s `take_raster_counters` takes them.
    last_counters: Option<flui_foundation::RasterCounters>,
    /// What the GPU refused of the last inline frame settled on this slot,
    /// until `SlotFrame`'s `take_gpu_fault` takes it.
    last_fault: Option<flui_foundation::GpuFault>,
    /// What the window's last presented frame was presented with (ADR-0462
    /// §3), replaced by each settlement that presented, inline or from a
    /// raster thread; `None` until the window presented a frame.
    present_grant: Option<flui_engine::PresentGrant>,
    /// Per-window ticket mint for live window snapshots (ADR-0472 §1).
    snapshot_tickets: flui_foundation::IdMint<std::num::NonZeroU64>,
    /// Pending snapshot tickets for this window, bounded at
    /// `MAX_PENDING_SNAPSHOTS` (4).
    pending_snapshots: Vec<snapshot::PendingSnapshotTicket>,
    /// The frame drawn in full into the window's retained image that its waiting
    /// snapshots are sent again after (ADR-0472 §2).
    kept_image: snapshot::KeptImageFrame,
}

/// What the owner keeps of a frame a raster thread holds, to settle it.
#[derive(Clone, Copy, Debug)]
struct PendingFrame {
    epoch: FrameEpoch,
    /// The version the frame shows, which the slot's base moves to.
    shown: flui_layer::SceneVersionId,
    /// The surface it was measured on.
    key: SurfaceKey,
    /// Whether the owner took a panic of the slot while the frame was held:
    /// its settlement may have lost the mark that pairs it with the panic,
    /// so its settlement forgets the base and the next frame draws in full.
    /// A frame that replaces it inherits it.
    tainted: bool,
}

impl HostSlot {
    /// Whether the window is owed a surface it can be given now: one the
    /// executor dropped or refused, or one the platform released and gave
    /// back.
    fn needs_surface(&self, state: SurfaceState) -> bool {
        self.available
            && matches!(
                state,
                SurfaceState::NeedsRestore | SurfaceState::Rejected | SurfaceState::Released
            )
    }

    /// The ticks the window drew its motion tracks at, in this slot and in
    /// those it replaced.
    fn track_ticks(&self, sender: &RasterSender) -> flui_layer::TrackTicks {
        let status = sender.slot_status(self.slot);
        self.ticks_before
            .and(status.map_or_default(|status| status.ticks))
    }

    /// Whether the window's pace, rather than its next frame, brings its
    /// next surface attempt: it is owed one, it is shown, and the size its
    /// frames last asked for is not one the device refused.
    ///
    /// A window at a refused size waits for its next change, whose frame
    /// asks for a surface again; a timer would meet the same refusal on
    /// every attempt. A hidden window runs no frame whose wake would make
    /// the attempt, so a deadline for it would be reported and never
    /// served; it is asked for when the window is shown again.
    fn surface_on_pace(&self, surface: &flui_engine::executor::SlotSurface) -> bool {
        let at_refused_size =
            matches!(surface.size, SlotSize::Refused(refused) if Some(refused) == self.wanted);
        self.needs_surface(surface.state)
            && self.visibility == SlotVisibility::Shown
            && !at_refused_size
    }
}

/// The pace of a window's attempts at a new surface: the first at once, and
/// each after one that left the window without a surface later than the one
/// before, from a frame at 60 Hz up to a second, as ADR-0267's backoff climbs.
/// Reset once the window holds a surface or the platform reports it again.
#[derive(Clone, Copy, Debug, Default)]
struct RestorePace {
    attempts: u32,
    next: Option<Instant>,
}

impl RestorePace {
    const FIRST: std::time::Duration = std::time::Duration::from_millis(16);
    const CEILING: std::time::Duration = std::time::Duration::from_secs(1);

    /// Whether an attempt may be made at `now`.
    fn due(self, now: Instant) -> bool {
        self.next.is_none_or(|next| now >= next)
    }

    /// An attempt was made at `now`: the next waits longer.
    fn attempted(&mut self, now: Instant) {
        let wait = Self::FIRST
            .saturating_mul(1 << self.attempts.min(6))
            .min(Self::CEILING);
        self.attempts = self.attempts.saturating_add(1);
        self.next = Some(now.checked_add(wait).unwrap_or(now));
    }

    /// The next attempt is due at `now`, as the first.
    fn at_once(now: Instant) -> Self {
        Self {
            attempts: 0,
            next: Some(now),
        }
    }
}

/// How many frames of one window an executor placed as `placement` may hold
/// unsettled, where `pacing` says who paces the window's surface (ADR-0305
/// §5).
///
/// A surface its display paces takes the placement's depth: a raster thread
/// holds one frame rendering and one in its inbox, and the display paces both,
/// by the present, which waits for it, or by the host, which counts the frames on
/// their way (`SurfaceTarget::frame_sent_notify`) and starts the next once the
/// swap chain has room for it, as late before its refresh as the frames before
/// allow (ADR-0514). A surface its compositor paces takes
/// one frame whatever the placement. The host withholds such a window's next
/// frame only from the present that arms its frame callback
/// (`SurfaceTarget::pre_present_notify`) until the compositor answers it, and
/// a raster thread presents after the wake that queued the frame has
/// returned: a second frame taken meanwhile would be presented right behind
/// the first, two in one refresh, of which the compositor shows one
/// (ADR-0356). A pacing this host does not know yet is held as the display's
/// is, as the engine presents it.
fn in_flight_limit(placement: RasterPlacement, pacing: FramePacing) -> NonZeroUsize {
    match pacing {
        FramePacing::Compositor => NonZeroUsize::MIN,
        FramePacing::Display | _ => placement.depth(),
    }
}

/// What a window hands its slot: what its surfaces are made over, and, for a
/// raster thread, the requester its settlements wake the window through.
struct WindowHandles {
    surface_target: Arc<dyn SurfaceTarget>,
    redraw: Option<Arc<dyn RedrawRequester>>,
}

/// The raster executor refused a window's slot.
#[derive(Debug, thiserror::Error)]
#[error("the raster executor refused the window's slot: {0}")]
pub(crate) struct SlotRefused(&'static str);

fn refused(reason: &'static str) -> EngineError {
    EngineError::surface_creation(SlotRefused(reason))
}

/// The refusal of a window's slot asked for while the host is turning.
pub(crate) fn host_busy() -> EngineError {
    refused("the raster host is turning")
}

/// Whether a turn ran the slot's own commands into a panic.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SlotTurn {
    Clean,
    Panicked,
}

impl PlacedExecutor {
    fn new(
        executor: Executor,
        sender: RasterSender,
        surfaces: SurfaceFactory,
        redraws: Redraws,
    ) -> Self {
        Self {
            executor,
            sender,
            surfaces,
            slots: rustc_hash::FxHashMap::default(),
            popups: Vec::new(),
            settlements: Vec::new(),
            redraws,
            #[cfg(not(target_arch = "wasm32"))]
            device_return: device_return::DeviceReturn::default(),
            texture_damage: flui_layer::RedrawScratch::default(),
            idle_owed: false,
            program_retry_at: None,
            programs_attempted_in_turn: false,
            sender_closed: false,
            owner_turn_owed: false,
        }
    }

    /// Turn the executor for anything but the tracks of a window's scene.
    fn turn_executor(&mut self) {
        let _none = self.turn_with(Ticks::None);
    }

    /// Turn the executor, which draws the `ticks` asked for, and answer what it did. A
    /// turn that leaves an idle release owed where none was owes the loop an owner turn, after
    /// which the loop reads its turn deadline.
    fn turn_with(&mut self, ticks: Ticks) -> StepOutcome {
        let outcome = self.executor.turn(ticks);
        let owed = self
            .executor
            .inline()
            .is_some_and(|executor| executor.idle_release_at().is_some());
        self.owner_turn_owed |= owed && !self.idle_owed;
        self.idle_owed = owed;
        outcome
    }
}

impl RasterHost {
    /// Whether `address`'s window shows a scene whose tracks an inline executor moves in the
    /// window's frames ([`draw_tracks`](Self::draw_tracks)). Never for a raster thread, which
    /// draws its ticks itself.
    pub(super) fn tracks_move(&self, address: PresentationAddress) -> bool {
        let moves = |placed: &PlacedExecutor| {
            let slot = placed.slots.get(&address)?.slot;
            Some(placed.executor.inline()?.tracks_move(slot))
        };
        self.placed.as_ref().and_then(moves).unwrap_or(false)
    }

    /// Draw the scene `address`'s window shows again as of `at`, the time of the window's frame
    /// that is running, unless it shows that time already or stands at rest (ADR-0439 §3).
    pub(super) fn draw_tracks(
        &mut self,
        address: PresentationAddress,
        at: TrackTime,
    ) -> TracksDrawn {
        let mut redraw = TracksRedraw::NotDrawn;
        if self.tracks_move(address)
            && let Some(placed) = self.placed.as_mut()
            && let Some(slot) = placed.slots.get(&address).map(|slot| slot.slot)
        {
            let (_turned, outcome) = Self::turn_ticks(placed, address, Ticks::InFrame { slot, at });
            // The turn draws the ticks of this slot alone.
            if outcome.ticks_presented > 0 {
                redraw = TracksRedraw::Presented;
            } else if outcome.ticks > 0 {
                redraw = TracksRedraw::Unchanged;
            }
        }
        self.draw_popup_tracks(address, at);
        TracksDrawn::InFrame {
            redraw,
            moving: self.tracks_move(address) || self.popup_tracks_move(address),
        }
    }

    /// When an inline executor gives its transient pools back unless a slot
    /// draws first: an instant on the executor's clock, the run's clock its
    /// placement gives it, read from the executor so that a turn that
    /// unwound loses no release it owes. `None` once they were given back,
    /// before any slot drew, and for a raster thread, which waits for it
    /// itself. No frame serves it: the loop gives the owner a turn at it
    /// (`AppRuntime::turn_deadline`), and that turn calls
    /// [`release_idle`](Self::release_idle).
    pub(crate) fn idle_release_at(&self) -> Option<Instant> {
        // A dead executor releases nothing: its deadline would ask for a turn
        // at a past instant for good.
        if self.executor_died() {
            return None;
        }
        self.placed.as_ref()?.executor.inline()?.idle_release_at()
    }

    /// When a full lifecycle queue should next retry syncing desired fragment
    /// programs; `None` once synced or once the placed sender is no longer
    /// `Running`.
    pub(crate) fn program_retry_at(&self) -> Option<Instant> {
        if self.programs.is_synced() {
            return None;
        }
        let placed = self.placed.as_ref()?;
        if placed.sender_closed
            || placed.sender.health() != flui_engine::executor::ExecutorHealth::Running
        {
            return None;
        }
        placed.program_retry_at
    }

    /// Earliest non-frame owner-turn deadline this host owes: an inline
    /// executor's idle release, a paced fragment-program sync retry, or the
    /// windows' snapshots (a pending inline map's poll, the end of a wait for a
    /// kept image, ADR-0472 §2, §3).
    pub(crate) fn turn_deadline(&self) -> Option<Instant> {
        [
            self.idle_release_at(),
            self.program_retry_at(),
            self.snapshot_turn_at(),
        ]
        .into_iter()
        .flatten()
        .min()
    }

    /// Turn an inline executor whose idle release is due by `now`, which
    /// gives its transient pools back, and poll/drain any pending window
    /// snapshots across all slots (including idle or hidden windows that run
    /// no frames, ADR-0472 §2, §3).
    pub(crate) fn release_idle(&mut self, now: Instant) {
        if self.idle_release_at().is_some_and(|at| at <= now)
            && let Some(placed) = self.placed.as_mut()
        {
            placed.turn_executor();
        }
        self.poll_and_drain_snapshots(now);
    }

    /// Whether an idle release became owed since the loop was last asked for
    /// an owner turn; asked once for each.
    pub(super) fn take_owner_turn_owed(&mut self) -> bool {
        self.placed
            .as_mut()
            .is_some_and(|placed| std::mem::take(&mut placed.owner_turn_owed))
    }

    /// Have an inline executor give its transient pools back at once
    /// (`RasterExecutor::release_idle_now`), for a test that reads the
    /// loop's turn deadline for another source.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn release_idle_now(&mut self) {
        if let Some(executor) = self
            .placed
            .as_mut()
            .and_then(|placed| placed.executor.inline_mut())
        {
            executor.release_idle_now();
        }
    }
}

/// What a window's work before its frame came to
/// ([`RasterHost::before_frame`]).
#[derive(Debug, Clone, Copy)]
struct BeforeFrame {
    /// The window's surface came back, its display changed or the executor let its
    /// painter go: the frame repaints in full.
    repaint: bool,
    /// The application's retry of a given-up device found no device: the
    /// device stays given up, which the window tells its runtime again.
    retry_failed: bool,
}

/// Why `send` refused a command, for a log line.
fn send_refusal(error: &RasterSendError) -> &'static str {
    match error {
        RasterSendError::Full(_) => "the lifecycle queue is full",
        RasterSendError::StaleSlot(_) => "the command names a stale slot",
        RasterSendError::Gone(_) => "the raster executor has stopped",
        _ => "the raster executor refused the command",
    }
}

/// The environment variable that switches damage production off for every
/// window the process opens: `FLUI_DAMAGE=off` sends every frame as `Full`
/// and never renders a partial frame (ADR-0087 §3). It changes what the host
/// hands the executor and nothing else: the pipeline still retains its
/// repaint boundaries' contents, and the backend still renders into its
/// retained target when the surface needs an intermediate image. It is the
/// fallback for stale pixels in the field, read once per window, and stays
/// until an `AppConfig` switch carries the same choice per app.
const DAMAGE_ENV: &str = "FLUI_DAMAGE";

/// The damage mode [`DAMAGE_ENV`]'s value selects: `off` (any case) turns
/// damage off; unset, empty or `on` keeps the default; anything else keeps
/// the default and says so, since a typo must not silently disable the
/// fallback someone reached for.
fn damage_mode_from(value: Option<&str>) -> DamageMode {
    match value.map(str::trim) {
        None | Some("") => DamageMode::default(),
        Some(value) if value.eq_ignore_ascii_case("off") => DamageMode::Off,
        Some(value) if value.eq_ignore_ascii_case("on") => DamageMode::default(),
        Some(value) => {
            tracing::warn!(value, "{DAMAGE_ENV} takes `on` or `off`; damage stays on");
            DamageMode::default()
        }
    }
}

/// The damage mode the process's [`DAMAGE_ENV`] selects.
fn damage_mode() -> DamageMode {
    damage_mode_from(std::env::var(DAMAGE_ENV).ok().as_deref())
}

/// Where the desktop loop's executor turns on `host` (ADR-0305 §10): on its
/// raster thread on the Wayland, X11 and Win32 hosts, whose runs the parity row
/// `frames-drawn-on-a-raster-thread` records, and inline on every other host
/// until a run on it meets the pacing budget. X11's host and
/// Win32's start a frame once its swap chain does not hold it back (ADR-0495), so what a
/// thread takes off the owner there is the encoding and the submission, not a
/// wait. The headless host stays inline, as ADR-0305 §10 places it, and so does
/// every host of an application with a scene hook (`scene_hook`, ADR-0391 §2):
/// a scene lent for one call is drawn within it.
#[cfg_attr(
    all(
        any(target_os = "android", target_os = "ios", target_arch = "wasm32"),
        not(all(test, feature = "testing"))
    ),
    expect(dead_code, reason = "only the desktop loop turns a raster thread")
)]
pub(crate) fn desktop_placement(
    host: flui_native::CurrentHost,
    scene_hook: bool,
) -> RasterPlacement {
    match host {
        _ if scene_hook => RasterPlacement::Inline,
        #[cfg(target_os = "linux")]
        flui_native::CurrentHost::Wayland | flui_native::CurrentHost::X11 => {
            RasterPlacement::Threaded
        }
        #[cfg(windows)]
        flui_native::CurrentHost::Windows => RasterPlacement::Threaded,
        _ => RasterPlacement::Inline,
    }
}

// Its windows wake on a clock the test installs, which mobile and web builds do not have.
#[cfg(all(
    test,
    feature = "testing",
    not(any(target_os = "android", target_os = "ios", target_arch = "wasm32"))
))]
mod device_return_tests;
#[cfg(all(test, feature = "testing"))]
mod gpu_fault_tests;
#[cfg(all(test, feature = "testing"))]
mod left_out_glyph_tests;
#[cfg(all(test, feature = "testing"))]
mod popup_tests;
#[cfg(all(test, feature = "testing"))]
mod snapshot_tests;
#[cfg(all(test, feature = "testing"))]
pub(super) mod tests;
#[cfg(all(test, feature = "testing"))]
mod track_tests;
