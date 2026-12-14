//! Resample: a texture seen through an affine or projective map, read
//! nearest, bilinearly, or through a separable 16-tap Mitchell-Netravali
//! bicubic filter, into a target its caller binds.
//!
//! [`apply_resample`] is the pass a transform image filter and a transform
//! layer with a perspective row lower to (ADR-0437). Each output texel shows
//! the source at the map of its centre, divided by its homogeneous coordinate,
//! so rotation, shear, scale and perspective need no special case and the
//! perspective is exact per fragment. Past the source's edge the sampler
//! clamps, past a decal rect the caller gives it, and at or behind the camera
//! plane (nearer than `homography::W_MIN`), it reads transparent black.

use std::sync::Arc;

use bytemuck::cast_slice;
use flui_foundation::geometry::Rect;
use flui_painting::paint::{ImageSampling, ImageTransform};

pub(crate) use pipeline::ResamplePipeline;

use crate::{error::GeometryError, graph::PassTarget, resources::uniform_pool::UniformPool};

mod generated;
mod homography;
mod pipeline;

pub(crate) use homography::Homography;

use generated::resample;

/// `source` (of `source_size` texels) resampled into `target`: the output
/// texel whose centre is `p` shows the source at `(X, Y) / Z`, where
/// `(X, Y, Z) = map · (p, 1)`, both in texels from each texture's top-left
/// corner, read through `filter`. A point outside `decal` (source texels), or
/// whose `Z` is not positive or exceeds `1 / W_MIN` (a point at or behind the
/// camera plane, [`Homography`]), reads transparent black. An affine map has
/// `Z = 1` everywhere.
#[expect(
    clippy::too_many_arguments,
    reason = "GPU pass functions require device/encoder/pipeline/resources plus the operation inputs"
)]
pub(crate) fn apply_resample(
    map: glam::DMat3,
    filter: ResampleFilter,
    source: &wgpu::TextureView,
    source_size: (u32, u32),
    decal: Rect<f64>,
    target: &PassTarget,
    pipeline: &ResamplePipeline,
    uniform_pool: &mut UniformPool,
    device: &Arc<wgpu::Device>,
    encoder: &mut crate::frame::encoder::FrameEncoder,
) {
    let (x_axis, y_axis, origin) = (map.x_axis, map.y_axis, map.z_axis);
    let (mode, cubic_bc) = match filter {
        ResampleFilter::Nearest | ResampleFilter::Linear => (0_u32, [0.0, 0.0]),
        ResampleFilter::Cubic(cubic) => (1_u32, [cubic.b(), cubic.c()]),
    };
    // `resample.wgsl` tests `all(source >= decal.xy) && all(source <= decal.zw)`
    // inclusively; emit inverted bounds for an empty decal so even `(0, 0)`
    // decals to transparent black.
    let decal_bounds = if decal.is_empty() {
        [1.0_f32, 1.0, -1.0, -1.0]
    } else {
        [
            decal.left() as f32,
            decal.top() as f32,
            decal.right() as f32,
            decal.bottom() as f32,
        ]
    };
    let uniform = resample::ResampleUniforms::new(
        [
            x_axis.x as f32,
            y_axis.x as f32,
            x_axis.y as f32,
            y_axis.y as f32,
        ],
        [origin.x as f32, origin.y as f32],
        [source_size.0 as f32, source_size.1 as f32],
        decal_bounds,
        cubic_bc,
        mode,
        0,
        [
            x_axis.z as f32,
            y_axis.z as f32,
            origin.z as f32,
            homography::W_MIN as f32,
        ],
    );
    let uniform_slice = uniform_pool.alloc(cast_slice(&[uniform]));
    let sampler = match filter.filter_mode() {
        wgpu::FilterMode::Nearest => &pipeline.nearest_sampler,
        wgpu::FilterMode::Linear => &pipeline.linear_sampler,
    };
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("Resample Bind Group"),
        layout: &pipeline.bind_group_layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_slice.as_binding_resource(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(source),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    });
    {
        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("FLUI Resample Pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &target.view,
                resolve_target: None,
                depth_slice: None,
                ops: target.ops,
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        render_pass.set_pipeline(&pipeline.pipeline);
        render_pass.set_bind_group(0, &bind_group, &[]);
        render_pass.draw(0..6, 0..1);
    }
}

/// How a resample reads between texels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ResampleFilter {
    /// The texel the sample point falls in.
    Nearest,
    /// Bilinear interpolation between the four texels around it.
    Linear,
    /// Separable 4x4 Mitchell-Netravali bicubic interpolation.
    Cubic(flui_painting::paint::CubicResampler),
}

impl ResampleFilter {
    /// The filter `sampling` asks for, if it has one.
    pub(crate) fn from_sampling(sampling: ImageSampling) -> Option<Self> {
        match sampling {
            ImageSampling::Nearest => Some(Self::Nearest),
            ImageSampling::Linear => Some(Self::Linear),
            ImageSampling::Cubic(cubic) => Some(Self::Cubic(cubic)),
            _ => None,
        }
    }

    /// How far past a sample point the texels it reads reach, as
    /// [`ImageSampling::reach`] gives it.
    pub(crate) fn reach(self) -> f64 {
        match self {
            Self::Nearest => ImageSampling::Nearest.reach(),
            Self::Linear => ImageSampling::Linear.reach(),
            Self::Cubic(cubic) => ImageSampling::Cubic(cubic).reach(),
        }
    }

    /// The texels one output pixel reads.
    pub(crate) fn taps(self) -> usize {
        match self {
            Self::Nearest => 1,
            Self::Linear => 4,
            Self::Cubic(_) => 16,
        }
    }

    pub(crate) fn filter_mode(self) -> wgpu::FilterMode {
        match self {
            Self::Nearest => wgpu::FilterMode::Nearest,
            Self::Linear | Self::Cubic(_) => wgpu::FilterMode::Linear,
        }
    }
}

/// `transform`, given in the space the 4x4 column-major `matrix` maps to
/// device pixels, as a map from a device output pixel to the device pixel
/// it shows: `matrix · transform⁻¹ · matrix⁻¹`.
pub(crate) fn device_map(
    transform: &ImageTransform,
    matrix: &[f64; 16],
) -> Result<glam::DAffine2, GeometryError> {
    let device = glam::DAffine2::from_cols_array(&[
        matrix[0], matrix[1], matrix[4], matrix[5], matrix[12], matrix[13],
    ]);
    let shown_to_source = glam::DAffine2::from_cols_array(&transform.inverse_coefficients());
    let map = device * shown_to_source * device.inverse();
    let determinant = map.matrix2.determinant();
    if !map.to_cols_array().iter().all(|value| value.is_finite()) || !determinant.is_normal() {
        return Err(GeometryError::NonFinite {
            context: "image transform",
        });
    }
    Ok(map)
}

/// The bounding box of `rect` mapped through `map`.
pub(crate) fn mapped_bounds(map: glam::DAffine2, rect: Rect<f64>) -> Rect<f64> {
    let corners = [
        (rect.left(), rect.top()),
        (rect.right(), rect.top()),
        (rect.left(), rect.bottom()),
        (rect.right(), rect.bottom()),
    ]
    .map(|(x, y)| map.transform_point2(glam::DVec2::new(x, y)));
    let low = corners
        .iter()
        .fold(glam::DVec2::INFINITY, |low, &corner| low.min(corner));
    let high = corners
        .iter()
        .fold(glam::DVec2::NEG_INFINITY, |high, &corner| high.max(corner));
    Rect::from_ltrb(low.x, low.y, high.x, high.y)
}
