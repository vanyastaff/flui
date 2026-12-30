//! The way of a player's events from the thread it tells them on to the owner's.

use std::sync::Arc;

use flui_foundation::sync::CrossThreadMutex;
use flui_platform::capability::{CompletionSource, Resolver};

/// What a player told and the owner has not heard yet, in the order it was told in.
///
/// The player's thread does nothing but [put](Self::put) a letter in and wake the owner, once for
/// all that lie there: the owner reads them at a turn of its own.
pub(crate) struct Mail<T: Send>(Arc<CrossThreadMutex<Letters<T>>>);

struct Letters<T> {
    unread: Vec<T>,
    /// Wakes the owner; none while it is awake.
    bell: Option<Resolver<()>>,
}

impl<T: Send> Clone for Mail<T> {
    fn clone(&self) -> Self {
        Self(Arc::clone(&self.0))
    }
}

impl<T: Send> Default for Mail<T> {
    fn default() -> Self {
        Self(Arc::new(CrossThreadMutex::new(Letters {
            unread: Vec::new(),
            bell: None,
        })))
    }
}

impl<T: Send + 'static> Mail<T> {
    /// A letter for the owner, from any thread.
    pub(crate) fn put(&self, letter: T) {
        let bell = {
            let mut letters = self.0.lock();
            letters.unread.push(letter);
            letters.bell.take()
        };
        ring(bell);
    }

    /// Hands `read` all there is, at a turn of the owner's once there is something. For the next
    /// ones it is asked again.
    pub(crate) fn wait(&self, turns: &CompletionSource, mut read: impl FnMut(Vec<T>) + 'static) {
        let (rung, bell) = turns.pending();
        let mail = self.clone();
        rung.on_complete(move |rung| {
            if rung.is_ok() {
                let unread = std::mem::take(&mut mail.0.lock().unread);
                read(unread);
            }
        });
        let came_before = {
            let mut letters = self.0.lock();
            if letters.unread.is_empty() {
                letters.bell.replace(bell)
            } else {
                Some(bell)
            }
        };
        ring(came_before);
    }
}

impl<T: Send> Mail<T> {
    /// Nobody reads any more: what waits for a letter goes, with all it holds.
    pub(crate) fn close(&self) {
        let (bell, unread) = {
            let mut letters = self.0.lock();
            (letters.bell.take(), std::mem::take(&mut letters.unread))
        };
        drop((bell, unread));
    }
}

fn ring(bell: Option<Resolver<()>>) {
    if let Some(bell) = bell {
        // An owner that has retired reads no letters.
        let _ = bell.resolve(());
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use flui_platform::capability::{
        OwnerJob, OwnerPoster, OwnerRetired, OwnerScope, PendingCompletions,
    };

    use super::*;

    /// Red-check: what came before the owner waited rings no bell.
    /// ```diff
    /// src/mail.rs
    /// -                Some(bell)
    /// +                None
    /// ```
    #[test]
    fn the_owner_wakes_once_for_all_that_was_told() {
        let jobs = Arc::new(CrossThreadMutex::new(Vec::<OwnerJob>::new()));
        let queue = Arc::clone(&jobs);
        let poster = OwnerPoster::new(move |job| {
            queue.lock().push(job);
            Ok::<_, OwnerRetired>(())
        });
        let pending = PendingCompletions::new();
        let turns = CompletionSource::new(poster, pending.clone());
        let read = Rc::new(RefCell::new(Vec::new()));
        let mail = Mail::default();
        let wait = || {
            let read = Rc::clone(&read);
            mail.wait(&turns, move |letters| read.borrow_mut().push(letters));
        };
        let turn = || {
            let jobs = std::mem::take(&mut *jobs.lock());
            let count = jobs.len();
            for job in jobs {
                job.run(&OwnerScope::new(&pending));
            }
            count
        };

        wait();
        let theirs = mail.clone();
        let told = std::thread::spawn(move || (1..=3).for_each(|letter| theirs.put(letter)));
        told.join().expect("the player's thread");
        assert_eq!(turn(), 1);
        assert_eq!(*read.borrow(), [[1, 2, 3]]);

        mail.put(4);
        assert_eq!(turn(), 0, "nobody waits");
        wait();
        assert_eq!(turn(), 1);
        assert_eq!(*read.borrow(), [vec![1, 2, 3], vec![4]]);
        assert_eq!(turn(), 0);

        wait();
        assert_eq!(Rc::strong_count(&read), 2, "the one that waits has it");
        mail.close();
        turn();
        assert_eq!(Rc::strong_count(&read), 1);
        assert_eq!(read.borrow().len(), 2, "and it has read nothing");
    }
}
