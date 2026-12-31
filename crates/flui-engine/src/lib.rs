// A struct with only public fields is open, or says why it is closed (ADR-0556).
#![warn(clippy::exhaustive_structs)]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        reason = "tests of this crate that ask for what production may not are not moved yet (ADR-0634 §3)"
    )
)]
// No hand-written production `unsafe` in this crate but seven: surfaces come from wgpu's safe
// `create_surface` over an owned `WindowTarget` (ADR-0063), and every GPU
// handle is a wgpu value type. The exceptions are a surface on a layer of a Win32
// window (`surface::layers::surface_on`, ADR-0500), which wgpu makes from a raw
// handle alone, the read of DXGI frame statistics and of the swap chain's waitable object
// (`surface::swap_chain::{dxgi_frame_statistics, dxgi_room}`), whose swap chain wgpu
// hands out only through its hal escape, the creation of the pipeline cache
// from stored data (`pipelines::store::create_cache`), which wgpu offers only as
// an `unsafe fn`, and whose contract only the storage's writer can keep, so
// `GpuContext::load_pipeline_cache` passes it on as an `unsafe fn` of its own,
// the call of Windows' shader compiler (`device::bytecode::fxc`) and the modules
// made from its bytecode (`device::bytecode::Stages::modules`, ADR-0519),
// and the import of a producer's memory as a texture
// (`resources::external_textures::import`, ADR-0444), which wgpu offers only
// through its hal; each carries its own `expect`. `deny` rather than `forbid` because
// wgsl_bindgen's generated wrappers (`*/generated.rs`) declare an
// `unsafe fn from_raw` this crate never calls and `allow` it locally.
// `surface::target` uses test-only raw-handle borrows for synthetic window
// and display handles, gated on `cfg(test)`.
#![cfg_attr(not(test), deny(unsafe_code))]
// `unreachable_pub` is a warning, not an error, because the workspace lint set
// does not carry it: it fires for a `pub` item in a private or `pub(crate)`
// module, which is a real finding (it claims reachability it does not have)
// but not a correctness one. Every `pub` in this crate either reaches the crate
// root or carries a scoped `#[cfg_attr(..., expect(unreachable_pub))]` naming
// the feature that makes it reachable. Keep it on: the next one is a warning,
// not a discovery.
#![warn(
    unreachable_pub,
    clippy::branches_sharing_code,
    clippy::cast_lossless,
    clippy::equatable_if_let,
    clippy::missing_errors_doc,
    clippy::missing_panics_doc,
    clippy::must_use_candidate,
    clippy::needless_pass_by_ref_mut,
    clippy::needless_pass_by_value,
    clippy::or_fun_call,
    clippy::return_self_not_must_use,
    clippy::significant_drop_tightening,
    clippy::tuple_array_conversions,
    clippy::unused_peekable,
    clippy::useless_let_if_seq
)]
// The next-generation trait solver counts auto-trait proof depth honestly,
// and proving that the raster thread's closure is `Send` (its lifecycle
// channel carries a `GpuDevice`, a wgpu device and queue) descends
// through wgpu-core (`wgpu::Queue -> Global -> Hub -> Registry ->
// RwLock<Storage<..>>`) past the default limit of 128. On stable that is
// invisible; on nightly it is the future-incompat lint
// `recursion_depth_exceeding_limit` (rust-lang/rust#159228), which becomes a
// hard error once the solver stabilises. Auto-trait proofs are structural and
// re-run in every crate that needs a wgpu handle to be `Send`, so flui-app
// carries the same attribute. A manual `impl Send` on an intermediate type
// would short-circuit the proof, but reopening a hand-written `Send`
// assertion is exactly what ADR-0045 decision 1 removed; the limit is the
// honest fix until wgpu adds the impls upstream (same class as
// rust-lang/rust#160036).
#![recursion_limit = "256"]

