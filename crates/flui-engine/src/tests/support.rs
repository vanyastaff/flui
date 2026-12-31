//! Shared GPU scaffolding for the readback suites: adapter/device
//! acquisition, render-target creation, a clear pass, and the padded-row
//! staging readback. One home for these means a wgpu API migration is applied
//! once; per-file oracles, painters, and scene builders stay local to their
//! suites. Compiled under `cfg(test)` alone, not the `testing` feature, so the
//! suites that do not need the feature can call it.
//!
//! Two device flavours exist on purpose:
//! - [`test_device_and_queue`] panics when no adapter is present — for
//!   suites that only run on GPU-enabled hosts.
//! - [`try_test_device_and_queue`] returns `None` instead — for suites whose
//!   tests self-skip on hosts without a usable adapter.
//!
//! A test that needs tighter limits (a device with fewer uniform buffers, say)
//! takes [`try_test_device_with_limits`]; one that needs features the shared
//! device lacks requests its own from wgpu.

#[cfg(feature = "testing")]
use std::sync::Arc;

#[cfg(feature = "testing")]
use flui_painting::{FontCollection, ShapedParagraph, typography::TextSpan};

/// This file as the compiler names it, separators of the host included.
#[cfg(feature = "testing")]
pub(crate) const SOURCE_FILE: &str = file!();

/// The same numbers on every run, for a test over random input (xorshift64).
pub(crate) struct Numbers(u64);

impl Numbers {
    /// The numbers of `seed`, which is not zero.
    pub(crate) fn new(seed: u64) -> Self {
        Self(seed)
    }

    /// The next one, below `bound`.
    pub(crate) fn below(&mut self, bound: u32) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % u64::from(bound)) as u32
    }
}

/// `count` lines of one word each, shaped alone.
#[cfg(feature = "testing")]
pub(crate) fn shaped_lines(count: usize) -> Arc<ShapedParagraph> {
    let text = TextSpan::new("line\n".repeat(count));
    shaped_paragraph(&FontCollection::new(), text)
}

/// `text` laid out left to right without a width limit over `fonts` and
/// shaped as the public paint records it: the paragraph a scene hands the
/// engine.
#[cfg(feature = "testing")]
pub(crate) fn shaped_paragraph(fonts: &FontCollection, text: TextSpan) -> Arc<ShapedParagraph> {
    shaped_and_filled(fonts, text).0
}

/// [`shaped_paragraph`] with the fill of the whole text, which its style names: a gradient lies there
/// and not in the paragraph.
#[cfg(feature = "testing")]
pub(crate) fn shaped_and_filled(
    fonts: &FontCollection,
    text: TextSpan,
) -> (Arc<ShapedParagraph>, flui_painting::GlyphFill) {
    use flui_foundation::{TextDirection, geometry::Offset};
    use flui_painting::{Canvas, DrawOp, TextContext, TextPainter};

    let mut painter = TextPainter::new()
        .with_text(text)
        .with_text_direction(TextDirection::Ltr);
    painter
        .layout(&mut TextContext::new(fonts), 0.0, f64::INFINITY)
        .expect("a text fixture has valid text geometry");
    let mut canvas = Canvas::new();
    painter.paint(&mut canvas, Offset::ZERO);
    canvas
        .finish()
        .iter()
        .find_map(|command| match &command.op {
            DrawOp::Paragraph {
                paragraph, fill, ..
            } => Some((Arc::clone(paragraph), fill.clone())),
            _ => None,
        })
        .expect("public paint records the paragraph")
}

/// Requests the low-power test adapter every GPU suite uses.
///
/// `apply_limit_buckets` is off: wgpu's anti-fingerprinting knob is for
/// embedders exposing a GPU to untrusted content; tests want the adapter's
/// real limits. Same answer as the production sites in
/// [`crate::device::adapter::trusted_adapter_options`].
#[cfg(feature = "testing")]
pub(crate) fn request_test_adapter() -> Result<wgpu::Adapter, wgpu::RequestAdapterError> {
    let instance =
        wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle().with_env());
    pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::LowPower,
        force_fallback_adapter: false,
        compatible_surface: None,
        apply_limit_buckets: false,
    }))
}

