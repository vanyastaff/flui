//! Where the quads of a drawn image lie: one over the whole destination, or one a repeat.

use flui_foundation::geometry::{Matrix4, Rect};
use flui_painting::paint::{Image, ImageRepeat};

use super::{ImageQuad, SmoothSides, source_uv, valid_rect};
use crate::record::state_stack::GpuStateStack;

/// The quads that draw `src` of an image over `dst`.
pub(super) struct ImageTiling<'a> {
    pub(super) matrix: Matrix4,
    pub(super) state: &'a GpuStateStack,
    pub(super) image: &'a Image,
    /// The image's UV rectangle in the texture that holds it.
    pub(super) atlas: [f32; 4],
    pub(super) src: Rect<f64>,
    pub(super) dst: Rect<f64>,
    /// The repeat the others are counted from, of the size of `src` at the destination's corner
    /// where it is not stated.
    pub(super) tile: Option<Rect<f64>>,
    pub(super) repeat: ImageRepeat,
    /// The sides of the picture drawn smoothly where they lie between pixels.
    pub(super) smooth: SmoothSides,
}

impl ImageTiling<'_> {
    /// Hands `draw` each quad with the part of the image it shows, row by row, and stops with `None`
    /// at the first that is refused, here or by `draw`: an image is drawn whole or not at all, so
    /// the caller takes back what it drew of it.
    pub(super) fn try_each(
        &self,
        mut draw: impl FnMut(&ImageQuad, Rect<f64>) -> bool,
    ) -> Option<()> {
        let Self { src, dst, .. } = *self;
        if self.repeat == ImageRepeat::NoRepeat {
            let quad = self.quad(dst, SmoothSides::ALL)?;
            self.holds(src).then_some(())?;
            return draw(&quad, src).then_some(());
        }
        let fitted = self
            .tile
            .unwrap_or_else(|| Rect::from_xywh(dst.left(), dst.top(), src.width(), src.height()));
        if !valid_rect(fitted) {
            return None;
        }
        let columns = TileAxis::try_new(
            dst.left(),
            dst.right(),
            fitted.left(),
            fitted.width(),
            self.repeat != ImageRepeat::RepeatY,
        )?;
        let rows = TileAxis::try_new(
            dst.top(),
            dst.bottom(),
            fitted.top(),
            fitted.height(),
            self.repeat != ImageRepeat::RepeatX,
        )?;
        for row in rows {
            let row = row.ok()?;
            for column in columns.clone() {
                let column = column.ok()?;
                let whole = Rect::from_ltrb(column.start, row.start, column.end, row.end);
                let shown = Rect::from_ltrb(
                    whole.left().max(dst.left()),
                    whole.top().max(dst.top()),
                    whole.right().min(dst.right()),
                    whole.bottom().min(dst.bottom()),
                );
                if !valid_rect(shown) {
                    continue;
                }
                // The edge of the destination may leave a sliver of a repeat too thin to draw. It is
                // left out where the whole repeat would have drawn.
                let is_cut = shown != whole;
                let outline = SmoothSides {
                    left: column.is_first,
                    top: row.is_first,
                    right: column.is_last,
                    bottom: row.is_last,
                };
                let Some(quad) = self.quad(shown, outline) else {
                    if is_cut && self.quad(whole, outline).is_some() {
                        continue;
                    }
                    return None;
                };
                let source = part_shown(src, whole, fitted, shown);
                if !self.holds(source) {
                    if is_cut && self.holds(src) {
                        continue;
                    }
                    return None;
                }
                draw(&quad, source).then_some(())?;
            }
        }
        Some(())
    }

    /// The quad of `dst`, of whose sides those in `outline` end the picture.
    fn quad(&self, dst: Rect<f64>, outline: SmoothSides) -> Option<ImageQuad> {
        ImageQuad::try_new(
            self.matrix,
            dst,
            self.state.fit_edges(dst),
            self.smooth.and(outline),
        )
    }

    /// Whether `src` lies in the image and has an area.
    fn holds(&self, src: Rect<f64>) -> bool {
        source_uv(src, self.image, self.atlas).is_some()
    }
}

