//! RenderImage — paints a bitmap image placed by an [`ImagePlacement`].
//!
//! The box size preserves the logical aspect ratio of the image's source;
//! the placement (fit, alignment and repetition, or a stretchable centre
//! slice) decides only where the image is painted inside that box. A colour,
//! its blend mode, an inversion and an opacity change only how each drawn
//! pixel is coloured.
//!
//! The source's size is held apart from the pixels drawn (ADR-0422 §6): a
//! decode reduced to the size its layout shows lays out, and answers
//! intrinsics, as the full decode does, and its pixels are drawn over the
//! rectangle the full source would fill.

use flui_foundation::Leaf;
use flui_foundation::geometry::{Rect, Size};
use flui_foundation::inspect::{Fields, Inspect, Unit};
use flui_painting::ImagePlacement;
use flui_painting::paint::{BlendMode, ColorFilter, ColorMatrix, FilterQuality, Image, Paint};
use flui_painting::styling::Color;

use flui_rendering::{
    constraints::BoxConstraints,
    context::{BoxLayoutContext, PaintContext},
    parent_data::BoxParentData,
    traits::{PaintOpacity, RenderBox},
};

use super::DisplayDemand;

/// Render object for displaying images.
///
/// RenderImage displays a bitmap image within a rectangular area with support for:
/// - Aspect-ratio preserving layout from the logical size of the image's source
/// - Placement inside the box: any [`BoxFit`](flui_painting::BoxFit) at a
///   fractional alignment, optional repetition, or a nine-slice centre
/// - Intrinsic size queries based on the source's dimensions
/// - A colour blended into each pixel, then an inversion, then an opacity,
///   all paint-only
/// - A [`DisplayDemand`] its layout writes, for the widget that chooses the
///   size the image decodes at
#[derive(Debug, Clone)]
pub struct RenderImage {
    /// The pixels to display: the source, or a decode of it reduced on
    /// either axis. `None` until a source is provided (e.g. async load).
    /// When `None`, the object still lays out via `source_size` but paints
    /// nothing.
    image: Option<Image>,
    /// The size of the image's source, in image pixels. Divided by
    /// [`scale`](Self::scale) to obtain the logical aspect source. Held apart
    /// from the pixels, so a reduced decode lays out as the full one and a
    /// not-yet-loaded image can still reserve layout space instead of
    /// collapsing to `constraints.smallest`.
    source_size: Size,
    /// Optional forced logical width. Folded into the constraints during
    /// sizing; `None` means derive from the image aspect.
    width: Option<f64>,
    /// Optional forced logical height.
    height: Option<f64>,
    /// Number of source pixels per logical pixel.
    /// The source size is divided by this to get the logical aspect source,
    /// so a 2x asset renders at half its pixel dimensions.
    scale: f64,
    /// Where the image is painted inside the laid-out box. Paint-only:
    /// sizing never reads it. A nine-slice's `center` is in the source's
    /// pixels; [`placement_over`](Self::placement_over) scales it to the
    /// pixels drawn.
    placement: ImagePlacement,
    /// Blended into each image pixel with `color_blend_mode`, before the
    /// opacity applies. `None` paints the image's own colours.
    color: Option<Color>,
    /// How `color` combines with each pixel: the colour is the source and
    /// the pixel the destination. Source-in by default, which keeps the
    /// image's transparent pixels transparent.
    color_blend_mode: BlendMode,
    /// Replaces each pixel's red, green and blue by their complements, after
    /// `color` is blended and before the opacity applies.
    invert_colors: bool,
    /// Multiplies each pixel's alpha after the colour is blended and the
    /// pixel inverted, in `0.0..=1.0`.
    opacity: f64,
    /// How the image is sampled when scaled. Paint-only.
    filter_quality: FilterQuality,
    /// Where each layout writes the constraints it sized the box under.
    display_demand: Option<DisplayDemand>,
}

impl RenderImage {
    /// Creates a new RenderImage whose source is `source_size` image pixels,
    /// with no pixels to draw yet (placeholder layout).
    pub fn new(source_size: Size, placement: ImagePlacement) -> Self {
        Self {
            image: None,
            source_size,
            width: None,
            height: None,
            scale: 1.0,
            placement,
            color: None,
            color_blend_mode: BlendMode::SrcIn,
            invert_colors: false,
            opacity: 1.0,
            filter_quality: FilterQuality::Low,
            display_demand: None,
        }
    }

