//! What a paragraph paints besides its glyphs: span backgrounds, the
//! shadows spans cast (ADR-0309 §2) and the lines their decorations draw
//! (ADR-0310).

use std::borrow::Cow;
use std::sync::{Arc, OnceLock};

use flui_foundation::geometry::{Offset, Rect};

use super::built_once;
use super::decoration::{DrawnDecoration, RuledStretch};
use super::footprint::Footprint;
use crate::canvas::Canvas;
use crate::display_list::{BlurSigma, GlyphFill, ShapedParagraph};
use crate::paint::Paint;
use crate::parley_text::{GlyphFills, ParagraphLayout};
use crate::styling::{Color, Shadow};
use crate::typography::SpanPaint;
use crate::typography::{TextDecoration, TextStyle};

type CachedBackgrounds = Box<[(Rect<f64>, Color)]>;

/// The stretches found for the spans' decorations.
#[derive(Debug)]
struct CachedDecorations {
    /// The paragraph's colour, where a span that names it shares a line with the text beside it.
    joined: Option<Color>,
    stretches: Box<[RuledStretch]>,
}

#[derive(Debug, Default)]
struct DecorCache {
    backgrounds: OnceLock<CachedBackgrounds>,
    decorations: OnceLock<CachedDecorations>,
}

/// Per paragraph span, the background it fills, the shadows it casts and
/// the decoration it draws.
///
/// Built from the spans' merged styles where the painter takes its text
/// (a layout, or a `set_text` that keeps the layout), so a paint does not
/// walk the span tree. Derived background rectangles, shadow silhouettes,
/// and decoration stretches are lazily memoized per laid-out paragraph so
/// repeated `paint()` calls do not rebuild them.
#[derive(Debug)]
pub(crate) struct SpanDecor {
    /// The background of each paragraph span, in shaping order.
    backgrounds: Box<[Option<Color>]>,
    /// Each distinct shadow list, in the order of the first span that casts
    /// it.
    shadows: Box<[Casting]>,
    /// The decoration of each paragraph span, in shaping order; empty when
    /// no span draws one.
    decorations: Box<[Option<TextDecoration>]>,
    /// Lazily allocated cache for derived backgrounds and decoration stretches,
    /// kept behind a single `OnceLock<Box<_>>` so `SpanDecor` stays compact.
    cache: OnceLock<Box<DecorCache>>,
}

impl Clone for SpanDecor {
    fn clone(&self) -> Self {
        Self {
            backgrounds: self.backgrounds.clone(),
            shadows: self.shadows.clone(),
            decorations: self.decorations.clone(),
            cache: OnceLock::new(),
        }
    }
}

impl PartialEq for SpanDecor {
    fn eq(&self, other: &Self) -> bool {
        self.backgrounds == other.backgrounds
            && self.shadows == other.shadows
            && self.decorations == other.decorations
    }
}

/// One shadow list and the spans that cast it.
#[derive(Debug)]
struct Casting {
    list: Box<[Shadow]>,
    /// Paragraph span indices, ascending.
    casters: Vec<usize>,
    /// Memoized shadow silhouette `Arc` for the owning layout.
    cached_silhouette: OnceLock<Option<Arc<ShapedParagraph>>>,
}

impl Clone for Casting {
    fn clone(&self) -> Self {
        Self {
            list: self.list.clone(),
            casters: self.casters.clone(),
            cached_silhouette: OnceLock::new(),
        }
    }
}

impl PartialEq for Casting {
    fn eq(&self, other: &Self) -> bool {
        self.list == other.list && self.casters == other.casters
    }
}

