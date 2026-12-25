//! What a host that mirrors one field does with a request to serve another
//! field, or to end a field's composition.
//!
//! Android's view, the browser's surface, AppKit's and UIKit's client and a
//! Linux text-input object each hold a copy of the focused field for the
//! platform's input method. How the platform is told differs, and is the
//! host's own ([`MirrorHost`]). When a request runs, what becomes of the
//! composition a field loses its focus with, and what a panic in application
//! code leaves behind do not, and are this module's:
//!
//! - A request made while the host is inside a call into a store waits until the
//!   outermost call returns, and runs in the order it was made.
//! - A field that loses the input method keeps no composing range: what it
//!   composed is committed in place, after its observer is gone, so nothing is
//!   written back to the platform for a field it no longer shows.
//! - A field tells the platform of itself only while it has the focus, also from a
//!   grant its store held back (`ServedField`).
//! - A request accepted is answered. One whose predecessor panics still runs, and
//!   a completion accepted before the window closed is still asked of its store; the first
//!   panic resumes once the queue is empty.
//!
//! TSF serves several documents to one text service, and keeps an algorithm of
//! its own (`windows::tsf`, ADR-0142).

use std::rc::Rc;
#[cfg(any(target_os = "android", test))]
use std::rc::Weak;

use flui_foundation::panic::FirstPanic;
use flui_platform::text::store::{CompositionEnd, TextStore, TextStoreHostError};
#[cfg(any(target_os = "android", test))]
use flui_platform::text::store::{
    LockGrant, LockOutcome, LockTiming, TextStoreError, TextStoreRead,
};
use flui_platform::{Unsupported, UnsupportedReason};

use super::host_queue::HostQueue;
use super::refusal::commit_in_place;

#[cfg(test)]
mod tests;

/// A request made of a [`MirrorHost`].
pub(crate) enum MirrorHostOp {
    /// Focus this store, or none.
    Focus(Option<Rc<dyn TextStore>>),
    /// End the composition in this store, the one focused when the request
    /// was made.
    Complete(Rc<dyn TextStore>),
}

/// How one platform mirrors the focused field: what [`focus`], [`complete`] and
/// [`retire`] tell the platform, one step at a time.
///
/// Each step runs with the host's queue entered, so a request that application
/// code makes from inside it waits.
pub(crate) trait MirrorHost {
    /// The requests made while the host was inside a store call.
    fn queue(&self) -> &HostQueue<MirrorHostOp>;

    /// Whether the window closed: the host serves no field again.
    fn is_retired(&self) -> bool;

    /// Whether the platform's side of the host exists yet, which ends a
    /// composition ([`Self::end_composition`]).
    fn is_ready(&self) -> bool {
        true
    }

    /// The store served now.
    fn focused(&self) -> Option<Rc<dyn TextStore>>;

    /// Stop serving the focused field: the platform forgets it and its input
    /// method's composition, and [`Self::focused`] is `None`.
    fn leave(&self);

    /// Serve `store`, with an observer of the host's own on it.
    fn serve(&self, store: Rc<dyn TextStore>);

    /// Another field, or none, is served since [`Self::leave`] and
    /// [`Self::serve`] ran. `left` says whether a field lost the focus.
    fn focus_moved(&self, left: bool) {
        let _ = left;
    }

    /// End the input method's composition in `store`, the focused one.
    /// `Abandoned` when the platform left it to be committed in place.
    fn end_composition(&self, store: &Rc<dyn TextStore>) -> CompositionEnd;
}

/// A field, and the host that served it as a grant was asked for.
///
/// A store may hold a grant back until another field has the focus. The platform
/// shows that field's text by then, and must not be told of this one's.
#[cfg(any(target_os = "android", test))]
pub(crate) struct ServedField<H> {
    host: Weak<H>,
    store: Weak<dyn TextStore>,
}

#[cfg(any(target_os = "android", test))]
impl<H: MirrorHost> ServedField<H> {
    pub(crate) fn new(host: &Weak<H>, store: &Rc<dyn TextStore>) -> Self {
        Self {
            host: Weak::clone(host),
            store: Rc::downgrade(store),
        }
    }

    /// The host, while it still serves the field.
    pub(crate) fn host(&self) -> Option<Rc<H>> {
        let host = self.host.upgrade()?;
        let served = host.focused()?;
        std::ptr::addr_eq(Rc::as_ptr(&served), self.store.as_ptr()).then_some(host)
    }
}

/// Commit the composition in `store`, the focused field, where it stands, and
/// `tell` the platform in the same grant what the field holds then, and whether
/// it was composing. A grant the store holds back commits whenever it runs, and
/// tells only while the host serves the field.
///
/// # Errors
///
/// The store refused the lock: neither ran.
#[cfg(any(target_os = "android", test))]
pub(crate) fn commit_and_tell<H: MirrorHost + 'static>(
    host: &Weak<H>,
    store: &Rc<dyn TextStore>,
    tell: impl FnOnce(&H, &dyn TextStoreRead, bool) + 'static,
) -> Result<LockOutcome, TextStoreError> {
    let field = ServedField::new(host, store);
    let grant = LockGrant::read_write(move |edit| {
        let composed = edit.composition().is_some();
        if composed && let Err(error) = edit.set_composition(None) {
            tracing::debug!(?error, "a completed composition could not be ended");
        }
        if let Some(host) = field.host() {
            tell(&host, edit, composed);
        }
    });
    store.request_lock(grant, LockTiming::Async)
}

/// Serve `store`, or no field: now, or once the store call that is running
/// returns.
pub(crate) fn focus(host: &impl MirrorHost, store: Option<Rc<dyn TextStore>>) {
    let Some(op) = host.queue().defer(MirrorHostOp::Focus(store)) else {
        return;
    };
    let mut failure = FirstPanic::new();
    // What a call that unwound left in the queue was asked for earlier: the
    // newer request is the one that stays.
    drain(host, &mut failure);
    failure.contain(|| run(host, op));
    drain(host, &mut failure);
    failure.resume();
}