/// The device asks for no limit the adapter lacks, as the engine's own request
/// does: a GLES 3.0 adapter has fewer storage buffers than wgpu's default.
#[cfg(feature = "testing")]
fn request_device(adapter: &wgpu::Adapter, label: &str) -> (wgpu::Device, wgpu::Queue) {
    pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some(label),
        required_limits: wgpu::Limits::default().or_worse_values_from(&adapter.limits()),
        ..Default::default()
    }))
    .expect("GPU device creation succeeded when adapter was found")
}

/// Creates a wgpu `Backends::NOOP` device and queue for unit tests that verify
/// resource-pool and render-graph invariants without touching hardware GPUs.
#[cfg(feature = "testing")]
pub(crate) fn noop_device_and_queue() -> (Arc<wgpu::Device>, Arc<wgpu::Queue>) {
    noop_device_and_queue_with(wgpu::Features::empty())
}

/// A `Backends::NOOP` device and queue with `features`, which the noop adapter
/// offers all of: a device with or without a texture compression family, for
/// a test of what an upload does on each.
#[cfg(feature = "testing")]
pub(crate) fn noop_device_and_queue_with(
    features: wgpu::Features,
) -> (Arc<wgpu::Device>, Arc<wgpu::Queue>) {
    noop_device_and_queue_described(&wgpu::DeviceDescriptor {
        required_features: features,
        ..Default::default()
    })
}

/// A `Backends::NOOP` device and queue whose textures are at most `limit`
/// texels a side, so what grows to the limit reaches it soon.
#[cfg(feature = "testing")]
pub(crate) fn noop_device_and_queue_of_limit(limit: u32) -> (Arc<wgpu::Device>, Arc<wgpu::Queue>) {
    noop_device_and_queue_described(&wgpu::DeviceDescriptor {
        required_limits: wgpu::Limits {
            max_texture_dimension_2d: limit,
            ..Default::default()
        },
        ..Default::default()
    })
}

/// A `Backends::NOOP` device and queue whose buffers are at most `limit` bytes.
#[cfg(feature = "testing")]
pub(crate) fn noop_device_and_queue_of_buffers(
    limit: u64,
) -> (Arc<wgpu::Device>, Arc<wgpu::Queue>) {
    noop_device_and_queue_described(&wgpu::DeviceDescriptor {
        required_limits: wgpu::Limits {
            max_buffer_size: limit,
            ..Default::default()
        },
        ..Default::default()
    })
}

#[cfg(feature = "testing")]
fn noop_device_and_queue_described(
    descriptor: &wgpu::DeviceDescriptor<'_>,
) -> (Arc<wgpu::Device>, Arc<wgpu::Queue>) {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::NOOP,
        backend_options: wgpu::BackendOptions {
            noop: wgpu::NoopBackendOptions::enabled(),
            ..Default::default()
        },
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    let adapter =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
            .expect("noop adapter");
    let (device, queue) =
        pollster::block_on(adapter.request_device(descriptor)).expect("noop device");
    (Arc::new(device), Arc::new(queue))
}

/// An 8 by 8 `KTX2` image of `format` with two levels, every block of each
/// `block`.
#[cfg(feature = "testing")]
pub(crate) fn two_level_ktx2(
    format: flui_painting::paint::Ktx2Format,
    block: &[u8],
) -> flui_painting::paint::Image {
    use flui_painting::paint::{Image, Ktx2Image};

    let (block_width, block_height) = format.block_dimensions();
    let level = |side: u32| block.repeat((side / block_width * (side / block_height)) as usize);
    let encoded = Ktx2Image::encode(format, 8, 8, &[level(8), level(4)]).expect("encodes");
    Image::from_ktx2_bytes(&encoded).expect("parses")
}