impl SpanDecor {
    /// What `styles` (the merged styles the paragraph's spans are shaped
    /// from, in shaping order) and the `ellipsis`, styled as it says where the
    /// paragraph may have one, paint besides their glyphs, or `None` when that is
    /// nothing. The ellipsis is the span after the last.
    pub(super) fn of<'a>(
        styles: impl Iterator<Item = Option<&'a TextStyle>> + Clone,
        ellipsis: impl Iterator<Item = Option<&'a TextStyle>> + Clone,
    ) -> Option<Box<Self>> {
        let styles = styles.chain(ellipsis);
        Self::of_paints(styles.map(|style| style.map_or_default(SpanPaint::of)))
    }

    /// [`of`](Self::of) for spans whose paint is read already.
    pub(super) fn of_paints<'a>(
        paints: impl Iterator<Item = SpanPaint<'a>> + Clone,
    ) -> Option<Box<Self>> {
        // Most paragraphs paint their glyphs alone: they ask the heap for
        // nothing here.
        if !paints.clone().any(|paint| paints_beside_glyphs(&paint)) {
            return None;
        }
        // Empty when no span draws a decoration.
        let decorations: Box<[Option<TextDecoration>]> = if paints
            .clone()
            .any(|paint| drawn_decoration(&paint).is_some())
        {
            paints
                .clone()
                .map(|paint| drawn_decoration(&paint))
                .collect()
        } else {
            Box::default()
        };
        let backgrounds = paints.clone().map(|paint| paint.background).collect();
        let mut shadows: Vec<Casting> = Vec::new();
        for (index, paint) in paints.enumerate() {
            let Some(list) = paint.shadows.filter(|list| !list.is_empty()) else {
                continue;
            };
            match shadows.iter_mut().find(|cast| cast.list.as_ref() == list) {
                Some(cast) => cast.casters.push(index),
                None => shadows.push(Casting {
                    list: list.into(),
                    casters: vec![index],
                    cached_silhouette: OnceLock::new(),
                }),
            }
        }
        Some(Box::new(Self {
            backgrounds,
            shadows: shadows.into_boxed_slice(),
            decorations,
            cache: OnceLock::new(),
        }))
    }

    /// Drops what was built from where the lines stood.
    pub(super) fn lines_moved(&mut self) {
        self.cache = OnceLock::new();
        for casting in &mut self.shadows {
            casting.cached_silhouette = OnceLock::new();
        }
    }

    /// The stretches the spans' decorations are drawn along, over glyphs painted as `fills`
    /// says in a paragraph drawn with `root`. The fills of one layout stand while its decor does.
    ///
    /// A stretch does not hold the paragraph's fill, so those found once serve every colour given
    /// at paint. Only a span that names the very colour the paragraph is painted in shares a line
    /// with the text beside it, which the colour therefore decides.
    pub(super) fn decorated(
        &self,
        layout: &ParagraphLayout,
        fills: &GlyphFills,
        root: &GlyphFill,
    ) -> Cow<'_, [RuledStretch]> {
        if self.decorations.is_empty() {
            return Cow::Borrowed(&[]);
        }
        let stretches = |joined: Option<Color>| {
            RuledStretch::along(layout, &|site| {
                let decoration = self.decorations.get(site.span).copied().flatten()?;
                DrawnDecoration::of(decoration, site.span, fills, joined)
            })
        };
        let root = root.color();
        let joins = |found: &[RuledStretch]| {
            root.is_some_and(|root| {
                found
                    .iter()
                    .any(|ruled_stretch| ruled_stretch.is_drawn_in(root))
            })
        };
        let cache = self.cache.get_or_init(Box::default);
        let cached = cache.decorations.get_or_init(|| {
            let apart = stretches(None);
            let joined = root.filter(|_| joins(&apart));
            let found = joined.map_or(apart, |root| stretches(Some(root)));
            CachedDecorations {
                joined,
                stretches: found.into_boxed_slice(),
            }
        });
        match cached.joined {
            Some(_) if cached.joined != root => Cow::Owned(stretches(root)),
            None if joins(&cached.stretches) => Cow::Owned(stretches(root)),
            _ => Cow::Borrowed(&cached.stretches),
        }
    }

    /// Whether some span has a background.
    pub(super) fn fills(&self) -> bool {
        self.backgrounds.iter().any(Option::is_some)
    }

    /// Whether some span has a background or draws a decoration, and how many times as thick as
    /// its font's line the thickest of those is.
    pub(super) fn beside_glyphs(&self) -> (bool, Option<f64>) {
        let thickness = |decoration: &TextDecoration| f64::from(decoration.thickness.get());
        let thickest = self.decorations.iter().flatten().map(thickness);
        let thickest = thickest.reduce(f64::max);
        (thickest.is_some() || self.fills(), thickest)
    }

    /// Records the span backgrounds of a paragraph laid out as `layout` with
    /// its top-left at `offset`.
    pub(super) fn paint_backgrounds(
        &self,
        canvas: &mut Canvas,
        layout: &ParagraphLayout,
        offset: Offset<f64>,
    ) {
        if !self.fills() {
            return;
        }
        let cache = self.cache.get_or_init(Box::default);
        let rects = cache.backgrounds.get_or_init(|| {
            let fill = |span: usize| self.backgrounds.get(span).copied().flatten();
            layout.backgrounds(&fill).into_boxed_slice()
        });
        for &(rect, color) in rects {
            canvas.draw_rect(rect.translate_offset(offset), &Paint::fill(color));
        }
    }

    /// Records each shadow the spans cast, in list order, for a paragraph laid
    /// out as `layout` with its top-left at `offset`.
    pub(super) fn paint_shadows(
        &self,
        canvas: &mut Canvas,
        layout: &ParagraphLayout,
        offset: Offset<f64>,
    ) {
        for Casting {
            list,
            casters,
            cached_silhouette,
        } in &self.shadows
        {
            let silhouette = || {
                built_once(cached_silhouette, || {
                    let casts = |span: usize| casters.binary_search(&span).is_ok();
                    layout.silhouette(&casts).map(Arc::new)
                })
            };
            for shadow in list {
                // Of every glyph: which ones the spans cast, if any, is known once their
                // silhouette is built.
                paint_shadow(
                    canvas,
                    || Footprint::of(layout),
                    || silhouette().clone(),
                    offset,
                    shadow,
                );
            }
        }
    }
}

