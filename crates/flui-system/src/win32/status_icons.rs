//! Status icons over `Shell_NotifyIconW`, on a thread of their own (ADR-0534).
//!
//! A menu in Windows runs the messages of its thread until it closes, so the
//! icons' menus open on a thread with a hidden window, and the application's own
//! goes on. The application writes what it wants into [`WantedIcons`]; the thread
//! compares that with what it shows, in [`Shelf`]; both know no Win32. This file
//! is the window, its messages and the shell's calls.
//!
//! The window is a top-level one, never shown: a message-only window hears neither
//! `TaskbarCreated` nor a change of the colours, and cannot take the foreground,
//! without which a menu stays open as the user presses elsewhere.

mod shelf;
mod wanted;

use std::cell::RefCell;
use std::convert::Infallible;
use std::rc::Rc;
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use flui_foundation::panic::{AfterPanic, os_entry};
use flui_platform::SystemFailure;
use flui_platform::menu::{MenuEntryId, MenuMark, MenuPicture, PictureEntry, PictureKind};
use windows::Win32::Foundation::{
    ERROR_OPERATION_ABORTED, GetLastError, HWND, LPARAM, LRESULT, SetLastError, WIN32_ERROR, WPARAM,
};
use windows::Win32::Graphics::Gdi::{COLOR_WINDOWTEXT, GetSysColor};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
use windows::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
use windows::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime;
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NIM_SETFOCUS,
    NIM_SETVERSION, NIN_SELECT, NOTIFY_ICON_MESSAGE, NOTIFYICON_VERSION_4, NOTIFYICONDATAW,
    NOTIFYICONDATAW_0, NOTIFYICONIDENTIFIER, Shell_NotifyIconGetRect, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    ChangeWindowMessageFilterEx, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu,
    DestroyWindow, DispatchMessageW, EndMenu, FindWindowW, GWLP_USERDATA, GetForegroundWindow,
    GetMessageW, GetSystemMetrics, GetWindowLongPtrW, HMENU, InsertMenuItemW, KillTimer,
    MENU_ITEM_STATE, MENU_ITEM_TYPE, MENUITEMINFOW, MFS_CHECKED, MFS_DEFAULT, MFS_DISABLED,
    MFT_RADIOCHECK, MFT_SEPARATOR, MFT_STRING, MIIM_FTYPE, MIIM_ID, MIIM_STATE, MIIM_STRING,
    MIIM_SUBMENU, MSG, MSGFLT_ALLOW, PostMessageW, PostQuitMessage, RegisterClassExW,
    RegisterWindowMessageW, SM_CXSMICON, SM_MENUDROPALIGNMENT, SPI_GETHIGHCONTRAST,
    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SetForegroundWindow, SetTimer, SetWindowLongPtrW,
    SystemParametersInfoW, TPM_LEFTALIGN, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTALIGN,
    TPM_RIGHTBUTTON, TPMPARAMS, TrackPopupMenuEx, WM_APP, WM_CLOSE, WM_CONTEXTMENU, WM_DESTROY,
    WM_DISPLAYCHANGE, WM_DPICHANGED, WM_NULL, WM_SETTINGCHANGE, WM_SYSCOLORCHANGE, WM_TIMER,
    WNDCLASSEXW, WS_EX_TOOLWINDOW, WS_POPUP,
};
use windows::core::{PWSTR, w};

use self::shelf::{Look, Next, Point, Shelf, Shell};
use self::wanted::{IconNumber, WantedIcons};
use super::icon::Icon;
use super::os_code;
use crate::status_icon::{
    StatusArea, StatusDrawing, StatusError, StatusFeed, StatusHold, StatusIconId, StatusPicture,
};

/// What the shell sends of an icon: the point in `wparam`, the event and the
/// icon's number in `lparam`.
const FROM_SHELL: u32 = WM_APP;
/// The application wants other icons.
const FOLLOW: u32 = WM_APP + 1;
/// The three below are the window's own: what is sent to it may arrive inside a
/// call of the shell, so it is posted on and carried out from the queue.
const AREA_BEGAN: u32 = WM_APP + 2;
const LOOK_CHANGED: u32 = WM_APP + 3;
const PRESSED: u32 = WM_APP + 4;
const MENU_ASKED: u32 = WM_APP + 5;

