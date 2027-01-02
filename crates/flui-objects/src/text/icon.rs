//! A single icon glyph and its square share one admitted logical size.

use flui_foundation::TextDirection;
use flui_foundation::geometry::{Offset, Size};
use flui_foundation::inspect::{DebugField, Fields, Inspect, Unit, Value};
use flui_foundation::{Leaf, TextScaleProfile, TextSize, TextSizeRequest, TextSizingIntent};
use flui_painting::styling::Color;
use flui_painting::typography::{InlineSpan, TextSpan, TextStyle};
use flui_painting::{
    Canvas, Invalidation, LaidOutText, PaintValue, TextConstraints, TextPainter, TextResolvedSize,
    TextSizing, typography::TextBaseline as PainterBaseline,
};
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::context::{
    BoxDryBaselineContext, BoxDryLayoutContext, BoxIntrinsicsContext, BoxLayoutContext,
    PaintContext,
};
use flui_rendering::parent_data::BoxParentData;
use flui_rendering::pipeline::LocalRenderInvalidationHandle;
use flui_rendering::traits::{RenderBox, TextBaseline};
use flui_rendering::{RenderResult, RenderUpdateImpact, TextContextMut};

use super::live_color::LiveColor;

/// A leaf icon whose authored side resolves during measurement, even without a glyph.
#[derive(Debug)]
pub struct RenderIcon {
    side: f64,
    glyph: Option<char>,
    style: TextStyle,
    sizing: Option<TextSizing>,
    weight_adjustment: i32,
    /// Mirror the glyph horizontally about the box's centre, for an icon whose
    /// data matches the text direction under RTL.
    mirrored: bool,
    painter: TextPainter,
    glyph_offset: Offset,
    /// The colour of a glyph whose style names none, where it is read at paint, and what its alpha
    /// is multiplied by.
    live_color: LiveColor,
    opacity: f64,
    resolved_side: Option<TextResolvedSize>,
    /// `(glyph, side.to_bits())` currently installed in `painter`, so relayouts
    /// at an unchanged side skip cloning `TextStyle` and rebuilding `TextSpan`.
    applied_span: Option<(Option<char>, u64)>,
}

impl RenderIcon {
    /// Construct an icon with authored logical dimensions and optional glyph.
    ///
    /// `side` determines the glyph size, overriding the style's own. The style's
    /// sizing intent selects its growth profile, or preserves the authored side
    /// when fixed. An absent intent uses the body profile. A zero side without
    /// a glyph remains empty and requires no text-sizing answer.
    pub fn new(side: f64, glyph: Option<char>, style: TextStyle) -> Self {
        Self {
            side,
            glyph,
            style,
            sizing: None,
            weight_adjustment: 0,
            mirrored: false,
            painter: TextPainter::new()
                .with_text_direction(TextDirection::Ltr)
                .with_text_sizing(Some(TextSizing::fixed())),
            glyph_offset: Offset::ZERO,
            live_color: LiveColor::default(),
            opacity: 1.0,
            resolved_side: None,
            applied_span: None,
        }
    }

    /// Select an explicit sizing authority, or inherit the presentation's policy.
    #[must_use]
    pub fn with_text_sizing(mut self, sizing: Option<TextSizing>) -> Self {
        self.sizing = sizing;
        self
    }

    /// Apply inherited weight preferences to the glyph independently of sizing.
    #[must_use]
    pub fn with_font_weight_adjustment(mut self, adjustment: i32) -> Self {
        self.weight_adjustment = adjustment;
        self
    }

    /// Mirror the glyph horizontally about the box's centre.
    #[must_use]
    pub const fn with_mirrored(mut self, mirrored: bool) -> Self {
        self.mirrored = mirrored;
        self
    }

    /// Set the horizontal mirror, repainting when it changes. Paint-only: the
    /// box and hit-test area are symmetric, so no layout is owed.
    pub fn set_mirrored(&mut self, mirrored: bool) -> RenderUpdateImpact {
        if self.mirrored == mirrored {
            return RenderUpdateImpact::NONE;
        }
        self.mirrored = mirrored;
        RenderUpdateImpact::PAINT
    }

    /// Paint the glyph of a style that names no fill in `color`, read at each paint, with its alpha
    /// multiplied by `opacity`; a change of the colour repaints the glyph and shapes nothing
    /// (ADR-0423 §4). `None` paints it black. An opacity that is not finite leaves the colour as
    /// it is.
    pub fn set_live_color(
        &mut self,
        color: Option<PaintValue<Color>>,
        opacity: f64,
    ) -> RenderUpdateImpact {
        let opacity = if opacity.is_finite() {
            opacity.clamp(0.0, 1.0)
        } else {
            1.0
        };
        let faded = opacity != self.opacity && color.is_some();
        self.opacity = opacity;
        let impact = self.live_color.set(color);
        if faded {
            impact | RenderUpdateImpact::PAINT
        } else {
            impact
        }
    }

