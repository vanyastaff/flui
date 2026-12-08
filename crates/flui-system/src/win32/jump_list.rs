//! The jump list over `ICustomDestinationList`: each task a shell link to
//! the running executable with the task's arguments, quoted as the
//! executable's start-up code splits a command line
//! (`CommandLineToArgvW`), titled through `PKEY_Title`.
//!
//! The list is written to the user's profile, so each change runs on its
//! own apartment thread ([`ShellThreads`]). An empty list deletes it.

use std::mem::DropGuard;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use flui_platform::capability::Resolver;
use flui_platform::{SystemFailure, Unsupported, UnsupportedReason};
use windows::Win32::Storage::EnhancedStorage::PKEY_Title;
use windows::Win32::System::Com::StructuredStorage::{
    PROPVARIANT, PROPVARIANT_0, PROPVARIANT_0_0, PROPVARIANT_0_0_0,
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

use super::{ShellThreads, os_code, wide};
use crate::jump_list::{
    JumpListBackend, JumpListCapability, JumpListError, JumpListResult, JumpListTask,
};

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

/// A task as the shell link is made from it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct TaskLink {
    pub(super) title: String,
    pub(super) arguments: String,
    pub(super) description: Option<String>,
}

/// The links of `tasks`.
pub(super) fn links(tasks: &[JumpListTask]) -> Vec<TaskLink> {
    tasks
        .iter()
        .map(|task| TaskLink {
            title: task.title.clone(),
            arguments: task
                .arguments
                .iter()
                .map(|argument| quote(argument))
                .collect::<Vec<String>>()
                .join(" "),
            description: task.description.clone(),
        })
        .collect::<Vec<TaskLink>>()
}

/// The jump list as the provider reaches it, on a change's thread.
pub(super) trait JumpListSystem: Send + Sync + 'static {
    /// Replace the tasks with links to `executable`; none deletes the list.
    fn commit(&self, executable: &Path, links: &[TaskLink]) -> Result<(), i32>;
}

/// [`JumpListBackend`] over `ICustomDestinationList`.
pub(crate) struct WindowsJumpList {
    system: Arc<dyn JumpListSystem>,
    threads: Rc<ShellThreads>,
}

impl WindowsJumpList {
    pub(crate) fn new(threads: Rc<ShellThreads>) -> Self {
        Self::over(Arc::new(DestinationLists), threads)
    }

    pub(super) fn over(system: Arc<dyn JumpListSystem>, threads: Rc<ShellThreads>) -> Self {
        Self { system, threads }
    }
}

/// Write `links` through `system` for the running executable.
fn commit(system: &dyn JumpListSystem, links: &[TaskLink]) -> JumpListResult {
    let executable: PathBuf = std::env::current_exe().map_err(|error| {
        JumpListError::Failed(SystemFailure::Os(error.raw_os_error().unwrap_or(i32::MAX)))
    })?;
    system
        .commit(&executable, links)
        .map_err(|code| JumpListError::Failed(SystemFailure::Os(code)))
}

impl JumpListBackend for WindowsJumpList {
    fn set_tasks(&self, tasks: Vec<JumpListTask>, answer: Resolver<JumpListResult>) {
        let links = links(&tasks);
        let system = Arc::clone(&self.system);
        self.threads.answer(
            "flui-jump-list",
            answer,
            || {
                Err(JumpListError::Unsupported(Unsupported::of::<
                    JumpListCapability,
                >(
                    UnsupportedReason::Unavailable
                )))
            },
            move || commit(&*system, &links),
        );
    }
}

/// The real destination list.
struct DestinationLists;

fn code(error: &windows::core::Error) -> i32 {
    os_code(error.code())
}

/// `title` as a property store's value: a `VT_LPWSTR` whose string the COM
/// allocator owns, so the value's own `Drop` (`PropVariantClear`, which frees
/// a `VT_LPWSTR` with `CoTaskMemFree`) releases what it holds.
fn title_value(title: &str) -> windows::core::Result<PROPVARIANT> {
    let title = wide(title);
    // SAFETY: `title` is a NUL-terminated buffer that outlives the call,
    // which copies it into a block of the COM allocator.
    let owned: PWSTR = unsafe { SHStrDupW(PCWSTR(title.as_ptr())) }?;
    Ok(PROPVARIANT {
        Anonymous: PROPVARIANT_0 {
            Anonymous: core::mem::ManuallyDrop::new(PROPVARIANT_0_0 {
                vt: VT_LPWSTR,
                Anonymous: PROPVARIANT_0_0_0 { pwszVal: owned },
                ..Default::default()
            }),
        },
    })
}

