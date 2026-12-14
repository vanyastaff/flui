//! The loop's window table: one record per window opened through
//! [`Windows`](super::Windows), and every rule of ADR-0446 over them.
//!
//! Each record is shared by the table, while its window is opening or open,
//! and by its [`OpenWindow`](super::OpenWindow), while the opener keeps it.
//! Every transition commits the record first and runs what it owes (a host
//! call, a waker, the destructor of a replaced value) after the borrow is
//! released (ADR-0287), so a host that answers synchronously, or user code
//! that opens or drops windows from inside a call, finds every record
//! committed and unborrowed.

use std::cell::RefCell;
use std::fmt;
use std::num::NonZeroU64;
use std::rc::Rc;
use std::task::Waker;

use flui_foundation::panic::{FirstPanic, Outbox, catch, commit};
use flui_foundation::{IdMint, PresentationAddress};

use super::{NewWindow, OpenError, OpenState, OpenTicket, Release, WindowHost};
use crate::view::BoxedView;
use crate::window_handle::WindowHandle;

/// Who keeps a window: its opener, or the loop once the opener let it go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Keeper {
    /// The [`OpenWindow`](super::OpenWindow) that opened it.
    Opener,
    /// The loop, until the window closes.
    Loop,
    /// The loop, which asks the window to close once it is open: its opener
    /// let it go while it was installing.
    LoopAskingClose,
    /// The loop, which closes the window without asking once it is open.
    LoopClosingNow,
}

/// One admitted open.
pub(super) struct Entry {
    pub(super) ticket: OpenTicket,
    pub(super) record: RefCell<Record>,
}

/// The state of one admitted open.
pub(super) struct Record {
    pub(super) state: OpenState,
    pub(super) keeper: Keeper,
    /// The window's address, while it is open.
    pub(super) address: Option<PresentationAddress>,
    /// The window's handle, while it is open.
    pub(super) handle: Option<WindowHandle>,
    /// How many times `state` changed: an `OpenChanged` taken at a lower
    /// count is resolved.
    pub(super) changes: u64,
    /// The wakers of pending `OpenChanged` futures, each under the id its
    /// future registered with: at most one per live future.
    waiters: Vec<(NonZeroU64, Waker)>,
    waiter_ids: IdMint<NonZeroU64>,
}

impl Entry {
    fn opening(ticket: OpenTicket) -> Self {
        Self {
            ticket,
            record: RefCell::new(Record {
                state: OpenState::Opening,
                keeper: Keeper::Opener,
                address: None,
                handle: None,
                changes: 0,
                waiters: Vec::new(),
                waiter_ids: IdMint::new(),
            }),
        }
    }
}

impl Record {
    /// Move to `state` and queue the wakers of every future waiting on a
    /// change; the replaced state, whose error may run user code when it
    /// drops, is released after the borrow.
    fn set_state(&mut self, state: OpenState, outbox: &mut Outbox) {
        let previous = std::mem::replace(&mut self.state, state);
        outbox.release(previous);
        self.changes = self
            .changes
            .checked_add(1)
            .expect("BUG: an open window's state changed 2^64 times");
        for (_, waker) in self.waiters.drain(..) {
            outbox.wake(waker);
        }
    }

    /// Whether the future registered as `waiter` waits with a waker that
    /// wakes the same task as `waker`.
    pub(super) fn waits_with(&self, waiter: Option<NonZeroU64>, waker: &Waker) -> bool {
        waiter.is_some_and(|id| {
            self.waiters
                .iter()
                .any(|(registered, known)| *registered == id && known.will_wake(waker))
        })
    }

    /// Register `waker` for the future registered as `waiter`, replacing its
    /// earlier waker, and return the future's id.
    pub(super) fn wait(
        &mut self,
        waiter: Option<NonZeroU64>,
        waker: Waker,
        outbox: &mut Outbox,
    ) -> NonZeroU64 {
        if let Some(id) = waiter
            && let Some(slot) = self
                .waiters
                .iter_mut()
                .find(|(registered, _)| *registered == id)
        {
            outbox.release(std::mem::replace(&mut slot.1, waker));
            return id;
        }
        let id = self
            .waiter_ids
            .next()
            .expect("BUG: an open window registered 2^64 waiters");
        self.waiters.push((id, waker));
        id
    }

    /// Forget the waker of the future registered as `waiter`.
    pub(super) fn stop_waiting(&mut self, waiter: NonZeroU64, outbox: &mut Outbox) {
        if let Some(index) = self
            .waiters
            .iter()
            .position(|(registered, _)| *registered == waiter)
        {
            outbox.release(self.waiters.remove(index));
        }
    }
}

