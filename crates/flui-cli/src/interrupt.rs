//! Whether the user asked this process to stop: Ctrl-C, on Unix `SIGTERM`, and on Linux the end of
//! the terminal (`SIGHUP`).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, SyncSender};
use std::sync::{LazyLock, Once};
use std::time::Duration;

use flui_driver::Interrupt;

use crate::error::CliError;

/// The user asked this process to stop.
static INTERRUPTED: AtomicBool = AtomicBool::new(false);

/// Raised with [`INTERRUPTED`], for good.
static CALLS: LazyLock<Interrupt> = LazyLock::new(Interrupt::new);

/// Whether the user asked this process to stop since it began to [`listen`].
pub(crate) fn is_set() -> bool {
    INTERRUPTED.load(Ordering::SeqCst)
}

/// Whether this process is ending because the user asked it to. [`is_set`] may be taken back by the loop
/// that ends the process, so that what it does last runs; this is not.
pub(crate) fn is_ending() -> bool {
    CALLS.is_raised()
}

/// Listens as [`listen`] does; what this returns is raised for good as the user asks this process to
/// stop, and withdraws the calls a driver makes under it.
pub(crate) fn for_calls() -> &'static Interrupt {
    listen();
    &CALLS
}

/// The word that ends work under way: the user's to this process, always, and of work that newer work
/// takes the place of, [`Stop::raise`] too.
#[derive(Debug, Clone, Default)]
pub(crate) struct Stop {
    superseded: Option<Interrupt>,
}

impl Stop {
    /// The word of work something newer may take the place of.
    pub(crate) fn supersedable() -> Self {
        Self {
            superseded: Some(Interrupt::new()),
        }
    }

    /// Something else than the user may say it.
    pub(crate) fn is_supersedable(&self) -> bool {
        self.superseded.is_some()
    }

    /// Ends the work, where it is [`Self::supersedable`].
    pub(crate) fn raise(&self) {
        if let Some(superseded) = &self.superseded {
            superseded.raise();
        }
    }

    pub(crate) fn is_set(&self) -> bool {
        is_set() || self.superseded.as_ref().is_some_and(Interrupt::is_raised)
    }
}

/// The word of work that ends once `interrupt` is raised, too: once nobody waits for it.
impl From<&Interrupt> for Stop {
    fn from(interrupt: &Interrupt) -> Self {
        Self {
            superseded: Some(interrupt.clone()),
        }
    }
}

/// How long a process that is told to stop goes on writing what it has.
const WRITING: Duration = Duration::from_millis(500);

/// From here on the word to stop ends this process within a moment, wherever it is: for a command that
/// has nothing left to do but write, which a reader that takes nothing would hold up for good.
pub(crate) fn ends_a_writer() {
    let stop = for_calls();
    // Where no thread starts, the command writes for as long as that takes.
    let _ = std::thread::Builder::new()
        .name("flui-end".into())
        .spawn(move || {
            stop.wait();
            #[expect(
                clippy::disallowed_methods,
                reason = "ADR-0634: the time itself is what the writer is given"
            )]
            std::thread::sleep(WRITING);
            std::process::exit(CliError::Interrupted.exit_code());
        });
}

