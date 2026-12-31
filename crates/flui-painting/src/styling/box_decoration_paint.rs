//! How a [`BoxDecoration`] records itself: [`BoxDecoration::paint`] draws,
//! in order, outer shadows, the background (colour or gradient), the image,
//! inset shadows and the border, each resolved against the concrete paint rect;
//! [`BoxDecoration::hit_test`] answers against the same silhouette.
//!
//! Nothing is rasterized here: the commands go into the canvas's display
//! list.

use std::sync::atomic::{AtomicBool, Ordering};

use crate::{
    paint::{Clip, ClipOp, Paint, Path, PathOp, Shader},
    styling::{
        Border, BorderRadius, BoxDecoration, Color, FillAndBorder, Gradient, ResolvedBorder,
    },
};
use flui_foundation::geometry::{Circle, DevicePixelRatio, Offset, Point, RRect, Rect};

use super::box_shadow_paint::{
    CastShape, circle_rrect, paint_inset_shadow, paint_outer_shadow, shadow_outset,
};
use super::broken_border::{paint_broken_border, ring_paint, stroke};
use super::resolved_border::ResolvedSide;
use crate::canvas::Canvas;
use crate::display_list::EdgePlacement;

/// Whether the "`border_radius` ignored on `BoxShape::Circle`" warning was given
/// (see `resolve_silhouette` below).
///
/// `resolve_silhouette` runs from `BoxDecoration::paint` on every frame AND
/// from `BoxDecoration::hit_test` on every pointer event, so an ungated
/// `tracing::warn!` here would spam at frame-and-input rate for any
/// decoration that keeps a mismatched `border_radius` set across rebuilds
/// (e.g. an `AnimatedContainer` interpolating other fields). This is a
/// static-misconfiguration notice, not a per-event diagnostic, so one notice
/// in the process's lifetime is its useful frequency.
static WARNED_CIRCLE_BORDER_RADIUS: AtomicBool = AtomicBool::new(false);

/// Whether this call is the first to give the warning `given` records.
///
/// Recorded before the caller emits the event: a `tracing` subscriber is the application's
/// code, and one that panics or paints a decoration of its own finds the notice given.
/// `std::sync::Once` would be poisoned by the first and wait for itself in the second.
fn first_to_warn(given: &AtomicBool) -> bool {
    !given.swap(true, Ordering::Relaxed)
}

/// The decoration's resolved silhouette: the one shape used for the
/// background fill, the shadow cast, the border, hit testing and, for a round
/// one, the clip of the image.
///
/// Resolved once per paint/hit-test call (`resolve_silhouette`) rather
/// than re-derived at each paint site. Resolving once is what keeps
/// those sites from disagreeing about the shape, and it also means the
/// `border_radius`-on-circle conflict is detected in one place rather
/// than at every site that would have re-derived it. The warning itself
/// fires at most once per process ([`WARNED_CIRCLE_BORDER_RADIUS`]).
enum Silhouette {
    /// `BoxShape::Rectangle`, no border radius. Carries no payload: the
    /// plain paint rect is already in scope as the outer `rect`
    /// parameter at every call site that matches on this variant.
    Rect,
    /// `BoxShape::Rectangle` with a border radius.
    RRect(RRect),
    /// `BoxShape::Circle`, inscribed in the rect's shorter side.
    Circle(Circle<f64>),
}

impl Silhouette {
    /// The silhouette as one rounded rect, `rect` being the paint rect it was resolved against.
    fn rrect(&self, rect: Rect<f64>) -> RRect {
        match self {
            Self::Rect => RRect::from_rect(rect),
            Self::RRect(rrect) => *rrect,
            Self::Circle(circle) => circle_rrect(*circle),
        }
    }

    /// The shape of an outer shadow whose edges `spread` moves out: a circle stays one, a box
    /// follows the CSS curve ([`shadow_outset`]).
    fn shadow_shape(&self, rect: Rect<f64>, spread: f64) -> CastShape {
        match self {
            Self::Circle(circle) => {
                CastShape::Circle(Circle::new(circle.center, circle.radius + spread))
            }
            Self::Rect | Self::RRect(_) => {
                CastShape::RRect(shadow_outset(&self.rrect(rect), spread))
            }
        }
    }

