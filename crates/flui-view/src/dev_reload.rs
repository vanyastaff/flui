//! The development-reload seam (ADR-0311 §1).
//!
//! A reload tool (`flui-hot-reload`'s image hook and scene plugin today)
//! implements [`DevReloadHook`]; the application installs the instance on its
//! configuration (`flui_app::AppConfig::dev_reload`), and the host drives
//! it. The trait lives here, below the runtime, so the host never names the
//! tool and the tool never names the host: `flui-app` has no edge to any
//! reload crate, and a reload package reaches this module through `flui-sdk`
//! (`flui_sdk::view::dev_reload`).
//!
//! # What the host promises
//!
//! Which methods a host calls depends on the platform:
//!
//! | Host | `attach` / `detach` | `poll` | `scene_frame` |
//! |------|---------------------|--------|---------------|
//! | desktop, iOS | yes | yes | every frame, for a hook that [draws scenes](DevReloadHook::draws_scenes) |
//! | Android | no | no | the same |
//! | web | no | no | no |
//!
//! So an image hook ([`DevReloadHook::poll`]-driven) does nothing on Android,
//! and a scene plugin ([`DevReloadHook::scene_frame`]) draws on every native
//! host; the Android host logs which calls it makes when a hook is installed.
//! Where a host calls them:
//!
//! - [`DevReloadHook::attach`] runs once per event loop, on the owner thread,
//!   before the first window opens; [`DevReloadHook::detach`] runs once when
//!   that loop ends. A hook is never attached twice without a detach between.
//! - [`DevReloadHook::poll`] runs on the owner thread at each UI runtime's frame
//!   boundary, before the frame's own work, and, in a loop with no UI runtime,
//!   in the owner turn its wake gives; it reports the newest version the
//!   tool built ([`ReloadEvent::Loaded`]). The host keeps one record per loop
//!   (ADR-0393 §3): a version of the layout the application was composed from
//!   reassembles every UI runtime once, each at its own next boundary (an idle
//!   window reassembles when it next draws, to the latest version). A version
//!   of another layout restarts the application (ADR-0393 §4): the desktop
//!   loop runs the entry through [`DevReloadHook::run_entry`] and composes what
//!   it hands over; a host that cannot restart in the process reports
//!   [`RestartFailure::NoApplication`]. A version reported
//!   twice changes nothing. The first version after `attach` is taken as the
//!   one the application was composed from, so every UI runtime reassembles
//!   to it once. Each result goes back through
//!   [`DevReloadHook::applied`] (a reassemble once for the version, when every UI runtime that
//!   reassembled to it ended the frame after, ADR-0394 §4), then to the loop's development agents
//!   ([`DevAgentHook::code_reloaded`](crate::dev_agent::DevAgentHook::code_reloaded)).
//! - [`DevReloadHook::scene_frame`] runs on the owner thread at the start of
//!   each window's frame, before the widget pipeline, with the window's
//!   physical size: not while the window's frames are off, nor for a hook that
//!   draws no scenes. An application with one that does draws every window on
//!   the owner thread, on every host, within the call that lends the scene.
//! - A hook that panics in any method is dropped and never called again; the
//!   frame that caught the panic continues without a reload.
//!
//! The per-call seam ADR-0094 §1 also describes, which routes each framework
//! call into user code through a patcher's jump table, arrives with a code
//! patcher that needs it.

use std::{fmt, num::NonZeroU64, rc::Rc, sync::Arc};

mod image;

mod adopter_table;
pub use adopter_table::{AdopterEntry, AdopterTable};
pub use image::{Adopter, Adoptions, CodeAddress, ImageCode, ReassembleImage};

use flui_layer::Scene;

/// The build a tree is made from (ADR-0393 §3). The tool that builds the application mints it,
/// and the hook reads it from the build's manifest; the host compares it for equality and never
/// orders or interprets it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct CodeVersion {
    /// Equal for two builds whose kept values the later build may read.
    pub layout: LayoutEpoch,
    /// Differs for every build.
    pub revision: Revision,
}

impl CodeVersion {
    /// The version of a build laid out as `layout`, its `revision` the build's own.
    #[must_use]
    pub const fn new(layout: LayoutEpoch, revision: Revision) -> Self {
        Self { layout, revision }
    }
}

/// Which builds may read each other's kept values: two are equal or they are not.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LayoutEpoch(NonZeroU64);

