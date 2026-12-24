//! The client's two streams, each with a thread that waits for it: the server is held up by neither,
//! and hears that it is to end while its client neither writes nor reads.
//!
//! What a client sends is bounded by what it reads. The thread that reads hands over a message for each
//! word it is given, which the server withholds while too many answers wait to be written. It is one
//! message ahead of the word, so the end of the input right behind the last message handed over is told
//! at once; behind messages the client does not let the server come to, it is not seen.

use std::io::{self, BufRead, Write};
use std::sync::mpsc::{self, Sender, SyncSender};
use std::thread;

use flui_foundation::panic::catch;
use serde_json::Value;

use super::{Event, message};

/// How many answers wait for the client to read them before the server takes no more messages.
const ANSWERS_WAITING: usize = 64;

/// What the client writes.
pub(super) struct Input {
    /// The word to hand over the next message; dropping it ends the thread, unless the client keeps it.
    read_on: SyncSender<()>,
    /// Whether the thread has been given the word for the next message.
    is_told: bool,
}

impl Input {
    /// Reads `input` on a thread of its own, which tells `events` of each message and of the end. It
    /// ends with the input, or once nobody takes its messages.
    pub(super) fn read(
        mut input: impl BufRead + Send + 'static,
        events: SyncSender<Event>,
    ) -> io::Result<Self> {
        let (read_on, told) = mpsc::sync_channel(1);
        spawn("flui-mcp-input", events, move |events| {
            loop {
                let read = message::next(&mut input).transpose();
                let goes_on = matches!(read, Some(Ok(_)));
                if goes_on && told.recv().is_err() {
                    return;
                }
                let event = read.map_or(Event::Left, Event::Sent);
                if events.send(event).is_err() || !goes_on {
                    return;
                }
            }
        })?;
        Ok(Self {
            read_on,
            is_told: false,
        })
    }

    /// Notes that a message came: the next waits for its word.
    pub(super) fn came(&mut self) {
        self.is_told = false;
    }

    /// Has the next message handed over, unless the client left too much of `output` unread.
    pub(super) fn read_on(&mut self, output: &Output) {
        if !self.is_told && output.unwritten < ANSWERS_WAITING {
            self.is_told = true;
            // A thread that ended has said why.
            let _ = self.read_on.send(());
        }
    }
}

/// What the client reads.
pub(super) struct Output {
    lines: Sender<Vec<u8>>,
    /// How many lines the client has not taken yet.
    unwritten: usize,
}

impl Output {
    /// Writes to `output` on a thread of its own, which tells `events` of each line that is written. It
    /// ends with this, or at the first failure, but not before the client takes the line it is at.
    pub(super) fn write(
        mut output: impl Write + Send + 'static,
        events: SyncSender<Event>,
    ) -> io::Result<Self> {
        let (lines, asked) = mpsc::channel::<Vec<u8>>();
        spawn("flui-mcp-output", events, move |events| {
            for line in asked {
                let written = output.write_all(&line).and_then(|()| output.flush());
                let failed = written.is_err();
                if events.send(Event::Written(written)).is_err() || failed {
                    return;
                }
            }
        })?;
        Ok(Self {
            lines,
            unwritten: 0,
        })
    }

    /// Has `line` written after those before it.
    ///
    /// # Errors
    ///
    /// When the thread is gone.
    pub(super) fn send(&mut self, line: &Value) -> io::Result<()> {
        let line = format!("{line}\n").into_bytes();
        self.lines
            .send(line)
            .map_err(|_| io::ErrorKind::BrokenPipe)?;
        self.unwritten += 1;
        Ok(())
    }

    /// Notes that a line was written.
    pub(super) fn wrote(&mut self) {
        self.unwritten -= 1;
    }

    pub(super) const fn unwritten(&self) -> usize {
        self.unwritten
    }
}

/// Runs `run` on a thread named `name`. The stream it is at is the caller's own code, whose panic goes
/// to `events`.
pub(super) fn spawn(
    name: &str,
    events: SyncSender<Event>,
    run: impl FnOnce(&SyncSender<Event>) + Send + 'static,
) -> io::Result<()> {
    thread::Builder::new()
        .name(name.to_owned())
        .spawn(move || {
            if let Err(panicked) = catch(|| run(&events)) {
                // A server that is gone raises nothing.
                let _ = events.send(Event::Panicked(panicked));
            }
        })?;
    Ok(())
}
