//! What the engine hears of a GPU device an application made
//! (ADR-0554 §6).
//!
//! wgpu keeps one uncaptured-error handler and one device-lost callback a
//! device, and on a borrowed device both are the application's.
//! [`DeviceWatch`] stands behind them: it takes the errors the engine's own
//! calls raised, leaves the application the rest, and tells every context on
//! the device of its loss. Which errors are the engine's is read from a mark
//! each thread carries while it runs a call of the engine
//! ([`EngineCall`]), since wgpu calls the handler inside the call that raised
//! the error, on the thread that made it. The mark names the record of the
//! context that is calling ([`FrameErrors`]), so two contexts may draw on one
//! device from two threads and neither reads a fault of the other's.
//!
//! The engine's own device has no watch: its handlers are installed with its
//! domain and hear everything, whatever thread raised it.

use std::cell::RefCell;
use std::marker::PhantomData;
use std::sync::{Arc, Weak};

use flui_foundation::{panic::contain_os_entry, sync::CrossThreadMutex};

use crate::device::{domain::DeviceDomain, frame_errors::FrameErrors};

thread_local! {
    /// The engine call this thread runs on a borrowed device, if any.
    static CALLING: RefCell<Option<EngineCaller>> = const { RefCell::new(None) };
}

/// Runs when the driver reports the device lost: a context's `loss_wake`.
pub(crate) type LossWake = Arc<dyn Fn() + Send + Sync>;

/// What the engine hears through of a [`wgpu::Device`] an application made
/// and lends it ([`HostDevice`](crate::device::HostDevice)).
///
/// The device's uncaptured-error handler and its device-lost callback stay
/// the application's, wgpu keeping one of each a device. An application
/// without handlers of its own gives them to the watch, which cannot then be
/// forgotten:
///
/// ```no_run
/// # fn borrow(device: &wgpu::Device) {
/// use flui_engine::device::DeviceWatch;
///
/// let watch = DeviceWatch::install(
///     device,
///     |error| eprintln!("the application's GPU error: {error}"),
///     |reason, message| eprintln!("the device is lost ({reason:?}): {message}"),
/// );
/// # let _ = watch;
/// # }
/// ```
///
/// Where another part of the application owns the handlers, it passes on what
/// they hear: see [`Self::forwarded`].
///
/// **A device has one watch.** Every interface drawn on the device is given a
/// clone of it, one made again after another was dropped included.
#[derive(Clone)]
pub struct DeviceWatch {
    shared: Arc<Shared>,
}

/// ADR-0323 §2's `handle`: wgpu calls the device's handlers on whichever
/// thread raised the error or found the loss.
struct Shared {
    device_reports: CrossThreadMutex<DeviceReports>,
}

#[derive(Default)]
struct DeviceReports {
    /// The device is gone, and every context told of it.
    lost: bool,
    /// wgpu dropped the handler [`DeviceWatch::install`] gave the device:
    /// another one hears its errors.
    displaced: bool,
    /// The contexts on the device, and what each has woken on a loss.
    contexts: Vec<(Weak<DeviceDomain>, Option<LossWake>)>,
}

impl std::fmt::Debug for DeviceWatch {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let device_reports = self.shared.device_reports.lock();
        formatter
            .debug_struct("DeviceWatch")
            .field("lost", &device_reports.lost)
            .field("displaced", &device_reports.displaced)
            .finish_non_exhaustive()
    }
}

/// The watch as the handler it installed holds it: wgpu drops the handler
/// when another replaces it, or with the device.
struct InstalledWatch(DeviceWatch);

impl InstalledWatch {
    fn takes(&self, error: &wgpu::Error) -> bool {
        self.0.takes(error)
    }
}

impl Drop for InstalledWatch {
    fn drop(&mut self) {
        self.0.shared.device_reports.lock().displaced = true;
    }
}

