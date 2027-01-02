//! The icon a Win32 window shows in its caption, on the taskbar and in the
//! window switcher.
//!
//! A [`ShownIcon`] is the application's [`WindowIcon`] as the two handles Win32
//! asks a window for: `ICON_SMALL` for the caption, and `ICON_BIG` for the
//! taskbar and the switcher. Each is made at the size the system draws it at on
//! the window's display, and made again when the window's DPI changes: Win32
//! would scale one handle to both sizes itself, and drops lines doing it. A
//! window without one shows its class's icon (`owner::windows::class_icon`).

use flui_platform::{PlatformFailure, WindowIcon};
use windows::Win32::{
    Foundation::{HWND, LPARAM, WPARAM},
    UI::{
        HiDpi::GetSystemMetricsForDpi,
        WindowsAndMessaging::{
            ICON_BIG, ICON_SMALL, SM_CXICON, SM_CXSMICON, SYSTEM_METRICS_INDEX, SendMessageW,
            WM_SETICON,
        },
    },
};

use super::pixel_icon::PixelIcon;
use super::proc::WindowContext;

/// The application's icon, as the window shows it at one DPI.
#[derive(Debug)]
pub(crate) struct ShownIcon {
    /// What the handles were made of, to make them again at another DPI.
    icon: WindowIcon,
    small: PixelIcon,
    big: PixelIcon,
}

impl ShownIcon {
    /// `icon` at the sizes a window at `dpi` shows it at.
    fn at_dpi(icon: WindowIcon, dpi: u32) -> Result<Self, PlatformFailure> {
        let at = |metric: SYSTEM_METRICS_INDEX| {
            // SAFETY: a plain query of a system metric at a DPI.
            let side = unsafe { GetSystemMetricsForDpi(metric, dpi) };
            PixelIcon::icon(&icon.at_side(u16::try_from(side).unwrap_or(u16::MAX)))
        };
        Ok(Self {
            small: at(SM_CXSMICON)?,
            big: at(SM_CXICON)?,
            icon,
        })
    }
}

impl WindowContext {
    /// Show `icon` for this window, `hwnd`; `None` gives back its class's.
    /// Owner thread only.
    ///
    /// # Errors
    /// [`PlatformFailure::Failed`] when Win32 makes no icon of the pixels; the
    /// window keeps the one it shows.
    pub(crate) fn show_icon(
        &self,
        hwnd: HWND,
        icon: Option<WindowIcon>,
    ) -> Result<(), PlatformFailure> {
        let next = icon
            .map(|icon| ShownIcon::at_dpi(icon, self.scale.dpi()))
            .transpose()?;
        // The null handle takes the window's own away.
        let (small, big) = next
            .as_ref()
            .map_or_default(|next| (next.small.handle(), next.big.handle()));
        for (size, handle) in [(ICON_SMALL, small), (ICON_BIG, big)] {
            // SAFETY: `hwnd` is this context's live window on its thread; the
            // handle is null or lives in `next`, which the context keeps until
            // the window shows another.
            unsafe {
                SendMessageW(
                    hwnd,
                    WM_SETICON,
                    Some(WPARAM(size as usize)),
                    Some(LPARAM(handle.0 as isize)),
                )
            };
        }
        // The window shows the new handles: the replaced ones are destroyed
        // here, with nothing borrowed.
        drop(self.icon.replace(next));
        Ok(())
    }

    /// Make the window's icon again at the window's DPI, which changed.
    pub(crate) fn rescale_icon(&self, hwnd: HWND) {
        let Some(icon) = self
            .icon
            .borrow()
            .as_ref()
            .map(|shown_icon| shown_icon.icon.clone())
        else {
            return;
        };
        if let Err(error) = self.show_icon(hwnd, Some(icon)) {
            tracing::warn!(handle = ?hwnd, %error, "the window keeps its icon at the last scale");
        }
    }
}

#[cfg(test)]
mod tests {
    use flui_platform::{IconImage, WindowIcon};
    use windows::Win32::UI::{
        HiDpi::GetSystemMetricsForDpi,
        WindowsAndMessaging::{SM_CXICON, SM_CXSMICON},
    };

    use super::ShownIcon;

    /// Each handle is made at the size the system draws it at on a display of
    /// the window's DPI, from the image drawn for that size where there is one.
    #[test]
    fn each_handle_is_made_at_the_size_its_dpi_shows() {
        let plain = |side: u16, pixel: [u8; 4]| {
            IconImage::try_new(side, pixel.repeat(usize::from(side).pow(2))).expect("a square")
        };
        let red = [255, 0, 0, 255];
        let blue = [0, 0, 255, 255];
        let icon = WindowIcon::try_new([plain(16, red), plain(256, blue)]).expect("two sides");
        let mut smallest = i32::MAX;
        for dpi in [96, 120, 144, 192, 288] {
            let shown_icon = ShownIcon::at_dpi(icon.clone(), dpi).expect("two icons");
            // SAFETY: plain queries of system metrics.
            let (small, big) = unsafe {
                (
                    GetSystemMetricsForDpi(SM_CXSMICON, dpi),
                    GetSystemMetricsForDpi(SM_CXICON, dpi),
                )
            };
            smallest = smallest.min(small);
            let drawn = if small == 16 { red } else { blue };
            assert_eq!(
                shown_icon.small.first_pixel(),
                (small, drawn),
                "small at {dpi}"
            );
            assert_eq!(shown_icon.big.first_pixel(), (big, blue), "big at {dpi}");
        }
        assert_eq!(smallest, 16, "one size was drawn by hand");
    }
}
