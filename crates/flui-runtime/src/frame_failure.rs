//! Typed frame-failure reporting — the embedder-visible half of the
//! presentation-frame and sampling boundaries (ADR-0048, ADR-0199).
//!
//! A frame attempt can fail terminally when the pipeline returns a structured
//! [`flui_rendering::RenderError`] or a panic escapes its outer segment. A
//! narrower lifecycle boundary can instead recover and let the attempt
//! continue. Sampling distinguishes a source that failed before commit from
//! delivery that failed after valid state committed. Its typed
//! [`FrameFailureKind::SamplingPanic`] preserves the first cause separately
//! from any later publication blocker. A blocker drops only an admitted fresh
//! or retained attempt; delivery-only and outside-frame operations without an
//! attempt remain contained. These outcomes surface as a [`FrameFailureReport`]
//! instead of a silent skip: `tracing` carries the structured diagnostics, and an embedder
//! that registered a [`FrameFailureHandler`] via
//! `flui_app::AppConfig::frame_failure_handler` receives the typed
//! report synchronously on the UI thread. The types here are re-exported at
//! the root of `flui_app`, which is where an application names them.
//!
//! The report carries the presentation's own [`PresentationAddress`], its
//! ownership identity, so a multi-window embedder can tell *which* window
//! produced the report and decide its own response. A transient drop
//! arms the framework retry; rejected text input retains work until a layout
//! invalidation, and a contained recovery needs no retry. Repeated
//! deterministic recoveries produce one report per occurrence and frame, so
//! embedders that forward them own any throttling policy.

use std::any::{Any, TypeId};
use std::fmt;

use flui_foundation::panic::{PanicLocation, is_internal_invariant, payload_text};
use flui_foundation::{PresentationAddress, TreeContext};
use flui_rendering::RenderError;
pub use flui_rendering::pipeline::PaintPanicSite;
use flui_view::__runtime::RecoveredPanic as ViewRecoveredPanic;
use flui_view::__runtime::{LifecycleHook, RecoveredAt};

/// Panic text made safe for the application's selected diagnostics policy.
///
/// `Verbatim` retains the exact string supplied by the panic site. `Redacted`
/// retains no source text and formats as [`flui_foundation::diagnostics::REDACTED_VALUE`].
///
/// # Examples
///
/// ```
/// use flui_runtime::frame_failure::PanicText;
///
/// assert_eq!(PanicText::Verbatim("boom".into()).to_string(), "boom");
/// assert_eq!(PanicText::Redacted.to_string(), flui_foundation::diagnostics::REDACTED_VALUE);
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum PanicText {
    /// The source text is retained exactly.
    Verbatim(Box<str>),
    /// The source text is not retained.
    Redacted,
}

impl fmt::Display for PanicText {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Verbatim(message) => formatter.write_str(message),
            Self::Redacted => formatter.write_str(flui_foundation::diagnostics::REDACTED_VALUE),
        }
    }
}

/// How much source detail frame-failure diagnostics retain.
///
/// This policy filters string panic payloads before they are retained in a
/// typed [`FrameFailureReport`]. For pipeline failures it controls only the
/// text that FLUI itself materializes for `tracing`; the report continues to
/// carry the original typed [`RenderError`].
///
/// This is not a general sanitizer for a report. In particular,
/// [`FrameFailureReport`]'s `Debug` output and the typed [`RenderError`] may
/// expose source text even under [`Self::Redacted`]. Handler authors must
/// treat reports as potentially sensitive and apply their own policy before
/// formatting or forwarding them.
///
/// An application selects it with `flui_app::AppConfig::frame_failure_detail`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum FrameFailureDetail {
    /// Retain no unstructured failure text.
    Redacted,
    /// Retain the source failure text verbatim.
    Verbatim,
}

impl Default for FrameFailureDetail {
    fn default() -> Self {
        if cfg!(debug_assertions) {
            Self::Verbatim
        } else {
            Self::Redacted
        }
    }
}

/// The text a caught panic `payload` reports as under `detail`: for a host
/// that contains a panic outside the UI runtime's frame (a window installer, say)
/// and must apply the same retention policy.
///
/// A free function rather than a method so it stays off the surface of
/// `FrameFailureDetail`, which `flui-app` re-exports.
#[must_use]
pub fn panic_text(detail: FrameFailureDetail, payload: &(dyn Any + Send)) -> PanicText {
    detail.panic_text(payload).0
}

