//! A part of a test that runs in a process of its own.
//!
//! For what a caught panic cannot show: a process that aborts, a deadlock, a counter of the whole
//! process spent to its end, an environment variable read once.
//!
//! ```no_run
//! use flui_foundation::testing::child;
//!
//! // In a `#[test]`:
//! child::of_this_test().run(|| {
//!     // Runs in the child alone. The test fails unless the child gets to the end of it.
//! });
//! ```
//!
//! The child is this test's own binary, told to run this test and nothing else. It starts the test
//! **from the top**: what stands before the call runs in the child too, and what stands after it
//! only in the parent: a panic of the body ends the child where it is caught, at the edge of the body.
//! A child that finished its body says so with an exit code of its own, so a
//! child that ran no test, or passed without reaching the body, is a failure.
//!
//! A test with several children names each with [`Child::case`], or runs a table of them with
//! [`Child::rows`]. A child may have children, and [`part`] names a part of the test that runs in
//! the test's own process but holds children.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::io::{ErrorKind, Read};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::Arc;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use super::running;
use crate::sync::CrossThreadMutex;

/// Tells a child what it is: the test's name, then the cases that lead to its body.
const TARGET: &str = "FLUI_CHILD_OF_TEST";

/// Between the names in [`TARGET`]: no test or case has it in its name.
const BETWEEN: char = '\u{1f}';

/// The exit code of a child that finished its body. The harness exits 0 when its filter selects
/// no test and 101 when a test fails.
const FINISHED: i32 = 86;

/// The exit code of a child whose body panicked, as the harness has it.
const PANICKED: i32 = 101;

/// The limit of a child that names none. It is for a hang, not for a slow machine.
const LIMIT: Duration = Duration::from_secs(30);

/// How long the pipes of a child that has ended may stay open: a process it left behind holds them.
const PIPES_CLOSE: Duration = Duration::from_secs(2);

thread_local! {
    /// The cases and parts this thread is inside of, outermost first.
    static INSIDE: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    /// The children this thread's test has started, to refuse two of one name.
    static STARTED: RefCell<BTreeSet<String>> = const { RefCell::new(BTreeSet::new()) };
}

/// A child process of the test that runs on this thread.
///
/// # Panics
///
/// When no test runs on this thread, by its name: call this from the test's own thread. A harness
/// that runs tests on the main thread has no name to give.
#[track_caller]
pub fn of_this_test() -> Child {
    Child {
        test: this_test(),
        case: String::new(),
        limit: LIMIT,
        environment: Vec::new(),
    }
}

/// Runs `body` here, as the part `name` of the test: the children inside it are told apart from
/// those of other parts, and the child of another part skips it.
pub fn part(name: &str, body: impl FnOnce()) {
    let place = Place::of(name);
    if !matches!(place.role(), Role::Elsewhere) {
        place.enter(body);
    }
}

/// A child process that has not started: see [`of_this_test`].
#[derive(Debug)]
#[must_use = "a child starts with `run`, `rows` or `each`"]
pub struct Child {
    test: String,
    case: String,
    limit: Duration,
    environment: Vec<(OsString, Option<OsString>)>,
}

impl Child {
    /// Names the child, or the table of children [`rows`](Self::rows) and [`each`](Self::each) start,
    /// for a test that has more than one.
    pub fn case(mut self, name: &str) -> Self {
        name.clone_into(&mut self.case);
        self
    }

    /// How long the child may run before it counts as hung and is killed: 30 seconds unless told.
    ///
    /// Only the child itself is killed. One that starts a child of its own gives that a shorter
    /// limit than it has, or the inner one outlives it.
    pub fn limit(mut self, limit: Duration) -> Self {
        self.limit = limit;
        self
    }

    /// Sets an environment variable of the child.
    pub fn env(mut self, key: impl AsRef<OsStr>, value: impl AsRef<OsStr>) -> Self {
        let set = (key.as_ref().into(), Some(value.as_ref().into()));
        self.environment.push(set);
        self
    }

    /// Takes an environment variable away from the child.
    pub fn env_remove(mut self, key: impl AsRef<OsStr>) -> Self {
        self.environment.push((key.as_ref().into(), None));
        self
    }

    /// Runs `body` in the child, and returns once it finished.
    ///
    /// # Panics
    ///
    /// When the child does not finish `body` within the [limit](Self::limit), with what it printed;
    /// or when the test has started a child of this name before.
    #[track_caller]
    pub fn run(self, body: impl FnOnce()) {
        if let Err(failure) = self.outcome(body) {
            panic!("{failure}");
        }
    }

