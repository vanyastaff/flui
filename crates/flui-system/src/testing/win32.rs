//! The Windows providers' test kit: an owner whose turns the test runs,
//! windows a provider can be acquired in, a message pump for a stand-in
//! modal loop, and the stand-ins of the OS seams (the shell, the hot keys,
//! the taskbar), each answering as the test sets it.

use flui_foundation::sync::CrossThreadMutex;
use std::cell::{Cell, RefCell};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use windows::Win32::UI::Input::KeyboardAndMouse::HOT_KEY_MODIFIERS;
use windows::Win32::UI::Shell::TBPFLAG;

use crate::win32::Owner;
use crate::win32::launcher::{HeldFile, ShellSystem, TrashOutcome};
use crate::win32::shortcuts::HotkeySystem;
use crate::win32::taskbar::{TaskbarButtons, TaskbarSystem};

use flui_platform::capability::{WindowCloser, WindowRef};
use flui_platform::{SurfaceTarget, SwapChainStatistics};
use raw_window_handle::{
    DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, WindowHandle,
};

pub(crate) use super::owner::TestOwner;
pub(crate) use super::window::window;

/// A window whose handle names the Win32 window `hwnd`, which a fake
/// system never reaches: what a provider owns its calls with.
pub(crate) fn win32_window(hwnd: isize) -> (WindowRef, WindowCloser) {
    super::window::open(Arc::new(Named(
        std::num::NonZeroIsize::new(hwnd).expect("the test names a window"),
    )))
}

/// A window known only by its handle's value.
struct Named(std::num::NonZeroIsize);

impl HasWindowHandle for Named {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        let raw = raw_window_handle::RawWindowHandle::Win32(
            raw_window_handle::Win32WindowHandle::new(self.0),
        );
        // SAFETY: the handle carries a value no code under test hands to
        // the system: the fakes it reaches only compare it.
        Ok(unsafe { WindowHandle::borrow_raw(raw) })
    }
}

impl HasDisplayHandle for Named {
    fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
        Err(HandleError::Unavailable)
    }
}

impl SurfaceTarget for Named {
    fn pre_present_notify(
        &self,
        _: Option<flui_sdk::foundation::FrameStamp>,
        _: SwapChainStatistics,
    ) {
    }

    fn keep_past_close(&self) {}
}

/// Dispatch this thread's waiting messages, as a modal loop does between
/// its waits.
pub(crate) fn pump() {
    use windows::Win32::UI::WindowsAndMessaging::{DispatchMessageW, MSG, PM_REMOVE, PeekMessageW};
    let mut message = MSG::default();
    // SAFETY: `message` is a live out-parameter; only this thread's own
    // messages are dispatched.
    while unsafe { PeekMessageW(&raw mut message, None, 0, 0, PM_REMOVE) }.as_bool() {
        // SAFETY: as above.
        unsafe { DispatchMessageW(&raw const message) };
    }
}

/// A shell whose file system holds one file under the name it resolves to,
/// and which records what it was asked to execute.
pub(crate) struct FakeShell {
    pub(crate) final_path: PathBuf,
    pub(crate) directory: bool,
    pub(crate) dangerous: bool,
    pub(crate) hold_error: Option<i32>,
    pub(crate) executed: CrossThreadMutex<Vec<String>>,
    /// The paths it was asked to reveal or trash.
    pub(crate) paths: CrossThreadMutex<Vec<PathBuf>>,
    pub(crate) trash_outcome: Result<TrashOutcome, i32>,
}

impl FakeShell {
    /// A shell holding a document whose final name is `final_path`.
    pub(crate) fn holding(final_path: &str) -> Self {
        Self {
            final_path: PathBuf::from(final_path),
            directory: false,
            dangerous: false,
            hold_error: None,
            executed: CrossThreadMutex::new(Vec::new()),
            paths: CrossThreadMutex::default(),
            trash_outcome: Ok(TrashOutcome::Done),
        }
    }

    /// What it was asked to execute.
    pub(crate) fn executed(&self) -> Vec<String> {
        self.executed.lock().clone()
    }
}

impl ShellSystem for FakeShell {
    fn hold(&self, _: &Path) -> Result<HeldFile, i32> {
        if let Some(code) = self.hold_error {
            return Err(code);
        }
        Ok(HeldFile {
            final_path: self.final_path.clone(),
            directory: self.directory,
            _handle: Box::new(()),
        })
    }

    fn is_dangerous(&self, _: &Path) -> bool {
        self.dangerous
    }

    fn execute(&self, target: &OsStr, _: Option<Owner>) -> Result<(), i32> {
        self.executed
            .lock()
            .push(target.to_string_lossy().into_owned());
        Ok(())
    }

    fn reveal(&self, path: &Path) -> Result<(), i32> {
        self.paths.lock().push(path.to_path_buf());
        Ok(())
    }

    fn trash(&self, path: &Path, _: Option<Owner>) -> Result<TrashOutcome, i32> {
        self.paths.lock().push(path.to_path_buf());
        self.trash_outcome
    }
}

/// The hot keys a [`FakeHotkeys`] holds.
pub(crate) type Held = Rc<RefCell<Vec<(i32, HOT_KEY_MODIFIERS, u32)>>>;

/// A hot key system that records what it holds and refuses what it was
/// told to.
#[derive(Default)]
pub(crate) struct FakeHotkeys {
    pub(crate) held: Held,
    pub(crate) refuse: Option<i32>,
}

impl HotkeySystem for FakeHotkeys {
    fn register(&self, id: i32, modifiers: HOT_KEY_MODIFIERS, virtual_key: u32) -> Result<(), i32> {
        if let Some(code) = self.refuse {
            return Err(code);
        }
        self.held.borrow_mut().push((id, modifiers, virtual_key));
        Ok(())
    }

    fn unregister(&self, id: i32) {
        self.held.borrow_mut().retain(|(held, _, _)| *held != id);
    }
}

/// One call a [`FakeTaskbar`] took.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum TaskbarCall {
    Progress(TBPFLAG, Option<u64>),
    Badge(Option<u64>),
    Watch,
    Unwatch,
}

/// A taskbar that records each call and refuses a change while its button
/// is not made (`E_FAIL`, as the taskbar answers).
pub(crate) struct FakeTaskbar {
    pub(crate) calls: Rc<RefCell<Vec<TaskbarCall>>>,
    pub(crate) made: Rc<Cell<bool>>,
}

impl FakeTaskbar {
    fn answer(&self) -> Result<(), i32> {
        if self.made.get() {
            Ok(())
        } else {
            Err(windows::Win32::Foundation::E_FAIL.0)
        }
    }
}

impl TaskbarSystem for FakeTaskbar {
    fn progress(&self, _: Owner, state: TBPFLAG, value: Option<u64>) -> Result<(), i32> {
        self.calls
            .borrow_mut()
            .push(TaskbarCall::Progress(state, value));
        self.answer()
    }

    fn badge(&self, _: Owner, count: Option<u64>) -> Result<(), i32> {
        self.calls.borrow_mut().push(TaskbarCall::Badge(count));
        self.answer()
    }

    fn watch(&self, _: Owner, _: &Rc<TaskbarButtons>) -> Result<(), i32> {
        self.calls.borrow_mut().push(TaskbarCall::Watch);
        Ok(())
    }

    fn unwatch(&self, _: Owner) {
        self.calls.borrow_mut().push(TaskbarCall::Unwatch);
    }
}