impl LayoutEpoch {
    /// The epoch a tool wrote into a manifest; `None` for zero.
    #[must_use]
    pub const fn try_new(raw: u64) -> Option<Self> {
        match NonZeroU64::new(raw) {
            Some(raw) => Some(Self(raw)),
            None => None,
        }
    }

    /// The integer a manifest holds.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0.get()
    }
}

/// One build: two are equal or they are not.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Revision(NonZeroU64);

impl Revision {
    /// The revision a tool wrote into a manifest; `None` for zero.
    #[must_use]
    pub const fn try_new(raw: u64) -> Option<Self> {
        match NonZeroU64::new(raw) {
            Some(raw) => Some(Self(raw)),
            None => None,
        }
    }

    /// The integer a manifest holds.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0.get()
    }
}

/// What a development reload driver observed since its last poll.
///
/// Deliberately exhaustive: a host derives the reload from the version and its own record
/// (ADR-0393 §3), and a new event must not compile until each host gives it a meaning.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a host derives the reload from each event, so a new event must not compile until each host gives it one"
)]
pub enum ReloadEvent {
    /// No new code is loaded.
    Unchanged,
    /// New code is loaded and this is its version.
    Loaded(CodeVersion),
}

/// What the host did with a version, reported to [`DevReloadHook::applied`] after the turn
/// that applied it.
#[derive(Debug)]
#[non_exhaustive]
pub enum ReloadOutcome<'a> {
    /// The application's UI runtimes reassembled to `version`: every element rebuilt with the
    /// code now loaded, every `State` kept. Reported once for the version, when each UI runtime
    /// that reassembled to it ended the frame after (ADR-0394 §4).
    #[non_exhaustive]
    Reassembled {
        /// The version the UI runtimes now run.
        version: CodeVersion,
        /// The view types whose elements still run the code of an earlier image after it, in any
        /// UI runtime, each named once (ADR-0394 §4).
        behind: &'a [&'static str],
    },
    /// The application was composed again from `version`.
    #[non_exhaustive]
    Restarted {
        /// The version the application was composed from.
        version: CodeVersion,
        /// What the later application configured that the restart left as
        /// the process started it: a process restart applies it.
        unapplied: Unapplied,
        /// Why a reassemble raised to this restart (ADR-0394 §2); `None` when no reassemble raised
        /// before it ran. A version of another layout loaded after a raise keeps the raise.
        raised: Option<RaiseReason>,
    },
    /// The restart did not compose an application; the host has none until a later version
    /// composes one.
    #[non_exhaustive]
    RestartFailed {
        /// The version the restart was for.
        version: CodeVersion,
        /// Why it composed nothing.
        reason: RestartFailure<'a>,
    },
}

impl<'a> ReloadOutcome<'a> {
    /// The UI runtimes reassembled to `version`, with the elements of the view types `behind`
    /// still running an earlier image's code.
    #[must_use]
    pub const fn reassembled(version: CodeVersion, behind: &'a [&'static str]) -> Self {
        Self::Reassembled { version, behind }
    }

    /// The application was composed again from `version`; `unapplied` is what
    /// the later application configured that the restart did not apply, and `raised` why a
    /// reassemble raised to it.
    #[must_use]
    pub const fn restarted(
        version: CodeVersion,
        unapplied: Unapplied,
        raised: Option<RaiseReason>,
    ) -> Self {
        Self::Restarted {
            version,
            unapplied,
            raised,
        }
    }

    /// The restart for `version` composed no application, for `reason`.
    #[must_use]
    pub const fn restart_failed(version: CodeVersion, reason: RestartFailure<'a>) -> Self {
        Self::RestartFailed { version, reason }
    }
}

/// Why a reassemble raised to a restart (ADR-0394 §2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum RaiseReason {
    /// The adopt of an element of this view type was refused: its size or alignment changed
    /// under its type, so only a restart brings it onto the new code.
    #[non_exhaustive]
    ElementRefused {
        /// The view type, as [`core::any::type_name`] names it.
        view: &'static str,
    },
}

impl RaiseReason {
    /// The adopt of an element of `view` was refused.
    #[must_use]
    pub const fn element_refused(view: &'static str) -> Self {
        Self::ElementRefused { view }
    }
}

