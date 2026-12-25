//! What an application sets up and hands to the runtime: its configuration, the work it runs off
//! the frame, how its windows close, and what it does when a frame fails.
//!
//! An application starts from [`crate::run_app`] or an [`crate::Application`] built and run from a
//! `#[flui::main]` function. The bindings, the root render view and the
//! embedder are the runtime's composition roots and are not part of this module: a widget
//! reaches the presentation through [`crate::view::BuildContext`] and its lifecycle hooks.

pub use flui_app::DevReload;
pub use flui_app::{
    AdapterKind, AppConfig, AppId, AppIdError, AppIdentity, BackendFailure, BackendRefusal,
    DebugOverlays, DeviceReport, DiagnosticsProfile, EXIT_CODE_HUNG, FontRegistrationError,
    FrameLatency, GpuBackend, LimitReduction, MAX_REGISTERED_PROGRAMS, PointerResampling,
    PresentGrant, PresentedMode, ProgramDraws, ProgramUse, SwapMode, UnsupportedSystem,
    register_font,
};

// A window's icon out of an image or an `.ico` file (`AppConfig::icon`).
#[cfg(feature = "images")]
pub use flui_app::{WindowIconDecodeError, decode_window_icon};

/// The entry macro's seam: `#[flui::main]` expands to calls into it.
#[doc(hidden)]
pub use flui_app::__entry;

// Work off the frame: compute and I/O pools, and on native targets services and tasks.
#[cfg(not(target_arch = "wasm32"))]
pub use flui_app::{
    CancellationSignal, JoinTimeout, LifecycleWatch, PublishError, ServiceContext,
    ServiceDefinition, ServiceEvents, ServiceFuture, ServiceLifetime, ServicePublisher,
    ServiceStartError, TaskContext, TaskHandle, TaskOutcome, TaskSpawner, WorkerGeneration,
    WorkerHandle, service_events,
};
pub use flui_app::{
    ComputeJob, DeterministicExecutors, HostComputePool, HostExecutors, HostIoPool, IoFuture,
    SpawnError,
};

// A frame that fails, and the hooks around the application's lifecycle.
pub use flui_app::{
    DeviceRecovery, FailureDisposition, FrameFailureDetail, FrameFailureHandler,
    FrameFailureHandlerFactory, FrameFailureKind, FrameFailureReport, LifecycleHook,
    PaintPanicSite, PanicText, RecoveredAt, SamplingFailure, SamplingFailureOrigin, SamplingStage,
    SegmentPhase,
};

// Closing windows and ending the application.
#[cfg(not(target_os = "ios"))]
pub use flui_app::ExitPolicy;
#[cfg(not(target_os = "ios"))]
pub use flui_app::{
    CloseReason, CloseRequest, CloseRequestError, CloseRequestHandler, CloseResponse,
    PresentationCloseError, request_presentation_close, window_handle,
};

// The main window's handle and its requests while the application runs. A window beyond the
// first is opened through `flui::view::Windows` (ADR-0446).
#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
pub use flui_app::{
    AppControlError, AppHandle, AppWindowError, FragmentProgramError, WindowRequest,
};

// The input tap a development build installs through `AppConfig::input_tap`, and the rows it
// receives.
pub use flui_app::{
    DecisionRow, HostInput, InputOutcome, InputRecord, InputRow, InputTap, InputTapFactory,
    PreferencesRow, RecordingStart, RecordingWindow, ShownFrame, WindowObservation,
};
