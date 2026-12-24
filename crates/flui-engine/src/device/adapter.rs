//! Shared adapter/device acquisition policy for the production GPU stacks.
//!
//! Every production `request_adapter`/`request_device` in this crate follows
//! the same policy; before this module, each site restated it inline and each
//! wgpu API migration (most recently wgpu 30 adding `apply_limit_buckets`)
//! had to touch all of them. The policy now lives here once:
//!
//! - `trusted_adapter_options`: the `RequestAdapterOptions` used everywhere.
//! - `adapter_for` and `device_on`: the adapter a
//!   probed backend attempt asks for and its capability-negotiated device,
//!   which the GPU probe and the context's device rebuild both take.
//! - `required_features` and `negotiated_limits`: what that device asks
//!   for, read from the adapter's [`GpuCapabilities`].
//!
//! `HeadlessRenderer` and the offscreen contexts deliberately do not use the
//! negotiated device: capture wants wgpu's default (downlevel-friendly)
//! device instead.

use crate::{
    device::report::LimitReduction,
    error::{Error, Result},
};

/// What the GPU adapter reports, which the device request is negotiated from.
///
/// Holds the adapter's own `Features`/`Limits` tables rather than one `bool`
/// per question: a query is a method, so a capability this engine starts
/// using needs no struct change. Built by [`Self::detect`].
#[derive(Debug, Clone)]
pub(crate) struct GpuCapabilities {
    /// The API the adapter is reached through.
    pub(crate) backend: wgpu::Backend,
    /// The features the adapter exposes.
    pub(crate) features: wgpu::Features,
    /// The limits the adapter reports.
    pub(crate) limits: wgpu::Limits,
}

impl GpuCapabilities {
    /// Detect GPU capabilities from an adapter.
    #[must_use]
    pub(crate) fn detect(adapter: &wgpu::Adapter) -> Self {
        Self {
            backend: adapter.get_info().backend,
            features: adapter.features(),
            limits: adapter.limits(),
        }
    }

    /// Whether the adapter accepts immediate constants ("push constants").
    #[must_use]
    pub(crate) fn supports_push_constants(&self) -> bool {
        self.features.contains(wgpu::Features::IMMEDIATES)
    }

    /// Whether the adapter can write pass timestamps, which time a slot's
    /// frames on the GPU (ADR-0388). Pass timestamps need no
    /// `TIMESTAMP_QUERY_INSIDE_ENCODERS`.
    #[must_use]
    pub(crate) fn supports_timestamp_queries(&self) -> bool {
        self.features.contains(wgpu::Features::TIMESTAMP_QUERY)
    }

    /// Whether the adapter exposes a second blend source (`@blend_src(1)`).
    ///
    /// The fast path serves the `Replacing` and `Masking` classes of
    /// `BlendMode::coverage_class` (`Clear`, `Src`, `SrcIn`, `SrcOut`,
    /// `Modulate`, whose destination factor is `Zero`, and `DstIn`, `DstAtop`,
    /// whose destination factor is `SrcAlpha`): their partial coverage cannot
    /// be folded into source alpha, so the second source carries it. Without
    /// it, those modes use independent source/coverage isolation and
    /// destination sampling for exact partial coverage.
    pub(crate) fn supports_dual_source_blending(&self) -> bool {
        self.features.contains(wgpu::Features::DUAL_SOURCE_BLENDING)
    }

    /// Hardware `BC1`..`BC7` block texture compression (`DXT` / `BCn`).
    #[must_use]
    pub(crate) fn supports_bc_compression(&self) -> bool {
        self.features
            .contains(wgpu::Features::TEXTURE_COMPRESSION_BC)
    }

    /// Hardware `ETC2` / `EAC` block texture compression.
    #[must_use]
    pub(crate) fn supports_etc2_compression(&self) -> bool {
        self.features
            .contains(wgpu::Features::TEXTURE_COMPRESSION_ETC2)
    }

    /// Hardware `ASTC` LDR block texture compression.
    #[must_use]
    pub(crate) fn supports_astc_compression(&self) -> bool {
        self.features
            .contains(wgpu::Features::TEXTURE_COMPRESSION_ASTC)
    }
}

/// The one `RequestAdapterOptions` policy for this engine.
///
/// `apply_limit_buckets` is wgpu 30's anti-fingerprinting knob, for embedders
/// that expose a GPU to untrusted content (a browser). `false` — this engine's
/// callers ARE the trusted application, and bucketing would round the
/// adapter's real limits down to a coarse tier the pipelines would then have
/// to fit. Same answer at every other `request_adapter` in this workspace.
///
/// `force_fallback_adapter` is likewise `false` here: a software fallback is
/// a host-configuration decision (WARP in CI, lavapipe locally), except where
/// a probed attempt names the software adapter itself ([`adapter_for`]).
pub(crate) fn trusted_adapter_options<'a, 'b>(
    power_preference: wgpu::PowerPreference,
    compatible_surface: Option<&'a wgpu::Surface<'b>>,
) -> wgpu::RequestAdapterOptions<'a, 'b> {
    wgpu::RequestAdapterOptions {
        power_preference,
        compatible_surface,
        force_fallback_adapter: false,
        apply_limit_buckets: false,
    }
}

