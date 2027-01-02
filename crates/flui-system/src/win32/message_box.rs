//! The message box over `TaskDialogIndirect` (Common Controls v6) with
//! automatic fallback to `MessageBoxW`, on its own apartment thread and owned
//! by the acquiring widget's window ([`super::modal`]).
//!
//! `TaskDialogIndirect` is resolved dynamically from `comctl32.dll` so
//! binaries without a Common Controls v6 manifest still start cleanly and fall
//! back to `MessageBoxW`. When ComCtl32 v6 is active, custom button labels and
//! separate main-instruction / content lines are shown natively; when it is
//! absent, unlabelled requests fall back to `MessageBoxW` and labelled
//! requests are refused with `NotYetOnThisHost` before anything is shown.
//! Dismissing ends the dialog with `EndDialog` from its own thread; the answer
//! is then dropped. The box is owned by a window, which is what makes it modal
//! to it: a window whose handle names no Win32 window answers `NoWindow`, and
//! nothing is shown.

use std::rc::Rc;
use std::sync::Arc;

use flui_platform::capability::{Resolver, WindowRef};
use flui_platform::{SystemFailure, Unsupported, UnsupportedReason};
use windows::Win32::Foundation::{FreeLibrary, HMODULE, HWND, LPARAM};
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Controls::{
    TASKDIALOG_BUTTON, TASKDIALOG_COMMON_BUTTON_FLAGS, TASKDIALOGCONFIG, TASKDIALOGCONFIG_0,
    TD_ERROR_ICON, TD_INFORMATION_ICON, TD_WARNING_ICON, TDCBF_CANCEL_BUTTON, TDCBF_NO_BUTTON,
    TDCBF_OK_BUTTON, TDCBF_YES_BUTTON, TDF_ALLOW_DIALOG_CANCELLATION,
    TDF_POSITION_RELATIVE_TO_WINDOW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EndDialog, EnumThreadWindows, GetClassNameW, IDCANCEL, IDNO, IDOK, IDYES, MB_DEFBUTTON1,
    MB_DEFBUTTON2, MB_DEFBUTTON3, MB_ICONERROR, MB_ICONINFORMATION, MB_ICONWARNING, MB_OK,
    MB_OKCANCEL, MB_SETFOREGROUND, MB_YESNO, MB_YESNOCANCEL, MESSAGEBOX_RESULT, MESSAGEBOX_STYLE,
    MessageBoxW,
};
use windows::core::{BOOL, HRESULT, PCSTR, PCWSTR, w};

use super::modal::{Dismisser, ModalWindows, show_answering};
use super::{Owner, os_code, wide};
use crate::dialog::{
    DialogError, DialogHold, MessageAnswer, MessageBoxBackend, MessageBoxCapability,
    MessageBoxRequest, MessageBoxResult, MessageButtons, MessageLevel,
};
use flui_foundation::panic::{AfterPanic, os_entry};

/// Resolved `TaskDialogIndirect` specification built from a [`MessageBoxRequest`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct TaskDialogSpec {
    pub(super) title: String,
    pub(super) main_instruction: String,
    pub(super) content: Option<String>,
    pub(super) level: MessageLevel,
    pub(super) custom_buttons: Vec<(i32, String)>,
    pub(super) common_buttons: TASKDIALOG_COMMON_BUTTON_FLAGS,
    pub(super) default_button_id: i32,
    pub(super) allow_cancel: bool,
}

impl TaskDialogSpec {
    /// Build a `TaskDialogIndirect` specification from `request`.
    pub(super) fn from_request(request: &MessageBoxRequest) -> Self {
        let answers = request.buttons.answers();
        let last_labelled = answers
            .iter()
            .rposition(|&answer| request.label(answer).is_some());
        let mut custom_buttons = Vec::new();
        let mut common_buttons = TASKDIALOG_COMMON_BUTTON_FLAGS(0);
        for (index, &answer) in answers.iter().enumerate() {
            if let Some(label) = request.label(answer) {
                custom_buttons.push((answer_id(answer), label.to_owned()));
            } else if last_labelled.is_some_and(|last| index < last) {
                // `TaskDialogIndirect` always places `pButtons` before `dwCommonButtons`;
                // keep an unlabelled button preceding a labelled one in `pButtons` so order
                // matches `MessageButtons::answers()`.
                custom_buttons.push((answer_id(answer), default_label(answer).to_owned()));
            } else {
                common_buttons |= common_button_flag(answer);
            }
        }
        Self {
            title: caption(request).to_owned(),
            main_instruction: request.message.clone(),
            content: request.detail.clone(),
            level: request.level,
            custom_buttons,
            common_buttons,
            default_button_id: answer_id(request.default_answer()),
            allow_cancel: request.buttons.admits(MessageAnswer::Cancel),
        }
    }
}