    /// Creates a RenderImage backed by an actual [`Image`] decoded at its
    /// source's size: the source size is the image's pixel dimensions.
    pub fn from_image(image: Image, placement: ImagePlacement) -> Self {
        Self {
            source_size: image.size(),
            image: Some(image),
            ..Self::new(Size::ZERO, placement)
        }
    }

    /// Returns the pixels drawn, if any.
    pub fn image(&self) -> Option<&Image> {
        self.image.as_ref()
    }

    /// Returns the size of the image's source, in image pixels.
    pub fn source_size(&self) -> Size {
        self.source_size
    }

    /// Returns the forced logical width, if set.
    pub fn width(&self) -> Option<f64> {
        self.width
    }

    /// Returns the forced logical height, if set.
    pub fn height(&self) -> Option<f64> {
        self.height
    }

    /// Returns the image-pixels-per-logical-pixel scale.
    pub fn scale(&self) -> f64 {
        self.scale
    }

    /// Sets the pixels drawn over the rectangle the source fills. Paint-only:
    /// the box reads [`source_size`](Self::source_size), which
    /// [`set_source_size`](Self::set_source_size) sets.
    pub fn set_image(&mut self, image: Option<Image>) -> flui_rendering::RenderUpdateImpact {
        if self.image == image {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.image = image;
        flui_rendering::RenderUpdateImpact::PAINT
    }

    /// Sets the size of the image's source, in image pixels.
    pub fn set_source_size(&mut self, size: Size) -> flui_rendering::RenderUpdateImpact {
        if self.source_size == size {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.source_size = size;
        flui_rendering::RenderUpdateImpact::LAYOUT
    }

    /// Installs the record each layout writes its folded constraints to, or
    /// removes it with `None`. Another record marks layout, so the next
    /// layout writes it.
    pub fn set_display_demand(
        &mut self,
        demand: Option<DisplayDemand>,
    ) -> flui_rendering::RenderUpdateImpact {
        let same = match (&self.display_demand, &demand) {
            (Some(held), Some(given)) => held.shares(given),
            (None, None) => true,
            _ => false,
        };
        if same {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.display_demand = demand;
        flui_rendering::RenderUpdateImpact::LAYOUT
    }

    /// Returns where the image is painted inside the box.
    pub fn placement(&self) -> ImagePlacement {
        self.placement
    }

    /// Sets where the image is painted inside the box. Paint-only.
    pub fn set_placement(
        &mut self,
        placement: ImagePlacement,
    ) -> flui_rendering::RenderUpdateImpact {
        if self.placement == placement {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.placement = placement;
        flui_rendering::RenderUpdateImpact::PAINT
    }

    /// Sets the colour blended into each image pixel by the colour blend
    /// mode (`None` paints the image's own colours). Paint-only.
    pub fn set_color(&mut self, color: Option<Color>) -> flui_rendering::RenderUpdateImpact {
        if self.color == color {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.color = color;
        flui_rendering::RenderUpdateImpact::PAINT
    }

    /// Sets how the colour combines with each image pixel, the colour being
    /// the source and the pixel the destination. Paint-only.
    pub fn set_color_blend_mode(
        &mut self,
        color_blend_mode: BlendMode,
    ) -> flui_rendering::RenderUpdateImpact {
        if self.color_blend_mode == color_blend_mode {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.color_blend_mode = color_blend_mode;
        flui_rendering::RenderUpdateImpact::PAINT
    }

    /// Sets whether each pixel's red, green and blue are replaced by their
    /// complements. The inversion applies after the colour is blended and
    /// before the opacity, as Flutter 3.50.3 applies `invertColors` after a
    /// paint's colour filter. Paint-only.
    pub fn set_invert_colors(&mut self, invert_colors: bool) -> flui_rendering::RenderUpdateImpact {
        if self.invert_colors == invert_colors {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.invert_colors = invert_colors;
        flui_rendering::RenderUpdateImpact::PAINT
    }

    /// Sets the opacity multiplied into each pixel's alpha after the colour.
    /// Values outside `0.0..=1.0` are clamped and NaN is zero, as
    /// [`PaintOpacity::new`] takes them. Paint-only.
    pub fn set_opacity(&mut self, opacity: f64) -> flui_rendering::RenderUpdateImpact {
        let opacity = PaintOpacity::new(opacity).alpha();
        if self.opacity == opacity {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.opacity = opacity;
        flui_rendering::RenderUpdateImpact::PAINT
    }

    /// Returns the sampling quality used when scaling the image.
    pub fn filter_quality(&self) -> FilterQuality {
        self.filter_quality
    }

    /// Sets the sampling quality used when scaling the image. Paint-only.
    pub fn set_filter_quality(
        &mut self,
        filter_quality: FilterQuality,
    ) -> flui_rendering::RenderUpdateImpact {
        if self.filter_quality == filter_quality {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.filter_quality = filter_quality;
        flui_rendering::RenderUpdateImpact::PAINT
    }

    /// Sets the forced logical width (`None` to derive from the image aspect).
    pub fn set_width(&mut self, width: Option<f64>) -> flui_rendering::RenderUpdateImpact {
        if self.width == width {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.width = width;
        flui_rendering::RenderUpdateImpact::LAYOUT
    }

    /// Sets the forced logical height (`None` to derive from the image aspect).
    pub fn set_height(&mut self, height: Option<f64>) -> flui_rendering::RenderUpdateImpact {
        if self.height == height {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.height = height;
        flui_rendering::RenderUpdateImpact::LAYOUT
    }

    /// Sets the image-pixels-per-logical-pixel scale. A non-finite or
    /// non-positive value is rejected (the previous scale is kept) because it
    /// would make the logical aspect source NaN or zero.
    pub fn set_scale(&mut self, scale: f64) -> flui_rendering::RenderUpdateImpact {
        if !scale.is_finite() || scale <= 0.0 || self.scale == scale {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.scale = scale;
        flui_rendering::RenderUpdateImpact::LAYOUT
    }

    /// Where one copy of the image lands inside a box of `box_size`, before
    /// any repetition, as [`Self::paint`] places it.
    ///
    /// The public, pipeline-independent form of the placement used by paint,
    /// so callers can reproduce where the content lands without a paint pass.
    /// `None` when the source size or the box is degenerate, or a centre
    /// slice lies outside the image: nothing would be painted.
    pub fn paint_rect_in(&self, box_size: Size) -> Option<Rect> {
        let pixels = self.image.as_ref().map_or(self.source_size, Image::size);
        self.placement_over(pixels).destination(
            Rect::from_xywh(0.0, 0.0, box_size.width, box_size.height),
            pixels,
            self.natural_size(),
        )
    }

    /// The placement in the coordinates of `pixels`, a decode of the
    /// source: a nine-slice's `center`, given in source pixels, scaled on
    /// each axis by the pixels' share of the source (ADR-0422 §6). A fitted
    /// placement, and a source with an empty or non-finite axis, are kept
    /// as they are.
    fn placement_over(&self, pixels: Size) -> ImagePlacement {
        let ImagePlacement::Sliced { center } = self.placement else {
            return self.placement;
        };
        let source = self.source_size();
        let usable = |extent: f64| extent.is_finite() && extent > 0.0;
        if !usable(source.width) || !usable(source.height) || pixels == source {
            return self.placement;
        }
        // Divided before multiplied, so an edge at the source's extent lands
        // exactly on the pixels' extent and the slices stay inside them.
        let x = |edge: f64| edge / source.width * pixels.width;
        let y = |edge: f64| edge / source.height * pixels.height;
        ImagePlacement::sliced(Rect::from_ltrb(
            x(center.left()),
            y(center.top()),
            x(center.right()),
            y(center.bottom()),
        ))
    }

    /// The one colour filter of every drawn region: the tint, then the
    /// inversion over its result, as Flutter 3.50.3's Impeller wraps a
    /// paint's colour filter in its inversion (`impeller/display_list/paint.cc`).
    fn color_filter(&self) -> Option<ColorFilter> {
        let invert = ColorMatrix::invert();
        match (self.color, self.invert_colors) {
            (None, false) => None,
            (Some(color), false) => Some(ColorFilter::mode(color, self.color_blend_mode)),
            (None, true) => Some(ColorFilter::matrix(invert)),
            (Some(color), true) => Some(ColorFilter::mode_then_matrix(
                color,
                self.color_blend_mode,
                invert,
            )),
        }
    }

    /// The image's logical size: source pixels divided by the scale. May
    /// overflow to infinity for a tiny scale; the placement bounds it.
    fn natural_size(&self) -> Size {
        let source = self.source_size();
        Size::new(source.width / self.scale, source.height / self.scale)
    }

    /// The box a `RenderImage` whose source is `source_size` image pixels at
    /// `scale` pixels per logical pixel takes under `folded`, the parent's
    /// constraints with its forced `width` and `height` already folded in
    /// (`BoxConstraints::tighten`): the largest size that fits while
    /// preserving the source's logical aspect ratio.
    ///
    /// [`compute_size`](Self::compute_size) sizes every layout, dry layout
    /// and intrinsic through it, and a decode that chooses its size from the
    /// constraints a layout wrote to its [`DisplayDemand`] calls it to find
    /// the box that layout took (ADR-0422 §3).
    ///
    /// A degenerate logical source (zero in either dimension) falls back to
    /// the constraints' smallest size. Natural extents larger than `f64::MAX`
    /// are bounded together, preserving the source ratio before applying
    /// constraints.
    #[must_use]
    pub fn box_size(folded: &BoxConstraints, source_size: Size, scale: f64) -> Size {
        let mut aspect = Size::new(source_size.width / scale, source_size.height / scale);
        if aspect.width.is_infinite() || aspect.height.is_infinite() {
            // Cap the magnitude, not each axis independently: the source
            // ratio remains meaningful when its natural extent exceeds f64.
            let longest = source_size.width.max(source_size.height);
            aspect = Size::new(
                (source_size.width / longest) * f64::MAX,
                (source_size.height / longest) * f64::MAX,
            );
        }
        if aspect.width <= 0.0 || aspect.height <= 0.0 {
            return folded.smallest();
        }
        folded.constrain_size_and_attempt_to_preserve_aspect_ratio(aspect)
    }

    /// The constraints the box is sized under: `constraints` with the forced
    /// `width` and `height` folded in. `tighten` clamps each forced dimension
    /// into the parent's range, so a forced size outside the parent's
    /// min/max can never commit a size that violates the incoming
    /// constraints.
    fn folded(&self, constraints: &BoxConstraints) -> BoxConstraints {
        constraints.tighten(self.width, self.height)
    }

    /// Computes the box size for the given constraints.
    ///
    /// The box size is **independent of the [`ImagePlacement`]** and of the
    /// pixels drawn: the explicit `width`/`height` are folded into the
    /// constraints, then [`box_size`](Self::box_size) takes the largest size
    /// that fits while preserving the source's aspect ratio (source size
    /// divided by `scale`). The placement only governs where the image is
    /// drawn inside this box, in [`Self::paint_rect_in`].
    ///
    /// Public so that callers can reproduce layout sizing without driving a
    /// full layout pass (tests, demos).
    pub fn compute_size(&self, constraints: &BoxConstraints) -> Size {
        Self::box_size(&self.folded(constraints), self.source_size, self.scale)
    }
}

impl Inspect for RenderImage {
    fn kind(&self) -> &'static str {
        "RenderImage"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        out.field("has_image", &self.image.is_some());
        out.field("source_size", &self.source_size());
        out.field("width", &self.width).unit(Unit::LogicalPx);
        out.field("height", &self.height).unit(Unit::LogicalPx);
        out.field("scale", &self.scale).default(&1.0_f64);
        self.placement.inspect(out);
        out.field("color", &self.color);
        out.field("color_blend_mode", &self.color_blend_mode)
            .default(&BlendMode::SrcIn);
        out.field("invert_colors", &self.invert_colors)
            .default(&false);
        out.field("opacity", &self.opacity)
            .unit(Unit::Fraction)
            .default(&1.0_f64);
        out.field("filter_quality", &self.filter_quality)
            .default(&FilterQuality::Low);
    }
}

impl RenderBox for RenderImage {
    type Arity = Leaf;
    type ParentData = BoxParentData;

    /// The default `hit_test` misses outside the size before anything else, and the type
    /// has no hit-test transform or expanded hit area (ADR-0440).
    const HIT_TEST_STAYS_IN_SIZE: bool = true;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Leaf, BoxParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        let folded = self.folded(ctx.constraints());
        let size = Self::box_size(&folded, self.source_size, self.scale);
        // Only a layout writes the demand: a dry layout or an intrinsic query
        // sizes a box nobody shows.
        if let Some(demand) = &self.display_demand {
            demand.commit(folded);
        }
        Ok(size)
    }

    /// Draws the whole of the pixels held over the rectangle the full
    /// source fills: the placement maps the natural size onto the pixels
    /// axis by axis, so a reduced decode covers what the source would.
    fn paint(&self, ctx: &mut PaintContext<'_, Leaf>) {
        // Shown, with or without pixels yet: the widget loading them raises
        // their priority (ADR-0431).
        if let Some(demand) = &self.display_demand {
            demand.note_painted();
        }
        // Nothing to draw without a source image.
        let Some(image) = self.image.as_ref() else {
            return;
        };
        // The recorder pre-translates to this node's origin, so the box is
        // local; its laid-out size comes from `ctx.size()`.
        let size = ctx.size();
        // The engine filters the image's colour before it multiplies by the
        // paint's colour, so the tint and the inversion apply first and the
        // opacity after them, as Flutter 3.50.3's Impeller draws an image with
        // a colour filter (`Canvas::DrawImageRect` defers the opacity to the
        // filter).
        let filter = self.color_filter();
        let paint = (self.opacity < 1.0 || self.filter_quality != FilterQuality::Low).then(|| {
            Paint::fill(Color::WHITE.with_opacity(self.opacity))
                .with_filter_quality(self.filter_quality)
        });
        self.placement_over(image.size()).paint(
            ctx.canvas(),
            Rect::from_xywh(0.0, 0.0, size.width, size.height),
            image,
            self.natural_size(),
            filter,
            paint.as_ref(),
        );
    }

    // Intrinsics report the size the box
    // would take with the cross-axis extent tightened. With no forced
    // width/height the min-intrinsics report 0 (the image can scale to nothing),
    // while max-intrinsics always report the aspect-preserved extent. A leaf,
    // so the `_ctx` child channel is unused.

    fn compute_min_intrinsic_width(
        &self,
        height: f64,
        _ctx: &mut flui_rendering::context::BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        if self.width.is_none() && self.height.is_none() {
            return Ok(0.0);
        }
        Ok(self
            .compute_size(&BoxConstraints::tight_for_finite(f64::INFINITY, height))
            .width)
    }

    fn compute_max_intrinsic_width(
        &self,
        height: f64,
        _ctx: &mut flui_rendering::context::BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        Ok(self
            .compute_size(&BoxConstraints::tight_for_finite(f64::INFINITY, height))
            .width)
    }

    fn compute_min_intrinsic_height(
        &self,
        width: f64,
        _ctx: &mut flui_rendering::context::BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        if self.width.is_none() && self.height.is_none() {
            return Ok(0.0);
        }
        Ok(self
            .compute_size(&BoxConstraints::tight_for_finite(width, f64::INFINITY))
            .height)
    }

    fn compute_max_intrinsic_height(
        &self,
        width: f64,
        _ctx: &mut flui_rendering::context::BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        Ok(self
            .compute_size(&BoxConstraints::tight_for_finite(width, f64::INFINITY))
            .height)
    }

    /// Dry layout is the exact box size `perform_layout` commits — both go
    /// through `compute_size`.
    fn compute_dry_layout(
        &self,
        constraints: BoxConstraints,
        _ctx: &mut flui_rendering::context::BoxDryLayoutContext<'_>,
    ) -> flui_rendering::RenderResult<Size> {
        Ok(self.compute_size(&constraints))
    }
}
