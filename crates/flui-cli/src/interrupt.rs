//! Whether the user asked this process to stop: Ctrl-C, on Unix `SIGTERM`, and on Linux the end of
//! the terminal (`SIGHUP`).

use std::sync::Once;
use std::sync::atomic::{AtomicBool, Ordering};

/// The user asked this process to stop.
static INTERRUPTED: AtomicBool = AtomicBool::new(false);

/// Whether the user asked this process to stop since it began to [`listen`].
pub(crate) fn is_set() -> bool {
    INTERRUPTED.load(Ordering::SeqCst)
}

/// Ctrl-C, on Unix the `SIGTERM` a supervisor or `kill` sends, and on Linux the `SIGHUP` a closed
/// terminal sends, set the flag this returns instead of killing the CLI outright: what it runs must
/// be stopped and reported first, or a recording ended.
///
/// Ctrl-C reaches the processes of the terminal's process group too; `SIGTERM` reaches the CLI
/// alone, which would leave them running. The listener is installed once per process; a later
/// caller reuses it.
pub(crate) fn listen() -> &'static AtomicBool {
    static INSTALL: Once = Once::new();
    INSTALL.call_once(|| {
        // A tiny current-thread runtime on its own thread hosts the async
        // signal listener; its callers stay synchronous.
        std::thread::Builder::new()
            .name("flui-ctrl-c".into())
            .spawn(|| {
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
                runtime.block_on(async {
                    #[cfg(unix)]
                    {
                        use tokio::signal::unix::SignalKind;

                        tokio::spawn(flag_each(SignalKind::terminate()));
                        if is_hangup_heard() {
                            tokio::spawn(flag_each(SignalKind::hangup()));
                        }
                    }
                    while tokio::signal::ctrl_c().await.is_ok() {
                        INTERRUPTED.store(true, Ordering::SeqCst);
                    }
                });
            })
            .ok();
    });
    &INTERRUPTED
}

/// Sets [`INTERRUPTED`] at each signal of `kind`; where the CLI cannot listen for one, it keeps its
/// default and ends the CLI.
#[cfg(unix)]
async fn flag_each(kind: tokio::signal::unix::SignalKind) {
    if let Ok(mut signals) = tokio::signal::unix::signal(kind) {
        while signals.recv().await.is_some() {
            INTERRUPTED.store(true, Ordering::SeqCst);
        }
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
