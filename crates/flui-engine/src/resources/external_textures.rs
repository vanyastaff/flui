//! The textures a slot samples for its external textures: an image the slot
//! uploaded, or the planes of a surface a producer lent (ADR-0444), which
//! [`import`] brings to the device without copying a texel.
//!
//! A raw wgpu import is a trusted boundary: callers must supply textures from
//! the painter's device and must not destroy them while recorded/submitted work
//! uses them. wgpu exposes no device-provenance or destroyed-state query here.
//! The owner stamp checks engine lease routing; it does not prove raw provenance.
//! A lease freezes allocation and interpretation, not texels. Ordered writes to
//! the same allocation remain visible at submission; no pixel snapshot is made.
//! A lease of a lent surface also holds its `SurfaceAccess`, so the producer
//! hears the surface's end only when no recorded or submitted work reads it.
//!
//! The registry is reached through the painter, so its public types reach the
//! crate root with the painter: only under `testing`, for the benches.
#![cfg_attr(
    not(feature = "testing"),
    expect(
        unreachable_pub,
        reason = "`flui_engine::testing` re-exports this module's types only under `testing`, for the benches"
    )
)]

pub(crate) mod import;

use crate::{
    device::domain::DeviceDomain,
    error::{ExternalTextureError, Result},
};
use flui_layer::{SurfaceAccess, SurfaceAlpha, SurfaceFormat, SurfaceRefusal, YuvColor};
use flui_painting::paint::TextureId;
use rustc_hash::FxHashMap;
use std::sync::{Arc, Weak};

/// Default sampling used by the resource-sampling draw entry point.
/// Explicit per-draw FilterQuality overrides this default.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ExternalSampling {
    /// Sample the nearest texel, without mipmaps.
    Nearest,
    /// Bilinear sampling of mip zero; no mipmapping or anisotropy is promised.
    Linear,
}

/// How the encoded source components represent coverage.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(
    feature = "testing",
    expect(
        clippy::exhaustive_enums,
        reason = "encoded coverage is opaque, straight or premultiplied"
    )
)]
pub enum ExternalAlpha {
    /// Coverage is one; the stored alpha channel is ignored.
    Opaque,
    /// Encoded RGB is independent of alpha.
    Straight,
    /// Encoded RGB has already been multiplied by alpha.
    Premultiplied,
}

/// Color representation admitted by the current texture pipeline.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ExternalColorEncoding {
    /// Nonlinear sRGB components in an unorm view, blended in encoded space.
    /// This does not advertise a linear-light, wide-gamut or HDR pipeline.
    EncodedSrgb,
    /// Two planes of 4:2:0 Y'CbCr, 8-bit luma and interleaved 8-bit chroma at
    /// half its size, converted to nonlinear R'G'B' in the fragment that
    /// samples them (ADR-0444).
    Nv12(YuvColor),
    /// Two planes of 4:2:0 Y'CbCr, 10-bit luma and interleaved 10-bit chroma in
    /// the high bits of 16-bit unorm planes (`R16Unorm` and `Rg16Unorm`),
    /// converted to nonlinear R'G'B' in the fragment that samples them (ADR-0444).
    P010(YuvColor),
}

/// Explicit interpretation of an imported allocation. Dimensions and format
/// come from the texture rather than caller-supplied duplicate metadata.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct ExternalTextureDescriptor {
    /// Default sampling for draws that select resource sampling.
    pub sampling: ExternalSampling,
    /// Source alpha representation; no unknown/default assumption is accepted.
    pub alpha: ExternalAlpha,
    /// Source color representation.
    pub color: ExternalColorEncoding,
}

impl ExternalTextureDescriptor {
    /// A descriptor that states all three interpretations; none has a default.
    #[must_use]
    pub const fn new(
        sampling: ExternalSampling,
        alpha: ExternalAlpha,
        color: ExternalColorEncoding,
    ) -> Self {
        Self {
            sampling,
            alpha,
            color,
        }
    }
}

#[derive(Debug)]
struct ExternalAllocation {
    _texture: wgpu::Texture,
    view: wgpu::TextureView,
    /// The chroma plane of a two-plane allocation and its view; for a single
    /// multi-planar NV12 resource the texture is `None` and the view reads
    /// `TextureAspect::Plane1` of `_texture`.
    chroma: Option<(Option<wgpu::Texture>, wgpu::TextureView)>,
    descriptor: ExternalTextureDescriptor,
    size: (u32, u32),
    format: wgpu::TextureFormat,
    _usage: wgpu::TextureUsages,
    _registry_owner: Arc<()>,
    _generation: u64,
    domain: Weak<DeviceDomain>,
    /// The access to the producer's surface these planes were imported from.
    /// Declared last: the planes above are released first, and the access
    /// ends, telling the producer its buffer is free, only after them.
    _access: Option<SurfaceAccess>,
}

/// Engine-only strong allocation snapshot captured at lowering/recording.
/// Weak owner routing avoids a completion callback/queue/Domain ownership cycle.
#[derive(Clone, Debug)]
pub(crate) struct ExternalAllocationLease(Arc<ExternalAllocation>);

#[cfg(all(test, feature = "testing", not(target_arch = "wasm32")))]
#[derive(Clone, Debug)]
pub(crate) struct ExternalAllocationProbe(Weak<ExternalAllocation>);

#[cfg(all(test, feature = "testing", not(target_arch = "wasm32")))]
impl ExternalAllocationProbe {
    pub(crate) fn is_alive(&self) -> bool {
        self.0.strong_count() != 0
    }
}

impl ExternalAllocationLease {
    #[cfg(all(test, feature = "testing", not(target_arch = "wasm32")))]
    pub(crate) fn lifetime_probe(&self) -> ExternalAllocationProbe {
        ExternalAllocationProbe(Arc::downgrade(&self.0))
    }

    pub(crate) fn view(&self) -> &wgpu::TextureView {
        &self.0.view
    }
    /// The chroma plane's view and the conversion of its samples, for a
    /// two-plane Y'CbCr allocation.
    pub(crate) fn chroma(
        &self,
    ) -> Option<(
        &wgpu::TextureView,
        crate::pipelines::external_yuv::YuvConversionKey,
    )> {
        let (_, view) = self.0.chroma.as_ref()?;
        match self.0.descriptor.color {
            ExternalColorEncoding::Nv12(color) => Some((
                view,
                crate::pipelines::external_yuv::YuvConversionKey { color, p010: false },
            )),
            ExternalColorEncoding::P010(color) => Some((
                view,
                crate::pipelines::external_yuv::YuvConversionKey { color, p010: true },
            )),
            ExternalColorEncoding::EncodedSrgb => None,
        }
    }
    pub(crate) fn descriptor(&self) -> ExternalTextureDescriptor {
        self.0.descriptor
    }
    pub(crate) fn size(&self) -> (u32, u32) {
        self.0.size
    }
    pub(crate) fn is_for_domain(&self, domain: &DeviceDomain) -> bool {
        self.0.domain.as_ptr() == std::ptr::from_ref(domain)
    }
    pub(crate) fn allocation_key(&self) -> usize {
        Arc::as_ptr(&self.0) as usize
    }