impl FrameFailureDetail {
    /// Materialize text only for a policy that is allowed to retain it.
    fn materialize(self, verbatim: impl FnOnce() -> Box<str>) -> PanicText {
        match self {
            Self::Redacted => PanicText::Redacted,
            Self::Verbatim => PanicText::Verbatim(verbatim()),
        }
    }

    /// Classify a raw panic payload before applying the retention policy.
    pub(crate) fn panic_text(self, payload: &(dyn Any + Send)) -> (PanicText, bool) {
        let Some(raw_message) = payload_text(payload) else {
            return (PanicText::Redacted, false);
        };
        let internal_invariant = is_internal_invariant(raw_message);
        (
            self.materialize(|| Box::<str>::from(raw_message)),
            internal_invariant,
        )
    }

    /// Apply the same retention policy to a typed pipeline error's text.
    pub(crate) fn pipeline_text(
        self,
        error: &flui_foundation::TreeError<RenderError>,
    ) -> PanicText {
        self.materialize(|| error.to_string().into_boxed_str())
    }

    /// Apply the retention policy to exact recovered-payload provenance.
    /// A non-string payload stays redacted even under `Verbatim`.
    pub(crate) fn recovered_text(self, payload_text: Option<Box<str>>) -> PanicText {
        let Some(payload_text) = payload_text else {
            return PanicText::Redacted;
        };
        self.materialize(|| payload_text)
    }

    /// Apply the retention policy to where a panic was raised: kept under
    /// `Verbatim`, whether or not the payload has text, dropped under
    /// `Redacted`, since it names the application's source files.
    pub(crate) fn panic_location(self, location: Option<&PanicLocation>) -> Option<PanicLocation> {
        match self {
            Self::Verbatim => location.cloned(),
            Self::Redacted => None,
        }
    }

    /// Convert one lower-level recovery record without formatting its
    /// diagnostic error or reconsidering its raw-payload classification.
    pub(crate) fn recovered_panic_kind(self, recovered: ViewRecoveredPanic) -> FrameFailureKind {
        let ViewRecoveredPanic {
            at,
            view_type_id,
            hook,
            payload_text,
            panic_location,
            internal_invariant,
            context,
            ..
        } = recovered;
        let mut kind = self.recovered_panic_kind_from_parts(
            at,
            view_type_id,
            hook,
            payload_text,
            internal_invariant,
            context,
        );
        if let FrameFailureKind::RecoveredPanic {
            panic_location: kept,
            ..
        } = &mut kind
        {
            *kept = self.panic_location(panic_location.as_ref());
        }
        kind
    }

    /// Pure conversion seam shared by production ownership transfer and the
    /// exhaustive hook/attribution table tests.
    pub(crate) fn recovered_panic_kind_from_parts(
        self,
        at: RecoveredAt,
        view_type_id: TypeId,
        hook: LifecycleHook,
        payload_text: Option<Box<str>>,
        internal_invariant: bool,
        context: TreeContext,
    ) -> FrameFailureKind {
        FrameFailureKind::RecoveredPanic {
            at,
            view_type_id,
            hook,
            message: self.recovered_text(payload_text),
            internal_invariant,
            panic_location: None,
            context,
        }
    }

    /// Convert the paint panics one take of the pipeline holds, oldest first;
    /// the count past the take's bound rides on the last (ADR-0478 §5).
    pub(crate) fn paint_panic_kinds(
        self,
        taken: flui_rendering::pipeline::TakenPaintPanics,
    ) -> impl Iterator<Item = FrameFailureKind> {
        let flui_rendering::pipeline::TakenPaintPanics {
            panics, unreported, ..
        } = taken;
        let last = panics.len().saturating_sub(1);
        panics.into_iter().enumerate().map(move |(index, panic)| {
            let flui_rendering::pipeline::PaintPanic {
                render_id,
                render_object,
                site,
                payload_text,
                internal_invariant,
                panic_location,
                context,
                ..
            } = panic;
            FrameFailureKind::PaintPanic {
                render_object,
                render_id,
                site,
                message: self.recovered_text(payload_text),
                internal_invariant,
                panic_location: self.panic_location(panic_location.as_ref()),
                context,
                unreported: if index == last { unreported } else { 0 },
            }
        })
    }

