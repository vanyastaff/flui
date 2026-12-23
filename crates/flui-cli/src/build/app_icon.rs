//! The application's icon: the one PNG `flui.toml` names, from which a
//! package takes the sizes its platform shows.
//!
//! ```toml
//! [app]
//! icon = "assets/icon.png"   # relative to flui.toml: 1024x1024 pixels, opaque
//! ```
//!
//! An iOS bundle carries it as an asset catalog, which App Store Connect asks
//! of every upload (`apple_icon`); a Linux desktop shows it at the sizes the
//! desktop entry's theme names (`linux_desktop`). The size is the one the App
//! Store shows, the largest any platform asks for, so each smaller one is
//! scaled down from it. It is opaque: the App Store refuses an icon with an
//! alpha channel, and each platform cuts its own shape.

use std::path::Path;

use crate::build::error::{BuildError, BuildResult};
use crate::build::util::png;

/// The pixels of the icon's width and of its height.
pub(crate) const SIDE: u32 = 1024;

/// The most bytes the icon file may take: four bytes a pixel, more than a PNG
/// of its size compresses to, with room for its metadata.
const MAX_BYTES: u64 = 5 * 1024 * 1024;

/// The application's icon, read and checked.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct AppIcon {
    /// The PNG file's bytes: [`SIDE`] pixels square, opaque.
    png: Vec<u8>,
    /// Its pixels, three bytes each, row by row.
    rgb: Vec<u8>,
}

impl std::fmt::Debug for AppIcon {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("AppIcon")
            .field("png_bytes", &self.png.len())
            .finish_non_exhaustive()
    }
}

impl AppIcon {
    /// The icon `flui.toml` in `project_dir` names as `named`, relative to it
    /// unless absolute.
    ///
    /// # Errors
    ///
    /// [`BuildError::InvalidConfig`] naming `[app] icon` for a file that is
    /// missing, is not a whole PNG of at most 5 MiB, is not 1024 pixels
    /// square, or may hold a transparent pixel.
    pub(crate) fn read(project_dir: &Path, named: &Path) -> BuildResult<Self> {
        let path = project_dir.join(named);
        let refuse = |reason: String| {
            BuildError::invalid_config("[app] icon", format!("{}: {reason}", path.display()))
        };
        let bytes = png::read(&path, MAX_BYTES)
            .map_err(refuse)?
            .ok_or_else(|| refuse("there is no such file".to_owned()))?;
        let header = png::Header::of(&bytes)
            .expect("BUG: `png::read` gives only bytes that start with a PNG header");
        if (header.width, header.height) != (SIDE, SIDE) {
            return Err(refuse(format!(
                "it is {}x{} pixels; an application icon is {SIDE}x{SIDE}",
                header.width, header.height
            )));
        }
        if png::has_transparency(&bytes) {
            return Err(refuse(
                "it has an alpha channel: one icon serves every platform, and the App Store refuses \
                 one with transparency, so save it opaque"
                    .to_owned(),
            ));
        }
        let rgb = png::opaque_pixels(&bytes)
            .map_err(|reason| refuse(format!("its picture cannot be read: {reason}")))?;
        Ok(Self { png: bytes, rgb })
    }

    /// Write the icon's PNG at `path`.
    pub(crate) fn write(&self, path: &Path) -> std::io::Result<()> {
        std::fs::write(path, &self.png)
    }

    /// The PNG of the icon at `side` pixels square, each the mean of the
    /// pixels it stands for, taken in linear light so that thin light strokes
    /// keep their weight.
    pub(crate) fn scaled(&self, side: ScaledSide) -> Vec<u8> {
        let side = side as u32;
        let step = usize::try_from(SIDE / side).expect("BUG: at most 1024");
        let (from, to) = (to_usize(SIDE), to_usize(side));
        let area = f32::from(u16::try_from(step * step).expect("BUG: at most 64 pixels"));
        let linear: [f32; 256] = std::array::from_fn(|sample| {
            to_linear(f32::from(u8::try_from(sample).expect("BUG: below 256")) / 255.0)
        });
        let mut scaled = Vec::with_capacity(to * to * 3);
        for row in 0..to {
            for column in 0..to {
                for channel in 0..3 {
                    let mut sum = 0.0;
                    for y in row * step..(row + 1) * step {
                        for x in column * step..(column + 1) * step {
                            sum += linear[usize::from(self.rgb[(y * from + x) * 3 + channel])];
                        }
                    }
                    scaled.push(to_sample(sum / area));
                }
            }
        }
        png::of_opaque_pixels(side, &scaled)
    }
}

/// The sides the icon is scaled to: those a desktop's icon theme keeps for an
/// application, up to the largest a Flatpak may export.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ScaledSide {
    Px128 = 128,
    Px256 = 256,
    Px512 = 512,
}

fn to_usize(side: u32) -> usize {
    usize::try_from(side).expect("BUG: at most 1024")
}

/// The sRGB transfer function's inverse and the function itself
/// (<https://www.w3.org/TR/css-color-4/#color-conversion-code>).
fn to_linear(sample: f32) -> f32 {
    if sample <= 0.04045 {
        sample / 12.92
    } else {
        ((sample + 0.055) / 1.055).powf(2.4)
    }
}

