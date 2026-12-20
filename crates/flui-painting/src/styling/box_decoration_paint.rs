//! How a [`BoxDecoration`] records itself: [`BoxDecoration::paint`] draws,
//! in order, outer shadows, the background (colour or gradient), the image,
//! inset shadows and the border, each resolved against the concrete paint rect;
//! [`BoxDecoration::hit_test`] answers against the same silhouette.
//!
//! Nothing is rasterized here: the commands go into the canvas's display
//! list.

use std::sync::Once;

use crate::{
    paint::{Paint, Path, Shader},
    styling::{BoxDecoration, BoxShadow, Color, Gradient, ResolvedBorder},
};
use flui_foundation::geometry::{Circle, DevicePixelRatio, Offset, Point, RRect, Rect};

use super::resolved_border::ResolvedSide;
use crate::canvas::Canvas;

/// One-shot gate for the "`border_radius` ignored on `BoxShape::Circle`"
/// warning (see `resolve_silhouette` below).
///
/// `resolve_silhouette` runs from `BoxDecoration::paint` on every frame AND
/// from `BoxDecoration::hit_test` on every pointer event, so an ungated
/// `tracing::warn!` here would spam at frame-and-input rate for any
/// decoration that keeps a mismatched `border_radius` set across rebuilds
/// (e.g. an `AnimatedContainer` interpolating other fields). This is a
/// static-misconfiguration notice, not a per-event diagnostic — so a
/// process-lifetime `Once` gate limits this notice to its useful frequency.
static WARN_CIRCLE_BORDER_RADIUS: Once = Once::new();

/// One-shot gate for the "non-uniform border on a circle is unimplemented"
/// warning (see `paint_circle_border` below) — same per-frame-spam
/// rationale as [`WARN_CIRCLE_BORDER_RADIUS`].
static WARN_CIRCLE_NON_UNIFORM_BORDER: Once = Once::new();

/// The decoration's resolved silhouette: the one shape used for the
/// background fill, the shadow cast, the border, hit testing, and — on a
/// circle — the image clip.
///
/// **The image is the partial case.** A circular decoration clips its image
/// to the circle; a rounded-rect one still paints its image to the full rect
/// rather than clipping it. That difference is deliberate and named
/// at the image step of `BoxDecoration::paint`, not an oversight of this
/// type.
///
/// Resolved once per paint/hit-test call (`resolve_silhouette`) rather
/// than re-derived at each paint site. Resolving once is what keeps
/// those sites from disagreeing about the shape, and it also means the
/// `border_radius`-on-circle conflict is detected in one place rather
/// than at every site that would have re-derived it (the warning itself
/// fires at most once per process — see [`WARN_CIRCLE_BORDER_RADIUS`]).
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

