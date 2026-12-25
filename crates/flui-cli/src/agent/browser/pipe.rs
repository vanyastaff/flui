//! The DevTools protocol over the two pipes of `--remote-debugging-pipe`: each message is its JSON
//! and a NUL byte, which JSON never holds bare. Only this process holds the other ends, so nothing
//! else on the machine can drive the browser, as anything that finds a debugging port can, and the
//! browser ends itself once they close, however this process ended.

use std::io::{self, Read as _, Write as _};
use std::os::fd::{AsFd, BorrowedFd};
use std::process::{ChildStdin, ChildStdout};
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::fs::{OFlags, fcntl_getfl, fcntl_setfl};

/// How much is read from the browser at once.
const CHUNK: usize = 16 << 10;

/// The two pipes to a browser this process started.
pub(super) struct Pipe {
    commands: ChildStdin,
    messages: ChildStdout,
    /// What was read and not handed out yet, from `handed` on.
    read: Vec<u8>,
    /// How much of `read` was handed out.
    handed: usize,
    /// How much of `read` was searched for the end of a message.
    searched: usize,
    /// The longest message taken from the browser, in bytes.
    max_message: usize,
    /// Whether what is being read is a message longer than that: its bytes go as they come, up to
    /// the NUL that ends it.
    overlong: bool,
}

impl Pipe {
    /// Takes the pipes: the browser reads its commands from `commands` and writes its messages,
    /// each at most `max_message` bytes, to `messages`.
    ///
    /// # Errors
    ///
    /// A pipe could not be made nonblocking.
    pub(super) fn try_new(
        commands: ChildStdin,
        messages: ChildStdout,
        max_message: usize,
    ) -> io::Result<Self> {
        nonblocking(commands.as_fd())?;
        nonblocking(messages.as_fd())?;
        Ok(Self {
            commands,
            messages,
            read: Vec::new(),
            handed: 0,
            searched: 0,
            max_message,
            overlong: false,
        })
    }

    /// Writes `message` and the NUL that ends it, no later than `deadline`.
    ///
    /// # Errors
    ///
    /// The browser closed its end, or did not read in time: part of the message may have gone,
    /// so the pipe is no use afterwards.
    pub(super) fn send(&mut self, message: &str, deadline: Instant) -> io::Result<()> {
        for part in [message.as_bytes(), b"\0"] {
            let mut left = part;
            while !left.is_empty() {
                match self.commands.write(left) {
                    Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                    Ok(written) => left = &left[written..],
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                        if !ready(self.commands.as_fd(), PollFlags::OUT, deadline)? {
                            return Err(io::ErrorKind::TimedOut.into());
                        }
                    }
                    Err(error) => return Err(error),
                }
            }
        }
        Ok(())
    }

    /// The next message, without its NUL; `None` once `deadline` has passed.
    /// A message longer than one may be is skipped: any site the tab shows can make the browser send
    /// one, and it must not end the link.
    ///
    /// # Errors
    ///
    /// The browser closed its end.
    pub(super) fn next(&mut self, deadline: Instant) -> io::Result<Option<&[u8]>> {
        loop {
            if let Some(ends) = self.read[self.searched..]
                .iter()
                .position(|&byte| byte == 0)
                .map(|at| self.searched + at)
            {
                let message = self.handed..ends;
                self.handed = ends + 1;
                self.searched = self.handed;
                if std::mem::take(&mut self.overlong) {
                    continue;
                }
                return Ok(Some(&self.read[message]));
            }
            // What was handed out goes before more is read, so the buffer holds one message at
            // most beside a chunk.
            self.read.drain(..self.handed);
            self.handed = 0;
            if self.read.len() > self.max_message {
                self.overlong = true;
            }
            if self.overlong {
                self.read.clear();
            }
            self.searched = self.read.len();
            // Asked before each read, so a browser that writes without a pause holds no caller past
            // its deadline.
            if Instant::now() >= deadline {
                return Ok(None);
            }
            self.read.resize(self.searched + CHUNK, 0);
            let read = self.messages.read(&mut self.read[self.searched..]);
            self.read
                .truncate(self.searched + read.as_ref().map_or(0, |read| *read));
            match read {
                Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
                Ok(_) => {}
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    if !ready(self.messages.as_fd(), PollFlags::IN, deadline)? {
                        return Ok(None);
                    }
                }
                Err(error) => return Err(error),
            }
        }
    }
}

fn nonblocking(pipe: BorrowedFd<'_>) -> io::Result<()> {
    fcntl_setfl(pipe, fcntl_getfl(pipe)? | OFlags::NONBLOCK)?;
    Ok(())
}

