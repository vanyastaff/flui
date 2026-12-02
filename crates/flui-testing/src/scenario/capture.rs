//! Where a tester writes the capture of a step (ADR-0406 §2): with `FLUI_TEST_CAPTURE` naming a
//! root, `<root>/<package>/<binary>/<test>/<tester>/<step>/`.
//!
//! - `<package>` is the package whose test runs, as cargo names it to the run
//!   (`CARGO_PKG_NAME`), so two packages' test binaries of one name write apart;
//! - `<binary>` is the running test binary's name without the hash cargo appends;
//! - `<test>` is the running test's name, the name of the thread the test harness runs it on,
//!   with `::` replaced by `.`; the process's main thread, which a doctest or a
//!   `harness = false` target runs on, names no test;
//! - `<tester>` counts the testers the test mounted, from 1, and the first of them empties
//!   `<root>/<package>/<binary>/<test>/` when it is mounted, so that directory holds one run of
//!   the test; when it cannot, every tester of the test is refused with its reason;
//! - `<step>` is the step of the tester's journal.
//!
//! Each of the names is taken only when it is one plain component of a path, so the directory a
//! first tester empties is always under the root. The panicking form of a verb writes its step's
//! capture before it raises, contained, so a write that panics is an outcome and the verb's
//! failure is still the one raised; a `try_` form's error writes none, since the test may expect
//! it. With `FLUI_TEST_CAPTURE_EVERY` set as well, to anything but an empty value, a step that
//! returns writes its capture too: the run of a commit that passes, which a failing run's step is
//! compared with. A step that returns inside a [`measure`](super::Tester::measure) window writes
//! nothing there, so the window counts none of it. The window's last step, when it returned, writes
//! its capture once the window closes, its steps' panic included; a step that began after it, or a
//! call that may move the frame outside a step (`Tester::connection_mut`, `Tester::frame`), lets
//! it go, since the frame at the close may not be the one it returned with.

use std::fmt;
use std::path::PathBuf;

/// What the tester did with the capture of a step, printed in the step's
/// [`Diagnosis`](super::Diagnosis).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum StepCapture {
    /// The capture is the directory at `path`.
    Written {
        /// The step's directory.
        path: PathBuf,
    },
    /// The connection reads no frame in process: an application it reaches over a wire, or a
    /// window whose test has ended.
    NoFrame,
    /// The run has no name to write under.
    Unnamed(MissingName),
    /// `FLUI_TEST_CAPTURE` names no root.
    Off,
    /// The target has no files to write a capture to (`wasm32`).
    NoFiles,
    /// The capture could not be written at `path`.
    Refused {
        /// The step's directory, or the test's directory its first tester could not empty.
        path: PathBuf,
        /// What the directory or the file system refused.
        reason: String,
    },
    /// Writing the capture to `path` panicked: the panic was contained, and the step raises
    /// its own failure.
    Panicked {
        /// The step's directory.
        path: PathBuf,
        /// The panic's message, or that it had none.
        reason: String,
    },
}

/// Which name of a capture's path the run does not have.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum MissingName {
    /// `CARGO_PKG_NAME` is not set, or is no plain path component: the test does not run
    /// through cargo.
    Package,
    /// The running executable has no name that reads as text.
    Binary,
    /// The tester runs on a thread the test harness did not name for a test (the process's
    /// main thread among them), or whose name is no plain path component.
    Test,
}

impl fmt::Display for StepCapture {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Written { path } => write!(f, "written to {}", path.display()),
            Self::NoFrame => f.write_str("none: the connection reads no frame in process"),
            Self::Unnamed(MissingName::Package) => f.write_str(
                "none: CARGO_PKG_NAME names no package to write under; run the test through cargo",
            ),
            Self::Unnamed(MissingName::Binary) => {
                f.write_str("none: the running executable has no name to write under")
            }
            Self::Unnamed(MissingName::Test) => f.write_str(
                "none: the test runs on a thread the test harness did not name, so it has no \
                 directory",
            ),
            Self::Off => f.write_str("none: set FLUI_TEST_CAPTURE to a directory to write one"),
            Self::NoFiles => f.write_str("none: this target writes no files"),
            Self::Refused { path, reason } => {
                write!(f, "not written to {}: {reason}", path.display())
            }
            Self::Panicked { path, reason } => {
                write!(
                    f,
                    "not written to {}: the write panicked: {reason}",
                    path.display()
                )
            }
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) use self::files::{CaptureSite, OpenWindow, contained};