/// Resolves `decoration`'s silhouette against `rect`.
///
/// `BoxShape::Circle` wins over `border_radius` unconditionally — the
/// combination is a misconfiguration. A `debug_assert!` here would make "the circle wins in
/// release" an untestable claim in every build profile that runs with
/// assertions on (this crate's own test suite included), so this warns
/// via `tracing` instead — testable in every profile — and paints the
/// circle regardless. The warn fires at most once per process
/// ([`WARN_CIRCLE_BORDER_RADIUS`]): this function is called from both
/// `BoxDecoration::paint` (every frame) and `BoxDecoration::hit_test`
/// (every pointer event), and an ungated warn would spam at that rate.
fn resolve_silhouette(rect: Rect<f64>, decoration: &BoxDecoration) -> Silhouette {
    if decoration.shape.is_circle() {
        if decoration.border_radius.is_some() {
            WARN_CIRCLE_BORDER_RADIUS.call_once(|| {
                tracing::warn!(
                    "BoxDecoration: `border_radius` is ignored when `shape` is \
                     `BoxShape::Circle`; the circle wins (this warn fires once \
                     per process)"
                );
            });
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
        let decoration = self;
        let silhouette = resolve_silhouette(rect, decoration);
        // The border at the presentation's ratio (ADR-0425 §5): the inset shadow's padding
        // edge and the band the border paints are one width.
        let border = decoration.border.map(|border| border.resolve(ratio));

        // 1. Outer shadows (behind everything). Inset shadows paint after the
        //    background and decoration image, below the border (CSS Backgrounds 3).
        if let Some(shadows) = &decoration.box_shadow {
            for shadow in shadows {
                if shadow.inset {
                    continue;
                }
                match &silhouette {
                    Silhouette::Circle(circle) => paint_circle_shadow(canvas, *circle, shadow),
                    Silhouette::RRect(rrect) => paint_shadow(canvas, rect, Some(*rrect), shadow),
                    Silhouette::Rect => paint_shadow(canvas, rect, None, shadow),
                }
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
        } else if let Some(gradient) = &decoration.gradient {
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
            // colours. A gradient without colours is refused when it is
            // recorded (`Shader::check_stops`), so no colour stands in for it.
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
        } else if let Some(color) = decoration.color {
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
        // The image is clipped to the decoration's shape. On a circle this
        // routes through a scoped SDF clip: `save` opens a scope the backend can
        // unwind, `clip_rrect` with radii at half the shorter side narrows it to
        // the circle, and `restore` closes it so the border painted afterwards is
        // untouched.
        //
        // The clip is an exact distance field, not tessellated geometry.
        let layers = decoration.image_layers();
        if !layers.is_empty() {
            match &silhouette {
                Silhouette::Circle(circle) => {
                    let diameter = circle.radius * 2.0;
                    let bounds = Rect::from_xywh(
                        circle.center.x - circle.radius,
                        circle.center.y - circle.radius,
                        diameter,
                        diameter,
                    );
                    canvas.save();
                    canvas.clip_rrect(RRect::from_rect_circular(bounds, circle.radius));
                    paint_image_layers(canvas, rect, layers);
                    canvas.restore();
                }
                // A rounded-rect decoration still paints its image to the full
                // rect. Clipping that case too would use the same
                // mechanism as above, but it changes what existing rounded
                // decorations render, and no readback oracle covers a clipped
                // image yet — so it is named here rather than changed blind.
                Silhouette::RRect(_) | Silhouette::Rect => {
                    paint_image_layers(canvas, rect, layers);
                }
            }
        }

        // 3.5. Inset shadows (inside the padding edge, above background and image,
        //      below the border; CSS Backgrounds 3 §7.1.1).
        if let Some(shadows) = &decoration.box_shadow {
            for shadow in shadows {
                if !shadow.inset {
                    continue;
                }
                paint_inset_shadow(canvas, rect, &silhouette, border.as_ref(), shadow);
            }
        }

        // 4. Border (on top).
        if let Some(border) = &border {
            match &silhouette {
                Silhouette::Circle(circle) => paint_circle_border(canvas, *circle, border),
                Silhouette::RRect(rrect) => paint_border(canvas, rect, Some(*rrect), border),
                Silhouette::Rect => paint_border(canvas, rect, None, border),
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
    decoration.border_radius.map(|radius| {
        RRect::from_rect_and_corners(
            rect,
            radius.top_left,
            radius.top_right,
            radius.bottom_right,
            radius.bottom_left,
        )
    })
}

/// The circle-shape shadow silhouette: the fill circle's radius
/// inflated by the spread radius and its center displaced by the
/// shadow offset. `Circle::inflate` clamps the
/// radius at 0, so a spread large enough to invert the circle degrades
/// to a zero-radius point rather than panicking in `Canvas::draw_shadow`.
///
/// **Deliberate clamp:** a framework that inflates the RECT first (a
/// 100×100 rect with `spread_radius = -1000` becomes an inverted
/// `LTRB(1000, 1000, -900, -900)`) and then takes `shortest_side / 2` of
/// that inverted rect lands on radius **950**. FLUI instead clamps
/// `Circle::inflate`'s radius at 0, yielding radius **0** for the same
/// input — a deliberate choice, not a missed case: a 950-radius shadow
/// for a -1000 spread on a 100px box is
/// arguably the more surprising number, and FLUI's own rect/rrect shadow
/// path (`paint_shadow` below) does not clamp its `RRect::inflate` at all,
/// so the two silhouettes already disagree on this edge case independent
/// of this function. Clamping the circle path does not introduce a new
/// inconsistency; it just avoids a shadow radius nearly an order of
/// magnitude larger than the box it decorates.
fn paint_circle_shadow(canvas: &mut Canvas, circle: Circle<f64>, shadow: &BoxShadow) {
    let silhouette = circle
        .inflate(shadow.spread_radius)
        .translate(shadow.offset.into());
    canvas.draw_shadow(
        &Path::circle(silhouette.center, silhouette.radius),
        shadow.color,
        shadow.blur_radius,
    );
}

/// Paints a uniform border on a circle as a stroked circle centered at
/// `radius - width / 2` so its outer edge lands directly on the fill radius,
/// matching the inside-stroke convention `paint_border` uses for the rect and
/// rounded-rect paths without needing a double-rounded-rect contour.
/// A width *exactly* at
/// the diameter still satisfies that invariant — the stroke centers at
/// radius 0 and spans `±radius`, so it paints a full disc in the border
/// color. Only a width that *exceeds* the diameter is unsatisfiable
/// (it would need a negative stroke-center radius), and that case is
/// skipped rather than clamped, since clamping paints a disc **outside**
/// the fill instead of a ring inside it (see the guard below).
///
/// A non-uniform border on a circle is unimplemented: combining per-side
/// border widths or colours with curved shapes is not supported yet (matching
/// `paint_border` below), and falling through to the per-side strip painter
/// would draw a square frame around a circular fill. So this warns at most
/// once per process ([`WARN_CIRCLE_NON_UNIFORM_BORDER`]) and paints nothing.
fn paint_circle_border(canvas: &mut Canvas, circle: Circle<f64>, border: &ResolvedBorder) {
    if !border.sides().into_iter().any(ResolvedSide::paints) {
        return;
    }
    let Some(side) = border.uniform_side() else {
        WARN_CIRCLE_NON_UNIFORM_BORDER.call_once(|| {
            tracing::warn!(
                "non-uniform border on a BoxShape::Circle is not painted; \
                 per-side circular borders are not supported yet \
                 (this warn fires once per process)"
            );
        });
        return;
    };
    let width = side.logical();
    let diameter = circle.radius * 2.0;
    if width > diameter {
        // Past the diameter the invariant is unsatisfiable: the stroke
        // center would need a negative radius, and pinning it at 0 while
        // keeping the full `width` puts the stroke's outer edge at
        // `width / 2 > radius` -- a disc bulging OUTSIDE the fill rather
        // than a ring inside it. Skip instead of painting that.
        //
        // Exactly AT the diameter is not this case and must not be folded
        // into it: `radius - width / 2` is 0, and a stroke of width
        // `2 * radius` centered there spans `±radius`, landing its outer
        // edge exactly on the fill radius. That is a full disc in the
        // border color, which is the correct rendering of a border as
        // thick as the shape -- skipping it would silently drop the
        // border color instead.
        //
        // Deliberate: without this guard an over-wide border would reach
        // `draw_circle` with a zero-or-negative radius. FLUI declines to
        // paint rather than depend on a backend's handling of a degenerate
        // radius.
        return;
    }
    let stroke_radius = circle.radius - width / 2.0;
    let paint = Paint::stroke(side.color, width);
    canvas.draw_circle(circle.center, stroke_radius, &paint);
}

/// One box shadow: the casting silhouette is the decoration's shape
/// (the rounded rect, or the plain rect as a zero-radius one),
/// inflated by the spread radius and displaced by the offset; the blur
/// radius rides as the shadow primitive's elevation (the engine's blur
/// input).
fn paint_shadow(canvas: &mut Canvas, rect: Rect<f64>, rrect: Option<RRect>, shadow: &BoxShadow) {
    let base = rrect.unwrap_or_else(|| RRect::from_rect_circular(rect, 0.0));
    let mut silhouette = base.inflate(shadow.spread_radius);
    silhouette.rect = silhouette.rect.translate_offset(shadow.offset);
    canvas.draw_shadow(
        &Path::from_rrect(silhouette),
        shadow.color,
        shadow.blur_radius,
    );
}

/// Paints an inner box shadow clipped to the decoration's padding edge
/// (inside any solid border, CSS Backgrounds 3 §7.1.1).
///
/// For `BoxShape::Circle`, `RRect::from_rect_circular` with radius equal to half
/// the inner diameter evaluates the exact Euclidean circle SDF in the shadow shader.
fn paint_inset_shadow(
    canvas: &mut Canvas,
    rect: Rect<f64>,
    silhouette: &Silhouette,
    border: Option<&ResolvedBorder>,
    shadow: &BoxShadow,
) {
    use crate::display_list::BlurSigma;
    use flui_foundation::geometry::Radius;

    let Some(sigma) = BlurSigma::from_blur_radius(shadow.blur_radius) else {
        canvas.refuse_non_finite_draw();
        return;
    };
    if border.is_some_and(|border| border.non_finite) {
        canvas.refuse_non_finite_draw();
        return;
    }

    let padding_box = match silhouette {
        Silhouette::Circle(circle) => {
            if !circle.center.x.is_finite()
                || !circle.center.y.is_finite()
                || !circle.radius.is_finite()
            {
                canvas.refuse_non_finite_draw();
                return;
            }
            let inset = match border {
                Some(b) => b.uniform_side().map_or(0.0, ResolvedSide::logical),
                _ => 0.0,
            };
            let inner_radius = circle.radius - inset;
            if !inner_radius.is_finite() || inner_radius <= 0.0 {
                if !inner_radius.is_finite()
                    || !shadow.offset.dx.is_finite()
                    || !shadow.offset.dy.is_finite()
                    || !shadow.spread_radius.is_finite()
                {
                    canvas.refuse_non_finite_draw();
                }
                return;
            }
            let diameter = inner_radius * 2.0;
            let bounds = Rect::from_xywh(
                circle.center.x - inner_radius,
                circle.center.y - inner_radius,
                diameter,
                diameter,
            );
            RRect::from_rect_circular(bounds, inner_radius)
        }
        Silhouette::RRect(rrect) => {
            let raw_corners = [
                rrect.top_left,
                rrect.top_right,
                rrect.bottom_right,
                rrect.bottom_left,
            ];
            if !rrect.rect.is_finite()
                || !raw_corners
                    .into_iter()
                    .all(|rad| rad.x.is_finite() && rad.y.is_finite())
            {
                canvas.refuse_non_finite_draw();
                return;
            }
            let clean = |rad: Radius<f64>| {
                if rad.x > 0.0 && rad.y > 0.0 {
                    rad
                } else {
                    Radius::ZERO
                }
            };
            let base = RRect::from_rect_and_corners(
                rrect.rect,
                clean(raw_corners[0]),
                clean(raw_corners[1]),
                clean(raw_corners[2]),
                clean(raw_corners[3]),
            )
            .normalized();
            let (l, t, r, b) = border.map_or((0.0, 0.0, 0.0, 0.0), |bdr| {
                (
                    bdr.left.logical(),
                    bdr.top.logical(),
                    bdr.right.logical(),
                    bdr.bottom.logical(),
                )
            });
            let inner_rect = Rect::from_ltrb(
                base.rect.left() + l,
                base.rect.top() + t,
                base.rect.right() - r,
                base.rect.bottom() - b,
            );
            if !(inner_rect.width() > 0.0 && inner_rect.height() > 0.0) {
                if !inner_rect.is_finite()
                    || !shadow.offset.dx.is_finite()
                    || !shadow.offset.dy.is_finite()
                    || !shadow.spread_radius.is_finite()
                {
                    canvas.refuse_non_finite_draw();
                }
                return;
            }
            RRect::from_rect_and_corners(
                inner_rect,
                Radius::new(
                    (base.top_left.x - l).max(0.0),
                    (base.top_left.y - t).max(0.0),
                ),
                Radius::new(
                    (base.top_right.x - r).max(0.0),
                    (base.top_right.y - t).max(0.0),
                ),
                Radius::new(
                    (base.bottom_right.x - r).max(0.0),
                    (base.bottom_right.y - b).max(0.0),
                ),
                Radius::new(
                    (base.bottom_left.x - l).max(0.0),
                    (base.bottom_left.y - b).max(0.0),
                ),
            )
        }
        Silhouette::Rect => {
            let (l, t, r, b) = border.map_or((0.0, 0.0, 0.0, 0.0), |bdr| {
                (
                    bdr.left.logical(),
                    bdr.top.logical(),
                    bdr.right.logical(),
                    bdr.bottom.logical(),
                )
            });
            let inner_rect = Rect::from_ltrb(
                rect.left() + l,
                rect.top() + t,
                rect.right() - r,
                rect.bottom() - b,
            );
            if !(inner_rect.width() > 0.0 && inner_rect.height() > 0.0) {
                if !inner_rect.is_finite()
                    || !shadow.offset.dx.is_finite()
                    || !shadow.offset.dy.is_finite()
                    || !shadow.spread_radius.is_finite()
                {
                    canvas.refuse_non_finite_draw();
                }
                return;
            }
            RRect::from_rect_circular(inner_rect, 0.0)
        }
    };

    canvas.draw_inset_shadow(
        padding_box,
        shadow.offset,
        sigma,
        shadow.spread_radius,
        shadow.color,
    );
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
            colors: linear.colors.clone(),
            stops: linear.stops.clone(),
            tile_mode: linear.tile_mode,
        },
        Gradient::Radial(radial) => Shader::RadialGradient {
            center: at(radial.center),
            radius: radial.radius * half_w.min(half_h) * 2.0,
            colors: radial.colors.clone(),
            stops: radial.stops.clone(),
            tile_mode: radial.tile_mode,
            focal: radial.focal.map(at),
            focal_radius: radial
                .focal_radius
                .map(|radius| radius * half_w.min(half_h) * 2.0),
        },
        Gradient::Sweep(sweep) => Shader::SweepGradient {
            center: at(sweep.center),
            colors: sweep.colors.clone(),
            stops: sweep.stops.clone(),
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
/// Each band lies INSIDE the shape's edge: its inner edge is the outer edge moved by the
/// resolved width, a whole number of device pixels, so the engine fits the two edges of every
/// band that many pixels apart. A uniform border is a filled outer/inner rounded-rect pair
/// (`draw_drrect`). A border whose painted sides share one colour under a radius is one ring
/// too, its inner shape the outer one inset by each side's width with each corner's radii
/// shrunk by the sides beside it. Any other border is four filled edge rectangles, and the
/// radius is ignored on that path.
///
/// `pub(crate)`: also reused by `TableBorder::paint` for `TableBorder`'s outer edge, so the
/// split is written once.
pub(crate) fn paint_border(
    canvas: &mut Canvas,
    rect: Rect<f64>,
    rrect: Option<RRect>,
    border: &ResolvedBorder,
) {
    use flui_foundation::geometry::Radius;

    if border.non_finite {
        canvas.refuse_non_finite_draw();
        return;
    }
    let outer = rrect.unwrap_or_else(|| RRect::from_rect_circular(rect, 0.0));
    if let Some(side) = border.uniform_side() {
        let inner = outer.inflate(-side.logical());
        canvas.draw_drrect(outer, inner, &Paint::fill(side.color));
        return;
    }
    let [left, top, right, bottom] = border.sides();
    let (l, t, r, b) = (
        left.logical(),
        top.logical(),
        right.logical(),
        bottom.logical(),
    );
    if let (Some(rrect), Some(color)) = (rrect, border.shared_color()) {
        let shrink = |radius: Radius<f64>, x: f64, y: f64| {
            Radius::new((radius.x - x).max(0.0), (radius.y - y).max(0.0))
        };
        let inner = RRect::from_rect_and_corners(
            Rect::from_ltrb(
                rrect.rect.left() + l,
                rrect.rect.top() + t,
                rrect.rect.right() - r,
                rrect.rect.bottom() - b,
            ),
            shrink(rrect.top_left, l, t),
            shrink(rrect.top_right, r, t),
            shrink(rrect.bottom_right, r, b),
            shrink(rrect.bottom_left, l, b),
        );
        canvas.draw_drrect(rrect, inner, &Paint::fill(color));
        return;
    }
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