    /// Apply the retention policy to a recovered panic's tree context, as
    /// [`Self::pipeline_text`] does to the context inside a pipeline error.
    pub(crate) fn context_text(self, context: &TreeContext) -> PanicText {
        self.materialize(|| context.to_string().into_boxed_str())
    }
}

/// Whether a failure discarded the presentation frame or was recovered
/// inside it.
///
/// # Examples
///
/// ```
/// use flui_runtime::frame_failure::FailureDisposition;
///
/// fn outcome(disposition: FailureDisposition) -> &'static str {
///     match disposition {
///         FailureDisposition::FrameDropped => "dropped",
///         FailureDisposition::Contained => "contained",
///         _ => "future disposition",
///     }
/// }
///
/// assert_eq!(outcome(FailureDisposition::Contained), "contained");
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum FailureDisposition {
    /// The presentation produced no frame. Transient failures retry, backing
    /// off up to [`FAILURE_RETRY_CAP`]; rejected text input waits for a layout
    /// invalidation.
    FrameDropped,
    /// A narrower lifecycle boundary recovered and the frame may continue.
    Contained,
}

/// The longest a presentation waits before it tries a dropped frame again
/// (ADR-0258 §6).
///
/// After the `k`-th consecutive [`FailureDisposition::FrameDropped`] report a
/// presentation tries again `T · 2^min(k − 1, 10)` later, where `T` is its
/// display's refresh period, and never later than this: a frame that keeps
/// failing is tried about once a second, and never given up on. A key press or
/// a pointer button press in the window tries at once, once per interval;
/// pointer motion, a signal write, a running animation and the frame's own
/// invalidations wait for the interval.
pub const FAILURE_RETRY_CAP: std::time::Duration = std::time::Duration::from_secs(1);

/// The doubling exponent's ceiling (ADR-0258 §6): past it the wait stays at
/// `T · 1024`, past [`FAILURE_RETRY_CAP`] on any display slower than 1024 Hz.
const FAILURE_RETRY_MAX_DOUBLINGS: u32 = 10;

/// How long a presentation on a display of `period` waits after its
/// `streak`-th consecutive dropped frame: the schedule every surface that shows
/// nothing backs off on ([`flui_platform::Backoff`]), from one period up to
/// [`FAILURE_RETRY_CAP`].
pub(crate) fn failure_retry_delay(period: std::time::Duration, streak: u32) -> std::time::Duration {
    flui_platform::Backoff::new(period, FAILURE_RETRY_CAP)
        .delay(streak.saturating_sub(1).min(FAILURE_RETRY_MAX_DOUBLINGS))
}

/// The last frame segment entered for one presentation.
///
/// A presentation stores this value before it runs the corresponding work.
/// If that work unwinds, the value therefore identifies the segment that
/// failed instead of being restored to an earlier phase. The next attempted
/// frame starts again at [`Self::Build`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum SegmentPhase {
    /// Widget-tree build work, including frame-entry bookkeeping.
    Build,
    /// Inactive-element finalization immediately after the build drain.
    Finalize,
    /// Layout, paint and semantics pipeline orchestration.
    Pipeline,
    /// Post-pipeline link extraction and lazy-child service work.
    Tail,
    /// Performance-overlay attachment and scene construction.
    Scene,
}

/// The owner operation in which a presentation's sampling failure originated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum SamplingStage {
    /// Selecting or reconciling the presentation's required frame premises.
    Preparation,
    /// Computing and delivering controller samples at the selected motion tick.
    Animation,
    /// Resolving an input deadline and delivering its committed transition.
    GestureDeadline,
    /// Observing deadline sources before publishing the host scheduling snapshot.
    DeadlineDiscovery,
    /// Expiring frame-queued haptics and delivering their outcomes to the
    /// observer (ADR-0210 §4).
    HapticDelivery,
}

/// The postcondition proved at the failing callout, independently of its text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum SamplingFailureOrigin {
    /// A required proposal failed before its valid state commit.
    Computation,
    /// Valid state and delivery debt were committed before the callback failed.
    Delivery,
    /// The operation establishes no reliable postcondition for its partial work.
    Unknown,
}

