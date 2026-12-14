//! What a Win32 window's cursor shows and how the window holds the pointer.
//!
//! - [`NativeCursor`]: the cursor the window's presentation selected, as
//!   `WM_SETCURSOR` shows it: a system cursor, none, or a cursor made of the
//!   application's image, which the window owns and destroys once another
//!   replaced it.
//! - [`hold`] and [`let_go`]: a grab as Win32 holds one. `ClipCursor` keeps
//!   the pointer inside the client area (`Confined`) or on one pixel of it
//!   (`Locked`), and a locked window registers for the mouse's raw input,
//!   whose `WM_INPUT` its input reads as raw motion
//!   (`WindowStep::PointerLocked`). The clip is the desktop's, not the
//!   window's, so the window lets it go whenever it loses the focus or is
//!   destroyed.

use flui_foundation::geometry::DevicePixelRatio;
use flui_platform::{Cursor, CursorError, CursorIcon, CursorImage, PlatformFailure};
use windows::Win32::{
    Foundation::{HWND, POINT, RECT},
    Graphics::Gdi::{
        ClientToScreen, CreateBitmap, DeleteObject, GetMonitorInfoW, HBITMAP, HMONITOR,
        MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTONULL, MONITORINFO, MonitorFromPoint,
        MonitorFromRect,
    },
    UI::{
        Input::{RAWINPUTDEVICE, RAWINPUTDEVICE_FLAGS, RIDEV_REMOVE, RegisterRawInputDevices},
        WindowsAndMessaging::{
            ClipCursor, CreateIconIndirect, DestroyIcon, GetClientRect, GetCursor, GetCursorPos,
            HCURSOR, HICON, ICONINFO, IDC_APPSTARTING, IDC_ARROW, IDC_CROSS, IDC_HAND, IDC_IBEAM,
            IDC_NO, IDC_SIZEALL, IDC_SIZENESW, IDC_SIZENS, IDC_SIZENWSE, IDC_SIZEWE, IDC_WAIT,
            LoadCursorW, SetCursor,
        },
    },
};
use windows_core::PCWSTR;

/// The cursor a window shows over its client area.
#[derive(Debug)]
pub(crate) enum NativeCursor {
    /// A system cursor, by its `IDC_*` resource.
    System(PCWSTR),
    /// No cursor.
    Hidden,
    /// The application's image, as a cursor the window made of it.
    Image {
        /// The image it was made of, to know it again.
        image: CursorImage,
        /// The cursor, destroyed with this value.
        handle: OwnedCursor,
    },
}

impl NativeCursor {
    /// The arrow, which a window shows before its presentation chose.
    pub(crate) const ARROW: Self = Self::System(IDC_ARROW);

    /// Whether this is the cursor `cursor` asks for: what a repeated request
    /// keeps, so an image is made into a cursor once.
    pub(crate) fn shows(&self, cursor: &Cursor) -> bool {
        match (self, cursor) {
            (Self::System(shown), Cursor::Icon(icon)) => *shown == system_resource(*icon),
            (Self::Hidden, Cursor::Hidden) => true,
            (Self::Image { image, .. }, Cursor::Image(asked)) => image == asked,
            _ => false,
        }
    }

    /// The cursor `cursor` asks for; an image is made into a cursor here.
    ///
    /// # Errors
    /// [`CursorError::Platform`] when Win32 refuses to make the image a cursor.
    pub(crate) fn of(cursor: &Cursor) -> Result<Self, CursorError> {
        Ok(match cursor {
            Cursor::Icon(icon) => Self::System(system_resource(*icon)),
            Cursor::Hidden => Self::Hidden,
            Cursor::Image(image) => Self::Image {
                handle: OwnedCursor::of(image)?,
                image: image.clone(),
            },
        })
    }

    /// Whether this is a cursor the window made and the one Win32 shows now,
    /// which must not be destroyed before another is shown.
    pub(crate) fn is_current(&self) -> bool {
        match self {
            // SAFETY: a plain query of this thread's cursor.
            Self::Image { handle, .. } => (unsafe { GetCursor() }) == handle.0,
            Self::System(_) | Self::Hidden => false,
        }
    }

    /// Show this cursor now: what `WM_SETCURSOR` does over the client area,
    /// and a request does while the pointer is over the window.
    ///
    /// # Errors
    /// [`CursorError::Platform`] when Win32 cannot load the system cursor.
    pub(crate) fn show(&self) -> Result<(), CursorError> {
        // SAFETY: `LoadCursorW(None, resource)` loads a system cursor by its
        // `IDC_*` ordinal, never a caller's pointer, and the system owns the
        // handle it returns; `SetCursor` takes a handle by value, and the
        // image cursor's handle lives as long as `self`, which the window
        // keeps while it is shown.
        unsafe {
            match self {
                Self::System(resource) => {
                    let handle = LoadCursorW(None, *resource)
                        .map_err(|error| CursorError::failed(error.to_string()))?;
                    SetCursor(Some(handle));
                }
                Self::Hidden => {
                    SetCursor(None);
                }
                Self::Image { handle, .. } => {
                    SetCursor(Some(handle.0));
                }
            }
        }
        Ok(())
    }
}