    fn paint_glyph(&self, glyph: LaidOutText<'_>, canvas: &mut Canvas) {
        match self.live_color.get() {
            Some(color) => {
                let alpha = f64::from(color.opacity()) * self.opacity;
                glyph.paint_with_root_color(canvas, self.glyph_offset, color.with_opacity(alpha));
            }
            None => glyph.paint(canvas, self.glyph_offset),
        }
    }

    /// Replace authored inputs while retaining this mounted render object.
    ///
    /// A style that shapes the glyph as the one before it did, such as another colour, is painted
    /// over the layout there is.
    pub fn update(
        &mut self,
        side: f64,
        glyph: Option<char>,
        style: TextStyle,
        sizing: Option<TextSizing>,
        weight_adjustment: i32,
    ) -> RenderUpdateImpact {
        let alike = self.side == side
            && self.glyph == glyph
            && self.sizing == sizing
            && self.weight_adjustment == weight_adjustment;
        // Taken where it is equal too: an equal sizing may be of another owner.
        self.sizing = sizing;
        if alike && self.style == style {
            return RenderUpdateImpact::NONE;
        }
        let shapes_alike = alike && self.style.layout_affecting_eq(&style);
        self.side = side;
        self.glyph = glyph;
        self.style = style;
        self.weight_adjustment = weight_adjustment;
        self.applied_span = None;
        let laid_out = self.resolved_side.as_ref().map(TextResolvedSize::value);
        let Some(side) = laid_out.filter(|_| shapes_alike) else {
            return RenderUpdateImpact::LAYOUT;
        };
        let impact = match self.painter.set_text(self.glyph_span(side)) {
            Invalidation::None => RenderUpdateImpact::NONE,
            Invalidation::Paint => RenderUpdateImpact::PAINT,
            Invalidation::Layout => RenderUpdateImpact::LAYOUT,
        };
        self.applied_span = Some((self.glyph, side.to_bits()));
        impact
    }

    fn resolve_side(&self, text: &TextContextMut<'_>) -> RenderResult<Option<TextResolvedSize>> {
        if self.glyph.is_none() && self.side == 0.0 {
            return Ok(None);
        }
        let size = TextSize::try_new(self.side)
            .map_err(|_| flui_painting::TextLayoutError::InvalidFontSize { size: self.side })?;
        let profile = if let Some(TextSizingIntent::Profile(profile)) = self.style.sizing() {
            profile
        } else {
            TextScaleProfile::Body
        };
        let fixed = TextSizing::fixed();
        let sizing = if self.style.sizing() == Some(TextSizingIntent::Fixed) {
            Some(&fixed)
        } else {
            self.sizing.as_ref()
        };
        Ok(Some(
            text.resolve_size(TextSizeRequest { size, profile }, sizing)?,
        ))
    }

    /// Committed layout witness for the current glyph, if a glyph is set and laid out.
    fn shown(&self) -> Option<LaidOutText<'_>> {
        self.resolved_side.as_ref().and(self.painter.as_laid_out())
    }

    fn glyph_span(&self, side: f64) -> Option<InlineSpan> {
        self.glyph.map(|glyph| {
            let style = self.style.clone().with_font_size(side);
            TextSpan::styled(flui_painting::typography::SharedText::from(glyph), style).into()
        })
    }

    fn glyph_painter(&self, side: f64) -> TextPainter {
        let mut painter = TextPainter::new()
            .with_text_direction(TextDirection::Ltr)
            .with_text_sizing(Some(TextSizing::fixed()));
        painter.set_font_weight_adjustment(self.weight_adjustment);
        painter.set_text(self.glyph_span(side));
        painter
    }

    /// Where a box of `size` has the line of its glyph, laid out by `glyph`: centred, and as much
    /// lower as a line of the face that draws it has it, where that is not the face the line is of.
    fn glyph_offset(size: Size, glyph: LaidOutText<'_>) -> Offset {
        let line = glyph.size();
        Offset::new(
            (size.width - line.width.min(size.width)) * 0.5,
            (size.height - line.height.min(size.height)) * 0.5 + glyph.first_glyph_drop(),
        )
    }

    /// The `baseline` of a glyph painted at `offset`. The ideographic one is the foot of the line,
    /// whichever face the glyph is of, so it stays where the glyph moves in the line.
    fn glyph_baseline(glyph: LaidOutText<'_>, offset: Offset, baseline: TextBaseline) -> f64 {
        let (kind, still) = match baseline {
            TextBaseline::Alphabetic => (PainterBaseline::Alphabetic, 0.0),
            TextBaseline::Ideographic => (PainterBaseline::Ideographic, glyph.first_glyph_drop()),
        };
        glyph.compute_distance_to_actual_baseline(kind) + offset.dy - still
    }
}

impl Inspect for RenderIcon {
    fn kind(&self) -> &'static str {
        "RenderIcon"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        out.field("side", &self.side).unit(Unit::LogicalPx);
        out.field("live_color", &self.live_color.get());
        if let Some(glyph) = self.glyph {
            out.field("text", &*glyph.encode_utf8(&mut [0; 4]));
        }
        #[expect(
            deprecated,
            reason = "TextStyle is a many-field record with no typed value"
        )]
        out.value("style", Value::Debug(DebugField::new(&self.style)));
    }
}

