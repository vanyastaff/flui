//! How wide a glyph's outline is inside a horizontal band: what a line drawn along the text has
//! to leave free for a tail that crosses it (ADR-0552 §2).

use rustc_hash::FxHashMap;
use skrifa::instance::{LocationRef, NormalizedCoord, Size};
use skrifa::outline::{DrawSettings, OutlineGlyphCollection, OutlinePen};
use skrifa::{FontRef, GlyphId, MetadataProvider};
use smallvec::SmallVec;

use super::key::Synthesis;
use super::rasterizer::OutlineBuf;

/// The straight pieces a curve is read as. A quarter of a circle an em across strays from eight of
/// them by a few thousandths of an em.
const PIECES: u8 = 8;

/// The outlines of one face at one size, each read once for a band however often its glyph is
/// met.
pub(crate) struct OutlineSpans<'f> {
    outlines: OutlineGlyphCollection<'f>,
    size: Size,
    coords: SmallVec<[NormalizedCoord; 4]>,
    /// How far a point moves right for each unit it stands above the baseline.
    shear: f32,
    /// Half of what a synthetic bold adds to a stroke, as `OutlineBuf::embolden` takes it.
    bold: f32,
    /// The outline a synthetic bold is made in.
    outline: OutlineBuf,
    known: FxHashMap<(u32, [u32; 2]), Option<[f32; 2]>>,
}

impl<'f> OutlineSpans<'f> {
    /// The outlines of `font` at `size` px an em, `coords` along its axes in `F2Dot14` bits and
    /// drawn with `synthesis`.
    pub(crate) fn of(
        font: &FontRef<'f>,
        size: f32,
        coords: impl Iterator<Item = i16>,
        synthesis: Synthesis,
    ) -> Self {
        Self {
            outlines: font.outline_glyphs(),
            size: Size::new(size),
            coords: coords.map(NormalizedCoord::from_bits).collect(),
            shear: f32::from(synthesis.skew_degrees).to_radians().tan(),
            bold: synthesis.embolden_width(size) / 2.0,
            outline: OutlineBuf::default(),
            known: FxHashMap::default(),
        }
    }

    /// Whether they are read at `coords` along the axes of the face.
    pub(crate) fn stands_at(&self, coords: impl Iterator<Item = i16>) -> bool {
        self.coords.iter().map(|coord| coord.to_bits()).eq(coords)
    }

    /// The left and right end, from the pen, of what `glyph` has between `low` and `high` px
    /// above its baseline; `None` where it has nothing there, or no outline.
    pub(crate) fn within(&mut self, glyph: u32, low: f32, high: f32) -> Option<[f32; 2]> {
        let (outlines, coords, bold) = (&self.outlines, &self.coords, self.bold);
        let settings = DrawSettings::unhinted(self.size, LocationRef::new(coords));
        let mut span = SpanPen::between(low, high, self.shear);
        let outline = &mut self.outline;
        *self
            .known
            .entry((glyph, [low.to_bits(), high.to_bits()]))
            .or_insert_with(|| {
                let glyph = outlines.get(GlyphId::new(glyph))?;
                if bold == 0.0 {
                    glyph.draw(settings, &mut span).ok()?;
                } else {
                    outline.clear();
                    glyph.draw(settings, outline).ok()?;
                    outline.maybe_close();
                    outline.embolden(bold, bold);
                    outline.trace(&mut span);
                }
                span.finish()
            })
    }
}

/// Finds how far left and right an outline goes inside a band.
struct SpanPen {
    low: f32,
    high: f32,
    shear: f32,
    start: [f32; 2],
    at: [f32; 2],
    left: f32,
    right: f32,
    is_finite: bool,
}

impl SpanPen {
    fn between(low: f32, high: f32, shear: f32) -> Self {
        Self {
            low,
            high,
            shear,
            start: [0.0; 2],
            at: [0.0; 2],
            left: f32::INFINITY,
            right: f32::NEG_INFINITY,
            is_finite: true,
        }
    }

    /// What was found; `None` for nothing, and for an outline with a point that is not finite.
    fn finish(mut self) -> Option<[f32; 2]> {
        self.close();
        let found = self.is_finite && self.left <= self.right;
        found.then_some([self.left, self.right])
    }

    /// Takes the part of the straight line to `to` that is in the band.
    fn line(&mut self, to: [f32; 2]) {
        let from = std::mem::replace(&mut self.at, to);
        self.is_finite &= from.into_iter().chain(to).all(f32::is_finite);
        let rise = to[1] - from[1];
        // Where along the line it enters the band and leaves it.
        let (enter, leave) = if rise == 0.0 {
            if !(self.low..=self.high).contains(&from[1]) {
                return;
            }
            (0.0, 1.0)
        } else {
            let (a, b) = ((self.low - from[1]) / rise, (self.high - from[1]) / rise);
            (a.min(b).max(0.0), a.max(b).min(1.0))
        };
        if enter > leave {
            return;
        }
        for along in [enter, leave] {
            let y = from[1] + rise * along;
            let x = from[0] + (to[0] - from[0]) * along + y * self.shear;
            self.left = self.left.min(x);
            self.right = self.right.max(x);
        }
    }

    /// Takes the curve `point` draws from 0 to 1 to `to`, which stays among the heights `through`.
    fn curve(&mut self, through: &[f32], to: [f32; 2], point: impl Fn(f32) -> [f32; 2]) {
        let above = through.iter().all(|&y| y > self.high);
        let below = through.iter().all(|&y| y < self.low);
        if above || below {
            self.at = to;
            return;
        }
        for piece in 1..PIECES {
            self.line(point(f32::from(piece) / f32::from(PIECES)));
        }
        self.line(to);
    }
}

impl OutlinePen for SpanPen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.close();
        self.start = [x, y];
        self.at = self.start;
    }

    fn line_to(&mut self, x: f32, y: f32) {
        self.line([x, y]);
    }

    fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
        let from = self.at;
        self.curve(&[from[1], cy0, y], [x, y], |t| {
            let s = 1.0 - t;
            let of = |a: f32, b: f32, c: f32| s * s * a + 2.0 * s * t * b + t * t * c;
            [of(from[0], cx0, x), of(from[1], cy0, y)]
        });
    }

    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        let from = self.at;
        self.curve(&[from[1], cy0, cy1, y], [x, y], |t| {
            let s = 1.0 - t;
            let of = |a: f32, b: f32, c: f32, d: f32| {
                s * s * s * a + 3.0 * s * s * t * b + 3.0 * s * t * t * c + t * t * t * d
            };
            [of(from[0], cx0, cx1, x), of(from[1], cy0, cy1, y)]
        });
    }

    /// Closes the contour, as an outline that leaves one open is filled.
    fn close(&mut self) {
        if self.at != self.start {
            self.line(self.start);
        }
    }
}
