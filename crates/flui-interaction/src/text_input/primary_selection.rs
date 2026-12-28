//! The primary selection: the text the user selected last, which a middle
//! click pastes, on the platforms that have one (X11 and Wayland). A
//! capability of the seam beside the clipboard (ADR-0152); the platforms
//! without it register no provider, so an acquisition there is refused.
//!
//! A widget acquires a [`PrimarySelectionHandle`] through
//! `ctx.capability::<PrimarySelectionCapability>()` in a lifecycle hook. A
//! selection is offered lazily: [`claim`](PrimarySelectionHandle::claim)
//! hands the platform a [`SelectionText`], which is asked for its text only
//! when another application reads the selection, so selecting with a drag
//! copies nothing per frame. The returned [`PrimaryClaim`] holds the
//! selection; another claim, or another application selecting, makes it
//! stale, and dropping it releases the selection only while it is still
//! current.

use std::{fmt, num::NonZeroU64, rc::Rc};

use flui_platform::ClipboardRead;
use flui_platform::capability::{
    Capability, Completion, CompletionSource, ProviderContext, Resolver,
};

use super::shared_read::SharedRead;

/// The primary selection capability:
/// `ctx.capability::<PrimarySelectionCapability>()` hands out a
/// [`PrimarySelectionHandle`].
#[derive(Debug)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a capability marker has no values; it is only ever named"
)]
pub enum PrimarySelectionCapability {}

impl Capability for PrimarySelectionCapability {
    type Handle = PrimarySelectionHandle;
    const NAME: &'static str = "primary-selection";
}

/// What a claim of the primary selection offers: asked for its text when
/// another application, or this one, reads the selection.
///
/// Owner-local; asked on the owner thread, never while the platform holds a
/// borrow of its own state, so an implementation may read the widget state
/// it shares. Richer forms of the selection come as provided methods, so an
/// implementation that offers text alone keeps compiling.
pub trait SelectionText: 'static {
    /// The selected text now, or `None` once there is none to give.
    fn text(&self) -> Option<String>;
}

impl<F: Fn() -> Option<String> + 'static> SelectionText for F {
    fn text(&self) -> Option<String> {
        self()
    }
}

/// One claim of the primary selection, as [`PrimaryClaims`] numbers them.
///
/// Claims are numbered once per selection and never reuse a number: a claim
/// made after the numbers run out is never current, so a stale claim can
/// never look current again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PrimaryClaimId(Option<NonZeroU64>);

/// The claims of one primary selection: which one is current and what it
/// offers. A [`PrimarySelectionBackend`] keeps one and answers through it.
///
/// It runs no user code: what it gives back (a released, replaced, or unadmitted
/// [`SelectionText`]) the caller drops, or asks, once it has let go of any
/// borrow of its own.
pub struct PrimaryClaims {
    /// The number the next claim takes; `None` once the numbers ran out.
    next: Option<NonZeroU64>,
    current: Option<(NonZeroU64, Rc<dyn SelectionText>)>,
}

impl PrimaryClaims {
    /// No claim yet.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            next: Some(NonZeroU64::MIN),
            current: None,
        }
    }

    /// Make `text` the current claim: its number, and the claim it replaced, or
    /// `text` itself once claim numbers are exhausted so the caller drops it
    /// outside any borrow.
    pub fn claim(
        &mut self,
        text: Rc<dyn SelectionText>,
    ) -> (PrimaryClaimId, Option<Rc<dyn SelectionText>>) {
        let Some(number) = self.next else {
            // Exhausted for good: the claim is never current, the current one
            // stays, and the unadmitted text returns to the caller to drop
            // outside any backend borrow.
            return (PrimaryClaimId(None), Some(text));
        };
        self.next = number.checked_add(1);
        let replaced = self.current.replace((number, text)).map(|(_, text)| text);
        (PrimaryClaimId(Some(number)), replaced)
    }

    /// End `claim` if it is still current: what it offered, which the
    /// platform stops offering; `None` for a stale claim.
    pub fn release(&mut self, claim: PrimaryClaimId) -> Option<Rc<dyn SelectionText>> {
        if !self.is_current(claim) {
            return None;
        }
        self.current.take().map(|(_, text)| text)
    }

    /// Another application selected: no claim of this one is current.
    /// Returns what the current claim offered.
    pub fn lose(&mut self) -> Option<Rc<dyn SelectionText>> {
        self.current.take().map(|(_, text)| text)
    }

    /// Whether `claim` holds the selection.
    #[must_use]
    pub fn is_current(&self, claim: PrimaryClaimId) -> bool {
        claim.0.is_some_and(|number| {
            self.current
                .as_ref()
                .is_some_and(|(current, _)| *current == number)
        })
    }

    /// What the current claim offers, to ask for its text.
    #[must_use]
    pub fn current(&self) -> Option<Rc<dyn SelectionText>> {
        self.current.as_ref().map(|(_, text)| Rc::clone(text))
    }

    /// The last number before exhaustion, where a test starts claims that
    /// make no 2^64 of them.
    #[cfg(test)]
    pub(crate) const fn at_last_number() -> Self {
        Self {
            next: Some(NonZeroU64::MAX),
            current: None,
        }
    }
}

