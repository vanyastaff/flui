//! Bounded execution of external tools.
//!
//! Every probe the CLI makes into the environment (`adb`, `xcrun`, a
//! browser's `--version`, `rustc --print target-libdir`) runs through
//! [`output_with_timeout`]. An unbounded `Command::output()` is how `flui
//! devices` once hung forever on macOS: `Safari -v` does not print a version,
//! it *launches Safari*, and the CLI sat waiting for a GUI process to exit.
//! A probe that has not answered within its budget is killed and reported
//! as a timeout, so one misbehaving tool can never freeze the command.

use flui_foundation::sync::CrossThreadMutex;
use std::io::{self, Read};
use std::process::{Child, Command, Output, Stdio};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};

/// Stop this process's own stdin/stdout/stderr handles from being inherited
/// implicitly by the processes it spawns. A no-op outside Windows.
///
/// Windows `CreateProcess` (which std calls with `bInheritHandles = TRUE`)
/// copies *every* inheritable handle into the child, not only the three it
/// was given as stdio, and the stdio handles this process received from its
/// parent are inheritable. So a probe spawned with piped stdio still carries
/// a copy of the CLI's stdout and stderr, and a daemon the probe starts
/// keeps them open after both have exited. `adb devices` starts the adb
/// server, which runs until killed, so whoever reads `flui devices`' output
/// (a `flui devices --json | …` pipeline, an IDE, a test harness) would
/// wait for an EOF that never comes. Unix is unaffected: the child's
/// descriptors 0–2 replace the parent's, and std opens everything else
/// close-on-exec.
///
/// A child that *should* share the terminal still gets it: `Stdio::inherit`
/// (the default for `spawn`/`status`) hands the child a fresh inheritable
/// duplicate of the handle, not the original.
pub(crate) fn keep_own_stdio_private() {
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        use windows::Win32::Foundation::{
            HANDLE, HANDLE_FLAG_INHERIT, HANDLE_FLAGS, SetHandleInformation,
        };

        let handles = [
            io::stdin().as_raw_handle(),
            io::stdout().as_raw_handle(),
            io::stderr().as_raw_handle(),
        ];
        for raw in handles {
            if raw.is_null() {
                continue;
            }
            #[expect(
                unsafe_code,
                reason = "handle inheritance is cleared through Win32 FFI"
            )]
            // SAFETY: `raw` is one of this process's standard handles, owned
            // by std's stdio for the process lifetime and never closed here;
            // clearing its inherit flag changes only whether `CreateProcess`
            // copies it, not its validity. A handle that is not a real kernel
            // object (a detached console) makes the call fail, which is
            // ignored: there is nothing to leak then.
            let _ = unsafe {
                SetHandleInformation(HANDLE(raw), HANDLE_FLAG_INHERIT.0, HANDLE_FLAGS(0))
            };
        }
    }
}

/// Runs `command` in the place of this process, which ends as it does.
pub(crate) fn run_in_place(mut command: Command) -> ! {
    use std::io::Write as _;

    #[cfg(unix)]
    let error = std::os::unix::process::CommandExt::exec(&mut command);
    #[cfg(not(unix))]
    let error = match command.status() {
        Ok(status) => std::process::exit(status.code().unwrap_or(101)),
        Err(error) => error,
    };
    let program = command.get_program().display();
    let _ = writeln!(io::stderr(), "error: could not run {program}: {error}");
    std::process::exit(101)
}

/// The budget for a quick version/list probe of a well-behaved tool.
pub(crate) const PROBE_TIMEOUT: Duration = Duration::from_secs(10);

/// Maximum bytes retained per captured pipe (`stdout` or `stderr`) of a tool;
/// output past this bound is drained and discarded so the child never blocks.
pub(crate) const MAX_CAPTURE_BYTES: usize = 8 << 20;

/// Ensures a spawned child process is killed and reaped on early `Err` or unwind.
struct ChildGuard(Option<Child>);

