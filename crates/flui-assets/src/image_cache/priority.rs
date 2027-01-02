//! [`LoadPriority`] and [`SharedPriority`]: the level a caller's image loads
//! wait at for their slots, and the handle that changes it while they wait
//! (ADR-0431).
//!
//! Each subscriber of a load casts one [`Vote`]: visible or prefetch, as its
//! priority says now. A load waits at the visible level while one or more of
//! its subscribers vote visible ([`Rank`](super::ordered_slots::Rank)), so
//! one caller that demotes its request never demotes a load another caller
//! still shows. A subscriber given no priority votes visible for as long as it
//! waits, which keeps the admission order of a cache whose callers name none.
//!
//! A priority keeps a weak link to each vote cast under it. Setting it
//! recounts those votes under its lock and then moves each load whose rank
//! changed in both slot queues, outside it; a vote's drop takes its count back
//! under the same lock. The lock order is the cache's lock, then a priority's;
//! a priority's lock is never held while the cache's or a queue's is taken.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};

use flui_foundation::sync::CrossThreadMutex;

use super::loads::{DecodedImages, LoadTicket};

/// The level an image load waits at for its load and decode slots.
///
/// Within a level, loads are served in the order the cache admitted them; a
/// visible load is served before every prefetch load. A slot already held is
/// never taken back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum LoadPriority {
    /// Shown in the viewport now. The level of a request that names no
    /// priority.
    #[default]
    Visible,
    /// Laid out ahead of or behind the viewport, or asked for before it is
    /// shown.
    Prefetch,
}

/// The [`LoadPriority`] a caller's loads wait at, shared with the cache so
/// that a change reaches the loads still waiting.
///
/// Given to a load through [`LoadServices::priority`](super::LoadServices::priority).
/// Clones share one level: an `Image` widget keeps one for every load it
/// starts, and sets it to [`LoadPriority::Visible`] once its image is painted.
///
/// ```
/// use flui_assets::{LoadPriority, LoadServices, SharedPriority};
///
/// let priority = SharedPriority::new(LoadPriority::Prefetch);
/// let services = LoadServices::new().priority(priority.clone());
/// // Later, when the image scrolls into view:
/// priority.set(LoadPriority::Visible);
/// # drop(services);
/// ```
#[derive(Clone)]
pub struct SharedPriority {
    state: Arc<CrossThreadMutex<PriorityState>>,
}

struct PriorityState {
    level: LoadPriority,
    /// The votes cast under this priority; a dead link is pruned at the next
    /// vote or change.
    votes: Vec<Weak<Vote>>,
}

impl SharedPriority {
    /// A priority at `level`.
    #[must_use]
    pub fn new(level: LoadPriority) -> Self {
        Self {
            state: Arc::new(CrossThreadMutex::new(PriorityState {
                level,
                votes: Vec::new(),
            })),
        }
    }

    /// Moves every load still waiting under this priority to `level`, and
    /// every load admitted under it later.
    ///
    /// A load another subscriber votes visible for stays visible.
    pub fn set(&self, level: LoadPriority) {
        let visible = level == LoadPriority::Visible;
        // Upgraded under the lock and dropped after it: the last strong
        // reference to a vote may be this one, and a vote's drop takes the
        // lock.
        let (inline, overflow) = {
            let mut state = self.state.lock();
            if state.level == level {
                return;
            }
            state.level = level;
            let mut inline: [Option<(Arc<Vote>, bool)>; 2] = [None, None];
            let mut inline_len = 0;
            let mut overflow: Vec<(Arc<Vote>, bool)> = Vec::new();
            state.votes.retain(|weak| match weak.upgrade() {
                Some(vote) if !vote.ticket.is_ended() => {
                    let moved = vote.count(visible);
                    if inline_len < inline.len() {
                        inline[inline_len] = Some((vote, moved));
                        inline_len += 1;
                    } else {
                        overflow.push((vote, moved));
                    }
                    true
                }
                _ => false,
            });
            (inline, overflow)
        };
        for (vote, moved) in inline.iter().flatten().chain(overflow.iter()) {
            if *moved && !vote.ticket.is_ended() {
                vote.images.reprioritize(&vote.ticket);
            }
        }
    }

    /// Casts a vote for `ticket` at this priority's level.
    pub(super) fn vote(&self, ticket: &Arc<LoadTicket>, images: &Arc<DecodedImages>) -> Arc<Vote> {
        let mut state = self.state.lock();
        let visible = state.level == LoadPriority::Visible;
        if visible {
            ticket.rank.raise();
        }
        let vote = Arc::new(Vote {
            ticket: Arc::clone(ticket),
            images: Arc::clone(images),
            counted: AtomicBool::new(visible),
            priority: Some(Arc::clone(&self.state)),
        });
        if state.votes.len() == state.votes.capacity() {
            state.votes.retain(|weak| weak.strong_count() > 0);
        }
        state.votes.push(Arc::downgrade(&vote));
        vote
    }
}

impl std::fmt::Debug for SharedPriority {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Read under the lock and written after it: the formatter's writer
        // is the caller's code.
        let level = self.state.lock().level;
        f.debug_struct("SharedPriority")
            .field("level", &level)
            .finish_non_exhaustive()
    }
}

/// One subscriber's vote for the level of the load it waits on. Dropping it
/// takes its count back and moves the load if that changed its level.
pub(super) struct Vote {
    ticket: Arc<LoadTicket>,
    images: Arc<DecodedImages>,
    /// Whether this vote counts in the ticket's rank. Read and written under
    /// the priority's lock; a vote with no priority counts from its cast to
    /// its drop.
    counted: AtomicBool,
    /// `None` for a subscriber given no priority.
    priority: Option<Arc<CrossThreadMutex<PriorityState>>>,
}

impl Vote {
    /// The vote of a subscriber given no priority: visible while it waits.
    pub(super) fn visible(ticket: &Arc<LoadTicket>, images: &Arc<DecodedImages>) -> Arc<Self> {
        ticket.rank.raise();
        Arc::new(Self {
            ticket: Arc::clone(ticket),
            images: Arc::clone(images),
            counted: AtomicBool::new(true),
            priority: None,
        })
    }

    /// Counts this vote as visible or not, under its priority's lock; whether
    /// the count changed.
    fn count(&self, visible: bool) -> bool {
        if self.counted.swap(visible, Ordering::AcqRel) == visible {
            return false;
        }
        if visible {
            self.ticket.rank.raise();
        } else {
            self.ticket.rank.lower();
        }
        true
    }
}

impl Drop for Vote {
    fn drop(&mut self) {
        if self.ticket.is_ended() {
            return;
        }
        let lowered = match &self.priority {
            Some(priority) => {
                let _state = priority.lock();
                self.count(false)
            }
            None => self.count(false),
        };
        if lowered && !self.ticket.is_ended() {
            self.images.reprioritize(&self.ticket);
        }
    }
}
