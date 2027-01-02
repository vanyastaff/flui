//! [`DisplaySize`]: the size of a source an [`Image`](crate::Image) asks a
//! load to keep, from the constraints its last layout wrote, the device pixel
//! ratio and the placement (ADR-0422 §2, §3).

use flui_foundation::geometry::Size;
use flui_objects::RenderImage;
use flui_painting::paint::{ImageRequest, decode_step};
use flui_painting::{BoxFit, ImagePlacement};
use flui_rendering::constraints::BoxConstraints;

use super::image::Placement;

/// What an `Image` needs of its source: all of it, or the pixels its layout
/// draws, a step of `2^(-1/4)` at most above them on each axis.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum DisplaySize {
    /// The source at its own size: asked by `Image::full_resolution`, and by
    /// a placement whose drawn size does not follow the box
    /// (`BoxFit::None`, which draws the source at its natural size, and a
    /// nine-slice, whose centre is in source pixels).
    Full,
    /// The pixels a box laid out under `constraints` draws with `fit`, at
    /// `ratio` device pixels per logical pixel.
    Laid {
        /// The constraints of the last layout, the image's own `width` and
        /// `height` folded in.
        constraints: BoxConstraints,
        /// Device pixels per logical pixel.
        ratio: f64,
        /// How the source is scaled into the box.
        fit: BoxFit,
    },
}

impl DisplaySize {
    /// The size an image laid out under `constraints` at `ratio`, placed by
    /// `placement`, needs: the source whenever `full_resolution` is set.
    pub(super) fn of(
        constraints: BoxConstraints,
        ratio: f64,
        placement: Placement,
        full_resolution: bool,
    ) -> Self {
        if full_resolution {
            return Self::Full;
        }
        match placement {
            ImagePlacement::Fitted { fit, .. } if fit != BoxFit::None => Self::Laid {
                constraints,
                ratio,
                fit,
            },
            _ => Self::Full,
        }
    }

    /// The pixels kept of a source of `source` pixels, each axis in
    /// `1..=source`.
    ///
    /// The box is the one `RenderImage` takes for the source at a scale of
    /// one (the `Image` widget's), the fit scales the whole source by its
    /// factor on each axis (two for `Fill`; a cropping fit draws the source
    /// past the box, and a repeat draws copies at the same scale, so
    /// alignment and repetition change nothing), and each axis keeps the
    /// smallest step at least as large as it is drawn in device pixels.
    pub(super) fn decode_size(self, source: (u32, u32)) -> (u32, u32) {
        let Self::Laid {
            constraints,
            ratio,
            fit,
        } = self
        else {
            return (source.0.max(1), source.1.max(1));
        };
        let natural = Size::new(f64::from(source.0), f64::from(source.1));
        let shown = RenderImage::box_size(&constraints, natural, 1.0);
        let fitted = fit.apply(natural, shown);
        // An empty box or source draws nothing: one pixel stands for it.
        if !(fitted.source.width > 0.0 && fitted.source.height > 0.0) {
            return (1, 1);
        }
        // The whole source at the fit's scale, in device pixels. A
        // non-finite product keeps the source (`decode_step`).
        let drawn_width = natural.width * (fitted.destination.width / fitted.source.width) * ratio;
        let drawn_height =
            natural.height * (fitted.destination.height / fitted.source.height) * ratio;
        (
            decode_step(source.0, drawn_width).max(1),
            decode_step(source.1, drawn_height).max(1),
        )
    }

    /// The request a load is asked with: the size
    /// [`decode_size`](Self::decode_size) answers, raised on each axis to the
    /// pixels `held` when the source has the size they were decoded from,
    /// so an answer that keeps the request also covers the pixels shown.
    pub(super) fn request(self, held: Option<RetainedSize>) -> ImageRequest {
        match self {
            Self::Full => ImageRequest::full(),
            Self::Laid { .. } => ImageRequest::new(move |source| {
                let need = self.decode_size(source);
                match held {
                    Some(held) if held.source == source => {
                        (need.0.max(held.pixels.0), need.1.max(held.pixels.1))
                    }
                    _ => need,
                }
            }),
        }
    }
}

/// Pixels shown of a source, which an upgrade's request keeps at least.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct RetainedSize {
    /// The size of the source the pixels were decoded from.
    pub(super) source: (u32, u32),
    /// The pixels' own size.
    pub(super) pixels: (u32, u32),
}

#[cfg(test)]
mod tests {
    //! [`DisplaySize`] is the pure part of the size an `Image` asks for: each axis it answers
    //! lies in `1..=source`, at the step its layout draws, and a request raises it to the pixels
    //! held only for the source those pixels were decoded from.

    use flui_foundation::geometry::Size;
    use flui_painting::{Alignment, BoxFit, ImagePlacement};
    use flui_rendering::constraints::BoxConstraints;

    use super::{DisplaySize, RetainedSize};

    const SOURCE: (u32, u32) = (400, 300);