/// Ctrl-C, on Unix the `SIGTERM` a supervisor or `kill` sends, and on Linux the `SIGHUP` a closed
/// terminal sends, set the flag this returns instead of killing the CLI outright: what it runs must
/// be stopped and reported first, or a recording ended.
///
/// Ctrl-C reaches the processes of the terminal's process group too; `SIGTERM` reaches the CLI
/// alone, which would leave them running. The listener is installed once per process, before this
/// returns; a later caller reuses it.
pub(crate) fn listen() -> &'static AtomicBool {
    static INSTALL: Once = Once::new();
    INSTALL.call_once(|| {
        let (installed, installing) = mpsc::sync_channel(1);
        // A tiny current-thread runtime on its own thread hosts the async
        // signal listener; its callers stay synchronous.
        std::thread::Builder::new()
            .name("flui-ctrl-c".into())
            .spawn(move || {
                // `enable_all`, not `enable_io`: on Unix the signal driver
                // rides on the I/O driver, but on Windows `ctrl_c` uses the
                // console handler and tokio's `signal` feature does not even
                // expose `enable_io` there.
                let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                else {
                    let _ = crate::ui::warning(
                        "could not start the Ctrl-C listener; default handling applies".to_string(),
                    );
                    return;
                };
                runtime.block_on(hear(installed));
            })
            .ok();
        // An error says that the listener ended, or never began: default handling applies.
        let _ = installing.recv();
    });
    &INTERRUPTED
}

fn stop() {
    // First, so that who sees the flag finds the process ending.
    CALLS.raise();
    INTERRUPTED.store(true, Ordering::SeqCst);
}

/// Has the end of this process's standard input ask it to stop, as [`listen`] has a signal do: for a
/// command another process started and keeps, which every system tells that way that nobody does any
/// more.
pub(crate) fn ends_with_its_input() {
    listen();
    // Where no thread starts, whoever started this ends it as they can.
    let _ = std::thread::Builder::new()
        .name("flui-input-end".into())
        .spawn(|| {
            let _ = std::io::copy(&mut std::io::stdin(), &mut std::io::sink());
            stop();
        });
}

/// Hears each of the signals that ask this process to stop, once it told `installed` that it does.
/// One the CLI cannot listen for keeps its default and ends the CLI.
#[cfg(unix)]
async fn hear(installed: SyncSender<()>) {
    use tokio::signal::unix::{Signal, SignalKind, signal};

    let mut kinds = vec![SignalKind::interrupt(), SignalKind::terminate()];
    if is_hangup_heard() {
        kinds.push(SignalKind::hangup());
    }
    let signals: Vec<Signal> = kinds
        .into_iter()
        .filter_map(|kind| signal(kind).ok())
        .collect();
    let _ = installed.send(());
    let mut listeners = tokio::task::JoinSet::new();
    for mut signals in signals {
        listeners.spawn(async move {
            while signals.recv().await.is_some() {
                stop();
            }
        });
    }
    listeners.join_all().await;
}

/// Hears each Ctrl-C, once it told `installed` that it does.
#[cfg(windows)]
async fn hear(installed: SyncSender<()>) {
    let Ok(mut signals) = tokio::signal::windows::ctrl_c() else {
        return;
    };
    let _ = installed.send(());
    while signals.recv().await.is_some() {
        stop();
    }
}

/// Whether this process was started to end with its terminal. `nohup` starts one that ignores
/// `SIGHUP`, which a listener would undo; only Linux tells it.
#[cfg(unix)]
fn is_hangup_heard() -> bool {
    std::fs::read_to_string("/proc/self/status").is_ok_and(|status| !ignores_hangup(&status))
}

/// Whether `status`, a process's `/proc/<id>/status`, has `SIGHUP`, signal 1, among the signals it
/// ignores.
#[cfg(unix)]
fn ignores_hangup(status: &str) -> bool {
    status
        .lines()
        .find_map(|line| line.strip_prefix("SigIgn:"))
        .and_then(|mask| u64::from_str_radix(mask.trim(), 16).ok())
        .is_none_or(|mask| mask & 1 == 1)
}

#[cfg(all(test, unix))]
mod tests {
    use super::ignores_hangup;

    #[test]
    fn a_process_nohup_started_ignores_the_end_of_its_terminal() {
        for (status, ignores) in [
            (
                "SigBlk:\t0000000000000000\nSigIgn:\t0000000000000001\n",
                true,
            ),
            ("SigIgn:\t0000000000001006\n", false),
            ("Name:\tflui\n", true),
        ] {
            assert_eq!(ignores_hangup(status), ignores, "{status}");
        }
    }
}
