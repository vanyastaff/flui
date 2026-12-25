//! An `HICON` from pixels.

use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, CreateDIBSection, DIB_RGB_COLORS,
    DeleteObject, HBITMAP, HGDIOBJ,
};
use windows::Win32::UI::WindowsAndMessaging::{CreateIconIndirect, DestroyIcon, HICON, ICONINFO};

use super::os_code;

/// An icon destroyed when dropped.
pub(super) struct Icon(HICON);

impl Icon {
    /// The icon of `pixels`, `side` by `side`, top row first, each `0xAARRGGBB`
    /// with straight alpha.
    ///
    /// # Errors
    ///
    /// The Win32 error.
    pub(super) fn try_new(side: u16, pixels: &[u32]) -> Result<Self, i32> {
        let failed = || os_code(windows::core::Error::from_thread().code());
        assert_eq!(
            pixels.len(),
            usize::from(side) * usize::from(side),
            "BUG: an icon is a square"
        );
        let rows = i32::from(side);
        let header = BITMAPINFOHEADER {
            biSize: u32::try_from(std::mem::size_of::<BITMAPINFOHEADER>())
                .expect("BUG: BITMAPINFOHEADER is 40 bytes"),
            biWidth: rows,
            // Negative: top row first, as the pixels are.
            biHeight: -rows,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        };
        let info = BITMAPINFO {
            bmiHeader: header,
            ..Default::default()
        };
        let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
        // SAFETY: `info` describes a 32-bit top-down bitmap of `side` squared
        // pixels; the call writes the address of its own pixel memory to `bits`.
        let color = unsafe {
            CreateDIBSection(
                None,
                &raw const info,
                DIB_RGB_COLORS,
                &raw mut bits,
                None,
                0,
            )
        }
        .map_err(|error| os_code(error.code()))?;
        let color = GdiObject(color.into());
        if bits.is_null() {
            return Err(failed());
        }
        // SAFETY: `bits` is the section's memory, `side` squared 32-bit pixels,
        // which `pixels` holds exactly; nothing else writes it.
        unsafe {
            std::ptr::copy_nonoverlapping(pixels.as_ptr(), bits.cast::<u32>(), pixels.len());
        }
        let mask = transparency_mask(side, pixels);
        // SAFETY: `mask` holds the mask's rows and outlives the call.
        let mask = unsafe { CreateBitmap(rows, rows, 1, 1, Some(mask.as_ptr().cast())) };
        if mask.is_invalid() {
            return Err(failed());
        }
        let mask = GdiObject(mask.into());
        let icon = ICONINFO {
            fIcon: true.into(),
            hbmMask: HBITMAP(mask.0.0),
            hbmColor: HBITMAP(color.0.0),
            ..Default::default()
        };
        // SAFETY: `icon` names the two live bitmaps above, which the call copies.
        unsafe { CreateIconIndirect(&raw const icon) }
            .map(Self)
            .map_err(|error| os_code(error.code()))
    }

    /// The handle, live as long as this is.
    pub(super) fn handle(&self) -> HICON {
        self.0
    }
}

impl Drop for Icon {
    fn drop(&mut self) {
        // SAFETY: an icon `try_new` made and nothing else holds; the shell
        // copies the icons it is given.
        let _ = unsafe { DestroyIcon(self.0) };
    }
}

/// A GDI object deleted when dropped.
struct GdiObject(HGDIOBJ);

impl Drop for GdiObject {
    fn drop(&mut self) {
        // SAFETY: an object made here and selected into no device context.
        let _ = unsafe { DeleteObject(self.0) };
    }
}

/// One bit to a pixel, set where it is transparent, the rows padded to 16 bits.
///
/// The color's alpha decides what shows, except of an icon with no alpha
/// anywhere: Windows reads that as one drawn before there was alpha, by its mask
/// alone, and an empty picture would be a black square.
fn transparency_mask(side: u16, pixels: &[u32]) -> Vec<u8> {
    let side = usize::from(side);
    let row = side.div_ceil(16) * 2;
    let mut mask = vec![0_u8; row * side];
    for (index, pixel) in pixels.iter().enumerate() {
        if pixel >> 24 == 0 {
            let (x, y) = (index % side, index / side);
            mask[y * row + x / 8] |= 0x80 >> (x % 8);
        }
    }
    mask
}

#[cfg(test)]
mod tests {
    use super::transparency_mask;

    #[test]
    fn a_picture_with_nothing_in_it_is_masked_out() {
        const INK: u32 = 0xFF00_0000;
        let mut pixels = vec![0; 17 * 17];
        pixels[0] = INK;
        pixels[17 + 16] = INK;
        let mask = transparency_mask(17, &pixels);
        assert_eq!(mask.len(), 17 * 4, "rows of 17 bits take 32");
        assert_eq!(mask[..8], [0x7F, 0xFF, 0x80, 0, 0xFF, 0xFF, 0, 0]);
    }
}
