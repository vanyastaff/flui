//! How a window enters and leaves fullscreen: its style, the rectangle it covers
//! and the one it returns to.

use flui_foundation::geometry::{Bounds, Point, Size};
use windows::Win32::{
    Foundation::{HWND, LPARAM, RECT, WPARAM},
    UI::WindowsAndMessaging::{
        IsIconic, IsWindowVisible, IsZoomed, SC_RESTORE, SendMessageW, WM_SYSCOMMAND, WS_MAXIMIZE,
        WS_MINIMIZE,
    },
};

use super::mode::NativeMode;
use super::proc::{WindowContext, to_workspace, with_window_context};
use super::set::restore_rectangle;
use super::window::WindowsWindow;

/// The rectangle a window leaving fullscreen returns to, in screen device
/// pixels, and how far the work area of the monitor it lands on starts from
/// that monitor's origin (what `WINDOWPLACEMENT` measures from). `saved`
/// stands where it reaches a monitor that is there; when none is (the monitor
/// it entered fullscreen on was disconnected), it is fitted to the work area
/// of the nearest one (`mode::fit_within`), so the window never comes back
/// off every screen.
fn returning_rectangle(saved: Bounds<i32>) -> (RECT, (i32, i32)) {
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTONULL, MONITORINFO,
        MonitorFromRect,
    };

    let as_rect = |bounds: Bounds<i32>| RECT {
        left: bounds.origin.x,
        top: bounds.origin.y,
        right: bounds.origin.x.saturating_add(bounds.size.width),
        bottom: bounds.origin.y.saturating_add(bounds.size.height),
    };
    let rect = as_rect(saved);
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: `rect` and `info` are stack locals, `info` with `cbSize` set;
    // the calls read the one and fill the other and keep neither.
    let (on_a_monitor, found) = unsafe {
        let on_a_monitor = !MonitorFromRect(&raw const rect, MONITOR_DEFAULTTONULL).is_invalid();
        let nearest = MonitorFromRect(&raw const rect, MONITOR_DEFAULTTONEAREST);
        (
            on_a_monitor,
            GetMonitorInfoW(nearest, &raw mut info).as_bool(),
        )
    };
    if !found {
        return (rect, (0, 0));
    }
    let origin = (
        info.rcWork.left - info.rcMonitor.left,
        info.rcWork.top - info.rcMonitor.top,
    );
    if on_a_monitor {
        return (rect, origin);
    }
    let work = Bounds {
        origin: Point::new(info.rcWork.left, info.rcWork.top),
        size: Size::new(
            info.rcWork.right - info.rcWork.left,
            info.rcWork.bottom - info.rcWork.top,
        ),
    };
    (as_rect(super::mode::fit_within(saved, work)), origin)
}

/// Tell the shell's taskbar list whether `hwnd` occupies its monitor as a fullscreen window
/// (`ITaskbarList2::MarkFullscreenWindow`), so Windows 11 demotes the taskbar behind it and
/// restores normal taskbar z-order on exit.
pub(super) fn mark_fullscreen_window(hwnd: HWND, fullscreen: bool) {
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
    use windows::Win32::UI::Shell::{ITaskbarList2, TaskbarList};

    // SAFETY: runs on the window's owner thread, whose STA was entered before any window opened;
    // `TaskbarList` is an in-proc shell COM proxy and `hwnd` is validated by the shell.
    unsafe {
        let Ok(taskbar) =
            CoCreateInstance::<_, ITaskbarList2>(&TaskbarList, None, CLSCTX_INPROC_SERVER)
        else {
            return;
        };
        if taskbar.HrInit().is_ok() {
            let _ = taskbar.MarkFullscreenWindow(hwnd, fullscreen);
        }
    }
}

/// The mode a window leaving fullscreen ends in: the one the application's
/// command names. A borderless fullscreen window has no way out of its own
/// (no frame, no key of the host's), so every exit is a command that names
/// where it goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FullscreenExit {
    /// Back at the rectangle it had before fullscreen, with its frame.
    Normal,
    /// Maximized, with the rectangle it had before fullscreen as the one it
    /// is restored to.
    Maximized,
}