/// What a later application configured that a restart leaves as the process
/// started it (ADR-0393 §4): the loop's own parts, made before any
/// application code ran. A process restart applies each.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Unapplied {
    /// The application configures its executors: the loop keeps the pools it
    /// started with, on which the host runs its own work.
    pub executors: bool,
}

impl Unapplied {
    /// `self`, with the executors left unapplied when `executors` holds.
    #[must_use]
    pub const fn executors(mut self, executors: bool) -> Self {
        self.executors = executors;
        self
    }
}

/// Why a restart composed no application.
#[derive(Debug)]
#[non_exhaustive]
pub enum RestartFailure<'a> {
    /// The application's entry panicked.
    EntryPanicked,
    /// The entry returned without handing an application over, or the host
    /// cannot restart in the process.
    NoApplication,
    /// The handed application is one the host's `run` refuses, or composing it failed; the
    /// error is the host's.
    Launch(&'a (dyn std::error::Error + 'static)),
    /// User code that composing runs (a plugin's registration, a service's start) panicked.
    ComposePanicked,
}

/// Asks the host for a frame, from any thread.
///
/// A hook keeps the value [`DevReloadHook::attach`] gives it and calls
/// [`Self::wake`] when it has something for the next
/// [`DevReloadHook::poll`] to report: an idle event loop produces no frames,
/// so without a wake a change would wait for unrelated input.
#[derive(Clone)]
pub struct ReloadWake(Arc<dyn Fn() + Send + Sync>);

impl ReloadWake {
    /// Wrap the host's frame request.
    pub fn new(wake: impl Fn() + Send + Sync + 'static) -> Self {
        Self(Arc::new(wake))
    }

    /// Ask the host for a frame. Cheap, callable from any thread, and
    /// harmless after the loop has ended.
    pub fn wake(&self) {
        (self.0)();
    }
}

impl fmt::Debug for ReloadWake {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ReloadWake").finish_non_exhaustive()
    }
}