impl Drop for ChildGuard {
    fn drop(&mut self) {
        if let Some(mut child) = self.0.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// Run `command` to completion, capturing both streams, or kill it once
/// `timeout` elapses.
///
/// # Errors
///
/// - the spawn error when the tool cannot be started (typically
///   `ErrorKind::NotFound`: not on `PATH`);
/// - `ErrorKind::TimedOut` when the deadline passes; the child has been
///   killed and reaped by then.
pub(crate) fn output_with_timeout(command: &mut Command, timeout: Duration) -> io::Result<Output> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = ChildGuard(Some(command.spawn()?));

    // Drain both pipes on their own threads: a child that fills one pipe
    // while we block on the other would deadlock a single-threaded reader.
    let deadline = Instant::now() + timeout;
    let stdout = child
        .0
        .as_mut()
        .and_then(|proc| proc.stdout.take())
        .map(spawn_reader);
    let stderr = child
        .0
        .as_mut()
        .and_then(|proc| proc.stderr.take())
        .map(spawn_reader);

    let status = wait_with_deadline(
        child.0.as_mut().expect("BUG: child present before wait"),
        deadline,
    )?;
    // The child exited; disarm the kill-on-drop guard.
    child.0 = None;

    // The drain is bounded by the same deadline. A child that exited
    // normally can still leave the pipe open through a grandchild that
    // inherited it (`adb devices` starting the adb server daemon is the
    // classic case); whatever was read by the deadline is the output, and
    // the reader thread is detached rather than joined.
    let stdout = stdout.map_or_else(Vec::new, |reader| reader.finish(deadline));
    let stderr = stderr.map_or_else(Vec::new, |reader| reader.finish(deadline));

    Ok(Output {
        status,
        stdout,
        stderr,
    })
}

/// Run `command` and return its stdout as trimmed text when it exited
/// successfully within `timeout`; `None` otherwise (not found, failed,
/// or timed out — the distinction is logged at debug level).
///
/// This is the shape most environment probes want: "what version is it,
/// if it is there at all".
pub(crate) fn probe_stdout(command: &mut Command, timeout: Duration) -> Option<String> {
    match output_with_timeout(command, timeout) {
        Ok(output) if output.status.success() => {
            Some(String::from_utf8_lossy(&output.stdout).trim().to_string())
        }
        Ok(output) => {
            crate::ui::debug(format!(
                "probe {} exited with {}: {}",
                command.get_program().to_string_lossy(),
                output.status,
                String::from_utf8_lossy(&output.stderr).trim()
            ));
            None
        }
        Err(error) => {
            crate::ui::debug(format!(
                "probe {} failed: {error}",
                command.get_program().to_string_lossy()
            ));
            None
        }
    }
}

/// A pipe being drained on its own thread, readable up to a deadline.
///
/// The shared slot holds `Some(bytes)` while capture is active and `None` once
/// `finish` or `Drop` closes capture, so holding retained bytes after close is
/// unrepresentable.
struct PipeReader {
    captured: Option<Arc<CrossThreadMutex<Option<Vec<u8>>>>>,
    done: mpsc::Receiver<()>,
}

impl PipeReader {
    /// Everything read by `deadline`, up to [`MAX_CAPTURE_BYTES`]; the thread
    /// is left to drain and discard on its own if the pipe is still open then.
    fn finish(mut self, deadline: Instant) -> Vec<u8> {
        let remaining = deadline.saturating_duration_since(Instant::now());
        let _ = self.done.recv_timeout(remaining);
        // A reader that panicked leaves what it appended.
        self.captured
            .take()
            .and_then(|slot| slot.lock().take())
            .unwrap_or_default()
    }
}

impl Drop for PipeReader {
    fn drop(&mut self) {
        if let Some(slot) = self.captured.take() {
            // Take under lock and free outside it so deallocation never extends lock hold time.
            let retired = slot.lock().take();
            drop(retired);
        }
    }
}

fn spawn_reader<R: Read + Send + 'static>(reader: R) -> PipeReader {
    spawn_reader_bounded(reader, MAX_CAPTURE_BYTES)
}

fn spawn_reader_bounded<R: Read + Send + 'static>(mut reader: R, max_bytes: usize) -> PipeReader {
    let captured = Arc::new(CrossThreadMutex::new(Some(Vec::new())));
    let (tx, done) = mpsc::channel();
    let sink = Arc::clone(&captured);
    thread::spawn(move || {
        let mut chunk = [0u8; 4096];
        let mut discarding = max_bytes == 0;
        loop {
            match reader.read(&mut chunk) {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Ok(0) | Err(_) => break,
                Ok(_) if discarding => {}
                Ok(n) => {
                    let mut guard = sink.lock();
                    let Some(bytes) = guard.as_mut() else {
                        discarding = true;
                        continue;
                    };
                    if bytes.len() >= max_bytes {
                        discarding = true;
                    } else {
                        let take = n.min(max_bytes - bytes.len());
                        bytes.extend_from_slice(&chunk[..take]);
                        if bytes.len() >= max_bytes {
                            discarding = true;
                        }
                    }
                }
            }
        }
        let _ = tx.send(());
    });
    PipeReader {
        captured: Some(captured),
        done,
    }
}