impl Default for PrimaryClaims {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for PrimaryClaims {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PrimaryClaims")
            .field("next", &self.next)
            .field("current", &self.current.as_ref().map(|(number, _)| number))
            .finish()
    }
}

/// The platform's primary selection as a handle reaches it.
///
/// Owner-local. A backend answers a read through its [`Resolver`] when the
/// platform answers, at once or later; it never calls back into the handle,
/// and asks a [`SelectionText`] only with no borrow of its own held.
///
/// What a claim or a release lets go of, the backend returns and never drops
/// itself. Dropping a [`SelectionText`] runs user code (its captures'
/// `Drop`), so the handle does it once no borrow of the backend is held and
/// the new claim has its guard: a panicking capture then unwinds through
/// that guard, which withdraws the claim, instead of leaving it current with
/// no owner. A capture that panics while the thread already unwinds aborts,
/// as in std (ADR-0281).
pub trait PrimarySelectionBackend: 'static {
    /// Offer `text` as the primary selection, replacing any claim before:
    /// the claim's number, and what the replaced claim offered, or `text`
    /// itself once claim numbers are exhausted so the caller drops it outside
    /// any backend borrow.
    fn claim(&self, text: Rc<dyn SelectionText>)
    -> (PrimaryClaimId, Option<Rc<dyn SelectionText>>);

    /// Stop offering `claim`'s text if it is still current, and return it;
    /// nothing for a stale claim.
    fn release(&self, claim: PrimaryClaimId) -> Option<Rc<dyn SelectionText>>;

    /// Whether `claim` still holds the selection: no claim came since and
    /// no other application selected.
    fn is_current(&self, claim: PrimaryClaimId) -> bool;

    /// Read the selection's text and answer `answer`: `Ok(None)` when there
    /// is none, a [`ClipboardError`](flui_platform::ClipboardError) when the
    /// host could not read it. The handle asks one read at a time and shares
    /// its answer with every reader that asked meanwhile.
    fn read_text(&self, answer: Resolver<ClipboardRead>);
}

/// Widget-facing primary selection for one presentation.
///
/// Owner-thread (`!Send`), cheap to clone. A read answers with a
/// [`Completion`], which settles at an owner turn after the platform answers.
#[derive(Clone)]
pub struct PrimarySelectionHandle {
    backend: Rc<dyn PrimarySelectionBackend>,
    completions: CompletionSource,
    /// The read in flight of every handle of this UI runtime.
    reads: Rc<PrimaryReads>,
}

impl PrimarySelectionHandle {
    /// A handle over `backend` for the acquisition `ctx`: its reads settle
    /// through the UI runtime's completions, and share the read in flight
    /// with every other handle of that runtime.
    #[must_use]
    pub fn new(backend: impl PrimarySelectionBackend, ctx: &ProviderContext<'_>) -> Self {
        Self {
            backend: Rc::new(backend),
            completions: ctx.completions().clone(),
            reads: ctx.runtime_local::<PrimaryReads>(),
        }
    }

    /// Offer `text` as the primary selection until the returned claim drops
    /// or another claim replaces it.
    #[must_use = "dropping the claim releases the selection"]
    pub fn claim(&self, text: impl SelectionText) -> PrimaryClaim {
        self.reads.0.changed();
        let (id, replaced) = self.backend.claim(Rc::new(text));
        let claim = PrimaryClaim {
            backend: Rc::clone(&self.backend),
            id,
            reads: Rc::clone(&self.reads),
        };
        // The replaced captures drop with the new claim guarded: if their
        // `Drop` panics, the unwind drops `claim`, which withdraws it unless
        // that `Drop` claimed anew since.
        drop(replaced);
        claim
    }

