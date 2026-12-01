//! Where a tester writes the capture of a step (ADR-0406 §2): with `FLUI_TEST_CAPTURE` naming a
//! root, `<root>/<binary>/<test>/<tester>/<step>/`.
//!
//! - `<binary>` is the running test binary's name without the hash cargo appends;
//! - `<test>` is the running test's name, the name of the thread the test harness runs it on,
//!   with `::` replaced by `.`;
//! - `<tester>` counts the testers the test mounted, from 1, and the first of them to write
//!   empties `<root>/<binary>/<test>/`, so that directory holds one run of the test;
//! - `<step>` is the step of the tester's journal.
//!
//! `FLUI_TEST_CAPTURE_EVERY` set beside it writes the capture of each step that returns too.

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
    /// The connection reads no frame in process, an application it reaches over a wire.
    NoFrame,
    /// The running test has no name to write under: the tester runs on a thread the test
    /// harness did not name for a test.
    UnnamedTest,
    /// `FLUI_TEST_CAPTURE` names no root.
    Off,
    /// The capture could not be written at `path`.
    Refused {
        /// The step's directory.
        path: PathBuf,
        /// What the directory or the file system refused.
        reason: String,
    },
}

impl fmt::Display for StepCapture {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Written { path } => write!(f, "written to {}", path.display()),
            Self::NoFrame => f.write_str("none: the connection reads no frame in process"),
            Self::UnnamedTest => f.write_str(
                "none: the test runs on a thread the test harness did not name, so it has no \
                 directory",
            ),
            Self::Off => f.write_str("none: set FLUI_TEST_CAPTURE to a directory to write one"),
            Self::Refused { path, reason } => {
                write!(f, "not written to {}: {reason}", path.display())
            }
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) use self::files::CaptureSite;

#[cfg(target_arch = "wasm32")]
pub(crate) use self::wasm::CaptureSite;

#[cfg(target_arch = "wasm32")]
mod wasm {
    use super::StepCapture;

    /// A tester's place for captures: none on `wasm32`, which has no files.
    #[derive(Debug)]
    pub(crate) struct CaptureSite;

    impl CaptureSite {
        /// No place, whatever the environment.
        pub(crate) fn of_mount() -> Self {
            Self
        }

        /// Whether each step that returns writes its capture: never.
        pub(crate) fn every(&self) -> bool {
            false
        }

