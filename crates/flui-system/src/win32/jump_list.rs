//! The quick actions as the taskbar button's jump list, over
//! `ICustomDestinationList`: each task a shell link that starts the running
//! executable with the action's link as its one argument, which the host opens as
//! it does the link of a registered scheme.
//!
//! The list is written to the user's profile, so it is changed off the owner
//! thread, inside an apartment the thread enters once. An empty list deletes it.

use std::mem::DropGuard;
use std::path::Path;

use flui_platform::SystemFailure;
use windows::Win32::Storage::EnhancedStorage::PKEY_Title;
use windows::Win32::System::Com::StructuredStorage::{
    PROPVARIANT, PROPVARIANT_0, PROPVARIANT_0_0, PROPVARIANT_0_0_0, PropVariantClear,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::Variant::VT_LPWSTR;
use windows::Win32::UI::Shell::Common::{IObjectArray, IObjectCollection};
use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
use windows::Win32::UI::Shell::{
    DestinationList, EnumerableObjectCollection, ICustomDestinationList, IShellLinkW, SHStrDupW,
    ShellLink,
};
use windows::core::{HSTRING, Interface as _, PCWSTR, PWSTR};

use super::threads::Apartment;
use super::{os_code, wide};
use crate::quick_actions::lane::ActionList;
use crate::quick_actions::{QuickAction, QuickActionChange, QuickActionError};

/// `argument` as one argument of a command line, quoted so that
/// `CommandLineToArgvW` reads it back as given: an argument with no space,
/// tab or quote stands as it is; any other is quoted, each `"` escaped, and
/// the backslashes before a `"` (or the closing one) doubled.
pub(super) fn quote(argument: &str) -> String {
    if !argument.is_empty() && !argument.contains([' ', '\t', '\n', '\u{b}', '"']) {
        return argument.to_owned();
    }
    let mut quoted = String::with_capacity(argument.len() + 2);
    quoted.push('"');
    let mut backslashes = 0_usize;
    for character in argument.chars() {
        match character {
            '\\' => backslashes += 1,
            '"' => {
                quoted.extend(std::iter::repeat_n('\\', backslashes * 2 + 1));
                quoted.push('"');
                backslashes = 0;
            }
            _ => {
                quoted.extend(std::iter::repeat_n('\\', backslashes));
                quoted.push(character);
                backslashes = 0;
            }
        }
    }
    quoted.extend(std::iter::repeat_n('\\', backslashes * 2));
    quoted.push('"');
    quoted
}

/// The application's jump list, on the thread that changes it.
pub(crate) struct JumpList {
    _apartment: Apartment,
}

impl JumpList {
    /// The list, from this thread on.
    pub(crate) fn on_this_thread() -> Self {
        Self {
            _apartment: Apartment::enter(),
        }
    }
}

impl ActionList for JumpList {
    fn set(&self, actions: &[QuickAction]) -> QuickActionChange {
        let failed = |code| QuickActionError::Failed(SystemFailure::Os(code));
        let executable = std::env::current_exe()
            .map_err(|error| failed(error.raw_os_error().unwrap_or(i32::MAX)))?;
        write(&executable, actions).map_err(failed)
    }
}

fn code(error: &windows::core::Error) -> i32 {
    os_code(error.code())
}

/// Explicit RAII owner for a Win32 `PROPVARIANT` calling `PropVariantClear` on drop
/// rather than relying on `windows` crate auto-drop behaviour.
struct OwnedPropVariant(PROPVARIANT);

impl OwnedPropVariant {
    const fn as_ptr(&self) -> *const PROPVARIANT {
        &raw const self.0
    }
}

impl Drop for OwnedPropVariant {
    fn drop(&mut self) {
        // SAFETY: `self.0` is an initialized `PROPVARIANT` owned exclusively by `self`.
        let _ = unsafe { PropVariantClear(&raw mut self.0) };
    }
}

/// `title` as a property store's value: a `VT_LPWSTR` whose string the COM
/// allocator owns, released explicitly by [`OwnedPropVariant`]'s `Drop`.
fn title_value(title: &str) -> windows::core::Result<OwnedPropVariant> {
    let title = wide(title);
    // SAFETY: `title` is a NUL-terminated buffer that outlives the call,
    // which copies it into a block of the COM allocator.
    let owned: PWSTR = unsafe { SHStrDupW(PCWSTR(title.as_ptr())) }?;
    Ok(OwnedPropVariant(PROPVARIANT {
        Anonymous: PROPVARIANT_0 {
            Anonymous: core::mem::ManuallyDrop::new(PROPVARIANT_0_0 {
                vt: VT_LPWSTR,
                Anonymous: PROPVARIANT_0_0_0 { pwszVal: owned },
                ..Default::default()
            }),
        },
    }))
}

/// A shell link that starts `executable` with the link of `action`.
fn shell_link(executable: &Path, action: &QuickAction) -> windows::core::Result<IShellLinkW> {
    // SAFETY: created and used on this apartment thread only; each string
    // is a NUL-terminated buffer or `HSTRING` that outlives its call, and
    // the title's value and its key outlive `SetValue`, which copies the
    // value.
    unsafe {
        let shell_link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        let path = wide(executable);
        shell_link.SetPath(PCWSTR(path.as_ptr()))?;
        shell_link.SetArguments(&HSTRING::from(quote(&action.link)))?;
        if let Some(detail) = &action.detail {
            shell_link.SetDescription(&HSTRING::from(detail.as_str()))?;
        }
        let store = shell_link.cast::<IPropertyStore>()?;
        let value = title_value(&action.title)?;
        let key = PKEY_Title;
        store.SetValue(&raw const key, value.as_ptr())?;
        store.Commit()?;
        Ok(shell_link)
    }
}

/// A destination-list session: opened by `begin`, closed by `commit` or
/// `abort`.
trait ListSession {
    /// The tasks a session adds.
    type Tasks;
    fn begin(&self) -> Result<(), i32>;
    fn add_user_tasks(&self, tasks: &Self::Tasks) -> Result<(), i32>;
    fn commit(&self) -> Result<(), i32>;
    fn abort(&self);
}

/// Write `tasks` in one session of `session`. A session `begin` opened and
/// no `commit` closed is abandoned with `abort` on every exit, a panic
/// included; the abort's own failure is not reported, the first failure is.
fn write_session<S: ListSession>(session: &S, tasks: &S::Tasks) -> Result<(), i32> {
    session.begin()?;
    let open = DropGuard::new(session, S::abort);
    session.add_user_tasks(tasks)?;
    session.commit()?;
    DropGuard::dismiss(open);
    Ok(())
}

impl ListSession for ICustomDestinationList {
    type Tasks = IObjectArray;

    fn begin(&self) -> Result<(), i32> {
        let mut slots = 0_u32;
        // SAFETY: called on the apartment thread that created the list;
        // `slots` outlives the call.
        let _removed: IObjectArray =
            unsafe { self.BeginList(&raw mut slots) }.map_err(|error| code(&error))?;
        Ok(())
    }

    fn add_user_tasks(&self, tasks: &IObjectArray) -> Result<(), i32> {
        // SAFETY: called on the apartment thread that created the list.
        unsafe { self.AddUserTasks(tasks) }.map_err(|error| code(&error))
    }

    fn commit(&self) -> Result<(), i32> {
        // SAFETY: called on the apartment thread that created the list.
        unsafe { self.CommitList() }.map_err(|error| code(&error))
    }

    fn abort(&self) {
        // SAFETY: called on the apartment thread that created the list.
        let _ = unsafe { self.AbortList() };
    }
}

/// Replace the tasks of the jump list with `actions`, each starting `executable`;
/// none deletes the list.
fn write(executable: &Path, actions: &[QuickAction]) -> Result<(), i32> {
    // SAFETY: the list and collection are created and used on this
    // apartment thread only; every call is a checked method of them.
    let (list, tasks) = unsafe {
        let list: ICustomDestinationList =
            CoCreateInstance(&DestinationList, None, CLSCTX_INPROC_SERVER)
                .map_err(|error| code(&error))?;
        if actions.is_empty() {
            return list
                .DeleteList(PCWSTR::null())
                .map_err(|error| code(&error));
        }
        // The tasks are built before the session opens.
        let collection: IObjectCollection =
            CoCreateInstance(&EnumerableObjectCollection, None, CLSCTX_INPROC_SERVER)
                .map_err(|error| code(&error))?;
        for action in actions {
            let shell_link = shell_link(executable, action).map_err(|error| code(&error))?;
            collection
                .AddObject(&shell_link)
                .map_err(|error| code(&error))?;
        }
        let tasks = collection
            .cast::<IObjectArray>()
            .map_err(|error| code(&error))?;
        (list, tasks)
    };
    write_session(&list, &tasks)
}

#[cfg(test)]
mod tests {
    use super::quote;
    use crate::quick_actions::QuickAction;

    #[test]
    fn an_argument_is_quoted_as_the_command_line_splitter_reads_it_back() {
        let cases = [
            ("plain", "plain"),
            ("--open=a.txt", "--open=a.txt"),
            ("", "\"\""),
            ("two words", "\"two words\""),
            ("say \"hi\"", "\"say \\\"hi\\\"\""),
            // Backslashes are plain unless a quote follows them.
            (r"C:\dir\", r"C:\dir\"),
            (r"C:\a b\", r#""C:\a b\\""#),
            (r#"back\"slash"#, r#""back\\\"slash""#),
            (r"no\quote", r"no\quote"),
        ];
        for (argument, quoted) in cases {
            assert_eq!(quote(argument), quoted, "{argument:?}");
        }
    }

    /// The shell's own link object, made on this thread and never written to
    /// the profile: it starts the program with the action's link, and the title
    /// is read back from its property store after the value it was set from is
    /// gone.
    #[test]
    fn a_shell_link_opens_the_link_under_the_title() {
        use windows::Win32::Storage::EnhancedStorage::PKEY_Title;
        use windows::Win32::System::Variant::VT_LPWSTR;
        use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
        use windows::core::Interface as _;

        let _apartment = crate::win32::threads::Apartment::enter();
        let titles = ["New note", "Заметка 📝"];
        for title in titles {
            let action = QuickAction::new(title, "notes:///note/two words").detail("Start a note");
            let shell_link = super::shell_link(std::path::Path::new(r"C:\flui\notes.exe"), &action)
                .expect("the shell makes a link");
            let mut arguments = [0_u16; 64];
            // SAFETY: called on the thread that made the link, inside the
            // apartment entered above; the call writes within `arguments`.
            unsafe { shell_link.GetArguments(&mut arguments) }.expect("the link has arguments");
            let length = arguments.iter().position(|unit| *unit == 0);
            assert_eq!(
                String::from_utf16_lossy(&arguments[..length.expect("the text ends")]),
                "\"notes:///note/two words\""
            );
            let store = shell_link
                .cast::<IPropertyStore>()
                .expect("a shell link is a property store");
            let key = PKEY_Title;
            // SAFETY: the store is used on the thread that made it, inside
            // the apartment entered above, and the key outlives the call.
            let value = unsafe { store.GetValue(&raw const key) }.expect("the link has a title");
            assert_eq!(value.vt(), VT_LPWSTR, "{title:?}");
            // SAFETY: a `VT_LPWSTR` value holds a NUL-terminated string the
            // value owns until it is dropped, after this read.
            let read = unsafe { value.Anonymous.Anonymous.Anonymous.pwszVal.to_string() }
                .expect("the title is UTF-16");
            assert_eq!(read, title);
        }
    }

    /// The value a title is set from holds a string of its own: it reads the title
    /// after the string it was made from is dropped, and its copy reads it
    /// after the value itself is dropped.
    #[test]
    fn a_title_value_and_its_copy_each_hold_a_string_of_their_own() {
        use windows::Win32::System::Variant::VT_LPWSTR;

        let read = |value: &super::PROPVARIANT| {
            // SAFETY: a `VT_LPWSTR` value holds a NUL-terminated string it
            // owns for as long as it lives.
            unsafe { value.Anonymous.Anonymous.Anonymous.pwszVal.to_string() }
                .expect("the title is UTF-16")
        };
        let source = String::from("New note");
        let value = super::title_value(&source).expect("the allocator has room");
        drop(source);
        assert_eq!(value.0.vt(), VT_LPWSTR);
        assert_eq!(read(&value.0), "New note");
        let copy = super::OwnedPropVariant(value.0.clone());
        drop(value);
        assert_eq!(read(&copy.0), "New note");
    }

    /// A session that fails or panics at the steps it names and sends each
    /// step it was asked for.
    struct SessionSteps {
        fail: Option<&'static str>,
        panic_at: Option<&'static str>,
        steps: std::sync::mpsc::Sender<&'static str>,
    }

    impl SessionSteps {
        fn step(&self, name: &'static str) -> Result<(), i32> {
            self.steps.send(name).expect("the test keeps the receiver");
            assert_ne!(self.panic_at, Some(name), "the session panics at {name}");
            if self.fail == Some(name) {
                Err(7)
            } else {
                Ok(())
            }
        }
    }

    impl super::ListSession for SessionSteps {
        type Tasks = ();

        fn begin(&self) -> Result<(), i32> {
            self.step("begin")
        }

        fn add_user_tasks(&self, (): &()) -> Result<(), i32> {
            self.step("add")
        }

        fn commit(&self) -> Result<(), i32> {
            self.step("commit")
        }

        fn abort(&self) {
            self.steps
                .send("abort")
                .expect("the test keeps the receiver");
        }
    }

    #[test]
    fn a_session_that_is_not_committed_is_aborted() {
        type Case = (
            Option<&'static str>,
            Option<&'static str>,
            Option<Result<(), i32>>,
            &'static [&'static str],
        );
        // (fails at, panics at, answer or `None` for a panic, steps)
        let cases: [Case; 6] = [
            (None, None, Some(Ok(())), &["begin", "add", "commit"]),
            (Some("begin"), None, Some(Err(7)), &["begin"]),
            (Some("add"), None, Some(Err(7)), &["begin", "add", "abort"]),
            (
                Some("commit"),
                None,
                Some(Err(7)),
                &["begin", "add", "commit", "abort"],
            ),
            (None, Some("add"), None, &["begin", "add", "abort"]),
            (
                None,
                Some("commit"),
                None,
                &["begin", "add", "commit", "abort"],
            ),
        ];
        for (fail, panic_at, answer, steps) in cases {
            let (sent, received) = std::sync::mpsc::channel::<&'static str>();
            let session = SessionSteps {
                fail,
                panic_at,
                steps: sent,
            };
            // A thread of its own holds a panic of the session to its join.
            let written = std::thread::spawn(move || super::write_session(&session, &())).join();
            assert_eq!(written.ok(), answer, "{fail:?} {panic_at:?}");
            assert_eq!(
                received.try_iter().collect::<Vec<&str>>(),
                steps,
                "{fail:?} {panic_at:?}"
            );
        }
    }
}
