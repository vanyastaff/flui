//! Icons and cursors Win32 makes of an application's pixels.

use flui_platform::{CursorImage, IconImage, PlatformFailure};
use windows::Win32::{
    Graphics::Gdi::{CreateBitmap, DeleteObject, HBITMAP},
    UI::WindowsAndMessaging::{CreateIconIndirect, DestroyIcon, HCURSOR, HICON, ICONINFO},
};

/// An icon or a cursor (Win32 has one kind of object for both) made of pixels,
/// destroyed when dropped.
///
/// Whoever shows it shows another before dropping it: Win32 keeps no count of
/// the windows an icon is on.
#[derive(Debug)]
pub(crate) struct PixelIcon(HICON);

impl PixelIcon {
    /// The icon of `image`, at its own side.
    ///
    /// # Errors
    /// [`PlatformFailure::Failed`] when Win32 makes none.
    pub(crate) fn icon(image: &IconImage) -> Result<Self, PlatformFailure> {
        Self::of(image.side(), image.side(), image.rgba(), None)
    }

    /// The cursor of `image`, with its hotspot.
    ///
    /// # Errors
    /// [`PlatformFailure::Failed`] when Win32 makes none.
    pub(crate) fn cursor(image: &CursorImage) -> Result<Self, PlatformFailure> {
        Self::of(
            image.width(),
            image.height(),
            image.rgba(),
            Some(image.hotspot()),
        )
    }

    /// `rgba`, `width` by `height` pixels of four bytes, as a cursor with
    /// `hotspot` or an icon without one: a 32-bit colour bitmap whose alpha is
    /// the picture's, over a mask that leaves every pixel to it.
    fn of(
        width: u16,
        height: u16,
        rgba: &[u8],
        hotspot: Option<(u16, u16)>,
    ) -> Result<Self, PlatformFailure> {
        assert_eq!(
            rgba.len(),
            usize::from(width) * usize::from(height) * 4,
            "BUG: an image type holds four bytes per pixel"
        );
        let bgra: Vec<u8> = rgba
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|&[red, green, blue, alpha]| match alpha {
                // Win32 reads a bitmap whose alpha is 0 throughout as one
                // without alpha, and inverts the screen under its colours.
                0 => [0; 4],
                _ => [blue, green, red, alpha],
            })
            .collect();
        // A monochrome row is padded to a 16-bit boundary; every bit set.
        let mask = vec![0xff_u8; usize::from(width).div_ceil(16) * 2 * usize::from(height)];
        let (columns, rows) = (i32::from(width), i32::from(height));
        let (x, y) = hotspot.unwrap_or_default();
        // SAFETY: both buffers outlive the calls that copy them and hold the
        // bits the dimensions ask for (`rgba`'s length is asserted above, the
        // mask is sized by them); every bitmap made here is deleted before
        // returning, and the icon `CreateIconIndirect` makes is owned by the
        // value returned, which destroys it.
        unsafe {
            let color = CreateBitmap(columns, rows, 1, 32, Some(bgra.as_ptr().cast()));
            let mono = CreateBitmap(columns, rows, 1, 1, Some(mask.as_ptr().cast()));
            let made = if color.is_invalid() || mono.is_invalid() {
                Err(PlatformFailure::Failed {
                    message: "Win32 made no bitmap of the image".to_owned(),
                })
            } else {
                let info = ICONINFO {
                    fIcon: hotspot.is_none().into(),
                    xHotspot: u32::from(x),
                    yHotspot: u32::from(y),
                    hbmMask: mono,
                    hbmColor: color,
                };
                CreateIconIndirect(&raw const info)
                    .map(Self)
                    .map_err(|error| PlatformFailure::Failed {
                        message: error.to_string(),
                    })
            };
            delete_bitmap(color);
            delete_bitmap(mono);
            made
        }
    }

    /// The handle, live as long as this value.
    pub(crate) const fn handle(&self) -> HICON {
        self.0
    }

    /// The handle as a cursor's.
    pub(crate) const fn cursor_handle(&self) -> HCURSOR {
        HCURSOR(self.0.0)
    }
}

impl Drop for PixelIcon {
    fn drop(&mut self) {
        // SAFETY: the handle is the one `CreateIconIndirect` made for this
        // value alone, destroyed once here; whoever showed it shows another
        // (this type's contract).
        if let Err(error) = unsafe { DestroyIcon(self.0) } {
            tracing::warn!(%error, "an icon made of an application's pixels was not destroyed");
        }
    }
}

/// Delete a bitmap this module made, if it made one.
///
/// # Safety
/// `bitmap` is invalid or a bitmap this module made and no one selected.
unsafe fn delete_bitmap(bitmap: HBITMAP) {
    if !bitmap.is_invalid() {
        // SAFETY: the caller's contract.
        let _ = unsafe { DeleteObject(bitmap.into()) };
    }
}

#[cfg(test)]
impl PixelIcon {
    /// The side of the picture and its first pixel (red, green, blue, alpha),
    /// read back from the handle.
    pub(crate) fn first_pixel(&self) -> (i32, [u8; 4]) {
        use windows::Win32::{
            Graphics::Gdi::{BITMAP, GetBitmapBits, GetObjectW},
            UI::WindowsAndMessaging::GetIconInfo,
        };

        let mut info = ICONINFO::default();
        let mut bitmap = BITMAP::default();
        let mut bgra = [0_u8; 4];
        // SAFETY: `self` owns the live handle; every out-parameter is a live
        // local of the size passed, and the two bitmaps `GetIconInfo` made are
        // deleted once read.
        unsafe {
            GetIconInfo(self.0, &raw mut info).expect("a live icon");
            GetObjectW(
                info.hbmColor.into(),
                size_of::<BITMAP>() as i32,
                Some((&raw mut bitmap).cast()),
            );
            let read = GetBitmapBits(info.hbmColor, 4, (&raw mut bgra).cast());
            assert_eq!(read, 4, "one 32-bit pixel");
            delete_bitmap(info.hbmColor);
            delete_bitmap(info.hbmMask);
        }
        assert_eq!(bitmap.bmWidth, bitmap.bmHeight, "a square picture");
        let [blue, green, red, alpha] = bgra;
        (bitmap.bmWidth, [red, green, blue, alpha])
    }
}

#[cfg(test)]
mod tests {
    use flui_platform::IconImage;

    use super::PixelIcon;

    /// A transparent pixel keeps no colour: Win32 inverts the screen under the
    /// colours of a picture that is transparent throughout.
    #[test]
    fn a_picture_keeps_its_alpha_and_no_colour_where_it_is_transparent() {
        for (pixel, held) in [
            ([10, 20, 30, 255], [10, 20, 30, 255]),
            ([10, 20, 30, 128], [10, 20, 30, 128]),
            ([10, 20, 30, 0], [0; 4]),
        ] {
            let image = IconImage::try_new(17, pixel.repeat(17 * 17)).expect("a square");
            let icon = PixelIcon::icon(&image).expect("an icon");
            assert_eq!(icon.first_pixel(), (17, held), "{pixel:?}");
        }
    }
}
