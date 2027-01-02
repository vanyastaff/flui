//! Win32 haptics: the pen in range of the window, or Windows 11's
//! `InputHapticsManager` actuator (haptic touchpad / mouse) when no pen is in
//! range (ADR-0210 §5, §7, §8).
//!
//! When a pen is touching or hovering in range of the window, playback targets
//! that pen's `SimpleHapticsController` (`PenDevice::GetFromPointerId`). When
//! no pen is in range, the host queries Windows 11's WinRT
//! `Windows.Devices.Haptics.InputHapticsManager` for the current thread's
//! active haptic controller (such as a Precision Haptic Touchpad). With neither
//! available, or an actuator without the requested waveform, both tiers return
//! [`HapticOutcome::Unsupported`]: `Unavailable` while no actuator is active,
//! `NotOnThisDevice` for one without the waveform.
//!
//! What plays is the degradation table's (`haptics::degradation`); the
//! controller is read on each request, since the pen behind a pointer is the
//! OS's to change. Its calls go to one lazy worker thread shared by the owner
//! thread's windows, which makes each at its time and stops a continuous
//! waveform the controller cannot be given a length for; a newer request
//! replaces what is left of an older one, and closing a window stops only a
//! playback that window submitted. The worker's mailbox holds one request, so a
//! request the worker has not taken yet is replaced unplayed rather than queued
//! behind, and a waveform reached more than two frames after its time is
//! skipped: a stalled controller call never leaves a burst of late feedback
//! behind it. No user code runs on that thread.

#![expect(
    unsafe_code,
    reason = "calls the operating system directly, which has no safe wrapper"
)]

use std::cell::OnceCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use flui_foundation::sync::{CrossThreadCondvar, CrossThreadMutex, WaitEnd};

use windows::Devices::Haptics::{
    KnownSimpleHapticsControllerWaveforms, SimpleHapticsController, SimpleHapticsControllerFeedback,
};
use windows::Devices::Input::PenDevice;
use windows::Foundation::TimeSpan;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};

use super::degradation::{
    PenCommand, PenController, PenWaveform, actuator_for, pen_feedback_step, pen_timeline,
    windows_capabilities, windows_feedback, windows_pattern,
};
use crate::owner::windows::{WindowIdentity, WindowRef};
use flui_platform::haptics::{HapticCapabilities, HapticOutcome, HapticPattern, HapticRequest};
use flui_platform::{
    HapticFeedback, Unsupported, UnsupportedReason, haptics::PlatformHaptics,
    input::pointer::DeviceId,
};

/// Nothing plays now: no pen is in range, or the worker cannot take the
/// request; a later request may play.
const NOT_NOW: HapticOutcome =
    HapticOutcome::Unsupported(Unsupported::new(UnsupportedReason::Unavailable));

/// Nothing plays on this pen: its controller has no waveform for the request.
const NOT_ON_THIS_PEN: HapticOutcome =
    HapticOutcome::Unsupported(Unsupported::new(UnsupportedReason::NotOnThisDevice));

/// A pen's controller with what the table needs to know about it, and the
/// feedback object of each waveform it lists.
struct Pen {
    controller: SimpleHapticsController,
    facts: PenController,
    feedback: Vec<(PenWaveform, SimpleHapticsControllerFeedback)>,
}

impl Pen {
    /// The controller of the pen behind `pointer`, or `None` when the
    /// pointer is not a pen with one.
    fn of_pointer(pointer: u32) -> Option<Self> {
        let controller = PenDevice::GetFromPointerId(pointer)
            .and_then(|device| device.SimpleHapticsController())
            .ok()?;
        Self::from_controller(controller)
    }

    /// Build a haptic actuator over any WinRT `SimpleHapticsController` (a pen
    /// from `PenDevice::GetFromPointerId` or a Windows 11 haptic touchpad /
    /// mouse from `InputHapticsManager::CurrentHapticsController`).
    fn from_controller(controller: SimpleHapticsController) -> Option<Self> {
        let known: Vec<(u16, PenWaveform)> = [
            (
                KnownSimpleHapticsControllerWaveforms::Click(),
                PenWaveform::Click,
            ),
            (
                KnownSimpleHapticsControllerWaveforms::Press(),
                PenWaveform::Press,
            ),
            (
                KnownSimpleHapticsControllerWaveforms::Release(),
                PenWaveform::Release,
            ),
            (
                KnownSimpleHapticsControllerWaveforms::BuzzContinuous(),
                PenWaveform::BuzzContinuous,
            ),
            (
                KnownSimpleHapticsControllerWaveforms::Success(),
                PenWaveform::Success,
            ),
            (
                KnownSimpleHapticsControllerWaveforms::Error(),
                PenWaveform::Error,
            ),
        ]
        .into_iter()
        .filter_map(|(id, waveform)| Some((id.ok()?, waveform)))
        .collect();
        let feedback: Vec<_> = controller
            .SupportedFeedback()
            .ok()?
            .into_iter()
            .filter_map(|feedback| {
                let id = feedback.Waveform().ok()?;
                let (_, waveform) = known.iter().find(|(known, _)| *known == id)?;
                Some((*waveform, feedback))
            })
            .collect();
        let facts = PenController::new(
            feedback.iter().map(|(waveform, _)| *waveform).collect(),
            controller.IsIntensitySupported().unwrap_or(false),
        )
        .with_play_duration(controller.IsPlayDurationSupported().unwrap_or(false));
        Some(Self {
            controller,
            facts,
            feedback,
        })
    }