    /// The silhouette inside the band `border` paints, where an inset shadow is cast.
    fn padding_box(&self, rect: Rect<f64>, border: Option<&ResolvedBorder>) -> RRect {
        let outer = self.rrect(rect);
        match border {
            Some(border) => border.inner_edge(&outer),
            None => outer,
        }
    }
}

/// Resolves `decoration`'s silhouette against `rect`.
///
/// `BoxShape::Circle` wins over `border_radius` unconditionally — the
/// combination is a misconfiguration. A `debug_assert!` here would make "the circle wins in
/// release" an untestable claim in every build profile that runs with
/// assertions on (this crate's own test suite included), so this warns
/// via `tracing` instead — testable in every profile — and paints the
/// circle regardless. The warn fires at most once per process
/// ([`WARNED_CIRCLE_BORDER_RADIUS`]): this function is called from both
/// `BoxDecoration::paint` (every frame) and `BoxDecoration::hit_test`
/// (every pointer event), and an ungated warn would spam at that rate.
fn resolve_silhouette(rect: Rect<f64>, decoration: &BoxDecoration) -> Silhouette {
    if decoration.shape.is_circle() {
        if decoration.border_radius.is_some() && first_to_warn(&WARNED_CIRCLE_BORDER_RADIUS) {
            tracing::warn!(
                "BoxDecoration: `border_radius` is ignored when `shape` is \
                 `BoxShape::Circle`; the circle wins (this warn fires once \
                 per process)"
            );
        }
        let radius = rect.shortest_side() / 2.0;
        return Silhouette::Circle(Circle::new(rect.center(), radius));
    }
    match decoration_rrect(rect, decoration) {
        Some(rrect) => Silhouette::RRect(rrect),
        None => Silhouette::Rect,
    }
}

/// How a decoration is rasterized, as opposed to what it depicts.
///
/// Separate from [`BoxDecoration`] on purpose: that type describes an
/// appearance and is serializable, while this is a rendering-quality hint the
/// render object owns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct DecorationPaintOptions {
    /// Whether the decoration's solid-colour background is anti-aliased.
    ///
    /// `true` by default. Turning it
    /// off is for a box whose edges are already pixel-aligned, where the
    /// feathered edge is a blur rather than a smoothing.
    ///
    /// **Reaches the colour fill only.** Borders, shadows, images and
    /// gradient backgrounds keep the default: only a plain colour box
    /// exposes the option. Stated at the call site in `BoxDecoration::paint`.
    pub anti_alias: bool,
}

impl Default for DecorationPaintOptions {
    fn default() -> Self {
        Self { anti_alias: true }
    }
}

impl DecorationPaintOptions {
    /// Options with `anti_alias` set to `value`.
    #[must_use]
    pub const fn with_anti_alias(value: bool) -> Self {
        Self { anti_alias: value }
    }
}
impl BoxDecoration {
    /// The rect [`Self::paint`] stays in when it paints into `rect` at `ratio`: `rect`, moved out by
    /// what of its border lies outside. `None` where the decoration may reach further: an outer
    /// shadow, a border side that reaches in past the opposite edge, or any image, one that stays in
    /// the box too.
    #[must_use]
    pub fn ink_bounds(&self, rect: Rect<f64>, ratio: DevicePixelRatio) -> Option<Rect<f64>> {
        self.ink_bounds_under(self.border.as_ref(), rect, ratio)
    }

    /// As [`Self::ink_bounds`], for [`Self::paint_with`] of `parts`.
    #[must_use]
    pub fn ink_bounds_with(
        &self,
        parts: &FillAndBorder,
        rect: Rect<f64>,
        ratio: DevicePixelRatio,
    ) -> Option<Rect<f64>> {
        self.ink_bounds_under(parts.border.as_ref(), rect, ratio)
    }

