//! What a window does as its DPI changes: the size it asks for, the rectangle it
//! takes, and the logical sizes it keeps.

use flui_foundation::geometry::{Bounds, Size};
use windows::Win32::{
    Foundation::{HWND, RECT, SIZE},
    UI::WindowsAndMessaging::{GWL_EXSTYLE, GWL_STYLE, GetWindowLongPtrW},
};

use super::proc::WindowContext;
use super::record::WindowRecord;
use super::set::checked_logical_to_device;
use crate::owner::windows::WindowStep;

/// `extent` at a scale `ratio` times the one it was measured at, or `None`
/// when that is not a device value a window command may name.
fn rescaled(extent: i32, ratio: f64) -> Option<i32> {
    checked_logical_to_device(f64::from(extent), ratio)
}

impl WindowContext {
    /// `WM_DPICHANGED`: the window is now at `dpi`, and the system suggests
    /// the rectangle `suggested` for it.
    ///
    /// The message is the sender's word: any process may send one, with any
    /// number in it. A DPI of zero is no DPI, and the window keeps its scale
    /// and its rectangle.
    pub(crate) fn change_dpi(&self, hwnd: HWND, dpi: u16, suggested: Option<RECT>) {
        use windows::Win32::UI::WindowsAndMessaging::GetClientRect;

        // The DPI goes through the hosts' one scale rule before it is stored:
        // any process can send the message, with any DPI, in a loop. One that
        // is no ratio a screen can have is refused, reported once per run of
        // them for this window (each report is a call into the subscriber,
        // with nothing borrowed here), and the window keeps its scale.
        let mut streak = self.dpi_streak.get();
        let told = streak.admit(
            crate::owner::windows::WindowDpi::try_new(u32::from(dpi)),
            crate::owner::windows::dpi_scale(u32::from(dpi)),
            "WM_DPICHANGED",
        );
        self.dpi_streak.set(streak);
        let dpi = match told {
            Ok(dpi) => dpi,
            Err(refused) => {
                if let Some(refused) = refused {
                    refused.report();
                }
                return;
            }
        };
        let old_dpi = self.scale.dpi();
        self.scale.rescale(dpi);
        let new_scale = self.scale.ratio();
        tracing::info!(handle = ?hwnd, scale = new_scale.get(), "window scale changed");
        // The display's scale changed, so its snapshot entry did.
        self.displays.invalidate();
        self.step(hwnd, WindowStep::Rescaled);
        self.rescale_icon(hwnd);
        // The scale and the rectangle change together: a subscriber sees the
        // window once, at its new size.
        let hold = self.hold_publishing();
        self.update_window_state(|record| WindowRecord {
            scale_factor: new_scale,
            ..record
        });
        self.apply_dpi_rectangle(hwnd, suggested, old_dpi, dpi.get());
        // The state callback the rectangle's `WM_SIZE` ran may have closed the
        // window: its resize and frame are then not for whatever window has
        // the handle now.
        if !self.still_owns(hwnd) {
            return;
        }
        // Keep a held pointer clip at the same logical client anchor under the
        // new scale even when the rectangle did not trigger `WM_MOVE`/`WM_SIZE`.
        self.hold_again(hwnd);
        drop(hold);
        self.publish_window_state(hwnd);

        // When the rectangle kept the client size in device pixels, or the
        // move failed, no `WM_SIZE` brought the new metrics.
        let mut client = RECT::default();
        // SAFETY: `client` is a stack local out-parameter.
        let measured = unsafe { GetClientRect(hwnd, &raw mut client) }.is_ok();
        if measured && !self.mode.get().is_minimized() {
            let size = Size::new(
                (client.right - client.left).max(1),
                (client.bottom - client.top).max(1),
            );
            if self.last_resize.get() != Some((size, new_scale)) {
                self.update_window_state(|record| WindowRecord {
                    bounds: Bounds {
                        size: Size::new(
                            new_scale.to_logical(f64::from(size.width)),
                            new_scale.to_logical(f64::from(size.height)),
                        ),
                        ..record.bounds
                    },
                    ..record
                });
                self.report_resize(size);
                self.redraw_if_still_owned(hwnd);
            }
        }
        // The field's screen rectangles follow the new scale and rectangle.
        self.step(hwnd, WindowStep::ScaleApplied);
    }