    /// `commands` as a playback of this pen for `owner`, or `None` when one names a
    /// waveform the pen did not list.
    fn playback(
        &self,
        owner: WindowIdentity,
        commands: Vec<PenCommand>,
    ) -> Option<Playback<SimpleHapticsController>> {
        let calls = commands
            .into_iter()
            .map(|command| {
                Some(match command {
                    PenCommand::Play {
                        at,
                        waveform,
                        intensity,
                        length,
                    } => (
                        at,
                        Call::Play {
                            feedback: self
                                .feedback
                                .iter()
                                .find(|(listed, _)| *listed == waveform)?
                                .1
                                .clone(),
                            intensity,
                            length,
                        },
                    ),
                    PenCommand::Stop { at } => (at, Call::Stop),
                })
            })
            .collect::<Option<Vec<_>>>()?;
        Some(Playback {
            owner: Some(owner),
            sink: self.controller.clone(),
            started: Instant::now(),
            calls,
            next: 0,
        })
    }
}

/// One controller call.
enum Call<F> {
    Play {
        feedback: F,
        intensity: Option<f32>,
        length: Option<Duration>,
    },
    Stop,
}

/// What a playback's calls are made on: a pen's controller.
trait PenSink: Send + 'static {
    /// A waveform the controller lists.
    type Feedback: Send;

    fn call(&self, call: &Call<Self::Feedback>) -> windows_core::Result<()>;
}

impl PenSink for SimpleHapticsController {
    type Feedback = SimpleHapticsControllerFeedback;

    fn call(&self, call: &Call<Self::Feedback>) -> windows_core::Result<()> {
        match call {
            Call::Play {
                feedback,
                intensity,
                length: Some(length),
            } => self.SendHapticFeedbackForDuration(
                feedback,
                intensity.map_or(1.0, f64::from),
                time_span(*length),
            ),
            Call::Play {
                feedback,
                intensity: Some(intensity),
                length: None,
            } => self.SendHapticFeedbackWithIntensity(feedback, f64::from(*intensity)),
            Call::Play {
                feedback,
                intensity: None,
                length: None,
            } => self.SendHapticFeedback(feedback),
            Call::Stop => self.StopFeedback(),
        }
    }
}

/// How late a call may still start: two 60 Hz frames, the default frame
/// deadline. A waveform later than that is skipped, because feedback detached
/// from its visible change misleads (ADR-0210 §4); a stop is always made.
const LATEST_CALL: Duration = Duration::from_millis(34);

/// A request's calls on one controller, each at its time after `started`.
struct Playback<S: PenSink> {
    owner: Option<WindowIdentity>,
    sink: S,
    started: Instant,
    calls: Vec<(Duration, Call<S::Feedback>)>,
    next: usize,
}

impl<S: PenSink> Playback<S> {
    /// When the next call is due, if one is left.
    fn due(&self) -> Option<Instant> {
        let (at, _) = self.calls.get(self.next)?;
        Some(self.started.checked_add(*at).unwrap_or(self.started))
    }

    /// Make every call due by `now`, skipping a waveform past its latest
    /// start.
    fn run_due(&mut self, now: Instant) {
        while let Some(due) = self.due()
            && due <= now
        {
            let (_, call) = &self.calls[self.next];
            self.next += 1;
            if matches!(call, Call::Play { .. }) && now.saturating_duration_since(due) > LATEST_CALL
            {
                continue;
            }
            if let Err(error) = self.sink.call(call) {
                tracing::debug!(
                    target: "flui_native::windows",
                    %error,
                    "a pen haptic call failed; the pen may have left range"
                );
            }
        }
    }

    /// End what is still playing: a replaced or abandoned playback never
    /// outlasts its request.
    fn stop(&self) {
        if self.due().is_some() {
            let _ = self.sink.call(&Call::Stop);
        }
    }
}

/// A mailbox item that names the window it was submitted for, if any.
trait OwnedPlayback: Send {
    fn belongs_to(&self, window: WindowIdentity) -> bool;
}

impl<S: PenSink> OwnedPlayback for Playback<S> {
    fn belongs_to(&self, window: WindowIdentity) -> bool {
        self.owner == Some(window)
    }
}

/// The worker's one pending playback. A newer request replaces one the
/// worker has not taken yet, so requests the owner thread made while the
/// worker was busy never queue up to play late in a burst: only the newest
/// is left (ADR-0210 §8). The worker is the one waiter, so `notify_all` wakes
/// it alone.
struct Mailbox<P: OwnedPlayback> {
    slot: CrossThreadMutex<Slot<P>>,
    ready: CrossThreadCondvar,
}

struct Slot<P> {
    pending: Option<P>,
    cancelled: smallvec::SmallVec<[WindowIdentity; 4]>,
    closed: bool,
}

/// What the worker found in its mailbox.
enum MailboxContents<P> {
    /// The newest playback.
    Newer(P),
    /// A window closed; stop its active playback if it owns the current one.
    Cancelled(WindowIdentity),
    /// The wait ran out with nothing new.
    Timeout,
    /// The shared worker is shutting down.
    Closed,
}