/// End the composition in `store`: now, or once the store call that is running
/// returns, which answers `Deferred`.
///
/// # Errors
///
/// [`TextStoreHostError::NotFocused`] when neither the focused field nor the
/// one a waiting request gives the focus is `store`, and `Unsupported` when
/// the window has closed or its platform side does not exist yet.
pub(crate) fn complete(
    host: &impl MirrorHost,
    store: &Rc<dyn TextStore>,
) -> Result<CompositionEnd, TextStoreHostError> {
    let mut failure = FirstPanic::new();
    // What a call that unwound left in the queue may close the window.
    drain(host, &mut failure);
    let answer = if host.is_retired() {
        Err(Unsupported::new(UnsupportedReason::NoWindow).into())
    } else if !host.is_ready() {
        Err(Unsupported::new(UnsupportedReason::Unavailable).into())
    } else if !serves_after_queue(host, store) {
        Err(TextStoreHostError::NotFocused)
    } else if host
        .queue()
        .defer(MirrorHostOp::Complete(Rc::clone(store)))
        .is_none()
    {
        Ok(CompositionEnd::Deferred)
    } else {
        let end = failure.contain(|| {
            let _entered = host.queue().enter();
            host.end_composition(store)
        });
        drain(host, &mut failure);
        Ok(end.unwrap_or(CompositionEnd::Abandoned))
    };
    failure.resume();
    answer
}

/// Whether `store` is focused once the queue has run.
pub(crate) fn serves_after_queue(host: &impl MirrorHost, store: &Rc<dyn TextStore>) -> bool {
    host.queue()
        .newest(|op| match op {
            MirrorHostOp::Focus(store) => Some(store.clone()),
            MirrorHostOp::Complete(_) => None,
        })
        .unwrap_or_else(|| host.focused())
        .is_some_and(|focused| Rc::ptr_eq(&focused, store))
}

/// Serve the focused field from the start, once the platform's copy of it no
/// longer matches: the field keeps the input, and its composition is committed
/// in place as when focus leaves it.
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn serve_anew(host: &impl MirrorHost) {
    let mut failure = FirstPanic::new();
    if let Some(store) = host.focused() {
        let _entered = host.queue().enter();
        let_go(host, &mut failure);
        serve(host, store, &mut failure);
    }
    drain(host, &mut failure);
    failure.resume();
}

/// The window closed, and [`MirrorHost::is_retired`] says so: the focused field
/// is let go. A completion accepted before is still asked of its store.
pub(crate) fn retire(host: &impl MirrorHost) {
    let mut failure = FirstPanic::new();
    {
        let _entered = host.queue().enter();
        let_go(host, &mut failure);
    }
    drain(host, &mut failure);
    failure.resume();
}

/// Run the requests that waited, once no store call is running; the first
/// panic among them goes to `failure`, and the rest still run.
pub(crate) fn drain(host: &impl MirrorHost, failure: &mut FirstPanic) {
    while let Some(op) = host.queue().next() {
        failure.contain(|| run(host, op));
    }
}

/// [`drain`], and resume the panic it kept.
pub(crate) fn drain_now(host: &impl MirrorHost) {
    let mut failure = FirstPanic::new();
    drain(host, &mut failure);
    failure.resume();
}

/// Do what `op` asks.
pub(crate) fn run(host: &impl MirrorHost, op: MirrorHostOp) {
    let _entered = host.queue().enter();
    let mut failure = FirstPanic::new();
    match op {
        MirrorHostOp::Focus(store) => refocus(host, store, &mut failure),
        MirrorHostOp::Complete(store) => {
            // Whoever was told `Deferred` owes nothing more: what the platform
            // does not commit is committed in place here.
            let focused = host
                .focused()
                .is_some_and(|focused| Rc::ptr_eq(&focused, &store));
            let end = focused
                .then(|| failure.contain(|| host.end_composition(&store)))
                .flatten()
                .unwrap_or(CompositionEnd::Abandoned);
            if end == CompositionEnd::Abandoned {
                failure.contain(|| commit_in_place(&*store));
            }
            failure.contain(|| drop(store));
        }
    }
    failure.resume();
}

fn refocus(host: &impl MirrorHost, store: Option<Rc<dyn TextStore>>, failure: &mut FirstPanic) {
    let same = match (&store, &host.focused()) {
        (Some(next), Some(current)) => Rc::ptr_eq(next, current),
        (None, None) => true,
        _ => false,
    };
    if same || host.is_retired() {
        failure.contain(|| drop(store));
        return;
    }
    let left = host.focused().is_some();
    let_go(host, failure);
    if let Some(store) = store {
        serve(host, store, failure);
    }
    failure.contain(|| host.focus_moved(left));
}

/// Serve `store`, unless what the last field ran as it was let go closed the
/// window: a listener of its text may.
fn serve(host: &impl MirrorHost, store: Rc<dyn TextStore>, failure: &mut FirstPanic) {
    failure.contain(|| {
        if host.is_retired() {
            drop(store);
        } else {
            host.serve(store);
        }
    });
}

/// Stop serving the focused field, if any, and commit in place what it still
/// composes: no field keeps a composing range that no input method owns.
fn let_go(host: &impl MirrorHost, failure: &mut FirstPanic) {
    let Some(previous) = host.focused() else {
        return;
    };
    failure.contain(|| host.leave());
    failure.contain(|| previous.set_observer(None));
    failure.contain(|| commit_in_place(&*previous));
    failure.contain(|| drop(previous));
}