/// The adapter `attempt` asks `instance` for, one that can present to
/// `surface` when one is given.
pub(crate) async fn adapter_for(
    instance: &wgpu::Instance,
    attempt: crate::device::backend::Attempt,
    surface: Option<&wgpu::Surface<'static>>,
) -> Result<wgpu::Adapter> {
    instance
        .request_adapter(&wgpu::RequestAdapterOptions {
            // WARP is asked for by name: the software adapter is this
            // attempt, not a host's configuration.
            force_fallback_adapter: attempt.software,
            ..trusted_adapter_options(wgpu::PowerPreference::HighPerformance, surface)
        })
        .await
        .map_err(Error::adapter_request)
}

/// The capability-negotiated device on `adapter`, and the capabilities
/// it was negotiated from.
pub(crate) async fn device_on(
    adapter: &wgpu::Adapter,
) -> Result<(GpuCapabilities, wgpu::Device, wgpu::Queue)> {
    let capabilities = GpuCapabilities::detect(adapter);
    let (device, queue) = request_flui_device(adapter, &capabilities, "FLUI GPU Device").await?;
    Ok((capabilities, device, queue))
}

/// Requests the capability-negotiated device + queue a probed backend
/// attempt draws with.
///
/// # Errors
///
/// Returns [`Error::DeviceCreation`] when the driver rejects the
/// requested device.
pub(crate) async fn request_flui_device(
    adapter: &wgpu::Adapter,
    capabilities: &GpuCapabilities,
    label: &str,
) -> Result<(wgpu::Device, wgpu::Queue)> {
    adapter
        .request_device(&wgpu::DeviceDescriptor {
            label: Some(label),
            required_features: required_features(capabilities),
            required_limits: negotiated_limits(capabilities).required,
            // Desktop UI: trade VRAM for faster per-frame GPU allocations.
            memory_hints: wgpu::MemoryHints::Performance,
            experimental_features: wgpu::ExperimentalFeatures::disabled(),
            trace: wgpu::Trace::Off,
            default_queue: wgpu::QueueDescriptor { label: Some(label) },
        })
        .await
        .map_err(Error::device_creation)
}

/// Required GPU features based on capabilities and adapter support.
///
/// Only requests optional features when the adapter actually exposes them,
/// so device creation never regresses on GPUs that lack them.
///
/// One definition for every construction path, so all of them request
/// the same feature set.
pub(crate) fn required_features(capabilities: &GpuCapabilities) -> wgpu::Features {
    let mut features = wgpu::Features::empty();

    // Native format extensions are optional, and unavailable on WebGPU.
    features |= capabilities.features & wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES;

    // Immediates (formerly push constants): only request if adapter supports them.
    // Some mobile GPUs (especially older Android devices) don't support this.
    if capabilities.supports_push_constants() {
        features |= wgpu::Features::IMMEDIATES;
    }

    // Pass timestamps time each slot's frame on the GPU (ADR-0388), where
    // the adapter offers them: a device without them times nothing.
    if capabilities.supports_timestamp_queries() {
        features |= wgpu::Features::TIMESTAMP_QUERY;
    }

    // A second blend source, so an anti-aliased clip can feather a
    // destination-destructive blend instead of applying it at full strength
    // across the whole fringe. Requested only where the adapter exposes it;
    // `PipelineVariants` falls back to the folded shader otherwise, and the
    // destination-sensitive coverage uses portable isolation there. See
    // `GpuCapabilities::supports_dual_source_blending`.
    if capabilities.supports_dual_source_blending() {
        features |= wgpu::Features::DUAL_SOURCE_BLENDING;
    }

    features |= capabilities.features & code_keeping_features(capabilities.backend);

    // Multi-planar NV12 and P010 sampling (plus 16-bit unorm planes for P010)
    // for zero-copy external surfaces (ADR-0444 §7).
    features |= capabilities.features
        & (wgpu::Features::TEXTURE_FORMAT_NV12
            | wgpu::Features::TEXTURE_FORMAT_P010
            | wgpu::Features::TEXTURE_FORMAT_16BIT_NORM);

    // Hardware block-compressed texture formats (`KTX2` zero-copy upload),
    // negotiated opportunistically wherever the adapter advertises them.
    if capabilities.supports_bc_compression() {
        features |= wgpu::Features::TEXTURE_COMPRESSION_BC;
    }
    if capabilities.supports_etc2_compression() {
        features |= wgpu::Features::TEXTURE_COMPRESSION_ETC2;
    }
    if capabilities.supports_astc_compression() {
        features |= wgpu::Features::TEXTURE_COMPRESSION_ASTC;
    }

    features
}