/// A press by the keyboard: `NIN_SELECT | NINF_KEY`.
const NIN_KEYSELECT: u32 = NIN_SELECT | 1;

/// How long the end of the application waits for its icons to go. One left behind
/// stays on the taskbar until the pointer passes over it.
const FAREWELL: Duration = Duration::from_secs(1);

/// The icons' window, as another thread names it.
#[derive(Clone, Copy)]
struct Address(isize);

impl Address {
    fn window(self) -> HWND {
        HWND(self.0 as *mut core::ffi::c_void)
    }
}

/// The icons of one UI runtime and the thread that shows them, which starts with
/// the first.
pub(crate) struct StatusThread {
    wanted_icons: Arc<WantedIcons<Address>>,
    /// Closed as the thread ends.
    running: RefCell<Option<mpsc::Receiver<Infallible>>>,
}

impl Default for StatusThread {
    fn default() -> Self {
        Self {
            wanted_icons: Arc::new(WantedIcons::new()),
            running: RefCell::new(None),
        }
    }
}

impl StatusThread {
    fn start(&self) -> Result<(), StatusError> {
        if self.running.borrow().is_some() {
            return Ok(());
        }
        let (alive, running) = mpsc::channel();
        let wanted_icons = Arc::clone(&self.wanted_icons);
        std::thread::Builder::new()
            .name("flui-status-icons".to_owned())
            .spawn(move || {
                let _alive = alive;
                show_icons(&wanted_icons);
            })
            .map_err(|error| system(error.raw_os_error().unwrap_or(i32::MAX)))?;
        *self.running.borrow_mut() = Some(running);
        Ok(())
    }

    /// Have the thread look at what is wanted.
    fn tell(&self, window: Option<Address>) {
        let Some(address) = window else {
            return;
        };
        // SAFETY: a message without a pointer, to a window of this process that
        // its thread keeps while it listens.
        let posted = unsafe { PostMessageW(Some(address.window()), FOLLOW, WPARAM(0), LPARAM(0)) };
        if let Err(error) = posted {
            tracing::warn!(%error, "the status icons were not told of a change");
            self.wanted_icons.mark_untold();
        }
    }
}

impl Drop for StatusThread {
    fn drop(&mut self) {
        self.tell(self.wanted_icons.finish());
        if let Some(running) = self.running.get_mut().take() {
            // Either way there is nothing more to do: it ended, or it is held up by
            // a shell that does not answer.
            let _ = running.recv_timeout(FAREWELL);
        }
    }
}

/// The status area of the taskbar, for one runtime's [`StatusIcons`](crate::status_icon::StatusIcons).
pub(crate) struct WindowsStatusArea(Rc<StatusThread>);

impl WindowsStatusArea {
    pub(crate) fn new(thread: Rc<StatusThread>) -> Self {
        Self(thread)
    }
}

impl StatusArea for WindowsStatusArea {
    fn show(
        &self,
        id: &StatusIconId,
        drawing: StatusDrawing,
        feed: StatusFeed,
    ) -> Result<Box<dyn StatusHold>, StatusError> {
        self.0.start()?;
        let (number, window) = self.0.wanted_icons.add(id, drawing, feed)?;
        self.0.tell(window);
        Ok(Box::new(IconRegistration {
            thread: Rc::clone(&self.0),
            number,
        }))
    }
}

/// One icon, wanted until this is dropped.
struct IconRegistration {
    thread: Rc<StatusThread>,
    number: IconNumber,
}

impl StatusHold for IconRegistration {
    fn update(&self, drawing: StatusDrawing) {
        self.thread
            .tell(self.thread.wanted_icons.redraw(self.number, drawing));
    }
}

impl Drop for IconRegistration {
    fn drop(&mut self) {
        self.thread
            .tell(self.thread.wanted_icons.remove(self.number));
    }
}

fn system(code: i32) -> StatusError {
    StatusError::System(SystemFailure::Os(code))
}