impl SamplingFailureOrigin {
    pub(crate) fn from_class(class: flui_foundation::panic::FailureClass) -> Self {
        match class {
            flui_foundation::panic::FailureClass::Computation => Self::Computation,
            flui_foundation::panic::FailureClass::Delivery => Self::Delivery,
            flui_foundation::panic::FailureClass::Unknown => Self::Unknown,
        }
    }
}

/// Provenance of one actual sampling failure, recorded before recovery callouts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct SamplingFailure {
    /// The affected owner operation.
    pub stage: SamplingStage,
    /// The operation's proved computation or delivery postcondition.
    pub origin: SamplingFailureOrigin,
}

/// What happened during one presentation's frame attempt.
///
/// Terminal structured pipeline errors (caller validation, recoverable
/// subtree, backend) keep their typed [`RenderError`] shape. Unstructured
/// panics that escape every inner recovery layer surface as
/// [`Self::SegmentPanic`]. Lifecycle panics recovered by a narrower boundary
/// surface as [`Self::RecoveredPanic`] while the surrounding attempt may
/// continue. Sampling and scheduling observations use [`Self::SamplingPanic`]
/// to preserve both the first cause and independent publication eligibility.
#[derive(Debug)]
#[non_exhaustive]
pub enum FrameFailureKind {
    /// A presentation-owned sampling or scheduling-observation operation failed.
    ///
    /// The first cause remains authoritative even when a later computation or
    /// unknown failure makes this cohort unsuitable for a new frame. A failure
    /// without an admitted frame attempt is a contained operation report and
    /// does not invent a dropped-frame streak.
    #[non_exhaustive]
    SamplingPanic {
        /// Provenance of the first captured panic, whose text is retained below.
        first: SamplingFailure,
        /// The first computation or unknown failure that restricts publication.
        /// This can describe a later callout than `first`.
        blocking: Option<SamplingFailure>,
        /// Whether the operation rejected or continued an admitted frame attempt.
        admitted_attempt: bool,
        /// The original panic text after applying the selected detail policy.
        message: PanicText,
        /// Whether the raw first payload asserts the framework `BUG:` convention.
        /// This is diagnostic metadata and does not select a recovery policy.
        internal_invariant: bool,
        /// Where the panic was raised, kept under [`FrameFailureDetail::Verbatim`]
        /// and dropped under [`FrameFailureDetail::Redacted`]; `None` too where
        /// the catch could not tell, and in every build without
        /// `debug_assertions` (ADR-0537).
        panic_location: Option<PanicLocation>,
    },
    /// A panic escaped the presentation's complete
    /// Build/Finalize/Pipeline/Tail/Scene segment and was caught at the
    /// UI runtime's frame-transaction boundary — the last-resort seam, reached
    /// only when every narrower containment layer (build-phase `ErrorView`
    /// substitution, the pipeline's containment of a render object's layout
    /// and paint panics) did not
    /// apply, such as framework bookkeeping outside bounded child windows or
    /// scene construction.
    #[non_exhaustive]
    SegmentPanic {
        /// The panic payload text allowed by the configured
        /// [`FrameFailureDetail`] policy.
        ///
        /// [`PanicText::Redacted`] retains no raw payload. A registered
        /// handler receives this same policy-filtered value; selecting
        /// [`FrameFailureDetail::Verbatim`] is the explicit opt-in to retain
        /// and deliver string payloads.
        message: PanicText,
        /// The last frame segment entered before the panic escaped.
        phase: SegmentPhase,
        /// Whether the payload carries the `BUG:` prefix of
        /// `docs/PANIC-POLICY.md`'s invariant convention — a framework
        /// invariant violation rather than an application-code failure.
        /// Reported loudly (error-level tracing names it explicitly) but
        /// still contained: the process survives so sibling
        /// presentations keep their frames.
        internal_invariant: bool,
        /// Where the panic was raised, kept under [`FrameFailureDetail::Verbatim`]
        /// and dropped under [`FrameFailureDetail::Redacted`]; `None` too where
        /// the catch could not tell, and in every build without
        /// `debug_assertions` (ADR-0537).
        panic_location: Option<PanicLocation>,
    },
    /// The build/layout/paint pipeline itself refused the frame with a
    /// structured error. The frame was dropped before submission; the
    /// failed node's dirty state is retained by the pipeline for the
    /// armed retry.
    Pipeline {
        /// The pipeline's own typed error with the path to the node it names, when it names one
        /// ([`TreeContext`]). The UI runtime applies
        /// [`FrameFailureDetail`] only when formatting this error for
        /// `tracing`; a registered handler retains the typed value. Its
        /// fields and `Debug` output may contain sensitive text, so handler
        /// authors own that exposure.
        error: flui_foundation::TreeError<RenderError>,
    },
    /// A lifecycle-hook panic recovered at a narrower per-child boundary.
    #[non_exhaustive]
    RecoveredPanic {
        /// Where the panic was attributed and recovery took place.
        ///
        /// A substitution outcome is present only when the specific
        /// [`RecoveredAt`] variant records one.
        at: RecoveredAt,
        /// `TypeId` of the view associated with the failed hook.
        view_type_id: TypeId,
        /// The lifecycle hook that panicked.
        hook: LifecycleHook,
        /// The recovered string payload after applying the UI runtime policy.
        /// A non-string payload is [`PanicText::Redacted`] under every policy;
        /// the lower-level synthesized diagnostic fallback is not forwarded.
        message: PanicText,
        /// Classification computed from the raw payload at the recovery seam.
        internal_invariant: bool,
        /// Where the panic was raised, kept under [`FrameFailureDetail::Verbatim`]
        /// and dropped under [`FrameFailureDetail::Redacted`]; `None` too where
        /// the catch could not tell, and in every build without
        /// `debug_assertions` (ADR-0537).
        panic_location: Option<PanicLocation>,
        /// Where in the element tree the panic happened: the panicked view
        /// and its ancestors by kind, outermost last, and where the panicked
        /// view was created. Empty when the element and its parent were both
        /// gone by the drain and the seam could not read the path itself.
        /// Like [`Self::Pipeline`]'s error, the typed value is retained under
        /// every [`FrameFailureDetail`]; only its `tracing` text follows it.
        context: TreeContext,
    },
    /// A render object's paint panicked; the frame was presented with its box
    /// filled and without its subtree (ADR-0478). One report per streak: a
    /// paint that panics again before it succeeds reports nothing.
    #[non_exhaustive]
    PaintPanic {
        /// `Inspect::kind` of the render object.
        render_object: &'static str,
        /// The render object, as its pipeline names it.
        render_id: flui_foundation::RenderId,
        /// Where in the paint pass the panic happened.
        site: PaintPanicSite,
        /// The payload's text after applying the UI runtime policy. A
        /// non-string payload is [`PanicText::Redacted`] under every policy.
        message: PanicText,
        /// Classification computed from the raw payload at the catch.
        internal_invariant: bool,
        /// Where the panic was raised, kept under [`FrameFailureDetail::Verbatim`]
        /// and dropped under [`FrameFailureDetail::Redacted`]; `None` too where
        /// the catch could not tell, and in every build without
        /// `debug_assertions` (ADR-0537).
        panic_location: Option<PanicLocation>,
        /// The render object and its ancestors by kind, outermost last. Like
        /// [`Self::RecoveredPanic`]'s context, the typed value is retained
        /// under every [`FrameFailureDetail`]; only its `tracing` text follows
        /// it.
        context: TreeContext,
        /// Paint panics of the same take past its bound
        /// ([`flui_rendering::pipeline::PAINT_PANIC_REPORT_BOUND`]), kept by
        /// count only; nonzero only on the take's last report.
        unreported: u32,
    },
    /// The presentation's frame reached the raster backend and could not be
    /// shown because the GPU device is lost. The frame is retried after the
    /// same backoff as any dropped frame, while the renderer's owner rebuilds
    /// the device on its own schedule; `recovery` says how far that rebuild is.
    #[non_exhaustive]
    DeviceLost {
        /// Where the device rebuild stands when this frame was dropped.
        recovery: DeviceRecovery,
    },
    /// The GPU refused the work of the presentation's frame: an allocation
    /// out of memory, a call that failed validation, an internal error
    /// (ADR-0460). The frame was not shown. The raster side resets what it
    /// holds; the first refused frame of a run is retried at once, the second
    /// after the dropped-frame backoff, and the third ends in a device rebuild,
    /// each step reported by this kind beside the verdict's own report. A run
    /// that two rebuilds did not end fails each frame after the backoff. The
    /// report counts its frame into `consecutive_failures` once, with the
    /// verdict's report where the verdict has one.
    #[non_exhaustive]
    GpuFault {
        /// What the GPU refused, the first error of the frame's work.
        fault: flui_foundation::GpuFault,
    },
    /// An application callback run on the UI runtime's owner turn panicked
    /// outside any frame: an input or gesture handler, a post-frame
    /// callback, a lifecycle observer, a command. The panic was contained at
    /// that callback's own boundary; the UI runtime keeps running and its next
    /// frame builds.
    #[non_exhaustive]
    CallbackPanic {
        /// The panic payload text allowed by the configured
        /// [`FrameFailureDetail`] policy.
        message: PanicText,
        /// Whether the payload carries the `BUG:` prefix of
        /// `docs/PANIC-POLICY.md`'s invariant convention.
        internal_invariant: bool,
        /// Where the panic was raised, kept under [`FrameFailureDetail::Verbatim`]
        /// and dropped under [`FrameFailureDetail::Redacted`]; `None` too where
        /// the catch could not tell, and in every build without
        /// `debug_assertions` (ADR-0537).
        panic_location: Option<PanicLocation>,
    },
    /// The destructor of a removed view or render object panicked when its memory was freed,
    /// after the frame that removed it (ADR-0541 §4). It fails no frame, and the rest of what
    /// was removed is destroyed. A turn reports the first in each window and logs the others.
    #[non_exhaustive]
    DestructorPanic {
        /// The type of the view, or the kind of the render object, that was destroyed: a name
        /// of the program, told under every [`FrameFailureDetail`] policy.
        destroyed: &'static str,
        /// The panic payload text allowed by the configured
        /// [`FrameFailureDetail`] policy.
        message: PanicText,
        /// Whether the payload carries the `BUG:` prefix of
        /// `docs/PANIC-POLICY.md`'s invariant convention.
        internal_invariant: bool,
        /// Where the panic was raised, as in a [`CallbackPanic`](Self::CallbackPanic).
        panic_location: Option<PanicLocation>,
    },
}

