//! Error types for FLUI's wgpu rendering engine.
//!
//! GPU errors retain wgpu types and diagnostics across its platform backends.
//! What a frame that failed with one becomes (retried, failed, stale, a lost
//! device) is decided in one place, the raster executor's `verdict::status_of`,
//! which names every variant of [`Error`] (ADR-0460 §2).
//!
//! # GPU errors raised by a frame's work
//!
//! wgpu answers an allocation, an encoding or a submission it refuses (out of
//! memory, a validation error, an internal error) through the device's
//! uncaptured-error handler, not a `Result`. The device's domain installs that
//! handler and keeps the first such error raised on a frame's thread while the
//! frame's window is open (`device::frame_errors`); the frame then neither
//! commits nor presents and returns [`Error::Gpu`]. An error raised with no
//! window open, or on another thread, is logged. The engine reads no files, so
//! it has no I/O variant; GPU-side init failures use [`Error::SurfaceCreation`]
//! / [`Error::DeviceCreation`] / [`Error::AdapterRequest`].

mod contained;

pub(crate) use contained::log_contained;

use std::error::Error as StdError;
use std::fmt;

/// A GPU backend the renderer can draw with.
///
/// FLUI's own name for it, so the renderer's public surface does not carry
/// wgpu's (ADR-0089). [`Error::NoSupportedGpu`] says why each one the renderer
/// tried failed, and a [`DeviceReport`](crate::device::DeviceReport) names the
/// one it chose.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum GpuBackend {
    /// Vulkan: Linux and Android's preferred backend.
    Vulkan,
    /// Metal: macOS and iOS.
    Metal,
    /// Direct3D 12 on a hardware adapter: Windows' preferred backend.
    Dx12,
    /// Direct3D 12 on WARP, Windows' software rasterizer, for a machine
    /// without a WDDM 2 driver.
    Dx12Warp,
    /// OpenGL ES 3.0: the fallback on Linux and Android.
    Gl,
    /// WebGPU: the web's preferred backend.
    WebGpu,
    /// WebGL2: the fallback on the web.
    WebGl2,
}

impl fmt::Display for GpuBackend {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Vulkan => "Vulkan",
            Self::Metal => "Metal",
            Self::Dx12 => "Direct3D 12",
            Self::Dx12Warp => "Direct3D 12 (WARP)",
            Self::Gl => "OpenGL ES",
            Self::WebGpu => "WebGPU",
            Self::WebGl2 => "WebGL2",
        })
    }
}

/// The step at which a backend the renderer tried refused it a device.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum BackendRefusal {
    /// The backend offered no adapter, or none that presents to the first
    /// window.
    NoAdapter,
    /// The backend could not make a surface for the first window.
    SurfaceUnsupported,
    /// The adapter refused the device the renderer asked for.
    DeviceRefused,
}

impl fmt::Display for BackendRefusal {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::NoAdapter => "no adapter",
            Self::SurfaceUnsupported => "no surface for the window",
            Self::DeviceRefused => "device refused",
        })
    }
}

/// Why one backend the renderer tried gave it no device.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct BackendFailure {
    /// The backend tried.
    pub backend: GpuBackend,
    /// The step that failed.
    pub reason: BackendRefusal,
    /// What wgpu or the driver said when it failed, for a log: its wording
    /// is wgpu's and changes between its releases, so a host decides on
    /// [`reason`](Self::reason).
    pub detail: String,
}

impl fmt::Display for BackendFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{}: {} ({})",
            self.backend, self.reason, self.detail
        )
    }
}

/// One device limit the adapter offers less of than the engine asks for:
/// the device gets the adapter's value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct LimitReduction {
    /// The limit, by the name of its `wgpu::Limits` field.
    pub limit: &'static str,
    /// What the engine asks for.
    pub wanted: u64,
    /// What the adapter offers, and the device gets: lower than
    /// [`wanted`](Self::wanted) for a maximum, higher for an alignment.
    pub granted: u64,
}

impl fmt::Display for LimitReduction {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{} {} (wanted {})",
            self.limit, self.granted, self.wanted
        )
    }
}