fn wait_with_deadline(
    child: &mut Child,
    deadline: Instant,
) -> io::Result<std::process::ExitStatus> {
    // 20 ms polling keeps a fast probe fast (one or two polls) without
    // burning CPU while a slow one runs; the deadline bounds the total.
    const POLL: Duration = Duration::from_millis(20);
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "process did not finish before its deadline",
            ));
        }
        #[expect(
            clippy::disallowed_methods,
            reason = "ADR-0634: std waits for a process without a limit or not at all"
        )]
        thread::sleep(POLL);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct ChannelReader {
        rx: mpsc::Receiver<Vec<u8>>,
        eof: mpsc::Sender<()>,
        current: Vec<u8>,
        offset: usize,
    }

    impl ChannelReader {
        fn pair() -> (mpsc::Sender<Vec<u8>>, mpsc::Receiver<()>, Self) {
            let (tx, rx) = mpsc::channel();
            let (eof, eof_rx) = mpsc::channel();
            (
                tx,
                eof_rx,
                Self {
                    rx,
                    eof,
                    current: Vec::new(),
                    offset: 0,
                },
            )
        }
    }

    impl Read for ChannelReader {
        fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
            while self.offset >= self.current.len() {
                let Ok(next) = self.rx.recv() else {
                    let _ = self.eof.send(());
                    return Ok(0);
                };
                self.current = next;
                self.offset = 0;
            }
            let count = out.len().min(self.current.len() - self.offset);
            out[..count].copy_from_slice(&self.current[self.offset..self.offset + count]);
            self.offset += count;
            Ok(count)
        }
    }

    fn wait_buffered_len(slot: &Arc<CrossThreadMutex<Option<Vec<u8>>>>, expected: usize) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while slot.lock().as_ref().map_or(0, Vec::len) < expected {
            assert!(
                Instant::now() < deadline,
                "pipe reader did not buffer {expected} bytes before deadline"
            );
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn pipe_reader_caps_captured_bytes_and_discards_late_writes_after_finish_or_drop() {
        // 1. Cap at `MAX_CAPTURE_BYTES` (`8 MiB`) while continuing to drain excess bytes.
        let (tx, eof_rx, stream) = ChannelReader::pair();
        let reader = spawn_reader(stream);
        let captured_probe = Arc::clone(reader.captured.as_ref().expect("open slot"));
        let block = vec![b'x'; 1 << 20];
        for _ in 0..9 {
            tx.send(block.clone()).expect("reader drains");
        }
        wait_buffered_len(&captured_probe, MAX_CAPTURE_BYTES);
        let captured = reader.finish(Instant::now() + Duration::from_millis(20));
        assert_eq!(
            captured.len(),
            MAX_CAPTURE_BYTES,
            "captured pipe output must be capped at 8 MiB"
        );
        tx.send(vec![b'y'; 65_536]).expect("reader still drains");
        drop(tx);
        eof_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("reader drained late bytes to EOF");
        assert_eq!(
            *captured_probe.lock(),
            None,
            "late writes from a detached grandchild must not accumulate after finish"
        );

        // 2. `finish` below `max_bytes` transitions slot to `None`, so subsequent grandchild
        // writes below `max_bytes` are discarded through the closed-slot branch.
        let (tx_early, eof_early, stream_early) = ChannelReader::pair();
        let reader_early = spawn_reader_bounded(stream_early, 64 * 1024);
        let early_probe = Arc::clone(reader_early.captured.as_ref().expect("open slot"));
        tx_early
            .send(vec![b'a'; 16 * 1024])
            .expect("reader buffers prefix");
        wait_buffered_len(&early_probe, 16 * 1024);
        let early_bytes = reader_early.finish(Instant::now() + Duration::from_millis(20));
        assert_eq!(early_bytes.len(), 16 * 1024);
        tx_early
            .send(vec![b'b'; 16 * 1024])
            .expect("reader drains post-finish bytes");
        drop(tx_early);
        eof_early
            .recv_timeout(Duration::from_secs(5))
            .expect("early reader drained to EOF");
        assert_eq!(*early_probe.lock(), None);

        // 3. Dropping `PipeReader` without calling `finish` (as on `TimedOut`) transitions slot
        // to `None` immediately and discards subsequent detached writes.
        let (tx_drop, eof_drop, stream_drop) = ChannelReader::pair();
        let reader_drop = spawn_reader_bounded(stream_drop, 64 * 1024);
        let drop_probe = Arc::clone(reader_drop.captured.as_ref().expect("open slot"));
        tx_drop
            .send(vec![b'z'; 32 * 1024])
            .expect("reader buffers initial bytes");
        wait_buffered_len(&drop_probe, 32 * 1024);
        drop(reader_drop);
        assert_eq!(*drop_probe.lock(), None);
        tx_drop
            .send(vec![b'w'; 32 * 1024])
            .expect("reader drains after drop");
        drop(tx_drop);
        eof_drop
            .recv_timeout(Duration::from_secs(5))
            .expect("dropped reader drained to EOF");
        assert_eq!(*drop_probe.lock(), None);
    }

    /// A child that exits at once but leaves a grandchild holding its stdout
    /// (a daemon it started) must not hang the probe: the drain is bounded.
    #[cfg(unix)]
    #[test]
    fn grandchild_holding_the_pipe_does_not_hang_the_probe() {
        let started = Instant::now();
        let output = output_with_timeout(
            Command::new("sh").args(["-c", "echo early; (sleep 30) & exit 0"]),
            Duration::from_millis(500),
        )
        .expect("the child itself exited normally");
        assert!(output.status.success());
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "early");
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "drain must be bounded"
        );
    }
}