/// A `BC1` block in 3-colour mode whose texels all select index 3: a `BC1`
/// RGB image of it decodes on the CPU on every device
/// ([`ktx2_native_format`](crate::resources::texture_cache::ktx2_native_format)).
#[cfg(feature = "testing")]
pub(crate) const BC1_BLACK: [u8; 8] = [0x00, 0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF];

/// Creates a wgpu `Backends::NOOP` device for unit tests that do not need a queue.
#[cfg(feature = "testing")]
pub(crate) fn noop_device() -> Arc<wgpu::Device> {
    noop_device_and_queue().0
}

/// Asks `device` for a texture of no texels, which wgpu refuses as a
/// `Validation` error handed to the device's handler.
pub(crate) fn refused_allocation(device: &wgpu::Device) {
    let _refused = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("refused allocation"),
        size: wgpu::Extent3d {
            width: 0,
            height: 0,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
}

/// The pipelines of `format` on `device`, found through a table of their own.
#[cfg(feature = "testing")]
pub(crate) fn pipeline_set(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
) -> crate::replay::pipeline_set::PipelineSet {
    crate::replay::pipeline_set::PipelineSet::new(
        crate::device::pipeline_device::PipelineSource::default().ahead(device),
        format,
        &crate::pipelines::registered::ProgramTable::default(),
    )
}

/// Acquires the shared test device + queue, panicking when no adapter exists.
///
/// `label` names the device in wgpu validation errors — pass the suite name.
#[cfg(feature = "testing")]
pub(crate) fn test_device_and_queue(label: &str) -> (Arc<wgpu::Device>, Arc<wgpu::Queue>) {
    let adapter =
        request_test_adapter().expect("a GPU adapter must be available on a GPU-enabled test host");
    let (device, queue) = request_device(&adapter, label);
    (Arc::new(device), Arc::new(queue))
}

/// Like [`test_device_and_queue`], but yields `None` when no adapter exists so
/// callers can self-skip: `let Some((device, queue)) = … else { return; };`
#[cfg(feature = "testing")]
pub(crate) fn try_test_device_and_queue(
    label: &str,
) -> Option<(Arc<wgpu::Device>, Arc<wgpu::Queue>)> {
    try_test_device_with_limits(label, wgpu::Limits::default())
}

/// [`try_test_device_and_queue`] for a device held to `limits`, such as one that
/// binds two uniform buffers a shader stage.
#[cfg(feature = "testing")]
pub(crate) fn try_test_device_with_limits(
    label: &str,
    limits: wgpu::Limits,
) -> Option<(Arc<wgpu::Device>, Arc<wgpu::Queue>)> {
    let device_and_queue = request_test_adapter()
        .map_err(|error| error.to_string())
        .and_then(|adapter| {
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                label: Some(label),
                required_limits: limits,
                ..Default::default()
            }))
            .map_err(|error| error.to_string())
        });
    match device_and_queue {
        Ok((device, queue)) => Some((Arc::new(device), Arc::new(queue))),
        Err(reason) => {
            // Same rule as `renderer_or_skip`: a self-skipping test is
            // reported PASSED, so a GPU-demanding run fails loudly instead.
            resolve_unavailable_gpu(&reason, is_gpu_required());
            None
        }
    }
}

/// A device with `TIMESTAMP_QUERY`, for a suite that reads GPU timestamps
/// back; `None` without an adapter (as [`try_test_device_and_queue`]). An
/// adapter that offers no timestamp queries is skipped with the reason
/// printed, `FLUI_REQUIRE_GPU` or not: only a missing adapter or device
/// fails a run that demands a GPU.
#[cfg(feature = "testing")]
pub(crate) fn try_timestamp_device_and_queue(
    label: &str,
) -> Option<(Arc<wgpu::Device>, Arc<wgpu::Queue>)> {
    try_device_with_features(label, wgpu::Features::TIMESTAMP_QUERY)
}