fn to_sample(linear: f32) -> u8 {
    let encoded = if linear <= 0.003_130_8 {
        linear * 12.92
    } else {
        1.055_f32.mul_add(linear.powf(1.0 / 2.4), -0.055)
    };
    // In range by construction, a mean of values in 0..=1.
    (encoded * 255.0).round() as u8
}

/// An icon [`AppIcon::read`] takes, one colour all over, for a test that
/// packages one.
#[cfg(test)]
pub(crate) fn sample() -> AppIcon {
    let rgb = [0x12, 0x5b, 0xd6].repeat(to_usize(SIDE) * to_usize(SIDE));
    AppIcon {
        png: png::of_opaque_pixels(SIDE, &rgb),
        rgb,
    }
}

#[cfg(test)]
mod tests {
    use super::{AppIcon, MAX_BYTES, SIDE, ScaledSide, sample, to_usize};
    use crate::build::util::png::header_only;
    use std::path::Path;

    /// Every refusal names `[app] icon` and the file, and says what is wrong
    /// with it; an opaque PNG of the App Store's size is taken as it is.
    #[test]
    fn an_icon_is_an_opaque_png_of_the_stores_size() {
        const RGB: u8 = 2;
        const RGBA: u8 = 6;
        let project = tempfile::tempdir().expect("a project");
        let named = Path::new("icon.png");
        let read = || AppIcon::read(project.path(), named);
        let refused = |reason: &str| {
            let error = read().expect_err(reason).to_string();
            assert!(
                error.contains("[app] icon")
                    && error.contains("icon.png")
                    && error.contains(reason),
                "{reason}: {error}"
            );
        };
        refused("there is no such file");

        let good = sample().png;
        let mut oversized = good.clone();
        oversized.resize(usize::try_from(MAX_BYTES).expect("5 MiB") + 1, 0);
        for (bytes, reason) in [
            (b"GIF89a".to_vec(), "not a PNG file"),
            (header_only(SIDE, SIDE - 1, RGB, &[]), "it is 1024x1023"),
            (header_only(512, 512, RGB, &[]), "it is 512x512"),
            (header_only(SIDE, SIDE, RGBA, &[]), "alpha channel"),
            (
                header_only(SIDE, SIDE, RGB, &[b"tRNS", b"IDAT"]),
                "alpha channel",
            ),
            (oversized, "above the"),
            (header_only(SIDE, SIDE, RGB, &[b"IDAT"]), "cannot be read"),
            (good[..good.len() / 2].to_vec(), "cannot be read"),
        ] {
            std::fs::write(project.path().join(named), bytes).expect("an icon");
            refused(reason);
        }

        std::fs::write(project.path().join(named), &good).expect("an icon");
        let icon = read().expect("an icon");
        let copy = project.path().join("copy.png");
        icon.write(&copy).expect("written");
        assert_eq!(std::fs::read(copy).expect("the copy"), good);
    }

    /// Each smaller icon is a PNG of its size whose pixels are the mean light
    /// of those they stand for: a black and white checker is the middle grey
    /// of light, not of sample values, and an edge on a pixel's border stays.
    #[test]
    fn a_smaller_icon_keeps_the_light_of_the_whole_one() {
        let side = to_usize(SIDE);
        let mut icon = sample();
        for (index, pixel) in icon.rgb.as_chunks_mut::<3>().0.iter_mut().enumerate() {
            let (row, column) = (index / side, index % side);
            let checker = if (row + column) % 2 == 0 { 255 } else { 0 };
            *pixel = if row < side / 2 {
                [checker; 3]
            } else {
                [0x12, 0x5b, 0xd6]
            };
        }
        for (scaled, pixels) in [
            (ScaledSide::Px128, 128),
            (ScaledSide::Px256, 256),
            (ScaledSide::Px512, 512),
        ] {
            let picture = image::load_from_memory(&icon.scaled(scaled))
                .expect("a PNG")
                .to_rgb8();
            assert_eq!(picture.dimensions(), (pixels, pixels));
            assert_eq!(picture.get_pixel(0, pixels / 2 - 1).0, [188; 3]);
            assert_eq!(
                picture.get_pixel(pixels - 1, pixels / 2).0,
                [0x12, 0x5b, 0xd6]
            );
        }
    }

    /// A colour that fills a whole pixel of the smaller icon stays that
    /// colour, the darkest ones too, which sRGB encodes by a line of its own.
    #[test]
    fn a_colour_of_an_icon_survives_the_scaling() {
        let side = to_usize(SIDE);
        let blocks = to_usize(ScaledSide::Px128 as u32);
        let block = side / blocks;
        let grey = |row: usize, column: usize| (row * blocks + column) % 256;
        let mut icon = sample();
        for (index, pixel) in icon.rgb.as_chunks_mut::<3>().0.iter_mut().enumerate() {
            let level = grey(index / side / block, index % side / block);
            *pixel = [u8::try_from(level).expect("below 256"); 3];
        }
        let picture = image::load_from_memory(&icon.scaled(ScaledSide::Px128))
            .expect("a PNG")
            .to_rgb8();
        for (column, row, pixel) in picture.enumerate_pixels() {
            let level = grey(to_usize(row), to_usize(column));
            assert_eq!(pixel.0.map(usize::from), [level; 3], "{column}, {row}");
        }
    }
}