fn last_error() -> i32 {
    os_code(windows::core::Error::from_thread().code())
}

/// The icons' thread, from its start to its end.
fn show_icons(wanted_icons: &Arc<WantedIcons<Address>>) {
    /// Ends every icon left as the thread does, a panic included.
    struct End<'a> {
        wanted_icons: &'a WantedIcons<Address>,
        error: StatusError,
    }
    impl Drop for End<'_> {
        fn drop(&mut self) {
            self.wanted_icons.end(self.error);
        }
    }
    let mut end = End {
        wanted_icons: wanted_icons.as_ref(),
        error: system(ERROR_OPERATION_ABORTED.0.cast_signed()),
    };
    if let Err(code) =
        IconsWindow::create(wanted_icons).and_then(|window| window.listen(wanted_icons))
    {
        tracing::warn!(code, "the status icons have no window");
        end.error = system(code);
    }
}

/// What the window's procedure reaches through the window.
struct Behind {
    shelf: Shelf<TaskbarShell, Address>,
    /// The message a taskbar sends to every window as it is made.
    taskbar_created: u32,
}

/// The hidden window and what is behind it, on the thread that made both.
struct IconsWindow {
    window: HWND,
    /// Kept for the window's life: its procedure reads it through the window's
    /// user data. Owned as a raw pointer rather than a `Box`, so moving this
    /// value doesn't assert unique access over what the procedure reads.
    behind: std::ptr::NonNull<Behind>,
}

impl IconsWindow {
    fn create(wanted_icons: &Arc<WantedIcons<Address>>) -> Result<Self, i32> {
        let class = w!("FluiStatusIcons");
        // SAFETY: the module's own instance; nothing is passed.
        let instance = unsafe { GetModuleHandleW(None) }.map_err(|error| os_code(error.code()))?;
        let description = WNDCLASSEXW {
            cbSize: size_u32::<WNDCLASSEXW>(),
            lpfnWndProc: Some(icons_procedure),
            hInstance: instance.into(),
            lpszClassName: class,
            ..Default::default()
        };
        // SAFETY: `description` outlives the call and names a procedure of this
        // module; a second registration of the identical class fails and leaves
        // the first in place.
        let _ = unsafe { RegisterClassExW(&raw const description) };
        // SAFETY: a window of that class on this thread, never shown, with no
        // parameter of ours.
        let window = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW,
                class,
                None,
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(instance.into()),
                None,
            )
        }
        .map_err(|error| os_code(error.code()))?;
        // SAFETY: a literal string; the filter is that of this thread's window. An
        // elevated application hears of a taskbar, which is not, only this way.
        let taskbar_created = unsafe {
            let message = RegisterWindowMessageW(w!("TaskbarCreated"));
            let _ = ChangeWindowMessageFilterEx(window, message, MSGFLT_ALLOW, None);
            message
        };
        let behind = std::ptr::NonNull::from(Box::leak(Box::new(Behind {
            shelf: Shelf::new(TaskbarShell { window }, Arc::clone(wanted_icons)),
            taskbar_created,
        })));
        // SAFETY: the window is this thread's; the pointer is to what this value
        // keeps, and frees only after it has destroyed the window.
        unsafe { SetWindowLongPtrW(window, GWLP_USERDATA, behind.as_ptr() as isize) };
        Ok(Self { window, behind })
    }

    /// Hand out the thread's messages until the application is done with icons.
    fn listen(self, wanted_icons: &WantedIcons<Address>) -> Result<(), i32> {
        wanted_icons.listen(Address(self.window.0 as isize));
        // SAFETY: `behind` lives until this value drops, and is only ever read
        // through shared references, here and in the window's procedure.
        unsafe { self.behind.as_ref() }.follow();
        let mut message = MSG::default();
        loop {
            // SAFETY: `message` is a live local the call fills.
            match unsafe { GetMessageW(&raw mut message, None, 0, 0) }.0 {
                0 => return Ok(()),
                -1 => return Err(last_error()),
                _ => {
                    // SAFETY: the message `GetMessageW` filled.
                    let _ = unsafe { DispatchMessageW(&raw const message) };
                }
            }
        }
    }
}

