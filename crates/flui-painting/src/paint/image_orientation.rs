//! An image stored as its camera's sensor read it, turned the way its Exif says to
//! show it (the `Orientation` tag, CIPA DC-008 §4.6.4).

use image::metadata::Orientation;
use image::{ImageBuffer, Pixel, Rgba};

/// The side, in pixels, of the squares a transposition copies: small enough that the
/// rows it reads and the rows it writes all stay in the first cache.
const SQUARE: usize = 16;

/// What the stored pixels go through to be the shown ones: the axes trade places,
/// then each row runs the other way, then the rows do.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Turn {
    axes_traded: bool,
    rows_mirrored: bool,
    rows_reversed: bool,
}

impl Turn {
    /// The turn the Exif body `exif` asks for, none for a body without a readable
    /// orientation.
    pub(super) fn of_exif(exif: &[u8]) -> Self {
        Orientation::from_exif_chunk(exif).map_or_default(Self::from)
    }

    /// The size an image of `size` pixels has once it is turned, and as well the
    /// stored size of one shown at `size`.
    pub(super) fn size(self, (width, height): (u32, u32)) -> (u32, u32) {
        if self.axes_traded {
            (height, width)
        } else {
            (width, height)
        }
    }

    /// `image` turned.
    #[expect(
        clippy::expect_used,
        reason = "a turn moves the samples and neither adds nor drops one"
    )]
    pub(super) fn image<S>(
        self,
        image: ImageBuffer<Rgba<S>, Vec<S>>,
    ) -> ImageBuffer<Rgba<S>, Vec<S>>
    where
        S: Copy + Default,
        Rgba<S>: Pixel<Subpixel = S>,
    {
        let stored = image.dimensions();
        let samples = self.samples::<4, S>(image.into_raw(), stored);
        let (width, height) = self.size(stored);
        ImageBuffer::from_raw(width, height, samples)
            .expect("BUG: a turn keeps the number of samples")
    }

    /// The `size` pixels of `CHANNELS` samples each in `samples`, turned: in place, or
    /// through one buffer of their size where the axes trade places.
    pub(super) fn samples<const CHANNELS: usize, S: Copy + Default>(
        self,
        mut samples: Vec<S>,
        size: (u32, u32),
    ) -> Vec<S> {
        if self.axes_traded {
            samples = transposed::<CHANNELS, S>(&samples, size.0 as usize);
        }
        let row = self.size(size).0 as usize;
        let pixels = samples.as_chunks_mut::<CHANNELS>().0;
        match (self.rows_mirrored, self.rows_reversed) {
            (false, false) => {}
            (true, false) => pixels
                .chunks_exact_mut(row.max(1))
                .for_each(<[[S; CHANNELS]]>::reverse),
            (false, true) => {
                let mut rows = pixels.chunks_exact_mut(row.max(1));
                while let (Some(first), Some(last)) = (rows.next(), rows.next_back()) {
                    first.swap_with_slice(last);
                }
            }
            (true, true) => pixels.reverse(),
        }
        samples
    }
}

impl From<Orientation> for Turn {
    fn from(orientation: Orientation) -> Self {
        let (axes_traded, rows_mirrored, rows_reversed) = match orientation {
            Orientation::NoTransforms => (false, false, false),
            Orientation::FlipHorizontal => (false, true, false),
            Orientation::Rotate180 => (false, true, true),
            Orientation::FlipVertical => (false, false, true),
            Orientation::Rotate90FlipH => (true, false, false),
            Orientation::Rotate90 => (true, true, false),
            Orientation::Rotate270FlipH => (true, true, true),
            Orientation::Rotate270 => (true, false, true),
        };
        Self {
            axes_traded,
            rows_mirrored,
            rows_reversed,
        }
    }
}

/// `samples`, in rows of `width` pixels of `CHANNELS` samples, with column `x` as row
/// `x`: a [`SQUARE`] at a time, since a whole row read at once writes a line of the
/// cache for each of its pixels and finds none of them there for the next row.
fn transposed<const CHANNELS: usize, S: Copy + Default>(samples: &[S], width: usize) -> Vec<S> {
    let mut out = vec![S::default(); samples.len()];
    let from = samples.as_chunks::<CHANNELS>().0;
    let into = out.as_chunks_mut::<CHANNELS>().0;
    let height = from.len().checked_div(width).unwrap_or(0);
    for top in (0..height).step_by(SQUARE) {
        let bottom = height.min(top + SQUARE);
        for left in (0..width).step_by(SQUARE) {
            let right = width.min(left + SQUARE);
            for y in top..bottom {
                let row = &from[y * width + left..y * width + right];
                for (x, &pixel) in (left..right).zip(row) {
                    into[x * height + y] = pixel;
                }
            }
        }
    }
    out
}
