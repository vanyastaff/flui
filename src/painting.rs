//! Recording and custom-painter contracts for application-defined drawing.
//!
//! Implement [`CustomPainter`] and pass it to [`crate::widgets::CustomPaint`].
//! Geometry lives in [`crate::geometry`]; repaint notifications use
//! [`crate::foundation::Listenable`]. A painter draws through the
//! [`CustomPaintContext`] its `paint` receives: the canvas, the size, the device pixel ratio, and the UI
//! runtime's text context, lent by [`CustomPaintContext::text`] to lay out a
//! [`TextPainter`] for a label. These are the existing framework types,
//! so a painter can move between a widget and a render object without adapters.
//!
//! A render object of its own lays text out with a [`TextPainter`], measured
//! through the [`TextMeasurement`] that its layout context lends
//! ([`TextContextMut::measurement`](crate::rendering::TextContextMut::measurement)),
//! and paints it onto the [`Canvas`] or draws a [`ShapedParagraph`] with
//! [`Canvas::draw_paragraph`].

/// Motion a painter states once and the raster side draws: of a colour
/// ([`CustomPaintContext::draw_in_moving_color`], which [`ColorMotion`](crate::widgets::ColorMotion)
/// makes), and of a drawing's place, size and alpha ([`InkMotion`]).
pub use flui_layer::{
    ColorTrack, CubicBezier, CubicBezierTrack, MotionTrack, TrackError, TrackTime, TransformTrack,
};
/// 3D scenes a `Scene3dView` paints and picks from (ADR-0436): meshes, PBR materials, lights,
/// cameras, the loader of glTF files and the raycast a pick answers with.
pub use flui_painting::scene3d;
pub use flui_painting::{
    Alignment, AlignmentDirectional, AlignmentGeometry, BoxFit, BoxShape, FittedSizes, TextSizing,
};
/// Areas and lines a painter makes once and draws in any colour and width: [`Canvas::draw_area_mesh`]
/// and [`Canvas::draw_line_mesh`].
pub use flui_painting::{
    AreaMesh, AreaMeshBuilder, AreaMeshError, LineMark, LineMesh, LineMeshBuilder, LineMeshError,
    LinePattern, LinePatternError, LineStroke, LineWidth, WidthStops, WidthStopsError,
};
pub use flui_painting::{
    BlurSigma, BorderBand, BoxShadowSide, Canvas, DisplayList, DrawCommand, DrawCommandBuf,
    DrawCommands, DrawOp, EdgePlacement, ImagePlacement, ImageRegionPlacement, LiveValue,
    NestedRRects, PaintField, PaintRecord, PaintSource, PaintValue, Payload, PayloadId,
    RecordField,
};
pub use flui_painting::{
    Invalidation, LaidOutText, ShapedParagraph, TextConstraints, TextLayoutError, TextMeasurement,
    TextMeasurementError, TextPainter, TextPreparationPendingError, TextResolvedSize,
};
/// Paint, style and text values: paths, shaders, colours, borders, decorations, text styles.
pub use flui_painting::{paint, styling, typography};
pub use flui_rendering::delegates::{
    CustomPaintContext, CustomPainter, InkMotion, PainterLanguage,
};
pub use flui_semantics::{
    InterleavedRegion, SemanticsRegion, SemanticsRegionId, SemanticsRegionKey, SemanticsRegions,
};