impl DeviceWatch {
    /// A watch that hears through handlers it installs on `device`, in place
    /// of the ones there. `on_error` hears every error that is not the
    /// engine's, and `on_loss` the loss of the device, after the engine has
    /// marked its contexts lost.
    ///
    /// A second `install` on a device, or a handler the application sets
    /// later, replaces this one, as wgpu does. An interface on this watch
    /// then draws no frame and answers
    /// [`Error::GpuErrorHandlerReplaced`](crate::error::Error::GpuErrorHandlerReplaced):
    /// it could no longer tell a frame the device refused from one it drew.
    ///
    /// Both are called from inside wgpu's own calls, the engine's included,
    /// and a panic of theirs unwinds through them, as it does without the
    /// watch.
    #[must_use]
    pub fn install(
        device: &wgpu::Device,
        on_error: impl Fn(wgpu::Error) + Send + Sync + 'static,
        on_loss: impl Fn(wgpu::DeviceLostReason, String) + Send + 'static,
    ) -> Self {
        let watch = Self::forwarded();
        let installed_watch = InstalledWatch(watch.clone());
        device.on_uncaptured_error(Arc::new(move |error: wgpu::Error| {
            if !installed_watch.takes(&error) {
                on_error(error);
            }
        }));
        let hears = watch.clone();
        device.set_device_lost_callback(move |reason, message| {
            hears.lost();
            on_loss(reason, message);
        });
        watch
    }

    /// A watch that hears what the application's own handlers pass on:
    /// [`takes`](Self::takes) from the uncaptured-error handler,
    /// [`lost`](Self::lost) from the device-lost callback.
    ///
    /// ```no_run
    /// # fn borrow(device: &wgpu::Device) {
    /// use std::sync::Arc;
    /// use flui_engine::device::DeviceWatch;
    ///
    /// let watch = DeviceWatch::forwarded();
    /// let errors = watch.clone();
    /// device.on_uncaptured_error(Arc::new(move |error: wgpu::Error| {
    ///     if !errors.takes(&error) {
    ///         eprintln!("the application's GPU error: {error}");
    ///     }
    /// }));
    /// let losses = watch.clone();
    /// device.set_device_lost_callback(move |_reason, _message| losses.lost());
    /// # }
    /// ```
    ///
    /// The engine cannot tell a handler that passes nothing on: wgpu does not
    /// say which handler a device has. A submission the device refuses and a
    /// lost device are found without it. The engine's other errors then reach
    /// the application's handler as if they were its own, and a pipeline the
    /// device refused stays refused until the application hands over another
    /// device.
    #[must_use]
    pub fn forwarded() -> Self {
        Self {
            shared: Arc::new(Shared {
                device_reports: CrossThreadMutex::new(DeviceReports::default()),
            }),
        }
    }

    /// Whether `error`, which the device's uncaptured-error handler was
    /// called with, is the engine's: raised by a call the engine is making on
    /// this thread. The engine then has it, and the application does nothing
    /// more with it.
    ///
    /// Called from the handler itself, before it returns: another thread, or
    /// a later time, answers `false`.
    ///
    /// An error one of the application's own callbacks raises while the
    /// engine submits (wgpu runs `map_async` and `on_submitted_work_done`
    /// callbacks inside `Queue::submit`) counts as the engine's. An error
    /// scope the application holds open around a call of the engine hears its
    /// errors before any handler does. In a browser's WebGPU errors arrive
    /// after the call that made them: the engine reads its own from error
    /// scopes, and the answer is `false`.
    #[must_use = "an error that is not the engine's is the application's to handle"]
    pub fn takes(&self, error: &wgpu::Error) -> bool {
        let errors = CALLING.try_with(|calling| {
            calling
                .borrow()
                .as_ref()
                .filter(|caller| Arc::ptr_eq(&caller.watch.shared, &self.shared))
                .map(|caller| Arc::clone(&caller.errors))
        });
        // A thread past its locals' destructors makes no call of the engine.
        let Ok(Some(errors)) = errors else {
            return false;
        };
        let _in_a_window = errors.record(error);
        true
    }

    /// Tells the engine that the device is lost: from the device-lost
    /// callback, or from wherever the application learns of it. Every
    /// interface on the device draws nothing more until it is given another.
    /// A second call does nothing.
    pub fn lost(&self) {
        let contexts = {
            let mut device_reports = self.shared.device_reports.lock();
            if std::mem::replace(&mut device_reports.lost, true) {
                return;
            }
            std::mem::take(&mut device_reports.contexts)
        };
        // Every context is marked before the first wake runs, so a wake
        // finds the loss wherever it looks. What a wake captured is the
        // owner's, so its `Drop` is contained as its call is, that of a
        // context already gone included.
        let contexts: Vec<_> = contexts
            .into_iter()
            .map(|(domain, wake)| {
                let domain = domain.upgrade();
                if let Some(domain) = &domain {
                    domain.mark_lost();
                }
                (domain, wake)
            })
            .collect();
        for (domain, wake) in contexts {
            if let Some(wake) = wake {
                if domain.is_some() {
                    contain_os_entry("wgpu device lost wake", || wake());
                }
                release(wake);
            }
            // This may be the last reference to the domain, whose `Drop`
            // polls the device once more.
            contain_os_entry("wgpu device lost release", move || drop(domain));
        }
    }