impl RenderBox for RenderIcon {
    type Arity = Leaf;
    type ParentData = BoxParentData;

    /// The default `hit_test` misses outside the size before anything else, and the type
    /// has no hit-test transform or expanded hit area (ADR-0440).
    const HIT_TEST_STAYS_IN_SIZE: bool = true;

    fn attach(&mut self, handle: LocalRenderInvalidationHandle) {
        self.live_color.attach(&handle);
    }

    fn detach(&mut self) {
        self.live_color.detach();
    }

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Leaf, BoxParentData>,
    ) -> RenderResult<Size> {
        // What a layout that fails or unwinds leaves is not shown (`shown`), whatever the painter
        // still holds; one that ends as the last did keeps its shaping. Dry and intrinsic queries
        // leave the committed painter untouched.
        self.glyph_offset = Offset::ZERO;
        self.resolved_side = None;
        let constraints = *ctx.constraints();
        let mut text = ctx.text()?;
        let resolved_side = self.resolve_side(&text)?;
        let side = resolved_side.as_ref().map_or(0.0, TextResolvedSize::value);
        let size = constraints.constrain(Size::new(side, side));
        let span_key = (self.glyph, side.to_bits());
        if self.applied_span != Some(span_key) {
            self.painter.set_text(self.glyph_span(side));
            self.applied_span = Some(span_key);
        }
        self.painter
            .set_font_weight_adjustment(self.weight_adjustment);
        if self.glyph.is_some() {
            let laid = text.measurement().layout_checked(
                &mut self.painter,
                TextConstraints::of_width(0.0, size.width),
            )?;
            self.glyph_offset = Self::glyph_offset(size, laid);
        }
        // The committed square also owns its answer when no glyph is painted.
        self.resolved_side = resolved_side;
        Ok(size)
    }

    fn compute_dry_layout(
        &self,
        constraints: BoxConstraints,
        ctx: &mut BoxDryLayoutContext<'_>,
    ) -> RenderResult<Size> {
        let side = self
            .resolve_side(&ctx.text()?)?
            .as_ref()
            .map_or(0.0, TextResolvedSize::value);
        Ok(constraints.constrain(Size::new(side, side)))
    }

    fn compute_min_intrinsic_width(
        &self,
        _height: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> RenderResult<f64> {
        Ok(self
            .resolve_side(&ctx.text()?)?
            .as_ref()
            .map_or(0.0, TextResolvedSize::value))
    }

    fn compute_max_intrinsic_width(
        &self,
        _height: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> RenderResult<f64> {
        Ok(self
            .resolve_side(&ctx.text()?)?
            .as_ref()
            .map_or(0.0, TextResolvedSize::value))
    }

    fn compute_min_intrinsic_height(
        &self,
        _width: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> RenderResult<f64> {
        Ok(self
            .resolve_side(&ctx.text()?)?
            .as_ref()
            .map_or(0.0, TextResolvedSize::value))
    }

    fn compute_max_intrinsic_height(
        &self,
        _width: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> RenderResult<f64> {
        Ok(self
            .resolve_side(&ctx.text()?)?
            .as_ref()
            .map_or(0.0, TextResolvedSize::value))
    }

    fn compute_dry_baseline(
        &self,
        constraints: BoxConstraints,
        baseline: TextBaseline,
        ctx: &mut BoxDryBaselineContext<'_>,
    ) -> RenderResult<Option<f64>> {
        let mut text = ctx.text()?;
        let resolved_side = self.resolve_side(&text)?;
        let side = resolved_side.as_ref().map_or(0.0, TextResolvedSize::value);
        if self.glyph.is_none() {
            return Ok(None);
        }
        let size = constraints.constrain(Size::new(side, side));
        let mut painter = self.glyph_painter(side);
        let laid = text
            .measurement()
            .layout_checked(&mut painter, TextConstraints::of_width(0.0, size.width))?;
        Ok(Some(Self::glyph_baseline(
            laid,
            Self::glyph_offset(size, laid),
            baseline,
        )))
    }

    fn compute_distance_to_actual_baseline(
        &self,
        baseline: TextBaseline,
    ) -> RenderResult<Option<f64>> {
        Ok(self
            .shown()
            .map(|glyph| Self::glyph_baseline(glyph, self.glyph_offset, baseline)))
    }

    fn paint(&self, ctx: &mut PaintContext<'_, Leaf>) {
        if let Some(glyph) = self.shown() {
            if self.mirrored {
                // Flip about the box's vertical centre: x -> width - x.
                let size = ctx.size();
                let canvas = ctx.canvas();
                canvas.save();
                canvas.translate(size.width, 0.0);
                canvas.scale(-1.0, 1.0);
                self.paint_glyph(glyph, canvas);
                canvas.restore();
            } else {
                self.paint_glyph(glyph, ctx.canvas());
            }
        }
    }
}
