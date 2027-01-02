//! Native recording capture (ADR-0215 §4), in debug builds with the
//! `native-capture` feature.
//!
//! [`capture`] installs a sink on the calling thread. Every
//! [`ContactRegistry`](crate::input::assembly::ContactRegistry) created on that thread while
//! it is installed — a backend's window registry included — reports each
//! call that shapes its output: its clock and setup, each reading or
//! coalesced batch, device hot-plug and cancellation. That journal is a
//! native recording: replaying it through the same calls reproduces the
//! input the backend delivered. A loop's application delivery, a window's
//! delivery and a platform created there journal the same way: what they
//! handed the application, and what the platform answered its reads of the
//! system with. A sink receives it: [`recorder`](super::recorder)
//! folds it into recordings, which [`codec`](super::codec) writes; a build
//! without the feature links neither.
//!
//! A capture is identified by its session, not by an index: a registry
//! reports to the capture that was installed when it was created, for as
//! long as that capture's guard lives, even after another capture replaced
//! it for newer registries. Calls are reported before the registry acts on
//! them, so a sink that panics leaves the registry unchanged; the panic ends
//! that capture. Calls a sink causes from inside itself are not reported.

use std::cell::RefCell;
use std::num::NonZeroU64;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};
use std::time::Duration;

use flui_foundation::sync::CrossThreadReentrantMutex;
use flui_platform::EventTime;
use flui_platform::input::keyboard::KeyEvent;
use flui_platform::input::pointer::PointerKind;
use flui_platform::{
    DisplaySnapshot, ImeEvent, SessionEndPhase, SystemNotice, SystemPreferences, WindowState,
};
use flui_protocol::native_recording::{CloseAnswer, CloseCause, CutReason, Stream};

use crate::error::PlatformError;
use crate::input::assembly::{
    ClickSettings, ContactScroll, CounterAnchor, NativeCancel, NativeClock, NativeContact,
    NativeDevice, NativeReading, NativeSurface, WheelReading,
};
use crate::input::assembly::{TouchpadFrame, ViewportReading};
use crate::journal::store::{StoreFocus, StoreLock};