impl Release {
    fn carry_out(self, host: &dyn WindowHost, address: PresentationAddress) {
        match self {
            Self::Ask => host.ask_close(address),
            Self::Now => host.close_now(address),
        }
    }
}

/// The loop's table of the windows opened through
/// [`Windows`](super::Windows), and the rules over them (ADR-0446).
///
/// A host keeps it in an `Rc`, hands [`Windows::new`](super::Windows::new)
/// to the code that may open windows, and answers each admitted open through
/// [`installed`](Self::installed) or [`failed`](Self::failed), and each close
/// through [`closed`](Self::closed), on the owner thread. It holds a record
/// while its window is opening or open, at most [`Self::MAX_OPEN`] of them,
/// whether the opener keeps the window or let it go; a window that failed or
/// closed leaves the table at once. Dropping the table, when the loop shuts
/// down, ends every record: an open still pending fails with
/// [`OpenError::LoopGone`] and an open window reads as closed.
pub struct WindowTable {
    host: Rc<dyn WindowHost>,
    tickets: IdMint<NonZeroU64>,
    /// The records of the windows opening or open.
    entries: RefCell<Vec<Rc<Entry>>>,
}

impl fmt::Debug for WindowTable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WindowTable")
            .field("len", &self.len())
            .finish_non_exhaustive()
    }
}

impl WindowTable {
    /// The most windows opening or open at once: past it an open is
    /// [`OpenError::TooMany`], so a window whose root opens another does not
    /// open without end.
    pub const MAX_OPEN: usize = 64;

    /// A table whose windows `host` creates and destroys.
    #[must_use]
    pub fn new(host: Rc<dyn WindowHost>) -> Self {
        Self {
            host,
            tickets: IdMint::new(),
            entries: RefCell::new(Vec::new()),
        }
    }