impl Drop for IconsWindow {
    fn drop(&mut self) {
        // SAFETY: the window is this thread's. Its procedure finds nothing behind
        // it from here on.
        unsafe {
            SetWindowLongPtrW(self.window, GWLP_USERDATA, 0);
            let _ = DestroyWindow(self.window);
        }
        // SAFETY: made by `Box::leak` in `create` and freed only here, once the
        // window's procedure can no longer reach it.
        drop(unsafe { Box::from_raw(self.behind.as_ptr()) });
    }
}

impl Behind {
    fn follow(&self) {
        match self.shelf.follow() {
            Next::Listen => {}
            // SAFETY: ends this thread's own loop, from inside a menu's too.
            Next::End => unsafe { PostQuitMessage(0) },
        }
    }

    /// Hear a message; `None` leaves it to the system.
    fn hear(&self, message: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
        let shell = self.shelf.shell();
        match message {
            FROM_SHELL => match u32::from(low_word(lparam.0)) {
                WM_CONTEXTMENU => shell.post(MENU_ASKED, wparam, lparam),
                NIN_SELECT | NIN_KEYSELECT => shell.post(PRESSED, wparam, lparam),
                _ => {}
            },
            FOLLOW => self.follow(),
            AREA_BEGAN => self.shelf.area_began(),
            LOOK_CHANGED => self.shelf.look_changed(),
            PRESSED => {
                (self.shelf).pressed(icon_of(lparam), point_of(wparam), Instant::now());
            }
            MENU_ASKED => self.shelf.menu_asked(icon_of(lparam), point_of(wparam)),
            WM_TIMER => {
                // SAFETY: the timer of this thread's window `try_again_in` set.
                let _ = unsafe { KillTimer(Some(shell.window), wparam.0) };
                self.shelf.try_again();
            }
            // Another program asks each window of this one to close. Whether the icons
            // go is the application's to say.
            WM_CLOSE => {}
            // Not by its owner, which lets go of what is behind it first. The thread
            // ends, and each icon hears that it did.
            // SAFETY: ends this thread's own loop.
            WM_DESTROY => unsafe { PostQuitMessage(0) },
            // 0 where the system registered no message, which is `WM_NULL`.
            _ if message == self.taskbar_created && message != WM_NULL => {
                shell.post(AREA_BEGAN, WPARAM(0), LPARAM(0));
            }
            WM_SETTINGCHANGE | WM_DISPLAYCHANGE | WM_DPICHANGED | WM_SYSCOLORCHANGE => {
                shell.post(LOOK_CHANGED, WPARAM(0), LPARAM(0));
                return None;
            }
            _ => return None,
        }
        Some(LRESULT(0))
    }
}

/// The icons' window procedure. A panic in it is contained, and the message
/// answered 0.
unsafe extern "system" fn icons_procedure(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    os_entry(
        "the status icons' window",
        (window, message, wparam, lparam),
        AfterPanic::Answer(|_| LRESULT(0)),
        || {
            // SAFETY: the user data is null, or points to the `Behind` that the
            // window's owner keeps until it has set it null again, on this thread.
            let behind =
                unsafe { (GetWindowLongPtrW(window, GWLP_USERDATA) as *const Behind).as_ref() };
            behind
                .and_then(|behind| behind.hear(message, wparam, lparam))
                // SAFETY: every other message goes to the default procedure with the
                // arguments the system passed.
                .unwrap_or_else(|| unsafe { DefWindowProcW(window, message, wparam, lparam) })
        },
    )
}

/// The low word of what a message carries.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the low 16 bits are the value"
)]
fn low_word(value: isize) -> u16 {
    value as u16
}

fn icon_of(lparam: LPARAM) -> IconNumber {
    IconNumber::from_shell(low_word(lparam.0 >> 16))
}

/// The point of a press: two signed words, for a screen left of the first.
fn point_of(wparam: WPARAM) -> Point {
    let packed = wparam.0.cast_signed();
    let coordinate = |word: isize| i32::from(low_word(word).cast_signed());
    Point {
        x: coordinate(packed),
        y: coordinate(packed >> 16),
    }
}