//! GPU compositor for FLUI: it turns a [`flui_layer::Scene`] into wgpu draw
//! calls (Vulkan / Metal / DX12 / WebGPU).
//!
//! wgpu is the engine, not a backend behind one: the crate re-exports the
//! exact [`wgpu`] it links against, so an embedder that hands over a device
//! or reads a surface format names the same version without a second
//! dependency line.
//!
//! # Which entry point do you want?
//!
//! | You are | Use |
//! |---|---|
//! | presenting every window of an application | [`RasterExecutor`] over one [`GpuContext`] ([`GpuContext::bootstrap`]) — each window a slot of one device, its surface made by the [`SurfaceFactory`] (ADR-0305) |
//! | rendering without a window (tests, screenshots, thumbnails, CI) | [`HeadlessRenderer::try_new`], rasterizes a layer tree to RGBA8 bytes |
//!
//! What either draws is a [`Scene`](flui_layer::Scene): record draw calls on a
//! `flui_painting::Canvas`, put the display list it finishes into a picture
//! layer, and hand the scene to the executor as a frame. There is no public
//! painter below the scene.
//!
//! An application does not drive these itself: it draws through a
//! `CustomPaint` (as `examples/painting_demo` does), and `flui-app`'s runners
//! bootstrap the context, attach each window's surface as a slot and send the
//! executor its frames. An embedder that wants a scene's whole path reads
//! those runners, or starts from [`HeadlessRenderer`], which rasterizes a
//! scene without a window.
//!
//! The context and headless constructors are `async`, because wgpu's adapter
//! and device requests are. The library does not choose a blocking strategy
//! for you: an embedder with an async runtime awaits, and one without wraps
//! the call in its own `block_on`.
//!
//! # Architecture
//!
//! Everything below [`Scene`](flui_layer::Scene) is this crate's internals
//! (none of `LayerDispatcher`, `FramePainter` or `GpuReplay` is public),
//! reached through the entry point you picked above:
//!
//! ```text
//! Scene (flui-layer)          built by the widget tree's Canvas
//!     │
//!     ▼
//! RasterExecutor              renders each slot of one GpuContext
//!     │ walks the scene's version
//!     ▼
//! LayerDispatcher             routes each DrawCommand to the painter
//!     │
//!     ▼
//! FramePainter                 record: batched Command IR
//!     │
//!     ▼
//! GpuReplay                   replay: Command IR → wgpu draw calls
//!     │
//!     ▼
//! GPU (wgpu)
//! ```
//!
//! # Math-backend policy
//!
//! This engine layer uses `glam` (`Vec2`/`Mat4`/`vec4`, with `bytemuck` Pod)
//! **directly** for GPU and paint hot-path math. That is intentional and
//! sanctioned: `glam` is FLUI's chosen linear-algebra backend (it also backs
//! `flui_foundation::geometry::Matrix4` underneath), and the SIMD/Pod-friendly types belong
//! at the GPU boundary. Typed `flui_foundation::geometry` values are converted to `glam`
//! *here, at the engine edge* (`offset.dx`, `point.x`, …) — the typed unit
//! barrier lives in the layout/widget layers above, not in pixel-pushing code.
//! New direct `glam` use in this crate is expected, not a smell.
//!
//! # Cargo features
//!
//! - `vulkan` / `metal` / `dx12` / `webgpu` / `gles` — add a wgpu backend API
//!   explicitly. These are additive pass-throughs to wgpu's own features, not
//!   selectors: the right one for the target OS is already enabled by this
//!   crate's per-target dependency entries, and enabling two compiles both.
//! - `testing` — test support only; not part of the public API.

// Every public item is documented; keep it that way.
#![deny(missing_docs)]

// Compile-time guard: the `fragile-send-sync-non-atomic-wasm` wgpu feature
// marks !Send types as Send+Sync, which is only sound when the wasm target has
// no threads (no atomics target feature). Enabling atomics with this feature
// is UB — catch it at compile time instead of silently producing data races.
#[cfg(all(target_arch = "wasm32", target_feature = "atomics"))]
compile_error!(
    "fragile-send-sync-non-atomic-wasm is unsound with threads/atomics enabled \
     — see flui-engine Cargo.toml [target.wasm32] note"
);

/// The wgpu this crate links against, re-exported so embedders name the same
/// version (device handoff, surface formats, `wgpu::Features` queries).
pub use ::wgpu;

mod blit;
pub mod device;
mod error;
pub mod executor;
mod filters;
mod frame;
mod graph;
mod layers;
mod painter;
mod pipelines;
mod pixel_space;
#[cfg(not(target_arch = "wasm32"))]
mod pulse;
mod record;
mod replay;
mod resources;
mod shaders;
pub mod surface;
/// The web's executor turns inline, so nobody waits for its thread.
#[cfg(target_arch = "wasm32")]
mod pulse {
    pub(crate) fn beat() {}
}

mod gpu_context;
mod headless;

#[cfg(feature = "testing")]
pub mod testing;

#[cfg(test)]
mod tests;

// ============================================================================
// CORE ENTRY POINTS
// ============================================================================

// Primary embedder entry points and error types live at the crate root.
// Protocol, device, and surface detail types live in `device`, `executor`,
// and `surface`.
pub use device::{GpuBackend, GpuInit};
pub use error::{DeviceRequestRefusal, Error, ExternalTextureError, GeometryError, Result};
#[cfg(not(target_arch = "wasm32"))]
pub use executor::ExecutorHandle;
pub use executor::{RasterPlacement, RasterSender};
pub use gpu_context::GpuContext;
/// The raster executor over one backend, defaulting to [`GpuContext`]
/// (ADR-0305, ADR-0458 §3 M16).
pub type RasterExecutor<B = GpuContext> = executor::RasterExecutor<B>;
pub use headless::HeadlessRenderer;
pub use pipelines::fragment_program::{ProgramUse, validate_program as validate_fragment_program};
pub use pipelines::registered::{MAX_REGISTERED_PROGRAMS, ProgramDraws};
#[cfg(not(target_arch = "wasm32"))]
pub use pipelines::store::PIPELINE_CACHE;
pub use surface::{FrameLatency, PendingSurface, SurfaceColor, SurfaceFactory};
// What a window slot's surface is asked to present with and what it granted
// (ADR-0462), and the post-composition debug overlays (ADR-0459 §4); the types
// are foundation's, below the platform's frame request.
pub use flui_foundation::{DebugOverlays, PresentGrant, PresentedMode, SwapMode};