/// A device with `features`; `None` without an adapter (as
/// [`try_test_device_and_queue`]). An adapter that offers not all of them is
/// skipped with the reason printed, `FLUI_REQUIRE_GPU` or not: a feature is
/// optional on every backend, so its absence is a capability the host lacks,
/// not an unavailable GPU.
#[cfg(feature = "testing")]
pub(crate) fn try_device_with_features(
    label: &str,
    features: wgpu::Features,
) -> Option<(Arc<wgpu::Device>, Arc<wgpu::Queue>)> {
    let adapter = match request_test_adapter() {
        Ok(adapter) => adapter,
        Err(error) => {
            resolve_unavailable_gpu(&error.to_string(), is_gpu_required());
            return None;
        }
    };
    if !adapter.features().contains(features) {
        let info = adapter.get_info();
        // `TIMESTAMP_QUERY` is never listed by an OpenGL ES context or a
        // virtual adapter such as the macOS runner's "Apple Paravirtual
        // device".
        eprintln!(
            "skipping {label}: the adapter {:?} offers not all of {features:?}",
            info.name
        );
        return None;
    }
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some(label),
        required_features: features,
        ..Default::default()
    }))
    .expect("an adapter that offers the features gives a device with them");
    Some((Arc::new(device), Arc::new(queue)))
}

/// Creates a 2D single-sample render target with the given usage set.
#[cfg(feature = "testing")]
pub(crate) fn create_target(
    device: &wgpu::Device,
    label: &str,
    width: u32,
    height: u32,
    format: wgpu::TextureFormat,
    usage: wgpu::TextureUsages,
) -> (wgpu::Texture, wgpu::TextureView) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    (texture, view)
}

/// [`create_target`] with the sampleable-attachment usage set the filter and
/// blend suites need (`RENDER_ATTACHMENT | TEXTURE_BINDING | COPY_SRC |
/// COPY_DST`).
#[cfg(feature = "testing")]
pub(crate) fn create_sampleable_target(
    device: &wgpu::Device,
    label: &str,
    width: u32,
    height: u32,
    format: wgpu::TextureFormat,
) -> (wgpu::Texture, wgpu::TextureView) {
    create_target(
        device,
        label,
        width,
        height,
        format,
        wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST,
    )
}

/// Clears `view` to `color` with a standalone submitted render pass.
#[cfg(feature = "testing")]
pub(crate) fn clear_target(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    view: &wgpu::TextureView,
    color: wgpu::Color,
) {
    let mut encoder =
        crate::device::encoder::FrameEncoder::new(device, Some("test_support clear encoder"));
    {
        let _pass = encoder.begin_render_pass(
            "test_support clear pass",
            &wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(color),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            },
        );
    }
    queue.submit(encoder.finish());
}

/// Reads `width × height` texels back as tightly packed RGBA8 bytes.
///
/// Handles the `COPY_BYTES_PER_ROW_ALIGNMENT` row padding, waits for the map
/// with `PollType::Wait`, and dumps the frame via [`crate::tests::readback_dump`]
/// (a no-op unless `FLUI_READBACK_DUMP_DIR` is set). The texture must use a
/// 4-byte-per-texel format and have `COPY_SRC` usage.
#[cfg(feature = "testing")]
pub(crate) fn readback_bytes(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    width: u32,
    height: u32,
) -> Vec<u8> {
    readback_texels(device, queue, texture, width, height, 4)
}