    /// `WM_GETDPISCALEDSIZE`: the outer size the window takes at `dpi`, its
    /// pending size `pending` now, written back into `pending`. The size keeps
    /// the content's logical size ([`rescale`](super::rescale)), where the
    /// system's linear scaling would not.
    ///
    /// Answers whether it wrote one. A window that is not in its normal mode
    /// answers none: a maximized or fullscreen window covers its monitor at
    /// any DPI (the fullscreen one's way back is rescaled with
    /// [`apply_dpi_rectangle`](Self::apply_dpi_rectangle)), and a minimized
    /// one has no size on screen. Neither does a DPI no screen has, which the
    /// `WM_DPICHANGED` that follows refuses and reports.
    pub(super) fn dpi_scaled_size(&self, hwnd: HWND, dpi: usize, pending: &mut SIZE) -> bool {
        use crate::owner::windows::WindowDpi;

        if !self.mode.get().is_normal() {
            return false;
        }
        let Some(to) = u32::try_from(dpi).ok().and_then(WindowDpi::try_new) else {
            return false;
        };
        // SAFETY: a plain style query of the live window the message was sent to.
        let style = unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) } as u32;
        let outer = super::limits::PixelSize::new(pending.cx, pending.cy);
        let mut kept = self.kept_logical.get();
        let Some(rescaled) = self.rescaled_outer(
            hwnd,
            style,
            outer,
            (self.scale.dpi(), to.get()),
            kept.content,
        ) else {
            return false;
        };
        kept.content = Some(rescaled.logical);
        self.kept_logical.set(kept);
        pending.cx = rescaled.outer.width;
        pending.cy = rescaled.outer.height;
        true
    }

    /// The outer size of a window of `style` that is `outer` at the first DPI
    /// of `dpis`, once it is at the second with its content at the same
    /// logical size (`kept` where the pixels are still its); the frame is
    /// measured for `style` at each DPI. `None` where either DPI is no
    /// screen's, the frame cannot be measured, or the content is no size.
    fn rescaled_outer(
        &self,
        hwnd: HWND,
        style: u32,
        outer: super::limits::PixelSize,
        (from, to): (u32, u32),
        kept: Option<Size<f64>>,
    ) -> Option<super::rescale::Rescaled> {
        use super::rescale::{FramedScale, rescaled_outer};

        // SAFETY: a plain style query of the live window.
        let ex_style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
        let app_title_bar = self.draws_app_title_bar();
        let framed = |dpi: u32| {
            let ratio = crate::owner::windows::WindowDpi::try_new(dpi)?.ratio();
            let (width, height) =
                super::set::outer_size(style, ex_style, dpi, (0, 0), app_title_bar).ok()?;
            Some(FramedScale {
                ratio,
                frame: super::limits::PixelSize::new(width, height),
            })
        };
        rescaled_outer(outer, framed(from)?, framed(to)?, kept)
    }

    /// Give the window the rectangle its new DPI asks for; it was at `from`
    /// DPI and is at `to` now.
    ///
    /// A window that is not fullscreen takes the rectangle the system
    /// suggests, which for a normal window is the size it answered
    /// `WM_GETDPISCALEDSIZE` with. A fullscreen window covers its monitor
    /// again instead, which the suggestion, scaled from its old size, need not
    /// do; the rectangle it returns to is rescaled with it, its content kept
    /// at the same logical size under the style it returns to.
    pub(crate) fn apply_dpi_rectangle(
        &self,
        hwnd: HWND,
        suggested: Option<RECT>,
        from: u32,
        to: u32,
    ) {
        use windows::Win32::{
            Graphics::Gdi::{
                GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
            },
            UI::WindowsAndMessaging::{SWP_NOACTIVATE, SWP_NOZORDER, SetWindowPos},
        };

        let mode = self.mode.get();
        if let Some(bounds) = mode.fullscreen_bounds() {
            let outer = super::limits::PixelSize::new(bounds.size.width, bounds.size.height);
            // The frame is the one the window returns to; a way back whose
            // content is no size is scaled as the system would scale it.
            let ratio = f64::from(to) / f64::from(from);
            let mut kept = self.kept_logical.get();
            let rescaled_bounds = self.rescaled_outer(
                hwnd,
                self.restore_style.get(),
                outer,
                (from, to),
                kept.restore,
            );
            kept.restore = rescaled_bounds.map(|rescaled| rescaled.logical);
            self.kept_logical.set(kept);
            let size = rescaled_bounds
                .map(|rescaled| (rescaled.outer.width, rescaled.outer.height))
                .or_else(|| {
                    rescaled(bounds.size.width, ratio).zip(rescaled(bounds.size.height, ratio))
                });
            if let Some((width, height)) = size {
                self.mode.set(mode.with_fullscreen_bounds(Bounds {
                    origin: bounds.origin,
                    size: Size::new(width, height),
                }));
            }
        }
        let target = if mode.is_fullscreen() {
            let mut monitor = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            // SAFETY: `monitor` is a stack local with `cbSize` set; the
            // monitor handle comes from the live window.
            let read = unsafe {
                GetMonitorInfoW(
                    MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST),
                    &raw mut monitor,
                )
            };
            read.as_bool().then_some(monitor.rcMonitor)
        } else {
            suggested
        };
        let Some(rect) = target else {
            return;
        };
        let (Some(width), Some(height)) = (
            rect.right.checked_sub(rect.left),
            rect.bottom.checked_sub(rect.top),
        ) else {
            return;
        };
        // A fullscreen window covers its monitor whatever its limits say.
        self.limits_waived.set(mode.is_fullscreen());
        // SAFETY: plain integer and flag arguments on the live window, with
        // `None` as the documented no-op z-order handle.
        let moved = unsafe {
            SetWindowPos(
                hwnd,
                None,
                rect.left,
                rect.top,
                width,
                height,
                SWP_NOZORDER | SWP_NOACTIVATE,
            )
        };
        self.limits_waived.set(false);
        if let Err(error) = moved {
            tracing::warn!(handle = ?hwnd, ?error, "SetWindowPos (DPI change) failed");
        }
    }
}

/// The logical sizes a window keeps across scale changes
/// (`rescale::rescaled_outer`).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct KeptLogical {
    /// Its content's.
    pub(crate) content: Option<Size<f64>>,
    /// The content's of the rectangle a fullscreen window returns to.
    pub(crate) restore: Option<Size<f64>>,
}