    fn ink_bounds_under(
        &self,
        border: Option<&Border>,
        rect: Rect<f64>,
        ratio: DevicePixelRatio,
    ) -> Option<Rect<f64>> {
        let mut shadows = self.box_shadow.iter().flatten();
        if shadows.any(|shadow| !shadow.inset) || !self.image_layers().is_empty() {
            return None;
        }
        if let Some(border) = border {
            let border = border.resolve(ratio);
            let [left, top, right, bottom] = border.sides();
            let across = left.inside() <= rect.width() && right.inside() <= rect.width();
            let down = top.inside() <= rect.height() && bottom.inside() <= rect.height();
            if !(across && down) {
                return None;
            }
            return Some(border.outer_edge(&RRect::from_rect(rect)).rect);
        }
        Some(rect)
    }

    /// Paints this decoration into `rect` on `canvas` in this order:
    /// outer shadows, then background color/gradient, then the decoration
    /// image, then inset shadows (clipped to the padding box), then the border, whose widths
    /// are resolved at `ratio` (ADR-0425 §5).
    pub fn paint(
        &self,
        canvas: &mut Canvas,
        rect: Rect<f64>,
        ratio: DevicePixelRatio,
        options: DecorationPaintOptions,
    ) {
        self.paint_parts(
            self.color,
            self.border.as_ref(),
            canvas,
            rect,
            ratio,
            options,
        );
    }

    /// Paints this decoration with `parts` in place of its own colour and border, and allocates
    /// nothing for the exchange: a box whose fill and border change apart from the rest of its
    /// decoration.
    pub fn paint_with(
        &self,
        parts: &FillAndBorder,
        canvas: &mut Canvas,
        rect: Rect<f64>,
        ratio: DevicePixelRatio,
        options: DecorationPaintOptions,
    ) {
        self.paint_parts(
            Some(parts.fill),
            parts.border.as_ref(),
            canvas,
            rect,
            ratio,
            options,
        );
    }