    fn laid(constraints: BoxConstraints, ratio: f64, fit: BoxFit) -> DisplaySize {
        DisplaySize::Laid {
            constraints,
            ratio,
            fit,
        }
    }

    fn tight(width: f64, height: f64) -> BoxConstraints {
        BoxConstraints::tight(Size::new(width, height))
    }

    #[test]
    fn each_axis_kept_is_the_step_drawn_within_the_source() {
        /// A case: its name, the size asked, the source and the pixels kept.
        type Kept = (&'static str, DisplaySize, (u32, u32), (u32, u32));
        let cases: [Kept; 13] = [
            ("the whole source", DisplaySize::Full, SOURCE, SOURCE),
            (
                "the whole of an empty source",
                DisplaySize::Full,
                (0, 0),
                (1, 1),
            ),
            ("the whole of one pixel", DisplaySize::Full, (1, 1), (1, 1)),
            (
                "a box of no size",
                laid(tight(0.0, 0.0), 2.0, BoxFit::Contain),
                SOURCE,
                (1, 1),
            ),
            (
                "a box of a quarter pixel",
                laid(tight(0.25, 0.25), 1.0, BoxFit::Contain),
                SOURCE,
                (1, 1),
            ),
            // An extent of the smallest positive `f64` underflows the cover's crop of the source
            // to zero on that axis, and a crop of no width or height draws nothing.
            (
                "a cover of a box so narrow it crops no column of the source",
                laid(tight(f64::from_bits(1), 50.0), 2.0, BoxFit::Cover),
                SOURCE,
                (1, 1),
            ),
            (
                "a cover of a box so flat it crops no row of the source",
                laid(tight(50.0, f64::from_bits(1)), 2.0, BoxFit::Cover),
                SOURCE,
                (1, 1),
            ),
            (
                "a source one pixel wide",
                laid(tight(50.0, 50.0), 2.0, BoxFit::Contain),
                (1, 300),
                (1, 107),
            ),
            (
                "a source one pixel tall",
                laid(tight(50.0, 50.0), 2.0, BoxFit::Contain),
                (400, 1),
                (100, 1),
            ),
            // A cover of 106.5 draws the width at 142 device pixels, the step of 141.4 rounded
            // up; a pixel more of source would draw it past that step.
            (
                "a width drawn at its step",
                laid(tight(106.5, 106.5), 1.0, BoxFit::Cover),
                SOURCE,
                (142, 107),
            ),
            // The box is the source's at a scale of one, 400 by 300, not the 1000 by 750 the
            // constraints allow.
            (
                "a loose box larger than the source, below a ratio of one",
                laid(
                    BoxConstraints::loose(Size::new(1000.0, 1000.0)),
                    0.5,
                    BoxFit::Contain,
                ),
                SOURCE,
                (200, 150),
            ),
            (
                "a contained box",
                laid(tight(50.0, 50.0), 2.0, BoxFit::Contain),
                SOURCE,
                (100, 75),
            ),
            (
                "a box past the source",
                laid(tight(300.0, 300.0), 2.0, BoxFit::Contain),
                SOURCE,
                SOURCE,
            ),
        ];
        for (case, size, source, kept) in cases {
            assert_eq!(size.decode_size(source), kept, "{case}");
        }
    }

    #[test]
    fn a_placement_whose_drawn_size_does_not_follow_the_box_keeps_the_source() {
        let constraints = tight(50.0, 50.0);
        for (case, placement, full_resolution, expected) in [
            (
                "none, below a ratio of one",
                ImagePlacement::fitted(BoxFit::None, Alignment::CENTER),
                false,
                DisplaySize::Full,
            ),
            (
                "a nine-slice",
                ImagePlacement::sliced(flui_foundation::geometry::Rect::from_ltrb(
                    1.0, 1.0, 2.0, 2.0,
                )),
                false,
                DisplaySize::Full,
            ),
            (
                "contain at full resolution",
                ImagePlacement::fitted(BoxFit::Contain, Alignment::CENTER),
                true,
                DisplaySize::Full,
            ),
            (
                "contain",
                ImagePlacement::fitted(BoxFit::Contain, Alignment::CENTER),
                false,
                laid(constraints, 0.5, BoxFit::Contain),
            ),
        ] {
            assert_eq!(
                DisplaySize::of(constraints, 0.5, placement.into(), full_resolution),
                expected,
                "{case}"
            );
        }
    }

    #[test]
    fn a_request_keeps_the_pixels_held_only_of_the_source_they_were_decoded_from() {
        let size = laid(tight(50.0, 50.0), 2.0, BoxFit::Contain);
        let pixels = (200, 150);
        for (case, held_source, kept) in [
            ("the same source", SOURCE, pixels),
            ("a source of another size", (800, 600), (100, 75)),
        ] {
            let request = size.request(Some(RetainedSize {
                source: held_source,
                pixels,
            }));
            assert_eq!(request.decode_size(SOURCE), kept, "{case}");
        }
    }
}
