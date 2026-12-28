//! A window on an X server of the case's own, read back from the server.
//!
//! The engine presents to it as to any window of a host: through the raw handles of a
//! [`SurfaceTarget`] on a [`DisplayConnection`], over the driver's own swap chain.

use std::ffi::CString;
use std::num::NonZeroU32;
use std::process::Child;
use std::ptr::NonNull;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use flui_foundation::FrameStamp;
use flui_foundation::sync::CrossThreadMutex;
use flui_platform::{DisplayConnection, SurfaceTarget, SwapChainStatistics, testing::xvfb};
use raw_window_handle::{
    DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, RawDisplayHandle,
    RawWindowHandle, WindowHandle, XcbDisplayHandle, XcbWindowHandle,
};
use x11rb::connection::Connection as _;
use x11rb::protocol::xproto::{
    ConfigureWindowAux, ConnectionExt as _, CreateWindowAux, ImageFormat, MapState, WindowClass,
};
use x11rb::rust_connection::RustConnection;
use x11rb::xcb_ffi::XCBConnection;

/// The pixel of a window nothing was presented to, `[red, green, blue]`: no scene of the cases
/// holds it.
pub(super) const BLANK: [u8; 3] = [0xff, 0x00, 0xff];

/// How long the server gets for what a case waits for.
const PATIENCE: Duration = Duration::from_secs(10);

/// How long a window is watched for a present that must not have been made yet: far past what a
/// software present takes.
const WATCHED: Duration = Duration::from_millis(40);

/// What the host's part of a present panics with where a case asks it to.
pub(super) const UNWOUND: &str = "the window's host panics before a present";

/// The X server, ended as it drops.
struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The connection the graphics driver presents over.
pub(super) struct Display {
    xcb: XCBConnection,
    screen: i32,
    /// Last, so that the server outlives the connection.
    _server: Server,
}

impl HasDisplayHandle for Display {
    #[expect(
        unsafe_code,
        reason = "a raw display handle is borrowed for as long as the connection lives"
    )]
    fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
        let raw = NonNull::new(self.xcb.get_raw_xcb_connection());
        // SAFETY: the connection the pointer names closes only as this value drops, and the
        // borrow cannot outlive the `&self` it is made from.
        Ok(unsafe {
            DisplayHandle::borrow_raw(RawDisplayHandle::Xcb(XcbDisplayHandle::new(
                raw,
                self.screen,
            )))
        })
    }
}

impl DisplayConnection for Display {}

/// How two pictures first differ, row by row from the top left.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Difference {
    Size {
        ours: (u32, u32),
        theirs: (u32, u32),
    },
    Pixel {
        at: (u32, u32),
        ours: [u8; 3],
        theirs: [u8; 3],
    },
}

/// The pixels of a window, `[red, green, blue]` from the top left, row by row.
#[derive(Clone, PartialEq, Eq)]
pub(super) struct Picture {
    pub(super) size: (u32, u32),
    pub(super) pixels: Vec<[u8; 3]>,
}

impl Picture {
    /// A picture of `size` that is `pixel` all over.
    pub(super) fn all(size: (u32, u32), pixel: [u8; 3]) -> Self {
        Self {
            size,
            pixels: vec![pixel; (size.0 * size.1) as usize],
        }
    }

    /// The pixels of `size` in tightly packed RGBA8, without their alpha: a window has none.
    pub(super) fn from_rgba(size: (u32, u32), rgba: &[u8]) -> Self {
        Self {
            size,
            pixels: rgba
                .as_chunks::<4>()
                .0
                .iter()
                .map(|p| [p[0], p[1], p[2]])
                .collect(),
        }
    }

