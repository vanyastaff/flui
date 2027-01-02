//! What a Win32 window holds to while the user acts on it: the pointer it
//! holds (`CursorGrab`, through `cursor`) and the steps and proportion the
//! user's resize keeps (`WM_SIZING`, through `sizing`), as methods of the
//! window's context the window procedure calls.

use windows::Win32::{
    Foundation::{HWND, POINT, RECT},
    UI::{
        HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi},
        WindowsAndMessaging::{
            MINMAXINFO, SM_CXMAXTRACK, SM_CXMINTRACK, SM_CYMAXTRACK, SM_CYMINTRACK,
        },
    },
};

use super::live_resize::client_and_frame;
use super::proc::WindowContext;
use super::set::checked_logical_to_device;
use crate::owner::windows::WindowStep;

impl WindowContext {
    /// The grab the window holds.
    pub(crate) fn cursor_grab(&self) -> flui_platform::CursorGrab {
        match self.pointer_hold.get() {
            None => flui_platform::CursorGrab::None,
            Some(super::cursor::PointerHold::Confined) => flui_platform::CursorGrab::Confined,
            Some(super::cursor::PointerHold::Locked { .. }) => flui_platform::CursorGrab::Locked,
        }
    }

    /// Hold the pointer as `grab` asks: only while the window has the
    /// keyboard focus, which a grab ends with, as every window system ends
    /// one. A grab the window cannot take is not held. The window holds what
    /// it holds when this returns, a refusal included, and its caller
    /// publishes that. Owner thread only.
    ///
    /// # Errors
    /// [`PlatformFailure::Failed`](flui_platform::PlatformFailure::Failed)
    /// when no display shows the client area, or Win32 refuses the clip or
    /// the raw input; the window then holds nothing.
    pub(crate) fn hold_pointer(
        &self,
        hwnd: HWND,
        grab: flui_platform::CursorGrab,
    ) -> Result<(), flui_platform::PlatformFailure> {
        use flui_platform::CursorGrab;

        self.let_pointer_go(hwnd);
        let focused = self.standing.get().focus().is_focused();
        if grab == CursorGrab::None || !focused {
            return Ok(());
        }
        let locked = grab == CursorGrab::Locked;
        self.pointer_hold
            .set(Some(super::cursor::hold(hwnd, locked, self.scale.ratio())?));
        if locked {
            self.step(hwnd, WindowStep::PointerLocked(true));
            // A locked pointer is not shown; the next `WM_SETCURSOR` keeps it so.
            // SAFETY: `SetCursor(None)` takes no pointer.
            unsafe {
                windows::Win32::UI::WindowsAndMessaging::SetCursor(None);
            }
        }
        Ok(())
    }

    /// Let go of whatever grab the window holds, for another reason than the loss of the
    /// keyboard: it is going, takes another one or can no longer be clipped.
    pub(crate) fn let_pointer_go(&self, hwnd: HWND) {
        if self.release_pointer(hwnd) {
            self.settle_deferred_covering(hwnd);
        }
    }

    /// Give the pointer back to the desktop, whose clip must not outlive the
    /// window's keyboard. Whether the window held it: a covering its hold kept
    /// back is then the caller's to settle, which runs user code.
    pub(super) fn release_pointer(&self, hwnd: HWND) -> bool {
        let Some(pointer_hold) = self.pointer_hold.take() else {
            return false;
        };
        let locked = matches!(pointer_hold, super::cursor::PointerHold::Locked { .. });
        super::cursor::let_go(locked);
        if locked {
            self.step(hwnd, WindowStep::PointerLocked(false));
            // `hold_pointer` hid the cursor via `SetCursor(None)` and Win32
            // sends no `WM_SETCURSOR` until the mouse moves. Restore it
            // immediately while the cursor is over this window's client area.
            if self.delivery.hovered() {
                let _ = self.show_cursor();
            }
        }
        true
    }

    /// The client area moved, resized or changed scale, or the displays
    /// changed: clip the pointer the window holds where the client area is
    /// now, a lock at its pixel of the client area a display shows. A clip no
    /// display can show, or one Win32 refuses, lets the grab go, which the
    /// next snapshot says.
    pub(crate) fn hold_again(&self, hwnd: HWND) {
        if let Some(pointer_hold) = self.pointer_hold.get()
            && super::cursor::clip(hwnd, pointer_hold, self.scale.ratio()).is_err()
        {
            self.let_pointer_go(hwnd);
        }
    }

    /// `WM_SIZING`: hold the rectangle the user drags `edge` to
    /// (`proposed`, which Win32 reads back) to the steps and the proportion
    /// the application asked for, at the window's scale. Whether it held it;
    /// with nothing asked, the rectangle is left to the default procedure.
    pub(crate) fn hold_sizing(&self, hwnd: HWND, edge: usize, proposed: &mut RECT) -> bool {
        use super::limits::PixelSize;
        use super::sizing::{ResizeRule, SizingEdge, SizingRect};

        let (increments, aspect) = (self.resize_increments.get(), self.aspect_ratio.get());
        let Some(edge) = SizingEdge::from_wmsz(edge) else {
            return false;
        };
        if increments.is_none() && aspect.is_none() {
            return false;
        }
        let scale = self.scale.ratio().get();
        let device = |logical: f64| {
            checked_logical_to_device(logical, scale)
                .unwrap_or(0)
                .max(0)
        };
        let Some((_, frame)) = client_and_frame(hwnd) else {
            return false;
        };
        let frame = PixelSize::new(frame.width.max(0), frame.height.max(0));
        let content = |outer: POINT| {
            PixelSize::new(
                outer.x.saturating_sub(frame.width),
                outer.y.saturating_sub(frame.height),
            )
        };
        let limits = self.sizes_the_user_may_give(hwnd);
        let rule = ResizeRule {
            increments: increments.map(|step| {
                PixelSize::new(device(step.width()).max(1), device(step.height()).max(1))
            }),
            base: self
                .constraints
                .get()
                .min
                .map_or(PixelSize::new(0, 0), |min| {
                    PixelSize::new(device(min.width()), device(min.height()))
                }),
            aspect,
            least: content(limits.ptMinTrackSize),
            most: content(limits.ptMaxTrackSize),
        };
        let held = rule.hold(
            edge,
            SizingRect {
                left: proposed.left,
                top: proposed.top,
                right: proposed.right,
                bottom: proposed.bottom,
            },
            frame,
        );
        *proposed = RECT {
            left: held.left,
            top: held.top,
            right: held.right,
            bottom: held.bottom,
        };
        true
    }

    /// The least and the most the user may drag `hwnd` to, as `WM_GETMINMAXINFO` has them: the
    /// system's own sizes for a window with a frame, held to the application's limits.
    fn sizes_the_user_may_give(&self, hwnd: HWND) -> MINMAXINFO {
        // SAFETY: reads the scale of a window and four numbers of the system.
        let (least, most) = unsafe {
            let dpi = GetDpiForWindow(hwnd);
            let metric = |metric| GetSystemMetricsForDpi(metric, dpi);
            (
                (metric(SM_CXMINTRACK), metric(SM_CYMINTRACK)),
                (metric(SM_CXMAXTRACK), metric(SM_CYMAXTRACK)),
            )
        };
        let mut info = MINMAXINFO {
            ptMinTrackSize: POINT {
                x: least.0,
                y: least.1,
            },
            ptMaxTrackSize: POINT {
                x: most.0,
                y: most.1,
            },
            ..MINMAXINFO::default()
        };
        self.fill_min_max_info(hwnd, &mut info);
        info
    }
}
