//! The one wait of a Linux loop: on its display server's socket and on the
//! descriptor every other producer of work writes to, its doorbell.

use std::os::fd::AsFd;
use std::time::Duration;

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::Errno;

/// What a wait came back for. With neither set it passed its timeout or a
/// signal ended it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Ready {
    /// The server's socket has something to read, or failed.
    pub(crate) server: bool,
    pub(crate) doorbell: bool,
}

/// `timeout` as `ppoll` takes it, to the nanosecond: `ppoll` never returns
/// before its time, so nothing is rounded up to avoid a busy wait, and a frame
/// of a 144 Hz display (6.94 ms) is not waited for as 7. `None`, no limit, for
/// one too long to be told.
fn limit(timeout: Duration) -> Option<Timespec> {
    Timespec::try_from(timeout).ok()
}

/// Block until `server` has something to read (or, where the loop has requests
/// a full socket did not take, `writable`, takes more), `doorbell` rings, or
/// `timeout` passes; `None` is no limit.
///
/// A signal ends the wait too. The loop then takes a turn, which works out what
/// is left of its deadline; waiting again here for the same timeout would put
/// the deadline off by what had passed of it.
///
/// # Errors
/// What `ppoll` refuses.
pub(crate) fn wait_for_work(
    server: &impl AsFd,
    writable: bool,
    doorbell: &impl AsFd,
    timeout: Option<Duration>,
) -> Result<Ready, Errno> {
    let timeout = timeout.and_then(limit);
    let watched = if writable {
        PollFlags::IN | PollFlags::OUT
    } else {
        PollFlags::IN
    };
    let mut descriptors = [
        PollFd::new(server, watched),
        PollFd::new(doorbell, PollFlags::IN),
    ];
    match poll(&mut descriptors, timeout.as_ref()) {
        Ok(_) => {
            let [server, doorbell] = descriptors.map(|descriptor| {
                descriptor
                    .revents()
                    .intersects(PollFlags::IN | PollFlags::HUP | PollFlags::ERR)
            });
            Ok(Ready { server, doorbell })
        }
        Err(Errno::INTR) => Ok(Ready {
            server: false,
            doorbell: false,
        }),
        Err(refused) => Err(refused),
    }
}

#[cfg(test)]
mod tests {
    use crate::hold::hold_for;
    use std::os::fd::OwnedFd;
    use std::os::unix::thread::JoinHandleExt as _;

    use web_time::Instant;

    use super::*;

    /// The wait for a deadline is what is left until it, no part of a
    /// millisecond added: at 144 Hz one added to each wait is a frame lost
    /// every few.
    #[test]
    fn a_timeout_is_told_to_the_nanosecond() {
        for (case, left) in [
            ("due", Duration::ZERO),
            ("a nanosecond away", Duration::from_nanos(1)),
            (
                "the rest of a 144 Hz frame",
                Duration::from_nanos(6_597_222),
            ),
            ("seconds away", Duration::from_secs(3)),
        ] {
            let told = limit(left).expect("a deadline near enough to tell");
            assert_eq!(Duration::try_from(told).ok(), Some(left), "{case}");
        }
        assert_eq!(limit(Duration::MAX).map(|told| told.tv_sec), None);
    }

    /// Each source is told apart from the other, and a timeout from both.
    #[test]
    fn a_wait_tells_which_source_has_work() {
        let (server, server_end) = rustix::pipe::pipe().expect("a pipe");
        let (doorbell, doorbell_end) = rustix::pipe::pipe().expect("a pipe");
        let look = |server: &OwnedFd| {
            let ready = wait_for_work(server, false, &doorbell, Some(Duration::ZERO));
            let ready = ready.expect("the descriptors are polled");
            (ready.server, ready.doorbell)
        };
        assert_eq!(look(&server), (false, false));
        let (closed, _) = rustix::pipe::pipe().expect("a pipe");
        assert_eq!(
            look(&closed),
            (true, false),
            "a server that is gone is read, or the loop never hears of it"
        );
        rustix::io::write(&doorbell_end, b"!").expect("the doorbell rings");
        assert_eq!(look(&server), (false, true));
        rustix::io::write(&server_end, b"!").expect("the server writes");
        assert_eq!(look(&server), (true, true));
    }

    /// A signal ends the wait instead of starting its timeout again: under
    /// signals that keep coming the loop's deadline would never be reached.
    #[test]
    #[expect(
        unsafe_code,
        reason = "a signal is handled and sent to one thread through libc alone"
    )]
    fn a_signal_ends_the_wait() {
        extern "C" fn heard(_: libc::c_int) {}
        let handler: extern "C" fn(libc::c_int) = heard;
        // SAFETY: the handler does nothing, so it is safe in any thread at any
        // point, and nothing else of the test process uses `SIGUSR2`.
        let set = unsafe { libc::signal(libc::SIGUSR2, handler as libc::sighandler_t) };
        assert_ne!(set, libc::SIG_ERR, "the handler is set");

        let (server, _server_end) = rustix::pipe::pipe().expect("a pipe");
        let (doorbell, _doorbell_end) = rustix::pipe::pipe().expect("a pipe");
        let limit = Duration::from_secs(5);
        let started = Instant::now();
        let waiting =
            std::thread::spawn(move || wait_for_work(&server, false, &doorbell, Some(limit)));
        while !waiting.is_finished() && started.elapsed() < limit / 2 {
            // SAFETY: the thread is not joined yet, so its id is still its own.
            let sent = unsafe { libc::pthread_kill(waiting.as_pthread_t(), libc::SIGUSR2) };
            assert_eq!(sent, 0, "the signal is sent");
            hold_for(Duration::from_millis(5));
        }
        let ready = waiting.join().expect("the wait returns");
        assert_eq!(
            ready,
            Ok(Ready {
                server: false,
                doorbell: false
            })
        );
        assert!(
            started.elapsed() < limit / 2,
            "the wait began its timeout again: {:?}",
            started.elapsed()
        );
    }
}