fn size_u32<T>() -> u32 {
    u32::try_from(std::mem::size_of::<T>()).expect("BUG: a Win32 structure is under 4 GB")
}

/// The real shell, for the icons of `window`.
struct TaskbarShell {
    window: HWND,
}

impl TaskbarShell {
    fn post(&self, message: u32, wparam: WPARAM, lparam: LPARAM) {
        // SAFETY: a message without a pointer to this thread's window.
        if let Err(error) = unsafe { PostMessageW(Some(self.window), message, wparam, lparam) } {
            tracing::warn!(%error, message, "a message of the status icons was lost");
        }
    }

    /// What names `icon` to the shell.
    fn data(&self, icon: IconNumber) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW {
            cbSize: size_u32::<NOTIFYICONDATAW>(),
            hWnd: self.window,
            uID: u32::from(icon.get()),
            Anonymous: NOTIFYICONDATAW_0 {
                uVersion: NOTIFYICON_VERSION_4,
            },
            ..Default::default()
        }
    }

    fn drawn(&self, icon: IconNumber, image: &Icon, text: &str) -> NOTIFYICONDATAW {
        let mut data = self.data(icon);
        // Without `NIF_SHOWTIP` this version of the interface shows no text.
        data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
        data.uCallbackMessage = FROM_SHELL;
        data.hIcon = image.handle();
        data.szTip = shown_text(text);
        data
    }
}

fn notify(message: NOTIFY_ICON_MESSAGE, data: &NOTIFYICONDATAW) -> bool {
    // SAFETY: `data` states its own size and names a window and an icon that
    // outlive the call, which copies them.
    unsafe { Shell_NotifyIconW(message, data) }.as_bool()
}

impl Shell for TaskbarShell {
    type Image = Icon;

    fn look(&self) -> Look {
        // SAFETY: a literal class name; no window of it is an error.
        let taskbar = unsafe { FindWindowW(w!("Shell_TrayWnd"), None) }.unwrap_or(self.window);
        // SAFETY: plain values. A window that is gone has a scale of 0, for which
        // the size is 0.
        let side = unsafe { GetSystemMetricsForDpi(SM_CXSMICON, GetDpiForWindow(taskbar)) };
        Look {
            side: (u16::try_from(side).ok())
                .filter(|side| *side > 0)
                .unwrap_or(16),
            ink: ink(),
        }
    }

    fn image(&self, picture: &StatusPicture, look: Look) -> Result<Icon, i32> {
        let image = picture.icon().at_side(look.side);
        let ink = picture.is_stencil().then_some(look.ink);
        let (pixels, _) = image.rgba().as_chunks::<4>();
        let pixels: Vec<u32> = (pixels.iter())
            .map(|&[red, green, blue, alpha]| {
                let [red, green, blue] = ink.unwrap_or([red, green, blue]);
                u32::from_be_bytes([alpha, red, green, blue])
            })
            .collect();
        Icon::try_new(image.side(), &pixels)
    }

    fn add(&self, icon: IconNumber, image: &Icon, text: &str) -> bool {
        let data = self.drawn(icon, image, text);
        // A shell that is slow may have taken an icon it answered no to, and one
        // that only changed its scale keeps those it has.
        let is_there = notify(NIM_ADD, &data) || notify(NIM_MODIFY, &data);
        is_there && notify(NIM_SETVERSION, &data)
    }

    fn change(&self, icon: IconNumber, image: &Icon, text: &str) -> bool {
        notify(NIM_MODIFY, &self.drawn(icon, image, text))
    }

    fn remove(&self, icon: IconNumber) {
        // One the shell does not have is gone as well.
        let _ = notify(NIM_DELETE, &self.data(icon));
    }

