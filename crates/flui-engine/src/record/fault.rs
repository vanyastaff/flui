//! Whose fault a recording error is (ADR-0463 §2): the display list or effect
//! layer being recorded, which is left out of its frame, or the frame, which
//! fails whole.
//!
//! One `match` per error type and no `_` arm: a variant added to
//! [`RecordError`], [`Error`], [`GeometryError`] or [`ExternalTextureError`]
//! does not compile until it is placed on one side.

use flui_foundation::LayerFault;

use crate::error::{Error, ExternalTextureError, GeometryError};
use crate::record::command_ir::RecordError;

/// What an error costs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ErrorScope {
    /// The list or effect layer that met it, left out with this kind.
    Layer(LayerFault),
    /// The whole frame: a limit the scene shares, an engine bug, the device.
    Frame,
}

impl RecordError {
    /// Whose fault this is.
    pub(crate) fn scope(&self) -> ErrorScope {
        match self {
            Self::External(error) => external_scope(error),
            Self::Geometry(error) => geometry_scope(error),
            Self::Backdrop(_) => ErrorScope::Layer(LayerFault::Backdrop),
            Self::ImageFilter(_) => ErrorScope::Layer(LayerFault::ImageFilter),
            // A limit is shared: the chunk that meets it is not the one that
            // filled it.
            Self::Limit { .. } => ErrorScope::Frame,
        }
    }
}

/// Whose fault a geometry error is: a path past its command allowance is a
/// limit, every other refusal the value's own.
fn geometry_scope(error: &GeometryError) -> ErrorScope {
    match error {
        GeometryError::PathCommandLimit { .. } => ErrorScope::Frame,
        GeometryError::NonFinite { .. }
        | GeometryError::UnsupportedTransform
        | GeometryError::NonFiniteInverse
        | GeometryError::InvalidExtent
        | GeometryError::InvalidRadius
        | GeometryError::Unrepresentable { .. }
        | GeometryError::VertexIndexOutOfRange { .. } => ErrorScope::Layer(LayerFault::Geometry),
    }
}

/// Whose fault an external texture error is: a draw of a texture that is not
/// registered or cannot be sampled as asked is its list's; a registry that
/// ran out of generations is the frame's.
fn external_scope(error: &ExternalTextureError) -> ErrorScope {
    match error {
        ExternalTextureError::GenerationExhausted => ErrorScope::Frame,
        ExternalTextureError::Unknown { .. }
        | ExternalTextureError::Duplicate { .. }
        | ExternalTextureError::InvalidDimension { .. }
        | ExternalTextureError::InvalidLayers { .. }
        | ExternalTextureError::InvalidSamples { .. }
        | ExternalTextureError::MissingBindingUsage
        | ExternalTextureError::UnsupportedFormat { .. }
        | ExternalTextureError::InvalidChromaPlane { .. }
        | ExternalTextureError::Ktx2Frame
        | ExternalTextureError::InvalidSize { .. }
        | ExternalTextureError::IncompatibleReplacement { .. }
        | ExternalTextureError::InvalidOpacity
        | ExternalTextureError::InvalidDestination
        | ExternalTextureError::InvalidSourceRect
        | ExternalTextureError::ForeignOwner => ErrorScope::Layer(LayerFault::External),
    }
}

