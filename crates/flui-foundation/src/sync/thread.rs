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
pub fn start<T: Send + 'static>(
    name: &str,
    work: impl FnOnce() -> T + Send + 'static,
) -> io::Result<StartedThread<T>> {
    let task = turns::Task::beside_current(name);
    let begun = task.clone();
    let started = Builder::new().name(name.to_owned()).spawn(move || {
        let _turns = begun.map(turns::Task::begin);
        work()
    });
    match started {
        Ok(handle) => {
            turns::step();
            Ok(StartedThread { handle, task })
        }
        Err(refused) => {
            if let Some(task) = task {
                task.never_began();
            }
            Err(refused)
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