impl<P: OwnedPlayback> Mailbox<P> {
    fn new() -> Self {
        Self {
            slot: CrossThreadMutex::new(Slot {
                pending: None,
                cancelled: smallvec::SmallVec::new(),
                closed: false,
            }),
            ready: CrossThreadCondvar::new(),
        }
    }

    /// Leave `playback` for the worker. `Ok` with the one it replaced, which
    /// never played; `Err` hands it back once the mailbox is closed.
    fn post(&self, playback: P) -> Result<Option<P>, P> {
        let mut slot = self.slot.lock();
        if slot.closed {
            return Err(playback);
        }
        slot.cancelled
            .retain(|cancelled| !playback.belongs_to(*cancelled));
        let replaced = slot.pending.replace(playback);
        drop(slot);
        self.ready.notify_all();
        Ok(replaced)
    }

    /// Cancel any pending or active playback submitted by `window` without
    /// terminating the shared worker thread.
    fn cancel(&self, window: WindowIdentity) {
        let mut slot = self.slot.lock();
        if slot.closed {
            return;
        }
        if slot
            .pending
            .as_ref()
            .is_some_and(|pending| pending.belongs_to(window))
        {
            slot.pending = None;
        }
        if !slot.cancelled.contains(&window) {
            slot.cancelled.push(window);
        }
        drop(slot);
        self.ready.notify_all();
    }

    /// Stop the worker once it has taken what is pending.
    fn close(&self) {
        self.slot.lock().closed = true;
        self.ready.notify_all();
    }

    /// The newest playback or cancellation, waiting until `until` (or for ever).
    fn take(&self, until: Option<Instant>) -> MailboxContents<P> {
        let mut slot = self.slot.lock();
        loop {
            if let Some(window) = slot.cancelled.pop() {
                return MailboxContents::Cancelled(window);
            }
            if let Some(playback) = slot.pending.take() {
                return MailboxContents::Newer(playback);
            }
            if slot.closed {
                return MailboxContents::Closed;
            }
            match until {
                Some(until) => {
                    if self.ready.wait_until(&mut slot, until) == WaitEnd::TimedOut {
                        if let Some(window) = slot.cancelled.pop() {
                            return MailboxContents::Cancelled(window);
                        }
                        return slot
                            .pending
                            .take()
                            .map_or(MailboxContents::Timeout, MailboxContents::Newer);
                    }
                }
                None => self.ready.wait(&mut slot),
            }
        }
    }
}

/// A worker thread playing what its mailbox is handed; `None` when the
/// thread did not start.
fn spawn_worker<S: PenSink>() -> Option<Arc<Mailbox<Playback<S>>>> {
    let mailbox = Arc::new(Mailbox::new());
    let worked = Arc::clone(&mailbox);
    std::thread::Builder::new()
        .name("flui-pen-haptics".into())
        .spawn(move || play(&worked))
        .map_err(|error| {
            tracing::warn!(
                target: "flui_native::windows",
                %error,
                "the pen haptics thread did not start; pen haptics are unavailable"
            );
        })
        .ok()
        .map(|_| mailbox)
}

/// `duration` in `TimeSpan`'s 100 ns ticks, saturating.
fn time_span(duration: Duration) -> TimeSpan {
    TimeSpan {
        Duration: i64::try_from(duration.as_nanos() / 100).unwrap_or(i64::MAX),
    }
}

/// The worker: plays the newest playback, each call at its time, until its
/// window's haptics are dropped.
fn play<S: PenSink>(mailbox: &Mailbox<Playback<S>>) {
    // SAFETY: no pointer arguments. This thread was spawned for this loop
    // and entered no apartment before; a success is balanced by the single
    // `CoUninitialize` below, on the same thread, after the last WinRT call.
    let entered = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
    let mut current: Option<Playback<S>> = None;
    loop {
        match mailbox.take(current.as_ref().and_then(Playback::due)) {
            MailboxContents::Newer(newer) => {
                if let Some(older) = current.replace(newer) {
                    older.stop();
                }
            }
            MailboxContents::Cancelled(window) => {
                if current
                    .as_ref()
                    .is_some_and(|playing| playing.belongs_to(window))
                    && let Some(stopped) = current.take()
                {
                    stopped.stop();
                }
            }
            MailboxContents::Timeout => {}
            MailboxContents::Closed => break,
        }
        if let Some(playback) = current.as_mut() {
            playback.run_due(Instant::now());
        }
    }
    if let Some(playback) = current.take() {
        playback.stop();
    }
    if entered {
        // SAFETY: balances the successful `CoInitializeEx` above on this
        // thread; every WinRT object this thread used was dropped above.
        unsafe { CoUninitialize() };
    }
}

/// Owner-local shared pen haptics worker stored on the host's `WindowClass`, so
/// opening `N` windows spawns at most one `"flui-pen-haptics"` thread.
#[derive(Default)]
pub(crate) struct HapticWorker {
    mailbox: OnceCell<Option<Arc<Mailbox<Playback<SimpleHapticsController>>>>>,
}

impl HapticWorker {
    pub(crate) fn new() -> Rc<Self> {
        Rc::new(Self::default())
    }

    fn mailbox(&self) -> Option<&Arc<Mailbox<Playback<SimpleHapticsController>>>> {
        self.mailbox.get_or_init(spawn_worker).as_ref()
    }

    fn cancel_if_running(&self, window: WindowIdentity) {
        if let Some(Some(mailbox)) = self.mailbox.get() {
            mailbox.cancel(window);
        }
    }
}