/// Why no device replaced a lost one ([`Error::DeviceRequestRefused`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum DeviceRequestRefusal {
    /// The backend replaces a lost device instead of requesting one on this
    /// thread: the web, where nothing may block the owner thread.
    #[error("this backend replaces a lost device instead of requesting one")]
    NotOnThisBackend,
    /// Every request ticket was spent, so no answer could be told from an
    /// earlier one and no request starts.
    #[error("every device request ticket is spent")]
    TicketsExhausted,
    /// The driver did not answer the request before its deadline; its worker
    /// is left to end on its own.
    #[error("the driver did not answer the device request in time")]
    Overdue,
    /// An answer was asked for under a ticket no request in flight carries.
    #[error("no device request is waiting under this ticket")]
    NoRequestWaiting,
    /// The device is the application's ([`HostDevice`](crate::device::HostDevice)): it makes the next one
    /// and hands it over.
    #[error("the device is the application's to replace")]
    HostDevice,
}

/// Geometry rejected before recording or GPU packing.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum GeometryError {
    /// A geometry input or accumulated result is not finite.
    #[error("non-finite geometry: {context}")]
    NonFinite {
        /// The failed operation.
        context: &'static str,
    },
    /// A transform with a depth term or a perspective row reached affine
    /// validation. The painter flattens such a matrix to its plane or lowers it
    /// through a projective group before it is installed (ADR-0437), so this is
    /// the refusal of a path that skipped that step.
    #[error("only two-dimensional affine transforms are supported")]
    UnsupportedTransform,
    /// An invertible transform could not produce a finite inverse.
    #[error("geometry inverse cannot be represented")]
    NonFiniteInverse,
    /// Rectangle edges are reversed or their difference overflows.
    #[error("invalid clip rectangle extent")]
    InvalidExtent,
    /// Corner and filter radii must be finite and nonnegative.
    #[error("invalid radius")]
    InvalidRadius,
    /// A path exceeds its input command allowance.
    #[error("clip path has {requested} commands, limit {limit}")]
    PathCommandLimit {
        /// Input command count.
        requested: usize,
        /// Admitted command count.
        limit: usize,
    },
    /// Finite geometry cannot be represented by the GPU payload.
    #[error("geometry cannot be packed: {context}")]
    Unrepresentable {
        /// The failed payload.
        context: &'static str,
    },
    /// A vertex mesh names a vertex it does not have.
    #[error("vertex index {index} is past the mesh's {vertex_count} vertices")]
    VertexIndexOutOfRange {
        /// The first index past the end.
        index: u32,
        /// The mesh's vertex count.
        vertex_count: usize,
    },
}

/// Typed failures of trusted external registration and draw validation.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ExternalTextureError {
    /// The logical ID is not registered.
    #[error("external texture {id} is not registered")]
    Unknown {
        /// Logical texture ID.
        id: u64,
    },
    /// Register cannot implicitly replace a live allocation.
    #[error("external texture {id} is already registered")]
    Duplicate {
        /// Logical texture ID.
        id: u64,
    },
    /// Only two-dimensional textures are supported.
    #[error("external texture dimension {actual:?} is unsupported")]
    InvalidDimension {
        /// Actual texture dimension.
        actual: wgpu::TextureDimension,
    },
    /// Array/cube allocations are unsupported.
    #[error("external texture has {actual} layers; one required")]
    InvalidLayers {
        /// Actual layer count.
        actual: u32,
    },
    /// Multisampled sampling is unsupported.
    #[error("external texture has {actual} samples; one required")]
    InvalidSamples {
        /// Actual sample count.
        actual: u32,
    },
    /// The allocation must be sampleable.
    #[error("external texture lacks TEXTURE_BINDING usage")]
    MissingBindingUsage,
    /// Encoded-SDR RGBA8/BGRA8 unorm views, and R8 luma for two-plane Y'CbCr.
    #[error("external texture format {format:?} is unsupported")]
    UnsupportedFormat {
        /// Actual format, without reinterpretation.
        format: wgpu::TextureFormat,
    },
    /// A two-plane format needs a chroma plane of half the luma plane's size
    /// in each direction, rounded up, and a one-plane format takes none.
    #[error("external texture chroma plane is {actual:?}; the format needs {expected:?}")]
    InvalidChromaPlane {
        /// The size the format's chroma plane has, `None` for one plane.
        expected: Option<(u32, u32)>,
        /// The size of the chroma plane given, `None` for none.
        actual: Option<(u32, u32)>,
    },
    /// A CPU frame holds decoded pixels: a frame that holds `KTX 2.0` blocks
    /// is refused, as one of the wrong size is. Its pixels' format is checked
    /// apart ([`Self::UnsupportedFormat`] for `Rgba16Float`).
    #[error("external texture frame holds KTX2 blocks, not pixels")]
    Ktx2Frame,
    /// Dimensions exceed the receiving device's supported extent.
    #[error("external texture size {width}x{height} is invalid")]
    InvalidSize {
        /// Actual width in device pixels.
        width: u32,
        /// Actual height in device pixels.
        height: u32,
    },
    /// Update must preserve allocation interpretation and extent.
    #[error(
        "external replacement {actual_size:?}/{actual_format:?} differs from {expected_size:?}/{expected_format:?}"
    )]
    IncompatibleReplacement {
        /// Previously admitted extent.
        expected_size: (u32, u32),
        /// Replacement extent.
        actual_size: (u32, u32),
        /// Previously admitted format.
        expected_format: wgpu::TextureFormat,
        /// Replacement format.
        actual_format: wgpu::TextureFormat,
    },
    /// Registry generation arithmetic cannot wrap.
    #[error("external allocation generation exhausted")]
    GenerationExhausted,
    /// Draw opacity must be finite and within zero to one.
    #[error("external texture opacity is invalid")]
    InvalidOpacity,
    /// Destination geometry must be finite and have positive extent.
    #[error("external texture destination is invalid")]
    InvalidDestination,
    /// Crop geometry must be finite, positive and inside the allocation.
    #[error("external texture source rectangle is invalid")]
    InvalidSourceRect,
    /// The captured engine lease belongs to another expected device owner.
    #[error("external texture lease belongs to another device domain")]
    ForeignOwner,
}