/// The system cursor `icon` names: Win32 has fewer shapes than the vocabulary,
/// so several share one, and a shape it has no counterpart for is the arrow.
fn system_resource(icon: CursorIcon) -> PCWSTR {
    match icon {
        CursorIcon::Pointer | CursorIcon::Copy | CursorIcon::Grab | CursorIcon::Grabbing => {
            IDC_HAND
        }
        CursorIcon::Progress => IDC_APPSTARTING,
        CursorIcon::Wait => IDC_WAIT,
        CursorIcon::Cell | CursorIcon::Crosshair => IDC_CROSS,
        CursorIcon::Text | CursorIcon::VerticalText => IDC_IBEAM,
        CursorIcon::Move | CursorIcon::AllScroll => IDC_SIZEALL,
        CursorIcon::NoDrop | CursorIcon::NotAllowed => IDC_NO,
        CursorIcon::EResize
        | CursorIcon::WResize
        | CursorIcon::EwResize
        | CursorIcon::ColResize => IDC_SIZEWE,
        CursorIcon::NResize
        | CursorIcon::SResize
        | CursorIcon::NsResize
        | CursorIcon::RowResize => IDC_SIZENS,
        CursorIcon::NeResize | CursorIcon::SwResize | CursorIcon::NeswResize => IDC_SIZENESW,
        CursorIcon::NwResize | CursorIcon::SeResize | CursorIcon::NwseResize => IDC_SIZENWSE,
        // Default, ContextMenu, Help, Alias, ZoomIn, ZoomOut, DndAsk and
        // every future variant fall back to the arrow cursor.
        _ => IDC_ARROW,
    }
}

/// A cursor the window made, destroyed when dropped.
#[derive(Debug)]
pub(crate) struct OwnedCursor(HCURSOR);

impl OwnedCursor {
    /// A cursor of `image`: a 32-bit colour bitmap whose alpha is the
    /// cursor's, over a mask that leaves every pixel to it, as Win32 makes an
    /// alpha cursor.
    fn of(image: &CursorImage) -> Result<Self, CursorError> {
        let width = i32::from(image.width());
        let height = i32::from(image.height());
        let bgra: Vec<u8> = image
            .rgba()
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|&[red, green, blue, alpha]| [blue, green, red, alpha])
            .collect();
        // A monochrome row is padded to a 16-bit boundary; every bit set.
        let mask_row = usize::from(image.width()).div_ceil(16) * 2;
        let mask = vec![0xff_u8; mask_row * usize::from(image.height())];
        // SAFETY: both buffers outlive the calls that copy them and hold the
        // bits the dimensions ask for (`CursorImage` holds four bytes per
        // pixel; the mask is sized above); every bitmap made here is deleted
        // before returning, and the icon `CreateIconIndirect` makes is owned
        // by the value returned, which destroys it.
        unsafe {
            let color = CreateBitmap(width, height, 1, 32, Some(bgra.as_ptr().cast()));
            let mono = CreateBitmap(width, height, 1, 1, Some(mask.as_ptr().cast()));
            let made = if color.is_invalid() || mono.is_invalid() {
                Err(CursorError::failed(
                    "Win32 made no bitmap of the cursor image".to_owned(),
                ))
            } else {
                let (x, y) = image.hotspot();
                let info = ICONINFO {
                    fIcon: false.into(),
                    xHotspot: u32::from(x),
                    yHotspot: u32::from(y),
                    hbmMask: mono,
                    hbmColor: color,
                };
                CreateIconIndirect(&raw const info)
                    .map(|icon| Self(HCURSOR(icon.0)))
                    .map_err(|error| CursorError::failed(error.to_string()))
            };
            delete_bitmap(color);
            delete_bitmap(mono);
            made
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

impl Drop for OwnedCursor {
    fn drop(&mut self) {
        // SAFETY: the handle is the icon `CreateIconIndirect` made for this
        // value alone, destroyed once here; the window shows another cursor
        // before it drops this one.
        if let Err(error) = unsafe { DestroyIcon(HICON(self.0.0)) } {
            tracing::warn!(%error, "an image cursor the window made was not destroyed");
        }
    }
}

/// The usage page and usage of a mouse in raw input.
const GENERIC_DESKTOP: u16 = 0x01;
const MOUSE: u16 = 0x02;

/// What a window holds of the pointer, in its client area's own logical
/// coordinates, so the clip follows the window when it moves, resizes or
/// changes scale without rounding drift.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Held {
    /// The pointer stays inside the client area.
    Confined,
    /// The pointer stays on this logical point of the client area, resolved
    /// back to device pixels at the window's current scale on every clip.
    Locked { x: f64, y: f64 },
}

/// Capture a client-relative device pixel as logical coordinates at `scale`.
fn lock_anchor_from_physical(px: i32, py: i32, scale: DevicePixelRatio) -> (f64, f64) {
    (
        scale.to_logical(f64::from(px)),
        scale.to_logical(f64::from(py)),
    )
}

/// Resolve a logical client-relative lock anchor back to device pixels at
/// `scale`, rounding to the nearest pixel without overflow.
fn lock_anchor_to_physical(x: f64, y: f64, scale: DevicePixelRatio) -> POINT {
    let round_axis = |logical: f64| -> i32 {
        let device = (logical * scale.get()).round();
        if !device.is_finite() {
            return 0;
        }
        #[expect(
            clippy::cast_possible_truncation,
            reason = "clamped to i32::MIN..=i32::MAX before truncation"
        )]
        let clamped = device.clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32;
        clamped
    };
    POINT {
        x: round_axis(x),
        y: round_axis(y),
    }
}