    pub(crate) fn is_same_allocation(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

/// Immutable registered allocation information. No texture/view mutation or
/// destroy authority is exposed; recorded leases survive removal/replacement.
#[derive(Debug)]
pub struct ExternalTextureEntry {
    lease: ExternalAllocationLease,
}

impl ExternalTextureEntry {
    /// Interpretation preserved by update.
    #[must_use]
    pub fn descriptor(&self) -> ExternalTextureDescriptor {
        self.lease.descriptor()
    }
    /// Actual mip-zero dimensions in device pixels.
    #[must_use]
    pub fn size(&self) -> (u32, u32) {
        self.lease.size()
    }
    pub(crate) fn lease(&self) -> &ExternalAllocationLease {
        &self.lease
    }
}

/// Imported allocations owned by one painter/device domain.
/// Reach this registry through FramePainter's registry accessors.
#[derive(Debug)]
pub struct ExternalTextureRegistry {
    textures: FxHashMap<u64, ExternalTextureEntry>,
    owner: Arc<()>,
    generation: u64,
    domain: Weak<DeviceDomain>,
    max_dimension: u32,
    /// The fault the next upload raises: a `Validation` one is wgpu's own
    /// refusal of an allocation of no texels; wgpu cannot be made to run out
    /// of memory or fail inside, so those are handed to the device's handler.
    #[cfg(test)]
    refusal: Option<flui_foundation::GpuFault>,
}

impl ExternalTextureRegistry {
    pub(crate) fn new(domain: &Arc<DeviceDomain>) -> Self {
        Self {
            textures: FxHashMap::default(),
            owner: Arc::new(()),
            generation: 0,
            domain: Arc::downgrade(domain),
            max_dimension: domain.device().limits().max_texture_dimension_2d,
            #[cfg(test)]
            refusal: None,
        }
    }

    /// Whether this registry's allocations are on `domain`'s device.
    pub(crate) fn is_on(&self, domain: &Arc<DeviceDomain>) -> bool {
        std::ptr::eq(self.domain.as_ptr(), Arc::as_ptr(domain))
    }

    /// Upload each frame of `updates` as its texture's current allocation
    /// and release the retired textures (see
    /// [`FramePainter::apply_texture_updates`](crate::painter::FramePainter::apply_texture_updates)).
    ///
    /// # Errors
    /// The first frame refused; every other frame and every retirement is
    /// still applied. [`Error::DeviceLost`](crate::error::Error::DeviceLost)
    /// for every frame once the registry's device is gone.
    #[cfg(test)]
    pub(crate) fn apply(&mut self, updates: flui_layer::TextureUpdates) -> Result<()> {
        let flui_layer::TextureUpdates {
            frames, retired, ..
        } = updates;
        for id in retired {
            self.unregister(id);
        }
        if frames.is_empty() {
            return Ok(());
        }
        let Some(domain) = self.domain.upgrade() else {
            return Err(crate::error::Error::DeviceLost);
        };
        let mut first_error = None;
        for (id, frame) in frames {
            if let Err(error) = self.upload(&domain, id, &frame) {
                first_error.get_or_insert(error);
            }
        }
        first_error.map_or(Ok(()), Err)
    }

    /// Upload `frame` as `id`'s allocation: in place for one of the same
    /// size, registered anew for another.
    fn upload(
        &mut self,
        domain: &DeviceDomain,
        id: TextureId,
        frame: &flui_painting::paint::Image,
    ) -> Result<()> {
        let size = wgpu::Extent3d {
            width: frame.width(),
            height: frame.height(),
            depth_or_array_layers: 1,
        };
        // A CPU frame is sampled as encoded-SDR RGBA8, the one one-plane format
        // `validate` admits for it; a wide image keeps its range through the image
        // cache, not here.
        if frame.pixels() != flui_painting::paint::ImagePixels::Rgba8 {
            return Err(ExternalTextureError::UnsupportedFormat {
                format: wgpu::TextureFormat::Rgba16Float,
            }
            .into());
        }
        // Refuse before allocating: wgpu rejects these extents itself.
        check_frame_size(self.max_dimension, (frame.width(), frame.height()))?;
        let pixels = frame_pixels(frame)?;
        #[cfg(test)]
        let refusal = self.refusal.take();
        #[cfg(test)]
        let allocated = if refusal == Some(flui_foundation::GpuFault::Validation) {
            wgpu::Extent3d {
                width: 0,
                height: 0,
                depth_or_array_layers: 1,
            }
        } else {
            size
        };
        #[cfg(not(test))]
        let allocated = size;
        let texture = domain.device().create_texture(&wgpu::TextureDescriptor {
            label: Some("external texture frame"),
            size: allocated,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        #[cfg(test)]
        if let Some(fault) = refusal.filter(|fault| *fault != flui_foundation::GpuFault::Validation)
        {
            let _recorded = domain.frame_errors().inject(fault);
        }
        domain.queue().write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            pixels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(4 * size.width),
                rows_per_image: Some(size.height),
            },
            size,
        );
        let same_size = self
            .get(id)
            .is_some_and(|entry| entry.size() == (size.width, size.height));
        if same_size {
            self.update(id, texture)
        } else {
            // A refused allocation leaves the previous image registered, as
            // the kept images hold it.
            let previous = self.textures.remove(&id.get());
            let registered = self.register(
                id,
                texture,
                ExternalTextureDescriptor::new(
                    ExternalSampling::Linear,
                    ExternalAlpha::Straight,
                    ExternalColorEncoding::EncodedSrgb,
                ),
            );
            if registered.is_err()
                && let Some(previous) = previous
            {
                self.textures.insert(id.get(), previous);
            }
            registered
        }
    }

    /// Import an allocation under an unused logical ID.
    ///
    /// The caller guarantees device provenance, valid encoded-SDR texels and
    /// absence of raw destroy while leases are live. Texture clones can still
    /// change texels; registration does not copy them or issue revision wakes.
    ///
    /// # Errors
    /// Duplicate IDs, unsupported texture metadata or generation exhaustion.
    /// Validation precedes engine view allocation; rejection leaves the registry
    /// unchanged. Raw foreign/destroyed handles remain trusted misuse.
    pub fn register(
        &mut self,
        id: TextureId,
        texture: wgpu::Texture,
        descriptor: ExternalTextureDescriptor,
    ) -> Result<()> {
        if self.textures.contains_key(&id.get()) {
            return Err(ExternalTextureError::Duplicate { id: id.get() }.into());
        }
        self.validate(&texture, None, descriptor.color)?;
        let entry = self.allocate(texture, None, descriptor, None)?;
        self.textures.insert(id.get(), entry);
        Ok(())
    }

    /// Replace an allocation while preserving its size, format and descriptor.
    /// Existing recorded leases retain the old allocation. To change policy,
    /// explicitly unregister and register; no texel snapshot or wake is implied.
    /// The caller retains the raw-import provenance/destroy obligations.
    ///
    /// # Errors
    /// Unknown ID, unsupported metadata, incompatible size/format or generation
    /// exhaustion. Every returned error preserves the previous entry.
    pub fn update(&mut self, id: TextureId, texture: wgpu::Texture) -> Result<()> {
        let previous = self
            .textures
            .get(&id.get())
            .ok_or_else(|| ExternalTextureError::Unknown { id: id.get() })?;
        self.validate(&texture, None, previous.descriptor().color)?;
        let size = (texture.width(), texture.height());
        let format = texture.format();
        if size != previous.size() || format != previous.lease.0.format {
            return Err(ExternalTextureError::IncompatibleReplacement {
                expected_size: previous.size(),
                actual_size: size,
                expected_format: previous.lease.0.format,
                actual_format: format,
            }
            .into());
        }
        let descriptor = previous.descriptor();
        let entry = self.allocate(texture, None, descriptor, None)?;
        self.textures.insert(id.get(), entry);
        Ok(())
    }

    /// Import `access`'s surface as `id`'s allocation through `importer`,
    /// replacing whatever `id` showed: no texel is copied, and the allocation
    /// holds the access until every frame that sampled it has run.
    ///
    /// # Errors
    /// The refusal, also recorded on `access`; `id` keeps its previous
    /// allocation.
    pub(crate) fn import(
        &mut self,
        device: &wgpu::Device,
        id: TextureId,
        access: &SurfaceAccess,
        importer: import::SurfaceImporter,
    ) -> std::result::Result<(), SurfaceRefusal> {
        let imported = (|| {
            let (width, height) = access.size();
            if width == 0
                || height == 0
                || width > self.max_dimension
                || height > self.max_dimension
            {
                return Err(SurfaceRefusal::Size);
            }
            let planes = importer(device, access)?;
            self.install(id, planes, access).map_err(|error| {
                tracing::debug!(target: "flui.gpu", %error, "imported planes do not fit their surface");
                SurfaceRefusal::Layout
            })
        })();
        match imported {
            Ok(()) => access.mark_sampled(),
            Err(refusal) => access.refuse(refusal),
        }
        imported
    }

    /// Make `planes`, imported from `access`'s surface, `id`'s allocation.
    ///
    /// # Errors
    /// Planes that do not fit the surface's format and size, or generation
    /// exhaustion; `id` keeps its previous allocation.
    pub(crate) fn install(
        &mut self,
        id: TextureId,
        planes: import::SurfacePlanes,
        access: &SurfaceAccess,
    ) -> Result<()> {
        let import::SurfacePlanes { first, chroma } = planes;
        let (alpha, color) = match access.format() {
            SurfaceFormat::Rgba8(alpha) | SurfaceFormat::Bgra8(alpha) => (
                match alpha {
                    SurfaceAlpha::Opaque => ExternalAlpha::Opaque,
                    SurfaceAlpha::Premultiplied => ExternalAlpha::Premultiplied,
                    SurfaceAlpha::Straight => ExternalAlpha::Straight,
                },
                ExternalColorEncoding::EncodedSrgb,
            ),
            SurfaceFormat::Nv12(color) => {
                (ExternalAlpha::Opaque, ExternalColorEncoding::Nv12(color))
            }
            SurfaceFormat::P010(color) => {
                (ExternalAlpha::Opaque, ExternalColorEncoding::P010(color))
            }
            format => {
                tracing::debug!(target: "flui.gpu", ?format, "no pipeline samples this surface format");
                return Err(ExternalTextureError::UnsupportedFormat {
                    format: first.format(),
                }
                .into());
            }
        };
        self.validate(&first, chroma.as_ref(), color)?;
        if (first.width(), first.height()) != access.size() {
            return Err(ExternalTextureError::InvalidSize {
                width: first.width(),
                height: first.height(),
            }
            .into());
        }
        let descriptor = ExternalTextureDescriptor::new(ExternalSampling::Linear, alpha, color);
        let entry = self.allocate(first, chroma, descriptor, Some(access.clone()))?;
        self.textures.insert(id.get(), entry);
        Ok(())
    }

    fn validate(
        &self,
        texture: &wgpu::Texture,
        chroma: Option<&wgpu::Texture>,
        color: ExternalColorEncoding,
    ) -> Result<()> {
        self.validate_plane(texture)?;
        let format = texture.format();
        let supported = match color {
            ExternalColorEncoding::EncodedSrgb => matches!(
                format,
                wgpu::TextureFormat::Rgba8Unorm | wgpu::TextureFormat::Bgra8Unorm
            ),
            ExternalColorEncoding::Nv12(_) => matches!(
                format,
                wgpu::TextureFormat::R8Unorm | wgpu::TextureFormat::NV12
            ),
            ExternalColorEncoding::P010(_) => matches!(
                format,
                wgpu::TextureFormat::R16Unorm | wgpu::TextureFormat::P010
            ),
        };
        if !supported {
            return Err(ExternalTextureError::UnsupportedFormat { format }.into());
        }
        // Single multi-planar NV12 or P010 resource carries both planes in one texture.
        if matches!(
            format,
            wgpu::TextureFormat::NV12 | wgpu::TextureFormat::P010
        ) {
            if chroma.is_some() {
                return Err(ExternalTextureError::InvalidChromaPlane {
                    expected: None,
                    actual: chroma.map(|plane| (plane.width(), plane.height())),
                }
                .into());
            }
            return Ok(());
        }
        // 4:2:0 chroma: half the luma plane in each direction, rounded up.
        let expected_chroma_format = match color {
            ExternalColorEncoding::Nv12(_) => Some(wgpu::TextureFormat::Rg8Unorm),
            ExternalColorEncoding::P010(_) => Some(wgpu::TextureFormat::Rg16Unorm),
            ExternalColorEncoding::EncodedSrgb => None,
        };
        let expected = expected_chroma_format
            .map(|_| (texture.width().div_ceil(2), texture.height().div_ceil(2)));
        let actual = chroma.map(|plane| (plane.width(), plane.height()));
        let chroma_fits = match (expected, expected_chroma_format, chroma) {
            (None, None, None) => true,
            (Some(size), Some(chroma_fmt), Some(plane)) => {
                self.validate_plane(plane)?;
                plane.format() == chroma_fmt && (plane.width(), plane.height()) == size
            }
            _ => false,
        };
        if !chroma_fits {
            return Err(ExternalTextureError::InvalidChromaPlane { expected, actual }.into());
        }
        Ok(())
    }

    /// What every sampled plane must be: one mip-zero 2D layer, one sample,
    /// bindable, within the device's largest texture.
    fn validate_plane(&self, texture: &wgpu::Texture) -> Result<()> {
        let actual = texture.dimension();
        if actual != wgpu::TextureDimension::D2 {
            return Err(ExternalTextureError::InvalidDimension { actual }.into());
        }
        let size = texture.size();
        if size.depth_or_array_layers != 1 {
            return Err(ExternalTextureError::InvalidLayers {
                actual: size.depth_or_array_layers,
            }
            .into());
        }
        if texture.sample_count() != 1 {
            return Err(ExternalTextureError::InvalidSamples {
                actual: texture.sample_count(),
            }
            .into());
        }
        if size.width == 0
            || size.height == 0
            || size.width > self.max_dimension
            || size.height > self.max_dimension
        {
            return Err(ExternalTextureError::InvalidSize {
                width: size.width,
                height: size.height,
            }
            .into());
        }
        if !texture
            .usage()
            .contains(wgpu::TextureUsages::TEXTURE_BINDING)
        {
            return Err(ExternalTextureError::MissingBindingUsage.into());
        }
        Ok(())
    }

    // Called only after validation. No default sRGB reinterpretation, layer-array
    // view or mip selection can silently contradict the admitted representation.
    fn allocate(
        &mut self,
        texture: wgpu::Texture,
        chroma: Option<wgpu::Texture>,
        descriptor: ExternalTextureDescriptor,
        access: Option<SurfaceAccess>,
    ) -> Result<ExternalTextureEntry> {
        let generation = self
            .generation
            .checked_add(1)
            .ok_or(ExternalTextureError::GenerationExhausted)?;
        let size = (texture.width(), texture.height());
        let format = texture.format();
        let usage = texture.usage();
        let plane_view = |plane: &wgpu::Texture,
                          view_format: wgpu::TextureFormat,
                          aspect: wgpu::TextureAspect| {
            plane.create_view(&wgpu::TextureViewDescriptor {
                label: Some("FLUI validated external mip-zero view"),
                format: Some(view_format),
                dimension: Some(wgpu::TextureViewDimension::D2),
                usage: Some(wgpu::TextureUsages::TEXTURE_BINDING),
                aspect,
                base_mip_level: 0,
                mip_level_count: Some(1),
                base_array_layer: 0,
                array_layer_count: Some(1),
                swizzle: wgpu::TextureComponentSwizzle::default(),
            })
        };
        let (view, chroma) = if format == wgpu::TextureFormat::NV12 {
            let luma_view = plane_view(
                &texture,
                wgpu::TextureFormat::R8Unorm,
                wgpu::TextureAspect::Plane0,
            );
            let chroma_view = plane_view(
                &texture,
                wgpu::TextureFormat::Rg8Unorm,
                wgpu::TextureAspect::Plane1,
            );
            (luma_view, Some((None, chroma_view)))
        } else if format == wgpu::TextureFormat::P010 {
            let luma_view = plane_view(
                &texture,
                wgpu::TextureFormat::R16Unorm,
                wgpu::TextureAspect::Plane0,
            );
            let chroma_view = plane_view(
                &texture,
                wgpu::TextureFormat::Rg16Unorm,
                wgpu::TextureAspect::Plane1,
            );
            (luma_view, Some((None, chroma_view)))
        } else {
            let view = plane_view(&texture, texture.format(), wgpu::TextureAspect::All);
            let chroma = chroma.map(|plane| {
                let view = plane_view(&plane, plane.format(), wgpu::TextureAspect::All);
                (Some(plane), view)
            });
            (view, chroma)
        };
        let lease = ExternalAllocationLease(Arc::new(ExternalAllocation {
            _texture: texture,
            view,
            chroma,
            descriptor,
            size,
            format,
            _usage: usage,
            _registry_owner: Arc::clone(&self.owner),
            _generation: generation,
            domain: self.domain.clone(),
            _access: access,
        }));
        self.generation = generation;
        Ok(ExternalTextureEntry { lease })
    }

    /// Remove future lookups; recorded/submitted leases remain alive.
    pub fn unregister(&mut self, id: TextureId) -> bool {
        self.textures.remove(&id.get()).is_some()
    }
    /// Inspect immutable registered metadata.
    #[must_use]
    pub fn get(&self, id: TextureId) -> Option<&ExternalTextureEntry> {
        self.textures.get(&id.get())
    }
    /// Whether the logical ID is currently registered.
    #[must_use]
    #[cfg(all(test, feature = "testing"))]
    pub fn contains(&self, id: TextureId) -> bool {
        self.textures.contains_key(&id.get())
    }
    /// Number of currently registered IDs.
    #[must_use]
    #[cfg(all(test, feature = "testing"))]
    pub fn len(&self) -> usize {
        self.textures.len()
    }
    /// Whether no IDs are registered.
    #[must_use]
    #[cfg(all(test, feature = "testing"))]
    pub fn is_empty(&self) -> bool {
        self.textures.is_empty()
    }
    /// Close all future lookups without revoking recorded leases.
    #[cfg(all(test, feature = "testing"))]
    pub fn clear(&mut self) {
        self.textures.clear();
    }
}

/// Refuse a frame or a surface of a size no texture of a device whose
/// largest 2D texture side is `max_dimension` can hold.
fn check_frame_size(max_dimension: u32, (width, height): (u32, u32)) -> Result<()> {
    if width == 0 || height == 0 || width > max_dimension || height > max_dimension {
        return Err(ExternalTextureError::InvalidSize { width, height }.into());
    }
    Ok(())
}

/// A CPU frame's pixel bytes, in the format `Image::pixels` names, which the
/// caller checks; a frame of `KTX 2.0` blocks is refused.
fn frame_pixels(frame: &flui_painting::paint::Image) -> Result<&[u8]> {
    frame
        .content()
        .pixel_bytes()
        .ok_or_else(|| ExternalTextureError::Ktx2Frame.into())
}

/// A texture's newest image as a slot keeps it: a CPU frame to upload, or a
/// producer's surface to import.
#[derive(Clone, Debug)]
enum KeptFrame {
    Image(flui_painting::paint::Image),
    Surface(SurfaceAccess),
}

/// Why a kept frame did not become its texture's allocation.
enum Unplaced {
    Upload(crate::error::Error),
    Import(SurfaceRefusal),
}

/// One presentation's external textures in a context that shares its device
/// and painter between presentations.
///
/// A frame reaches the device only when the slot is about to draw
/// ([`Self::prepare`]): `write_texture` holds staging memory until a queue
/// submission, and a hidden slot submits nothing, so a producer streaming into
/// it replaces one waiting image per texture instead of piling up uploads. A
/// surface waits the same way and is imported there, which writes nothing.
#[derive(Debug)]
pub(crate) struct KeptTextures {
    /// The allocations, `None` until the first draw and after the device
    /// they were on is replaced or a frame unwound with them lent.
    registry: Option<ExternalTextureRegistry>,
    /// What each texture's allocation holds, kept so a new device gets it
    /// back: an image is uploaded again, a surface imported again.
    drawn: FxHashMap<TextureId, KeptFrame>,
    /// The newest frame of each texture, not on the device yet.
    waiting: FxHashMap<TextureId, KeptFrame>,
    /// How a surface's memory becomes textures of the device.
    importer: import::SurfaceImporter,
    /// The fault the next waiting image's upload raises.
    #[cfg(test)]
    refusal: Option<flui_foundation::GpuFault>,
}

impl Default for KeptTextures {
    fn default() -> Self {
        Self {
            registry: None,
            drawn: FxHashMap::default(),
            waiting: FxHashMap::default(),
            importer: import::import_surface,
            #[cfg(test)]
            refusal: None,
        }
    }
}

impl KeptTextures {
    /// Has the next waiting image's upload raise `fault`
    /// ([`ExternalTextureRegistry`]'s `refusal`).
    #[cfg(test)]
    pub(crate) fn refuse_next_upload(&mut self, fault: flui_foundation::GpuFault) {
        self.refusal = Some(fault);
    }

    /// Kept textures whose surfaces `importer` imports, in place of the
    /// platform's.
    #[cfg(all(test, feature = "testing", not(target_arch = "wasm32")))]
    pub(crate) fn importing_through(importer: import::SurfaceImporter) -> Self {
        Self {
            importer,
            ..Self::default()
        }
    }

    /// The newest image of each texture, the waiting one over the drawn one,
    /// for a slot of another context to be given: the images and the
    /// accesses are shared, not copied.
    pub(crate) fn newest(&self) -> flui_layer::TextureUpdates {
        let mut frames = Vec::new();
        let mut surfaces = Vec::new();
        let newest = self
            .drawn
            .iter()
            .filter(|(id, _)| !self.waiting.contains_key(id))
            .chain(self.waiting.iter());
        for (id, frame) in newest {
            match frame {
                KeptFrame::Image(image) => frames.push((*id, image.clone())),
                KeptFrame::Surface(access) => surfaces.push((*id, access.clone())),
            }
        }
        let mut updates = flui_layer::TextureUpdates::from_frames(frames);
        updates.surfaces = surfaces;
        updates
    }

    /// Keep each frame and surface of `updates` that a texture of `domain`'s
    /// device can hold as its texture's waiting image, and release the
    /// retired textures.
    ///
    /// # Errors
    /// The first frame or surface refused; the texture keeps its previous
    /// image, and every other frame and retirement is still applied.
    pub(crate) fn apply(
        &mut self,
        domain: &Arc<DeviceDomain>,
        updates: flui_layer::TextureUpdates,
    ) -> Result<()> {
        let flui_layer::TextureUpdates {
            frames,
            surfaces,
            retired,
            ..
        } = updates;
        for id in retired {
            self.drawn.remove(&id);
            self.waiting.remove(&id);
            if let Some(registry) = &mut self.registry {
                registry.unregister(id);
            }
        }
        let max_dimension = domain.device().limits().max_texture_dimension_2d;
        let mut first_error = None;
        for (id, frame) in frames {
            let checked = check_frame_size(max_dimension, (frame.width(), frame.height()))
                .and_then(|()| frame_pixels(&frame).map(|_| ()));
            match checked {
                Ok(()) => {
                    self.waiting.insert(id, KeptFrame::Image(frame));
                }
                Err(error) => {
                    first_error.get_or_insert(error);
                }
            }
        }
        for (id, access) in surfaces {
            match check_frame_size(max_dimension, access.size()) {
                Ok(()) => {
                    self.waiting.insert(id, KeptFrame::Surface(access));
                }
                Err(error) => {
                    access.refuse(SurfaceRefusal::Size);
                    first_error.get_or_insert(error);
                }
            }
        }
        first_error.map_or(Ok(()), Err)
    }

    fn is_on(&self, domain: &Arc<DeviceDomain>) -> bool {
        self.registry
            .as_ref()
            .is_some_and(|registry| registry.is_on(domain))
    }

    /// Whether [`Self::prepare`] would write to `domain`'s queue: a waiting
    /// image is to be uploaded, or a drawn one again on a device that does
    /// not hold it. A surface is imported without a write.
    pub(crate) fn has_pending_writes(&self, domain: &Arc<DeviceDomain>) -> bool {
        let images = |kept: &FxHashMap<TextureId, KeptFrame>| {
            kept.values()
                .any(|frame| matches!(frame, KeptFrame::Image(_)))
        };
        images(&self.waiting) || (!self.is_on(domain) && images(&self.drawn))
    }

    /// Put the textures on `domain`'s device for a draw, and answer whether
    /// it wrote to the queue, which the draw's submission, or a flush when
    /// the draw submits nothing, then carries.
    ///
    /// Allocations on no device or another one are made again from what was
    /// drawn; then each waiting image is uploaded and each waiting surface
    /// imported. One the device refuses (a frame past a new device's texture
    /// limit, a surface it cannot import) leaves its texture's previous
    /// image, reported as a warning, and a refused surface ends with its
    /// refusal.
    pub(crate) fn prepare(&mut self, domain: &Arc<DeviceDomain>) -> bool {
        let fresh = !self.is_on(domain);
        if !fresh && self.waiting.is_empty() {
            return false;
        }
        let Self {
            registry,
            drawn,
            waiting,
            importer,
            #[cfg(test)]
            refusal,
        } = self;
        let mut wrote = false;
        let mut place = |registry: &mut ExternalTextureRegistry,
                         id: TextureId,
                         frame: &KeptFrame| {
            match frame {
                KeptFrame::Image(image) => {
                    wrote = true;
                    registry.upload(domain, id, image).map_err(Unplaced::Upload)
                }
                KeptFrame::Surface(access) => registry
                    .import(domain.device(), id, access, *importer)
                    .map_err(Unplaced::Import),
            }
        };
        let mut refused = Vec::new();
        if fresh {
            // Installed only once whole, so a panic part way leaves the next
            // draw to start again.
            let mut made = ExternalTextureRegistry::new(domain);
            drawn.retain(|id, frame| match place(&mut made, *id, frame) {
                Ok(()) => true,
                Err(error) => {
                    refused.push(error);
                    false
                }
            });
            *registry = Some(made);
        }
        let registry = registry
            .as_mut()
            .expect("BUG: the registry is on this device, made above if it was not");
        #[cfg(test)]
        {
            registry.refusal = refusal.take();
        }
        let ids: Vec<TextureId> = waiting.keys().copied().collect();
        for id in ids {
            let Some(frame) = waiting.get(&id) else {
                continue;
            };
            // Taken off the waiting list only once placed or refused, so a
            // panic in the upload or the import leaves it for the next draw.
            let placed = place(registry, id, frame);
            let frame = waiting
                .remove(&id)
                .expect("BUG: the waiting image was read above");
            match placed {
                Ok(()) => {
                    drawn.insert(id, frame);
                }
                Err(error) => refused.push(error),
            }
        }
        for error in refused {
            match error {
                Unplaced::Upload(error) => {
                    tracing::warn!(target: "flui.gpu", %error, "external texture upload refused a frame; the texture keeps its previous image");
                }
                Unplaced::Import(refusal) => {
                    tracing::warn!(target: "flui.gpu", %refusal, "an external surface was not imported; the texture keeps its previous image");
                }
            }
        }
        wrote
    }

    /// The allocations on `domain`'s device, taken out for one frame after
    /// [`Self::prepare`]: until [`Self::take_back`] returns them, the next
    /// prepare makes them again from the drawn images, so a frame that never
    /// returns them costs a re-upload, not the textures.
    pub(crate) fn lend(&mut self, domain: &Arc<DeviceDomain>) -> ExternalTextureRegistry {
        let registry = self
            .registry
            .take()
            .expect("BUG: textures are prepared on the device before they are lent");
        debug_assert!(
            registry.is_on(domain),
            "BUG: textures are prepared on this device before they are lent"
        );
        registry
    }

    /// Return the allocations [`Self::lend`] took out.
    pub(crate) fn take_back(&mut self, registry: ExternalTextureRegistry) {
        self.registry = Some(registry);
    }

    /// Let go of the allocations, kept on a device being replaced; the
    /// images stay for the next device.
    pub(crate) fn leave_device(&mut self) {
        self.registry = None;
    }

    /// How many textures have an image waiting for the device.
    #[cfg(test)]
    pub(crate) fn pending_count(&self) -> usize {
        self.waiting.len()
    }
}

#[cfg(all(test, feature = "testing"))]
mod tests {
    use super::*;

    /// A frame of a new size whose allocation the registry refuses leaves the
    /// previous image registered, as the kept images still hold it.
    ///
    /// Red-check: unregister the previous allocation before registering the
    /// new one, without putting it back on a refusal, and the texture is gone.
    #[test]
    fn a_refused_resize_keeps_the_previous_image() {
        let Some((device, queue)) = crate::tests::support::try_test_device_and_queue(
            "a_refused_resize_keeps_the_previous_image",
        ) else {
            return;
        };
        let domain = DeviceDomain::new(device, queue);
        let mut registry = ExternalTextureRegistry::new(&domain);
        let id = TextureId::new(1);
        let red = flui_painting::paint::Image::from_rgba8(2, 2, [255, 0, 0, 255].repeat(4));
        registry
            .upload(&domain, id, &red)
            .expect("the first frame is accepted");
        registry.generation = u64::MAX;

        let larger = flui_painting::paint::Image::from_rgba8(4, 4, [0, 0, 255, 255].repeat(16));
        assert!(
            registry.upload(&domain, id, &larger).is_err(),
            "no generation is left for the new allocation"
        );
        assert_eq!(
            registry.get(id).map(ExternalTextureEntry::size),
            Some((2, 2)),
            "the previous image stays registered"
        );
    }

    /// A float frame is refused before any allocation with a typed error, and the
    /// image already registered stays.
    #[test]
    fn a_float_frame_is_refused_and_keeps_the_previous_image() {
        let Some((device, queue)) = crate::tests::support::try_test_device_and_queue(
            "a_float_frame_is_refused_and_keeps_the_previous_image",
        ) else {
            return;
        };
        let domain = DeviceDomain::new(device, queue);
        let mut registry = ExternalTextureRegistry::new(&domain);
        let id = TextureId::new(1);
        let red = flui_painting::paint::Image::from_rgba8(2, 2, [255, 0, 0, 255].repeat(4));
        registry
            .upload(&domain, id, &red)
            .expect("the first frame is accepted");

        // A 4x4 frame of half-float white: 0x3C00 is 1.0.
        let white: Vec<u8> = [0x00, 0x3C].repeat(4 * 16);
        let wide = flui_painting::paint::Image::try_from_pixels(
            4,
            4,
            white,
            flui_painting::paint::ImagePixels::Rgba16Float,
        )
        .expect("finite half floats");
        let refused = registry.upload(&domain, id, &wide);
        assert!(
            matches!(
                refused,
                Err(crate::error::Error::ExternalTexture(
                    ExternalTextureError::UnsupportedFormat {
                        format: wgpu::TextureFormat::Rgba16Float
                    }
                ))
            ),
            "{refused:?}"
        );
        assert_eq!(
            registry.get(id).map(ExternalTextureEntry::size),
            Some((2, 2)),
            "the previous image stays registered"
        );
    }

    /// A waiting frame the device refuses at upload leaves its texture the
    /// image it drew before, in the allocation and in the image kept for the
    /// next device.
    ///
    /// Red-check: keep the refused frame as the drawn image and the next
    /// device draws an image this one never showed.
    #[test]
    fn a_waiting_frame_refused_at_upload_leaves_the_drawn_image() {
        let Some((device, queue)) = crate::tests::support::try_test_device_and_queue(
            "a_waiting_frame_refused_at_upload_leaves_the_drawn_image",
        ) else {
            return;
        };
        let domain = DeviceDomain::new(device, queue);
        let id = TextureId::new(1);
        let mut kept = KeptTextures::default();
        let updates = |side: u32| {
            flui_layer::TextureUpdates::from_frames(vec![(
                id,
                flui_painting::paint::Image::from_rgba8(
                    side,
                    side,
                    [255, 0, 0, 255].repeat((side * side) as usize),
                ),
            )])
        };
        kept.apply(&domain, updates(2)).expect("the frame fits");
        assert!(kept.prepare(&domain), "the waiting image is uploaded");
        kept.registry
            .as_mut()
            .expect("prepared on the device")
            .generation = u64::MAX;

        kept.apply(&domain, updates(4)).expect("the frame fits");
        assert!(kept.prepare(&domain));
        assert_eq!(
            kept.pending_count(),
            0,
            "a refused frame does not wait again"
        );
        assert_eq!(
            kept.registry
                .as_ref()
                .and_then(|registry| registry.get(id))
                .map(ExternalTextureEntry::size),
            Some((2, 2)),
            "the allocation keeps the drawn image"
        );
        assert_eq!(
            kept.drawn.get(&id).map(drawn_size),
            Some((2, 2)),
            "the image kept for the next device is the drawn one"
        );
    }

    /// A frame of `KTX2` blocks is refused when it is kept, as a frame of the
    /// wrong size is: an external texture's upload takes RGBA8 pixels only,
    /// and the texture keeps the frame it had.
    ///
    /// Red-check: keep the frame and its upload reads pixels it does not have.
    #[cfg(feature = "testing")]
    #[test]
    fn a_ktx2_frame_is_refused_as_an_external_texture() {
        use flui_painting::paint::{Image, Ktx2Format, Ktx2Image};

        let (device, queue) = crate::tests::support::noop_device_and_queue();
        let domain = DeviceDomain::new(device, queue);
        let id = TextureId::new(1);
        let mut kept = KeptTextures::default();
        let pixels = Image::from_rgba8(1, 1, vec![255, 0, 0, 255]);
        kept.apply(
            &domain,
            flui_layer::TextureUpdates::from_frames(vec![(id, pixels)]),
        )
        .expect("a frame of pixels is kept");

        let container = Ktx2Image::encode(Ktx2Format::Rgba8Unorm, 1, 1, &[[0_u8, 0, 255, 255]])
            .expect("one level encodes");
        let blocks = Image::from_ktx2_bytes(&container).expect("the container parses");
        let refused = kept.apply(
            &domain,
            flui_layer::TextureUpdates::from_frames(vec![(id, blocks)]),
        );
        assert!(
            matches!(
                refused,
                Err(crate::error::Error::ExternalTexture(
                    ExternalTextureError::Ktx2Frame
                ))
            ),
            "{refused:?}"
        );
        let Some(KeptFrame::Image(waiting)) = kept.waiting.get(&id) else {
            panic!("the frame of pixels still waits");
        };
        assert_eq!(
            waiting.content().pixel_bytes(),
            Some(&[255_u8, 0, 0, 255][..])
        );
    }

    fn drawn_size(frame: &KeptFrame) -> (u32, u32) {
        match frame {
            KeptFrame::Image(image) => (image.width(), image.height()),
            KeptFrame::Surface(access) => access.size(),
        }
    }

    type Ends = Arc<flui_foundation::sync::CrossThreadMutex<Vec<flui_layer::SurfaceEnd>>>;

    /// An opaque RGBA surface of `side` over no memory, whose end `ends`
    /// records.
    fn surface(side: u32, ends: &Ends) -> SurfaceAccess {
        let log = Arc::clone(ends);
        SurfaceAccess::begin(
            flui_layer::ExternalSurface::new(
                (side, side),
                SurfaceFormat::Rgba8(SurfaceAlpha::Opaque),
                flui_layer::SurfaceMemory::Unbacked,
            )
            .ended(move |end| log.lock().push(end)),
        )
    }

    fn surface_update(id: TextureId, access: SurfaceAccess) -> flui_layer::TextureUpdates {
        let mut updates = flui_layer::TextureUpdates::default();
        updates.surfaces.push((id, access));
        updates
    }

    /// A stream of surfaces reaches the device with no queue write: each
    /// frame's surface replaces the texture's allocation by an import, the
    /// slot owes the frame no upload and no flush, and the surface it
    /// replaced ends once nothing reads it. A CPU frame of the same texture
    /// is the control: it is an upload.
    ///
    /// Fails if a surface is routed through the upload path, or if the slot
    /// reports a write for an import.
    #[test]
    fn a_stream_of_surfaces_writes_nothing_to_the_queue() {
        let Some((device, queue)) = crate::tests::support::try_test_device_and_queue(
            "a_stream_of_surfaces_writes_nothing_to_the_queue",
        ) else {
            return;
        };
        let domain = DeviceDomain::new(device, queue);
        let id = TextureId::new(1);
        let mut kept = KeptTextures::importing_through(import::blank_planes);
        let ends = Ends::default();
        for frame in 0..3_u32 {
            kept.apply(&domain, surface_update(id, surface(4 + frame, &ends)))
                .expect("the surface fits");
            assert!(
                !kept.has_pending_writes(&domain),
                "frame {frame}: a waiting surface owes no upload"
            );
            assert!(
                !kept.prepare(&domain),
                "frame {frame}: the import wrote nothing to the queue"
            );
            assert_eq!(kept.pending_count(), 0);
            assert_eq!(
                kept.registry
                    .as_ref()
                    .and_then(|registry| registry.get(id))
                    .map(ExternalTextureEntry::size),
                Some((4 + frame, 4 + frame)),
                "frame {frame}: the texture shows the newest surface"
            );
            assert_eq!(
                *ends.lock(),
                vec![flui_layer::SurfaceEnd::Sampled; frame as usize],
                "frame {frame}: each replaced surface ended, the shown one is held"
            );
        }

        let image = flui_painting::paint::Image::from_rgba8(2, 2, [255, 0, 0, 255].repeat(4));
        kept.apply(
            &domain,
            flui_layer::TextureUpdates::from_frames(vec![(id, image)]),
        )
        .expect("the frame fits");
        assert!(kept.has_pending_writes(&domain));
        assert!(kept.prepare(&domain), "a CPU frame is an upload");
        assert_eq!(ends.lock().len(), 3, "the image replaced the last surface");
    }

    /// A surface still waiting when a newer one arrives was never taken by a
    /// device and ends unused; one waiting when its texture is retired ends
    /// the same way.
    #[test]
    fn a_waiting_surface_replaced_or_retired_ends_unused() {
        let Some((device, queue)) = crate::tests::support::try_test_device_and_queue(
            "a_waiting_surface_replaced_or_retired_ends_unused",
        ) else {
            return;
        };
        let domain = DeviceDomain::new(device, queue);
        let id = TextureId::new(1);
        let mut kept = KeptTextures::importing_through(import::blank_planes);
        let ends = Ends::default();
        kept.apply(&domain, surface_update(id, surface(4, &ends)))
            .expect("the surface fits");
        kept.apply(&domain, surface_update(id, surface(4, &ends)))
            .expect("the surface fits");
        assert_eq!(*ends.lock(), [flui_layer::SurfaceEnd::Unused]);

        let mut retire = flui_layer::TextureUpdates::default();
        retire.retired.push(id);
        kept.apply(&domain, retire).expect("a retirement applies");
        assert_eq!(*ends.lock(), [flui_layer::SurfaceEnd::Unused; 2]);
        assert!(!kept.prepare(&domain), "nothing is left to place");
    }

    /// A device that replaces the slot's device imports the surface each
    /// texture shows again, with no queue write, and the surface stays lent
    /// while the slot shows it. A device that cannot import it leaves the
    /// texture without an image, and the surface ends once nothing holds it.
    ///
    /// Fails if the slot drops the access at its first import, if the new
    /// device's registry is made without the surface, or if a surface no
    /// device shows stays held.
    #[test]
    fn a_new_device_imports_the_drawn_surface_again() {
        let name = "a_new_device_imports_the_drawn_surface_again";
        let (Some(first), Some(second)) = (
            crate::tests::support::try_test_device_and_queue(name),
            crate::tests::support::try_test_device_and_queue(name),
        ) else {
            return;
        };
        let first = DeviceDomain::new(first.0, first.1);
        let second = DeviceDomain::new(second.0, second.1);
        let id = TextureId::new(1);
        let mut kept = KeptTextures::importing_through(import::blank_planes);
        let ends = Ends::default();
        kept.apply(&first, surface_update(id, surface(4, &ends)))
            .expect("the surface fits");
        assert!(!kept.prepare(&first));

        assert!(
            !kept.has_pending_writes(&second),
            "a surface is owed no upload on a new device"
        );
        assert!(!kept.prepare(&second), "the second import wrote nothing");
        let on_second = kept
            .registry
            .as_ref()
            .and_then(|registry| registry.get(id))
            .map(|entry| (entry.size(), entry.lease().is_for_domain(&second)));
        assert_eq!(on_second, Some(((4, 4), true)));
        assert_eq!(ends.lock().len(), 0, "the slot still shows the surface");

        // Back on the first device, which now has the platform's import: no
        // backend imports memory that is not there.
        kept.importer = import::import_surface;
        assert!(!kept.prepare(&first));
        assert!(
            kept.registry
                .as_ref()
                .is_some_and(|registry| registry.get(id).is_none()),
            "a surface the device refuses leaves no allocation"
        );
        assert_eq!(kept.drawn.len(), 0);
        assert_eq!(*ends.lock(), [flui_layer::SurfaceEnd::Sampled]);
    }

    /// A surface the device cannot import is refused with its reason, costs
    /// the frame nothing, and leaves the texture the image it drew before,
    /// in the allocation and in what is kept for the next device. The same
    /// holds for one whose size no texture of the device has, refused before
    /// it waits.
    ///
    /// Fails if a refused surface replaces the drawn image or stays waiting.
    #[test]
    fn a_surface_the_device_cannot_import_leaves_the_drawn_image() {
        let Some((device, queue)) = crate::tests::support::try_test_device_and_queue(
            "a_surface_the_device_cannot_import_leaves_the_drawn_image",
        ) else {
            return;
        };
        let domain = DeviceDomain::new(device, queue);
        let id = TextureId::new(1);
        // The platform's import: no backend imports memory that is not there.
        let mut kept = KeptTextures::default();
        let image = flui_painting::paint::Image::from_rgba8(2, 2, [255, 0, 0, 255].repeat(4));
        kept.apply(
            &domain,
            flui_layer::TextureUpdates::from_frames(vec![(id, image)]),
        )
        .expect("the frame fits");
        assert!(kept.prepare(&domain));

        let ends = Ends::default();
        kept.apply(&domain, surface_update(id, surface(4, &ends)))
            .expect("the surface's size fits");
        assert!(!kept.prepare(&domain), "a refused import writes nothing");
        assert_eq!(
            *ends.lock(),
            [flui_layer::SurfaceEnd::Refused(SurfaceRefusal::Unsupported)]
        );
        assert_eq!(
            kept.pending_count(),
            0,
            "a refused surface does not wait again"
        );
        assert_eq!(
            kept.registry
                .as_ref()
                .and_then(|registry| registry.get(id))
                .map(ExternalTextureEntry::size),
            Some((2, 2)),
            "the allocation keeps the drawn image"
        );
        assert_eq!(kept.drawn.get(&id).map(drawn_size), Some((2, 2)));

        let too_large = domain.device().limits().max_texture_dimension_2d + 1;
        assert!(
            kept.apply(&domain, surface_update(id, surface(too_large, &ends)))
                .is_err(),
            "a surface past the device's largest texture is refused"
        );
        assert_eq!(
            ends.lock().last(),
            Some(&flui_layer::SurfaceEnd::Refused(SurfaceRefusal::Size))
        );
        assert_eq!(kept.pending_count(), 0);
    }

    /// A descriptor that is not a DMA-BUF never becomes a texture: a device
    /// without the import refuses the surface as unsupported, and one with it
    /// hands the descriptor to the driver, which refuses it. The texels of a
    /// real DMA-BUF sampled in place are owed to a run with a producer of
    /// one (VA-API, V4L2 or udmabuf), which this host does not have.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_descriptor_that_is_no_dma_buf_is_refused_by_the_device() {
        use flui_layer::{DmaBuf, DmaBufPlane, SurfaceEnd, SurfaceMemory};
        let Some((device, _queue)) = crate::tests::support::try_test_device_and_queue(
            "a_descriptor_that_is_no_dma_buf_is_refused_by_the_device",
        ) else {
            return;
        };
        let plane = |stride: u32| DmaBufPlane {
            fd: std::os::fd::OwnedFd::from(
                std::fs::File::open("/dev/null").expect("the null device opens"),
            ),
            offset: 0,
            stride,
        };
        let can_import = import::imports_dma_buf(&device);
        let refusal_of = |format: SurfaceFormat, planes: Vec<DmaBufPlane>| {
            let ends = Ends::default();
            let log = Arc::clone(&ends);
            let access = SurfaceAccess::begin(
                flui_layer::ExternalSurface::new(
                    (8, 8),
                    format,
                    SurfaceMemory::DmaBuf(DmaBuf::new(0, planes)),
                )
                .ended(move |end| log.lock().push(end)),
            );
            let refused = import::import_surface(&device, &access)
                .expect_err("the null device is no DMA-BUF");
            access.refuse(refused);
            drop(access);
            assert_eq!(*ends.lock(), [SurfaceEnd::Refused(refused)]);
            refused
        };
        let nv12 = SurfaceFormat::Nv12(YuvColor::new(
            flui_layer::YuvMatrix::Bt709,
            flui_layer::YuvRange::Limited,
        ));
        let whole = if can_import {
            SurfaceRefusal::Driver
        } else {
            SurfaceRefusal::Unsupported
        };
        assert_eq!(refusal_of(nv12, vec![plane(8), plane(8)]), whole);
        assert_eq!(
            refusal_of(
                SurfaceFormat::Bgra8(SurfaceAlpha::Premultiplied),
                vec![plane(32)]
            ),
            whole
        );
        if can_import {
            // The layout is checked before the driver sees a descriptor.
            assert_eq!(refusal_of(nv12, vec![plane(8)]), SurfaceRefusal::Layout);
            assert_eq!(
                refusal_of(SurfaceFormat::Rgba8(SurfaceAlpha::Opaque), vec![plane(31)]),
                SurfaceRefusal::Layout,
                "a row of eight RGBA texels is 32 bytes"
            );
        }
    }

    /// A Windows NT handle that is not a DXGI shared surface never becomes a
    /// texture: zero or oversized dimensions refuse `Size`, a non-DX12 device
    /// refuses `Unsupported`, and a DX12 device hands the handle to D3D12,
    /// which refuses `Driver`.
    #[cfg(windows)]
    #[test]
    fn a_handle_that_is_no_dxgi_surface_is_refused_by_the_device() {
        use flui_layer::{DxgiSharedHandle, SurfaceEnd, SurfaceMemory};
        let Some((device, _queue)) = crate::tests::support::try_test_device_and_queue(
            "a_handle_that_is_no_dxgi_surface_is_refused_by_the_device",
        ) else {
            return;
        };
        let refusal_of = |size: (u32, u32), format: SurfaceFormat| {
            let ends = Ends::default();
            let log = Arc::clone(&ends);
            let file = std::fs::File::open("NUL").expect("the NUL device opens");
            let handle = std::os::windows::io::OwnedHandle::from(file);
            let access = SurfaceAccess::begin(
                flui_layer::ExternalSurface::new(
                    size,
                    format,
                    SurfaceMemory::DxgiSharedHandle(DxgiSharedHandle::new(handle)),
                )
                .ended(move |end| log.lock().push(end)),
            );
            let refused = import::import_surface(&device, &access)
                .expect_err("the NUL device is no DXGI shared surface");
            access.refuse(refused);
            drop(access);
            assert_eq!(*ends.lock(), [SurfaceEnd::Refused(refused)]);
            refused
        };
        let rgba = SurfaceFormat::Rgba8(SurfaceAlpha::Opaque);
        let bgra = SurfaceFormat::Bgra8(SurfaceAlpha::Premultiplied);
        let max_dim = device.limits().max_texture_dimension_2d;
        assert_eq!(refusal_of((0, 8), rgba), SurfaceRefusal::Size);
        assert_eq!(refusal_of((max_dim + 1, 8), rgba), SurfaceRefusal::Size);

        let is_dx12 = device.adapter_info().backend == wgpu::Backend::Dx12;
        let expected = if is_dx12 {
            SurfaceRefusal::Driver
        } else {
            SurfaceRefusal::Unsupported
        };
        assert_eq!(refusal_of((8, 8), rgba), expected);
        assert_eq!(refusal_of((8, 8), bgra), expected);
    }
}
