//! The picture a window system shows for a window ([`WindowIcon`]): in its
//! title bar, the taskbar, the window switcher.
//!
//! A window system asks for sizes of its own (16 and 32 pixels on Windows at
//! 100%, 20 and 40 at 125%, whatever a Wayland compositor announces), which
//! change with the display. An application gives the picture at the sizes it
//! drew, and [`WindowIcon::at_side`] answers any size from them, so a host
//! never hands the window system a picture to scale: Win32 scales one with a
//! nearest or bilinear filter that drops the thin lines of a large picture.

use flui_foundation::ShortSort as _;
use std::sync::Arc;

/// One picture of a [`WindowIcon`]: a square of straight-alpha sRGB pixels.
///
/// The pixels are shared: a clone costs a reference count, and equality looks
/// at them only when the two images do not share them.
///
/// ```
/// use flui_platform::{IconImage, IconImageError};
///
/// let square = IconImage::try_new(2, vec![255; 16])?;
/// assert_eq!(square.side(), 2);
/// assert_eq!(
///     IconImage::try_new(2, vec![255; 12]),
///     Err(IconImageError::PixelCount { expected: 16, found: 12 })
/// );
/// # Ok::<(), IconImageError>(())
/// ```
#[derive(Clone)]
pub struct IconImage {
    side: u16,
    rgba: Arc<[u8]>,
}

impl IconImage {
    /// The longest side an image may have, in pixels: the side the stores ask
    /// an application's picture at, so that one file serves both.
    pub const MAX_SIDE: u16 = 1024;

    /// An image `side` by `side` pixels from `rgba`, four bytes per pixel
    /// (red, green, blue, straight alpha), row by row from the top.
    ///
    /// # Errors
    /// [`IconImageError::Empty`] for a side of zero and
    /// [`IconImageError::TooLarge`] for a side above
    /// [`MAX_SIDE`](Self::MAX_SIDE), both checked before the pixels are looked
    /// at; [`IconImageError::PixelCount`] when `rgba` is not four bytes per
    /// pixel.
    pub fn try_new(side: u16, rgba: impl Into<Arc<[u8]>>) -> Result<Self, IconImageError> {
        if side == 0 {
            return Err(IconImageError::Empty);
        }
        if side > Self::MAX_SIDE {
            return Err(IconImageError::TooLarge { side });
        }
        // At most 1024 * 1024 * 4 bytes: no side above `MAX_SIDE` reaches here.
        let expected = usize::from(side) * usize::from(side) * 4;
        let rgba = rgba.into();
        if rgba.len() != expected {
            return Err(IconImageError::PixelCount {
                expected,
                found: rgba.len(),
            });
        }
        Ok(Self { side, rgba })
    }

    /// The width and the height in pixels, `1..=MAX_SIDE`.
    #[must_use]
    pub const fn side(&self) -> u16 {
        self.side
    }

    /// The pixels: `side * side * 4` bytes, red, green, blue and straight
    /// alpha, row by row from the top.
    #[must_use]
    pub fn rgba(&self) -> &[u8] {
        &self.rgba
    }