const fn answer_id(answer: MessageAnswer) -> i32 {
    match answer {
        MessageAnswer::Ok => IDOK.0,
        MessageAnswer::Cancel => IDCANCEL.0,
        MessageAnswer::Yes => IDYES.0,
        MessageAnswer::No => IDNO.0,
    }
}

const fn common_button_flag(answer: MessageAnswer) -> TASKDIALOG_COMMON_BUTTON_FLAGS {
    match answer {
        MessageAnswer::Ok => TDCBF_OK_BUTTON,
        MessageAnswer::Cancel => TDCBF_CANCEL_BUTTON,
        MessageAnswer::Yes => TDCBF_YES_BUTTON,
        MessageAnswer::No => TDCBF_NO_BUTTON,
    }
}

const fn default_label(answer: MessageAnswer) -> &'static str {
    match answer {
        MessageAnswer::Ok => "OK",
        MessageAnswer::Cancel => "Cancel",
        MessageAnswer::Yes => "Yes",
        MessageAnswer::No => "No",
    }
}

/// The message box as the provider reaches it, on the box's thread: show
/// `text` under `caption` with `style` (or a `TaskDialogIndirect` when
/// ComCtl32 v6 is active), owned by `owner`, installing its close on
/// `dismisser`, and return the button chosen, or the OS error code.
pub(super) trait MessageBoxSystem: Send + Sync + 'static {
    fn show(
        &self,
        owner: Owner,
        text: &str,
        caption: &str,
        style: MESSAGEBOX_STYLE,
        dismisser: &Dismisser,
    ) -> Result<MESSAGEBOX_RESULT, i32>;

    /// Whether `TaskDialogIndirect` (Common Controls v6) is available.
    fn supports_task_dialog(&self) -> bool {
        false
    }

    /// Show a `TaskDialogIndirect` described by `spec`.
    fn show_task_dialog(
        &self,
        _owner: Owner,
        _spec: &TaskDialogSpec,
        _dismisser: &Dismisser,
    ) -> Result<MESSAGEBOX_RESULT, i32> {
        Err(0)
    }
}

/// The style a request asks for: its buttons, its icon and its default
/// button, which `MessageBoxW` names by its place among the buttons, the
/// order [`MessageButtons::answers`] lists them in.
pub(super) fn style(request: &MessageBoxRequest) -> MESSAGEBOX_STYLE {
    let buttons = match request.buttons {
        MessageButtons::OkCancel => MB_OKCANCEL,
        MessageButtons::YesNo => MB_YESNO,
        MessageButtons::YesNoCancel => MB_YESNOCANCEL,
        MessageButtons::Ok => MB_OK,
    };
    let icon = match request.level {
        MessageLevel::Warning => MB_ICONWARNING,
        MessageLevel::Error => MB_ICONERROR,
        MessageLevel::Info => MB_ICONINFORMATION,
    };
    let default = request.default_answer();
    let place = request
        .buttons
        .answers()
        .iter()
        .position(|answer| *answer == default);
    let default_button = match place {
        Some(1) => MB_DEFBUTTON2,
        Some(2) => MB_DEFBUTTON3,
        // The first button, and a default the seam would have refused.
        Some(_) | None => MB_DEFBUTTON1,
    };
    buttons | icon | default_button | MB_SETFOREGROUND
}

/// The box's one text: the message, and the detail below it after an empty
/// line.
pub(super) fn text(request: &MessageBoxRequest) -> String {
    match &request.detail {
        Some(detail) => format!("{}\n\n{detail}", request.message),
        None => request.message.clone(),
    }
}

/// The box's caption: the title, or none. Never a null caption, which
/// `MessageBoxW` reads as "Error" whatever the request's level.
pub(super) fn caption(request: &MessageBoxRequest) -> &str {
    request.title.as_deref().unwrap_or_default()
}

