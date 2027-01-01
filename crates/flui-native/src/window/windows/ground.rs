//! The ground of a window: what it shows where no frame reaches, in the strip a window grew by
//! before its frame came, before the first frame and under a native view that has painted nothing.
//!
//! It is in the colour the frames clear to
//! ([`HostWindow::set_uncovered_color`](crate::host_window::HostWindow::set_uncovered_color)), and
//! in the theme's before the first of them. It lies on the window's own surface, which GDI draws
//! and the desktop window manager shows under every layer of the window. A window with a backdrop
//! has a clear one, or the backdrop would be seen nowhere. A swap chain put on the window itself in
//! place of the layers (`FLUI_DX12_NO_DCOMP`) leaves none of it to be seen from its first frame on.

use flui_painting::styling::{Color, OpaqueColor};
use flui_platform::Brightness;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, AlphaBlend, BLACK_BRUSH, BLENDFUNCTION, CreateBitmap,
    CreateCompatibleDC, DeleteDC, DeleteObject, FillRect, GetClipBox, GetDC, GetStockObject,
    HBRUSH, HDC, ReleaseDC, SelectObject,
};

use super::proc::WindowContext;

impl WindowContext {
    /// The colour of the ground.
    pub(super) fn ground(&self) -> OpaqueColor {
        self.frames_ground
            .get()
            .unwrap_or_else(|| of_theme(self.appearance.get()))
    }

    /// The frames of `hwnd`, this context's window, clear to `color` from now on.
    pub(super) fn set_clear_color(&self, hwnd: HWND, color: OpaqueColor) {
        self.frames_ground.set(Some(color));
        self.ground_changed(hwnd);
    }

    /// The ground of `hwnd`, this context's window, is to be another one: its colour changed, or
    /// the window has a backdrop from now on or none.
    pub(super) fn ground_changed(&self, hwnd: HWND) {
        self.extend_frame(hwnd);
        // SAFETY: the window's own device context, given back here. A window that is not shown has
        // an empty one, and is asked to erase itself as it is shown.
        unsafe {
            let surface = GetDC(Some(hwnd));
            self.paint_background(hwnd, surface);
            ReleaseDC(Some(hwnd), surface);
        }
        self.recolor_native_views();
    }

    /// Lays the ground of `hwnd`, this context's window, on `surface` as far as that is to be
    /// drawn.
    pub(super) fn paint_background(&self, hwnd: HWND, surface: HDC) {
        lay(surface, (!self.has_backdrop(hwnd)).then(|| self.ground()));
    }

    /// The system's frame reaches under the content of `hwnd`, this context's window, as far as its
    /// backdrop and its title bar need now.
    pub(super) fn extend_frame(&self, hwnd: HWND) {
        let has_system_title_bar = self.frame.get().has_system_title_bar();
        super::backdrop::extend_frame(hwnd, self.has_backdrop(hwnd), has_system_title_bar);
    }

    fn has_backdrop(&self, hwnd: HWND) -> bool {
        let material = self.snapshot.published().capabilities.material();
        super::backdrop::draws_backdrop(hwnd, material)
    }
}

/// The colour of a window of the system's own in the theme.
fn of_theme(appearance: Brightness) -> OpaqueColor {
    const DARK: OpaqueColor = match OpaqueColor::try_new(Color::rgb(32, 32, 32)) {
        Ok(color) => color,
        Err(_) => OpaqueColor::BLACK,
    };
    if appearance.is_dark() {
        DARK
    } else {
        OpaqueColor::WHITE
    }
}