impl Drop for HapticWorker {
    fn drop(&mut self) {
        if let Some(Some(mailbox)) = self.mailbox.get() {
            mailbox.close();
        }
    }
}

/// One window's haptic actuator.
pub struct WindowsHaptics {
    /// The window, reached only on its owner thread and only while its
    /// handle still names it.
    window: WindowRef,
    /// The owner thread's shared worker, started on the first playback.
    worker: Rc<HapticWorker>,
}

impl Drop for WindowsHaptics {
    fn drop(&mut self) {
        // Cancel only playback submitted by this window; the shared worker
        // stays alive for sibling windows on the same owner thread.
        self.worker.cancel_if_running(self.window.identity());
    }
}

impl std::fmt::Debug for WindowsHaptics {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WindowsHaptics")
            .field("window", &self.window)
            .finish_non_exhaustive()
    }
}

/// Each Win32 window's actuator is the pen in range of it.
impl crate::host::Haptics<WindowRef> for WindowsHaptics {
    fn for_window(window: &WindowRef) -> Rc<dyn PlatformHaptics> {
        WindowsHaptics::new(*window)
    }
}

impl WindowsHaptics {
    pub(crate) fn new(window: WindowRef) -> Rc<Self> {
        let worker = crate::owner::windows::window_haptics()
            .and_then(|shared| Rc::downcast::<HapticWorker>(shared).ok())
            .unwrap_or_default();
        Rc::new(Self { window, worker })
    }

    /// The pointer of the pen `source` names while it is in range of the
    /// window, else of the pen read most recently: `None` with no pen in
    /// range, off the window's owner thread, or after the window closed.
    fn pen_pointer(&self, source: Option<DeviceId>) -> Option<u32> {
        let inputs = crate::owner::windows::window_inputs()?;
        let actuator = actuator_for(source, |device| {
            inputs.pen_in_range(self.window, Some(device)).is_some()
        });
        let pointer = inputs.pen_in_range(self.window, actuator)?;
        u32::try_from(pointer).ok()
    }

    /// The controller of [`Self::pen_pointer`]'s pen, or Windows 11's
    /// `InputHapticsManager` controller (haptic touchpad / mouse) when no pen
    /// is in range. Reports [`NOT_NOW`] when no actuator is active, or
    /// [`NOT_ON_THIS_PEN`] for a pen the OS has no controller for.
    fn pen(&self, source: Option<DeviceId>) -> Result<Pen, HapticOutcome> {
        if let Some(pointer) = self.pen_pointer(source) {
            return Pen::of_pointer(pointer).ok_or(NOT_ON_THIS_PEN);
        }
        input_haptics::current_thread_controller()
            .and_then(Pen::from_controller)
            .ok_or(NOT_NOW)
    }

    /// Hand `commands` to the worker and report `outcome`, or
    /// [`HapticOutcome::Unsupported`] when they cannot be played.
    fn submit(
        &self,
        pen: &Pen,
        commands: Vec<PenCommand>,
        outcome: HapticOutcome,
    ) -> HapticOutcome {
        let Some(playback) = pen.playback(self.window.identity(), commands) else {
            return NOT_ON_THIS_PEN;
        };
        let Some(mailbox) = self.worker.mailbox() else {
            return NOT_NOW;
        };
        match mailbox.post(playback) {
            // The replaced request never played; this one replaces it.
            Ok(replaced) => {
                drop(replaced);
                outcome
            }
            Err(_) => NOT_NOW,
        }
    }
}

impl PlatformHaptics for WindowsHaptics {
    fn perform(&self, feedback: HapticFeedback) {
        let _ = self.perform_with(feedback, &HapticRequest::default());
    }

    fn perform_with(&self, feedback: HapticFeedback, request: &HapticRequest) -> HapticOutcome {
        let pen = match self.pen(request.source) {
            Ok(pen) => pen,
            Err(outcome) => return outcome,
        };
        match windows_feedback(feedback, Some(&pen.facts)) {
            Some((waveform, outcome)) => self.submit(
                &pen,
                pen_timeline(&[pen_feedback_step(waveform)], &pen.facts),
                outcome,
            ),
            None => NOT_ON_THIS_PEN,
        }
    }

    fn play(
        &self,
        pattern: &HapticPattern,
        fallback: HapticFeedback,
        request: &HapticRequest,
    ) -> HapticOutcome {
        let pen = match self.pen(request.source) {
            Ok(pen) => pen,
            Err(outcome) => return outcome,
        };
        match windows_pattern(pattern, Some(&pen.facts)) {
            Some((steps, HapticOutcome::Approximated)) => self.submit(
                &pen,
                pen_timeline(&steps, &pen.facts),
                HapticOutcome::Approximated,
            ),
            Some(_) => match self.perform_with(fallback, request) {
                outcome if outcome.played() => HapticOutcome::FellBack,
                outcome => outcome,
            },
            None => NOT_ON_THIS_PEN,
        }
    }

    fn capabilities(&self, source: Option<DeviceId>) -> HapticCapabilities {
        windows_capabilities(self.pen(source).ok().as_ref().map(|pen| &pen.facts))
    }
}

