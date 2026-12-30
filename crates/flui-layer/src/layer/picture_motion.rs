//! `PictureMotionLayer`: a picture that is a function of time.

use flui_foundation::geometry::{DevicePixelRatio, Offset, Rect};
use flui_painting::styling::{BoxDecoration, DecorationPaintOptions};
use flui_painting::{BlurSigma, Canvas, DisplayList};

use crate::track::{DecorationTrack, LineTrack, TrackTime};

/// Draws the picture a motion has at each time, in place of what its subtree holds (ADR-0606 §3).
///
/// The subtree holds one command, which draws nothing and bounds the layer: it covers
/// [`Self::reach`], so that every reader of the scene that asks where the layer draws has its answer
/// from the subtree, as with any other effect.
///
/// ```rust
/// use flui_foundation::geometry::{DevicePixelRatio, Rect};
/// use flui_layer::{DecorationTrack, Layer, PictureMotionLayer, TrackTime};
/// use flui_painting::styling::{BoxDecoration, Color};
///
/// let red = DecorationTrack::still(BoxDecoration::with_color(Color::RED));
/// let rect = Rect::from_xywh(0.0, 0.0, 40.0, 20.0);
/// let layer = PictureMotionLayer::decoration(red, rect, DevicePixelRatio::ONE);
/// assert_eq!(layer.reach(), rect);
/// assert_eq!(layer.picture_at(TrackTime::REST).len(), 1);
/// assert_eq!(Layer::from(layer).kind_name(), "PictureMotion");
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct PictureMotionLayer {
    picture: MovingPicture,
}

/// What a [`PictureMotionLayer`] draws.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum MovingPicture {
    /// The decoration of a box (ADR-0439 §2).
    Decoration(MovingDecoration),
    /// A line lit in parts, its figure moved by `origin` (ADR-0606 §2).
    Line {
        /// The line and its phase.
        track: LineTrack,
        /// How far it stands from where its figure says.
        origin: Offset,
    },
}

/// A box and the motion of its decoration.
#[derive(Debug, Clone, PartialEq)]
pub struct MovingDecoration {
    track: DecorationTrack,
    rect: Rect<f64>,
    ratio: DevicePixelRatio,
}

impl PictureMotionLayer {
    /// Draws the decoration `track` has over `rect`, a border's widths resolved at `ratio`
    /// (ADR-0425 §5).
    #[must_use]
    pub const fn decoration(
        track: DecorationTrack,
        rect: Rect<f64>,
        ratio: DevicePixelRatio,
    ) -> Self {
        Self {
            picture: MovingPicture::Decoration(MovingDecoration { track, rect, ratio }),
        }
    }

    /// Draws the line `track` has.
    #[must_use]
    pub const fn line(track: LineTrack) -> Self {
        Self {
            picture: MovingPicture::Line {
                track,
                origin: Offset::ZERO,
            },
        }
    }

    /// The motion.
    #[inline]
    #[must_use]
    pub const fn picture(&self) -> &MovingPicture {
        &self.picture
    }

    /// The picture at `at`: the one read the raster side takes at each tick.
    #[must_use]
    pub fn picture_at(&self, at: TrackTime) -> DisplayList {
        match &self.picture {
            MovingPicture::Decoration(moving) => moving.drawn(&moving.track.decoration_at(at)),
            MovingPicture::Line { track, origin } => {
                let mut canvas = Canvas::new();
                (track.line()).paint_from(*origin, track.phase_at(at), &mut canvas);
                canvas.finish()
            }
        }
    }

    /// The bounds of all it draws at any time.
    #[must_use]
    pub fn reach(&self) -> Rect<f64> {
        match &self.picture {
            MovingPicture::Decoration(moving) => moving.reach(),
            MovingPicture::Line { track, origin } => track.line().reach().translate_offset(*origin),
        }
    }

    /// When the picture stands from: [`TrackTime::REST`] where that is never.
    #[must_use]
    pub fn settles_at(&self) -> TrackTime {
        match &self.picture {
            MovingPicture::Decoration(moving) => moving.track.settles_at(),
            MovingPicture::Line { track, .. } => track.settles_at(),
        }
    }

    /// Whether it shows otherwise at `to` than at `from`.
    #[must_use]
    pub fn moves_between(&self, from: TrackTime, to: TrackTime) -> bool {
        match &self.picture {
            MovingPicture::Decoration(moving) => moving.track.moves_between(from, to),
            MovingPicture::Line { track, .. } => track.moves_between(from, to),
        }
    }

    /// The same layer over the picture moved by `by`.
    #[must_use]
    pub fn translated(mut self, by: Offset) -> Self {
        match &mut self.picture {
            MovingPicture::Decoration(moving) => moving.rect = moving.rect.translate_offset(by),
            MovingPicture::Line { origin, .. } => *origin += by,
        }
        self
    }
}

impl MovingDecoration {
    /// The motion of the decoration.
    #[must_use]
    pub const fn track(&self) -> &DecorationTrack {
        &self.track
    }

    /// The box that is decorated. A shadow and a border may lie outside it.
    #[must_use]
    pub const fn rect(&self) -> Rect<f64> {
        self.rect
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
    fn reach(&self) -> Rect<f64> {
        let borders = self.track.ends().filter_map(|end| end.border);
        let widths = borders
            .flat_map(|border| [border.left, border.top, border.right, border.bottom])
            .filter_map(|side| side.map(|side| side.width))
            .filter(|width| *width > 0.0 && width.is_finite());
        // A width is rounded to whole device pixels.
        let border = widths.fold(0.0, |most, width| {
            f64::max(most, width + self.ratio.get().recip())
        });

        // The least blur reaches further than none, and a shadow may be on its way to one.
        let least = BlurSigma::from_blur_radius(f64::MIN_POSITIVE).map_or(0.0, BlurSigma::reach);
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
            blur = f64::max(blur, sigma.reach()).max(least);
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
}