/// [`readback_bytes`] for a texture of `bytes_per_pixel` bytes per texel.
#[cfg(feature = "testing")]
pub(crate) fn readback_texels(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    width: u32,
    height: u32,
    bytes_per_pixel: u32,
) -> Vec<u8> {
    let unpadded_row_bytes = width * bytes_per_pixel;
    let row_alignment = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let padded_row_bytes = unpadded_row_bytes.div_ceil(row_alignment) * row_alignment;
    let staging_size = u64::from(padded_row_bytes * height);

    let staging = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("test_support readback staging"),
        size: staging_size,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });

    let mut encoder =
        crate::device::encoder::FrameEncoder::new(device, Some("test_support readback encoder"));
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &staging,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(padded_row_bytes),
                rows_per_image: Some(height),
            },
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
    let copied = queue.submit(encoder.finish());

    crate::device::readback::map_for_read(device, staging.slice(..), copied).unwrap_or_else(
        |error| panic!("the test readback could not map its staging buffer: {error}"),
    );

    let raw_bytes = staging
        .slice(..)
        .get_mapped_range()
        .expect("staging buffer must be mapped: map_for_read answered Ok for this slice");
    let mut bytes = Vec::with_capacity((unpadded_row_bytes * height) as usize);
    for row_index in 0..height {
        let row_start = (row_index * padded_row_bytes) as usize;
        bytes.extend_from_slice(&raw_bytes[row_start..row_start + unpadded_row_bytes as usize]);
    }
    drop(raw_bytes);
    staging.unmap();

    if bytes_per_pixel == 4 {
        crate::tests::readback_dump::dump_frame(width, height, &bytes);
    }
    bytes
}

/// Reads `width × height` texels back as `[r, g, b, a]` u8 quads.
#[cfg(feature = "testing")]
pub(crate) fn readback_pixels(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    width: u32,
    height: u32,
) -> Vec<[u8; 4]> {
    readback_bytes(device, queue, texture, width, height)
        .as_chunks::<4>()
        .0
        .to_vec()
}

// =============================================================================
// Adapter acquisition — and making its absence loud where it must be
// =============================================================================

/// Whether this run demands a working GPU adapter.
///
/// Reads `FLUI_REQUIRE_GPU`. CI's `test` job sets it so adapter or
/// device initialization failures cannot turn the GPU readbacks into successful
/// skips. Direct test runs may leave it unset.
pub(crate) fn is_gpu_required() -> bool {
    demanded_by(std::env::var_os("FLUI_REQUIRE_GPU").as_deref())
}

/// The rule [`is_gpu_required`] applies, as a pure function of the variable.
///
/// PRESENCE is the signal, not truthiness: `FLUI_REQUIRE_GPU=0` still demands
/// an adapter. Separated so a test can pin that without mutating the process
/// environment, which is `unsafe` since the 2024 edition; the production path
/// calls through it.
fn demanded_by(value: Option<&std::ffi::OsStr>) -> bool {
    value.is_some()
}

/// What an unavailable GPU means, given whether this run demands one.
///
/// "Unavailable", not "no adapter": `HeadlessRenderer::try_new`'s own `# Errors`
/// says it fails "when no GPU adapter **or device** is available", so device
/// creation failing on a host that has an adapter reaches here too. The
/// carried `reason` is the underlying error, and naming only the adapter would
/// send a reader looking at enumeration for a device-request failure.
///
/// Split out from [`renderer_or_skip`] so the demanding branch has a test that
/// does not need a GPU-less host to reach it: the test and the production path
/// call this same function, rather than the test restating the rule.
pub(crate) fn resolve_unavailable_gpu(reason: &str, require: bool) {
    assert!(
        !require,
        "FLUI_REQUIRE_GPU is set, so an unavailable GPU is a failure rather \
         than a skip: {reason}. A readback test that returns early is reported \
         PASSED, so without this the whole merge-blocking GPU suite goes green \
         having rendered nothing. The cause is whichever of adapter \
         enumeration or device creation the message above names."
    );
    eprintln!("skipping: no usable GPU ({reason})");
}