    /// How this picture first differs from `other`.
    pub(super) fn first_difference(&self, other: &Self) -> Option<Difference> {
        if self.size != other.size {
            return Some(Difference::Size {
                ours: self.size,
                theirs: other.size,
            });
        }
        let (at, (ours, theirs)) =
            (self.pixels.iter().zip(&other.pixels).enumerate()).find(|(_, (a, b))| a != b)?;
        let at = u32::try_from(at).expect("a window of a test is small");
        Some(Difference::Pixel {
            at: (at % self.size.0, at / self.size.0),
            ours: *ours,
            theirs: *theirs,
        })
    }
}

impl std::fmt::Debug for Picture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Picture")
            .field("size", &self.size)
            .finish_non_exhaustive()
    }
}

/// A present the engine announced, and what the window showed until then.
#[derive(Debug)]
pub(super) struct Announced {
    pub(super) frame: Option<FrameStamp>,
    pub(super) shown: Picture,
}

/// The window, as the engine's surface holds it.
pub(super) struct Window {
    display: Arc<Display>,
    /// Another client of the server: it reads what the server shows, whatever the driver's
    /// connection holds back.
    reader: RustConnection,
    xid: NonZeroU32,
    visual: Option<NonZeroU32>,
    /// The presents announced since they were last taken, once [`Window::listen`] was called.
    announced: CrossThreadMutex<Option<Vec<Announced>>>,
    /// The next present announced unwinds, once [`Window::unwind_next_present`] asked for it.
    unwinds: AtomicBool,
}

impl Window {
    /// A mapped window of `size` on a new X server, [`BLANK`] all over. `None` where Xvfb is not
    /// installed, which fails a run that sets `FLUI_REQUIRE_GPU`.
    pub(super) fn open(size: (u16, u16)) -> Option<(Arc<Self>, Arc<Display>)> {
        let (server, name) = match xvfb::start(|command| {
            command.args(["-screen", "0", "640x480x24"]);
        }) {
            Ok((server, name)) => (Server(server), name),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                assert!(
                    std::env::var_os("FLUI_REQUIRE_GPU").is_none(),
                    "FLUI_REQUIRE_GPU is set and Xvfb is missing"
                );
                eprintln!("skipping: no Xvfb");
                return None;
            }
            Err(error) => panic!("Xvfb starts: {error}"),
        };
        let named = CString::new(name.as_str()).expect("a display's name holds no NUL");
        let (xcb, screen) = XCBConnection::connect(Some(&named)).expect("the server answers");
        let root = &xcb.setup().roots[screen];
        assert_eq!(
            root.root_depth, 24,
            "the server's screen is the one asked for"
        );
        let xid = xcb.generate_id().expect("an id is left");
        let look = CreateWindowAux::new()
            .background_pixel(u32::from_be_bytes([0, BLANK[0], BLANK[1], BLANK[2]]))
            .override_redirect(1);
        xcb.create_window(
            root.root_depth,
            xid,
            root.root,
            0,
            0,
            size.0,
            size.1,
            0,
            WindowClass::INPUT_OUTPUT,
            root.root_visual,
            &look,
        )
        .expect("the request is sent")
        .check()
        .expect("the server makes the window");
        xcb.map_window(xid)
            .expect("the request is sent")
            .check()
            .expect("the server maps the window");
        let visual = NonZeroU32::new(root.root_visual);
        let (reader, _) = RustConnection::connect(Some(&name)).expect("the server answers");
        let display = Arc::new(Display {
            xcb,
            screen: i32::try_from(screen).expect("the server has one screen"),
            _server: server,
        });
        let window = Arc::new(Self {
            display: Arc::clone(&display),
            reader,
            xid: NonZeroU32::new(xid).expect("an id is not zero"),
            visual,
            announced: CrossThreadMutex::default(),
            unwinds: AtomicBool::new(false),
        });
        until("the window is viewable", || {
            let state = (window.reader.get_window_attributes(xid))
                .expect("the request is sent")
                .reply()
                .expect("the window is there")
                .map_state;
            (state == MapState::VIEWABLE).then_some(())
        });
        let blank = Picture::all((size.0.into(), size.1.into()), BLANK);
        window.shows(&blank);
        Some((window, display))
    }

    /// What the server shows of the window.
    pub(super) fn picture(&self) -> Picture {
        let xid = self.xid.get();
        let size = (self.reader.get_geometry(xid))
            .expect("the request is sent")
            .reply()
            .expect("the window is there");
        let image = (self.reader)
            .get_image(
                ImageFormat::Z_PIXMAP,
                xid,
                0,
                0,
                size.width,
                size.height,
                u32::MAX,
            )
            .expect("the request is sent")
            .reply()
            .expect("the whole window is on the screen");
        // Depth 24 in 32 bits, the least significant byte blue: Xvfb on a little-endian machine.
        let pixels = image
            .data
            .as_chunks::<4>()
            .0
            .iter()
            .map(|p| [p[2], p[1], p[0]]);
        Picture {
            size: (size.width.into(), size.height.into()),
            pixels: pixels.collect(),
        }
    }

    /// Wait until the server shows `picture`.
    pub(super) fn shows(&self, picture: &Picture) {
        let mut last = None;
        let started = Instant::now();
        while started.elapsed() < PATIENCE {
            let shown = self.picture();
            if shown == *picture {
                return;
            }
            last = Some(shown);
            std::thread::sleep(Duration::from_millis(2));
        }
        let shown = last.expect("the window was read");
        panic!(
            "the window shows {shown:?}, not {picture:?}; the first pixel that differs: {:?}",
            shown.first_difference(picture)
        );
    }

    /// Give the window another size, as its user does.
    pub(super) fn resize(&self, size: (u16, u16)) {
        let aux = ConfigureWindowAux::new()
            .width(u32::from(size.0))
            .height(u32::from(size.1));
        (self.reader.configure_window(self.xid.get(), &aux))
            .expect("the request is sent")
            .check()
            .expect("the server resizes the window");
    }

    /// Keep each present announced from now on, with what the window showed until then. Each is
    /// watched for a while, so a test that reads none does not ask.
    pub(super) fn listen(&self) {
        *self.announced.lock() = Some(Vec::new());
    }

    /// Have the host's part of the next present panic, between the frame and its present.
    pub(super) fn unwind_next_present(&self) {
        self.unwinds.store(true, Ordering::Relaxed);
    }

    /// The presents announced since the last question.
    pub(super) fn take_announced(&self) -> Vec<Announced> {
        let mut announced = self.announced.lock();
        std::mem::take(announced.as_mut().expect("the window was asked to listen"))
    }
}