    fn paint_parts(
        &self,
        color: Option<Color>,
        border: Option<&Border>,
        canvas: &mut Canvas,
        rect: Rect<f64>,
        ratio: DevicePixelRatio,
        options: DecorationPaintOptions,
    ) {
        let decoration = self;
        let silhouette = resolve_silhouette(rect, decoration);
        // The border at the presentation's ratio (ADR-0425 §5): the inset shadow's padding
        // edge and the band the border paints are one width.
        let border = border.map(|border| border.resolve(ratio));

        // 1. Outer shadows (behind everything). Inset shadows paint after the
        //    background and decoration image, below the border (CSS Backgrounds 3).
        if let Some(shadows) = &decoration.box_shadow {
            for shadow in shadows {
                if shadow.inset {
                    continue;
                }
                let cast = silhouette.shadow_shape(rect, shadow.spread_radius);
                paint_outer_shadow(canvas, cast, shadow);
            }
        }

        // 2. Background: a gradient wins over a flat color.
        //
        // A background covering no area is not recorded at all (false when
        // EITHER dimension is zero). One decoration painter serves both
        // `ColoredBox` and `DecoratedBox`, so the guard goes on the FILL
        // instead of the caller: for `DecoratedBox` it drops a
        // command that covers zero pixels either way. The border, shadows and
        // image below are deliberately outside it — a border on a degenerate box
        // still draws lines, and skipping the whole decoration would lose them.
        //
        // The test is `== 0`, not `<= 0`. A rect whose min exceeds its max is
        // INVERTED, not empty, and this module deliberately normalizes those
        // through `shortest_side`'s `.abs()`, so an inverted 100x100 resolves to
        // the same r=50 circle an upright one gives. A signed test would have
        // swallowed that whole case.
        let paints_no_area = rect.width() == 0.0 || rect.height() == 0.0;
        if paints_no_area {
            // fall through to the border/shadow/image passes
        } else if let Some(gradient) = decoration.gradient.as_deref() {
            // Circle dispatch narrows the radius before constructing shader bounds.
            // Resolve alignments in the decoration rect, but validate in that same
            // bounds-local domain the engine uses for the silhouette.
            #[expect(
                clippy::cast_possible_truncation,
                reason = "match engine circle dispatch"
            )]
            let shader_bounds = match &silhouette {
                Silhouette::Circle(circle) => {
                    let radius = circle.radius as f32;
                    Rect::from_xywh(
                        circle.center.x - f64::from(radius),
                        circle.center.y - f64::from(radius),
                        f64::from(radius * 2.0),
                        f64::from(radius * 2.0),
                    )
                }
                Silhouette::RRect(rrect) => rrect.bounding_rect(),
                Silhouette::Rect => rect,
            };
            let gradient = if let Some((raw, bounded)) = decoration.gradient_fallback()
                && raw == gradient
                && !crate::styling::valid_bounds(gradient, rect, shader_bounds)
            {
                bounded
            } else {
                gradient
            };
            // One shader paint for every silhouette, handed to whichever
            // rect/rrect/circle draw the shape needs.
            // The fill colour is opaque: its alpha scales the shader's
            // colours.
            //
            // Deliberately NOT `options.anti_alias`: the flag is a `ColoredBox`
            // parameter and a `ColoredBox` has no gradient, so it has no
            // defined meaning here; the shader paint keeps `Paint`'s default.
            let paint = Paint::fill(Color::WHITE).with_shader(resolve_gradient(gradient, rect));
            match &silhouette {
                Silhouette::Circle(circle) => {
                    canvas.draw_circle(circle.center, circle.radius, &paint);
                }
                Silhouette::RRect(rrect) => canvas.draw_rrect(*rrect, &paint),
                Silhouette::Rect => canvas.draw_rect(rect, &paint),
            }
        } else if let Some(color) = color {
            // `options.anti_alias` reaches THIS arm — the solid colour fill — and
            // nothing else.
            //
            // Not the border, shadow or image: the flag is a `ColoredBox`
            // parameter and a `ColoredBox` has none of those, so nothing defines
            // what they should do when it is off.
            //
            // Not the gradients either: a gradient-filled `ColoredBox` does not
            // exist — the widget is colour-only — so the only reachable case is a
            // `DecoratedBox` gradient, which has no anti-alias knob.
            let paint = Paint::fill(color).with_anti_alias(options.anti_alias);
            match &silhouette {
                Silhouette::Circle(circle) => {
                    canvas.draw_circle(circle.center, circle.radius, &paint);
                }
                Silhouette::RRect(rrect) => canvas.draw_rrect(*rrect, &paint),
                Silhouette::Rect => canvas.draw_rect(rect, &paint),
            }
        }

        // 3. Decoration image (above the background, below the border).
        //
        // The image is clipped to the decoration's shape. A circle's clip is the
        // circle's path, which the backend resolves as an exact distance field
        // where the circle stands, as it draws the fill; a rounded rectangle of the
        // same bounds would be fitted to the device grid beside it (ADR-0425 §4).
        // `save` and `restore` scope it, so the border painted afterwards is
        // untouched.
        let layers = decoration.image_layers();
        if !layers.is_empty() {
            match &silhouette {
                Silhouette::Circle(circle) => {
                    canvas.save();
                    canvas.clip_path_with(
                        &Path::circle(circle.center, circle.radius),
                        ClipOp::Intersect,
                        Clip::AntiAlias,
                    );
                    paint_image_layers(canvas, rect, layers);
                    canvas.restore();
                }
                // The clip is fitted to the device grid with the fill of the same shape.
                Silhouette::RRect(rrect) if !rrect.is_rect() => {
                    canvas.save();
                    canvas.clip_rrect_with(*rrect, ClipOp::Intersect, Clip::AntiAlias);
                    paint_image_layers(canvas, rect, layers);
                    canvas.restore();
                }
                Silhouette::RRect(_) | Silhouette::Rect => {
                    paint_image_layers(canvas, rect, layers);
                }
            }
        }

        // A renderer fits the bounds a shader fills, a circle's too, and leaves a circle of one
        // colour where it stands (ADR-0425 §4). What ends where the fill does goes with it.
        let edges = match &silhouette {
            Silhouette::Circle(_) if decoration.gradient.is_none() => EdgePlacement::AsRecorded,
            _ => EdgePlacement::DeviceGrid,
        };

        // 3.5. Inset shadows (inside the padding edge, above background and image,
        //      below the border; CSS Backgrounds 3 §7.1.1).
        if let Some(shadows) = &decoration.box_shadow {
            for shadow in shadows {
                if !shadow.inset {
                    continue;
                }
                if border.is_some_and(|border| border.non_finite) {
                    canvas.refuse_non_finite_draw();
                    continue;
                }
                let padding_box = silhouette.padding_box(rect, border.as_ref());
                paint_inset_shadow(canvas, padding_box, edges, shadow);
            }
        }

        // 4. Border (on top).
        if let Some(border) = &border {
            let shader = decoration
                .border_gradient
                .as_deref()
                .map(|gradient| resolve_gradient(gradient, rect));
            let shader = shader.as_ref();
            match &silhouette {
                Silhouette::Circle(circle) => {
                    paint_circle_border(canvas, *circle, edges, border, shader);
                }
                Silhouette::RRect(rrect) => {
                    paint_border(canvas, rect, Some(*rrect), border, shader);
                }
                Silhouette::Rect => paint_border(canvas, rect, None, border, shader),
            }
        }
    }

    /// Hit test against the decoration's geometry: inside the circle when
    /// `shape` is `BoxShape::Circle`, inside the rounded rect when a
    /// border radius is set, inside the plain rect otherwise.
    #[must_use]
    pub fn hit_test(&self, rect: Rect<f64>, position: Offset<f64>) -> bool {
        let decoration = self;
        let point = Point::new(position.dx, position.dy);
        if !rect.contains(point) {
            return false;
        }
        match resolve_silhouette(rect, decoration) {
            Silhouette::Circle(circle) => circle.contains(point),
            Silhouette::RRect(rrect) => rrect.contains(point),
            Silhouette::Rect => true,
        }
    }
}

