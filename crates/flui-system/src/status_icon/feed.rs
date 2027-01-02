//! What a status area tells of one icon, from any thread, and the queue it waits
//! in until the application asks.

use std::collections::VecDeque;
use std::fmt;
use std::sync::Arc;
use std::task::Waker;

use flui_foundation::sync::CrossThreadMutex;
use flui_platform::capability::{ForwardToken, Reachable};
use flui_platform::menu::{MenuEntryId, MenuPicture};
use web_time::Instant;

use super::{Presence, StatusError};

/// Where a [`StatusArea`](super::StatusArea) tells what happens to one icon.
///
/// Cheap to clone, and callable from any thread. No call waits for the
/// application.
#[derive(Clone)]
pub struct StatusFeed(Arc<CrossThreadMutex<State>>);

/// One choice, as the system tells it.
pub(crate) enum ChoiceReport {
    Chosen {
        id: MenuEntryId,
        token: Option<ForwardToken>,
        at: Instant,
        /// The menu as it was open then: the user chose from that, and it may have
        /// closed since.
        open: Option<MenuPicture>,
    },
    /// So many choices found the queue full.
    Missed(u32),
}

struct State {
    choice_reports: VecDeque<ChoiceReport>,
    /// Where the icon is, until the application heard it.
    presence: Option<Presence>,
    /// The picture of the menu that is open now.
    open: Option<MenuPicture>,
    ended: Option<StatusError>,
    /// The application's own way back to its windows; none once the item is gone.
    reachable: Option<Arc<Reachable>>,
    waker: Option<Waker>,
}

impl StatusFeed {
    /// How many choices wait for an application that does not ask for them.
    pub const MAX_WAITING: usize = 32;

    pub(super) fn new(reachable: Reachable) -> Self {
        Self(Arc::new(CrossThreadMutex::new(State {
            choice_reports: VecDeque::new(),
            presence: None,
            open: None,
            ended: None,
            reachable: Some(Arc::new(reachable)),
            waker: None,
        })))
    }

    /// The feed of an icon in no application.
    #[cfg(test)]
    pub(crate) fn for_test() -> Self {
        Self::new(flui_platform::capability::WayBack::default().reachable())
    }

    /// Whether both tell of the same icon.
    #[cfg(windows)]
    pub(crate) fn is_same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    /// The user chose the entry `id`, or pressed an icon whose default command it
    /// is. `token` is what the desktop gave for a window of the application to come
    /// to the front.
    pub fn chosen(&self, id: MenuEntryId, token: Option<ForwardToken>) {
        self.tell(|state| {
            if state.choice_reports.len() < Self::MAX_WAITING {
                state.choice_reports.push_back(ChoiceReport::Chosen {
                    id,
                    token,
                    at: Instant::now(),
                    open: state.open.clone(),
                });
            } else if let Some(ChoiceReport::Missed(missed)) = state.choice_reports.back_mut() {
                *missed = missed.saturating_add(1);
            } else {
                state.choice_reports.push_back(ChoiceReport::Missed(1));
            }
        });
    }

    /// The icon is there, or is not.
    pub fn presence(&self, presence: Presence) {
        let reachable = self.tell(|state| {
            state.presence = Some(presence);
            state.reachable.clone()
        });
        // The host hears of it outside the lock.
        if let Some(reachable) = reachable {
            reachable.set(!matches!(presence, Presence::Absent));
        }
    }

    /// The menu opened and shows `picture` until [`closed`](Self::closed), whatever
    /// the application changes meanwhile. For a system whose open menu takes no
    /// change.
    pub fn opened(&self, picture: MenuPicture) {
        let before = self.0.lock().open.replace(picture);
        drop(before);
    }

    /// The menu closed. A choice made in it is told before this.
    pub fn closed(&self) {
        let before = self.0.lock().open.take();
        drop(before);
    }

    /// The system took the icon away for good.
    pub fn end(&self, error: StatusError) {
        let reachable = self.tell(|state| {
            state.ended.get_or_insert(error);
            state.reachable.take()
        });
        drop(reachable);
    }

    /// Change the state, unless the icon ended, and wake whoever waits for it with
    /// the lock released: a waker is the application's code.
    fn tell<R: Default>(&self, change: impl FnOnce(&mut State) -> R) -> R {
        let (result, waker) = {
            let mut state = self.0.lock();
            if state.ended.is_some() || state.reachable.is_none() {
                return R::default();
            }
            (change(&mut state), state.waker.take())
        };
        if let Some(waker) = waker {
            waker.wake();
        }
        result
    }

    /// Wake `waker` once something is told.
    pub(super) fn wake_by(&self, waker: &Waker) {
        // Cloned and dropped outside the lock.
        let waker = waker.clone();
        let before = self.0.lock().waker.replace(waker);
        drop(before);
    }

    /// What was chosen since this was asked last, and the picture of the menu that
    /// is open now: both as they were at one moment.
    pub(crate) fn take(&self) -> (VecDeque<ChoiceReport>, Option<MenuPicture>) {
        let mut state = self.0.lock();
        (
            std::mem::take(&mut state.choice_reports),
            state.open.clone(),
        )
    }

    pub(crate) fn take_presence(&self) -> Option<Presence> {
        self.0.lock().presence.take()
    }

    pub(crate) fn ended(&self) -> Option<StatusError> {
        self.0.lock().ended
    }

    /// The item is gone: what is told from here on reaches nobody, and the icon is
    /// no way back to the application any more.
    pub(super) fn close(&self) {
        let (reachable, waker, choice_reports) = {
            let mut state = self.0.lock();
            (
                state.reachable.take(),
                state.waker.take(),
                std::mem::take(&mut state.choice_reports),
            )
        };
        drop((reachable, waker, choice_reports));
    }
}

impl fmt::Debug for StatusFeed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StatusFeed").finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use flui_platform::menu::{Menu, MenuCommand, MenuEntry, MenuTable};

    use super::*;

    /// An application that never asks holds a bounded number of choices, and hears how
    /// many came to nothing.
    #[test]
    fn choices_nobody_asks_for_are_counted_not_kept() {
        let entry = MenuEntry::from(MenuCommand::new("Open", 1));
        let menu = Menu::try_new([entry]).expect("well formed");
        let id = MenuTable::new().draw(&menu).expect("ids left").entries()[0].id;
        let feed = StatusFeed::for_test();
        for _ in 0..StatusFeed::MAX_WAITING + 5 {
            feed.chosen(id, None);
        }
        let state = feed.0.lock();
        assert_eq!(state.choice_reports.len(), StatusFeed::MAX_WAITING + 1);
        assert!(matches!(
            state.choice_reports.back(),
            Some(ChoiceReport::Missed(5))
        ));
    }
}
