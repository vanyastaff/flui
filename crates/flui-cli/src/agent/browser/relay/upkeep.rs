//! The relay's upkeep of the page connections it let go of: each is closed in the page, if the
//! page has not ended it, and released, one command at a time. No client waits on these
//! commands, so they wait in a queue of their own and run once per turn of the relay, together
//! no longer than [`super::super::HOUSEKEEPING_TIMEOUT`]: a page that does not answer holds the
//! relay's one thread that long, not a full command's wait per command.
//!
//! A command the page does not answer in time is not made again: it is on the link, and the
//! page runs it late or with the document's end. A release the page never runs leaves its
//! object to the document's end. At most [`MAX_CHORES`] commands wait: a newer one gives up the
//! oldest release, or the oldest close while none is left, since a close given up leaves its
//! connection open in the page.

use std::collections::VecDeque;
use std::time::Instant;

use super::super::{BrowserLink, CLOSE_FUNCTION, LinkError, Remote};

/// The most commands waiting at once: a newer one gives up the oldest release, or close.
pub(in super::super) const MAX_CHORES: usize = 256;

/// One command the relay owes the page for a connection it let go of.
#[derive(Debug)]
enum Chore {
    /// Ends the connection `remote` holds, which the relay knows by `id`.
    Close { remote: Remote, id: u64 },
    /// Lets the page drop `remote`.
    Release(Remote),
}

/// The commands the relay owes the page, oldest first.
#[derive(Debug, Default)]
pub(super) struct Upkeep {
    chores: VecDeque<Chore>,
}

impl Upkeep {
    /// Owes the close of the connection `remote` holds, known as `id`. A release of `remote`
    /// owed later runs after it.
    pub(super) fn close(&mut self, remote: Remote, id: u64) {
        self.push(Chore::Close { remote, id });
    }

    /// Owes the release of `remote`.
    pub(super) fn release(&mut self, remote: Remote) {
        self.push(Chore::Release(remote));
    }

    fn push(&mut self, chore: Chore) {
        if self.chores.len() >= MAX_CHORES {
            // A release given up leaves an object to the document's end, a close given up a
            // connection open in the page with nothing left to close it: releases go first.
            let given_up = match self
                .chores
                .iter()
                .position(|owed| matches!(owed, Chore::Release(_)))
            {
                Some(at) => self.chores.remove(at),
                None => self.chores.pop_front(),
            };
            if given_up.is_some() {
                crate::ui::debug(
                    "the relay owes the page too many closes and releases; gave up one",
                );
            }
        }
        self.chores.push_back(chore);
    }

