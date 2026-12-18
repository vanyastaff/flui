//! The samplers the 2D replay binds, each a `const` descriptor so a test reads
//! what the device receives (ADR-0457 §1).
//!
//! Only a decoded image's trilinear read filters anisotropically: an image draw
//! at `FilterQuality::Medium` or `High` that minifies through its mip chain, and
//! an image shader at those qualities. wgpu takes `anisotropy_clamp` only with
//! linear magnification, minification and mip filters, and lowers it to `1`
//! on an adapter without `DownlevelFlags::ANISOTROPIC_FILTERING` and to at most
//! `16` elsewhere, so the descriptor states the most a draw asks for. A
//! composited layer, a 3D card and an external texture keep `1`: their reads
//! are at one texel per pixel or promise no anisotropy.

/// How many samples along its longer axis the trilinear image sampler takes
/// at most: Skia's and Impeller's ceiling for a high-quality image.
pub(crate) const IMAGE_ANISOTROPY: u16 = 4;

/// A decoded image's sampler: trilinear through its chain, up to
/// [`IMAGE_ANISOTROPY`] samples along a stretched footprint.
pub(crate) const TRILINEAR_IMAGE: wgpu::SamplerDescriptor<'static> = wgpu::SamplerDescriptor {
    label: Some("Trilinear Image Sampler"),
    address_mode_u: wgpu::AddressMode::ClampToEdge,
    address_mode_v: wgpu::AddressMode::ClampToEdge,
    address_mode_w: wgpu::AddressMode::ClampToEdge,
    mag_filter: wgpu::FilterMode::Linear,
    min_filter: wgpu::FilterMode::Linear,
    mipmap_filter: wgpu::MipmapFilterMode::Linear,
    lod_min_clamp: 0.0,
    lod_max_clamp: 100.0,
    compare: None,
    anisotropy_clamp: IMAGE_ANISOTROPY,
    border_color: None,
};

/// The replay's linear sampler for what is not a decoded image: a layer
/// composited, an offscreen read and a 3D card.
pub(crate) const LINEAR: wgpu::SamplerDescriptor<'static> = wgpu::SamplerDescriptor {
    label: Some("Default Texture Sampler"),
    address_mode_u: wgpu::AddressMode::ClampToEdge,
    address_mode_v: wgpu::AddressMode::ClampToEdge,
    address_mode_w: wgpu::AddressMode::ClampToEdge,
    mag_filter: wgpu::FilterMode::Linear,
    min_filter: wgpu::FilterMode::Linear,
    mipmap_filter: wgpu::MipmapFilterMode::Linear,
    lod_min_clamp: 0.0,
    lod_max_clamp: 100.0,
    compare: None,
    anisotropy_clamp: 1,
    border_color: None,
};

/// The nearest texel of level zero.
pub(crate) const NEAREST: wgpu::SamplerDescriptor<'static> = wgpu::SamplerDescriptor {
    label: Some("Nearest Sampler"),
    address_mode_u: wgpu::AddressMode::ClampToEdge,
    address_mode_v: wgpu::AddressMode::ClampToEdge,
    address_mode_w: wgpu::AddressMode::ClampToEdge,
    mag_filter: wgpu::FilterMode::Nearest,
    min_filter: wgpu::FilterMode::Nearest,
    mipmap_filter: wgpu::MipmapFilterMode::Nearest,
    lod_min_clamp: 0.0,
    lod_max_clamp: 0.0,
    compare: None,
    anisotropy_clamp: 1,
    border_color: None,
};

/// An external texture's bilinear read of level zero, which promises no
/// anisotropy (`resources::external_textures`).
pub(crate) const EXTERNAL_LINEAR: wgpu::SamplerDescriptor<'static> = wgpu::SamplerDescriptor {
    label: Some("External Linear Mip-zero Sampler"),
    address_mode_u: wgpu::AddressMode::ClampToEdge,
    address_mode_v: wgpu::AddressMode::ClampToEdge,
    address_mode_w: wgpu::AddressMode::ClampToEdge,
    mag_filter: wgpu::FilterMode::Linear,
    min_filter: wgpu::FilterMode::Linear,
    mipmap_filter: wgpu::MipmapFilterMode::Nearest,
    lod_min_clamp: 0.0,
    lod_max_clamp: 0.0,
    compare: None,
    anisotropy_clamp: 1,
    border_color: None,
};