/// What the button `chosen` answers; a value the box cannot return is
/// outside its contract.
pub(super) fn answer(chosen: MESSAGEBOX_RESULT) -> MessageBoxResult {
    match chosen {
        IDOK => Ok(MessageAnswer::Ok),
        IDCANCEL => Ok(MessageAnswer::Cancel),
        IDYES => Ok(MessageAnswer::Yes),
        IDNO => Ok(MessageAnswer::No),
        _ => Err(DialogError::Failed(SystemFailure::MalformedAnswer)),
    }
}

/// [`MessageBoxBackend`] over `MessageBoxW`.
pub(crate) struct WindowsMessageBoxes {
    system: Arc<dyn MessageBoxSystem>,
    windows: Rc<ModalWindows>,
}

impl WindowsMessageBoxes {
    pub(crate) fn new(windows: Rc<ModalWindows>) -> Self {
        Self::over(Arc::new(Win32MessageBox), windows)
    }

    pub(super) fn over(system: Arc<dyn MessageBoxSystem>, windows: Rc<ModalWindows>) -> Self {
        Self { system, windows }
    }
}

impl MessageBoxBackend for WindowsMessageBoxes {
    fn show(
        &self,
        window: &WindowRef,
        request: MessageBoxRequest,
        answer_to: Resolver<MessageBoxResult>,
    ) -> DialogHold {
        let refusal =
            |reason| DialogError::Unsupported(Unsupported::of::<MessageBoxCapability>(reason));
        let use_task_dialog = self.system.supports_task_dialog();
        if !use_task_dialog && request.is_labelled() {
            // `MessageBoxW` would show other words than the request's. The
            // owner retiring first leaves nothing waiting.
            let _ = answer_to.resolve(Err(refusal(UnsupportedReason::NotYetOnThisHost)));
            return DialogHold::new(());
        }
        let Some(owner) = Owner::of(window) else {
            // A box with no owner would be modal to nothing.
            let _ = answer_to.resolve(Err(refusal(UnsupportedReason::NoWindow)));
            return DialogHold::new(());
        };
        let system = Arc::clone(&self.system);
        if use_task_dialog {
            let spec = TaskDialogSpec::from_request(&request);
            return show_answering::<MessageBoxCapability, _, _>(
                &self.windows,
                window.id(),
                answer_to,
                move |dismisser| system.show_task_dialog(owner, &spec, dismisser),
                |chosen| {
                    chosen
                        .map_err(|code| DialogError::Failed(SystemFailure::Os(code)))
                        .and_then(answer)
                },
            );
        }
        let style = style(&request);
        show_answering::<MessageBoxCapability, _, _>(
            &self.windows,
            window.id(),
            answer_to,
            move |dismisser| {
                system.show(owner, &text(&request), caption(&request), style, dismisser)
            },
            |chosen| {
                chosen
                    .map_err(|code| DialogError::Failed(SystemFailure::Os(code)))
                    .and_then(answer)
            },
        )
    }
}

type RawFn = unsafe extern "system" fn() -> isize;
type TaskDialogIndirectFn =
    unsafe extern "system" fn(*const TASKDIALOGCONFIG, *mut i32, *mut i32, *mut BOOL) -> HRESULT;

struct LoadedComCtl32 {
    module: HMODULE,
    task_dialog_indirect: TaskDialogIndirectFn,
}

