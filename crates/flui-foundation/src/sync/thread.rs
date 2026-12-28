//! Starting a thread that an explored run (`testing::schedules`) takes in.

use std::io;
use std::thread::{Builder, JoinHandle};

use super::turns;

/// A thread [`start`] started. Dropping it leaves the thread to run on.
#[derive(Debug)]
#[must_use = "dropping the handle leaves the thread to run on"]
pub struct StartedThread<T> {
    handle: JoinHandle<T>,
    task: Option<turns::Task>,
}

/// Start a thread named `name` that runs `work`, as `std::thread::Builder`
/// does.
///
/// # Errors
/// The operating system's refusal to start it; `work` is dropped with it.
///
/// # Panics
/// When `name` holds a NUL.
pub fn start<T: Send + 'static>(
    name: &str,
    work: impl FnOnce() -> T + Send + 'static,
) -> io::Result<StartedThread<T>> {
    let task = turns::Task::beside_current(name);
    let place = Place(task.clone());
    let handle = Builder::new().name(name.to_owned()).spawn(move || {
        let _turns = place.begin();
        work()
    })?;
    turns::step();
    Ok(StartedThread { handle, task })
}

/// What a thread about to start holds in its run. Dropped before the thread
/// began, on a refusal or a panic of the start, it gives the place back.
struct Place(Option<turns::Task>);

impl Place {
    fn begin(mut self) -> Option<turns::Turns> {
        self.0.take().map(turns::Task::begin)
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        if let Some(task) = self.0.take() {
            task.never_began();
        }
    }
}

impl<T> StartedThread<T> {
    /// Wait until the thread ended.
    ///
    /// # Errors
    /// The payload of the panic it ended with.
    pub fn join(self) -> std::thread::Result<T> {
        if let Some(task) = &self.task {
            task.await_end();
        }
        self.handle.join()
    }
}
