//! The keys a person presses while `flui` works for them: one key, no Enter.

use std::sync::mpsc;

/// Reads the keys of the terminal, each as the `K` it stands for.
///
/// Owns the terminal mode for the whole session: canonical mode and echo are switched off once at
/// start and restored exactly once when the reader is dropped, on every exit path. Signals (`ISIG`)
/// stay enabled, so Ctrl-C is a real SIGINT, delivered to `flui` and to what runs in its process
/// group, and the interrupt flag, not a key, reports it.
#[derive(Debug)]
pub(crate) struct KeyReader<K> {
    keys: mpsc::Receiver<K>,
    #[cfg(unix)]
    _terminal: terminal::Reading,
}

impl<K: Send + 'static> KeyReader<K> {
    /// Starts to read keys, of which `meaning` names those that stand for something; `None` when the
    /// session is not interactive (CI, pipes, `--json`, `--non-interactive`) or the platform has no
    /// raw mode here (Windows).
    pub(crate) fn start(meaning: fn(u8) -> Option<K>) -> Option<Self> {
        if !crate::ui::is_interactive() {
            return None;
        }
        #[cfg(unix)]
        {
            let (pressed, keys) = mpsc::channel();
            let reading =
                terminal::Reading::start(move |key| meaning(key).map(|key| pressed.send(key)))?;
            Some(Self {
                keys,
                _terminal: reading,
            })
        }
        #[cfg(not(unix))]
        {
            let _ = meaning;
            None
        }
    }

    pub(crate) fn try_recv(&self) -> Option<K> {
        self.keys.try_recv().ok()
    }
}

#[cfg(unix)]
mod terminal {
    //! The terminal without its line editing, through `rustix`'s safe termios wrappers.

    use std::io;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc::SendError;
    use std::thread::JoinHandle;

    use rustix::termios::{LocalModes, OptionalActions, SpecialCodeIndex, Termios};

    /// A thread that reads the terminal. Dropped, it ends, and then the terminal is as it was.
    #[derive(Debug)]
    pub(super) struct Reading {
        stop: Arc<AtomicBool>,
        thread: Option<JoinHandle<()>>,
        /// Held for its `Drop`, after the thread's end.
        _mode: Raw,
    }

    impl Reading {
        /// Hands `each` byte the terminal gives to it, until it says that nobody takes one.
        pub(super) fn start<K: 'static>(
            each: impl Fn(u8) -> Option<Result<(), SendError<K>>> + Send + 'static,
        ) -> Option<Self> {
            let mode = Raw::enter().ok()?;
            let stop = Arc::new(AtomicBool::new(false));
            let is_stopped = Arc::clone(&stop);
            let thread = std::thread::Builder::new()
                .name("flui-keys".into())
                .spawn(move || {
                    // A `None` is the end of a read without a key, where the word to stop is looked
                    // for: a reader stuck in a read could not be waited for, and the shell would be
                    // left in raw mode.
                    while !is_stopped.load(Ordering::SeqCst) {
                        if let Some(Err(_)) = read_byte().and_then(&each) {
                            return;
                        }
                    }
                })
                .ok()?;
            Some(Self {
                stop,
                thread: Some(thread),
                _mode: mode,
            })
        }
    }

    impl Drop for Reading {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::SeqCst);
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
        }
    }

    /// The terminal in non-canonical, no-echo mode. Dropped, it is as it was.
    struct Raw {
        original: Termios,
    }

    impl Raw {
        /// Reads of the terminal end after 100 ms without a key.
        fn enter() -> io::Result<Self> {
            let stdin = io::stdin();
            let original = rustix::termios::tcgetattr(&stdin)?;
            let mut raw = original.clone();
            raw.local_modes &= !(LocalModes::ICANON | LocalModes::ECHO);
            raw.special_codes[SpecialCodeIndex::VMIN] = 0;
            raw.special_codes[SpecialCodeIndex::VTIME] = 1;
            rustix::termios::tcsetattr(&stdin, OptionalActions::Now, &raw)?;
            Ok(Self { original })
        }
    }

    impl std::fmt::Debug for Raw {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("Raw").finish_non_exhaustive()
        }
    }

    impl Drop for Raw {
        fn drop(&mut self) {
            let _ = rustix::termios::tcsetattr(io::stdin(), OptionalActions::Now, &self.original);
        }
    }

    /// One byte of the terminal, or `None` after a read without one.
    fn read_byte() -> Option<u8> {
        let mut byte = [0_u8; 1];
        match rustix::io::read(io::stdin(), &mut byte) {
            Ok(1) => Some(byte[0]),
            _ => None,
        }
    }
}