/// How far the rebuild of a lost GPU device stands, as a
/// [`FrameFailureKind::DeviceLost`] report carries it (ADR-0267).
///
/// The renderer's owner rebuilds the device on a backoff that grows to about
/// a second, and gives up after a bounded run of failed rebuilds at that
/// ceiling. A presentation whose rebuild was given up attempts no more frames
/// until another device came. The host tries for one by itself, less and less
/// often and then no more, and at once when the user acts (ADR-0602); an
/// application can ask with `flui_app::AppHandle::retry_render_device`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum DeviceRecovery {
    /// No rebuild has failed yet: the device was just lost, or its rebuild
    /// waits for its first attempt.
    #[default]
    Pending,
    /// The last `attempts` rebuilds failed in a row; another one is scheduled.
    Failed {
        /// Consecutive failed rebuilds.
        attempts: u32,
    },
    /// The rebuild was given up after `attempts` consecutive failures: the
    /// presentation attempts no frames until another device came, for which the
    /// host tries by itself (ADR-0602). Reported once, when the rebuild is given
    /// up, and again when a try the application asked for brought no device.
    Abandoned {
        /// Consecutive failed rebuilds when the rebuild was given up.
        attempts: u32,
    },
    /// The renderer stopped for good: its raster thread died or stopped
    /// answering (ADR-0305 §9). The presentation keeps building and laying
    /// out its frames, which its host answers without drawing, so input, the
    /// semantics tree and the agent still follow the application. A rebuild
    /// the application asks for changes nothing, since no second renderer is
    /// made while the first still holds its windows. Reported once, when the
    /// renderer is found dead.
    Dead,
}