impl WindowsWindow {
    /// Take the fullscreen window `hwnd` out of fullscreen into `exit`, from
    /// fullscreen or from minimized out of fullscreen: its style comes back
    /// (keeping whether it is shown now), and the rectangle it had before
    /// fullscreen is the one it shows (`Normal`) or the one it is restored
    /// to (`Maximized`). That rectangle is first fitted to a monitor that is
    /// there: the one it was on may have been disconnected meanwhile.
    ///
    /// The window publishes once, in the mode it ends in: a subscriber never
    /// sees it normal on its way to maximized, nor a minimized window back in
    /// fullscreen on its way out, and no report says the user placed it (no
    /// system command is sent). A window that holds no fullscreen is left
    /// alone.
    ///
    /// Only effective on the window's own thread: elsewhere the context gate
    /// refuses it with a warning.
    pub(crate) fn leave_fullscreen_for_hwnd(hwnd: HWND, exit: FullscreenExit) {
        use windows::Win32::UI::WindowsAndMessaging::{
            GWL_STYLE, GetWindowLongPtrW, SW_SHOWMAXIMIZED, SW_SHOWNORMAL, SWP_FRAMECHANGED,
            SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SetWindowLongPtrW,
            SetWindowPlacement, SetWindowPos, WS_VISIBLE,
        };

        let left = with_window_context(hwnd, "leave_fullscreen", |ctx| {
            let Some(restore_bounds) = ctx.mode.get().fullscreen_bounds() else {
                return;
            };
            let hold = ctx.hold_publishing();
            let (normal, work_origin) = returning_rectangle(restore_bounds);
            // SAFETY: `IsIconic`/`GetWindowLongPtrW`/`SetWindowLongPtrW`/
            // `SetWindowPos`/`SetWindowPlacement` take `hwnd` and plain values
            // or a pointer to the fully initialized stack local `placement`;
            // against a dead `hwnd` each fails with an error return. The
            // window can die inside them (`SetWindowPos` re-enters
            // `window_proc`, whose callbacks may close it), and `ctx` stays
            // valid regardless: the gate's `ContextGuard` defers the context's
            // free past this closure (`ContextLedger`).
            unsafe {
                let iconic = IsIconic(hwnd).as_bool();
                // Restore the style the window had, but not its visibility:
                // a window entered hidden and shown since must stay shown. A
                // minimized window keeps its minimized bit until the placement
                // below takes it out.
                let style = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32;
                let kept = style & (WS_VISIBLE.0 | WS_MINIMIZE.0);
                let restore_style = (ctx.restore_style.get() & !WS_VISIBLE.0) | kept;
                SetWindowLongPtrW(hwnd, GWL_STYLE, restore_style as isize);

                // The window is normal from here on, so the size limits the
                // app set (also while it was fullscreen) apply to the rectangle
                // it returns to, and the `WM_SIZE` the placement below sends
                // reads a normal window: one restored from minimized is no
                // longer the fullscreen window it would come back as.
                ctx.mode.set(NativeMode::Normal);
                if exit == FullscreenExit::Normal && !iconic {
                    if let Err(error) = SetWindowPos(
                        hwnd,
                        None,
                        normal.left,
                        normal.top,
                        normal.right - normal.left,
                        normal.bottom - normal.top,
                        SWP_FRAMECHANGED | SWP_NOZORDER | SWP_NOACTIVATE,
                    ) {
                        tracing::warn!(handle = ?hwnd, ?error, "the window left fullscreen in place");
                    }
                } else {
                    // The frame is measured again for the restored style, then
                    // one placement shows the window in the mode it ends in,
                    // with the rectangle it had before fullscreen as its normal
                    // one: it shows neither that rectangle on the way to
                    // maximized nor fullscreen on the way out of minimized.
                    if let Err(error) = SetWindowPos(
                        hwnd,
                        None,
                        0,
                        0,
                        0,
                        0,
                        SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                    ) {
                        tracing::warn!(handle = ?hwnd, ?error, "the restored frame was not measured");
                    }
                    let show = match exit {
                        FullscreenExit::Normal => SW_SHOWNORMAL,
                        FullscreenExit::Maximized => SW_SHOWMAXIMIZED,
                    };
                    let placed = super::set::placement_of(hwnd).and_then(|mut placement| {
                        placement.showCmd = show.0 as u32;
                        placement.rcNormalPosition = to_workspace(normal, work_origin);
                        SetWindowPlacement(hwnd, &raw const placement)
                    });
                    if let Err(error) = placed {
                        tracing::warn!(handle = ?hwnd, ?error, ?exit, "the window left fullscreen in place");
                    }
                }
            }
            mark_fullscreen_window(hwnd, false);
            drop(hold);
            ctx.publish_window_state(hwnd);
        });
        if left.is_none() {
            tracing::warn!(handle = ?hwnd, "cannot leave fullscreen: no usable window context");
        }
    }