/// Records `shadow` as the glyphs `cast` collects cast it, if it collects any: glyphs of a text
/// that reaches `footprint` and has its top-left at `offset`.
///
/// It is skipped when it [draws nothing](drawn_blur);
/// [`Canvas::draw_paragraph_shadow`] refuses one whose offset sum is not finite. A canvas that
/// only measures collects no glyph.
pub(super) fn paint_shadow(
    canvas: &mut Canvas,
    footprint: impl FnOnce() -> Footprint,
    cast: impl FnOnce() -> Option<Arc<ShapedParagraph>>,
    offset: Offset<f64>,
    shadow: &Shadow,
) {
    let Some(sigma) = drawn_blur(shadow) else {
        return;
    };
    let at = Offset::new(offset.dx + shadow.offset.dx, offset.dy + shadow.offset.dy);
    canvas.draw_or_measure_in_doubt(
        || footprint().shadow_at(at, sigma),
        |canvas| {
            if let Some(paragraph) = cast() {
                canvas.draw_paragraph_shadow(&paragraph, at, shadow.color, sigma);
            }
        },
    );
}

/// How far above or below the glyphs that cast it [`paint_shadow`] draws `shadow`:
/// nowhere, where it draws nothing.
pub(super) fn shadow_reach(shadow: &Shadow) -> f64 {
    drawn_blur(shadow)
        .filter(|_| shadow.offset.dy.is_finite())
        .map_or(0.0, |sigma| shadow.offset.dy.abs() + sigma.reach())
}

/// The blur `shadow` is drawn with; `None` where it is transparent or the radius is
/// not finite, and nothing of it is drawn.
fn drawn_blur(shadow: &Shadow) -> Option<BlurSigma> {
    if shadow.color.is_transparent() {
        return None;
    }
    BlurSigma::from_blur_radius(shadow.blur_radius)
}

/// Whether a span painted as `paint` fills a background, casts a shadow or
/// draws a decoration.
fn paints_beside_glyphs(paint: &SpanPaint<'_>) -> bool {
    paint.background.is_some()
        || paint.shadows.is_some_and(|list| !list.is_empty())
        || drawn_decoration(paint).is_some()
}

/// The decoration a span painted as `paint` draws, if it draws one.
fn drawn_decoration(paint: &SpanPaint<'_>) -> Option<TextDecoration> {
    paint.decoration.filter(|decoration| !decoration.is_none())
}