impl DeviceRecovery {
    /// Whether the rebuild was given up and another device is waited for.
    #[must_use]
    pub fn is_abandoned(self) -> bool {
        matches!(self, Self::Abandoned { .. })
    }
}

impl FrameFailureKind {
    /// The only valid disposition for this kind of report.
    pub(crate) fn disposition(&self) -> FailureDisposition {
        match self {
            Self::SamplingPanic {
                blocking,
                admitted_attempt,
                ..
            } => {
                if *admitted_attempt && blocking.is_some() {
                    FailureDisposition::FrameDropped
                } else {
                    FailureDisposition::Contained
                }
            }
            Self::SegmentPanic { .. }
            | Self::Pipeline { .. }
            | Self::DeviceLost { .. }
            | Self::GpuFault { .. } => FailureDisposition::FrameDropped,
            Self::RecoveredPanic { .. }
            | Self::PaintPanic { .. }
            | Self::CallbackPanic { .. }
            | Self::DestructorPanic { .. } => FailureDisposition::Contained,
        }
    }
}

/// One addressed frame failure or contained lifecycle recovery.
///
/// Delivered to the registered [`FrameFailureHandler`] (if any) and
/// mirrored into `tracing` at error level. A [`FailureDisposition::FrameDropped`]
/// report never submits a blank or partial scene in place of the last
/// successful frame. [`FailureDisposition::Contained`] records an inner
/// recovery and does not imply that the surrounding frame was dropped.
#[derive(Debug)]
#[non_exhaustive]
pub struct FrameFailureReport {
    /// Ownership identity: which UI runtime incarnation and which presentation
    /// within it produced this frame-attempt report.
    pub address: PresentationAddress,
    /// The terminal failure or contained recovery that produced this report.
    pub kind: FrameFailureKind,
    /// Whether this report dropped the frame or describes an inner recovery.
    pub disposition: FailureDisposition,
    /// Consecutive dropped frames for this presentation: each
    /// [`FailureDisposition::FrameDropped`] report, and each submit that settles
    /// `SubmitVerdict::Failed` and is retried, without a report (ADR-0334). A
    /// frame reported twice, by its verdict and as a
    /// [`FrameFailureKind::GpuFault`], counts once, and both reports carry the
    /// same count.
    /// A [`FailureDisposition::Contained`] report exposes the
    /// current count but neither increments nor resets it. A clean attempt that
    /// paints nothing, or whose scene reaches no sink, resets the streak after
    /// its contained reports are delivered; a painted scene resets it once its
    /// verdict commits the current tree.
    /// An embedder can key its own escalation off this value.
    pub consecutive_failures: u32,
}