    /// How many windows are opening or open, whether their openers keep them
    /// or let them go.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.borrow().len()
    }

    /// Whether no window is opening or open.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.borrow().is_empty()
    }

    /// The host installed the window of `ticket` at `address`: it is on
    /// screen with its root mounted. A window whose opener let it go while it
    /// was installing is closed at once, as that opener asked.
    ///
    /// A `ticket` the table holds no open record of (an open cancelled, or
    /// one that already failed) names a window nothing owns: it is closed
    /// without asking.
    pub fn installed(
        &self,
        ticket: OpenTicket,
        address: PresentationAddress,
        handle: WindowHandle,
    ) {
        let Some(entry) = self.find(|entry| entry.ticket == ticket) else {
            drop(handle);
            self.host.close_now(address);
            return;
        };
        let host = Rc::clone(&self.host);
        commit(&entry.record, |record, outbox| {
            if !matches!(record.state, OpenState::Opening) {
                outbox.release(handle);
                return;
            }
            record.address = Some(address);
            record.handle = Some(handle);
            record.set_state(OpenState::Open, outbox);
            let release = match record.keeper {
                Keeper::LoopAskingClose => Release::Ask,
                Keeper::LoopClosingNow => Release::Now,
                Keeper::Opener | Keeper::Loop => return,
            };
            record.keeper = Keeper::Loop;
            outbox.call(move || release.carry_out(&*host, address));
        });
    }

    /// The open of `ticket` failed with `error`; its record leaves the table.
    /// Ignored for a ticket the table holds no pending open of.
    pub fn failed(&self, ticket: OpenTicket, error: OpenError) {
        let Some(entry) = self.find(|entry| entry.ticket == ticket) else {
            return;
        };
        commit(&entry.record, |record, outbox| {
            if !matches!(record.state, OpenState::Opening) {
                outbox.release(error);
                return;
            }
            self.unlist(&entry, outbox);
            record.set_state(OpenState::Failed(error), outbox);
        });
    }

    /// The window at `address` closed; its record leaves the table. Ignored
    /// for an address no open window of the table has.
    pub fn closed(&self, address: PresentationAddress) {
        let Some(entry) = self.find(|entry| entry.record.borrow().address == Some(address)) else {
            return;
        };
        commit(&entry.record, |record, outbox| {
            self.unlist(&entry, outbox);
            record.address = None;
            if let Some(handle) = record.handle.take() {
                outbox.release(handle);
            }
            record.set_state(OpenState::Closed, outbox);
        });
    }

    /// Admit an open: record it, then hand it to the host.
    pub(super) fn admit(&self, window: NewWindow, root: BoxedView) -> Result<Rc<Entry>, OpenError> {
        let entry = {
            let mut entries = self.entries.borrow_mut();
            if entries.len() >= Self::MAX_OPEN {
                return Err(OpenError::TooMany);
            }
            let ticket = OpenTicket(
                self.tickets
                    .next()
                    .expect("BUG: a window table admitted 2^64 opens"),
            );
            let entry = Rc::new(Entry::opening(ticket));
            entries.push(Rc::clone(&entry));
            entry
        };
        // Recorded before the host is called, so a host that installs or
        // fails the window from inside `open` finds its record.
        match catch(|| self.host.open(entry.ticket, window, root)) {
            Ok(Ok(())) => Ok(entry),
            Ok(Err(error)) => {
                self.refuse(&entry);
                Err(error)
            }
            Err(caught) => {
                let mut first = FirstPanic::from(caught);
                first.contain(|| self.refuse(&entry));
                first
                    .into_caught()
                    .expect("BUG: the host's panic is held first")
                    .raise()
            }
        }
    }

    /// Remove the record of an open the host refused at admission. A window
    /// the host installed before refusing has no owner, so it is closed
    /// without asking.
    fn refuse(&self, entry: &Rc<Entry>) {
        let host = Rc::clone(&self.host);
        commit(&entry.record, |record, outbox| {
            self.unlist(entry, outbox);
            record.keeper = Keeper::Loop;
            if let Some(address) = record.address.take() {
                outbox.call(move || host.close_now(address));
            }
            if let Some(handle) = record.handle.take() {
                outbox.release(handle);
            }
            record.set_state(OpenState::Closed, outbox);
        });
    }

    /// The opener of `entry` lets its window go: cancel the open if its
    /// installation had not begun, close the window once it is open if it
    /// had, close it now if it is open, and hand the window to the loop.
    pub(super) fn let_go(&self, entry: &Rc<Entry>, release: Release) {
        let opening = {
            let record = entry.record.borrow();
            if record.keeper != Keeper::Opener {
                return;
            }
            matches!(record.state, OpenState::Opening)
        };
        let mut first = FirstPanic::new();
        // A host that panics while cancelling has not cancelled: the open
        // stays owed, and its window closes once it is open.
        let cancelled = opening
            && first
                .contain(|| self.host.cancel(entry.ticket))
                .unwrap_or(false);
        first.contain(|| self.hand_over(entry, cancelled, release));
        first.resume();
    }

    /// The second half of [`Self::let_go`], once the host answered the
    /// cancel. The host may have installed or failed the window from inside
    /// `cancel`, so the state is read again here.
    fn hand_over(&self, entry: &Rc<Entry>, cancelled: bool, release: Release) {
        let host = Rc::clone(&self.host);
        commit(&entry.record, |record, outbox| {
            if record.keeper != Keeper::Opener {
                return;
            }
            record.keeper = Keeper::Loop;
            match record.state {
                OpenState::Opening if cancelled => {
                    self.unlist(entry, outbox);
                    record.set_state(OpenState::Closed, outbox);
                }
                OpenState::Opening => {
                    record.keeper = match release {
                        Release::Ask => Keeper::LoopAskingClose,
                        Release::Now => Keeper::LoopClosingNow,
                    };
                }
                OpenState::Open => {
                    let address = record
                        .address
                        .expect("BUG: an open window's record holds its address");
                    outbox.call(move || release.carry_out(&*host, address));
                }
                OpenState::Failed(_) | OpenState::Closed => {}
            }
        });
    }

    fn find(&self, matches: impl Fn(&Entry) -> bool) -> Option<Rc<Entry>> {
        self.entries
            .borrow()
            .iter()
            .find(|entry| matches(entry))
            .cloned()
    }

    /// Take `entry` out of the table; the table's reference is released
    /// after the borrow, since the record's last reference drops its wakers.
    fn unlist(&self, entry: &Rc<Entry>, outbox: &mut Outbox) {
        let mut entries = self.entries.borrow_mut();
        if let Some(index) = entries.iter().position(|listed| Rc::ptr_eq(listed, entry)) {
            outbox.release(entries.remove(index));
        }
    }
}

impl Drop for WindowTable {
    fn drop(&mut self) {
        let entries = std::mem::take(self.entries.get_mut());
        let mut first = FirstPanic::new();
        for entry in entries {
            first.contain(|| {
                commit(&entry.record, |record, outbox| {
                    let ended = match record.state {
                        OpenState::Opening => OpenState::Failed(OpenError::LoopGone),
                        OpenState::Open => OpenState::Closed,
                        OpenState::Failed(_) | OpenState::Closed => return,
                    };
                    record.address = None;
                    if let Some(handle) = record.handle.take() {
                        outbox.release(handle);
                    }
                    record.set_state(ended, outbox);
                });
            });
            first.retire(entry);
        }
        first.resume();
    }
}
