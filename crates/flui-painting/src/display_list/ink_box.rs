//! Where a paragraph inks: the box around it, and how far its runs reach from their baselines.

use flui_foundation::geometry::Rect;

/// The box a paragraph inks within, held in the 16 bytes every laid-out
/// paragraph has room for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct InkBox([f32; 4]);

impl InkBox {
    /// The box of a paragraph without a glyph.
    pub(crate) const NOTHING: Self = Self([0.0; 4]);

    /// The narrowest box of `f32`s that holds `rect`. A side past their range stands at its
    /// end: a glyph is placed in `f32`, so nothing is drawn past it.
    pub(crate) fn around(rect: Rect<f64>) -> Self {
        #[expect(
            clippy::cast_possible_truncation,
            reason = "stepped to the `f32` below when the nearest one is above"
        )]
        let below = |value: f64| {
            let near = value as f32;
            if f64::from(near) > value {
                near.next_down()
            } else {
                near
            }
        };
        Self(
            [
                below(rect.min.x),
                below(rect.min.y),
                -below(-rect.max.x),
                -below(-rect.max.y),
            ]
            .map(|side: f32| side.clamp(f32::MIN, f32::MAX)),
        )
    }

    pub(crate) fn rect(self) -> Rect<f64> {
        let [min_x, min_y, max_x, max_y] = self.0.map(f64::from);
        Rect::from_ltrb(min_x, min_y, max_x, max_y)
    }
}

/// How far the runs of a paragraph ink above and below their baselines, whichever reaches the
/// farthest, in logical pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct InkReach {
    pub(crate) above: f32,
    pub(crate) below: f32,
}

impl InkReach {
    /// Takes in a run on `baseline` whose ink stands between `top` and `bottom`.
    pub(crate) fn add(&mut self, baseline: f32, top: f64, bottom: f64) {
        #[expect(
            clippy::cast_possible_truncation,
            reason = "stepped to the `f32` above, which is no nearer to the baseline"
        )]
        let up = |reach: f64| (reach as f32).next_up();
        let baseline = f64::from(baseline);
        self.above = self.above.max(up(baseline - top));
        self.below = self.below.max(up(bottom - baseline));
    }

    /// The reach with `by` more on both sides.
    pub(crate) fn widened(self, by: f32) -> Self {
        Self {
            above: self.above + by,
            below: self.below + by,
        }
    }
}