/// Hold the pointer for the focused window `hwnd`: inside its client area,
/// or (`locked`) on the pixel it is on, the client area's centre when it is
/// outside, registering for the mouse's raw input to read its motion.
///
/// # Errors
/// [`PlatformFailure::Failed`] when Win32 refuses the clip or the
/// registration; nothing is held then.
pub(crate) fn hold(
    hwnd: HWND,
    locked: bool,
    scale: DevicePixelRatio,
) -> Result<Held, PlatformFailure> {
    let held = if locked {
        let client = client_on_screen(hwnd)?;
        let mut at = POINT::default();
        // SAFETY: a plain query into a live local.
        let inside = unsafe { GetCursorPos(&raw mut at) }.is_ok()
            && (client.left..client.right).contains(&at.x)
            && (client.top..client.bottom).contains(&at.y);
        let (px, py) = if inside {
            (at.x - client.left, at.y - client.top)
        } else {
            (
                (client.right - client.left) / 2,
                (client.bottom - client.top) / 2,
            )
        };
        let (x, y) = lock_anchor_from_physical(px, py, scale);
        Held::Locked { x, y }
    } else {
        Held::Confined
    };
    clip(hwnd, held, scale)?;
    if locked && let Err(error) = register_raw_mouse(Some(hwnd)) {
        let_go(false);
        return Err(error);
    }
    Ok(held)
}

/// Clip the pointer as `held` says, where `hwnd`'s client area is now: what a
/// window holding the pointer does after it moved, resized or changed scale.
/// A lock point the client area no longer reaches, or that no display shows,
/// is moved to the nearest pixel of the client area a display shows, so the
/// pointer never rests over another window or off every display: the desktop
/// clamps a clip to its displays, and a pixel it clamps is no pixel of the
/// client.
///
/// # Errors
/// [`PlatformFailure::Failed`] when no display shows any of the client area,
/// a grab no pointer can be held to, or when Win32 refuses the clip.
pub(crate) fn clip(hwnd: HWND, held: Held, scale: DevicePixelRatio) -> Result<(), PlatformFailure> {
    let client = client_on_screen(hwnd)?;
    let rect = match held {
        Held::Confined => {
            shown_part(client, None).ok_or_else(no_display)?;
            client
        }
        Held::Locked { x, y } => {
            let at = lock_anchor_to_physical(x, y, scale);
            let point = POINT {
                x: client.left.saturating_add(at.x),
                y: client.top.saturating_add(at.y),
            };
            let reach = shown_part(client, Some(point)).ok_or_else(no_display)?;
            let x = point.x.clamp(reach.left, reach.right - 1);
            let y = point.y.clamp(reach.top, reach.bottom - 1);
            RECT {
                left: x,
                top: y,
                right: x.saturating_add(1),
                bottom: y.saturating_add(1),
            }
        }
    };
    // SAFETY: the rectangle is a live local the call reads.
    unsafe { ClipCursor(Some(&raw const rect)) }.map_err(failed)
}