/// Emit a log line of the capture writer, contained: a subscriber is user code, and a capture is
/// never why a step unwinds.
pub(crate) fn log_contained(log: impl FnOnce()) {
    let mut logged = flui_foundation::panic::FirstPanic::new();
    logged.contain(log);
    if let Some(payload) = logged.into_payload() {
        flui_foundation::panic::discard_payload(payload);
    }
}

#[cfg(target_arch = "wasm32")]
pub(crate) use self::wasm::{CaptureSite, OpenWindow};

#[cfg(target_arch = "wasm32")]
mod wasm {
    use super::StepCapture;

    /// A tester's place for captures: none on `wasm32`, which has no files.
    #[derive(Debug)]
    pub(crate) struct CaptureSite;

    #[expect(
        clippy::unused_self,
        reason = "the methods match the native `CaptureSite` so the tester calls one shape on every target"
    )]
    impl CaptureSite {
        /// No place, whatever the environment.
        pub(crate) fn of_mount() -> Self {
            Self
        }

        /// Why no capture is written.
        pub(crate) fn refusal(&self) -> StepCapture {
            StepCapture::NoFiles
        }

        /// No step writes a capture.
        pub(crate) fn every(&self) -> bool {
            false
        }

        /// No window holds a step to let go of.
        pub(crate) fn began(&self) {}

        /// No window holds a step.
        pub(crate) fn hold(&self, _step: u64) -> bool {
            false
        }

        /// No window is opened where nothing is written.
        pub(crate) fn open_window(&self) -> Option<OpenWindow> {
            None
        }
    }

    /// A measure window, never opened on `wasm32`.
    pub(crate) enum OpenWindow {}

    impl OpenWindow {
        pub(crate) fn close(self) -> Option<u64> {
            match self {}
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod files {
    use std::cell::{Cell, RefCell};
    use std::io;
    use std::num::NonZeroU32;
    use std::path::{Component, Path, PathBuf};
    use std::rc::Rc;

    use flui_foundation::IdMint;
    use flui_foundation::panic::{FirstPanic, discard_payload, payload_text};
    use flui_protocol::client::FrameCaptureWrite;

    use super::{MissingName, StepCapture};
    use crate::scenario::target::sealed::Ends;

    /// The variable that names the root captures are written under.
    const ROOT: &str = "FLUI_TEST_CAPTURE";

    /// The variable that has a step that returns write its capture too.
    const EVERY: &str = "FLUI_TEST_CAPTURE_EVERY";

    thread_local! {
        /// The numbers of the testers this thread mounts, from 1. The harness runs each test on
        /// a thread of its own, so a test's first tester is 1.
        static TESTERS: IdMint<NonZeroU32> = const { IdMint::new() };
        /// The test's directory as its first tester left it: emptied, or why it could not be,
        /// which every later tester of the test is refused with.
        static TEST: RefCell<Option<Result<PathBuf, StepCapture>>> = const { RefCell::new(None) };
    }

    /// A tester's place for captures, fixed when it is mounted.
    #[derive(Debug)]
    pub(crate) struct CaptureSite {
        /// `<test>/<tester>/`, or why the tester writes no capture.
        place: Result<PathBuf, StepCapture>,
        /// Whether a step that returns writes its capture too.
        every: bool,
        /// The measure window open over the tester's steps, shared with its [`OpenWindow`], so
        /// that a window its steps unwind out of is closed as the guard drops.
        window: Rc<Cell<Window>>,
    }

    /// Whether a measure window is open over the tester's steps, and the last step that returned
    /// in it.
    #[derive(Debug, Clone, Copy)]
    enum Window {
        Closed,
        Open { last: Option<u64> },
    }

    /// The measure window [`CaptureSite::open_window`] opened, closed as it drops.
    #[derive(Debug)]
    pub(crate) struct OpenWindow {
        window: Rc<Cell<Window>>,
    }

    impl OpenWindow {
        /// Close the window: the last step that returned in it, whose capture is now due.
        pub(crate) fn close(self) -> Option<u64> {
            match self.window.replace(Window::Closed) {
                Window::Open { last } => last,
                Window::Closed => None,
            }
        }
    }

    impl Drop for OpenWindow {
        fn drop(&mut self) {
            self.window.set(Window::Closed);
        }
    }

    impl CaptureSite {
        /// The place of a tester mounted now: the root the environment names, the running
        /// package, binary and test, and the tester's number in the test, counted here. The
        /// test's first tester empties the test's directory.
        pub(crate) fn of_mount() -> Self {
            let place = match std::env::var_os(ROOT) {
                Some(root) if !root.is_empty() => place(Path::new(&root)),
                _ => Err(StepCapture::Off),
            };
            let every = std::env::var_os(EVERY).is_some_and(|every| !every.is_empty());
            Self::at(place, every)
        }

        /// The place under `root` of a tester the running test mounts now, as `of_mount` finds
        /// it with `FLUI_TEST_CAPTURE` naming `root`, and `FLUI_TEST_CAPTURE_EVERY` set when
        /// `every` is.
        #[cfg(test)]
        pub(crate) fn under(root: &Path, every: bool) -> Self {
            Self::at(place(root), every)
        }

        /// A place with no directory writes no step that returns: each would answer the place's
        /// refusal again. A refused or unnamed place says so once, here, where every step's
        /// capture was asked for: a passing run raises nothing whose diagnosis would.
        fn at(place: Result<PathBuf, StepCapture>, every: bool) -> Self {
            if every
                && let Err(refusal @ (StepCapture::Refused { .. } | StepCapture::Unnamed(_))) =
                    &place
            {
                super::log_contained(|| {
                    tracing::warn!(%refusal, "every step's capture is off for this tester");
                });
            }
            Self {
                every: every && place.is_ok(),
                place,
                window: Rc::new(Cell::new(Window::Closed)),
            }
        }

        /// Whether a step that returns writes its capture too.
        pub(crate) fn every(&self) -> bool {
            self.every
        }

        /// A step began: an open measure window lets go of the step it held, since the frame at
        /// its close may be this step's, which may not return.
        pub(crate) fn began(&self) {
            if let Window::Open { .. } = self.window.get() {
                self.window.set(Window::Open { last: None });
            }
        }

        /// Whether an open measure window holds the capture of `step`, which returned: the
        /// window keeps it as its last step, written once the window closes.
        pub(crate) fn hold(&self, step: u64) -> bool {
            match self.window.get() {
                Window::Open { .. } => {
                    self.window.set(Window::Open { last: Some(step) });
                    true
                }
                Window::Closed => false,
            }
        }

        /// Open a measure window over the tester's steps, when a step that returns writes its
        /// capture and no window is open: a window inside another leaves its steps to the outer
        /// one.
        pub(crate) fn open_window(&self) -> Option<OpenWindow> {
            match self.window.get() {
                Window::Closed if self.every => {
                    self.window.set(Window::Open { last: None });
                    Some(OpenWindow {
                        window: Rc::clone(&self.window),
                    })
                }
                Window::Closed | Window::Open { .. } => None,
            }
        }

        /// The directory of `step`'s capture, `suffix` appended to its number, or why the
        /// tester writes none.
        pub(crate) fn directory(&self, step: u64, suffix: &str) -> Result<PathBuf, StepCapture> {
            match &self.place {
                Ok(tester) => Ok(tester.join(format!("{step}{suffix}"))),
                Err(refusal) => Err(refusal.clone()),
            }
        }

        /// Write the capture of `step` through `connection` to the step's directory.
        pub(crate) fn write(&self, connection: &mut impl Ends, step: u64) -> StepCapture {
            let path = match self.directory(step, "") {
                Ok(path) => path,
                Err(refusal) => return refusal,
            };
            contained(path, |path| match connection.write_capture(step, &path) {
                FrameCaptureWrite::Written => StepCapture::Written { path },
                FrameCaptureWrite::NoFrame => StepCapture::NoFrame,
                FrameCaptureWrite::Refused(reason) => StepCapture::Refused { path, reason },
                other => StepCapture::Refused {
                    path,
                    reason: format!("the connection answered {other:?}"),
                },
            })
        }
    }

    /// Run `write` of the capture at `path` contained: a panic in it (the connection's hook, a
    /// node's description, the file system's error text) is the outcome
    /// [`StepCapture::Panicked`], its payload discarded, so the step that writes still raises
    /// its own failure.
    pub(crate) fn contained(
        path: PathBuf,
        write: impl FnOnce(PathBuf) -> StepCapture,
    ) -> StepCapture {
        let mut first = FirstPanic::new();
        let at = path.clone();
        if let Some(outcome) = first.contain(move || write(path)) {
            return outcome;
        }
        let payload = first
            .into_payload()
            .expect("BUG: a contained run that returned nothing panicked");
        let reason = payload_text(payload.as_ref())
            .unwrap_or("a payload with no text")
            .to_owned();
        discard_payload(payload);
        StepCapture::Panicked { path: at, reason }
    }

    /// The directory under `root` of a tester the running test mounts now, counted in its test;
    /// the test's first tester empties the test's directory.
    fn place(root: &Path) -> Result<PathBuf, StepCapture> {
        let package = std::env::var("CARGO_PKG_NAME")
            .ok()
            .filter(|package| is_component(package))
            .ok_or(StepCapture::Unnamed(MissingName::Package))?;
        let binary = binary_name().ok_or(StepCapture::Unnamed(MissingName::Binary))?;
        let test = test_name().ok_or(StepCapture::Unnamed(MissingName::Test))?;
        let tester = TESTERS
            .with(IdMint::next)
            .expect("BUG: a test mounts fewer than u32::MAX testers");
        let test = root.join(package).join(binary).join(test);
        let emptied = TEST.with_borrow_mut(|emptied| {
            if tester.get() == 1 {
                *emptied = Some(empty(test));
            }
            emptied
                .clone()
                .expect("BUG: a test's first tester empties its directory before any other mounts")
        })?;
        Ok(emptied.join(tester.to_string()))
    }

    /// Empty `test`, the directory of the running test, of what an earlier run left.
    fn empty(test: PathBuf) -> Result<PathBuf, StepCapture> {
        match std::fs::remove_dir_all(&test) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(StepCapture::Refused {
                reason: format!("an earlier run's captures could not be removed: {error}"),
                path: test,
            }),
            _ => Ok(test),
        }
    }

    /// Whether `name` is one plain component of a path: not empty, `.`, `..`, a root or a
    /// prefix, and with no separator.
    fn is_component(name: &str) -> bool {
        matches!(Path::new(name).components().next(), Some(Component::Normal(only)) if only == name)
    }

    /// The running test's name, `::` replaced by `.`: the name the harness gave the thread it
    /// runs the test on, when that is one plain component of a path.
    fn test_name() -> Option<String> {
        test_of(std::thread::current().name()?)
    }

    /// The test a thread named `thread` runs: none on the process's main thread, which the
    /// harness names no test, or when the name is no plain component of a path.
    fn test_of(thread: &str) -> Option<String> {
        Some(thread.replace("::", ".")).filter(|name| name != "main" && is_component(name))
    }

    /// The running binary's name without the `-<hash>` cargo appends to a test binary.
    fn binary_name() -> Option<String> {
        let executable = std::env::current_exe().ok()?;
        binary_of(executable.file_stem()?.to_str()?).map(str::to_owned)
    }

    /// The binary whose executable's stem is `stem`: the stem without cargo's hash, when that
    /// is one plain component of a path.
    fn binary_of(stem: &str) -> Option<&str> {
        Some(without_hash(stem)).filter(|binary| is_component(binary))
    }

    /// `stem` without a trailing `-` and 16 hexadecimal digits.
    fn without_hash(stem: &str) -> &str {
        match stem.rsplit_once('-') {
            Some((name, hash))
                if hash.len() == 16 && hash.bytes().all(|byte| byte.is_ascii_hexdigit()) =>
            {
                name
            }
            _ => stem,
        }
    }

    #[cfg(test)]
    mod tests {
        use std::path::PathBuf;

        use super::{MissingName, StepCapture, binary_of, contained, is_component, test_of};

        /// A payload whose destructor panics, as a payload of user code may.
        struct PanicsOnDrop;

        impl Drop for PanicsOnDrop {
            fn drop(&mut self) {
                panic!("the payload's destructor failed");
            }
        }

        /// A write that panics is the outcome `Panicked` at its path, with the payload's text
        /// or a stand-in for a payload with none, and a payload whose destructor panics too
        /// leaves the outcome standing.
        ///
        /// Fails if the panic or the destructor's escapes the writer, or if the reason is not
        /// the payload's.
        #[test]
        fn a_write_that_panics_is_its_outcome() {
            let path = PathBuf::from("root/step");
            let panicked = |reason: &str| StepCapture::Panicked {
                path: path.clone(),
                reason: reason.to_owned(),
            };
            assert_eq!(
                contained(path.clone(), |_| panic!("the hook failed")),
                panicked("the hook failed")
            );
            assert_eq!(
                contained(path.clone(), |_| std::panic::panic_any(7_u8)),
                panicked("a payload with no text")
            );
            assert_eq!(
                contained(path.clone(), |_| std::panic::panic_any(PanicsOnDrop)),
                panicked("a payload with no text")
            );
            assert_eq!(
                contained(path.clone(), |path| StepCapture::Written { path }),
                StepCapture::Written { path: path.clone() }
            );
        }

        /// Each outcome names what became of the capture in the line a diagnosis prints.
        ///
        /// Fails if an outcome's line loses the reason a reader acts on.
        #[test]
        fn each_outcome_says_what_became_of_the_capture() {
            let path = PathBuf::from("root/step");
            for (outcome, line) in [
                (
                    StepCapture::Written { path: path.clone() },
                    "written to root/step",
                ),
                (
                    StepCapture::NoFrame,
                    "none: the connection reads no frame in process",
                ),
                (
                    StepCapture::Unnamed(MissingName::Package),
                    "none: CARGO_PKG_NAME names no package to write under; run the test through \
                     cargo",
                ),
                (
                    StepCapture::Unnamed(MissingName::Test),
                    "none: the test runs on a thread the test harness did not name, so it has no \
                     directory",
                ),
                (
                    StepCapture::Off,
                    "none: set FLUI_TEST_CAPTURE to a directory to write one",
                ),
                (
                    StepCapture::Refused {
                        path: path.clone(),
                        reason: "full".to_owned(),
                    },
                    "not written to root/step: full",
                ),
                (
                    StepCapture::Panicked {
                        path,
                        reason: "the hook failed".to_owned(),
                    },
                    "not written to root/step: the write panicked: the hook failed",
                ),
                (
                    StepCapture::Unnamed(MissingName::Binary),
                    "none: the running executable has no name to write under",
                ),
                (StepCapture::NoFiles, "none: this target writes no files"),
            ] {
                assert_eq!(outcome.to_string(), line);
            }
        }

        /// A test binary's name loses cargo's hash and keeps every other `-`, and a stem that
        /// leaves no plain name names no binary.
        ///
        /// Fails if two crates' binaries of one name keep their hashes, which differ between
        /// builds, if a name with a `-` of its own is cut, or if a stem that is only a hash,
        /// `.` or `..` is taken for a directory.
        #[test]
        fn a_binary_name_loses_the_hash_cargo_appends() {
            for (stem, name) in [
                ("flui_testing_it-77975667f3753123", Some("flui_testing_it")),
                ("flui_testing_it", Some("flui_testing_it")),
                ("render-objects-77975667f3753123", Some("render-objects")),
                ("render-objects", Some("render-objects")),
                ("a-77975667f375312", Some("a-77975667f375312")),
                ("a-zzzzzzzzzzzzzzzz", Some("a-zzzzzzzzzzzzzzzz")),
                ("a-77975667f375312z", Some("a-77975667f375312z")),
                ("-77975667f3753123", None),
                ("..-77975667f3753123", None),
                ("..", None),
            ] {
                assert_eq!(binary_of(stem), name, "{stem}");
            }
        }

        /// The harness names the thread of a test after the test; the main thread and a name
        /// that is no plain component name no test.
        ///
        /// Fails if a doctest's `main` thread or a name that climbs out of the root is taken
        /// for a test, or if a test's path loses its `::` replacement.
        #[test]
        fn only_a_test_thread_names_a_test() {
            for (thread, test) in [
                ("capture_writer::a_test", Some("capture_writer.a_test")),
                ("a_test", Some("a_test")),
                ("main", None),
                ("..", None),
                ("a/b", None),
                ("", None),
            ] {
                assert_eq!(test_of(thread).as_deref(), test, "{thread:?}");
            }
        }

        /// A name is a directory of a capture's path only when it is one plain component, so
        /// the directory a test's first tester empties is under the root.
        ///
        /// Fails if a name that climbs out of the root, names it, or holds a separator is
        /// taken, or if a plain name is refused.
        #[test]
        fn only_a_plain_name_is_a_directory_of_a_capture() {
            for (name, plain) in [
                ("capture_writer.a_test", true),
                ("flui-testing", true),
                ("main", true),
                ("", false),
                (".", false),
                ("..", false),
                ("a/b", false),
                ("a/..", false),
                ("/tmp", false),
                ("a/", false),
            ] {
                assert_eq!(is_component(name), plain, "{name:?}");
            }
        }
    }
}