/// The decoration's rounded rect, when a border radius is set.
fn decoration_rrect(rect: Rect<f64>, decoration: &BoxDecoration) -> Option<RRect> {
    decoration
        .border_radius
        .map(|radius| fitted_rrect(rect, radius))
}

/// `rect` with the corners `radius` authors as they are drawn: a corner without a positive radius
/// on both axes is square, and radii that overlap shrink together ([`RRect::normalized`]).
///
/// Fitted once, before anything is derived from the shape. A border's inner edge, a padding box
/// and a shadow's silhouette are computed from the radii the fill is drawn with; from the
/// authored ones, each would be fitted by a factor of its own and leave the outer curve. A rect
/// or a radius that is not finite stays as authored, for the canvas to refuse.
pub(super) fn fitted_rrect(rect: Rect<f64>, radius: BorderRadius) -> RRect {
    let authored = RRect::from_rect_and_corners(
        rect,
        radius.top_left,
        radius.top_right,
        radius.bottom_right,
        radius.bottom_left,
    );
    if authored.is_finite() {
        authored.normalized()
    } else {
        authored
    }
}

/// Paints the border of a circle, inside its fill but for what of it is aligned outside.
///
/// A uniform border is a circle stroked half its width inside its outer edge, which is the fill's
/// moved out by what of the width lies outside. A width that takes that line to the centre is a
/// full disc in the border colour; a wider one would need a stroke centre of negative radius, and
/// at zero it would paint a disc outside the fill, so it paints nothing.
///
/// Sides that differ are one [`BorderBand`](crate::BorderBand), whose edges are placed as the fill's, at `edges`.
fn paint_circle_border(
    canvas: &mut Canvas,
    circle: Circle<f64>,
    edges: EdgePlacement,
    border: &ResolvedBorder,
    shader: Option<&Shader>,
) {
    if border.non_finite {
        canvas.refuse_non_finite_draw();
        return;
    }
    if !border.sides().into_iter().any(ResolvedSide::paints) {
        return;
    }
    let shape = circle_rrect(circle);
    let is_broken = border.is_broken(&shape);
    if let Some(side) = border.uniform_side() {
        let width = side.logical();
        let outer = circle.radius + side.outside();
        if width > outer * 2.0 {
            return;
        }
        let radius = outer - width / 2.0;
        let paint = if is_broken {
            ring_paint(side, radius * std::f64::consts::TAU, shader)
        } else {
            stroke(side, shader)
        };
        canvas.draw_circle(circle.center, radius, &paint);
        return;
    }
    if is_broken {
        paint_broken_border(canvas, &shape, border, shader);
        return;
    }
    if let Some(shader) = shader {
        // As the band below, it stands where its fill does: a ring is fitted to the grid, and a path
        // is not.
        if edges == EdgePlacement::AsRecorded {
            let outer = Path::from_rrect(border.outer_edge(&shape));
            let hole = border.inner_edge(&shape);
            let ring = if hole.rect.width() > 0.0 && hole.rect.height() > 0.0 {
                outer.op(&Path::from_rrect(hole), PathOp::Difference)
            } else {
                Some(outer)
            };
            if let Some(ring) = ring {
                canvas.draw_path(&ring, &shaded(shader));
            }
        } else {
            paint_ring(canvas, &shape, border, &shaded(shader));
        }
        return;
    }
    let mut band = border.band(&shape);
    band.edges = edges;
    canvas.draw_border(band);
}