    /// Makes the commands owed, oldest first, as far as `deadline` allows: what does not fit
    /// waits for the next call. Each command is made once, answered or not.
    ///
    /// # Errors
    ///
    /// [`LinkError::Gone`] once the browser or the tab went: nothing is owed any more.
    pub(super) fn run(
        &mut self,
        link: &mut dyn BrowserLink,
        deadline: Instant,
    ) -> Result<(), LinkError> {
        while Instant::now() < deadline {
            let Some(chore) = self.chores.pop_front() else {
                return Ok(());
            };
            let made = match chore {
                Chore::Close { remote, id } => {
                    link.call_on(&remote, CLOSE_FUNCTION, &[&id.to_string()], deadline)
                }
                Chore::Release(remote) => link.release(remote, deadline),
            };
            if let Err(LinkError::Gone(why)) = made {
                self.chores.clear();
                return Err(LinkError::Gone(why));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::hold::hold_for;
    use std::time::{Duration, Instant};

    use super::super::super::{BrowserLink, CLOSE_FUNCTION, LinkError, LinkEvent, Remote};
    use super::{MAX_CHORES, Upkeep};

    /// A tab that records the commands it is given; each blocks until its deadline while
    /// `blocks` is set, as a page that does not answer does.
    #[derive(Default)]
    struct Recorder {
        made: Vec<String>,
        blocks: bool,
        gone: bool,
    }

    impl Recorder {
        fn answer(&mut self, made: String, deadline: Instant) -> Result<(), LinkError> {
            self.made.push(made);
            if self.gone {
                return Err(LinkError::Gone("the test closed the browser".into()));
            }
            if self.blocks {
                hold_for(deadline.saturating_duration_since(Instant::now()));
                return Err(LinkError::Timeout);
            }
            Ok(())
        }
    }

    impl BrowserLink for Recorder {
        fn open(&mut self, _preload: &str, _url: &str) -> Result<(), LinkError> {
            Ok(())
        }

        fn call(
            &mut self,
            _function: &str,
            _args: &[&str],
            _deadline: Instant,
        ) -> Result<Option<Remote>, LinkError> {
            Ok(None)
        }

        fn call_on(
            &mut self,
            remote: &Remote,
            function: &str,
            args: &[&str],
            deadline: Instant,
        ) -> Result<(), LinkError> {
            assert_eq!(function, CLOSE_FUNCTION);
            assert_eq!(args, [remote.0.as_str()], "a close names its connection");
            self.answer(format!("close {}", remote.0), deadline)
        }

        fn release(&mut self, remote: Remote, deadline: Instant) -> Result<(), LinkError> {
            self.answer(format!("release {}", remote.0), deadline)
        }

        fn next_event(&mut self, _deadline: Instant) -> Result<Option<LinkEvent>, LinkError> {
            Ok(None)
        }
    }

    /// `n` closed and released: what letting go of an open connection owes.
    fn let_go(upkeep: &mut Upkeep, n: u64) {
        upkeep.close(Remote(n.to_string()), n);
        upkeep.release(Remote(n.to_string()));
    }

    /// The commands owed run in order, each once, within one deadline for all: what does not fit
    /// waits for the next call. Fails if each command is given a wait of its own, which holds
    /// the relay a wait per command while a page does not answer.
    #[test]
    fn the_commands_owed_share_one_deadline() {
        let mut upkeep = Upkeep::default();
        let_go(&mut upkeep, 1);
        let_go(&mut upkeep, 2);
        let mut tab = Recorder {
            blocks: true,
            ..Recorder::default()
        };
        let wait = Duration::from_millis(50);
        let started = Instant::now();
        upkeep
            .run(&mut tab, started + wait)
            .expect("the browser is there");
        assert!(started.elapsed() < wait * 3, "took {:?}", started.elapsed());
        assert_eq!(tab.made, ["close 1"], "the rest waits");
        tab.blocks = false;
        upkeep
            .run(&mut tab, Instant::now() + wait)
            .expect("the browser is there");
        assert_eq!(tab.made, ["close 1", "release 1", "close 2", "release 2"]);
        upkeep
            .run(&mut tab, Instant::now() + wait)
            .expect("the browser is there");
        assert_eq!(tab.made.len(), 4, "each made once");
    }

    /// Past the bound, the oldest release is given up before any close. Fails if a close is
    /// given up while its connection's release stays: the connection is left open in the page
    /// with nothing to close it.
    #[test]
    fn past_the_bound_a_release_goes_before_a_close() {
        let mut upkeep = Upkeep::default();
        let pairs = u64::try_from(MAX_CHORES / 2).expect("BUG: a small bound");
        for n in 0..pairs {
            let_go(&mut upkeep, n);
        }
        let_go(&mut upkeep, pairs);
        let mut tab = Recorder::default();
        upkeep
            .run(&mut tab, Instant::now() + Duration::from_secs(10))
            .expect("the browser is there");
        assert_eq!(tab.made.len(), MAX_CHORES, "bounded");
        let closed = tab
            .made
            .iter()
            .filter(|made| made.starts_with("close"))
            .count();
        assert_eq!(
            closed,
            usize::try_from(pairs + 1).expect("BUG: a small count"),
            "every close kept"
        );
        assert!(
            !tab.made.contains(&"release 0".to_owned()),
            "the oldest release went"
        );
    }

    /// The browser going ends the upkeep: nothing is owed to a link that is gone. Fails if the
    /// commands left are kept for a link that answers none of them.
    #[test]
    fn a_browser_gone_drops_what_is_owed() {
        let mut upkeep = Upkeep::default();
        let_go(&mut upkeep, 1);
        let_go(&mut upkeep, 2);
        let mut tab = Recorder {
            gone: true,
            ..Recorder::default()
        };
        assert!(matches!(
            upkeep.run(&mut tab, Instant::now() + Duration::from_secs(10)),
            Err(LinkError::Gone(_))
        ));
        tab.gone = false;
        upkeep
            .run(&mut tab, Instant::now() + Duration::from_secs(10))
            .expect("the browser is there");
        assert_eq!(tab.made, ["close 1"], "nothing after the first");
    }
}