/// Rendering errors that can occur in any backend
///
/// This enum is `#[non_exhaustive]` to allow adding new variants
/// in future versions without breaking existing code.
///
/// # Example
///
/// ```rust,no_run
/// use flui_engine::Error;
///
/// fn render_frame() -> flui_engine::Result<()> {
///     // ... rendering code ...
///     Err(Error::SurfaceLost)
/// }
///
/// match render_frame() {
///     Ok(()) => println!("Frame rendered"),
///     Err(Error::SurfaceLost) => {
///         println!("Surface lost, will recover on next frame");
///     }
///     Err(e) => eprintln!("Render error: {}", e),
/// }
/// ```
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// The mask shader has no admitted shader lowering.
    #[error("unsupported shader mask shader")]
    UnsupportedMaskShader,
    /// The backend does not implement this operation (for example, a GPU-free
    /// stand-in backend asked to draw debug overlays, ADR-0459 §4).
    #[error("unsupported backend operation: {feature}")]
    Unsupported {
        /// Name of the unsupported feature or operation.
        feature: &'static str,
    },
    /// A custom `FragmentProgram` failed `naga` WGSL parsing or validation.
    #[error("invalid fragment shader `{label}`: {reason}")]
    InvalidFragmentShader {
        /// Program diagnostic label.
        label: String,
        /// `naga` parse or validation diagnostic.
        reason: String,
    },
    /// A context already keeps as many registered fragment programs as it
    /// holds; unregister one first (ADR-0456 §1).
    #[error("a context keeps at most {limit} registered fragment programs")]
    RegisteredProgramLimit {
        /// [`crate::MAX_REGISTERED_PROGRAMS`].
        limit: usize,
    },
    /// The backdrop operation cannot be represented by this device effect path.
    #[error("unsupported backdrop filter: {reason}")]
    UnsupportedBackdropFilter {
        /// Why the recorded filter cannot be represented.
        reason: &'static str,
    },
    /// The image filter of a layer has no lowering on this device effect path.
    #[error("unsupported image filter: {reason}")]
    UnsupportedImageFilter {
        /// Why the filter cannot be drawn.
        reason: &'static str,
    },
    /// A direct draw cannot separate paint alpha from soft clip coverage on this device.
    #[error(
        "direct {mode:?} drawing under antialiased coverage requires dual-source blending or a supported sampleable destination"
    )]
    UnsupportedCoverageBlend {
        /// Destination-sensitive blend mode whose coverage cannot be represented.
        mode: flui_painting::paint::BlendMode,
    },
    /// Coverage-correct compositing requires a sampleable destination.
    #[error("compositing requires a sampleable destination target")]
    CompositeBackdropUnavailable,
    /// A supplied render target violates the required attachment contract.
    #[error("invalid render target: {reason}")]
    InvalidRenderTarget {
        /// The violated attachment requirement.
        reason: &'static str,
    },
    /// Geometry violated the admitted rendering contract.
    #[error(transparent)]
    InvalidGeometry(#[from] GeometryError),
    /// External registration or drawing violated its explicit contract.
    #[error(transparent)]
    ExternalTexture(#[from] ExternalTextureError),
    /// Preparing a frame would exceed an explicit resource or device limit.
    #[error("prepared {resource} exceeds limit: requested {requested}, limit {limit}")]
    PreparedResourceLimit {
        /// The resource whose admission failed.
        resource: &'static str,
        /// Required amount, including resources already charged where applicable.
        requested: usize,
        /// Maximum admitted amount.
        limit: usize,
    },
    /// A fallible prepared metadata allocation was rejected by the allocator.
    #[error("prepared {resource} allocation failed: {source}")]
    PreparedResourceAllocation {
        /// The owner whose metadata could not grow.
        resource: &'static str,
        /// The allocator/capacity error.
        #[source]
        source: std::collections::TryReserveError,
    },
    /// A resource size cannot be represented without arithmetic overflow.
    #[error("prepared resource size overflow")]
    PreparedResourceOverflow,
    /// A prepared submission or reservation belongs to a different device owner.
    #[error("prepared submission belongs to another device domain")]
    DeviceDomainMismatch,
    /// No device replaced a lost one (ADR-0305 §8): the request did not
    /// start, or its answer did not come.
    #[error("no GPU device could be requested: {cause}")]
    DeviceRequestRefused {
        /// Why the request did not start or did not finish.
        cause: DeviceRequestRefusal,
    },
    /// The device an application lent has less of these limits than the engine
    /// draws with ([`HostDevice`](crate::device::HostDevice) names them all).
    #[error("the application's GPU device lacks what the engine draws with: {}", missing.iter().map(ToString::to_string).collect::<Vec<_>>().join(", "))]
    HostDeviceLimits {
        /// Each limit the device has less of, with what the engine needs.
        missing: Vec<LimitReduction>,
    },
    /// The caller tried to open another frame before finishing the active one.
    #[error("a frame is already active on this device domain")]
    FrameAlreadyActive,
    /// Partial rendering needs a valid committed image; retry with a full frame.
    #[error("partial frame has no compatible committed retained source")]
    MissingRetainedSource,
    /// Outstanding submissions must complete before another may be admitted.
    #[error("GPU submission capacity exhausted")]
    GpuBackpressure,
    /// A readback asked to wait on a backend that cannot block, as on WebGPU,
    /// where the browser drives the device's progress: the readback cannot
    /// complete there.
    #[error("the GPU backend cannot wait for a readback")]
    CannotWait,
    /// The device refused the frame's own work (ADR-0460 §1): the first error
    /// in time that wgpu raised on the frame's thread while the frame
    /// allocated, encoded or submitted it. The frame was neither committed
    /// nor presented; the painter that drew it was reset.
    #[error("the GPU refused the frame's work ({fault}): {message}")]
    Gpu {
        /// The kind of the first error.
        fault: flui_foundation::GpuFault,
        /// wgpu's message for it.
        message: String,
    },
    /// The device kept refusing a slot's frames through `rebuilds` device
    /// rebuilds with no frame presented between them (ADR-0460 §2): the
    /// cause is what the frames draw, not the device. The slot's faulted
    /// frames now fail on the dropped-frame backoff and the device is kept,
    /// until a frame of the context presents. Held as the slot's failure
    /// once, when the bound is reached.
    #[error(
        "the GPU refused a window's frames ({fault}) through {rebuilds} device rebuilds; \
         its frames fail until one is presented"
    )]
    GpuFaultPersists {
        /// The kind of the fault that reached the bound.
        fault: flui_foundation::GpuFault,
        /// The rebuilds the faults asked for.
        rebuilds: u8,
    },
    /// Another renderer was built on this one's GPU device and took the
    /// device's error handler, which wgpu keeps one of a device: this
    /// renderer's frames could no longer see the errors their work raised,
    /// so none is opened. A second renderer on a device shares the first's
    /// (ADR-0460 §1).
    #[error("another renderer on this GPU device took its error handler; no frame is opened")]
    GpuErrorHandlerReplaced,
    // ========================================================================
    // Surface/Window errors
    // ========================================================================
    /// The surface was still outdated after the one reconfigure a frame makes.
    ///
    /// wgpu reports `Outdated` for a surface whose configuration no longer
    /// fits its window, typically a resize that raced the frame. The frame
    /// shows nothing. The executor settles it as stale and mints the slot's
    /// next generation, so the next frame is laid out for the surface's
    /// current size and acquires again. A surface that stays `Lost` after the
    /// reconfigure is [`Error::SurfaceReplacementNeeded`] instead.
    #[error("surface was lost")]
    SurfaceLost,

    /// GPU device was lost and cannot be recovered by surface reconfiguration.
    ///
    /// This happens on TDR (Timeout Detection and Recovery), driver crashes,
    /// or GPU hardware failures. The caller must recreate the entire renderer
    /// to recover.
    #[error("GPU device lost")]
    DeviceLost,

    /// Surface acquisition timed out
    ///
    /// The GPU took too long to provide a new frame buffer.
    /// This is usually transient and resolves on the next frame.
    #[error("surface acquisition timed out")]
    Timeout,

    /// Surface texture acquisition failed wgpu validation.
    ///
    /// wgpu's `CurrentSurfaceTexture::Validation` carries no diagnostic
    /// payload. The renderer reconfigures the surface and asks again once
    /// within the frame before returning this error, so a surface no
    /// configuration satisfies costs one reconfigure a frame and never a loop.
    /// The executor settles the frame as stale and mints the slot's next
    /// generation, as it does for [`Error::SurfaceLost`]; the next frame
    /// acquires again.
    #[error("surface texture validation error")]
    SurfaceValidation,

    /// No advertised format/color-space pair accepts encoded sRGB shader output.
    /// Retrying the same surface cannot repair this unsupported configuration.
    #[error(
        "surface offers no sRGB presentation pair the renderer can paint into; advertised: {supported:?}"
    )]
    UnsupportedSurfaceColorConfiguration {
        /// Per-format presentation color spaces reported by the adapter.
        supported: Vec<wgpu::SurfaceFormatCapabilities>,
    },

    // ========================================================================
    // Initialization errors
    // ========================================================================
    /// Failed to create surface from window
    ///
    /// The rendering backend couldn't create a surface from the provided
    /// window. Contains backend-specific error as source.
    #[error("failed to create surface: {0}")]
    SurfaceCreation(#[source] Box<dyn StdError + Send + Sync>),

    /// The window target's owner reports its native handle is gone or
    /// suspended (a destroyed window, a torn-down Wayland surface, an
    /// Android window between `MainEvent::TerminateWindow` and the next
    /// `MainEvent::InitWindow`).
    ///
    /// Apart from [`Error::SurfaceCreation`], because an unavailable target often passes
    /// (the window resumes) and a refusal of the driver usually does not, and
    /// wgpu does not say which it met: its `CreateSurfaceError` holds the
    /// `raw_window_handle::HandleError` in a private field, shows its text, and
    /// never answers it as a `source()` (`wgpu-31.0.1/src/api/surface.rs`). So the
    /// engine asks the target for its handles before it asks wgpu for a surface.
    #[error(
        "surface target unavailable: the window owner reports its native handle is gone or \
         suspended: {source}"
    )]
    SurfaceTargetUnavailable {
        /// The owner's report: `Unavailable` for a destroyed or suspended
        /// window, `NotSupported` when the owner never implements this
        /// handle kind at all.
        #[source]
        source: raw_window_handle::HandleError,
    },

    /// A window target whose display is not the display the GPU context's
    /// instance was made on (ADR-0305 §2).
    ///
    /// wgpu reads the instance's display at every surface it creates, so a
    /// surface on another display cannot be made on the shared instance. The
    /// factory compares the two displays itself, before wgpu sees the target,
    /// and a context made without a display (headless) refuses every window.
    #[error("the window's display is not the display the GPU context was made on")]
    SurfaceOnForeignDisplay,

    /// A window surface the context's adapter cannot present to (ADR-0305
    /// §2): the first surface picked the adapter for the context's life, and
    /// a WebGL2 context presents to one canvas only.
    #[error("the GPU context's adapter cannot present to this window's surface")]
    IncompatibleSurface,

    /// A window slot's surface stayed lost after a reconfigure and the slot
    /// dropped it, or the window showed neither its layers nor a swap chain of its
    /// own (ADR-0305 §2, §8; ADR-0500 §4). The executor makes no surface on a
    /// window: the owner makes a new one with its
    /// [`SurfaceFactory`](crate::SurfaceFactory), on the thread the window system
    /// serves, and sends it in a
    /// `RasterCommand::Restore`. Until then the slot's record says it wants
    /// a surface and its frames settle not shown.
    #[error("the window's surface was lost; its owner must restore a new one")]
    SurfaceReplacementNeeded,

    /// Adapter request failed with a backend-specific diagnostic payload.
    ///
    /// Wraps wgpu's `RequestAdapterError` (or any other backend-specific
    /// adapter-acquisition error) via `#[source]` so operators get the full
    /// diagnostic context (`NotFound { active_backends, ... }`,
    /// `EnvNotSet`, ...). The structured payload is the reason this variant
    /// exists rather than a sentinel: wgpu's `request_adapter` returns a
    /// `Result` whose error names which backends were tried and why each was
    /// rejected.
    #[error("GPU adapter request failed: {0}")]
    AdapterRequest(#[source] Box<dyn StdError + Send + Sync>),

    /// No backend this target tries gave the renderer a device: neither the
    /// preferred one nor its fallback (ADR-0244 §1). The system is below
    /// FLUI's floor, which needs a GPU through one of them.
    #[error(
        "no supported GPU: {}",
        tried.iter().map(ToString::to_string).collect::<Vec<_>>().join("; ")
    )]
    NoSupportedGpu {
        /// Each backend tried, in order, with why it failed.
        tried: Vec<BackendFailure>,
    },

    /// Failed to create GPU device
    ///
    /// The GPU adapter was found but device creation failed.
    /// Contains backend-specific error as source.
    #[error("failed to create GPU device: {0}")]
    DeviceCreation(#[source] Box<dyn StdError + Send + Sync>),

    // ========================================================================
    // State errors
    // ========================================================================
    /// A capture or render target was requested at a zero-sized extent.
    ///
    /// wgpu rejects a zero-byte buffer and a zero-sized texture, and its own
    /// rejection path is `BufferSize::new(..).unwrap()` inside `wgpu-core` —
    /// a panic, not a validation error a caller can match on. This variant is
    /// the typed rejection: a caller that derived the size from user input
    /// (a `-- <w> <h>` CLI argument, a window that has not been laid out yet)
    /// gets a `Result` instead of taking the process down.
    #[error("invalid render target size: {width}x{height} (both axes must be non-zero)")]
    InvalidTargetSize {
        /// The requested width in device pixels.
        width: u32,
        /// The requested height in device pixels.
        height: u32,
    },

    /// Every slot id of a GPU context is spent: each slot index was detached
    /// at its last generation, so none can name a new slot.
    #[error("the GPU context has no slot id left")]
    SlotIdentityExhausted,

    /// A pixel readback did not complete within its bound.
    ///
    /// The GPU never signalled the copy's completion: a stalled device or
    /// driver. Waiting without a bound turned that into a process that never
    /// returns; this is the error a caller sees instead.
    #[error("GPU readback did not complete within {waited:?}")]
    ReadbackTimedOut {
        /// How long the readback waited.
        waited: std::time::Duration,
    },
}