/// Whose fault an error an effect layer's entry returned is. A mask shader
/// the engine has no lowering for is a gap of the engine, not of the content,
/// so it stays the frame's, as every limit, device and surface error does.
pub(crate) fn error_scope(error: &Error) -> ErrorScope {
    match error {
        Error::InvalidGeometry(error) => geometry_scope(error),
        Error::ExternalTexture(error) => external_scope(error),
        Error::UnsupportedBackdropFilter { .. } => ErrorScope::Layer(LayerFault::Backdrop),
        Error::UnsupportedImageFilter { .. } => ErrorScope::Layer(LayerFault::ImageFilter),
        Error::UnsupportedMaskShader
        | Error::Unsupported { .. }
        | Error::InvalidFragmentShader { .. }
        | Error::RegisteredProgramLimit { .. }
        | Error::UnsupportedCoverageBlend { .. }
        | Error::CompositeBackdropUnavailable
        | Error::InvalidRenderTarget { .. }
        | Error::PreparedResourceLimit { .. }
        | Error::PreparedResourceAllocation { .. }
        | Error::PreparedResourceOverflow
        | Error::DeviceDomainMismatch
        | Error::GpuUnavailable
        | Error::FrameAlreadyActive
        | Error::MissingRetainedSource
        | Error::GpuBackpressure
        | Error::GpuProgress { .. }
        | Error::Gpu { .. }
        | Error::GpuFaultPersists { .. }
        | Error::GpuErrorHandlerReplaced
        | Error::SurfaceLost
        | Error::DeviceLost
        | Error::Timeout
        | Error::SurfaceValidation
        | Error::UnsupportedSurfaceColorConfiguration { .. }
        | Error::SurfaceCreation(_)
        | Error::SurfaceTargetUnavailable { .. }
        | Error::SurfaceOnForeignDisplay
        | Error::IncompatibleSurface
        | Error::SurfaceReplacementNeeded
        | Error::AdapterRequest(_)
        | Error::NoSupportedGpu { .. }
        | Error::DeviceCreation(_)
        | Error::InvalidTargetSize { .. }
        | Error::SlotIdentityExhausted
        | Error::ReadbackTimedOut { .. } => ErrorScope::Frame,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each kind of error lands on the side ADR-0463 §2 puts it: the four
    /// layer-local kinds left out with their kind, a path past its command
    /// allowance, every limit and a mask shader with no lowering the frame's.
    /// The matches above hold that every variant is placed; this holds where.
    #[test]
    fn every_error_variant_is_classified_as_chunk_or_frame_by_one_total_match() {
        use ErrorScope::{Frame, Layer};
        let geometry = |error| RecordError::Geometry(error).scope();
        assert_eq!(
            geometry(GeometryError::NonFinite { context: "rect" }),
            Layer(LayerFault::Geometry)
        );
        assert_eq!(
            geometry(GeometryError::InvalidRadius),
            Layer(LayerFault::Geometry)
        );
        assert_eq!(
            geometry(GeometryError::Unrepresentable { context: "rect" }),
            Layer(LayerFault::Geometry)
        );
        assert_eq!(
            geometry(GeometryError::VertexIndexOutOfRange {
                index: 3,
                vertex_count: 3
            }),
            Layer(LayerFault::Geometry)
        );
        assert_eq!(
            geometry(GeometryError::PathCommandLimit {
                requested: 2,
                limit: 1
            }),
            Frame,
            "a path past its allowance meets a limit"
        );
        assert_eq!(
            RecordError::External(ExternalTextureError::Unknown { id: 7 }).scope(),
            Layer(LayerFault::External)
        );
        assert_eq!(
            RecordError::External(ExternalTextureError::GenerationExhausted).scope(),
            Frame
        );
        assert_eq!(
            RecordError::Backdrop("unsupported").scope(),
            Layer(LayerFault::Backdrop)
        );
        assert_eq!(
            RecordError::ImageFilter("unsupported").scope(),
            Layer(LayerFault::ImageFilter)
        );
        assert_eq!(
            RecordError::Limit {
                resource: "effect nesting",
                requested: 65,
                limit: 64
            }
            .scope(),
            Frame
        );

        assert_eq!(
            error_scope(&Error::InvalidGeometry(GeometryError::InvalidExtent)),
            Layer(LayerFault::Geometry)
        );
        assert_eq!(
            error_scope(&Error::ExternalTexture(ExternalTextureError::Unknown {
                id: 7
            })),
            Layer(LayerFault::External)
        );
        assert_eq!(
            error_scope(&Error::UnsupportedBackdropFilter { reason: "dilate" }),
            Layer(LayerFault::Backdrop)
        );
        assert_eq!(
            error_scope(&Error::UnsupportedImageFilter { reason: "sampling" }),
            Layer(LayerFault::ImageFilter)
        );
        // Every refusal of a filter chain's lowering, a chain past its
        // step or depth bound included, is the filter's own: a layer filter
        // and a backdrop each leave their layer out.
        use crate::record::filter_chain::Refusal;
        let refusals = || {
            [
                (
                    Refusal::Length(GeometryError::NonFinite { context: "sigma" }),
                    LayerFault::Geometry,
                    LayerFault::Backdrop,
                ),
                (
                    Refusal::Geometry(GeometryError::Unrepresentable { context: "sigma" }),
                    LayerFault::Geometry,
                    LayerFault::Geometry,
                ),
                (
                    Refusal::Unsupported(crate::record::filter_chain::TURNED_KERNEL),
                    LayerFault::ImageFilter,
                    LayerFault::Backdrop,
                ),
            ]
        };
        for (refusal, layer, backdrop) in refusals() {
            assert_eq!(
                refusal.clone().into_record_error().scope(),
                Layer(layer),
                "{refusal:?}"
            );
            assert_eq!(
                error_scope(&refusal.clone().into_backdrop_error()),
                Layer(backdrop),
                "{refusal:?}"
            );
        }
        for frame in [
            Error::UnsupportedMaskShader,
            Error::PreparedResourceLimit {
                resource: "effect nesting",
                requested: 65,
                limit: 64,
            },
            Error::PreparedResourceOverflow,
            Error::CompositeBackdropUnavailable,
            Error::DeviceLost,
            Error::InvalidGeometry(GeometryError::PathCommandLimit {
                requested: 2,
                limit: 1,
            }),
        ] {
            assert_eq!(error_scope(&frame), Frame, "{frame:?}");
        }
    }
}