/// An embedder-registered callback receiving every [`FrameFailureReport`].
///
/// Register a [`FrameFailureHandlerFactory`] via
/// `flui_app::AppConfig::frame_failure_handler`; each runtime the app
/// builds for a window gets its own handler from it. Invoked synchronously on the UI thread. Sampling reports arrive after every
/// presentation has sampled and established recovery, before the build walk;
/// retained premises are reconciled again after their diagnostics. Other frame
/// reports arrive after the complete attempt and its recovery queue are drained.
/// Scheduling-observation reports outside a frame wait until the owner runtime
/// lease and storage guards have returned. A frame with multiple recovered
/// occurrences delivers one contained report for each, in recovery order.
/// Keep the callback lightweight. Frame reports still run inside their frame
/// transaction: mutations admitted through existing handles are reconciled
/// before a retained segment publishes. Outside-frame scheduling reports can
/// observe the restored owner's cached scheduling state; ordinary owner FIFO
/// admission still applies to further work.
/// Embedders that forward repeated deterministic recoveries own any desired
/// deduplication or throttling.
///
/// A failed callback, callback retirement or tracing subscriber is contained
/// independently so the report and sibling presentations still progress.
/// Callback delivery is attempted even when tracing fails. Delivery is one call
/// per report, never a retry loop, and the handler stays registered. Opaque
/// failure payloads and a callback envelope whose invocation failed are retained
/// permanently: destroying arbitrary aggregate captures after another failure
/// could abort before an unwind boundary can regain control. Ordinary successful
/// callback retirement still runs; its first destructor failure is contained.
/// If an ordinary aggregate destructor panics again while unwinding its first
/// failure, Rust aborts before the catch boundary can regain control.
#[derive(Clone)]
pub struct FrameFailureHandler(std::rc::Rc<dyn Fn(&FrameFailureReport)>);