/// A sampler the device built from one of the descriptors above. A test build
/// keeps the descriptor and reads which one each bind group was given
/// ([`bound::take`]).
#[derive(Debug, Clone)]
pub(crate) struct ReplaySampler {
    #[cfg(all(test, feature = "testing"))]
    descriptor: &'static wgpu::SamplerDescriptor<'static>,
    sampler: wgpu::Sampler,
}

impl ReplaySampler {
    pub(crate) fn new(
        device: &wgpu::Device,
        descriptor: &'static wgpu::SamplerDescriptor<'static>,
    ) -> Self {
        Self {
            #[cfg(all(test, feature = "testing"))]
            descriptor,
            sampler: device.create_sampler(descriptor),
        }
    }

    /// The sampler, for a bind group entry.
    pub(crate) fn bind(&self) -> &wgpu::Sampler {
        #[cfg(all(test, feature = "testing"))]
        bound::record(self.descriptor);
        &self.sampler
    }
}

/// The descriptors of the samplers bound on this thread since the last
/// [`take`](bound::take), for a test of which sampler a draw binds.
#[cfg(all(test, feature = "testing"))]
pub(crate) mod bound {
    use std::cell::RefCell;

    thread_local! {
        static BOUND: RefCell<Vec<&'static str>> = const { RefCell::new(Vec::new()) };
    }

    pub(super) fn record(descriptor: &'static wgpu::SamplerDescriptor<'static>) {
        let label = descriptor
            .label
            .expect("BUG: every replay sampler is labelled");
        BOUND.with_borrow_mut(|bound| bound.push(label));
    }

    /// The labels of the samplers bound since the last call, in order.
    pub(crate) fn take() -> Vec<&'static str> {
        BOUND.with_borrow_mut(std::mem::take)
    }
}

/// Every descriptor above, by name, for the test that holds each one's
/// anisotropy.
#[cfg(all(test, feature = "testing"))]
pub(crate) const ALL: [(&str, &wgpu::SamplerDescriptor<'static>); 4] = [
    ("TRILINEAR_IMAGE", &TRILINEAR_IMAGE),
    ("LINEAR", &LINEAR),
    ("NEAREST", &NEAREST),
    ("EXTERNAL_LINEAR", &EXTERNAL_LINEAR),
];

#[cfg(all(test, feature = "testing"))]
mod tests {
    use super::{ALL, IMAGE_ANISOTROPY, TRILINEAR_IMAGE};

    /// The decoded image's trilinear sampler asks for four samples, with the
    /// three linear filters wgpu requires for any anisotropy; every other
    /// sampler of the replay asks for one, and every device the test runs on
    /// accepts each descriptor.
    ///
    /// Red-check: set `anisotropy_clamp` of `TRILINEAR_IMAGE` to `1`, or of
    /// `LINEAR` to `4`, and the assertions fail; set `TRILINEAR_IMAGE`'s
    /// `mipmap_filter` to `Nearest` and wgpu refuses it.
    #[test]
    fn trilinear_sampler_has_anisotropy_four_and_every_other_sampler_keeps_one() {
        assert_eq!(IMAGE_ANISOTROPY, 4);
        assert_eq!(TRILINEAR_IMAGE.anisotropy_clamp, 4);
        assert_eq!(
            (
                TRILINEAR_IMAGE.mag_filter,
                TRILINEAR_IMAGE.min_filter,
                TRILINEAR_IMAGE.mipmap_filter
            ),
            (
                wgpu::FilterMode::Linear,
                wgpu::FilterMode::Linear,
                wgpu::MipmapFilterMode::Linear
            ),
            "wgpu accepts anisotropy only over linear filters"
        );
        for (name, descriptor) in ALL {
            let expected = if std::ptr::eq(descriptor, &TRILINEAR_IMAGE) {
                4
            } else {
                1
            };
            assert_eq!(descriptor.anisotropy_clamp, expected, "{name}");
        }

        let device = crate::tests::support::noop_device();
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        for (_, descriptor) in ALL {
            let _sampler = device.create_sampler(descriptor);
        }
        let refused = pollster::block_on(scope.pop());
        assert!(refused.is_none(), "{refused:?}");
    }
}