/// A development reload driver the application installs and the host calls
/// on the owner thread. See the [module docs](self) for the call order.
///
/// `Send` because the instance travels inside the application's
/// configuration, which is `Send`; the host still calls it only on the owner
/// thread, so an implementation needs no `Sync` and no locking of its own.
///
/// # Example
///
/// ```
/// use flui_view::dev_reload::{
///     CodeVersion, DevReloadHook, LayoutEpoch, ReloadEvent, ReloadWake, Revision,
/// };
///
/// fn first_build() -> CodeVersion {
///     let layout = LayoutEpoch::try_new(1).expect("1 is not zero");
///     CodeVersion::new(layout, Revision::try_new(1).expect("1 is not zero"))
/// }
///
/// /// Reports one build after the host attaches it.
/// #[derive(Default)]
/// struct OneBuild {
///     wake: Option<ReloadWake>,
///     pending: bool,
/// }
///
/// impl DevReloadHook for OneBuild {
///     fn draws_scenes(&self) -> bool {
///         false
///     }
///
///     fn attach(&mut self, wake: ReloadWake) {
///         self.pending = true;
///         wake.wake();
///         self.wake = Some(wake);
///     }
///
///     fn detach(&mut self) {
///         self.wake = None;
///     }
///
///     fn poll(&mut self) -> ReloadEvent {
///         if std::mem::take(&mut self.pending) {
///             ReloadEvent::Loaded(first_build())
///         } else {
///             ReloadEvent::Unchanged
///         }
///     }
/// }
///
/// let mut hook = OneBuild::default();
/// hook.attach(ReloadWake::new(|| {}));
/// assert_eq!(hook.poll(), ReloadEvent::Loaded(first_build()));
/// assert_eq!(hook.poll(), ReloadEvent::Unchanged);
/// hook.detach();
/// ```
pub trait DevReloadHook: Send + 'static {
    /// Once per event loop, before the first window: keep `wake` to ask for
    /// a frame when there is something to poll, and start any background
    /// work (an artifact watcher).
    fn attach(&mut self, wake: ReloadWake);

    /// The loop is ending: stop background work and drop `wake`. The host
    /// pairs every `attach` with one `detach`.
    fn detach(&mut self) {}

    /// At each UI runtime's frame boundary, and in a loop with no UI runtime in
    /// the owner turn the wake gives: what changed since the last poll.
    fn poll(&mut self) -> ReloadEvent;

    /// Restart: run the entry of the code now loaded, on the owner thread, while the host's
    /// hand-over is open (ADR-0393 §4). A development launcher also calls it once before the
    /// loop [`attach`](Self::attach)es the hook, to compose the first application
    /// (ADR-0394 §1), so a mechanism loads its first code here when none is loaded yet. The
    /// default runs nothing, for a mechanism that cannot restart in the process.
    fn run_entry(&mut self) {}

    /// What the host did with a version, after the turn that applied it: once per UI runtime
    /// that reassembled and once per restart, succeeded or failed. The default ignores it.
    fn applied(&mut self, _outcome: &ReloadOutcome<'_>) {}

    /// The code of the image built as `version`, if this hook loaded it (ADR-0394 §2): the loop
    /// asks at each reassemble of a UI runtime to a version, and that runtime's build owner keeps
    /// it and adopts elements into it until the next. The default is `None`, for a hook that loads
    /// no images.
    fn image_code(&self, _version: CodeVersion) -> Option<Rc<dyn ImageCode>> {
        None
    }

    /// Whether [`scene_frame`](Self::scene_frame) draws: asked once, as the application installs
    /// the hook, where a panic is the application's own. A host asks only a hook that says so for
    /// its frames, and then draws every window on the thread that calls it, where others may draw
    /// on a thread of their own: a scene is lent for the call alone. Every hook answers, so one
    /// with a `scene_frame` of its own is not left unasked without a word.
    fn draws_scenes(&self) -> bool;

    /// Let a loaded scene plugin draw this frame instead of the widget tree
    /// (a scene plugin, on every native host, for a hook that
    /// [`draws_scenes`](Self::draws_scenes)). Returns `true` when `render`
    /// succeeded, in which case the host skips the widget pipeline for this
    /// frame.
    ///
    /// The callback's second argument requests a fresh font identity namespace
    /// for the plugin image. It starts true and becomes true after loading a
    /// replacement image. Return true only after successful rendering; false
    /// or unwind preserves the reset request for the next attempt.
    ///
    /// The default draws nothing.
    ///
    /// # Safety
    ///
    /// `render` must not retain any scene payload, layer clone or annotation
    /// whose storage, code or vtable depends on the plugin image beyond this call,
    /// including when it unwinds. The hook may unload that image on its next
    /// call or when dropped. Borrowing the scene alone does not prevent its
    /// shared payloads from being cloned.
    ///
    /// `tests/ui/scene_frame_is_unsafe.rs` pins the diagnostic (`tests/trybuild_ui.rs`).
    ///
    /// A caller meeting the payload lifetime contract acknowledges it explicitly:
    ///
    /// ```
    /// use flui_view::dev_reload::DevReloadHook;
    /// fn render_frame(hook: &mut dyn DevReloadHook) {
    ///     // SAFETY: this callback retains no plugin-backed data.
    ///     unsafe { hook.scene_frame(100.0, 100.0, &mut |_scene, _reset_fonts| true); }
    /// }
    /// ```
    #[expect(unsafe_code, reason = "plugin payload lifetime is a caller obligation")]
    unsafe fn scene_frame(
        &mut self,
        _width: f64,
        _height: f64,
        _render: &mut dyn FnMut(&Scene, bool) -> bool,
    ) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    struct PollOnly;

    impl DevReloadHook for PollOnly {
        fn draws_scenes(&self) -> bool {
            false
        }

        fn attach(&mut self, _wake: ReloadWake) {}

        fn poll(&mut self) -> ReloadEvent {
            ReloadEvent::Unchanged
        }
    }

    #[test]
    fn scene_frame_default_never_calls_render() {
        let mut calls = 0;
        // SAFETY: PollOnly uses the default, which supplies no plugin payload.
        #[expect(unsafe_code, reason = "`scene_frame` is an `unsafe fn`")]
        let drew = unsafe {
            PollOnly.scene_frame(10.0, 10.0, &mut |_scene, _reset_fonts| {
                calls += 1;
                true
            })
        };
        assert!(!drew, "the default claims no frame");
        assert_eq!(calls, 0, "the default never renders");
    }

    #[test]
    fn a_wake_clone_calls_the_same_host_request() {
        let wakes = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&wakes);
        let wake = ReloadWake::new(move || {
            counted.fetch_add(1, Ordering::Relaxed);
        });
        let cloned = wake.clone();
        wake.wake();
        drop(wake);
        cloned.wake();
        assert_eq!(wakes.load(Ordering::Relaxed), 2);
    }
}