fn until<T>(what: &str, mut answer: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + PATIENCE;
    loop {
        if let Some(answer) = answer() {
            return answer;
        }
        assert!(Instant::now() < deadline, "timed out waiting until {what}");
        std::thread::sleep(Duration::from_millis(2));
    }
}

impl HasWindowHandle for Window {
    #[expect(
        unsafe_code,
        reason = "a raw window handle is borrowed for as long as the target lives"
    )]
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        let mut handle = XcbWindowHandle::new(self.xid);
        handle.visual_id = self.visual;
        // SAFETY: an X window is an integer, and this one lives as long as the connection that
        // made it, which `self.display` holds.
        Ok(unsafe { WindowHandle::borrow_raw(RawWindowHandle::Xcb(handle)) })
    }
}

impl HasDisplayHandle for Window {
    fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
        self.display.display_handle()
    }
}

impl SurfaceTarget for Window {
    /// On a window that listens, watches it a while, so that a present made before this call has
    /// been shown, and keeps what it shows.
    fn pre_present_notify(&self, frame: Option<FrameStamp>, _: SwapChainStatistics) {
        assert!(!self.unwinds.swap(false, Ordering::Relaxed), "{UNWOUND}");
        if self.announced.lock().is_none() {
            return;
        }
        std::thread::sleep(WATCHED);
        let shown = self.picture();
        if let Some(announced) = self.announced.lock().as_mut() {
            announced.push(Announced { frame, shown });
        }
    }

    fn keep_past_close(&self) {}
}