    /// Make `hwnd` borderless over its whole monitor. The style and the normal
    /// rectangle it returns to are kept first; a visible maximized or
    /// minimized window is restored on the way in, by a system command the
    /// window marks as the application's (ADR-0343 §2). The size limits do
    /// not apply while it is fullscreen. Publishes once, fullscreen. A window
    /// already fullscreen is left alone.
    ///
    /// Only effective on the window's own thread: elsewhere the context gate
    /// refuses it with a warning.
    pub(crate) fn enter_fullscreen_for_hwnd(hwnd: HWND) {
        use windows::Win32::{
            Graphics::Gdi::{
                GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromRect,
                MonitorFromWindow,
            },
            UI::WindowsAndMessaging::{
                GWL_STYLE, GetWindowLongPtrW, GetWindowRect, HWND_TOP, SWP_FRAMECHANGED,
                SWP_NOACTIVATE, SetWindowLongPtrW, SetWindowPos, WS_CLIPCHILDREN, WS_POPUP,
                WS_VISIBLE,
            },
        };

        let entered = with_window_context(hwnd, "enter_fullscreen", |ctx| {
            let current_mode = ctx.mode.get();
            if current_mode.is_fullscreen() {
                return;
            }
            let hold = ctx.hold_publishing();

            // SAFETY: `GetWindowRect`/`GetWindowLongPtrW`/`SetWindowLongPtrW`/
            // `SetWindowPos`/`MonitorFromWindow`/`GetMonitorInfoW` below all
            // take `hwnd` or a `&raw mut` to a stack-local out-parameter
            // whose size matches what each call expects; against a dead
            // `hwnd` each fails with an error return. The window can die
            // inside them (`SetWindowPos` and the restore re-enter
            // `window_proc`, whose callbacks may close it), and `ctx` stays
            // valid regardless: the gate's `ContextGuard` defers the context's
            // free past this closure (`ContextLedger`).
            unsafe {
                // Get current window rect
                let mut rect = RECT::default();
                if let Err(error) = GetWindowRect(hwnd, &raw mut rect) {
                    tracing::warn!(
                        handle = ?hwnd,
                        ?error,
                        "GetWindowRect failed entering fullscreen; restore bounds will be zeroed"
                    );
                }

                // Save the style the window returns to. Whether it is
                // maximized or minimized is its state, not its style: that
                // is restored below, so it never comes back from fullscreen
                // flagged as something it no longer is.
                let current_style = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32;
                ctx.restore_style
                    .set(current_style & !(WS_MAXIMIZE.0 | WS_MINIMIZE.0));

                // Save the bounds the window returns to: its normal
                // rectangle, which is not its current one when it was
                // maximized (or minimized) on the way in.
                let restore_bounds = restore_rectangle(hwnd).unwrap_or(Bounds {
                    origin: Point::new(rect.left, rect.top),
                    size: Size::new(rect.right - rect.left, rect.bottom - rect.top),
                });

                // The monitor the window is on. A minimized window is parked
                // off-screen, so it goes to the monitor of its normal rectangle.
                let iconic = IsIconic(hwnd).as_bool();
                let monitor = if iconic {
                    let normal = RECT {
                        left: restore_bounds.origin.x,
                        top: restore_bounds.origin.y,
                        right: restore_bounds
                            .origin
                            .x
                            .saturating_add(restore_bounds.size.width),
                        bottom: restore_bounds
                            .origin
                            .y
                            .saturating_add(restore_bounds.size.height),
                    };
                    MonitorFromRect(&raw const normal, MONITOR_DEFAULTTONEAREST)
                } else {
                    MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST)
                };
                // Fullscreen starts from the normal state: a visible maximized
                // or minimized window is restored first. The restore is the
                // application's command, so its sender marks it as such.
                if (iconic || IsZoomed(hwnd).as_bool()) && IsWindowVisible(hwnd).as_bool() {
                    let was = ctx.in_app_command.replace(true);
                    SendMessageW(
                        hwnd,
                        WM_SYSCOMMAND,
                        Some(WPARAM(SC_RESTORE as usize)),
                        Some(LPARAM(0)),
                    );
                    ctx.in_app_command.set(was);
                }
                let mut monitor_info = MONITORINFO {
                    cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                    ..Default::default()
                };
                if let Err(error) = GetMonitorInfoW(monitor, &raw mut monitor_info).ok() {
                    tracing::warn!(
                        handle = ?hwnd,
                        ?error,
                        "GetMonitorInfoW failed entering fullscreen; monitor rect will be zeroed"
                    );
                }

                let monitor_rect = monitor_info.rcMonitor;

                // Set borderless style, shown only if the window is.
                let style = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32;
                let fullscreen_style = WS_POPUP.0 | (style & (WS_VISIBLE.0 | WS_CLIPCHILDREN.0));
                SetWindowLongPtrW(hwnd, GWL_STYLE, fullscreen_style as isize);

                // Position window to cover entire monitor. The size limits do not
                // apply: a fullscreen window covers its monitor whatever they say.
                // Reset via DropGuard so a panic in `tracing::warn!` or a reentrant
                // message never leaves `limits_waived` stuck `true`.
                ctx.limits_waived.set(true);
                let waive_guard = std::mem::DropGuard::new(&ctx.limits_waived, |flag| {
                    flag.set(false);
                });
                if let Err(error) = SetWindowPos(
                    hwnd,
                    Some(HWND_TOP),
                    monitor_rect.left,
                    monitor_rect.top,
                    monitor_rect.right - monitor_rect.left,
                    monitor_rect.bottom - monitor_rect.top,
                    SWP_FRAMECHANGED | SWP_NOACTIVATE,
                ) {
                    tracing::warn!(handle = ?hwnd, ?error, "SetWindowPos (enter fullscreen) failed");
                }
                drop(waive_guard);
                ctx.mode.set(NativeMode::Fullscreen { restore_bounds });
                if IsWindowVisible(hwnd).as_bool() {
                    mark_fullscreen_window(hwnd, true);
                }
            }
            drop(hold);
            ctx.publish_window_state(hwnd);
        });
        if entered.is_none() {
            tracing::warn!(handle = ?hwnd, "cannot enter fullscreen: no usable window context");
        }
    }
}