/// The headless renderer, or `None` when this host has no usable GPU.
///
/// Every readback suite opens with this. The skip it performs is the reason it
/// exists: a Rust test that returns early is reported **PASSED**, so a host
/// where adapter enumeration or device creation fails turns the entire GPU
/// suite green while rendering nothing, and the pass count moves too little for
/// anyone to notice. `FLUI_REQUIRE_GPU` converts that into a loud failure.
///
/// This covers the GPU being unusable at all. A test that skips because the adapter
/// lacks a specific capability — `DUAL_SOURCE_BLENDING`, in the blend suites —
/// is a narrower and legitimate skip, and is deliberately left soft: WARP's
/// capability set is not this crate's to require, and forcing it would make CI
/// fail on a fact about the runner rather than about the code.
///
/// The renderer comes back with its pipeline warm-up finished. A readback test
/// often makes a device of its own next ([`test_device_and_queue`]), and on
/// the Vulkan loader a device or instance made while the warm-up names its
/// pipelines can crash the process (the reason `GpuContext::request` joins a
/// warm-up first).
pub(crate) fn renderer_or_skip() -> Option<crate::headless::HeadlessRenderer> {
    match pollster::block_on(crate::headless::HeadlessRenderer::try_new()) {
        Ok(renderer) => {
            #[cfg(not(target_arch = "wasm32"))]
            renderer.context().finish_warmup();
            Some(renderer)
        }
        Err(error) => {
            resolve_unavailable_gpu(&error.to_string(), is_gpu_required());
            None
        }
    }
}

/// A `tracing` subscriber whose every event panics: a subscriber is user
/// code, so a log the engine writes from a callback or a cleanup must be
/// contained.
pub(crate) struct PanickingSubscriber;

impl tracing::Subscriber for PanickingSubscriber {
    fn enabled(&self, _metadata: &tracing::Metadata<'_>) -> bool {
        true
    }

    fn new_span(&self, _span: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }

    fn record(&self, _span: &tracing::span::Id, _values: &tracing::span::Record<'_>) {}

    fn record_follows_from(&self, _span: &tracing::span::Id, _follows: &tracing::span::Id) {}

    fn event(&self, _event: &tracing::Event<'_>) {
        panic!("the subscriber fails on purpose");
    }

    fn enter(&self, _span: &tracing::span::Id) {}

    fn exit(&self, _span: &tracing::span::Id) {}
}

/// What [`PanicAtEvent`] panics with, so a test can tell its payload from
/// another panic's.
#[cfg(feature = "testing")]
pub(crate) const INJECTED_AT_EVENT: &str = "injected panic at a tracing event";

/// A `tracing` subscriber that panics at the events whose message holds
/// `marker`, so a test unwinds the engine at a chosen point of its work: a
/// subscriber is code the engine does not own.
#[cfg(feature = "testing")]
pub(crate) struct PanicAtEvent {
    marker: &'static str,
    panics: Panics,
    /// What [`Self::and_counts`] counts.
    counted: Vec<(&'static str, std::sync::Arc<std::sync::atomic::AtomicUsize>)>,
}

#[cfg(feature = "testing")]
enum Panics {
    /// At the first event, with [`INJECTED_AT_EVENT`].
    Once(std::sync::atomic::AtomicBool),
    /// At each, counted here, with a payload that ends in its number.
    Each(std::sync::Arc<std::sync::atomic::AtomicUsize>),
}

#[cfg(feature = "testing")]
impl PanicAtEvent {
    /// Panics at the first event whose message holds `marker`.
    pub(crate) fn new(marker: &'static str) -> Self {
        Self {
            marker,
            panics: Panics::Once(std::sync::atomic::AtomicBool::new(true)),
            counted: Vec::new(),
        }
    }

    /// Panics at every event whose message holds `marker`, and counts them
    /// into `count`.
    pub(crate) fn each(
        marker: &'static str,
        count: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    ) -> Self {
        Self {
            marker,
            panics: Panics::Each(count),
            counted: Vec::new(),
        }
    }

    /// Also counts the events whose `event` field is `name`, into `count`.
    pub(crate) fn and_counts(
        mut self,
        name: &'static str,
        count: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    ) -> Self {
        self.counted.push((name, count));
        self
    }
}

#[cfg(feature = "testing")]
impl tracing::Subscriber for PanicAtEvent {
    fn enabled(&self, _metadata: &tracing::Metadata<'_>) -> bool {
        true
    }

    fn new_span(&self, _span: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }

    fn record(&self, _span: &tracing::span::Id, _values: &tracing::span::Record<'_>) {}

    fn record_follows_from(&self, _span: &tracing::span::Id, _follows: &tracing::span::Id) {}

    fn event(&self, event: &tracing::Event<'_>) {
        use std::sync::atomic::Ordering::Relaxed;

        #[derive(Default)]
        struct Read {
            message: String,
            name: String,
        }
        impl tracing::field::Visit for Read {
            fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
                if field.name() == "event" {
                    value.clone_into(&mut self.name);
                }
            }

            fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
                if field.name() == "message" {
                    self.message = format!("{value:?}");
                }
            }
        }
        let mut read = Read::default();
        event.record(&mut read);
        for (name, count) in &self.counted {
            if *name == read.name {
                count.fetch_add(1, Relaxed);
            }
        }
        if !read.message.contains(self.marker) {
            return;
        }
        match &self.panics {
            Panics::Once(armed) => {
                if armed.swap(false, Relaxed) {
                    std::panic::panic_any(INJECTED_AT_EVENT);
                }
            }
            Panics::Each(count) => {
                let number = count.fetch_add(1, Relaxed) + 1;
                std::panic::panic_any(format!("{INJECTED_AT_EVENT}, number {number}"));
            }
        }
    }

    fn enter(&self, _span: &tracing::span::Id) {}

    fn exit(&self, _span: &tracing::span::Id) {}
}

/// A `tracing` subscriber that counts the events whose `event` field is one
/// of its names, each into a count the test reads after the subscriber is
/// gone.
pub(crate) struct EventCounter {
    counted: Vec<(&'static str, std::sync::Arc<std::sync::atomic::AtomicUsize>)>,
    /// Whether a counted event then panics, as a subscriber that is user code
    /// may, where every other event passes.
    panics: bool,
}

impl EventCounter {
    /// Counts the events named `name` into `count`.
    pub(crate) fn new(
        name: &'static str,
        count: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    ) -> Self {
        Self {
            counted: vec![(name, count)],
            panics: false,
        }
    }

    /// Panics at each counted event, once it is counted.
    #[cfg(feature = "testing")]
    pub(crate) fn then_panics(mut self) -> Self {
        self.panics = true;
        self
    }

    /// Also counts the events named `name`, into `count`.
    #[cfg(feature = "testing")]
    pub(crate) fn and(
        mut self,
        name: &'static str,
        count: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    ) -> Self {
        self.counted.push((name, count));
        self
    }
}

impl tracing::Subscriber for EventCounter {
    fn enabled(&self, _metadata: &tracing::Metadata<'_>) -> bool {
        true
    }

    fn new_span(&self, _span: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }

    fn record(&self, _span: &tracing::span::Id, _values: &tracing::span::Record<'_>) {}

    fn record_follows_from(&self, _span: &tracing::span::Id, _follows: &tracing::span::Id) {}

    fn event(&self, event: &tracing::Event<'_>) {
        /// The event's `event` field, when it is a string.
        struct Named(Option<String>);
        impl tracing::field::Visit for Named {
            fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
                if field.name() == "event" {
                    self.0 = Some(value.to_owned());
                }
            }

            fn record_debug(
                &mut self,
                _field: &tracing::field::Field,
                _value: &dyn std::fmt::Debug,
            ) {
            }
        }
        let mut named = Named(None);
        event.record(&mut named);
        let Some(name) = named.0 else {
            return;
        };
        for (counted, count) in &self.counted {
            if *counted == name {
                count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                assert!(!self.panics, "the subscriber fails at {name} on purpose");
            }
        }
    }

    fn enter(&self, _span: &tracing::span::Id) {}

