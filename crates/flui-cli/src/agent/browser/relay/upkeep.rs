//! The relay's upkeep of the page connections it let go of: each is closed in the page, if the
//! page has not ended it, and released, one command at a time. No client waits on these
//! commands, so they wait in a queue of their own and run once per turn of the relay, together
//! no longer than [`super::super::HOUSEKEEPING_TIMEOUT`]: a page that does not answer holds the
//! relay's one thread that long, not a full command's wait per command.
//!
//! A command the page does not answer in time is not made again: it is on the link, and the
//! page runs it late or with the document's end. A release the page never runs leaves its
//! object to the document's end. At most [`MAX_CHORES`] commands wait, the oldest given up for a
//! newer one.

use std::collections::VecDeque;
use std::time::Instant;

use super::super::{BrowserLink, CLOSE_FUNCTION, LinkError, Remote};

/// The most commands waiting at once: a newer one gives up the oldest.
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
        if self.chores.len() >= MAX_CHORES && self.chores.pop_front().is_some() {
            crate::ui::debug("the relay owes the page too many closes and releases; gave up one");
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