/// What a device on `backend` needs so that the compiled code of its pipelines is kept between
/// runs (`GpuContext::load_pipeline_cache`): the driver's own cache on Vulkan, and shaders given
/// as bytecode on Direct3D 12.
pub(crate) fn code_keeping_features(backend: wgpu::Backend) -> wgpu::Features {
    match backend {
        wgpu::Backend::Vulkan => wgpu::Features::PIPELINE_CACHE,
        wgpu::Backend::Dx12 => wgpu::Features::PASSTHROUGH_SHADERS,
        _ => wgpu::Features::empty(),
    }
}

/// The limits the device is asked for, and those of them the adapter
/// lowered from what the engine wants.
#[derive(Debug, Clone)]
pub(crate) struct NegotiatedLimits {
    /// What the device request asks for: what the engine wants, each field
    /// lowered to the adapter's where the adapter offers less.
    pub(crate) required: wgpu::Limits,
    /// Each field the adapter lowered, in wgpu's order of its fields.
    pub(crate) reduced: Vec<LimitReduction>,
}

/// The device limits negotiated from the adapter's `capabilities`.
///
/// Same one-definition rationale as [`required_features`]. Every
/// field is clamped down to what the adapter actually advertises.
/// `wgpu::Limits::default()` is the *desktop* baseline: it asks for
/// `max_inter_stage_shader_variables: 16`, which the iOS simulator's Metal
/// adapter caps at 15, so a plain `..default()` makes device creation fail
/// with `LimitsExceeded` on that platform. Requesting a limit above the
/// adapter's own can never succeed (the adapter's `Limits` are what
/// `request_device` validates against), so the engine takes the adapter's
/// value wherever the default exceeds it, as the GLES 3.0 and WebGL2
/// fallback adapters (ADR-0244 §1) do for every storage and compute
/// limit. Those fields are the device report's reduced limits
/// ([`DeviceReport`](crate::device::DeviceReport)).
pub(crate) fn negotiated_limits(capabilities: &GpuCapabilities) -> NegotiatedLimits {
    let wanted = wanted_limits(capabilities);
    let mut reduced = Vec::new();
    wanted.check_limits_with_fail_fn(&capabilities.limits, false, |limit, wanted, granted| {
        reduced.push(LimitReduction {
            limit,
            wanted,
            granted,
        });
    });
    NegotiatedLimits {
        // Never ask for more than the adapter offers, field by field: a
        // GLES 3.0 or WebGL2 adapter has no storage buffers, storage textures
        // or compute, which the desktop default asks for, and the engine
        // uses none of them.
        required: wanted.or_worse_values_from(&capabilities.limits),
        reduced,
    }
}

/// The limits the engine asks a device for before the adapter's own are
/// read: wgpu's desktop default, the 2D texture size the adapter offers up
/// to the largest surface, and immediates where the adapter has them.
fn wanted_limits(capabilities: &GpuCapabilities) -> wgpu::Limits {
    let mut limits = wgpu::Limits {
        max_texture_dimension_2d: capabilities
            .limits
            .max_texture_dimension_2d
            .min(flui_platform::MAX_SURFACE_EXTENT),
        ..wgpu::Limits::default()
    };

    // Immediate data size — only set if adapter supports immediates
    if capabilities.supports_push_constants() {
        limits.max_immediate_size = 128;
    }
    limits
}

#[cfg(test)]
mod tests {
    use super::{GpuCapabilities, required_features};

    /// The device request asks for no feature the adapter does not
    /// advertise, and for what keeps compiled code between runs on the
    /// backend that uses it alone, wherever that is offered.
    #[test]
    fn device_request_uses_only_advertised_features() {
        use wgpu::Backend::{Dx12, Gl, Metal, Vulkan};

        let keeps_code = wgpu::Features::PIPELINE_CACHE | wgpu::Features::PASSTHROUGH_SHADERS;
        for features in [
            wgpu::Features::empty(),
            wgpu::Features::DUAL_SOURCE_BLENDING,
            wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES,
            wgpu::Features::IMMEDIATES,
            wgpu::Features::TIMESTAMP_QUERY,
            wgpu::Features::TIMESTAMP_QUERY | wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS,
            keeps_code,
            wgpu::Features::TEXTURE_COMPRESSION_BC,
            wgpu::Features::TEXTURE_COMPRESSION_ETC2,
            wgpu::Features::TEXTURE_COMPRESSION_ASTC,
        ] {
            for (backend, needed) in [
                (Vulkan, wgpu::Features::PIPELINE_CACHE),
                (Dx12, wgpu::Features::PASSTHROUGH_SHADERS),
                (Metal, wgpu::Features::empty()),
                (Gl, wgpu::Features::empty()),
            ] {
                let requested = required_features(&GpuCapabilities {
                    backend,
                    features,
                    limits: wgpu::Limits::default(),
                });
                assert!(
                    features.contains(requested),
                    "device request {requested:?} exceeds adapter features {features:?}"
                );
                assert_eq!(
                    requested & keeps_code,
                    features & needed,
                    "{backend:?} with {features:?}"
                );
            }
        }
    }
}