    fn choose(
        &self,
        icon: IconNumber,
        at: Point,
        menu: &MenuPicture,
    ) -> Result<Option<MenuEntryId>, i32> {
        let popup = Popup::of(menu.entries())?;
        let identifier = NOTIFYICONIDENTIFIER {
            cbSize: size_u32::<NOTIFYICONIDENTIFIER>(),
            hWnd: self.window,
            uID: u32::from(icon.get()),
            ..Default::default()
        };
        // SAFETY: `identifier` states its size and names this thread's window. The
        // menu opens beside the icon rather than over it, where the shell knows
        // the place.
        let beside = unsafe { Shell_NotifyIconGetRect(&raw const identifier) }
            .ok()
            .map(|icon| TPMPARAMS {
                cbSize: size_u32::<TPMPARAMS>(),
                rcExclude: icon,
            });
        // SAFETY: a plain value.
        let align = if unsafe { GetSystemMetrics(SM_MENUDROPALIGNMENT) } == 0 {
            TPM_LEFTALIGN
        } else {
            TPM_RIGHTALIGN
        };
        let flags = align | TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON;
        self.come_forward();
        // SAFETY: the menu and the window are this thread's, and `beside` is a live
        // local. The call runs the thread's messages; `popup` is dropped after it.
        let (chosen, code) = unsafe {
            SetLastError(WIN32_ERROR(0));
            let chosen = TrackPopupMenuEx(
                popup.0,
                flags.0,
                at.x,
                at.y,
                self.window,
                beside.as_ref().map(std::ptr::from_ref),
            );
            (chosen.0, GetLastError())
        };
        // Windows closes the next menu at once unless a message follows this one.
        self.post(WM_NULL, WPARAM(0), LPARAM(0));
        let chosen = MenuEntryId::from_system(i64::from(chosen));
        if chosen.is_none() {
            tracing::debug!(code = code.0, "the menu of a status icon closed");
            // Closed by Escape: the keyboard goes back to the taskbar.
            // SAFETY: a plain value.
            if unsafe { GetForegroundWindow() } == self.window {
                let _ = notify(NIM_SETFOCUS, &self.data(icon));
            }
        }
        Ok(chosen)
    }

    fn close_menu(&self) {
        // SAFETY: closes this thread's menu; none open is an error of no matter.
        let _ = unsafe { EndMenu() };
    }

    fn come_forward(&self) {
        // SAFETY: this thread's window. The shell gives the process the right with
        // the press; without it nothing happens.
        let _ = unsafe { SetForegroundWindow(self.window) };
    }

    fn double_press(&self) -> Duration {
        // SAFETY: a plain value.
        Duration::from_millis(u64::from(unsafe { GetDoubleClickTime() }))
    }

    fn try_again_in(&self, wait: Duration) {
        let wait = u32::try_from(wait.as_millis()).unwrap_or(u32::MAX);
        // SAFETY: a timer of this thread's window, with no function.
        if unsafe { SetTimer(Some(self.window), 1, wait, None) } == 0 {
            tracing::warn!(code = last_error(), "a status icon is not tried again");
        }
    }
}

/// What stands out from the taskbar.
fn ink() -> [u8; 3] {
    let mut contrast = HIGHCONTRASTW {
        cbSize: size_u32::<HIGHCONTRASTW>(),
        ..Default::default()
    };
    // SAFETY: `contrast` states its size and is a live local the call fills.
    let is_known = unsafe {
        SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            contrast.cbSize,
            Some((&raw mut contrast).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    }
    .is_ok();
    if is_known && contrast.dwFlags.contains(HCF_HIGHCONTRASTON) {
        // SAFETY: a plain value, `0x00BBGGRR`.
        let [red, green, blue, _] = unsafe { GetSysColor(COLOR_WINDOWTEXT) }.to_le_bytes();
        return [red, green, blue];
    }
    // Before Windows 10 1903 there is no such value, and the taskbar is dark.
    let mut is_light = 0_u32;
    let mut size = size_u32::<u32>();
    // SAFETY: both strings are literals. `RRF_RT_REG_DWORD` admits only a value of
    // 4 bytes, which `size` says `is_light` holds; it keeps its own on a failure.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("SystemUsesLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut is_light).cast()),
            Some(&raw mut size),
        )
    };
    if status.is_ok() && is_light != 0 {
        [0; 3]
    } else {
        [0xFF; 3]
    }
}