// ============================================================================
// Convenience constructors
// ============================================================================

impl Error {
    /// Create a surface creation error from any error type
    #[must_use]
    pub fn surface_creation<E>(error: E) -> Self
    where
        E: StdError + Send + Sync + 'static,
    {
        Self::SurfaceCreation(Box::new(error))
    }

    /// Create a device creation error from any error type
    #[must_use]
    pub fn device_creation<E>(error: E) -> Self
    where
        E: StdError + Send + Sync + 'static,
    {
        Self::DeviceCreation(Box::new(error))
    }

    /// Create a surface-target-unavailable error from the window owner's
    /// reported [`raw_window_handle::HandleError`].
    #[must_use]
    pub const fn surface_target_unavailable(source: raw_window_handle::HandleError) -> Self {
        Self::SurfaceTargetUnavailable { source }
    }

    /// Create an adapter-request error from any error type.
    ///
    /// Wraps the underlying `RequestAdapterError` (or equivalent) via
    /// `#[source]` so the diagnostic chain is preserved.
    #[must_use]
    pub fn adapter_request<E>(error: E) -> Self
    where
        E: StdError + Send + Sync + 'static,
    {
        Self::AdapterRequest(Box::new(error))
    }
}

// ============================================================================
// Result type alias
// ============================================================================

/// A Result type alias for engine operations.
pub type Result<T, E = Error> = std::result::Result<T, E>;

static_assertions::assert_impl_all!(GeometryError: StdError, Send, Sync, std::any::Any);
static_assertions::assert_impl_all!(ExternalTextureError: StdError, Send, Sync, std::any::Any);
static_assertions::assert_impl_all!(Error: StdError, Send, Sync, std::any::Any);