/// One registry call, as a native recording holds it.
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub enum CapturedCall<'a> {
    /// The registry was created on a clock with these anchors.
    Started {
        /// The epoch instant.
        epoch: EventTime,
        /// System uptime at the epoch.
        uptime: Duration,
        /// The performance counter at the epoch, when the host has one.
        counter: Option<CounterAnchor>,
    },
    /// `contact` is given pointer identity one.
    ReservedContact(NativeContact),
    /// Pointer identities are minted from this one.
    FirstPointer(NonZeroU64),
    /// Device identities are minted from this one.
    FirstDevice(NonZeroU64),
    /// The OS click thresholds changed.
    ClickSettings(Option<ClickSettings>),
    /// One reading was decoded.
    Reading(&'a NativeReading),
    /// A batch was decoded: readings coalesced before `current`, oldest first,
    /// and the ones predicted after it.
    Batch {
        /// The coalesced readings.
        coalesced: &'a [NativeReading],
        /// The predicted readings.
        predicted: &'a [NativeReading],
        /// The reading the batch decodes as.
        current: &'a NativeReading,
    },
    /// A device was announced.
    AddDevice {
        /// Its label.
        device: NativeDevice,
        /// Its kind.
        kind: PointerKind,
        /// When.
        time: EventTime,
    },
    /// A device was retired.
    RemoveDevice {
        /// Its label.
        device: NativeDevice,
        /// When.
        time: EventTime,
    },
    /// Every contact on a surface ended.
    CancelSurface {
        /// The surface.
        surface: NativeSurface,
        /// When.
        time: EventTime,
        /// Why.
        reason: NativeCancel,
    },
    /// The contacts labelled `contact` on a surface ended.
    CancelContact {
        /// The surface.
        surface: NativeSurface,
        /// The label.
        contact: NativeContact,
        /// When.
        time: EventTime,
        /// Why.
        reason: NativeCancel,
    },
    /// A precision touchpad's viewport reported `reading` at `frame`, which
    /// the touchpad's assembler decodes (`TouchpadAssembler::assemble`, the
    /// Win32 input's). The pinch readings it derives are not reported on their
    /// own: replaying this call derives them again.
    Viewport {
        /// What the viewport reported.
        reading: ViewportReading,
        /// Where and when.
        frame: TouchpadFrame,
    },
    /// A touchpad's open manipulation ended as cancelled at `frame`
    /// (`TouchpadAssembler::abandon`, the Win32 input's).
    ViewportAbandoned {
        /// Where and when.
        frame: TouchpadFrame,
    },
    /// A mouse wheel turned ([`ContactRegistry::wheel`]).
    ///
    /// [`ContactRegistry::wheel`]: crate::input::assembly::ContactRegistry::wheel
    Wheel(&'a WheelReading),
    /// A contact scrolled ([`ContactRegistry::scroll`]).
    ///
    /// [`ContactRegistry::scroll`]: crate::input::assembly::ContactRegistry::scroll
    Scroll(&'a ContactScroll),
    /// A stream other than a registry's was opened: a loop's application
    /// delivery, or a window's delivery.
    Opened(Stream),
    /// The host reported a system notice to the application.
    Notice(SystemNotice),
    /// The host asked the application about a phase of the session ending.
    SessionEnd(SessionEndPhase),
    /// The user reopened the application.
    Reopen,
    /// The window's input method delivered an event.
    Ime(&'a ImeEvent),
    /// The window delivered a key event.
    Key(&'a KeyEvent),
    /// The application read the system preferences, and this is what the
    /// platform answered.
    Preferences(Result<&'a SystemPreferences, &'a PlatformError>),
    /// The application read the displays, and this is what the platform
    /// answered.
    Displays(Result<&'a DisplaySnapshot, &'a PlatformError>),
    /// A window published a snapshot that differs from the one before it.
    WindowState(&'a WindowState),
    /// The window was told which text store its input method serves, or that
    /// it serves none.
    StoreFocus(Option<StoreFocus>),
    /// The window's input method was granted a lock on a text store, and
    /// made these calls in it.
    StoreLock(&'a StoreLock),
    /// The window system asked to close the window, and its handler answered.
    CloseRequest {
        /// What the handler answered.
        answer: CloseAnswer,
        /// The request waited behind a running method of the handler, or came
        /// from another thread: the window system was told to keep the window.
        queued: bool,
    },
    /// The source journals nothing from here: a sink drops what it reports
    /// later.
    Cut(CutReason),
    /// The window closed: its handler heard `closed`.
    Closed(CloseCause),
}

/// Which registry of a capture a call came from: registries are numbered in
/// the order they were created while the capture was installed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CaptureSource(pub u32);

type Sink = Box<dyn FnMut(CaptureSource, CapturedCall<'_>) + Send>;

/// One capture. A registry may move to another thread (the headless
/// backend's is shared), so its calls can arrive from any thread: the lock
/// serializes them in call order, and is reentrant so a call the sink causes
/// on its own thread finds the sink out and is skipped instead of
/// deadlocking.
struct Session {
    sink: CrossThreadReentrantMutex<RefCell<Option<Sink>>>,
    /// Whether the sink wants rows now, as its owner last said: a source
    /// whose rows cost work to build (a text store lock) reads it and builds
    /// nothing while it is `false`. A value, never a question to the sink.
    wanted: Arc<AtomicBool>,
}

/// The capture new registries on this thread report to, and the number its
/// next source takes: only this thread numbers sources, so the counter needs
/// no lock. `None` before the first capture and once every number is taken.
struct InstalledCapture {
    session: Weak<Session>,
    next_source: Option<u32>,
}

thread_local! {
    /// The capture new registries on this thread report to. Exists only in
    /// debug builds with `native-capture`; no behavior reads it.
    #[cfg_attr(target_os = "android", allow(clippy::missing_const_for_thread_local, reason = "Const initializer; Android std macro false positive: https://github.com/rust-lang/rust-clippy/issues/13422"))]
    static INSTALLED: RefCell<InstalledCapture> = const {
        RefCell::new(InstalledCapture {
            session: Weak::new(),
            next_source: None,
        })
    };
}

/// Keeps a capture installed; dropping it ends the capture for every
/// registry that reports to it.
#[must_use = "the capture ends when its guard is dropped"]
pub struct CaptureGuard {
    session: Arc<Session>,
}

impl std::fmt::Debug for CaptureGuard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CaptureGuard").finish_non_exhaustive()
    }
}

impl Drop for CaptureGuard {
    fn drop(&mut self) {
        let own = Arc::downgrade(&self.session);
        INSTALLED.with(|installed_capture| {
            let mut installed_capture = installed_capture.borrow_mut();
            if installed_capture.session.ptr_eq(&own) {
                installed_capture.session = Weak::new();
            }
        });
    }
}

/// Report the calls of every registry created on this thread from now on to
/// `sink`, until the guard is dropped. A later capture replaces this one for
/// registries created after it.
pub fn capture(sink: impl FnMut(CaptureSource, CapturedCall<'_>) + Send + 'static) -> CaptureGuard {
    capture_wanting(sink, Arc::new(AtomicBool::new(true)))
}

/// [`capture`], whose sink wants rows only while `wanted` holds `true`: a
/// source whose rows cost work to build (a text store lock, which copies
/// text) builds and reports none while it is `false`. The sink's owner keeps
/// `wanted` current; reading it takes no lock and runs no code of the sink's.
pub fn capture_wanting(
    sink: impl FnMut(CaptureSource, CapturedCall<'_>) + Send + 'static,
    wanted: Arc<AtomicBool>,
) -> CaptureGuard {
    let session = Arc::new(Session {
        sink: CrossThreadReentrantMutex::new(RefCell::new(Some(Box::new(sink)))),
        wanted,
    });
    INSTALLED.with(|installed_capture| {
        *installed_capture.borrow_mut() = InstalledCapture {
            session: Arc::downgrade(&session),
            next_source: Some(0),
        };
    });
    CaptureGuard { session }
}

/// A registry's link to the capture it reports to, if any. A clone reports
/// to the same source: a window's text store host journals into its
/// delivery's stream.
#[derive(Debug, Clone, Default)]
pub(crate) struct Journal {
    session: Option<(Weak<Session>, CaptureSource)>,
}

impl Journal {
    /// Whether a call recorded now would reach a capture.
    pub(crate) fn is_reporting(&self) -> bool {
        self.session
            .as_ref()
            .is_some_and(|(session, _)| session.strong_count() > 0)
    }

    /// Whether a call recorded now would reach a capture that wants it
    /// ([`capture_wanting`]).
    pub(crate) fn is_wanted(&self) -> bool {
        self.session
            .as_ref()
            .and_then(|(session, _)| session.upgrade())
            .is_some_and(|session| session.wanted.load(Ordering::Relaxed))
    }

    /// The journal of a registry created now on `clock`, which it reports
    /// first: numbered within the installed capture, or reporting nowhere
    /// when none is installed or the capture has numbered every source it
    /// can.
    pub(crate) fn open(clock: NativeClock) -> Self {
        let journal = Self::numbered();
        let (epoch, uptime, counter) = clock.anchors();
        journal.record(CapturedCall::Started {
            epoch,
            uptime,
            counter,
        });
        journal
    }

    /// The journal of a `stream` other than a registry's opened now, which it
    /// reports first; numbered and reporting as [`Self::open`]'s.
    pub(crate) fn open_stream(stream: Stream) -> Self {
        let journal = Self::numbered();
        journal.record(CapturedCall::Opened(stream));
        journal
    }

    /// A journal numbered within the installed capture, or reporting nowhere
    /// when none is installed or the capture has numbered every source it can.
    fn numbered() -> Self {
        let numbered = INSTALLED.with(|installed_capture| {
            let mut installed_capture = installed_capture.borrow_mut();
            if installed_capture.session.strong_count() == 0 {
                return None;
            }
            let source = installed_capture.next_source?;
            installed_capture.next_source = source.checked_add(1);
            Some((installed_capture.session.clone(), CaptureSource(source)))
        });
        Self { session: numbered }
    }

    /// Report `call` to the capture, if it is still installed. The sink is
    /// moved out while it runs, so a call it causes is not reported, and a
    /// panic drops it.
    pub(crate) fn record(&self, call: CapturedCall<'_>) {
        let Some((session, source)) = &self.session else {
            return;
        };
        let Some(session) = session.upgrade() else {
            return;
        };
        let slot = session.sink.lock();
        let Some(mut sink) = slot.borrow_mut().take() else {
            return;
        };
        sink(*source, call);
        *slot.borrow_mut() = Some(sink);
    }
}