    /// Read the primary selection's text: `Ok(None)` when there is none, an
    /// error when the host could not read it.
    ///
    /// Reads asked while one is in flight join it and get the same answer,
    /// one shared copy of the text (ADR-0152 §5).
    ///
    /// The completion settles at an owner turn after the platform answers,
    /// never inside this call.
    pub fn read_text(&self) -> Completion<ClipboardRead> {
        self.reads
            .0
            .read(&self.completions, |answer| self.backend.read_text(answer))
    }
}

impl fmt::Debug for PrimarySelectionHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PrimarySelectionHandle")
            .finish_non_exhaustive()
    }
}

/// A claim of the primary selection. Dropping it releases the selection if
/// it is still current; a stale claim releases nothing, so a widget that
/// lost the selection never clears another's.
#[must_use = "dropping the claim releases the selection"]
pub struct PrimaryClaim {
    backend: Rc<dyn PrimarySelectionBackend>,
    id: PrimaryClaimId,
    /// The runtime's shared read, which a release of the current selection
    /// ends.
    reads: Rc<PrimaryReads>,
}

impl PrimaryClaim {
    /// Whether this claim still holds the selection.
    #[must_use]
    pub fn is_current(&self) -> bool {
        self.backend.is_current(self.id)
    }
}

impl Drop for PrimaryClaim {
    fn drop(&mut self) {
        let released = self.backend.release(self.id);
        // A read asked after the release never joins one that saw the text.
        if released.is_some() {
            self.reads.0.changed();
        }
    }
}

impl fmt::Debug for PrimaryClaim {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PrimaryClaim")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

/// The slot of the primary selection reads in flight a UI runtime keeps
/// (ADR-0152 §5).
#[derive(Default)]
struct PrimaryReads(SharedRead);

#[cfg(test)]
mod tests {
    use super::*;

    fn text(value: &'static str) -> Rc<dyn SelectionText> {
        Rc::new(move || Some(value.to_owned()))
    }

    /// A newer claim makes the older stale: releasing the older leaves the
    /// newer current, and losing to another application ends both.
    #[test]
    fn only_the_current_claim_releases() {
        let mut claims = PrimaryClaims::new();
        let (first, replaced) = claims.claim(text("first"));
        assert!(replaced.is_none());
        let (second, replaced) = claims.claim(text("second"));
        assert!(replaced.is_some(), "the second claim replaces the first");
        assert!(!claims.is_current(first));
        assert!(
            claims.release(first).is_none(),
            "a stale claim releases nothing"
        );
        assert!(claims.is_current(second));
        assert!(claims.lose().is_some());
        assert!(!claims.is_current(second));
        assert!(claims.release(second).is_none());
    }

    /// Past the last number a claim is never current and leaves the current
    /// one in place.
    #[test]
    fn exhausted_numbers_make_no_current_claim() {
        let mut claims = PrimaryClaims::at_last_number();
        let (last, _) = claims.claim(text("last"));
        assert!(claims.is_current(last));
        let (past, replaced) = claims.claim(text("past"));
        assert!(
            replaced.is_some(),
            "the exhausted claim hands back its unadmitted text for caller-side drop"
        );
        assert!(!claims.is_current(past));
        assert!(
            claims.is_current(last),
            "the exhausted claim replaced nothing"
        );
        assert!(claims.release(past).is_none());
    }

    /// Past the last number, `claim` hands back the unadmitted `SelectionText`
    /// so the caller drops it outside its own borrow instead of running user
    /// `Drop` code inside `PrimaryClaims::claim`.
    #[test]
    fn exhausted_claim_returns_unadmitted_text_without_dropping_inside_claim() {
        use std::cell::Cell;

        struct DropCounter(Rc<Cell<u32>>);
        impl Drop for DropCounter {
            fn drop(&mut self) {
                self.0.set(self.0.get() + 1);
            }
        }

        let mut claims = PrimaryClaims::at_last_number();
        let (last, _) = claims.claim(text("last"));
        let drops = Rc::new(Cell::new(0_u32));
        let guard = DropCounter(Rc::clone(&drops));
        let candidate: Rc<dyn SelectionText> = Rc::new(move || {
            let _keep = &guard;
            Some("past".to_owned())
        });

        let (past, returned) = claims.claim(candidate);
        assert!(!claims.is_current(past));
        assert!(claims.is_current(last));
        assert!(
            returned.is_some(),
            "exhausted claim must return the unadmitted SelectionText for caller-side drop"
        );
        assert_eq!(
            drops.get(),
            0,
            "PrimaryClaims::claim must not drop SelectionText inside &mut self"
        );
        drop(returned);
        assert_eq!(drops.get(), 1);
    }
}