/// Covers what `surface` is to be drawn of with `color`, or clears it.
fn lay(surface: HDC, color: Option<OpaqueColor>) {
    let mut area = RECT::default();
    // SAFETY: calls on the device context the caller has for the time of the call, and on objects
    // made and deleted here; the rectangle and the pixel are stack locals.
    unsafe {
        GetClipBox(surface, &raw mut area);
        let Some(color) = color else {
            // The black of GDI has no alpha, so the desktop window manager shows what is under it.
            let nothing = HBRUSH(GetStockObject(BLACK_BRUSH).0);
            FillRect(surface, &raw const area, nothing);
            return;
        };
        // One pixel stretched, since a brush writes no alpha: where the system's frame reaches under
        // the content such a colour is added to what the frame shows.
        let [red, green, blue, _] = color.color().to_rgba8();
        let pixel = [blue, green, red, u8::MAX];
        let source = CreateCompatibleDC(Some(surface));
        let bitmap = CreateBitmap(1, 1, 1, 32, Some(pixel.as_ptr().cast()));
        let before = SelectObject(source, bitmap.into());
        let over = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: u8::MAX,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let (width, height) = (area.right - area.left, area.bottom - area.top);
        let _ = AlphaBlend(
            surface, area.left, area.top, width, height, source, 0, 0, 1, 1, over,
        );
        SelectObject(source, before);
        let _ = DeleteObject(bitmap.into());
        let _ = DeleteDC(source);
    }
}

#[cfg(all(test, feature = "testing"))]
mod tests {
    use std::ffi::c_void;
    use std::rc::Rc;

    use flui_painting::styling::{Color, OpaqueColor};
    use flui_platform::{WindowCommand, WindowMaterial, WindowMode, WindowOptions};
    use flui_testing::window_commands::AdmitAndApply as _;
    use flui_testing::window_handler::RecordingWindowHandler;
    use windows::Win32::Foundation::{HWND, WPARAM};
    use windows::Win32::Graphics::Gdi::{
        BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS,
        DeleteDC, DeleteObject, GdiFlush, GetDC, GetPixel, RDW_INVALIDATE, RDW_UPDATENOW,
        RedrawWindow, ReleaseDC, SelectObject, UpdateWindow,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, SendMessageW, WINDOW_EX_STYLE, WINDOW_STYLE, WM_ERASEBKGND, WS_CHILD,
        WS_VISIBLE,
    };
    use windows::core::w;

    use super::super::WindowsWindow;
    use crate::HostWindow;
    use crate::platform::Platform as _;