/// Windows 11 `Windows.Devices.Haptics.InputHapticsManager` WinRT bindings
/// (Windows SDK `10.0.26100.0`, `windows.devices.haptics.0.h`).
///
/// Resolved dynamically via `RoGetActivationFactory` with zero static PE
/// imports above build `10240`; degrades cleanly to `None` on Windows 10 and
/// machines without a haptic touchpad or mouse.
#[expect(
    non_snake_case,
    clippy::transmute_ptr_to_ptr,
    reason = "WinRT vtable methods and pointer casts generated by windows_core::interface match Windows SDK headers"
)]
mod input_haptics {
    use std::ffi::c_void;

    use windows::Devices::Haptics::SimpleHapticsController;
    use windows::Win32::System::WinRT::RoGetActivationFactory;
    use windows_core::{HRESULT, HSTRING, Interface as _};

    /// `HapticDeviceType` from `windows.devices.haptics.0.h`.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "full Windows SDK enum kept for test round-trip and ABI completeness"
        )
    )]
    #[repr(i32)]
    pub(super) enum HapticDeviceType {
        None = 0,
        Generic = 1,
        Pen = 2,
        Touchpad = 3,
        Mouse = 4,
    }

    impl HapticDeviceType {
        #[cfg(test)]
        pub(super) const fn from_raw(value: i32) -> Option<Self> {
            match value {
                0 => Some(Self::None),
                1 => Some(Self::Generic),
                2 => Some(Self::Pen),
                3 => Some(Self::Touchpad),
                4 => Some(Self::Mouse),
                _ => None,
            }
        }
    }

    /// `IInputHapticsManagerStatics` (IID `{7BB40F77-E187-5322-844E-AA58223C281A}`, WinRT `IInspectable`).
    #[windows_core::interface("7BB40F77-E187-5322-844E-AA58223C281A")]
    unsafe trait IInputHapticsManagerStatics: windows_core::IUnknown {
        fn GetIids(&self, count: *mut u32, iids: *mut *mut windows_core::GUID) -> HRESULT;
        fn GetRuntimeClassName(&self, name: *mut *mut c_void) -> HRESULT;
        fn GetTrustLevel(&self, level: *mut i32) -> HRESULT;
        fn IsSupported(&self, result: *mut bool) -> HRESULT;
        fn IsHapticDevicePresent(&self, result: *mut bool) -> HRESULT;
        fn GetForCurrentThread(&self, result: *mut *mut c_void) -> HRESULT;
        fn TryGetForThread(&self, thread_id: u32, result: *mut *mut c_void) -> HRESULT;
    }

    /// `IInputHapticsManager` (IID `{040E91DF-BB3A-507C-9E25-A2D2C685B2E5}`, WinRT `IInspectable`).
    #[windows_core::interface("040E91DF-BB3A-507C-9E25-A2D2C685B2E5")]
    unsafe trait IInputHapticsManager: windows_core::IUnknown {
        fn GetIids(&self, count: *mut u32, iids: *mut *mut windows_core::GUID) -> HRESULT;
        fn GetRuntimeClassName(&self, name: *mut *mut c_void) -> HRESULT;
        fn GetTrustLevel(&self, level: *mut i32) -> HRESULT;
        fn get_ThreadId(&self, result: *mut u32) -> HRESULT;
        fn get_CurrentHapticsControllerDeviceType(&self, result: *mut i32) -> HRESULT;
        fn get_CurrentHapticsController(&self, result: *mut *mut c_void) -> HRESULT;
    }

    /// Query the current thread's active `SimpleHapticsController` from
    /// Windows 11's `InputHapticsManager`, if supported and a haptic device
    /// (such as a haptic Precision Touchpad) is present.
    pub(super) fn current_thread_controller() -> Option<SimpleHapticsController> {
        let query = || -> windows_core::Result<Option<SimpleHapticsController>> {
            // SAFETY: `RoGetActivationFactory` activates the documented WinRT
            // `InputHapticsManager` statics factory; every out pointer is a
            // valid writable stack local, and returned COM interface pointers
            // are adopted once via `from_raw`.
            unsafe {
                let statics: IInputHapticsManagerStatics = RoGetActivationFactory(&HSTRING::from(
                    "Windows.Devices.Haptics.InputHapticsManager",
                ))?;
                let mut supported = false;
                statics.IsSupported(&raw mut supported).ok()?;
                if !supported {
                    return Ok(None);
                }
                let mut present = false;
                statics.IsHapticDevicePresent(&raw mut present).ok()?;
                if !present {
                    return Ok(None);
                }
                let mut raw_manager: *mut c_void = std::ptr::null_mut();
                statics.GetForCurrentThread(&raw mut raw_manager).ok()?;
                if raw_manager.is_null() {
                    return Ok(None);
                }
                let manager = IInputHapticsManager::from_raw(raw_manager);
                let mut raw_controller: *mut c_void = std::ptr::null_mut();
                manager
                    .get_CurrentHapticsController(&raw mut raw_controller)
                    .ok()?;
                if raw_controller.is_null() {
                    return Ok(None);
                }
                Ok(Some(SimpleHapticsController::from_raw(raw_controller)))
            }
        };
        query().ok().flatten()
    }
}

/// A real window's actuator on a host with no haptic pen: the window has
/// one, and with no pen in range, or a pen pointer the OS has no
/// `PenDevice` for, every request of both tiers is unavailable.
#[cfg(test)]
mod tests {
    use crate::hold::hold_for;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use flui_foundation::geometry::{DevicePixelRatio, Size};
    use flui_foundation::sync::{CrossThreadCondvar, CrossThreadMutex};
    use flui_platform::EventTime;
    use flui_platform::haptics::{
        HapticCapabilities, HapticOutcome, HapticPattern, HapticRequest, HapticTiming,
    };
    use flui_platform::input::pointer::{PenTool, PointerKind};