    fn exit(&self, _span: &tracing::span::Id) {}
}

/// The straight `RGBA8` texels `bytes` as an image of half floats, which no upload
/// premultiplies: with a translucent texel in it, an image draw walks its texels where the
/// sampler reads the same picture in bytes (ADR-0501 §1).
#[cfg(feature = "testing")]
pub(crate) fn half_float_image(
    width: u32,
    height: u32,
    bytes: &[u8],
) -> flui_painting::paint::Image {
    // A byte over 255 as an IEEE half, rounded to the nearest. Every quotient but zero is a
    // normal half: the exponent moves from a bias of 127 to one of 15, and the mantissa keeps
    // ten of its bits.
    let half = |value: &u8| match value {
        0 => 0,
        value => {
            let bits = (f32::from(*value) / 255.0).to_bits() + 0x1000;
            ((bits >> 13) - (112 << 10)) as u16
        }
    };
    flui_painting::paint::Image::try_from_pixels(
        width,
        height,
        bytes.iter().map(half).flat_map(u16::to_le_bytes).collect(),
        flui_painting::paint::ImagePixels::Rgba16Float,
    )
    .expect("finite half floats")
}

/// `ramp` blended in the encoded sRGB channels with straight alpha, for an oracle
/// that predicts that blend.
pub(crate) fn straight_srgb(
    ramp: impl Into<flui_painting::styling::ColorRamp>,
) -> flui_painting::styling::ColorRamp {
    ramp.into()
        .in_color_space(flui_painting::styling::GradientColorSpace::Srgb)
        .in_alpha(flui_painting::styling::GradientAlpha::Straight)
}

/// A triangle around every frame a test draws: a clip by it cuts nothing and leaves whatever is cut
/// beside it to a coverage mask, since a path has no slot.
#[cfg(feature = "testing")]
pub(crate) fn path_around() -> flui_painting::paint::Path {
    let corner = flui_foundation::geometry::Point::new;
    let mut path = flui_painting::paint::Path::new();
    path.move_to(corner(-900.0, -900.0));
    path.line_to(corner(3000.0, -900.0));
    path.line_to(corner(-900.0, 3000.0));
    path.close();
    path
}

/// Records `placement` in `dst` as a canvas does and draws the payload its list
/// holds: a placement no list holds is one the program never recorded
/// (ADR-0594), which replay refuses.
#[cfg(feature = "testing")]
pub(crate) fn draw_placement(
    painter: &mut crate::painter::FramePainter,
    dst: flui_foundation::geometry::Rect<f64>,
    placement: &flui_painting::SpatialPlacement,
    mut record_list: impl FnMut(&mut crate::painter::FramePainter, &flui_painting::DisplayList),
) {
    let mut canvas = flui_painting::Canvas::new();
    match placement {
        flui_painting::SpatialPlacement::Scene3d(scene) => {
            canvas.draw_scene3d(dst, (**scene).clone());
        }
        flui_painting::SpatialPlacement::CardScene3d(group) => {
            canvas.draw_card_scene3d(dst, (**group).clone());
        }
    }
    let list = canvas.finish();
    let mut drawn = 0;
    for command in &list {
        if let flui_painting::DrawOp::Spatial { dst, spatial } = command.op {
            let spatial = command.payload(*spatial);
            crate::painter::scene3d::record_spatial_draw(painter, *dst, spatial, &mut record_list);
            drawn += 1;
        }
    }
    assert_eq!(drawn, 1, "the canvas records the placement");
}

#[cfg(test)]
mod adapter_gate_tests {
    use super::resolve_unavailable_gpu;

    /// Without the demand, an unavailable GPU is a skip; with it, the same
    /// absence is a failure — the whole point of the knob.
    ///
    /// The failure is asserted on the panic MESSAGE, not merely that a panic
    /// happened, so a future panic added for an unrelated reason cannot make
    /// this pass.
    #[test]
    fn an_unavailable_gpu_is_a_skip_unless_the_run_demands_one() {
        resolve_unavailable_gpu("device request failed, for the test", false);

        let payload = std::panic::catch_unwind(|| {
            resolve_unavailable_gpu("device request failed, for the test", true);
        })
        .expect_err("a demanded GPU that is unavailable must fail");
        let message = payload
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| payload.downcast_ref::<&str>().copied())
            .expect("the panic carries a message");
        assert!(
            message.contains("FLUI_REQUIRE_GPU is set"),
            "unexpected panic message: {message}"
        );
    }
}