/// Whether `pipe` is ready for `what` by `deadline`: a closed pipe is ready, and the operation on
/// it says so.
fn ready(pipe: BorrowedFd<'_>, what: PollFlags, deadline: Instant) -> io::Result<bool> {
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left == Duration::ZERO {
            return Ok(false);
        }
        let left = Timespec::try_from(left).map_err(io::Error::other)?;
        match poll(&mut [PollFd::from_borrowed_fd(pipe, what)], Some(&left)) {
            Ok(0) | Err(rustix::io::Errno::INTR) => {}
            Ok(_) => return Ok(true),
            Err(error) => return Err(error.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::process::{Child, Command, Stdio};

    use super::*;

    /// How long a test waits for what the other end sends at once.
    const WAIT: Duration = Duration::from_secs(10);

    /// A pipe to the program `script` is, which reads and writes as a browser does.
    fn to(script: &str, max_message: usize) -> (Child, Pipe) {
        let mut child = Command::new("/bin/sh")
            .args(["-c", script])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("the stand-in starts");
        let commands = child.stdin.take().expect("its stdin is piped");
        let messages = child.stdout.take().expect("its stdout is piped");
        let pipe = Pipe::try_new(commands, messages, max_message).expect("the pipes are ours");
        (child, pipe)
    }

    fn text(message: io::Result<Option<&[u8]>>) -> Option<String> {
        let message = message.expect("the pipe is read")?;
        Some(String::from_utf8(message.to_vec()).expect("text"))
    }

    /// Each message comes back whole and alone, whether it shares a read with others or spans many,
    /// and a wait for one that never comes ends at its deadline.
    #[test]
    fn a_message_is_what_stands_before_its_nul() {
        let long = "x".repeat(5 * CHUNK);
        let (mut echo, mut pipe) = to("exec cat", long.len());
        let by = || Instant::now() + WAIT;
        for message in ["{\"id\":1}", "", &long, "last"] {
            pipe.send(message, by()).expect("the message goes");
        }
        for expected in ["{\"id\":1}", "", &long, "last"] {
            assert_eq!(text(pipe.next(by())).as_deref(), Some(expected));
        }
        let start = Instant::now();
        assert_eq!(text(pipe.next(start + Duration::from_millis(50))), None);
        assert!(start.elapsed() < WAIT / 2, "{:?}", start.elapsed());
        drop(pipe);
        echo.wait().expect("a closed pipe ends its reader");
    }

    /// A browser that never pauses and never ends its message holds a caller no longer than its
    /// deadline, however much of it there is to read.
    #[test]
    fn a_flood_ends_at_the_deadline() {
        let (mut endless, mut pipe) = to("exec yes", 4 * CHUNK);
        let start = Instant::now();
        assert_eq!(text(pipe.next(start + Duration::from_millis(50))), None);
        assert!(start.elapsed() < WAIT / 2, "{:?}", start.elapsed());
        assert!(
            pipe.read.capacity() <= 16 * CHUNK,
            "a message without an end is not kept: {}",
            pipe.read.capacity()
        );
        drop(pipe);
        endless.wait().expect("a closed pipe ends its writer");
    }

    /// A message longer than one may be is skipped, and what follows it is read.
    #[test]
    fn a_message_too_long_is_skipped() {
        let (mut echo, mut pipe) = to("exec cat", 2 * CHUNK);
        let by = || Instant::now() + WAIT;
        for message in ["before", &"x".repeat(5 * CHUNK), "after"] {
            pipe.send(message, by()).expect("the message goes");
        }
        for expected in ["before", "after"] {
            assert_eq!(text(pipe.next(by())).as_deref(), Some(expected));
        }
        drop(pipe);
        echo.wait().expect("a closed pipe ends its reader");
    }

    /// A browser that went and one that reads nothing are each named, and neither holds the caller.
    #[test]
    fn a_pipe_that_carries_nothing_more_says_why() {
        let kind = |error: io::Error| error.kind();
        let by = || Instant::now() + WAIT;

        let (mut gone, mut pipe) = to("printf 'cut'", CHUNK);
        gone.wait().expect("it ends");
        assert_eq!(
            pipe.next(by()).map(drop).map_err(kind),
            Err(io::ErrorKind::UnexpectedEof)
        );
        assert_eq!(
            pipe.send("{}", by()).map_err(kind),
            Err(io::ErrorKind::BrokenPipe)
        );

        let (mut deaf, mut pipe) = to("exec sleep 60", CHUNK);
        let sent = pipe.send(
            &"x".repeat(4 << 20),
            Instant::now() + Duration::from_millis(50),
        );
        assert_eq!(sent.map_err(kind), Err(io::ErrorKind::TimedOut));
        deaf.kill().expect("the stand-in ends");
        deaf.wait().expect("the stand-in ended");
    }
}