/// Resolves an alignment-relative [`Gradient`] into a pixel-space
/// [`Shader`] for the given rect. Alignment is the (-1,-1)..(1,1)
/// space over the rect; the radial radius is a fraction of the
/// shortest side.
#[must_use]
pub(crate) fn resolve_gradient(gradient: &Gradient, rect: Rect<f64>) -> Shader {
    let center = rect.center();
    let half_w = rect.width() / 2.0;
    let half_h = rect.height() / 2.0;
    let at = |alignment: crate::Alignment| {
        Offset::new(
            center.x + alignment.x * half_w,
            center.y + alignment.y * half_h,
        )
    };

    match gradient {
        Gradient::Linear(linear) => Shader::LinearGradient {
            from: at(linear.begin),
            to: at(linear.end),
            ramp: linear.ramp.clone(),
            tile_mode: linear.tile_mode,
        },
        Gradient::Radial(radial) => Shader::RadialGradient {
            center: at(radial.center),
            radius: radial.radius * half_w.min(half_h) * 2.0,
            ramp: radial.ramp.clone(),
            tile_mode: radial.tile_mode,
            focal: radial.focal.map(at),
            focal_radius: radial
                .focal_radius
                .map(|radius| radius * half_w.min(half_h) * 2.0),
        },
        Gradient::Sweep(sweep) => Shader::SweepGradient {
            center: at(sweep.center),
            ramp: sweep.ramp.clone(),
            tile_mode: sweep.tile_mode,
            start_angle: sweep.start_angle,
            end_angle: sweep.end_angle,
        },
    }
}

/// A decoration's image layers: one is painted as it is; a lerp's blend is
/// painted into a layer of its own, the first image over nothing and each
/// next one added to it (`Plus`), so the shares, which add up to one, cover the
/// box as fully as one opaque image does.
fn paint_image_layers(
    canvas: &mut Canvas,
    rect: Rect<f64>,
    layers: &[crate::styling::DecorationImage],
) {
    use crate::paint::BlendMode;
    if let [image] = layers {
        paint_decoration_image(canvas, rect, image, BlendMode::SrcOver);
        return;
    }
    canvas.save_layer(Some(rect), &Paint::default());
    for (index, image) in layers.iter().enumerate() {
        let blend = if index == 0 {
            BlendMode::SrcOver
        } else {
            BlendMode::Plus
        };
        paint_decoration_image(canvas, rect, image, blend);
    }
    canvas.restore();
}

/// Source cropping and logical tile placement share the fitted image contract.
fn paint_decoration_image(
    canvas: &mut Canvas,
    rect: Rect<f64>,
    image: &crate::styling::DecorationImage,
    blend: crate::paint::BlendMode,
) {
    use crate::{BoxFit, ImagePlacement};
    use flui_foundation::geometry::Size;
    // A decoration image is drawn at one logical pixel per decoded pixel.
    let natural = Size::new(
        f64::from(image.image.width()),
        f64::from(image.image.height()),
    );
    let placement = ImagePlacement::Fitted {
        fit: image.fit.unwrap_or(BoxFit::ScaleDown),
        alignment: image.alignment,
        repeat: image.repeat,
    };
    let paint = (image.opacity < 1.0
        || blend != crate::paint::BlendMode::SrcOver
        || image.filter_quality != crate::paint::FilterQuality::Low)
        .then(|| Paint {
            blend_mode: blend,
            filter_quality: image.filter_quality,
            ..Paint::fill(Color::WHITE.with_opacity(image.opacity))
        });
    placement.paint(
        canvas,
        rect,
        &image.image,
        natural,
        image.color_filter,
        paint.as_ref(),
    );
}