impl LoadedComCtl32 {
    /// Load `comctl32.dll` from `System32` (honoring the process's Side-by-Side
    /// activation context for Common Controls v6 without searching CWD or the
    /// application directory) and resolve `TaskDialogIndirect`.
    fn try_load() -> Option<Self> {
        // SAFETY: `w!("comctl32.dll")` is a static NUL-terminated UTF-16 literal.
        // `LOAD_LIBRARY_SEARCH_SYSTEM32` prevents DLL planting from CWD/app-dir while still
        // honoring an active WinSxS v6 manifest; v5.82 lacks `TaskDialogIndirect` and returns
        // `None` from `GetProcAddress`.
        unsafe {
            let module = LoadLibraryExW(w!("comctl32.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32)
                .ok()
                .filter(|handle| !handle.is_invalid())?;
            let Some(raw) =
                GetProcAddress(module, PCSTR(c"TaskDialogIndirect".as_ptr().cast::<u8>()))
            else {
                let _ = FreeLibrary(module);
                return None;
            };
            const {
                assert!(size_of::<TaskDialogIndirectFn>() == size_of::<RawFn>());
            }
            let task_dialog_indirect =
                std::mem::transmute_copy::<RawFn, TaskDialogIndirectFn>(&raw);
            Some(Self {
                module,
                task_dialog_indirect,
            })
        }
    }
}

impl Drop for LoadedComCtl32 {
    fn drop(&mut self) {
        // SAFETY: `self.module` was returned by `LoadLibraryW` in `try_load` and is freed once all
        // calls through `task_dialog_indirect` have returned.
        let _ = unsafe { FreeLibrary(self.module) };
    }
}

/// The real `TaskDialogIndirect` (when ComCtl32 v6 is active) with `MessageBoxW` fallback.
struct Win32MessageBox;

impl MessageBoxSystem for Win32MessageBox {
    fn supports_task_dialog(&self) -> bool {
        LoadedComCtl32::try_load().is_some()
    }

    fn show_task_dialog(
        &self,
        owner: Owner,
        spec: &TaskDialogSpec,
        dismisser: &Dismisser,
    ) -> Result<MESSAGEBOX_RESULT, i32> {
        let Some(comctl) = LoadedComCtl32::try_load() else {
            return Err(os_code(windows::Win32::Foundation::E_NOTIMPL));
        };
        dismisser.on_dismiss(|| {
            // SAFETY: called on the dialog's own thread from the dismissal
            // window's procedure, while `TaskDialogIndirect` runs its modal
            // loop; the enumeration visits this thread's windows only.
            let _ = unsafe { EnumThreadWindows(GetCurrentThreadId(), Some(end_box), LPARAM(0)) };
        });
        let title = wide(&spec.title);
        let main_instruction = wide(&spec.main_instruction);
        let content = spec.content.as_deref().map(wide);
        let button_texts: Vec<Vec<u16>> = spec
            .custom_buttons
            .iter()
            .map(|(_, label)| wide(label))
            .collect();
        let buttons: Vec<TASKDIALOG_BUTTON> = spec
            .custom_buttons
            .iter()
            .zip(&button_texts)
            .map(|((id, _), label)| TASKDIALOG_BUTTON {
                nButtonID: *id,
                pszButtonText: PCWSTR(label.as_ptr()),
            })
            .collect();
        let icon = match spec.level {
            MessageLevel::Info => TD_INFORMATION_ICON,
            MessageLevel::Warning => TD_WARNING_ICON,
            MessageLevel::Error => TD_ERROR_ICON,
        };
        let mut flags = TDF_POSITION_RELATIVE_TO_WINDOW;
        if spec.allow_cancel {
            flags |= TDF_ALLOW_DIALOG_CANCELLATION;
        }
        let config = TASKDIALOGCONFIG {
            cbSize: u32::try_from(size_of::<TASKDIALOGCONFIG>())
                .expect("BUG: TASKDIALOGCONFIG size fits in u32"),
            hwndParent: owner.hwnd(),
            dwFlags: flags,
            dwCommonButtons: spec.common_buttons,
            pszWindowTitle: PCWSTR(title.as_ptr()),
            Anonymous1: TASKDIALOGCONFIG_0 { pszMainIcon: icon },
            pszMainInstruction: PCWSTR(main_instruction.as_ptr()),
            pszContent: content
                .as_ref()
                .map_or(PCWSTR::null(), |buf| PCWSTR(buf.as_ptr())),
            cButtons: u32::try_from(buttons.len()).unwrap_or(0),
            pButtons: if buttons.is_empty() {
                std::ptr::null()
            } else {
                buttons.as_ptr()
            },
            nDefaultButton: spec.default_button_id,
            ..Default::default()
        };
        let mut chosen = 0_i32;
        // SAFETY: all wide buffers and `buttons` outlive `TaskDialogIndirect`, `config.cbSize`
        // matches `TASKDIALOGCONFIG`, and `comctl` keeps `comctl32.dll` loaded for the call.
        let hr = unsafe {
            (comctl.task_dialog_indirect)(
                &raw const config,
                &raw mut chosen,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        if hr.is_ok() {
            Ok(MESSAGEBOX_RESULT(chosen))
        } else {
            Err(os_code(hr))
        }
    }

    fn show(
        &self,
        owner: Owner,
        text: &str,
        caption: &str,
        style: MESSAGEBOX_STYLE,
        dismisser: &Dismisser,
    ) -> Result<MESSAGEBOX_RESULT, i32> {
        dismisser.on_dismiss(|| {
            // SAFETY: called on the box's own thread from the dismissal
            // window's procedure, while `MessageBoxW` runs its modal loop;
            // the enumeration visits this thread's windows only.
            let _ = unsafe { EnumThreadWindows(GetCurrentThreadId(), Some(end_box), LPARAM(0)) };
        });
        let text = wide(text);
        let caption = wide(caption);
        // SAFETY: `text` and `caption` are NUL-terminated buffers that
        // outlive the call; `owner` is a window of another thread, which a
        // message box may be owned by.
        let chosen = unsafe {
            MessageBoxW(
                Some(owner.hwnd()),
                PCWSTR(text.as_ptr()),
                PCWSTR(caption.as_ptr()),
                style,
            )
        };
        if chosen.0 == 0 {
            Err(super::os_code(windows::core::Error::from_thread().code()))
        } else {
            Ok(chosen)
        }
    }
}

/// Ends the message box among this thread's windows: the dialog class
/// `#32770`, which is what `MessageBoxW` makes. A panic in it is contained
/// and ends the enumeration.
unsafe extern "system" fn end_box(window: HWND, lparam: LPARAM) -> BOOL {
    os_entry(
        "the message box's dismissal",
        (window, lparam),
        AfterPanic::Answer(|_| BOOL(0)),
        || end_box_window(window),
    )
}

fn end_box_window(window: HWND) -> BOOL {
    let mut class = [0_u16; 16];
    // SAFETY: `class` is a live buffer of the length the call is given.
    let length = unsafe { GetClassNameW(window, &mut class) };
    let length = usize::try_from(length).unwrap_or(0);
    if class.get(..length) == Some("#32770".encode_utf16().collect::<Vec<u16>>().as_slice()) {
        // SAFETY: `window` is a dialog of this thread, the message box; it
        // ends with `IDCANCEL`, which the dismissed box's answer drops.
        let _ = unsafe { EndDialog(window, IDCANCEL.0 as isize) };
        return BOOL(0);
    }
    BOOL(1)
}

#[cfg(test)]
mod tests {
    use flui_foundation::sync::CrossThreadMutex;
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::sync::Arc;

    use flui_platform::capability::{AbandonedReason, WindowRef};
    use flui_platform::{SystemFailure, Unsupported, UnsupportedReason};
    use windows::Win32::UI::WindowsAndMessaging::{
        IDABORT, IDCANCEL, IDNO, IDOK, IDYES, MB_DEFBUTTON1, MB_DEFBUTTON2, MB_DEFBUTTON3,
        MB_ICONERROR, MB_ICONINFORMATION, MB_ICONWARNING, MB_OK, MB_OKCANCEL, MB_SETFOREGROUND,
        MB_YESNO, MB_YESNOCANCEL, MESSAGEBOX_RESULT, MESSAGEBOX_STYLE,
    };

    use super::{MessageBoxSystem, TaskDialogSpec, WindowsMessageBoxes, answer, style};
    use crate::dialog::{
        DialogError, MessageAnswer, MessageBoxCapability, MessageBoxRequest, MessageBoxResult,
        MessageBoxes, MessageButtons, MessageLevel,
    };
    use crate::testing::win32::{TestOwner, win32_window, window};
    use crate::win32::Owner;
    use crate::win32::modal::Dismisser;

    #[test]
    fn a_request_becomes_its_buttons_and_icon_and_a_button_its_answer() {
        let cases = [
            (
                MessageButtons::Ok,
                MessageLevel::Info,
                MB_OK | MB_ICONINFORMATION,
            ),
            (
                MessageButtons::OkCancel,
                MessageLevel::Warning,
                MB_OKCANCEL | MB_ICONWARNING,
            ),
            (
                MessageButtons::YesNo,
                MessageLevel::Error,
                MB_YESNO | MB_ICONERROR,
            ),
            (
                MessageButtons::YesNoCancel,
                MessageLevel::Info,
                MB_YESNOCANCEL | MB_ICONINFORMATION,
            ),
        ];
        for (buttons, level, expected) in cases {
            let request = MessageBoxRequest::new("Saved")
                .buttons(buttons)
                .level(level);
            assert_eq!(
                style(&request),
                expected | MB_SETFOREGROUND,
                "{buttons:?} {level:?}"
            );
        }
        assert_eq!(answer(IDOK), Ok(MessageAnswer::Ok));
        assert_eq!(answer(IDCANCEL), Ok(MessageAnswer::Cancel));
        assert_eq!(answer(IDYES), Ok(MessageAnswer::Yes));
        assert_eq!(answer(IDNO), Ok(MessageAnswer::No));
        assert_eq!(
            answer(IDABORT),
            Err(DialogError::Failed(SystemFailure::MalformedAnswer)),
            "a button the request did not offer"
        );
    }

    #[test]
    fn the_default_button_is_named_by_its_place_among_the_buttons() {
        let cases = [
            (MessageButtons::Ok, None, MB_DEFBUTTON1),
            (MessageButtons::OkCancel, None, MB_DEFBUTTON1),
            (
                MessageButtons::OkCancel,
                Some(MessageAnswer::Ok),
                MB_DEFBUTTON1,
            ),
            (
                MessageButtons::OkCancel,
                Some(MessageAnswer::Cancel),
                MB_DEFBUTTON2,
            ),
            (
                MessageButtons::YesNo,
                Some(MessageAnswer::No),
                MB_DEFBUTTON2,
            ),
            (
                MessageButtons::YesNoCancel,
                Some(MessageAnswer::Yes),
                MB_DEFBUTTON1,
            ),
            (
                MessageButtons::YesNoCancel,
                Some(MessageAnswer::No),
                MB_DEFBUTTON2,
            ),
            (
                MessageButtons::YesNoCancel,
                Some(MessageAnswer::Cancel),
                MB_DEFBUTTON3,
            ),
        ];
        // The bits `MessageBoxW` reads the default button from.
        let default_bits = MB_DEFBUTTON2 | MB_DEFBUTTON3;
        for (buttons, default, expected) in cases {
            let mut request = MessageBoxRequest::new("Delete the note?").buttons(buttons);
            request.default_button = default;
            assert_eq!(
                style(&request) & default_bits,
                expected,
                "{buttons:?} defaulting to {default:?}"
            );
        }
    }

    /// What a box was shown with.
    #[derive(Clone, Debug, PartialEq, Eq)]
    struct BoxArguments {
        owner: Owner,
        text: String,
        caption: String,
        style: MESSAGEBOX_STYLE,
    }

    /// A message box the user answers at once with the button it was given,
    /// recording what it was shown with.
    struct AnsweringBox {
        button: MESSAGEBOX_RESULT,
        box_arguments: CrossThreadMutex<Vec<BoxArguments>>,
    }

    impl AnsweringBox {
        fn answering(button: MESSAGEBOX_RESULT) -> Arc<Self> {
            Arc::new(Self {
                button,
                box_arguments: CrossThreadMutex::new(Vec::new()),
            })
        }

        fn box_arguments(&self) -> Vec<BoxArguments> {
            self.box_arguments.lock().clone()
        }
    }

    impl MessageBoxSystem for AnsweringBox {
        fn show(
            &self,
            owner: Owner,
            text: &str,
            caption: &str,
            style: MESSAGEBOX_STYLE,
            _: &Dismisser,
        ) -> Result<MESSAGEBOX_RESULT, i32> {
            self.box_arguments.lock().push(BoxArguments {
                owner,
                text: text.to_owned(),
                caption: caption.to_owned(),
                style,
            });
            Ok(self.button)
        }
    }

    /// The value of the Win32 window the tests' boxes are owned by, which no
    /// stand-in hands to the system.
    const OWNER: isize = 0x0F1E;

    /// Show `request` in `window` over `system` and turn the owner until it
    /// answers.
    fn ask(
        owner: &TestOwner,
        system: &Arc<AnsweringBox>,
        window: WindowRef,
        request: MessageBoxRequest,
    ) -> MessageBoxResult {
        let system: Arc<dyn MessageBoxSystem> = Arc::<AnsweringBox>::clone(system);
        let boxes = MessageBoxes::try_new(
            WindowsMessageBoxes::over(system, Rc::default()),
            &owner.ctx(Some(window)),
        )
        .expect("a window");
        let landed: Rc<RefCell<Option<Result<MessageBoxResult, AbandonedReason>>>> = Rc::default();
        let into = Rc::clone(&landed);
        boxes
            .show(request)
            .on_complete(move |outcome| *into.borrow_mut() = Some(outcome));
        owner.turn_until(|| landed.borrow().is_some());
        landed
            .borrow_mut()
            .take()
            .expect("landed")
            .expect("not abandoned")
    }

    #[test]
    fn a_box_answers_from_its_thread_and_a_button_it_did_not_offer_is_refused() {
        let owner = TestOwner::new();
        let asked = |button, buttons| {
            let (window, _closer) = win32_window(OWNER);
            ask(
                &owner,
                &AnsweringBox::answering(button),
                window,
                MessageBoxRequest::new("Delete?").buttons(buttons),
            )
        };
        assert_eq!(asked(IDYES, MessageButtons::YesNo), Ok(MessageAnswer::Yes));
        assert_eq!(
            asked(IDCANCEL, MessageButtons::YesNo),
            Err(DialogError::Failed(SystemFailure::MalformedAnswer)),
            "a yes-or-no box has no cancel"
        );
    }

    #[test]
    fn a_box_shows_its_title_or_none_its_detail_below_its_message_and_its_default_button() {
        let owner = TestOwner::new();
        let system = AnsweringBox::answering(IDNO);
        let (window, _closer) = win32_window(OWNER);
        let untitled = MessageBoxRequest::new("Delete the note?")
            .detail("It cannot be brought back.")
            .level(MessageLevel::Warning)
            .buttons(MessageButtons::YesNo)
            .default_button(MessageAnswer::No);
        assert_eq!(
            ask(&owner, &system, window, untitled),
            Ok(MessageAnswer::No)
        );
        let (window, _closer) = win32_window(OWNER);
        let titled = MessageBoxRequest::new("Saved").title("Notes");
        assert_eq!(
            ask(&owner, &system, window, titled),
            Err(DialogError::Failed(SystemFailure::MalformedAnswer)),
            "the stand-in answers No, which an OK box does not offer"
        );

        let owned_by = Owner(std::num::NonZeroIsize::new(OWNER).expect("not zero"));
        assert_eq!(
            system.box_arguments(),
            [
                BoxArguments {
                    owner: owned_by,
                    text: "Delete the note?\n\nIt cannot be brought back.".to_owned(),
                    // Not a null caption, which the system shows as "Error".
                    caption: String::new(),
                    style: MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2 | MB_SETFOREGROUND,
                },
                BoxArguments {
                    owner: owned_by,
                    text: "Saved".to_owned(),
                    caption: "Notes".to_owned(),
                    style: MB_OK | MB_ICONINFORMATION | MB_SETFOREGROUND,
                },
            ]
        );
    }

    #[test]
    fn a_window_that_is_no_win32_window_is_refused_and_shows_no_box() {
        let owner = TestOwner::new();
        let system = AnsweringBox::answering(IDOK);
        let (window, _closer) = window();
        assert_eq!(
            ask(&owner, &system, window, MessageBoxRequest::new("Saved")),
            Err(DialogError::Unsupported(Unsupported::of::<
                MessageBoxCapability,
            >(
                UnsupportedReason::NoWindow
            ))),
            "a box is modal to a window"
        );
        assert_eq!(
            system.box_arguments(),
            [],
            "no box was shown without an owner"
        );
    }

    #[test]
    fn a_box_whose_request_labels_a_button_is_refused_and_shows_nothing() {
        let owner = TestOwner::new();
        let system = AnsweringBox::answering(IDYES);
        let (window, _closer) = win32_window(OWNER);
        let labelled = MessageBoxRequest::new("Delete the note?")
            .buttons(MessageButtons::YesNo)
            .button_label(MessageAnswer::Yes, "Delete");
        assert_eq!(
            ask(&owner, &system, window, labelled),
            Err(DialogError::Unsupported(Unsupported::of::<
                MessageBoxCapability,
            >(
                UnsupportedReason::NotYetOnThisHost
            ))),
            "MessageBoxW cannot show the label the request gives"
        );
        assert_eq!(
            system.box_arguments(),
            [],
            "no box was shown with other words"
        );
    }

    struct AnsweringTaskDialog {
        button: MESSAGEBOX_RESULT,
        shown: CrossThreadMutex<Vec<(Owner, TaskDialogSpec)>>,
    }

    impl AnsweringTaskDialog {
        fn answering(button: MESSAGEBOX_RESULT) -> Arc<Self> {
            Arc::new(Self {
                button,
                shown: CrossThreadMutex::new(Vec::new()),
            })
        }

        fn shown(&self) -> Vec<(Owner, TaskDialogSpec)> {
            self.shown.lock().clone()
        }
    }

    impl MessageBoxSystem for AnsweringTaskDialog {
        fn show(
            &self,
            _: Owner,
            _: &str,
            _: &str,
            _: MESSAGEBOX_STYLE,
            _: &Dismisser,
        ) -> Result<MESSAGEBOX_RESULT, i32> {
            panic!("MessageBoxW fallback must not be called when TaskDialogIndirect is available");
        }

        fn supports_task_dialog(&self) -> bool {
            true
        }

        fn show_task_dialog(
            &self,
            owner: Owner,
            spec: &TaskDialogSpec,
            _: &Dismisser,
        ) -> Result<MESSAGEBOX_RESULT, i32> {
            self.shown.lock().push((owner, spec.clone()));
            Ok(self.button)
        }
    }

    #[test]
    fn task_dialog_shows_custom_button_labels_and_separate_detail_preserving_button_order() {
        use windows::Win32::UI::Controls::{
            TASKDIALOG_COMMON_BUTTON_FLAGS, TDCBF_NO_BUTTON, TDCBF_OK_BUTTON,
        };

        let owner = TestOwner::new();
        let system = AnsweringTaskDialog::answering(IDYES);
        let (window, _closer) = win32_window(OWNER);
        let request = MessageBoxRequest::new("Delete the note?")
            .title("Notes")
            .detail("It cannot be brought back.")
            .level(MessageLevel::Warning)
            .buttons(MessageButtons::YesNo)
            .default_button(MessageAnswer::No)
            .button_label(MessageAnswer::Yes, "Delete");

        let boxes = MessageBoxes::try_new(
            WindowsMessageBoxes::over(
                Arc::clone(&system) as Arc<dyn MessageBoxSystem>,
                Rc::default(),
            ),
            &owner.ctx(Some(window)),
        )
        .expect("a window");
        let landed: Rc<RefCell<Option<Result<MessageBoxResult, AbandonedReason>>>> = Rc::default();
        let into = Rc::clone(&landed);
        boxes
            .show(request)
            .on_complete(move |outcome| *into.borrow_mut() = Some(outcome));
        owner.turn_until(|| landed.borrow().is_some());
        assert_eq!(
            landed.borrow_mut().take().unwrap().unwrap(),
            Ok(MessageAnswer::Yes)
        );

        let shown = system.shown();
        assert_eq!(shown.len(), 1);
        let (_, spec) = &shown[0];
        assert_eq!(spec.title, "Notes");
        assert_eq!(spec.main_instruction, "Delete the note?");
        assert_eq!(spec.content.as_deref(), Some("It cannot be brought back."));
        assert_eq!(spec.level, MessageLevel::Warning);
        assert_eq!(spec.custom_buttons, vec![(IDYES.0, "Delete".to_owned())]);
        assert_eq!(spec.common_buttons, TDCBF_NO_BUTTON);
        assert_eq!(spec.default_button_id, IDNO.0);
        assert!(!spec.allow_cancel);

        // When only a later button (Cancel) is labelled, preceding unlabelled buttons move into
        // `custom_buttons` so `TaskDialogIndirect` preserves `Ok` before `Cancel`.
        let trailing_label = MessageBoxRequest::new("Save changes?")
            .buttons(MessageButtons::OkCancel)
            .button_label(MessageAnswer::Cancel, "Keep editing");
        let trailing_spec = TaskDialogSpec::from_request(&trailing_label);
        assert_eq!(
            trailing_spec.custom_buttons,
            vec![
                (IDOK.0, "OK".to_owned()),
                (IDCANCEL.0, "Keep editing".to_owned()),
            ]
        );
        assert_eq!(
            trailing_spec.common_buttons,
            TASKDIALOG_COMMON_BUTTON_FLAGS(0)
        );
        assert!(trailing_spec.allow_cancel);

        // Unlabelled requests keep all buttons in `common_buttons` for OS localization.
        let unlabelled = TaskDialogSpec::from_request(&MessageBoxRequest::new("Saved"));
        assert_eq!(unlabelled.custom_buttons, []);
        assert_eq!(unlabelled.common_buttons, TDCBF_OK_BUTTON);
        assert!(!unlabelled.allow_cancel);
    }
}