/// The part of `rect` one display shows: the display nearest `near` when it
/// shows some of `rect`, else the display showing most of it. `None` when no
/// display shows any of it. One display's part, not the virtual screen's
/// bounding box, which covers the gaps between displays of different sizes.
fn shown_part(rect: RECT, near: Option<POINT>) -> Option<RECT> {
    let part = |monitor: HMONITOR| {
        let mut info = MONITORINFO {
            cbSize: u32::try_from(size_of::<MONITORINFO>()).expect("BUG: MONITORINFO is small"),
            ..Default::default()
        };
        // SAFETY: `info` is a live local with `cbSize` set; a null or stale
        // monitor only makes the call fail.
        if monitor.is_invalid() || !unsafe { GetMonitorInfoW(monitor, &raw mut info) }.as_bool() {
            return None;
        }
        let display = info.rcMonitor;
        let shown = RECT {
            left: rect.left.max(display.left),
            top: rect.top.max(display.top),
            right: rect.right.min(display.right),
            bottom: rect.bottom.min(display.bottom),
        };
        (shown.left < shown.right && shown.top < shown.bottom).then_some(shown)
    };
    // SAFETY: monitor queries by value.
    near.and_then(|point| part(unsafe { MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST) }))
        .or_else(|| part(unsafe { MonitorFromRect(&raw const rect, MONITOR_DEFAULTTONULL) }))
}

fn no_display() -> PlatformFailure {
    PlatformFailure::Failed {
        message: "no display shows the window's client area".to_owned(),
    }
}

/// Let the pointer go: no clip, and no raw input once a lock held it.
pub(crate) fn let_go(locked: bool) {
    // SAFETY: `ClipCursor(None)` frees the clip; it takes no pointer.
    let _ = unsafe { ClipCursor(None) };
    if locked {
        let _ = register_raw_mouse(None);
    }
}

/// Register `target` for the mouse's raw input, or remove the registration.
fn register_raw_mouse(target: Option<HWND>) -> Result<(), PlatformFailure> {
    let device = RAWINPUTDEVICE {
        usUsagePage: GENERIC_DESKTOP,
        usUsage: MOUSE,
        dwFlags: if target.is_some() {
            RAWINPUTDEVICE_FLAGS(0)
        } else {
            RIDEV_REMOVE
        },
        hwndTarget: target.unwrap_or_default(),
    };
    // SAFETY: the slice and the size describe one live `RAWINPUTDEVICE`.
    unsafe {
        RegisterRawInputDevices(
            std::slice::from_ref(&device),
            std::mem::size_of::<RAWINPUTDEVICE>() as u32,
        )
    }
    .map_err(failed)
}

/// `hwnd`'s client area in screen device pixels.
fn client_on_screen(hwnd: HWND) -> Result<RECT, PlatformFailure> {
    let mut client = RECT::default();
    let mut origin = POINT::default();
    // SAFETY: plain queries of a live window into live locals.
    unsafe {
        GetClientRect(hwnd, &raw mut client).map_err(failed)?;
        if !ClientToScreen(hwnd, &raw mut origin).as_bool() {
            return Err(PlatformFailure::Failed {
                message: "Win32 placed no client area on the screen".to_owned(),
            });
        }
    }
    Ok(RECT {
        left: origin.x,
        top: origin.y,
        right: origin.x.saturating_add(client.right),
        bottom: origin.y.saturating_add(client.bottom),
    })
}

fn failed(error: windows_core::Error) -> PlatformFailure {
    PlatformFailure::Failed {
        message: error.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use flui_foundation::geometry::DevicePixelRatio;

    use super::{lock_anchor_from_physical, lock_anchor_to_physical};

    fn ratio(value: f64) -> DevicePixelRatio {
        DevicePixelRatio::try_new(value).expect("valid scale")
    }

    #[test]
    fn locked_anchor_scales_proportionally_and_round_trips_without_drift() {
        let s1 = ratio(1.0);
        let s125 = ratio(1.25);
        let s15 = ratio(1.5);
        let s2 = ratio(2.0);

        let (lx, ly) = lock_anchor_from_physical(100, 75, s1);
        assert_eq!(lock_anchor_to_physical(lx, ly, s1).x, 100);
        assert_eq!(lock_anchor_to_physical(lx, ly, s1).y, 75);

        let at_125 = lock_anchor_to_physical(lx, ly, s125);
        assert_eq!((at_125.x, at_125.y), (125, 94));

        let at_15 = lock_anchor_to_physical(lx, ly, s15);
        assert_eq!((at_15.x, at_15.y), (150, 113));

        let at_2 = lock_anchor_to_physical(lx, ly, s2);
        assert_eq!((at_2.x, at_2.y), (200, 150));

        // Returning to 1.0x after fractional hops hits the exact original pixel.
        let back = lock_anchor_to_physical(lx, ly, s1);
        assert_eq!((back.x, back.y), (100, 75));
    }

    #[test]
    fn locked_anchor_captured_at_fractional_scale_round_trips_exactly() {
        for scale in [1.0, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0] {
            let dpr = ratio(scale);
            for px in [0, 1, 13, 199, 1024] {
                let (lx, ly) = lock_anchor_from_physical(px, px + 7, dpr);
                let resolved = lock_anchor_to_physical(lx, ly, dpr);
                assert_eq!((resolved.x, resolved.y), (px, px + 7), "scale={scale}");
            }
        }
    }
}