    /// Runs each row in a child of its own, named by the row.
    ///
    /// # Panics
    ///
    /// Once, after the last row, naming every row whose child did not finish.
    #[track_caller]
    pub fn rows(self, rows: &[(&str, fn())]) {
        self.all(rows.iter().copied());
    }

    /// Runs `body` for each of `cases`, in a child of its own that the case names.
    ///
    /// # Panics
    ///
    /// Once, after the last case, naming every case whose child did not finish.
    #[track_caller]
    pub fn each<'a>(self, cases: &[&'a str], body: impl Fn(&'a str)) {
        self.all(cases.iter().map(|&case| (case, || body(case))));
    }

    #[track_caller]
    fn all<'a, Body: FnOnce()>(mut self, children: impl ExactSizeIterator<Item = (&'a str, Body)>) {
        let table = std::mem::take(&mut self.case);
        if table.is_empty() {
            self.start_each(children);
        } else {
            part(&table, || self.start_each(children));
        }
    }

    #[track_caller]
    fn start_each<'a, Body: FnOnce()>(
        self,
        children: impl ExactSizeIterator<Item = (&'a str, Body)>,
    ) {
        let count = children.len();
        let mut failures = Vec::new();
        for (name, body) in children {
            let child = Self {
                test: self.test.clone(),
                case: name.to_owned(),
                limit: self.limit,
                environment: self.environment.clone(),
            };
            if let Err(failure) = child.outcome(body) {
                failures.push(failure.to_string());
            }
        }
        assert!(
            failures.is_empty(),
            "{} of {count} children failed\n{}",
            failures.len(),
            failures.join("\n")
        );
    }

    #[track_caller]
    fn outcome(self, body: impl FnOnce()) -> Result<(), Failure> {
        let place = Place::of(&self.case);
        match place.role() {
            Role::Starts => self.start(&place),
            Role::Leads => {
                place.enter(body);
                Ok(())
            }
            Role::Is => match crate::panic::catch(|| place.enter(body)) {
                Ok(()) => std::process::exit(FINISHED),
                // Ended here, before the panic reaches the test: a catch or a destructor of what
                // stands around the call would run in the child too.
                Err(_caught) => std::process::exit(PANICKED),
            },
            Role::Elsewhere => Ok(()),
        }
    }

    #[track_caller]
    fn start(self, place: &Place) -> Result<(), Failure> {
        let target = place.target(&self.test);
        assert!(
            STARTED.with_borrow_mut(|started| started.insert(target.clone())),
            "the test has two children named {:?}: name each with `case`",
            self.case
        );
        let mut command = Command::new(std::env::current_exe().expect("this binary has a path"));
        command
            .args(["--exact", &self.test, "--include-ignored", "--nocapture"])
            .env("RUST_BACKTRACE", "0")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (key, value) in &self.environment {
            match value {
                Some(value) => command.env(key, value),
                None => command.env_remove(key),
            };
        }
        let mut process = command
            .env(TARGET, target)
            .spawn()
            .expect("this binary starts again");

        let printed = Printed::default();
        printed.follow(process.stdout.take().expect("a piped stdout"));
        printed.follow(process.stderr.take().expect("a piped stderr"));
        let started = Instant::now();
        let (ended, hung) = loop {
            if let Some(status) = process.try_wait().expect("the child has a status") {
                break (status, false);
            }
            if started.elapsed() >= self.limit {
                let _ = process.kill();
                break (process.wait().expect("a killed child is reaped"), true);
            }
            // The standard library waits for a process without a limit or not at all.
            #[expect(
                clippy::disallowed_methods,
                reason = "ADR-0634: std waits for a process without a limit or not at all"
            )]
            thread::sleep(Duration::from_millis(5));
        };
        // However late: a child that finished between the last look and the kill did finish.
        if ended.code() == Some(FINISHED) {
            return Ok(());
        }
        Err(Failure {
            case: self.case,
            test: self.test,
            ended,
            hung: hung.then_some(self.limit),
            printed: printed.text(),
        })
    }
}

/// What a case is to the process that comes to it.
enum Role {
    /// This process starts the case's child.
    Starts,
    /// This process is a child inside the case, further in.
    Leads,
    /// This process is the case's child.
    Is,
    /// This process is a child of another case.
    Elsewhere,
}