impl FrameFailureHandler {
    /// Wrap a callback as a registerable handler. The handler is owner-local:
    /// it is called only on its runtime's owner thread, so it needs no
    /// `Send + Sync`. An application registers handlers through a
    /// [`FrameFailureHandlerFactory`].
    pub fn new(handler: impl Fn(&FrameFailureReport) + 'static) -> Self {
        Self(std::rc::Rc::new(handler))
    }

    /// Deliver one report to the wrapped callback.
    pub(crate) fn call(&self, report: &FrameFailureReport) {
        (self.0)(report);
    }
}

impl std::fmt::Debug for FrameFailureHandler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The wrapped closure is opaque; identity is all Debug can say.
        f.debug_tuple("FrameFailureHandler").finish()
    }
}

/// What a [`FrameFailureHandlerFactory`] calls once per runtime.
type MakeFrameFailureHandler = dyn Fn() -> FrameFailureHandler + Send + Sync;

/// Makes one [`FrameFailureHandler`] per runtime: the embedder's typed
/// frame-failure callback, which `flui-app` installs on every runtime it
/// builds for a window. A handler lives on its runtime's owner thread (`Rc`),
/// so the factory, not the handler, crosses threads. The factory is shared
/// (`Arc`) by every clone of the configuration that carries it, so it is
/// `Sync` as well as `Send`.
///
/// Each runtime gets its own handler. State the handler captures by value is
/// per window: a counter or escalation policy that must see every window's
/// failures together has to be shared by the factory itself (an
/// `Arc<Mutex<..>>` or an atomic each handler clones). A report's
/// [`FrameFailureReport::consecutive_failures`] is already per presentation.
///
/// A panic out of `make` unwinds into the window installation that called
/// it, as a panic out of an input-tap factory does; on desktop that
/// installation fails with `AppWindowError::InstallerPanicked`.
#[derive(Clone)]
pub struct FrameFailureHandlerFactory(std::sync::Arc<MakeFrameFailureHandler>);

impl FrameFailureHandlerFactory {
    /// A factory calling `make` once for each runtime it is installed on.
    pub fn new(make: impl Fn() -> FrameFailureHandler + Send + Sync + 'static) -> Self {
        Self(std::sync::Arc::new(make))
    }

    /// A factory whose handlers hand each report to `watch`, then to the handler this one makes:
    /// how a test hears every runtime of an application beside the application's own handler.
    #[must_use]
    pub fn heard_by(
        self,
        watch: impl Fn(&FrameFailureReport) + Clone + Send + Sync + 'static,
    ) -> Self {
        Self::new(move || {
            let (watch, handler) = (watch.clone(), (self.0)());
            FrameFailureHandler::new(move |report| {
                watch(report);
                handler.call(report);
            })
        })
    }

    /// Register a fresh handler on `runtime` in place of the one it had.
    pub fn install_on(&self, runtime: &crate::ui_runtime::UiRuntime) {
        runtime.set_frame_failure_handler(Some((self.0)()));
    }

    /// Register a fresh handler on `runtime` that hands each report to
    /// `watch`, then to the handler this factory makes: how a host reads a
    /// runtime's reports beside the embedder's handler.
    pub fn install_beside(
        &self,
        runtime: &crate::ui_runtime::UiRuntime,
        watch: impl Fn(&FrameFailureReport) + 'static,
    ) {
        let handler = (self.0)();
        runtime.set_frame_failure_handler(Some(FrameFailureHandler::new(move |report| {
            watch(report);
            handler.call(report);
        })));
    }
}

impl std::fmt::Debug for FrameFailureHandlerFactory {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("FrameFailureHandlerFactory").finish()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::{FrameFailureDetail, PanicText};

    #[test]
    fn redacted_policy_never_evaluates_the_text_materializer() {
        let calls = AtomicUsize::new(0);
        let text = FrameFailureDetail::Redacted.materialize(|| {
            calls.fetch_add(1, Ordering::Relaxed);
            Box::<str>::from("must not be retained")
        });

        assert_eq!(text, PanicText::Redacted);
        assert_eq!(calls.load(Ordering::Relaxed), 0);
    }
}