    use crate::WindowsPlatform;
    use crate::input::assembly::{
        NativeContact, NativeDevice, NativeReading, ReadingAction, ReadingTime,
    };
    use crate::input::windows::testing::decode_into;
    use crate::owner::windows::{WindowRef, window_inputs};
    use crate::platform::Platform as _;
    use crate::window::windows::WindowsWindow;
    use flui_platform::HapticFeedback;
    use flui_platform::{WindowExtent, WindowOptions};
    use flui_testing::window_commands::AdmitAndApply as _;

    /// A window extent of this size.
    fn extent(width: f64, height: f64) -> WindowExtent {
        WindowExtent::try_new(Size::new(width, height)).expect("a finite extent")
    }

    fn taps() -> HapticPattern {
        HapticPattern::builder()
            .transient(Duration::ZERO, 1.0, 0.8)
            .transient(Duration::from_millis(60), 0.4, 0.2)
            .build()
            .expect("a valid pattern")
    }

    /// Every request of both tiers reports `refused`, and the actuator claims
    /// nothing.
    fn assert_unavailable(
        haptics: &dyn flui_platform::haptics::PlatformHaptics,
        refused: HapticOutcome,
        when: &str,
    ) {
        for timing in [HapticTiming::Immediate, HapticTiming::FramePresented] {
            let request = HapticRequest::new(timing);
            for kind in HapticFeedback::ALL {
                assert_eq!(
                    haptics.perform_with(kind, &request),
                    refused,
                    "{kind:?} {when}"
                );
            }
            assert_eq!(
                haptics.play(&taps(), HapticFeedback::Drop, &request),
                refused,
                "a pattern {when}"
            );
        }
        assert_eq!(
            haptics.capabilities(None),
            HapticCapabilities::NONE,
            "{when}"
        );
    }

    #[test]
    fn a_window_without_a_haptic_pen_in_range_reports_unavailable() {
        let platform = WindowsPlatform::try_new().expect("platform");
        let window = platform
            .open_window(
                WindowOptions::default()
                    .title("flui haptics")
                    .size(extent(160.0, 120.0)),
                flui_platform::testing::RecordingWindowHandler::new(),
            )
            .expect("window");
        let haptics = window.haptics().expect("a Win32 window has an actuator");
        assert_unavailable(haptics.as_ref(), super::NOT_NOW, "with no pen in range");

        let win32 = (&*window as &dyn std::any::Any)
            .downcast_ref::<WindowsWindow>()
            .expect("Win32 window");
        let this = WindowRef::new(win32.hwnd(), win32.identity);
        let pen = PointerKind::Pen { tool: PenTool::Tip };
        let hovering = NativeReading::new(
            NativeContact(0x4242),
            pen,
            ReadingAction::Enter,
            ReadingTime::epoch(EventTime::from_nanos(1_000_000)),
        )
        .at_device(10.0, 10.0, DevicePixelRatio::ONE)
        .from_device(NativeDevice(0x51));
        decode_into(this.hwnd(), hovering).expect("a valid reading");
        assert_eq!(
            window_inputs()
                .expect("the class's input")
                .pen_in_range(this, None),
            Some(0x4242)
        );
        assert_unavailable(
            haptics.as_ref(),
            super::NOT_ON_THIS_PEN,
            "for a pen pointer the OS has no pen device for",
        );
    }

    /// An actuator reads the pen of the window it was made for, never of a
    /// window the OS later built behind the same handle. Red-check: read
    /// the context by handle alone in `pen_in_range`.
    /// ```diff windows
    /// src/input/windows/mod.rs
    ///      ) -> Option<u64> {
    /// -        let input = self.of(window)?;
    /// +        let input = self.by_handle(window.hwnd())?;
    /// ```
    #[test]
    fn an_actuator_reads_only_its_own_windows_pen() {
        let platform = WindowsPlatform::try_new().expect("platform");
        let open = |title: &str| {
            platform
                .open_window(
                    WindowOptions::default()
                        .title(title)
                        .size(extent(160.0, 120.0)),
                    flui_platform::testing::RecordingWindowHandler::new(),
                )
                .expect("window")
        };
        let (first, second) = (open("flui haptics a"), open("flui haptics b"));
        let win32 = |window: &std::rc::Rc<dyn crate::host_window::HostWindow>| {
            let window = (&**window as &dyn std::any::Any)
                .downcast_ref::<WindowsWindow>()
                .expect("Win32 window");
            (window.hwnd(), window.identity)
        };
        let ((_, first_identity), (hwnd, identity)) = (win32(&first), win32(&second));
        let hovering = NativeReading::new(
            NativeContact(0x4242),
            PointerKind::Pen { tool: PenTool::Tip },
            ReadingAction::Enter,
            ReadingTime::epoch(EventTime::from_nanos(1_000_000)),
        )
        .at_device(10.0, 10.0, DevicePixelRatio::ONE)
        .from_device(NativeDevice(0x51));
        decode_into(hwnd, hovering).expect("a valid reading");

        let own = super::WindowsHaptics::new(WindowRef::new(hwnd, identity));
        assert_eq!(own.pen_pointer(None), Some(0x4242));
        // The handle names the second window; the identity is the first's,
        // as for an actuator whose window closed and whose handle the OS
        // recycled.
        let recycled = super::WindowsHaptics::new(WindowRef::new(hwnd, first_identity));
        assert_eq!(recycled.pen_pointer(None), None);
    }

