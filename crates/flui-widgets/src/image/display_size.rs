//! [`DisplaySize`]: the size of a source an [`Image`](crate::Image) asks a
//! load to keep, from the constraints its last layout wrote, the device pixel
//! ratio and the placement (ADR-0422 §2, §3).

use flui_foundation::geometry::Size;
use flui_objects::RenderImage;
use flui_painting::paint::{ImageRequest, decode_step};
use flui_painting::{BoxFit, ImagePlacement};
use flui_rendering::constraints::BoxConstraints;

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
        placement: ImagePlacement,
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
    pub(super) fn request(self, held: Option<Held>) -> ImageRequest {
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
pub(super) struct Held {
    /// The size of the source the pixels were decoded from.
    pub(super) source: (u32, u32),
    /// The pixels' own size.
    pub(super) pixels: (u32, u32),
}