    /// What the window lays on its surface as Win32 asks it to erase that: alpha, red, green, blue.
    fn erased(hwnd: HWND) -> u32 {
        let format = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: 1,
                biHeight: 1,
                biPlanes: 1,
                biBitCount: 32,
                ..BITMAPINFOHEADER::default()
            },
            ..BITMAPINFO::default()
        };
        let mut pixels: *mut c_void = std::ptr::null_mut();
        // SAFETY: plain calls for objects made and deleted here, and a message to the live window
        // of this thread, which draws into them during the call. The section gives one pixel of 32
        // bits, written before the message and read after GDI is done.
        unsafe {
            let surface = CreateCompatibleDC(None);
            let section = CreateDIBSection(
                None,
                &raw const format,
                DIB_RGB_COLORS,
                &raw mut pixels,
                None,
                0,
            )
            .expect("a bitmap of one pixel");
            let pixel = pixels.cast::<u32>();
            pixel.write(0x7f7f_7f7f);
            let before = SelectObject(surface, section.into());
            SendMessageW(hwnd, WM_ERASEBKGND, Some(WPARAM(surface.0 as usize)), None);
            let _ = GdiFlush();
            let erased = pixel.read();
            SelectObject(surface, before);
            let _ = DeleteObject(section.into());
            let _ = DeleteDC(surface);
            erased
        }
    }

    /// What is on the surface of the shown window now: blue, green, red.
    fn shown(hwnd: HWND) -> u32 {
        // SAFETY: plain calls for the live window, whose surface is given back.
        unsafe {
            let surface = GetDC(Some(hwnd));
            let pixel = GetPixel(surface, 5, 5);
            ReleaseDC(Some(hwnd), surface);
            pixel.0
        }
    }

    fn open(platform: &crate::WindowsPlatform) -> (Rc<dyn HostWindow>, HWND) {
        let window = platform
            .open_window(
                WindowOptions::default().title("flui ground"),
                RecordingWindowHandler::new(),
            )
            .expect("a Win32 window opens");
        let hwnd = (&*window as &dyn std::any::Any)
            .downcast_ref::<WindowsWindow>()
            .expect("a Win32 platform opens Win32 windows")
            .hwnd();
        (window, hwnd)
    }

    /// A window that the application put into FLUI's keeps what it has drawn as the ground changes.
    ///
    /// Red-check: leave `WS_CLIPCHILDREN` out of the style a window is made with.
    /// ```diff windows
    /// src/window/windows/window.rs
    /// -            let style = WS_CLIPCHILDREN
    /// -                | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(frame_style(
    /// +            let style = windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(frame_style(
    /// ```
    #[test]
    fn the_ground_stays_off_a_window_inside() {
        /// `SS_WHITERECT`: a rectangle of one of the system's colours.
        const FILLED: WINDOW_STYLE = WINDOW_STYLE(6);
        let platform = crate::WindowsPlatform::try_new().expect("platform");
        let (window, hwnd) = open(&platform);
        // SAFETY: a child of the live window, on its thread, of a class of the system's; it goes
        // with the window.
        let inside = unsafe {
            let inside = CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("STATIC"),
                None,
                WS_CHILD | WS_VISIBLE | FILLED,
                0,
                0,
                20,
                20,
                Some(hwnd),
                None,
                None,
                None,
            )
            .expect("the system makes a rectangle");
            let _ = UpdateWindow(inside);
            inside
        };
        let filled = shown(inside);
        let color = OpaqueColor::try_new(Color::rgb(0x12, 0x34, 0x56)).expect("opaque");
        assert_ne!(filled, 0x0056_3412);
        window.set_uncovered_color(color);
        assert_eq!(shown(inside), filled);

        window
            .admit_and_apply(WindowCommand::SetMode(WindowMode::Fullscreen))
            .expect("the window fills its display");
        // A window of another size has the surface of what is in it drawn again.
        // SAFETY: a plain call for the live child, which draws itself before the call ends.
        let is_drawn =
            unsafe { RedrawWindow(Some(inside), None, None, RDW_INVALIDATE | RDW_UPDATENOW) };
        assert!(is_drawn.as_bool() && shown(inside) == filled);
        window.set_uncovered_color(OpaqueColor::BLACK);
        assert_eq!(shown(inside), filled, "in fullscreen too");
    }

    /// Where no frame reaches, a window is in the colour of its frames, opaque, and a window on a
    /// material is clear, both from the moment that changes.
    ///
    /// Red-check: have `WM_ERASEBKGND` leave the surface as it is, or leave `ground_changed`
    /// out of `SetMaterial`, and the window shows its colour where Mica is to be.
    /// ```diff windows
    /// src/window/windows/proc.rs
    ///                          let surface = windows::Win32::Graphics::Gdi::HDC(wparam.0 as *mut _);
    /// -                        ctx.paint_background(hwnd, surface);
    /// ```
    /// ```diff windows
    /// src/window/windows/window.rs
    /// -                    ctx.ground_changed(self.hwnd);
    /// ```
    #[test]
    fn a_window_has_its_colour_where_no_frame_reaches_and_nothing_on_a_material() {
        let platform = crate::WindowsPlatform::try_new().expect("platform");
        let (window, hwnd) = open(&platform);
        assert_eq!(erased(hwnd) >> 24, 0xff, "opaque in the theme's colour");

        let color = OpaqueColor::try_new(Color::rgb(0x12, 0x34, 0x56)).expect("opaque");
        window.set_uncovered_color(color);
        assert_eq!(erased(hwnd), 0xff12_3456);
        assert_eq!(shown(hwnd), 0x0056_3412, "at once");

        if !window.state().capabilities.material().is_available() {
            eprintln!("skipped: this machine's build draws no material");
            return;
        }
        for (material, on_the_surface, at_once) in [
            (WindowMaterial::System, 0, 0),
            (WindowMaterial::Opaque, 0xff12_3456, 0x0056_3412),
        ] {
            window
                .admit_and_apply(WindowCommand::SetMaterial(material))
                .expect("the build takes it");
            assert_eq!(erased(hwnd), on_the_surface, "{material:?}");
            assert_eq!(shown(hwnd), at_once, "{material:?}");
        }
    }
}