impl WindowContext {
    /// Put the fullscreen window `hwnd` over the whole of the monitor it is
    /// on: the monitor's size, place or scale changed under it, or changed
    /// while the window was minimized. Win32 moves no window for that but a
    /// maximized one.
    pub(super) fn cover_monitor(&self, hwnd: HWND) {
        use windows::Win32::Graphics::Gdi::{
            GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
        };
        use windows::Win32::UI::WindowsAndMessaging::{
            GetWindowRect, SWP_NOACTIVATE, SWP_NOZORDER, SetWindowPos,
        };

        if !self.mode.get().is_fullscreen() {
            return;
        }
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let mut window = RECT::default();
        // SAFETY: `info`, with `cbSize` set, and `window` are stack locals the
        // calls fill; the monitor handle comes from the live window.
        let read = unsafe {
            GetWindowRect(hwnd, &raw mut window).is_ok()
                && GetMonitorInfoW(
                    MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST),
                    &raw mut info,
                )
                .as_bool()
        };
        let monitor = info.rcMonitor;
        if !read || window == monitor {
            return;
        }
        // The size limits do not apply to a fullscreen window.
        self.limits_waived.set(true);
        // SAFETY: plain integer and flag arguments on the live window, with
        // `None` as the documented no-op z-order handle.
        let moved = unsafe {
            SetWindowPos(
                hwnd,
                None,
                monitor.left,
                monitor.top,
                monitor.right.saturating_sub(monitor.left),
                monitor.bottom.saturating_sub(monitor.top),
                SWP_NOZORDER | SWP_NOACTIVATE,
            )
        };
        self.limits_waived.set(false);
        if let Err(error) = moved {
            tracing::warn!(handle = ?hwnd, ?error, "a fullscreen window does not cover its monitor");
        }
    }

    /// The displays changed: read them again, cover the monitor a fullscreen window is on, and
    /// publish the window as they place it now. A change of another monitor alone can move the
    /// corner this window's position is measured from.
    pub(super) fn follow_displays(&self, hwnd: HWND) {
        self.displays_post.taken();
        if let Err(error) = self.displays.snapshot() {
            tracing::warn!(%error, "the displays could not be read after they changed");
        }
        self.cover_monitor(hwnd);
        if self.still_owns(hwnd) {
            self.publish_window_state(hwnd);
        }
    }
}