/// The part of `src` the part `shown` of the repeat `whole` shows, each repeat of the size of
/// `fitted`: a repeat cut by the edge of the destination keeps the phase of its source.
fn part_shown(src: Rect<f64>, whole: Rect<f64>, fitted: Rect<f64>, shown: Rect<f64>) -> Rect<f64> {
    let across = |x: f64| {
        (src.left() + (x - whole.left()) / fitted.width() * src.width())
            .clamp(src.left(), src.right())
    };
    let down = |y: f64| {
        (src.top() + (y - whole.top()) / fitted.height() * src.height())
            .clamp(src.top(), src.bottom())
    };
    Rect::from_ltrb(
        across(shown.left()),
        down(shown.top()),
        across(shown.right()),
        down(shown.bottom()),
    )
}

/// One repeat along an axis, and whether the picture starts or ends in it: with the destination
/// along an axis that repeats, and with the one repeat, which may stop short of it, along another.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Repeat {
    start: f64,
    end: f64,
    is_first: bool,
    is_last: bool,
}

/// The repeats of one axis from the one that holds the start of the destination to its end; the one
/// at the origin alone where the axis does not repeat. An error is a repeat no number can place.
///
/// Repeats are numbered from the origin and each is placed from its number, so rounding does not
/// add up along the axis and neighbours share their edge exactly. The last one is not cut at the
/// end of the destination: the caller cuts it, and can tell a cut repeat from a whole one.
///
/// A repeat of which the destination holds no more than [`SLIVER`] is none of them: an edge that
/// rounded past the destination's would leave the picture to end in a repeat nobody sees.
#[derive(Clone)]
struct TileAxis {
    origin: f64,
    step: f64,
    end: f64,
    /// The next repeat's number; `None` after the last.
    next: Option<f64>,
    is_first: bool,
    repeat: bool,
}

/// The share of a repeat too small to be one: past what rounding moves an edge by, and far below
/// what a pixel shows.
const SLIVER: f64 = 1e-9;

impl TileAxis {
    fn try_new(start: f64, end: f64, origin: f64, step: f64, repeat: bool) -> Option<Self> {
        if ![start, end, origin, step, end - start]
            .into_iter()
            .all(f64::is_finite)
            || end <= start
            || step <= 0.0
        {
            return None;
        }
        let mut axis = Self {
            origin,
            step,
            end,
            next: Some(0.0),
            is_first: true,
            repeat,
        };
        if !repeat {
            return Some(axis);
        }
        // The quotient and the edge round apart, so the number may be one off either way where the
        // destination starts on an edge.
        let seen = start + SLIVER * step;
        let number = ((seen - origin) / step).floor();
        let number = [number - 1.0, number, number + 1.0]
            .into_iter()
            .find(|&number| axis.edge(number) <= seen && axis.edge(number + 1.0) > seen)?;
        axis.next = Some(number);
        Some(axis)
    }

    /// Where repeat `number` starts.
    fn edge(&self, number: f64) -> f64 {
        self.origin + number * self.step
    }

    /// Whether the destination ends at `edge`, or before it.
    fn ends_by(&self, edge: f64) -> bool {
        edge >= self.end - SLIVER * self.step
    }
}

impl Iterator for TileAxis {
    type Item = Result<Repeat, ()>;
    fn next(&mut self) -> Option<Self::Item> {
        let number = self.next.take()?;
        let is_first = std::mem::replace(&mut self.is_first, false);
        let (start, end) = (self.edge(number), self.edge(number + 1.0));
        if start >= self.end {
            return None;
        }
        if end <= start || !end.is_finite() {
            return Some(Err(()));
        }
        let is_last = !self.repeat || self.ends_by(end);
        self.next = (!is_last).then_some(number + 1.0);
        Some(Ok(Repeat {
            start,
            end,
            is_first,
            is_last,
        }))
    }
}

#[cfg(test)]
mod tests;
