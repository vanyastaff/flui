//! What every page of a UI runtime shares: Edge's environment and the hidden window pages rest in.

use std::cell::{OnceCell, RefCell};
use std::rc::Rc;

use webview2_com::CreateCoreWebView2EnvironmentCompletedHandler;
use webview2_com::Microsoft::Web::WebView2::Win32::{
    CreateCoreWebView2EnvironmentWithOptions, ICoreWebView2Environment10,
};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{FOLDERID_LocalAppData, KF_FLAG_DEFAULT, SHGetKnownFolderPath};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
};
use windows::core::{Error, HSTRING, Interface as _, PCWSTR, Result, w};

use super::entry::handler;

/// Where the pages of applications without an identifier are, which keep nothing there.
pub(super) const UNNAMED: &str = "dev.flui.unnamed";

/// Who waits for the environment.
pub(super) type Asked = Box<dyn FnOnce(Result<ICoreWebView2Environment10>)>;

/// Made with the first page, and let go with the UI runtime and its last page.
#[derive(Default)]
pub(super) struct Runtime {
    environment: RefCell<Environment>,
    parking: OnceCell<Parking>,
}

#[derive(Default)]
enum Environment {
    #[default]
    None,
    Asked(Vec<Asked>),
    There(ICoreWebView2Environment10),
}

impl Runtime {
    /// Hands `asked` the environment, whose pages keep their cookies in `folder`: now, or once Edge
    /// has made it. Every page of a UI runtime has the same.
    pub(super) fn environment(self: &Rc<Self>, folder: &Result<HSTRING>, asked: Asked) {
        let (there, is_first) = match &mut *self.environment.borrow_mut() {
            Environment::There(environment) => (Some(environment.clone()), false),
            Environment::Asked(_) => (None, false),
            none @ Environment::None => {
                *none = Environment::Asked(Vec::new());
                (None, true)
            }
        };
        match there {
            Some(environment) => asked(Ok(environment)),
            None => self.enqueue_waiter(asked),
        }
        if is_first {
            self.ask(folder);
        }
    }

    fn enqueue_waiter(&self, asked: Asked) {
        if let Environment::Asked(waiting) = &mut *self.environment.borrow_mut() {
            waiting.push(asked);
        }
    }

    fn ask(self: &Rc<Self>, folder: &Result<HSTRING>) {
        let this = Rc::downgrade(self);
        let made = handler!(
            CreateCoreWebView2EnvironmentCompletedHandler,
            |asked, environment| {
                if let Some(this) = this.upgrade() {
                    this.answer_waiters(
                        asked.and_then(|()| environment.ok_or_else(Error::empty)?.cast()),
                    );
                }
                Ok(())
            }
        );
        let asked = folder.clone().and_then(|folder| {
            // SAFETY: the path lives through the call, and the handler owns what it holds.
            unsafe {
                CreateCoreWebView2EnvironmentWithOptions(PCWSTR::null(), &folder, None, &made)
            }
        });
        if let Err(error) = asked {
            self.answer_waiters(Err(error));
        }
    }

    /// Whoever waits is told.
    fn answer_waiters(&self, made: Result<ICoreWebView2Environment10>) {
        let now = match &made {
            Ok(environment) => Environment::There(environment.clone()),
            Err(_) => Environment::None,
        };
        let before = self.environment.replace(now);
        if let Environment::Asked(waiting) = before {
            for asked in waiting {
                asked(made.clone());
            }
        }
    }

    /// Edge's own process ended, and its environment with it: the next page asks for another.
    pub(super) fn on_process_ended(&self) {
        let ended = {
            let mut environment = self.environment.borrow_mut();
            let is_there = matches!(*environment, Environment::There(_));
            is_there.then(|| std::mem::take(&mut *environment))
        };
        drop(ended);
    }

    /// The window that is never seen, for the pages no window of the application's shows.
    pub(super) fn parking(&self) -> Result<HWND> {
        if let Some(parking) = self.parking.get() {
            return Ok(parking.0);
        }
        let made = Parking::new()?;
        Ok(self.parking.get_or_init(|| made).0)
    }
}

/// The folder of the cookies and caches of the application `app`, which Edge makes.
pub(super) fn folder(app: &str) -> Result<HSTRING> {
    // SAFETY: the id outlives the call; the string it returns is the caller's to free with
    // `CoTaskMemFree`, which happens once, after it was copied.
    let local = unsafe {
        let path = SHGetKnownFolderPath(&FOLDERID_LocalAppData, KF_FLAG_DEFAULT, None)?;
        let owned = HSTRING::from_wide(path.as_wide());
        CoTaskMemFree(Some(path.as_ptr().cast_const().cast()));
        owned
    };
    let folder = std::path::PathBuf::from(local.to_os_string());
    Ok(HSTRING::from(folder.join(app).join("web-page").as_os_str()))
}

struct Parking(HWND);

impl Parking {
    fn new() -> Result<Self> {
        // SAFETY: a window of a class of the system's, on this thread, which takes no pointer of
        // ours.
        let window = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                w!("STATIC"),
                PCWSTR::null(),
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                None,
                None,
            )?
        };
        Ok(Self(window))
    }
}

impl Drop for Parking {
    fn drop(&mut self) {
        // SAFETY: the window of this thread that `new` made, destroyed once. Each page holds the
        // runtime, so none is in it.
        let _ = unsafe { DestroyWindow(self.0) };
    }
}
