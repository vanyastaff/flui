//! Windows' player over the rows of every player. It plays real films, with their sound off.

use std::cell::RefCell;
use std::path::Path;
use std::rc::{Rc, Weak};
use std::time::Duration;

use flui_foundation::geometry::Point;
use flui_platform::native_view::NativeContainer;
use flui_platform::testing::{VideoHost, video_conformance};
use windows::Win32::Foundation::{COLORREF, HANDLE, HMODULE};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_WARP;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11CreateDevice, ID3D11Device,
};
use windows::Win32::Graphics::DirectComposition::{DCompositionCreateDevice, IDCompositionTarget};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::Graphics::Gdi::{CLR_INVALID, GetDC, GetPixel, ReleaseDC};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::System::StationsAndDesktops::{
    GetThreadDesktop, GetUserObjectInformationW, UOI_IO,
};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, DispatchMessageW, MSG, MsgWaitForMultipleObjects, PM_REMOVE,
    PeekMessageW, QS_ALLINPUT, TranslateMessage, WS_EX_NOACTIVATE, WS_EX_TOPMOST, WS_POPUP,
    WS_VISIBLE,
};
use windows::core::{BOOL, w};

use super::*;

/// The device pixels in a logical one.
const SCALE: f64 = 1.5;
/// The device pixels of a place of 320 by 180.
const PLACE: (i32, i32) = (480, 270);

/// A window whose content is a tree of visuals, as FLUI's is. It is above every other, so that the
/// screen shows what is in it.
struct Window {
    handle: HWND,
    device: IDCompositionDevice,
    root: IDCompositionVisual,
    _target: IDCompositionTarget,
    /// How many places there were: they take turns at the top of the window and below it.
    places: Cell<i32>,
    /// The film that was opened last.
    last: Rc<RefCell<Weak<Film>>>,
}

/// The engines, and which film they opened last.
#[derive(Debug)]
struct Watched {
    engines: Engines,
    last: Rc<RefCell<Weak<Film>>>,
}

impl VideoEngine for Watched {
    fn open(
        &self,
        end: VideoEnd,
        source: &VideoSource,
        order: &VideoOrder,
        from: Duration,
    ) -> Result<Box<dyn EngineVideo>, Unsupported> {
        let player = self.engines.player(end, source, *order, from)?;
        *self.last.borrow_mut() = player.0.as_ref().map_or_default(Rc::downgrade);
        Ok(Box::new(player))
    }
}

impl Window {
    fn new() -> Self {
        // SAFETY: calls on this thread, whose out-parameters are stack locals; the window is
        // destroyed with this.
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED)
                .ok()
                .expect("an apartment");
            let handle = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_NOACTIVATE,
                w!("STATIC"),
                w!("A video"),
                WS_POPUP | WS_VISIBLE,
                0,
                0,
                PLACE.0,
                2 * PLACE.1,
                None,
                None,
                None,
                None,
            )
            .expect("a window");
            let mut draws: Option<ID3D11Device> = None;
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_WARP,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&raw mut draws),
                None,
                None,
            )
            .expect("a device");
            let draws: IDXGIDevice = draws.expect("a device").cast().expect("one of DXGI's");
            let device: IDCompositionDevice =
                DCompositionCreateDevice(&draws).expect("a composition");
            let target = device.CreateTargetForHwnd(handle, true).expect("a target");
            let root = device.CreateVisual().expect("a visual");
            target.SetRoot(&root).expect("a root");
            Self {
                handle,
                device,
                root,
                _target: target,
                places: Cell::new(0),
                last: Rc::default(),
            }
        }
    }
}

impl Window {
    /// Where the place made last begins, in device pixels.
    fn top(&self) -> i32 {
        PLACE.1 * ((self.places.get() - 1) % 2)
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        // SAFETY: the window of this thread that `new` made.
        unsafe { DestroyWindow(self.handle) }.expect("the window was there");
    }
}

