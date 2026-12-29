//! `DecorationMotionLayer`: a box whose decoration moves.

use flui_foundation::geometry::{DevicePixelRatio, Offset, Rect};
use flui_painting::styling::{BoxDecoration, DecorationPaintOptions};
use flui_painting::{BlurSigma, Canvas, DisplayList};

use crate::track::{DecorationTrack, TrackTime};

/// Draws the decoration `track` has at each time over the box `rect`, in place of what its subtree
/// holds (ADR-0439 §2).
///
/// The subtree holds one command, which draws nothing and bounds the layer: it covers
/// [`Self::reach`], so that every reader of the scene that asks where the layer draws has its answer
/// from the subtree, as with any other effect.
///
/// ```rust
/// use flui_foundation::geometry::{DevicePixelRatio, Rect};
/// use flui_layer::{DecorationMotionLayer, DecorationTrack, Layer, TrackTime};
/// use flui_painting::styling::{BoxDecoration, Color};
///
/// let red = DecorationTrack::still(BoxDecoration::with_color(Color::RED));
/// let rect = Rect::from_xywh(0.0, 0.0, 40.0, 20.0);
/// let layer = DecorationMotionLayer::new(red, rect, DevicePixelRatio::ONE);
/// assert_eq!(layer.reach(), rect);
/// assert_eq!(layer.picture_at(TrackTime::REST).len(), 1);
/// assert_eq!(Layer::from(layer).kind_name(), "DecorationMotion");
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct DecorationMotionLayer {
    track: DecorationTrack,
    rect: Rect<f64>,
    ratio: DevicePixelRatio,
}

impl DecorationMotionLayer {
    /// Draws `track` over `rect`, a border's widths resolved at `ratio` (ADR-0425 §5).
    #[inline]
    #[must_use]
    pub const fn new(track: DecorationTrack, rect: Rect<f64>, ratio: DevicePixelRatio) -> Self {
        Self { track, rect, ratio }
    }

    /// The motion.
    #[inline]
    #[must_use]
    pub const fn track(&self) -> &DecorationTrack {
        &self.track
    }

    /// The box that is decorated. A shadow and a border may lie outside it.
    #[inline]
    #[must_use]
    pub const fn rect(&self) -> Rect<f64> {
        self.rect
    }

    /// The decoration at `at`, drawn: the one read the raster side takes at each tick.
    #[must_use]
    pub fn picture_at(&self, at: TrackTime) -> DisplayList {
        self.drawn(&self.track.decoration_at(at))
    }

    fn drawn(&self, decoration: &BoxDecoration) -> DisplayList {
        let mut canvas = Canvas::new();
        let options = DecorationPaintOptions::default();
        decoration.paint(&mut canvas, self.rect, self.ratio, options);
        canvas.finish()
    }

    /// The bounds of all it draws at any time.
    ///
    /// Each number of a border or a shadow stays between those of the decorations the motion
    /// blends, and what lies outside the box is made of several, so the most of each counts. The
    /// border and the shadows take the shape of the box or lie within it. An inner shadow counts where
    /// there is an outer one, which it may be half the way. An image is drawn where the decoration that
    /// holds it has it.
    #[must_use]
    pub fn reach(&self) -> Rect<f64> {
        let borders = self.track.ends().filter_map(|end| end.border);
        let widths = borders
            .flat_map(|border| [border.left, border.top, border.right, border.bottom])
            .filter_map(|side| side.map(|side| side.width))
            .filter(|width| *width > 0.0 && width.is_finite());
        // A width is rounded to whole device pixels.
        let border = widths.fold(0.0, |most, width| {
            f64::max(most, width + self.ratio.get().recip())
        });

        let (mut spread, mut blur) = (0.0, 0.0);
        let (mut before, mut past) = (Offset::<f64>::ZERO, Offset::<f64>::ZERO);
        let shadows = || self.track.ends().filter_map(|end| end.box_shadow.as_ref());
        let is_cast = shadows().flatten().any(|shadow| !shadow.inset);
        for shadow in shadows().flatten().filter(|_| is_cast) {
            let Some(sigma) = BlurSigma::from_blur_radius(shadow.blur_radius) else {
                continue;
            };
            let is_finite = shadow.offset.is_finite() && shadow.spread_radius.is_finite();
            if !is_finite {
                continue;
            }
            let Offset { dx, dy } = shadow.offset;
            before = Offset::new(before.dx.min(dx), before.dy.min(dy));
            past = Offset::new(past.dx.max(dx), past.dy.max(dy));
            spread = f64::max(spread, shadow.spread_radius);
            // The least blur reaches further than none, and a shadow may be on its way to one.
            let least = BlurSigma::from_blur_radius(f64::MIN_POSITIVE);
            blur = f64::max(blur, sigma.reach()).max(least.map_or(0.0, BlurSigma::reach));
        }
        let shadow = self.rect.expand(spread + blur);
        let shadow = shadow
            .translate_offset(before)
            .union(&shadow.translate_offset(past));

        let drawn = self.track.ends().filter_map(|end| self.drawn(end).bounds());
        drawn.fold(self.rect.expand(border).union(&shadow), |reach, bounds| {
            reach.union(&bounds)
        })
    }

    /// The same layer over the box moved by `by`.
    #[must_use]
    pub fn translated(mut self, by: Offset) -> Self {
        self.rect = self.rect.translate_offset(by);
        self
    }
}