    /// This picture at `side` pixels, a side below its own: each pixel is the
    /// mean of the area it covers, weighted by alpha and taken in linear
    /// light, so a thin light line on a dark ground keeps its brightness and
    /// a transparent pixel's colour never bleeds into the edge.
    fn reduced(&self, side: u16) -> Self {
        let spans = Coverage::spans(self.side, side);
        let decoded: [f32; 256] = std::array::from_fn(|code| linear(code as f32 / 255.0));
        let (pixels, _) = self.rgba.as_chunks::<4>();
        let mut rgba = Vec::with_capacity(usize::from(side) * usize::from(side) * 4);
        for rows in &spans {
            for columns in &spans {
                // Red, green and blue, each times its alpha, and the alpha.
                let mut sum = [0.0_f32; 4];
                let lines = pixels.chunks_exact(usize::from(self.side)).skip(rows.first);
                for (line, height) in lines.zip(&rows.weights) {
                    let mut across = [0.0_f32; 4];
                    for ([red, green, blue, alpha], width) in
                        line[columns.first..].iter().zip(&columns.weights)
                    {
                        let opaque = width * f32::from(*alpha);
                        let light = [*red, *green, *blue].map(|code| decoded[usize::from(code)]);
                        across[0] += opaque * light[0];
                        across[1] += opaque * light[1];
                        across[2] += opaque * light[2];
                        across[3] += opaque;
                    }
                    for (sum, across) in sum.iter_mut().zip(across) {
                        *sum += height * across;
                    }
                }
                let [light @ .., covered] = sum;
                let colour = light.map(|light| {
                    if covered > 0.0 {
                        code(encoded(light / covered))
                    } else {
                        0
                    }
                });
                rgba.extend_from_slice(&colour);
                rgba.push(code(covered / 255.0));
            }
        }
        Self {
            side,
            rgba: rgba.into(),
        }
    }
}

/// The run of source pixels one pixel of a smaller picture covers along an
/// axis.
struct Coverage {
    /// The first of them.
    first: usize,
    /// The share of the run each one is, which the run's ends have in part;
    /// their sum is 1.
    weights: Vec<f32>,
}

impl Coverage {
    /// The run of each of `to` pixels over `from`, `to` below `from`.
    fn spans(from: u16, to: u16) -> Vec<Self> {
        let step = f32::from(from) / f32::from(to);
        (0..to)
            .map(|pixel| {
                let start = f32::from(pixel) * step;
                let end = (f32::from(pixel + 1) * step).min(f32::from(from));
                let first = start as usize;
                let weights = (first..end.ceil() as usize)
                    .map(|covered| {
                        let near = start.max(covered as f32);
                        let far = end.min(covered as f32 + 1.0);
                        (far - near) / (end - start)
                    })
                    .collect();
                Self { first, weights }
            })
            .collect()
    }
}

/// The linear light of an sRGB value, `0.0..=1.0`.
fn linear(encoded: f32) -> f32 {
    if encoded <= 0.040_45 {
        encoded / 12.92
    } else {
        ((encoded + 0.055) / 1.055).powf(2.4)
    }
}

/// The sRGB value of a linear light, `0.0..=1.0`.
fn encoded(linear: f32) -> f32 {
    if linear <= 0.003_130_8 {
        linear * 12.92
    } else {
        1.055 * linear.powf(1.0 / 2.4) - 0.055
    }
}

/// A value in `0.0..=1.0` as the nearest of 256 codes.
fn code(value: f32) -> u8 {
    // A float cast to an integer saturates, so rounding past either end stays
    // a code.
    (value * 255.0).round() as u8
}

impl PartialEq for IconImage {
    fn eq(&self, other: &Self) -> bool {
        self.side == other.side && (Arc::ptr_eq(&self.rgba, &other.rgba) || self.rgba == other.rgba)
    }
}

impl Eq for IconImage {}

impl std::fmt::Debug for IconImage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IconImage")
            .field("side", &self.side)
            .finish_non_exhaustive()
    }
}

/// Why pixels are not an [`IconImage`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum IconImageError {
    /// The side is zero.
    #[error("an icon image of side 0 has no pixels")]
    Empty,
    /// The side is above [`IconImage::MAX_SIDE`].
    #[error(
        "an icon image {side}x{side} is larger than {max}x{max}",
        max = IconImage::MAX_SIDE
    )]
    TooLarge {
        /// The side asked for.
        side: u16,
    },
    /// The bytes are not four per pixel.
    #[error("an icon image needs {expected} bytes of RGBA, not {found}")]
    PixelCount {
        /// Four bytes per pixel.
        expected: usize,
        /// The bytes given.
        found: usize,
    },
}