/// Where a case or a part stands in the test.
struct Place {
    path: Vec<String>,
}

impl Place {
    fn of(name: &str) -> Self {
        assert!(!name.contains(BETWEEN), "{name:?} has a separator in it");
        let mut path = INSIDE.with_borrow(Clone::clone);
        path.push(name.to_owned());
        Self { path }
    }

    fn role(&self) -> Role {
        let told = std::env::var(TARGET).ok();
        let Some(target) = told.as_deref().and_then(target_in_this_test) else {
            return Role::Starts;
        };
        let depth = self.path.len();
        // The way to its own body is behind it: what it meets from here on is its own to start.
        if depth > target.len() && self.path[..target.len()] == target[..] {
            return Role::Starts;
        }
        if depth <= target.len() && self.path[..] == target[..depth] {
            return if depth == target.len() {
                Role::Is
            } else {
                Role::Leads
            };
        }
        Role::Elsewhere
    }

    fn target(&self, test: &str) -> String {
        let mut target = test.to_owned();
        for name in &self.path {
            target.push(BETWEEN);
            target.push_str(name);
        }
        target
    }

    fn enter(&self, body: impl FnOnce()) {
        /// Leaves on a panic too: a table that catches a row's goes on to the next.
        struct Leave;
        impl Drop for Leave {
            fn drop(&mut self) {
                INSIDE.with_borrow_mut(Vec::pop);
            }
        }
        let name = self.path.last().expect("a place has a name").clone();
        INSIDE.with_borrow_mut(|inside| inside.push(name));
        let _leave = Leave;
        body();
    }
}

/// The cases of `target`, when it names the test on this thread. Another test's name is that of a
/// process a child started, which inherited its environment.
fn target_in_this_test(target: &str) -> Option<Vec<&str>> {
    let mut names = target.split(BETWEEN);
    let test = names.next()?;
    let thread = thread::current();
    (thread.name().and_then(running::test_on) == Some(test)).then(|| names.collect())
}

#[track_caller]
fn this_test() -> String {
    let thread = thread::current();
    match thread.name().and_then(running::test_on) {
        Some(test) => test.to_owned(),
        None => panic!(
            "no test runs on this thread, by its name: a child process is asked for from the \
             test's own thread"
        ),
    }
}

/// What a child prints, read while it runs so that a full pipe cannot stall it.
struct Printed {
    bytes: Arc<CrossThreadMutex<Vec<u8>>>,
    /// Held by each reader; hung up once all have ended.
    reading: mpsc::Sender<()>,
    ended: mpsc::Receiver<()>,
}

impl Default for Printed {
    fn default() -> Self {
        let (reading, ended) = mpsc::channel();
        Self {
            bytes: Arc::default(),
            reading,
            ended,
        }
    }
}

impl Printed {
    fn follow(&self, mut pipe: impl Read + Send + 'static) {
        let bytes = Arc::clone(&self.bytes);
        let reading = self.reading.clone();
        thread::spawn(move || {
            let _reading = reading;
            let mut chunk = [0; 4096];
            loop {
                match pipe.read(&mut chunk) {
                    Ok(read @ 1..) => bytes.lock().extend_from_slice(&chunk[..read]),
                    Err(error) if error.kind() == ErrorKind::Interrupted => {}
                    Ok(0) | Err(_) => break,
                }
            }
        });
    }

    fn text(self) -> String {
        drop(self.reading);
        let _ = self.ended.recv_timeout(PIPES_CLOSE);
        let bytes = self.bytes.lock();
        String::from_utf8_lossy(&bytes).into_owned()
    }
}

/// A child that did not finish its body.
struct Failure {
    test: String,
    case: String,
    ended: ExitStatus,
    /// The limit it ran past.
    hung: Option<Duration>,
    printed: String,
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self {
            test,
            case,
            ended,
            hung,
            printed,
        } = self;
        f.write_str("the child")?;
        if !case.is_empty() {
            write!(f, " {case:?}")?;
        }
        write!(f, " of {test} ")?;
        match hung {
            Some(limit) => write!(f, "was killed: it still ran after {limit:?}")?,
            None if ended.success() => {
                f.write_str("ended without its body: the test did not come to it, or did not run")?;
            }
            None => write!(f, "did not finish: {ended}")?,
        }
        write!(f, "\n{printed}")
    }
}