impl VideoHost for Window {
    fn pump(&self) {
        // SAFETY: calls on this thread's queue; `message` is a stack local.
        unsafe {
            MsgWaitForMultipleObjects(None, false, 5, QS_ALLINPUT);
            let mut message = MSG::default();
            while PeekMessageW(&raw mut message, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&raw const message);
                DispatchMessageW(&raw const message);
            }
        }
    }

    fn container(&self) -> (NativeContainer, f64) {
        self.places.update(|places| places + 1);
        let onto_the_window = Matrix3x2 {
            M11: SCALE as f32,
            M22: SCALE as f32,
            M32: self.top() as f32,
            ..Matrix3x2::default()
        };
        // SAFETY: calls on objects of this thread, which read the matrix for the call.
        let visual = unsafe {
            let placed = self.device.CreateVisual().expect("a visual");
            (placed.SetTransform2(&raw const onto_the_window)).expect("its place");
            (self.root.AddVisual(&placed, true, None)).expect("a child of the root");
            // What the player does to its own visual leaves the place alone.
            let visual = self.device.CreateVisual().expect("a visual");
            (placed.AddVisual(&visual, true, None)).expect("a child of the place");
            self.device.Commit().expect("a commit");
            visual
        };
        let native = (self.handle, self.device.clone(), visual);
        (NativeContainer::new(native), SCALE)
    }

    fn films(&self) -> &Path {
        Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/testdata"))
    }

    fn screen(&self, at: Point<f64>) -> Option<[u8; 3]> {
        if !takes_input() {
            // nextest starts each test on a desktop of the run's own, which no screen shows.
            let is_required = std::env::var_os("FLUI_REQUIRE_INPUT_DESKTOP");
            assert!(
                is_required.is_none_or(|it| it != "1"),
                "no screen shows this desktop"
            );
            println!("  no screen shows the picture");
            return None;
        }
        let at = ((at.x * SCALE) as i32, (at.y * SCALE) as i32 + self.top());
        // SAFETY: the screen's own context, given back here; the window's corner is the screen's.
        let colour = unsafe {
            let screen = GetDC(None);
            let colour = GetPixel(screen, at.0, at.1);
            ReleaseDC(None, screen);
            colour
        };
        assert_ne!(
            colour,
            COLORREF(CLR_INVALID),
            "the screen cannot be read: there is none, or it is locked"
        );
        let [red, green, blue, _] = colour.0.to_le_bytes();
        Some([red, green, blue])
    }

    fn clock(&self) -> (Duration, bool) {
        let film = self.last.borrow().upgrade().expect("a film is open");
        // SAFETY: calls on an object of this thread.
        let (at, stands) = unsafe {
            let stands = film.engine.IsPaused().as_bool() || film.engine.IsEnded().as_bool();
            (film.engine.GetCurrentTime(), stands)
        };
        (Duration::from_secs_f64(at), !stands)
    }
}

/// Whether this thread's desktop is the one of the screen and the user's input.
fn takes_input() -> bool {
    let mut takes = BOOL::default();
    // SAFETY: the thread's own desktop, which is not closed, and an out-parameter of this frame
    // with its size.
    let read = unsafe {
        GetThreadDesktop(GetCurrentThreadId()).and_then(|desktop| {
            GetUserObjectInformationW(
                HANDLE(desktop.0),
                UOI_IO,
                Some((&raw mut takes).cast()),
                size_of::<BOOL>() as u32,
                None,
            )
        })
    };
    read.is_ok() && takes.as_bool()
}

#[test]
fn media_foundation_is_a_player_as_every_other() {
    let window = Window::new();
    let last = Rc::clone(&window.last);
    let watched = |turns: &CompletionSource| Watched {
        engines: Engines {
            shared: Shared::default(),
            turns: turns.clone(),
        },
        last,
    };
    video_conformance(watched, &window);
}

/// Red-check: link the library, and an edition of Windows without its media features starts no
/// application that has this crate.
/// ```diff windows
/// src/windows/library.rs
/// -        unsafe { begins(MF_VERSION, MFSTARTUP_FULL) }.ok()?;
/// +        unsafe { windows::Win32::Media::MediaFoundation::MFStartup(MF_VERSION, MFSTARTUP_FULL) }?;
/// ```
#[test]
fn an_application_starts_on_a_windows_without_media() {
    let own = std::fs::read(std::env::current_exe().expect("its path")).expect("this program");
    // The names of the libraries it cannot start without lie in it in ASCII. Those looked for are
    // written backwards here, so that the test does not find its own words.
    let names = |backwards: &str| {
        let library: Vec<u8> = backwards.bytes().rev().collect();
        (own.windows(library.len())).any(|part| part.eq_ignore_ascii_case(&library))
    };
    assert!(names("lld.11d3d"), "the names are found");
    assert!(!names("lld.talpfm"));
}

/// The engine tells the time four times a second, and the owner wakes for none of them but where
/// the end of the film is to be: the engine does not always say that it came there.
///
/// Red-check:
/// ```diff windows
/// src/windows.rs
/// -        self.since.elapsed().as_millis() >= u128::from(self.from.load(Ordering::Relaxed))
/// +        self.from.load(Ordering::Relaxed) != u64::MAX
/// ```
#[test]
fn the_time_is_heard_where_the_end_is_to_be() {
    let time = TimeHeard::never();
    assert!(!time.is_due(), "before anything plays");
    time.is_heard_after(Some(Duration::ZERO));
    assert!(time.is_due(), "after a start");
    time.is_heard_after(Some(Duration::from_secs(3600)));
    assert!(!time.is_due(), "an hour before the end");
    time.is_heard_after(Some(Duration::MAX));
    assert!(!time.is_due(), "of a film without an end");
    time.is_heard_after(None);
    assert!(!time.is_due(), "while it stands");
}