    /// A controller that records each waveform it plays and blocks in the
    /// first until released, as a pen's HID write can.
    struct Stalling {
        played: Arc<CrossThreadMutex<Vec<u32>>>,
        release: Arc<(CrossThreadMutex<bool>, CrossThreadCondvar)>,
    }

    impl super::PenSink for Stalling {
        type Feedback = u32;

        fn call(&self, call: &super::Call<u32>) -> windows_core::Result<()> {
            if let super::Call::Play { feedback, .. } = call {
                let first = {
                    let mut played = self.played.lock();
                    played.push(*feedback);
                    played.len() == 1
                };
                if first {
                    let (released, ready) = &*self.release;
                    let mut released = released.lock();
                    while !*released {
                        ready.wait(&mut released);
                    }
                }
            }
            Ok(())
        }
    }

    fn click(
        id: u32,
        started: Instant,
        played: &Arc<CrossThreadMutex<Vec<u32>>>,
        release: &Arc<(CrossThreadMutex<bool>, CrossThreadCondvar)>,
    ) -> super::Playback<Stalling> {
        super::Playback {
            owner: None,
            sink: Stalling {
                played: Arc::clone(played),
                release: Arc::clone(release),
            },
            started,
            calls: vec![(
                Duration::ZERO,
                super::Call::Play {
                    feedback: id,
                    intensity: None,
                    length: None,
                },
            )],
            next: 0,
        }
    }

    /// Requests made while the worker is stuck in a controller call never
    /// queue up to play in a burst afterwards: only the newest plays, and a
    /// waveform reached past its latest start is skipped (ADR-0210 §4, §8).
    #[test]
    fn a_stalled_pen_worker_plays_only_the_newest_request_and_never_late() {
        let played = Arc::new(CrossThreadMutex::new(Vec::new()));
        let release = Arc::new((CrossThreadMutex::new(false), CrossThreadCondvar::new()));
        let mailbox = super::spawn_worker::<Stalling>().expect("the worker starts");
        let posted = |id, started| {
            mailbox
                .post(click(id, started, &played, &release))
                .ok()
                .expect("the mailbox is open")
        };
        drop(posted(0, Instant::now()));
        let deadline = Instant::now() + Duration::from_secs(5);
        while played.lock().is_empty() {
            assert!(Instant::now() < deadline, "the worker never played");
            std::thread::yield_now();
        }
        // Twenty detents while the controller is stuck in the first click;
        // the last is due a little later, so a loaded host cannot make it
        // late.
        for id in 1..20 {
            drop(posted(id, Instant::now()));
        }
        drop(posted(20, Instant::now() + Duration::from_millis(100)));
        {
            let (released, ready) = &*release;
            *released.lock() = true;
            ready.notify_all();
        }
        while !played.lock().contains(&20) {
            assert!(Instant::now() < deadline, "the newest request never played");
            std::thread::yield_now();
        }
        // A request taken a second after its time is not played.
        let stale = Instant::now()
            .checked_sub(Duration::from_secs(1))
            .expect("an earlier instant");
        drop(posted(99, stale));
        hold_for(Duration::from_millis(100));
        mailbox.close();
        hold_for(Duration::from_millis(50));
        assert_eq!(*played.lock(), [0, 20]);
    }

    /// The waveform ids the controller's `SupportedFeedback` is matched
    /// against are the HID haptic usages, read through WinRT on this host.
    #[test]
    fn known_pen_waveforms_resolve_through_winrt() {
        use windows::Devices::Haptics::KnownSimpleHapticsControllerWaveforms as Known;
        let ids = [
            Known::Click(),
            Known::BuzzContinuous(),
            Known::Press(),
            Known::Release(),
            Known::Success(),
            Known::Error(),
        ]
        .map(|id| id.expect("a known waveform"));
        assert_eq!(ids, [0x1003, 0x1004, 0x1006, 0x1007, 0x1009, 0x100A]);
    }