    /// Whether the handler this watch installed is no longer the device's.
    pub(crate) fn is_displaced(&self) -> bool {
        self.shared.device_reports.lock().displaced
    }

    /// Whether the device is lost.
    pub(crate) fn is_lost(&self) -> bool {
        self.shared.device_reports.lock().lost
    }

    /// Has `domain` marked lost, and `wake` run, once the device is lost: in
    /// place of what `domain` asked for before. Of a device lost already
    /// `domain` hears at once, its wake included: the loss may have come
    /// between the owner's last look and this call.
    pub(crate) fn tell_of_loss(&self, domain: &Arc<DeviceDomain>, wake: Option<LossWake>) {
        let told = Arc::downgrade(domain);
        // What leaves the list may hold the last of an owner's captures,
        // whose `Drop` is not run under the lock.
        let mut left = Vec::new();
        let missed = {
            let mut device_reports = self.shared.device_reports.lock();
            if device_reports.lost {
                Some(wake)
            } else {
                left.extend(device_reports.contexts.extract_if(.., |(context, _)| {
                    context.ptr_eq(&told) || context.strong_count() == 0
                }));
                device_reports.contexts.push((told, wake));
                None
            }
        };
        if let Some(wake) = missed {
            domain.mark_lost();
            if let Some(wake) = wake {
                contain_os_entry("wgpu device lost wake", || wake());
                release(wake);
            }
        }
        left.into_iter()
            .filter_map(|(_, wake)| wake)
            .for_each(release);
    }
}

/// Lets a wake go. What it captured is its owner's, and the owner may be another context than
/// the one that calls, so a panic of its `Drop` ends here.
fn release(wake: LossWake) {
    contain_os_entry("wgpu device lost wake release", move || drop(wake));
}

/// Which engine call a thread runs: the watch of the device it calls and the
/// record its errors go to.
#[derive(Clone)]
pub(crate) struct EngineCaller {
    watch: DeviceWatch,
    errors: Arc<FrameErrors>,
}

impl EngineCaller {
    pub(crate) fn new(watch: DeviceWatch, errors: Arc<FrameErrors>) -> Self {
        Self { watch, errors }
    }

    /// The call this thread runs, for a thread that works for it to
    /// [`enter`](Self::enter); `None` on the engine's own device.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn current() -> Option<Self> {
        CALLING.with_borrow(Clone::clone)
    }

    /// Marks this thread as running the call until the answer drops.
    pub(crate) fn enter(self) -> EngineCall {
        EngineCall {
            mark: Mark::Over(CALLING.replace(Some(self))),
            _of_this_thread: PhantomData,
        }
    }
}

/// The mark of a thread that runs an engine call on a borrowed device: the
/// errors raised on it until this drops are the engine's
/// ([`DeviceWatch::takes`]). It is empty on the engine's own device, whose
/// handler asks for no mark.
#[must_use = "the mark goes with this value"]
pub(crate) struct EngineCall {
    mark: Mark,
    _of_this_thread: PhantomData<*const ()>,
}

enum Mark {
    /// The engine's own device: nothing to put back.
    Absent,
    /// What the thread ran before, put back on drop.
    Over(Option<EngineCaller>),
}

impl EngineCall {
    /// No mark: a call on the engine's own device.
    pub(crate) const fn unmarked() -> Self {
        Self {
            mark: Mark::Absent,
            _of_this_thread: PhantomData,
        }
    }
}

impl Drop for EngineCall {
    fn drop(&mut self) {
        if let Mark::Over(before) = std::mem::replace(&mut self.mark, Mark::Absent) {
            drop(CALLING.replace(before));
        }
    }
}

static_assertions::assert_impl_all!(DeviceWatch: Send, Sync);
static_assertions::assert_not_impl_any!(EngineCall: Send);
