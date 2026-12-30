//! An image made smaller by the mean of the pixels each of its own covers, and one laid over another.

use super::Image;
use crate::error::{Error, Result};

impl Image {
    /// The image at `width` by `height`, neither larger than it is. Each pixel is the mean of
    /// those it covers, one it covers in part counted by that part, and each by how opaque it is,
    /// so a transparent pixel's colour shows nowhere.
    ///
    /// # Errors
    ///
    /// [`Error::InvalidArgument`] when a side is zero or longer than the image's.
    pub(crate) fn shrunk(&self, width: u32, height: u32) -> Result<Self> {
        if width == 0 || height == 0 || width > self.width || height > self.height {
            return Err(Error::invalid_argument(format!(
                "a {} x {} image does not shrink to {width} x {height}",
                self.width, self.height
            )));
        }
        let columns = shares(self.width, width);
        let rows = shares(self.height, height);
        let covered =
            f64::from(self.width) / f64::from(width) * f64::from(self.height) / f64::from(height);
        let covered = covered as f32;
        let across = width as usize;
        let mut rgba = Vec::with_capacity(across * height as usize * 4);
        // A row of the image falls in one row of the result, or in two it is on the edge of.
        let mut sums = vec![[0.0_f32; 4]; across];
        let mut next = sums.clone();
        let mut line = sums.clone();
        for (row, share) in self.rgba.chunks_exact(self.width as usize * 4).zip(&rows) {
            line.fill([0.0; 4]);
            for (pixel, share) in row.as_chunks::<4>().0.iter().zip(&columns) {
                let [red, green, blue, alpha] = pixel.map(f32::from);
                let pixel = [red * alpha, green * alpha, blue * alpha, alpha];
                add(&mut line[share.into], pixel, share.part);
                if share.part < 1.0 {
                    add(&mut line[share.into + 1], pixel, 1.0 - share.part);
                }
            }
            for ((sum, next), pixel) in sums.iter_mut().zip(&mut next).zip(&line) {
                add(sum, *pixel, share.part);
                add(next, *pixel, 1.0 - share.part);
            }
            if share.ends {
                rgba.extend(sums.iter().flat_map(|sum| mean(*sum, covered)));
                std::mem::swap(&mut sums, &mut next);
                next.fill([0.0; 4]);
            }
        }
        Self::try_new(width, height, rgba)
    }

    /// Copies `image` over this one with its top left corner at (`x`, `y`), as far as it reaches.
    pub(crate) fn paste(&mut self, image: &Self, x: u32, y: u32) {
        let (left, across) = (x as usize * 4, self.width as usize * 4);
        let wide = (image.width as usize * 4).min(across.saturating_sub(left));
        if wide == 0 {
            return;
        }
        let rows = self.rgba.chunks_exact_mut(across).skip(y as usize);
        for (row, line) in rows.zip(image.rgba.chunks_exact(image.width as usize * 4)) {
            row[left..left + wide].copy_from_slice(&line[..wide]);
        }
    }
}

fn add(sum: &mut [f32; 4], pixel: [f32; 4], part: f32) {
    for (sum, value) in sum.iter_mut().zip(pixel) {
        *sum += value * part;
    }
}

/// The colour of a sum over `covered` pixels, each counted by how opaque it is.
fn mean([red, green, blue, alpha]: [f32; 4], covered: f32) -> [u8; 4] {
    if alpha <= 0.0 {
        return [0; 4];
    }
    // A mean of bytes is a byte, and the conversion saturates.
    [red / alpha, green / alpha, blue / alpha, alpha / covered].map(|value| value.round() as u8)
}

/// Where a row or a column of the image falls in the smaller one.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Share {
    /// The first of the smaller image's it falls in.
    into: usize,
    /// How much of it falls there; the rest falls in the one after.
    part: f32,
    /// Whether it is the last to fall there.
    ends: bool,
}

/// Where each of `from` pixels falls when they are made `to`.
fn shares(from: u32, to: u32) -> Vec<Share> {
    let (from, to) = (u64::from(from), u64::from(to));
    (0..from)
        .map(|at| {
            let into = at * to / from;
            // Where the smaller image's pixel ends, past where this one starts, both in parts of
            // `to`: whole numbers, so no pixel is counted twice or left out by rounding.
            let room = (into + 1) * from - at * to;
            Share {
                into: into as usize,
                part: room.min(to) as f32 / to as f32,
                ends: room <= to,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(width: u32, pixels: &[[u8; 4]]) -> Image {
        let height = u32::try_from(pixels.len()).expect("a small image") / width;
        Image::try_new(width, height, pixels.concat()).expect("whole rows")
    }

    const RED: [u8; 4] = [200, 0, 0, 255];
    const BLUE: [u8; 4] = [0, 0, 100, 255];

    #[test]
    fn a_pixel_is_the_mean_of_those_it_covers() {
        let halved = image(4, &[RED, RED, RED, BLUE, RED, RED, BLUE, BLUE]).shrunk(2, 1);
        assert_eq!(halved.expect("smaller"), image(2, &[RED, [50, 0, 75, 255]]));
        // Three into two: the middle one is half in each.
        let table = [
            (3, (2, 1), vec![[133, 0, 33, 255], BLUE]),
            (1, (1, 2), vec![[133, 0, 33, 255], BLUE]),
        ];
        for (width, (wide, high), made) in table {
            let shrunk = image(width, &[RED, BLUE, BLUE]).shrunk(wide, high);
            assert_eq!(shrunk.expect("smaller"), image(wide, &made));
        }
    }

    /// The colour under a transparent pixel is not drawn, so it tints nothing.
    #[test]
    fn a_transparent_pixel_gives_no_colour() {
        let shrunk = image(2, &[RED, [0, 255, 0, 0]]).shrunk(1, 1);
        assert_eq!(shrunk.expect("smaller"), image(1, &[[200, 0, 0, 128]]));
        let clear = image(2, &[[0, 255, 0, 0]; 2]).shrunk(1, 1);
        assert_eq!(clear.expect("smaller"), image(1, &[[0; 4]]));
    }

    /// At any size every pixel is counted once: an image of one colour stays it, and its own size
    /// is itself.
    #[test]
    fn an_image_of_one_colour_keeps_it_at_any_size() {
        let whole = Image::filled(37, 23, [9, 80, 201, 255]).expect("small");
        for (width, height) in [(37, 23), (36, 22), (18, 23), (37, 1), (5, 7), (1, 1)] {
            let shrunk = whole.shrunk(width, height).expect("smaller");
            assert_eq!(
                shrunk,
                Image::filled(width, height, [9, 80, 201, 255]).expect("small")
            );
        }
        for (width, height) in [(0, 1), (1, 0), (38, 23), (37, 24)] {
            assert!(whole.shrunk(width, height).is_err(), "{width} x {height}");
        }
    }
}