        /// Why no capture is written.
        pub(crate) fn refusal(&self) -> StepCapture {
            StepCapture::Off
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod files {
    use std::cell::RefCell;
    use std::ffi::OsString;
    use std::io;
    use std::path::{Path, PathBuf};

    use flui_protocol::client::FrameCaptureWrite;

    use super::StepCapture;
    use crate::scenario::target::sealed::Ends;

    /// The variable that names the root captures are written under.
    const ROOT: &str = "FLUI_TEST_CAPTURE";
    /// The variable that, set beside [`ROOT`], writes the capture of each step that returns.
    const EVERY: &str = "FLUI_TEST_CAPTURE_EVERY";

    /// The test the testers of this thread were mounted by, as the harness names its thread.
    struct TestRun {
        /// The test's name, its directory's.
        test: String,
        /// How many testers the test mounted.
        testers: u32,
        /// Whether one of them wrote, which emptied the test's directory first.
        emptied: bool,
    }

    thread_local! {
        /// The test running on this thread and the count of its testers (ADR-0406 §2): the
        /// harness runs each test on a thread of its own, so a test's count starts at 1 on its
        /// first mount.
        static RUN: RefCell<Option<TestRun>> = const { RefCell::new(None) };
    }

    /// A tester's place for captures, fixed when it is mounted.
    #[derive(Debug)]
    pub(crate) struct CaptureSite {
        place: Result<Place, StepCapture>,
        every: bool,
    }

    /// Where a tester's step directories are.
    #[derive(Debug)]
    struct Place {
        /// `<root>/<binary>/<test>/`, which the test's first write empties.
        test: PathBuf,
        /// `<test>/<tester>/`.
        tester: PathBuf,
        /// The test's name, by which this thread's run is told from the next.
        name: String,
    }

    impl CaptureSite {
        /// The place of a tester mounted now: the root the environment names, the running
        /// binary and test, and the tester's number in the test, counted here.
        pub(crate) fn of_mount() -> Self {
            Self::at(std::env::var_os(ROOT), std::env::var_os(EVERY).is_some())
        }

        fn at(root: Option<OsString>, every: bool) -> Self {
            let place = match root {
                Some(root) if !root.is_empty() => place(Path::new(&root)),
                _ => Err(StepCapture::Off),
            };
            Self { place, every }
        }

        /// Whether each step that returns writes its capture.
        pub(crate) fn every(&self) -> bool {
            self.every && self.place.is_ok()
        }

        /// The directory of `step`, `suffix` appended to its number (`.recomputed`).
        pub(crate) fn directory(&self, step: u64, suffix: &str) -> Result<PathBuf, StepCapture> {
            let place = self.place.as_ref().map_err(Clone::clone)?;
            Ok(place.tester.join(format!("{step}{suffix}")))
        }

        /// Write the capture of `step` through `connection` to the step's directory, `suffix`
        /// appended to its number, emptying the test's directory first when no tester of the
        /// test has written yet.
        pub(crate) fn write(
            &self,
            connection: &mut impl Ends,
            step: u64,
            suffix: &str,
        ) -> StepCapture {
            let place = match &self.place {
                Ok(place) => place,
                Err(refusal) => return refusal.clone(),
            };
            let path = place.tester.join(format!("{step}{suffix}"));
            if let Err(error) = place.empty_once() {
                return StepCapture::Refused {
                    path,
                    reason: format!(
                        "{} could not be emptied: {error}",
                        place.test.display()
                    ),
                };
            }
            match connection.write_capture(step, &path) {
                FrameCaptureWrite::Written => StepCapture::Written { path },
                FrameCaptureWrite::NoFrame => StepCapture::NoFrame,
                FrameCaptureWrite::Refused(reason) => StepCapture::Refused { path, reason },
                other => StepCapture::Refused {
                    path,
                    reason: format!("the connection answered {other:?}"),
                },
            }
        }
    }

    impl Place {
        /// Empty the test's directory unless a tester of this run already wrote.
        fn empty_once(&self) -> io::Result<()> {
            let first = RUN.with_borrow_mut(|run| match run {
                Some(run) if run.test == self.name && !run.emptied => {
                    run.emptied = true;
                    true
                }
                _ => false,
            });
            if !first {
                return Ok(());
            }
            match std::fs::remove_dir_all(&self.test) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
                _ => Ok(()),
            }
        }
    }

    /// The place under `root` of a tester the running test mounts now, counted in its test.
    fn place(root: &Path) -> Result<Place, StepCapture> {
        let name = test_name().ok_or(StepCapture::UnnamedTest)?;
        let binary = binary_name().ok_or(StepCapture::UnnamedTest)?;
        let tester = RUN.with_borrow_mut(|run| {
            let run = match run {
                Some(run) if run.test == name => run,
                _ => run.insert(TestRun {
                    test: name.clone(),
                    testers: 0,
                    emptied: false,
                }),
            };
            run.testers = run.testers.saturating_add(1);
            run.testers
        });
        let test = root.join(binary).join(name.replace("::", "."));
        Ok(Place {
            tester: test.join(tester.to_string()),
            test,
            name,
        })
    }

    /// The running test's name: the name the harness gave the thread it runs the test on. The
    /// main thread is no test's.
    fn test_name() -> Option<String> {
        std::thread::current()
            .name()
            .filter(|name| *name != "main")
            .map(str::to_owned)
    }

    /// The running binary's name without the `-<hash>` cargo appends to a test binary.
    fn binary_name() -> Option<String> {
        let executable = std::env::current_exe().ok()?;
        let stem = executable.file_stem()?.to_str()?;
        Some(without_hash(stem).to_owned())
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
        use super::without_hash;

        /// A test binary's name loses cargo's hash and keeps every other `-`.
        ///
        /// Fails if two crates' binaries of one name keep their hashes, which differ between
        /// builds, or if a name with a `-` of its own is cut.
        #[test]
        fn a_binary_name_loses_the_hash_cargo_appends() {
            for (stem, name) in [
                ("flui_testing_it-77975667f3753123", "flui_testing_it"),
                ("flui_testing_it", "flui_testing_it"),
                ("render-objects-77975667f3753123", "render-objects"),
                ("render-objects", "render-objects"),
                ("a-77975667f375312", "a-77975667f375312"),
            ] {
                assert_eq!(without_hash(stem), name, "{stem}");
            }
        }
    }
}