    #[test]
    fn cancelling_one_windows_playback_leaves_another_windows_playback_running() {
        #[derive(Clone)]
        struct RecordingSink {
            events: Arc<CrossThreadMutex<Vec<(u32, bool)>>>,
        }

        impl super::PenSink for RecordingSink {
            type Feedback = u32;

            fn call(&self, call: &super::Call<u32>) -> windows_core::Result<()> {
                match call {
                    super::Call::Play { feedback, .. } => {
                        self.events.lock().push((*feedback, true));
                    }
                    super::Call::Stop => {
                        self.events.lock().push((0, false));
                    }
                }
                Ok(())
            }
        }

        let source = crate::owner::windows::WindowIdentity::source();
        let (first_id, ()) = crate::owner::windows::WindowIdentity::admit(source, || ());
        let (second_id, ()) = crate::owner::windows::WindowIdentity::admit(source, || ());

        let events = Arc::new(CrossThreadMutex::new(Vec::new()));
        let mailbox = super::spawn_worker::<RecordingSink>().expect("worker starts");
        mailbox
            .post(super::Playback {
                owner: Some(first_id),
                sink: RecordingSink {
                    events: Arc::clone(&events),
                },
                started: Instant::now(),
                calls: vec![
                    (
                        Duration::ZERO,
                        super::Call::Play {
                            feedback: 7,
                            intensity: None,
                            length: None,
                        },
                    ),
                    (Duration::from_secs(5), super::Call::Stop),
                ],
                next: 0,
            })
            .ok()
            .expect("mailbox open");
        let deadline = Instant::now() + Duration::from_secs(2);
        while events.lock().is_empty() {
            assert!(Instant::now() < deadline, "first step did not play");
            std::thread::yield_now();
        }
        // Cancelling `second_id` leaves `first_id`'s active playback untouched.
        mailbox.cancel(second_id);
        hold_for(Duration::from_millis(40));
        assert_eq!(*events.lock(), [(7, true)]);

        // Cancelling `first_id` stops its active playback while keeping the worker alive.
        mailbox.cancel(first_id);
        while events.lock().len() < 2 {
            assert!(Instant::now() < deadline, "owner cancellation did not stop");
            std::thread::yield_now();
        }
        assert_eq!(*events.lock(), [(7, true), (0, false)]);
        mailbox.close();
    }

    #[test]
    fn windows_on_one_owner_thread_share_one_haptic_worker_and_cancel_only_their_own() {
        #[derive(Clone)]
        struct RecordingSink {
            events: Arc<CrossThreadMutex<Vec<(u32, bool)>>>,
        }

        impl super::PenSink for RecordingSink {
            type Feedback = u32;

            fn call(&self, call: &super::Call<u32>) -> windows_core::Result<()> {
                match call {
                    super::Call::Play { feedback, .. } => {
                        self.events.lock().push((*feedback, true));
                    }
                    super::Call::Stop => {
                        self.events.lock().push((0, false));
                    }
                }
                Ok(())
            }
        }

        let platform = WindowsPlatform::try_new().expect("platform");
        let w1 = platform
            .open_window(
                WindowOptions::default()
                    .visible(false)
                    .size(extent(160.0, 120.0)),
                flui_platform::testing::RecordingWindowHandler::new(),
            )
            .expect("w1");
        let w2 = platform
            .open_window(
                WindowOptions::default()
                    .visible(false)
                    .size(extent(160.0, 120.0)),
                flui_platform::testing::RecordingWindowHandler::new(),
            )
            .expect("w2");
        let win32_1 = (&*w1 as &dyn std::any::Any)
            .downcast_ref::<WindowsWindow>()
            .expect("Win32");
        let win32_2 = (&*w2 as &dyn std::any::Any)
            .downcast_ref::<WindowsWindow>()
            .expect("Win32");
        let h1 = super::WindowsHaptics::new(WindowRef::new(win32_1.hwnd(), win32_1.identity));
        let h2 = super::WindowsHaptics::new(WindowRef::new(win32_2.hwnd(), win32_2.identity));
        assert!(
            std::rc::Rc::ptr_eq(&h1.worker, &h2.worker),
            "windows on one owner thread share one lazy HapticWorker"
        );

        let events = Arc::new(CrossThreadMutex::new(Vec::new()));
        let mailbox = super::spawn_worker::<RecordingSink>().expect("worker starts");
        mailbox
            .post(super::Playback {
                owner: Some(win32_1.identity),
                sink: RecordingSink {
                    events: Arc::clone(&events),
                },
                started: Instant::now(),
                calls: vec![
                    (
                        Duration::ZERO,
                        super::Call::Play {
                            feedback: 1,
                            intensity: None,
                            length: None,
                        },
                    ),
                    (Duration::from_secs(5), super::Call::Stop),
                ],
                next: 0,
            })
            .ok()
            .expect("mailbox open");
        let deadline = Instant::now() + Duration::from_secs(2);
        while events.lock().is_empty() {
            assert!(Instant::now() < deadline, "first step did not play");
            std::thread::yield_now();
        }
        // Closing w2 does not stop w1's active continuous playback.
        mailbox.cancel(win32_2.identity);
        hold_for(Duration::from_millis(40));
        assert_eq!(*events.lock(), [(1, true)]);

        // Closing w1 stops w1's active playback without killing the worker.
        mailbox.cancel(win32_1.identity);
        while events.lock().len() < 2 {
            assert!(Instant::now() < deadline, "owner cancellation did not stop");
            std::thread::yield_now();
        }
        assert_eq!(*events.lock(), [(1, true), (0, false)]);
        mailbox.close();
        w1.close_now();
        w2.close_now();
    }

    #[test]
    fn input_haptics_device_type_roundtrip_and_query_do_not_panic() {
        use super::input_haptics::{HapticDeviceType, current_thread_controller};

        for (raw, expected) in [
            (0, Some(HapticDeviceType::None)),
            (1, Some(HapticDeviceType::Generic)),
            (2, Some(HapticDeviceType::Pen)),
            (3, Some(HapticDeviceType::Touchpad)),
            (4, Some(HapticDeviceType::Mouse)),
            (-1, None),
            (5, None),
        ] {
            assert_eq!(HapticDeviceType::from_raw(raw), expected, "raw={raw}");
        }

        // On any host (with or without a haptic touchpad), querying the current thread's
        // `InputHapticsManager` must succeed or return `None` without panicking.
        let _ = current_thread_controller();
    }
}
