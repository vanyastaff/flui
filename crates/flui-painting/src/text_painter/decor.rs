//! What a paragraph paints besides its glyphs: span backgrounds, the
//! shadows spans cast (ADR-0309 §2) and the lines their decorations draw
//! (ADR-0310).

use std::borrow::Cow;
use std::sync::{Arc, OnceLock};

use flui_foundation::geometry::{Offset, Rect};

use super::decoration::Drawn;
use crate::canvas::Canvas;
use crate::display_list::{BlurSigma, ShapedParagraph};
use crate::paint::Paint;
use crate::parley_text::{DecoratedStretch, ParagraphLayout};
use crate::styling::{Color, Shadow};
use crate::text_layout::SpanPaint;
use crate::typography::{TextDecoration, TextStyle};

type CachedBackgrounds = Box<[(Rect<f64>, Color)]>;
type CachedDecorations = (Color, Box<[DecoratedStretch<Drawn>]>);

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
    /// from, in shaping order) paint besides their glyphs, or `None` when
    /// that is nothing.
    pub(super) fn of<'a>(
        styles: impl ExactSizeIterator<Item = Option<&'a TextStyle>> + Clone,
    ) -> Option<Box<Self>> {
        let paints = styles.map(|style| style.map_or_default(SpanPaint::of));
        // Most paragraphs paint their glyphs alone: they ask the heap for
        // nothing here.
        if !paints.clone().any(|paint| paints_beside_glyphs(&paint)) {
            return None;
        }
        let decorates = paints
            .clone()
            .any(|paint| drawn_decoration(&paint).is_some());
        let mut backgrounds: Vec<Option<Color>> = Vec::with_capacity(paints.len());
        // Empty when no span draws a decoration.
        let mut decorations: Vec<Option<TextDecoration>> =
            Vec::with_capacity(if decorates { paints.len() } else { 0 });
        let mut shadows: Vec<Casting> = Vec::new();
        for (index, paint) in paints.enumerate() {
            backgrounds.push(paint.background);
            if decorates {
                decorations.push(drawn_decoration(&paint));
            }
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
            backgrounds: backgrounds.into_boxed_slice(),
            shadows: shadows.into_boxed_slice(),
            decorations: decorations.into_boxed_slice(),
            cache: OnceLock::new(),
        }))
    }

    /// The stretches the spans' decorations are drawn along, over glyphs
    /// whose root colour is `root`.
    pub(super) fn decorated(
        &self,
        layout: &ParagraphLayout,
        root: Color,
    ) -> Cow<'_, [DecoratedStretch<Drawn>]> {
        if self.decorations.is_empty() {
            return Cow::Borrowed(&[]);
        }
        let cache = self.cache.get_or_init(Box::default);
        let (cached_root, cached_stretches) = cache.decorations.get_or_init(|| {
            let built = layout.decorated_stretches(&|site| {
                let decoration = self.decorations.get(site.span).copied().flatten()?;
                Drawn::of(decoration, site.glyph, root)
            });
            (root, built.into_boxed_slice())
        });
        if *cached_root == root {
            return Cow::Borrowed(cached_stretches);
        }
        Cow::Owned(layout.decorated_stretches(&|site| {
            let decoration = self.decorations.get(site.span).copied().flatten()?;
            Drawn::of(decoration, site.glyph, root)
        }))
    }

    /// Records the span backgrounds, then each shadow in list order, for a
    /// paragraph laid out as `layout` with its top-left at `offset`.
    ///
    /// A shadow is skipped when it is transparent or its blur radius is not
    /// finite; [`Canvas::draw_paragraph_shadow`] refuses one whose offset
    /// sum is not finite.
    pub(super) fn paint_backgrounds_and_shadows(
        &self,
        canvas: &mut Canvas,
        layout: &ParagraphLayout,
        offset: Offset<f64>,
    ) {
        if self.backgrounds.iter().any(Option::is_some) {
            let cache = self.cache.get_or_init(Box::default);
            let rects = cache.backgrounds.get_or_init(|| {
                let fill = |span: usize| self.backgrounds.get(span).copied().flatten();
                layout.backgrounds(&fill).into_boxed_slice()
            });
            for &(rect, color) in rects {
                canvas.draw_rect(rect.translate_offset(offset), &Paint::fill(color));
            }
        }
        for Casting {
            list,
            casters,
            cached_silhouette,
        } in &self.shadows
        {
            let Some(silhouette) = cached_silhouette
                .get_or_init(|| {
                    let casts = |span: usize| casters.binary_search(&span).is_ok();
                    layout.silhouette(&casts).map(Arc::new)
                })
                .as_ref()
            else {
                continue;
            };
            for shadow in list {
                if shadow.color.is_transparent() {
                    continue;
                }
                let Some(sigma) = BlurSigma::from_blur_radius(shadow.blur_radius) else {
                    continue;
                };
                let at = Offset::new(offset.dx + shadow.offset.dx, offset.dy + shadow.offset.dy);
                canvas.draw_paragraph_shadow(silhouette, at, shadow.color, sigma);
            }
        }
    }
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