/// A shell link to `executable` for `link`.
fn shell_link(executable: &Path, link: &TaskLink) -> windows::core::Result<IShellLinkW> {
    // SAFETY: created and used on this apartment thread only; each string
    // is a NUL-terminated buffer or `HSTRING` that outlives its call, and
    // the title's value and its key outlive `SetValue`, which copies the
    // value.
    unsafe {
        let shell_link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        let path = wide(executable);
        shell_link.SetPath(PCWSTR(path.as_ptr()))?;
        shell_link.SetArguments(&HSTRING::from(link.arguments.as_str()))?;
        if let Some(description) = &link.description {
            shell_link.SetDescription(&HSTRING::from(description.as_str()))?;
        }
        let store = shell_link.cast::<IPropertyStore>()?;
        let value = title_value(&link.title)?;
        let key = PKEY_Title;
        store.SetValue(&raw const key, &raw const value)?;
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

impl JumpListSystem for DestinationLists {
    fn commit(&self, executable: &Path, links: &[TaskLink]) -> Result<(), i32> {
        // SAFETY: the list and collection are created and used on this
        // apartment thread only; every call is a checked method of them.
        let (list, tasks) = unsafe {
            let list: ICustomDestinationList =
                CoCreateInstance(&DestinationList, None, CLSCTX_INPROC_SERVER)
                    .map_err(|error| code(&error))?;
            if links.is_empty() {
                return list
                    .DeleteList(PCWSTR::null())
                    .map_err(|error| code(&error));
            }
            // The tasks are built before the session opens.
            let collection: IObjectCollection =
                CoCreateInstance(&EnumerableObjectCollection, None, CLSCTX_INPROC_SERVER)
                    .map_err(|error| code(&error))?;
            for link in links {
                let shell_link = shell_link(executable, link).map_err(|error| code(&error))?;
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
}

#[cfg(test)]
mod tests {
    use super::{TaskLink, links, quote};
    use crate::jump_list::JumpListTask;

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

    #[test]
    fn a_task_becomes_a_link_with_its_quoted_arguments() {
        let task = JumpListTask::new("New note")
            .argument("--new")
            .argument("my notes")
            .description("Start a note");
        assert_eq!(
            links(&[task]),
            [TaskLink {
                title: "New note".to_owned(),
                arguments: "--new \"my notes\"".to_owned(),
                description: Some("Start a note".to_owned()),
            }]
        );
    }

    /// The shell's own link object, made on this thread and never written to
    /// the profile: the title it was given is read back from its property
    /// store after the value it was set from is gone.
    #[test]
    fn a_shell_link_holds_the_title_of_its_task() {
        use windows::Win32::Storage::EnhancedStorage::PKEY_Title;
        use windows::Win32::System::Variant::VT_LPWSTR;
        use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
        use windows::core::Interface as _;

        let _apartment = crate::win32::threads::Apartment::enter();
        let titles = ["New note", "Заметка 📝"];
        for title in titles {
            let link = TaskLink {
                title: title.to_owned(),
                arguments: "--new".to_owned(),
                description: Some("Start a note".to_owned()),
            };
            let shell_link = super::shell_link(std::path::Path::new(r"C:\flui\notes.exe"), &link)
                .expect("the shell makes a link");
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
        assert_eq!(value.vt(), VT_LPWSTR);
        assert_eq!(read(&value), "New note");
        let copy = value.clone();
        drop(value);
        assert_eq!(read(&copy), "New note");
    }

    /// A destination list that keeps the links it was committed, and fails
    /// a commit with the code it was given.
    #[derive(Default)]
    struct KeptLists {
        committed: flui_foundation::sync::CrossThreadMutex<Vec<Vec<TaskLink>>>,
        fail: Option<i32>,
    }

    impl super::JumpListSystem for KeptLists {
        fn commit(&self, _: &std::path::Path, links: &[TaskLink]) -> Result<(), i32> {
            if let Some(code) = self.fail {
                return Err(code);
            }
            self.committed.lock().push(links.to_vec());
            Ok(())
        }
    }

    #[test]
    fn a_task_list_is_committed_on_a_shell_thread_and_a_failure_is_the_systems() {
        use std::cell::RefCell;
        use std::rc::Rc;
        use std::sync::Arc;

        use flui_platform::SystemFailure;
        use flui_platform::capability::Abandoned;

        use crate::jump_list::{JumpList, JumpListError, JumpListResult};
        use crate::testing::win32::TestOwner;
        use crate::win32::ShellThreads;

        let owner = TestOwner::new();
        let ctx = owner.ctx(None);
        let set = |jump_list: &JumpList, tasks: Vec<JumpListTask>| {
            let landed: Rc<RefCell<Option<Result<JumpListResult, Abandoned>>>> = Rc::default();
            let into = Rc::clone(&landed);
            jump_list
                .set_tasks(tasks)
                .on_complete(move |outcome| *into.borrow_mut() = Some(outcome));
            owner.turn_until(|| landed.borrow().is_some());
            landed
                .borrow_mut()
                .take()
                .expect("landed")
                .expect("not abandoned")
        };

        let kept = Arc::new(KeptLists::default());
        let jump_list = JumpList::new(
            super::WindowsJumpList::over(
                Arc::clone(&kept) as Arc<dyn super::JumpListSystem>,
                Rc::new(ShellThreads::default()),
            ),
            &ctx,
        );
        assert_eq!(
            set(&jump_list, vec![JumpListTask::new("New").argument("a b")]),
            Ok(())
        );
        assert_eq!(set(&jump_list, Vec::new()), Ok(()));
        assert_eq!(
            *kept.committed.lock(),
            [
                vec![TaskLink {
                    title: "New".to_owned(),
                    arguments: "\"a b\"".to_owned(),
                    description: None,
                }],
                Vec::new(),
            ],
            "an empty list deletes the tasks"
        );

        let failing = JumpList::new(
            super::WindowsJumpList::over(
                Arc::new(KeptLists {
                    fail: Some(5),
                    ..KeptLists::default()
                }),
                Rc::new(ShellThreads::default()),
            ),
            &ctx,
        );
        assert_eq!(
            set(&failing, vec![JumpListTask::new("New")]),
            Err(JumpListError::Failed(SystemFailure::Os(5)))
        );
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