/// The border, on top of everything, at the widths `border` resolved (ADR-0425 §5).
///
/// Each band lies inside the shape's edge but for what of its width is aligned outside
/// ([`BorderSide::stroke_align`](crate::styling::BorderSide::stroke_align)): its inner edge is the
/// outer edge moved by the resolved width, a whole number of device pixels, so the engine fits
/// the two edges of every band that many pixels apart. A uniform border, and one under a radius
/// whose painted sides share one colour, is one ring (`draw_drrect`) between
/// [`ResolvedBorder::outer_edge`] and [`ResolvedBorder::inner_edge`]. One whose sides differ in
/// colour under a radius, or where two of them meet in a corner, is one [`BorderBand`](crate::BorderBand). The rest,
/// straight sides that share no corner or their colour, are filled rectangles, the cheapest draw.
/// `rrect`'s radii are already fitted ([`fitted_rrect`]).
///
/// `pub(crate)`: also reused by `TableBorder::paint` for `TableBorder`'s outer edge, so the
/// split is written once.
pub(crate) fn paint_border(
    canvas: &mut Canvas,
    rect: Rect<f64>,
    rrect: Option<RRect>,
    border: &ResolvedBorder,
    shader: Option<&Shader>,
) {
    if border.non_finite {
        canvas.refuse_non_finite_draw();
        return;
    }
    if !border.sides().into_iter().any(ResolvedSide::paints) {
        return;
    }
    let shape = rrect.unwrap_or_else(|| RRect::from_rect(rect));
    if border.is_broken(&shape) {
        paint_broken_border(canvas, &shape, border, shader);
        return;
    }
    if let Some(shader) = shader {
        paint_ring(canvas, &shape, border, &shaded(shader));
        return;
    }
    let one_ring = rrect.is_some() || border.uniform_side().is_some();
    if one_ring && let Some(color) = border.shared_color() {
        paint_ring(canvas, &shape, border, &Paint::fill(color));
        return;
    }
    if !shape.is_rect() || border.has_joint() {
        canvas.draw_border(border.band(&shape));
        return;
    }
    let [left, top, right, bottom] = border.sides();
    let (l, t, r, b) = (
        left.logical(),
        top.logical(),
        right.logical(),
        bottom.logical(),
    );
    let rect = border.outer_edge(&shape).rect;
    let (x0, y0, x1, y1) = (rect.min.x, rect.min.y, rect.max.x, rect.max.y);
    if top.paints() {
        canvas.draw_rect(Rect::from_ltrb(x0, y0, x1, y0 + t), &Paint::fill(top.color));
    }
    if bottom.paints() {
        canvas.draw_rect(
            Rect::from_ltrb(x0, y1 - b, x1, y1),
            &Paint::fill(bottom.color),
        );
    }
    if left.paints() {
        canvas.draw_rect(
            Rect::from_ltrb(x0, y0 + t, x0 + l, y1 - b),
            &Paint::fill(left.color),
        );
    }
    if right.paints() {
        canvas.draw_rect(
            Rect::from_ltrb(x1 - r, y0 + t, x1, y1 - b),
            &Paint::fill(right.color),
        );
    }
}

/// The band between the outer and the inner edge of `border` about `shape`, whole.
fn paint_ring(canvas: &mut Canvas, shape: &RRect, border: &ResolvedBorder, paint: &Paint) {
    canvas.draw_drrect(border.outer_edge(shape), border.inner_edge(shape), paint);
}

fn shaded(shader: &Shader) -> Paint {
    Paint::fill(Color::WHITE).with_shader(shader.clone())
}