/// A menu destroyed when dropped, with the menus in it.
struct Popup(HMENU);

impl Drop for Popup {
    fn drop(&mut self) {
        // SAFETY: a menu made here, which no other menu took over.
        let _ = unsafe { DestroyMenu(self.0) };
    }
}

impl Popup {
    /// The menu of `entries`.
    fn of(entries: &[PictureEntry]) -> Result<Self, i32> {
        // SAFETY: no argument; the menu is this value's.
        let popup = Self(unsafe { CreatePopupMenu() }.map_err(|error| os_code(error.code()))?);
        for (place, entry) in entries.iter().enumerate() {
            let mut item = MENUITEMINFOW {
                cbSize: size_u32::<MENUITEMINFOW>(),
                fMask: MIIM_FTYPE,
                ..Default::default()
            };
            let mut label = Vec::new();
            let mut inner = None;
            match &entry.kind {
                PictureKind::Separator => item.fType = MFT_SEPARATOR,
                PictureKind::Command {
                    label: says,
                    is_enabled,
                    mark,
                    is_default,
                    ..
                } => {
                    label = menu_text(says);
                    item.fMask |= MIIM_ID | MIIM_STATE | MIIM_STRING;
                    item.wID = entry.id.get().get();
                    (item.fType, item.fState) = drawn(*is_enabled, *mark, *is_default);
                }
                PictureKind::Submenu {
                    label: says,
                    entries,
                } => {
                    label = menu_text(says);
                    let submenu = Self::of(entries)?;
                    item.fMask |= MIIM_SUBMENU | MIIM_STRING;
                    item.fType = MFT_STRING;
                    item.hSubMenu = submenu.0;
                    inner = Some(submenu);
                }
            }
            if !label.is_empty() {
                item.dwTypeData = PWSTR(label.as_mut_ptr());
            }
            let place =
                u32::try_from(place).expect("BUG: a menu has at most `Menu::MAX_ENTRIES` entries");
            // SAFETY: `item` states its size and which of its fields count; the text
            // ends in a zero and is copied.
            unsafe { InsertMenuItemW(popup.0, place, true, &raw const item) }
                .map_err(|error| os_code(error.code()))?;
            #[expect(
                clippy::mem_forget,
                reason = "the menu it is in destroys it from here on"
            )]
            std::mem::forget(inner);
        }
        Ok(popup)
    }
}

/// The type and the state of a command.
fn drawn(
    is_enabled: bool,
    mark: Option<MenuMark>,
    is_default: bool,
) -> (MENU_ITEM_TYPE, MENU_ITEM_STATE) {
    let mut state = MENU_ITEM_STATE(0);
    if !is_enabled {
        state |= MFS_DISABLED;
    }
    if is_default {
        state |= MFS_DEFAULT;
    }
    let (MenuMark::Check(is_set) | MenuMark::Radio(is_set)) =
        mark.unwrap_or(MenuMark::Check(false));
    if is_set {
        state |= MFS_CHECKED;
    }
    let kind = if matches!(mark, Some(MenuMark::Radio(_))) {
        MFT_STRING | MFT_RADIOCHECK
    } else {
        MFT_STRING
    };
    (kind, state)
}

/// `label` as a menu takes it, ended by a zero: `&` would underline the letter
/// after it, and a tab begin the column of shortcuts.
fn menu_text(label: &str) -> Vec<u16> {
    let mut text = Vec::with_capacity(label.len() + 1);
    for unit in label.encode_utf16() {
        match unit {
            0x26 => text.extend([unit, unit]),
            0 | 0x09 => text.push(0x20),
            _ => text.push(unit),
        }
    }
    text.push(0);
    text
}

/// As much of `text` as the shell shows, ended by a zero, no character cut in two.
fn shown_text(text: &str) -> [u16; 128] {
    let mut shown = [0; 128];
    let mut used = 0;
    for character in text.chars().filter(|character| *character != '\0') {
        let end = used + character.len_utf16();
        if end >= shown.len() {
            break;
        }
        character.encode_utf16(&mut shown[used..end]);
        used = end;
    }
    shown
}

#[cfg(test)]
mod tests;