/// What the window system shows for a window: one picture at one or several
/// sizes.
///
/// A window opens with one through
/// [`WindowOptions::icon`](crate::WindowOptions::icon) and takes another
/// through [`WindowCommand::SetIcon`](crate::WindowCommand::SetIcon), where its
/// [`WindowCapabilities::sets_icon`](crate::WindowCapabilities::sets_icon) says
/// so. One large picture is enough; an application that drew its small sizes
/// by hand adds them, and each is shown as drawn.
///
/// The images are shared: a clone costs a reference count.
///
/// ```
/// use flui_platform::{IconImage, WindowIcon};
///
/// let large = IconImage::try_new(256, vec![255; 256 * 256 * 4])?;
/// let icon = WindowIcon::from(large);
/// // The size a window system asks for, made from the one there is.
/// assert_eq!(icon.at_side(16).side(), 16);
/// # Ok::<(), flui_platform::IconImageError>(())
/// ```
#[derive(Debug, Clone)]
pub struct WindowIcon {
    /// By side, ascending, no side twice, never empty.
    images: Arc<[IconImage]>,
}

impl WindowIcon {
    /// One picture at the sizes of `images`, in any order.
    ///
    /// # Errors
    /// [`WindowIconError::Empty`] for no image, and
    /// [`WindowIconError::SameSide`] for two images of one side: nothing says
    /// which of the two to show.
    pub fn try_new(images: impl IntoIterator<Item = IconImage>) -> Result<Self, WindowIconError> {
        let mut images: Vec<IconImage> = images.into_iter().collect();
        images.sort_short_by_key(IconImage::side);
        if images.is_empty() {
            return Err(WindowIconError::Empty);
        }
        if let Some([same, _]) = images
            .array_windows::<2>()
            .find(|[smaller, larger]| smaller.side == larger.side)
        {
            return Err(WindowIconError::SameSide { side: same.side });
        }
        Ok(Self {
            images: images.into(),
        })
    }

    /// The images as given, by side, the smallest first; never empty.
    #[must_use]
    pub fn images(&self) -> &[IconImage] {
        &self.images
    }

    /// The picture at `side` pixels: the image of that side as given, or the
    /// next larger one reduced to it. An icon with no image that large answers
    /// its largest, smaller than asked, which the window system shows as it is
    /// or enlarges: a host reads [`IconImage::side`] rather than assuming the
    /// side it asked for. A side of 0 is answered as 1.
    #[must_use]
    pub fn at_side(&self, side: u16) -> IconImage {
        let side = side.max(1);
        let larger = self.images.partition_point(|image| image.side < side);
        match self.images.get(larger) {
            Some(image) if image.side == side => image.clone(),
            Some(image) => image.reduced(side),
            None => self
                .images
                .last()
                .expect("BUG: a window icon has an image")
                .clone(),
        }
    }

    /// This icon with no image above `side`: a larger one gives way to its
    /// reduction to `side`. What a host works from where the window system
    /// shows nothing larger, so that each size it makes is reduced from
    /// `side` pixels and not from a picture many times that.
    #[must_use]
    pub fn within(&self, side: u16) -> Self {
        let kept = self.images.partition_point(|image| image.side <= side);
        if kept == self.images.len() {
            return self.clone();
        }
        let drawn = self.images[..kept].iter();
        // An image of that very side is among the kept.
        let reduced = (drawn.clone().next_back().map(IconImage::side) != Some(side.max(1)))
            .then(|| self.at_side(side));
        Self {
            images: drawn.cloned().chain(reduced).collect(),
        }
    }
}

impl From<IconImage> for WindowIcon {
    fn from(image: IconImage) -> Self {
        Self {
            images: Arc::new([image]),
        }
    }
}

impl PartialEq for WindowIcon {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.images, &other.images) || self.images == other.images
    }
}

impl Eq for WindowIcon {}

/// Why images are not a [`WindowIcon`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum WindowIconError {
    /// There is no image.
    #[error("a window icon needs an image")]
    Empty,
    /// Two images have one side.
    #[error("two images of a window icon are {side}x{side}")]
    SameSide {
        /// Their side.
        side: u16,
    },
}
