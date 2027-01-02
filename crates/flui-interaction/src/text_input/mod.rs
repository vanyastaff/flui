//! Presentation-owned platform text input (IME).
//!
//! [`TextInputOwner`] is the single authority for one presentation's current
//! text-input connection. It owns the platform capability directly, so there
//! is no process registry, active-window lookup, type-erased window handle, or
//! closure bundle between a widget and its presentation.
//!
//! A mounted text widget receives a [`TextInputHandle`]. The handle is a
//! concrete, owner-local `Weak` reference: it cannot keep a presentation alive,
//! cannot cross threads, and reports teardown through [`TextInputError`].
//!
//! # Connection semantics
//!
//! - One active client per presentation.
//! - Attaching replaces the previous client.
//! - Detach is token guarded: a stale token cannot close the replacement.
//! - A client replaced or detached inside a frame transaction keeps its
//!   store until that frame's commit anchor, where the grants it queued run.
//! - A push platform's IME is enabled on attach until an enable has
//!   completed, and disabled on the active detach or explicit owner close; a
//!   pull platform's host is told the attached store on each attach, and
//!   `None` on the active detach or close.
//! - [`TextInputOwner::complete_composition`] commits the active client's
//!   composition, keeping its text: through the host on a pull platform, in
//!   the store itself otherwise, or when the host abandoned it.
//! - Platform events are demultiplexed to the presentation before
//!   [`TextInputOwner::dispatch`] is called.
//!
//! # The client is a text store
//!
//! A client attaches a [`TextInputClient`], which carries the field's
//! [`TextStore`] (ADR-0090). A push-model event ([`ImeEvent`], shaped after winit's `Ime`) is
//! projected onto that store as edits under a read-write lock
//! ([`project_ime_event`]), so a field has one editing path whichever model
//! its platform speaks.
//!
//! The owner also holds its presentation's frame transaction (ADR-0027 §3)
//! as a [`CommitGate`], and installs that gate into every store it attaches
//! ([`TextStore::set_commit_gate`]), so no store can miss it. While the gate
//! is shut, a store refuses synchronous locks and queues asynchronous ones;
//! the composition root opens it once the frame has returned and calls
//! [`TextInputOwner::run_deferred_grants`].
//!
//! # Backends
//!
//! The owner speaks to its platform one of two ways ([`TextInputBackend`]).
//! A push-model platform gets `set_ime_allowed` and
//! the cursor area, and pushes [`ImeEvent`]s back. A pull-model platform
//! (Win32 text services) hands the presentation a [`TextStoreHost`], and the
//! owner tells it which store the focused field is: the host then reads and
//! edits that store itself (ADR-0135).
//!
//! Host operations are ordered and never nested. While the frame
//! transaction is open, or while the owner is already inside a call on the
//! host (the host reached application code that attached, detached or
//! completed again), an operation is queued; the queue drains once the
//! outer call returns with the transaction closed, and at the anchor before
//! any deferred grant. A queued completion captures the store it was asked
//! for, so a later detach does not cancel it.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::num::NonZeroU64;
use std::rc::{Rc, Weak};

use flui_foundation::geometry::Bounds;
use flui_foundation::{AtomicIdMint, IdMint};
use flui_platform::ImeEvent;
use flui_platform::PlatformTextInput;
use flui_platform::text::store::{
    CommitGate, CompositionEnd, DEFERRED_LOCK_CAPACITY, EditCommand, OwnerCalls, SelectionUi,
    TextChange, TextStore, TextStoreError, TextStoreHost, TextStoreObserver,
    commit_composition_in_place, project_ime_event,
};

use crate::close::{CloseMode, ClosePanic, CloseTombstone};

mod arbiter;
mod autofill;
mod clipboard;
mod composition_ledger;
mod generation;
mod primary_selection;
mod shared_read;
mod written;

pub use arbiter::LockArbiter;
pub use autofill::{AutofillOffer, AutofillSource, AutofillSubmission};
pub use clipboard::{ClipboardBackend, ClipboardCapability, ClipboardHandle};
pub use composition_ledger::{CompositionLedger, committed_text};
pub use generation::EditGeneration;
pub use primary_selection::{
    PrimaryClaim, PrimaryClaimId, PrimaryClaims, PrimarySelectionBackend,
    PrimarySelectionCapability, PrimarySelectionHandle, SelectionText,
};
pub use written::WrittenText;

/// Identity returned by [`TextInputHandle::attach`].
///
/// Only the currently active token can detach a connection. This prevents a
/// delayed blur/dispose from field A from closing field B after B replaced A.
/// Tokens are minted once per process, so a token never names a connection
/// of another owner (another window's text input).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClientToken(NonZeroU64);

/// The mint of every owner's client tokens.
static NEXT_CLIENT_TOKEN: AtomicIdMint<NonZeroU64> = AtomicIdMint::new();

/// What a text field attaches: its store, and what to do when the platform
/// (re)starts an input session.
#[derive(Clone)]
pub struct TextInputClient {
    store: Rc<dyn TextStore>,
    on_session_start: Option<Rc<dyn Fn()>>,
}

impl TextInputClient {
    /// A client editing `store`.
    #[must_use]
    pub fn new(store: Rc<dyn TextStore>) -> Self {
        Self {
            store,
            on_session_start: None,
        }
    }

    /// Call `f` on every [`ImeEvent::Enabled`]: the platform started or
    /// restarted an input session.
    #[must_use]
    pub fn on_session_start(self, f: impl Fn() + 'static) -> Self {
        Self {
            on_session_start: Some(Rc::new(f)),
            ..self
        }
    }
}

impl std::fmt::Debug for TextInputClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TextInputClient")
            .field("status", &self.store.status())
            .field("on_session_start", &self.on_session_start.is_some())
            .finish()
    }
}

/// Result of a token-guarded detach.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
#[expect(
    clippy::exhaustive_enums,
    reason = "the token named the active client or it did not"
)]
pub enum DetachOutcome {
    /// The token named the active client and the connection was closed.
    Detached,
    /// The token had already been replaced or detached.
    Stale,
}

/// Text-input capability failures.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum TextInputError {
    /// A later reentrant attachment superseded this admission.
    #[error("a newer text-input attachment superseded this client")]
    Superseded,
    /// The presentation does not expose platform IME support.
    #[error("this presentation does not support platform text input")]
    Unsupported,
    /// The presentation explicitly entered teardown.
    #[error("the presentation text-input owner is closed")]
    Closed,
    /// The presentation was dropped; this weak handle is permanently inert.
    #[error("the presentation text-input owner no longer exists")]
    OwnerGone,
}

/// How a presentation's platform takes text input.
#[expect(
    clippy::exhaustive_enums,
    reason = "the owner drives each input model, and a `_` arm would leave a platform without text input"
)]
pub enum TextInputBackend {
    /// A push-model platform: the owner enables its IME and reports the
    /// cursor area; the platform pushes [`ImeEvent`]s, which the owner
    /// projects onto the active store.
    Push(Rc<dyn PlatformTextInput>),
    /// A pull-model platform: the owner tells the host which store the
    /// focused field is, and the platform reads and edits it (ADR-0135).
    Pull(Rc<dyn TextStoreHost>),
    /// No input-method support: attaching returns
    /// [`TextInputError::Unsupported`].
    Unsupported,
}

impl std::fmt::Debug for TextInputBackend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Push(_) => "Push",
            Self::Pull(_) => "Pull",
            Self::Unsupported => "Unsupported",
        })
    }
}

/// A call on the pull host, in the order the owner's state changed.
enum HostOp {
    /// Tell the host which store is focused.
    Focus(Option<Rc<dyn TextStore>>),
    /// The host stopped serving this store at the focus before. It ends in place what the field still composes, and
    /// a commit it had to queue is owed a run.
    Left(Rc<dyn TextStore>),
    /// End the composition in this store, captured when it was asked for.
    Complete(Rc<dyn TextStore>),
    /// Show the soft keyboard over this store's field, which was tapped.
    ShowKeyboard(Rc<dyn TextStore>),
}

/// Counts one of the owner's own calls for as long as it runs, unwinding included.
struct CallCounter<'a>(&'a Cell<u32>);

impl<'a> CallCounter<'a> {
    fn enter(depth: &'a Cell<u32>) -> Self {
        depth.set(depth.get() + 1);
        Self(depth)
    }
}

impl Drop for CallCounter<'_> {
    fn drop(&mut self) {
        self.0.set(self.0.get() - 1);
    }
}

/// Whose turn drains the host queue, which decides what happens to a
/// failure parked in the presentation's gate before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HostTurn {
    /// The owner's turn to report (a completion, the anchor): a failure
    /// parked before a host call came first, so it is taken ahead of it.
    Own,
    /// A client change (attach, detach): a failure parked before it stays
    /// for the owner's next turn, and what the host calls park goes behind it.
    Behind,
}

/// Ask `host` to end its composition in `store`, committing it in place when the host abandoned it, does not serve
/// `store` or is gone. A host that defers it finishes it when the platform call in progress returns, and the
/// answer is the store a caller who cannot wait for that commits through.
fn complete_through(
    host: &dyn TextStoreHost,
    store: &Rc<dyn TextStore>,
) -> Option<Rc<dyn TextStore>> {
    let through = host.commits_through(store);
    match host.complete_composition(store) {
        Ok(CompositionEnd::Deferred) => return Some(through),
        Ok(CompositionEnd::Abandoned) => {}
        Err(error) => {
            tracing::debug!(%error, "the host did not end the composition; committing it in place");
        }
        Ok(_) => return None,
    }
    commit_in_place(&*through);
    None
}

/// Ask `store` to commit its composition in place. A refusal leaves the composition where it is: it is
/// reported, at once or when the queued commit runs.
fn commit_in_place(store: &dyn TextStore) {
    if let Err(error) = commit_composition_in_place(store, report_refused_commit) {
        report_refused_commit(error);
    }
}

/// Run what `store` has queued, each run through `contained`, which answers whether it came through.
///
/// A run ends at the first grant that fails and takes that grant with it, so the next one reaches what is behind.
/// A store that fails more often than its queue is long fails by itself, and is left at that.
fn run_through_failures(
    store: &dyn TextStore,
    mut contained: impl FnMut(&dyn Fn() -> usize) -> bool,
) {
    for _ in 0..=DEFERRED_LOCK_CAPACITY {
        if contained(&|| store.run_deferred_grants()) {
            return;
        }
    }
}

/// Report that a store refused the edits of a push-model IME event, at once
/// or when the queued grant ran.
fn report_refused_ime_event(error: TextStoreError) {
    tracing::warn!(
        ?error,
        "an IME event could not be applied to the text store"
    );
}

/// Report that a store refused to commit its composition in place.
fn report_refused_commit(error: TextStoreError) {
    tracing::warn!(
        %error,
        "a text store refused the commit in place the text input owner asked for"
    );
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OwnerLifecycle {
    Open,
    /// Refuses callers, but [`TextInputOwner::close_with_mode`] has not yet
    /// disabled the platform or retired the clients.
    Withdrawn,
    Closed,
}

struct AttachedClient {
    token: ClientToken,
    client: TextInputClient,
}

/// A push platform's field, observed for its status alone: the platform
/// reads no store, so a change of protection or purpose reaches it through
/// the owner. Inert once another client is attached in its place.
struct PushStatusObserver {
    owner: Weak<TextInputOwner>,
    token: ClientToken,
}

impl TextStoreObserver for PushStatusObserver {
    fn text_changed(&self, _change: TextChange) {}

    fn selection_changed(&self) {}

    fn layout_changed(&self) {}

    fn status_changed(&self) {
        if let Some(owner) = self.owner.upgrade() {
            owner.field_status_changed(self.token);
        }
    }
}

/// Retire an unadmitted client's owners separately, in the client's field
/// order (store, then session callback), under the retirement of `calls`.
fn retire_client_owners(client: TextInputClient, calls: &mut OwnerCalls) {
    let TextInputClient {
        store,
        on_session_start,
    } = client;
    calls.retire(store);
    calls.retire(on_session_start);
}

/// Retire a client a closed owner rejected, one owner at a time (store, then
/// session callback) inside the close's containment: dropping the client
/// whole would drop the callback during the store's unwind.
fn retire_rejected(failure: &mut ClosePanic, client: TextInputClient) {
    let TextInputClient {
        store,
        on_session_start,
    } = client;
    failure.retire(store);
    failure.retire(on_session_start);
}

/// Destroy an unadmitted client under containment behind an already-captured
/// failure, one owner at a time so panics in both destructors cannot abort.
fn drop_client_contained(client: TextInputClient) {
    let TextInputClient {
        store,
        on_session_start,
    } = client;
    crate::containment::drop_contained(store);
    crate::containment::drop_contained(on_session_start);
}

/// Release a local clone of the framework-owned platform capability before
/// any user-owned value retires, so the clone is never destroyed by a later
/// unwind. Its destructor runs inside `calls` (ADR-0281 §3).
/// The pull host's clone is released the same way.
fn release_platform<T>(platform: T, calls: &mut OwnerCalls) {
    calls.run(|| drop(platform));
}

/// Run a call of a close on the platform or the pull host (or a client
/// owner's destruction, [`close_retire`]), inside the close's `failure`. The
/// call reaches application code whose grants park failures in `gate`, so it
/// is ordered against them as every owner call is ([`OwnerCalls::run_parking`]):
/// when it panics, a failure parked before its panic is raised ahead of it
/// and one its unwind's cleanup parked is kept behind it. A call that
/// returns leaves what it parked in `gate`, for the close to take at its
/// end, ahead of its own failures.
fn close_host_call<T>(
    gate: &CommitGate,
    failure: &mut ClosePanic,
    call: impl FnOnce() -> T,
) -> Option<T> {
    let mut calls = OwnerCalls::new();
    let value = calls.run_parking(gate, call);
    if let Some(payload) = calls.into_failure() {
        if value.is_some() && !failure.preserving() {
            // What the call parked, which `run_parking` just took: the gate
            // is empty and no close failure has happened yet, so it goes back
            // where the close's end looks for it. Once the close is already
            // preserving an earlier failure, any later parked failure must be
            // discarded behind it rather than put back for `keep_earlier`.
            gate.defer_failure(payload);
        } else {
            failure.keep_caught(payload);
        }
    }
    value
}

/// Retire `value`, an owner a close withdrew, inside the close's `failure`:
/// destroyed through [`close_host_call`], so a failure its destruction's
/// unwind parks in `gate` is kept behind that destruction's own. Once a
/// failure is owed, a panic of its destructor is discarded (ADR-0281 §3).
fn close_retire<T>(gate: &CommitGate, failure: &mut ClosePanic, value: T) {
    close_host_call(gate, failure, || drop(value));
}

/// A composition the host is still to end.
#[derive(Clone)]
struct PutOff {
    /// Tells this request from a later one of the same store.
    ticket: u64,
    store: Weak<dyn TextStore>,
    /// The store the host serves the platform in its place ([`TextStoreHost::commits_through`]). It may stand in for
    /// `store` only while the host serves it or owes it: what is written past it goes uncounted.
    through: Weak<dyn TextStore>,
}

struct OwnerState {
    lifecycle: OwnerLifecycle,
    active: Option<AttachedClient>,
    /// Successful admissions supersede older in-progress attaches; reservations do not.
    last_admitted: Option<ClientToken>,
    /// Stores replaced or detached while the frame transaction was open, or
    /// retained while the owner is withdrawn until `close_with_mode`.
    /// A grant they queued during a frame was the platform's answer to them,
    /// so it runs at the anchor that closes this frame, not whenever the field
    /// is next focused.
    retired: Vec<Rc<dyn TextStore>>,
    /// Session-start callbacks retained while the owner is withdrawn so their
    /// user captures drop only under `close_with_mode` or `Drop`.
    retired_callbacks: Vec<Rc<dyn Fn()>>,
    /// Stores the owner owes a run: grants waited in them once a composition's end was asked for in them, or once
    /// the host stopped serving them, and one may be the commit. They wait behind the shut gate, or behind a
    /// grant that was running on the store. Oldest first. The anchor runs them; a close runs them too, since no
    /// anchor follows it, and one the host still owes a commit, while it cancels every other store's queued grants.
    completing: Vec<Rc<dyn TextStore>>,
    /// Compositions the host has not ended yet: it answered [`CompositionEnd::Deferred`], and does so once the
    /// platform's call in progress returns. A window closed inside that call takes no lock by then, so the close
    /// commits them in place. An anchor that finds the store composing nothing forgets it, and so does a later
    /// completion that ends there; a composition begun before either passes for the one put off.
    put_off: Vec<PutOff>,
    /// The ticket of the last composition put off.
    last_put_off: u64,
    /// Pull host operations not yet applied, oldest first.
    host_ops: VecDeque<HostOp>,
    /// Whether the host may still hold a focused store: set before focusing
    /// one and cleared only once `focus_store(None)` returns without unwinding.
    host_focused: bool,
    /// Whether a push platform's `set_ime_allowed(true)` completed since the
    /// platform was last disabled. An attach enables the platform while it
    /// has not, so an enable that panicked is retried by the next attach,
    /// replacing or not; the call is idempotent. A pull host has no enable:
    /// every attach queues its focus, so a failed one is already retried.
    platform_enabled: bool,
    /// Whether the push platform may still have IME enabled: set before
    /// `set_ime_allowed(true)` and cleared only once `set_ime_allowed(false)`
    /// returns without unwinding on the same enable epoch, so close and `Drop`
    /// retry disabling if a detach's `set_ime_allowed(false)` unwound.
    platform_may_be_enabled: bool,
    /// Mints monotonic epochs for push-platform enable/disable transitions.
    enable_epochs: IdMint<NonZeroU64>,
    /// Current push-platform enable/disable epoch, so an older
    /// `set_ime_allowed` returning after a reentrant change cannot overwrite
    /// `platform_enabled` or `platform_may_be_enabled`.
    platform_enable_epoch: Option<NonZeroU64>,
}

impl PutOff {
    /// What to commit the composition of `store` through.
    fn through(&self, store: &Rc<dyn TextStore>) -> Rc<dyn TextStore> {
        self.through.upgrade().unwrap_or_else(|| Rc::clone(store))
    }
}

impl OwnerState {
    /// The host puts the end of the composition in `store` off, which a caller who cannot wait commits through
    /// `through`.
    fn put_off(&mut self, store: &Rc<dyn TextStore>, through: &Rc<dyn TextStore>) {
        self.last_put_off += 1;
        let owed = PutOff {
            ticket: self.last_put_off,
            store: Rc::downgrade(store),
            through: Rc::downgrade(through),
        };
        self.ended(store);
        self.put_off.push(owed);
    }

    /// The host ended the composition in `store`, or left it to be committed in place.
    fn ended(&mut self, store: &Rc<dyn TextStore>) {
        self.put_off.retain(|known| {
            known.store.strong_count() > 0
                && !std::ptr::addr_eq(known.store.as_ptr(), Rc::as_ptr(store))
        });
    }

    /// `client` stops being the active one; keep its store for the anchor
    /// if it may still hold grants queued behind the frame.
    fn retire(&mut self, client: &AttachedClient, transaction_open: bool) {
        if transaction_open {
            push_unique(&mut self.retired, Rc::clone(&client.client.store));
        }
    }
}

/// Queue `store` for the anchor unless it is already queued: a store runs its
/// grants once per anchor, however many times it left the active slot.
fn push_unique(stores: &mut Vec<Rc<dyn TextStore>>, store: Rc<dyn TextStore>) {
    if !stores.iter().any(|queued| Rc::ptr_eq(queued, &store)) {
        stores.push(store);
    }
}

/// Direct owner of one presentation's platform text-input connection.
///
/// Construct it with the [`TextInputBackend`] that presentation's window
/// offers. A presentation without IME support passes
/// [`TextInputBackend::Unsupported`]; attempts to attach then return
/// [`TextInputError::Unsupported`].
///
/// The returned `Rc` is intentional: widgets receive weak handles derived from
/// this exact owner, while the presentation retains the only strong ownership.
pub struct TextInputOwner {
    close_mode: CloseTombstone,
    /// The platform capability or host owned by one presentation; no
    /// intermediary. Framework-owned: close releases it, leaving
    /// `Unsupported`, even when the rest of the owner is retained after a
    /// failure, since on some backends it keeps the native window alive.
    backend: RefCell<TextInputBackend>,
    /// How many owner calls on the pull host are running; non-zero queues
    /// the next.
    host_depth: Cell<u32>,
    /// How many runs of accepted work in a store are out ([`Self::ensure_serving`]).
    serving: Cell<u32>,
    /// Shut while the presentation is inside a frame transaction, where text
    /// stores may not commit (ADR-0027 §3); installed into every attached
    /// store.
    gate: CommitGate,
    state: RefCell<OwnerState>,
    /// The fields the system may fill, focused or not.
    autofill: autofill::AutofillOffers,
    /// This owner, for the observer a push platform's field reports its
    /// status changes through.
    this: Weak<Self>,
}

impl TextInputOwner {
    /// Create the text-input owner for one presentation.
    #[must_use]
    pub fn new(backend: TextInputBackend) -> Rc<Self> {
        Rc::new_cyclic(|this| Self {
            this: this.clone(),
            close_mode: CloseTombstone::default(),
            backend: RefCell::new(backend),
            host_depth: Cell::new(0),
            serving: Cell::new(0),
            gate: CommitGate::new(),
            autofill: autofill::AutofillOffers::default(),
            state: RefCell::new(OwnerState {
                lifecycle: OwnerLifecycle::Open,
                active: None,
                last_admitted: None,
                retired: Vec::new(),
                retired_callbacks: Vec::new(),
                completing: Vec::new(),
                put_off: Vec::new(),
                last_put_off: 0,
                host_ops: VecDeque::new(),
                host_focused: false,
                platform_enabled: false,
                platform_may_be_enabled: false,
                enable_epochs: IdMint::new(),
                platform_enable_epoch: None,
            }),
        })
    }

    /// Create a weak widget capability tied to this exact owner.
    #[must_use]
    pub fn handle(self: &Rc<Self>) -> TextInputHandle {
        TextInputHandle {
            owner: Rc::downgrade(self),
            close_mode: self.close_mode.clone(),
        }
    }

    /// The push capability, cloned so no borrow spans a call into it.
    fn push_platform(&self) -> Option<Rc<dyn PlatformTextInput>> {
        match &*self.backend.borrow() {
            TextInputBackend::Push(platform) => Some(Rc::clone(platform)),
            _ => None,
        }
    }

    /// The pull host, cloned so no borrow spans a call into it.
    fn pull_host(&self) -> Option<Rc<dyn TextStoreHost>> {
        match &*self.backend.borrow() {
            TextInputBackend::Pull(host) => Some(Rc::clone(host)),
            _ => None,
        }
    }

    fn is_pull(&self) -> bool {
        matches!(*self.backend.borrow(), TextInputBackend::Pull(_))
    }

    fn ensure_supported(&self) -> Result<(), TextInputError> {
        if matches!(*self.backend.borrow(), TextInputBackend::Unsupported) {
            Err(TextInputError::Unsupported)
        } else {
            Ok(())
        }
    }

    fn lifecycle(&self) -> OwnerLifecycle {
        self.state.borrow().lifecycle
    }

    fn ensure_open(&self) -> Result<(), TextInputError> {
        if self.lifecycle() == OwnerLifecycle::Open {
            Ok(())
        } else {
            Err(TextInputError::Closed)
        }
    }

    /// Whether a store of this owner still takes locks: while the owner is open, and once it is closed for the
    /// owner's own run of what it had accepted by then.
    fn ensure_serving(&self) -> Result<(), TextInputError> {
        if self.serving.get() > 0 {
            Ok(())
        } else {
            self.ensure_open()
        }
    }

    fn attach(&self, client: TextInputClient) -> Result<ClientToken, TextInputError> {
        self.gate.owner_entry(|| self.attach_entered(client))
    }

    fn attach_entered(&self, client: TextInputClient) -> Result<ClientToken, TextInputError> {
        if let Err(error) = self.ensure_open() {
            let mut failure = ClosePanic::for_rejection(self.close_mode.mode());
            retire_rejected(&mut failure, client);
            failure.finish();
            return Err(error);
        }
        // No strong platform clone is held across the user store below: a
        // store that closes this owner must leave the close as the
        // capability's last owner, so a failing rejection of the client
        // cannot destroy the backend during its unwind.
        if let Err(error) = self.ensure_supported() {
            let mut calls = OwnerCalls::new();
            retire_client_owners(client, &mut calls);
            calls.resume();
            return Err(error);
        }
        let admitted_before = self.state.borrow().last_admitted;

        let token = ClientToken(
            NEXT_CLIENT_TOKEN
                .next()
                .expect("BUG: a process attaches fewer than 2^64 - 1 text-input clients"),
        );

        // Before the client is reachable through `dispatch`, so no lock is
        // ever requested on a store that does not yet follow the frame. The
        // store is user code: a failure there rejects the client, which is
        // destroyed under containment (ADR-0281). The
        // store may request grants of stores behind this owner's gate, whose
        // settles park their failures there: one parked during a call that
        // then panics came first, and is the one raised. When the store took
        // the gate, what it parked stays for this owner's next turn, as any
        // grant's parked failure does.
        let mut installing = OwnerCalls::new();
        let installed = installing
            .run_parking(&self.gate, || {
                client.store.set_commit_gate(self.gate.clone());
            })
            .is_some();
        if installing.failed() {
            if installed && self.ensure_open().is_ok() {
                if let Some(payload) = installing.into_failure() {
                    self.gate.defer_failure(payload);
                }
            } else {
                drop_client_contained(client);
                installing.resume();
                return Err(self.ensure_open().err().unwrap_or(TextInputError::Closed));
            }
        }
        // A user-defined store may close the owner while installing its gate.
        // The rejected client was never admitted; its owners still retire
        // one at a time, store first, behind the close-mode failure fence.
        if let Err(error) = self.ensure_open() {
            let mut failure = ClosePanic::for_rejection(self.close_mode.mode());
            retire_rejected(&mut failure, client);
            failure.finish();
            return Err(error);
        }
        let mut calls = OwnerCalls::new();
        // If `set_commit_gate` re-entrantly admitted a newer client, stop
        // before touching the active client's composition.
        if self.state.borrow().last_admitted != admitted_before {
            return self.finish_superseded(client, calls);
        }
        // A replaced client's composition is committed before the incoming
        // client is installed, whatever order the fields hear of the focus
        // change in: the outgoing field's own completion arrives with a stale
        // token and does nothing. On a push or storeless backend the commit
        // runs here, through the path `complete_composition` takes; a failure
        // it raises is kept and the attach goes on. A pull host hears of it
        // as a completion queued ahead of the incoming focus, below.
        let outgoing = if self.is_pull() {
            None
        } else {
            self.state
                .borrow()
                .active
                .as_ref()
                .map(|active| Rc::clone(&active.client.store))
        };
        if let Some(store) = outgoing {
            self.complete_in_place(store, &mut calls);
            // The outgoing store's commit may have closed the owner.
            if let Err(error) = self.ensure_open() {
                if calls.failed() {
                    drop_client_contained(client);
                    calls.resume();
                    return Err(error);
                }
                let mut failure = ClosePanic::for_rejection(self.close_mode.mode());
                retire_rejected(&mut failure, client);
                failure.finish();
                return Err(error);
            }
        }
        if self.state.borrow().last_admitted != admitted_before {
            return self.finish_superseded(client, calls);
        }
        // Open, so close has not taken the capability.
        let platform = self.push_platform();
        let focus = self.is_pull().then(|| Rc::clone(&client.store));
        let pushed = platform.as_ref().map(|_| Rc::clone(&client.store));
        let transaction_open = self.is_transaction_open();
        let (enable_platform, enable_epoch, replaced) = {
            let mut state = self.state.borrow_mut();
            let replaced = state.active.replace(AttachedClient { token, client });
            state.last_admitted = Some(token);
            let enable_platform = platform.is_some() && !state.platform_enabled;
            let enable_epoch = if enable_platform {
                let epoch = state
                    .enable_epochs
                    .next()
                    .expect("BUG: fewer than 2^64 - 1 text-input enable transitions");
                state.platform_enable_epoch = Some(epoch);
                state.platform_may_be_enabled = true;
                Some(epoch)
            } else {
                None
            };
            if let Some(replaced) = &replaced {
                state.retire(replaced, transaction_open);
                if focus.is_some() {
                    state
                        .host_ops
                        .push_back(HostOp::Complete(Rc::clone(&replaced.client.store)));
                }
            }
            if let Some(store) = focus {
                state.host_ops.push_back(HostOp::Focus(Some(store)));
                if let Some(replaced) = &replaced {
                    let left = Rc::clone(&replaced.client.store);
                    state.host_ops.push_back(HostOp::Left(left));
                }
            }
            (enable_platform, enable_epoch, replaced)
        };

        if enable_platform
            && let Some(platform) = &platform
            && calls.run(|| platform.set_ime_allowed(true)).is_some()
        {
            // Enabled only if no newer enable attempt, detach, or close
            // superseded this call while it ran.
            let mut state = self.state.borrow_mut();
            if state.lifecycle == OwnerLifecycle::Open
                && state.active.is_some()
                && enable_epoch.is_some()
                && state.platform_enable_epoch == enable_epoch
            {
                state.platform_enabled = true;
            }
        }
        // A push platform reads no store, so it is told the incoming field's
        // status here and hears of each change through the store's observer,
        // which answers only while this client is the active one. The
        // platform's enable may have attached another client in its place,
        // whose observer this one must not replace.
        if let Some(platform) = &platform
            && let Some(store) = pushed
        {
            if self.is_active(token) {
                let observer: Rc<dyn TextStoreObserver> = Rc::new(PushStatusObserver {
                    owner: self.this.clone(),
                    token,
                });
                calls.run_parking(&self.gate, || store.set_observer(Some(observer)));
                self.tell_field_status(token, &store, platform, &mut calls);
            }
            // The platform's call may have detached the client, leaving this
            // clone the store's last owner.
            self.retire_store(store, &mut calls);
        }
        // Callback captures and custom stores may reenter through this owner.
        // Both owner state and platform enablement are committed first, and
        // the local capability clone is released before them: a store that
        // closes the owner and then panics must not leave this clone as the
        // backend's last owner, destroyed during that unwind. A failure the
        // replaced client's destruction parks is taken in time order.
        if let Some(platform) = platform {
            release_platform(platform, &mut calls);
        }
        if let Some(replaced) = replaced {
            self.retire_client(replaced.client, &mut calls);
        }
        // The host hears of the focus after the retirement, in the order the
        // owner's state changed. A failure already parked for this owner's
        // next turn stays there, ahead of what this attach parks behind it.
        self.apply_host_ops(&mut calls, HostTurn::Behind);
        // A diagnostic runs a user-installed subscriber.
        calls.run(|| tracing::trace!(token = token.0.get(), "IME client attached"));
        // The client is active and the token is the caller's: a failure here is
        // this owner's to report at its next turn, so it cannot take the token
        // with it. An owner closed meanwhile has no next turn, and the token
        // no use: the failure is raised.
        if self.ensure_open().is_ok() {
            if let Some(payload) = calls.into_failure() {
                self.gate.defer_failure(payload);
            }
        } else {
            calls.resume();
        }
        Ok(token)
    }

    fn finish_superseded(
        &self,
        client: TextInputClient,
        mut calls: OwnerCalls,
    ) -> Result<ClientToken, TextInputError> {
        self.retire_client(client, &mut calls);
        self.apply_host_ops(&mut calls, HostTurn::Behind);
        if self.ensure_open().is_ok() {
            if let Some(payload) = calls.into_failure() {
                self.gate.defer_failure(payload);
            }
        } else {
            calls.resume();
        }
        Err(TextInputError::Superseded)
    }

    fn detach(&self, token: ClientToken) -> Result<DetachOutcome, TextInputError> {
        self.gate.owner_entry(|| self.detach_entered(token))
    }

    fn detach_entered(&self, token: ClientToken) -> Result<DetachOutcome, TextInputError> {
        self.ensure_open()?;
        self.ensure_supported()?;
        let platform = self.push_platform();
        let pull = self.is_pull();

        let transaction_open = self.is_transaction_open();
        let (detached, disable_epoch) = {
            let mut state = self.state.borrow_mut();
            let active = state.active.take_if(|client| client.token == token);
            let mut disable_epoch = None;
            if let Some(active) = &active {
                state.retire(active, transaction_open);
                state.platform_enabled = false;
                if platform.is_some() {
                    let epoch = state
                        .enable_epochs
                        .next()
                        .expect("BUG: fewer than 2^64 - 1 text-input enable transitions");
                    state.platform_enable_epoch = Some(epoch);
                    disable_epoch = Some(epoch);
                }
                if pull {
                    let left = Rc::clone(&active.client.store);
                    state.host_ops.push_back(HostOp::Focus(None));
                    state.host_ops.push_back(HostOp::Left(left));
                }
            }
            (active, disable_epoch)
        };

        if let Some(detached) = detached {
            let mut calls = OwnerCalls::new();
            let disabled = calls
                .run(|| {
                    if let Some(platform) = &platform {
                        platform.set_ime_allowed(false);
                    }
                })
                .is_some();
            if disabled && let Some(disable_epoch) = disable_epoch {
                let mut state = self.state.borrow_mut();
                if state.lifecycle != OwnerLifecycle::Closed
                    && state.platform_enable_epoch == Some(disable_epoch)
                {
                    state.platform_may_be_enabled = false;
                }
            }
            if let Some(platform) = platform {
                release_platform(platform, &mut calls);
            }
            self.retire_client(detached.client, &mut calls);
            // A failure already parked stays for this owner's next turn, as
            // one the retirement did not park does.
            self.apply_host_ops(&mut calls, HostTurn::Behind);
            calls.run(|| tracing::trace!(token = token.0.get(), "IME client detached"));
            calls.resume();
            Ok(DetachOutcome::Detached)
        } else {
            // Released before the diagnostic, as on the active path: a
            // subscriber that closes this owner and then panics must not
            // leave this clone the backend's last owner during the unwind.
            let mut calls = OwnerCalls::new();
            release_platform(platform, &mut calls);
            calls.run(|| tracing::trace!(token = token.0.get(), "stale IME detach ignored"));
            calls.resume();
            Ok(DetachOutcome::Stale)
        }
    }

    fn set_cursor_area(&self, area: Bounds<f64>) -> Result<(), TextInputError> {
        self.gate.owner_entry(|| self.set_cursor_area_entered(area))
    }

    fn set_cursor_area_entered(&self, area: Bounds<f64>) -> Result<(), TextInputError> {
        self.ensure_open()?;
        self.ensure_supported()?;
        // A pull platform asks the store for geometry itself.
        if let Some(platform) = self.push_platform() {
            // The platform's code may close this owner and then panic: the
            // local capability clone is released inside the scope, not in
            // the unwind.
            let mut calls = OwnerCalls::new();
            calls.run(|| platform.set_ime_cursor_area(area));
            release_platform(platform, &mut calls);
            calls.resume();
        }
        Ok(())
    }

    /// Whether `token` names the active client of an open owner.
    fn is_active(&self, token: ClientToken) -> bool {
        let state = self.state.borrow();
        state.lifecycle == OwnerLifecycle::Open
            && state
                .active
                .as_ref()
                .is_some_and(|active| active.token == token)
    }

    /// Tell the push `platform` the status of `store`, the field `token`
    /// names, while that client is still the active one of an open owner:
    /// the store's own code may have moved focus or closed the owner. Both
    /// calls reach code whose grants park failures in the gate, so they are
    /// ordered against those failures as every owner call is.
    fn tell_field_status(
        &self,
        token: ClientToken,
        store: &Rc<dyn TextStore>,
        platform: &Rc<dyn PlatformTextInput>,
        calls: &mut OwnerCalls,
    ) {
        let Some(status) = calls.run_parking(&self.gate, || store.status()) else {
            return;
        };
        if self.is_active(token) {
            calls.run_parking(&self.gate, || platform.set_field_status(status));
        }
    }

    /// The field `token` names reported a status change: a push platform
    /// hears it while that field is the active one.
    fn field_status_changed(&self, token: ClientToken) {
        self.gate.owner_entry(|| {
            let store = {
                let state = self.state.borrow();
                state
                    .active
                    .as_ref()
                    .filter(|active| {
                        active.token == token && state.lifecycle == OwnerLifecycle::Open
                    })
                    .map(|active| Rc::clone(&active.client.store))
            };
            let Some(store) = store else {
                return;
            };
            let mut calls = OwnerCalls::new();
            if let Some(platform) = self.push_platform() {
                self.tell_field_status(token, &store, &platform, &mut calls);
                release_platform(platform, &mut calls);
            }
            self.retire_store(store, &mut calls);
            calls.resume();
        });
    }

    /// Commit the active client's composition, keeping its text: what a
    /// pointer-down in the presentation or an accepted close request does
    /// before its handlers run (ADR-0142 item 4).
    ///
    /// On a pull platform the host ends its composition; if it abandons it
    /// (or is gone), the owner clears the store's composing range itself.
    /// Elsewhere the owner does that directly. Inside a frame, or under
    /// another call on the host, the request is queued with its store and
    /// runs at the anchor or when that call returns.
    ///
    /// # Panics
    ///
    /// Resumes the first failure once every queued host operation has run:
    /// one parked in this presentation's gate before the call, then one of the
    /// store's queued grants or its observer, which run ahead of the host call,
    /// then one a grant settled inside a host call parked, then the host call's own
    /// panic. Later ones are retained.
    pub fn complete_composition(&self) {
        self.gate
            .owner_entry(|| self.complete_composition_entered());
    }

    fn complete_composition_entered(&self) {
        let store = {
            let state = self.state.borrow();
            if state.lifecycle != OwnerLifecycle::Open {
                return;
            }
            state
                .active
                .as_ref()
                .map(|active| Rc::clone(&active.client.store))
        };
        if let Some(store) = store {
            self.complete_store_composition(store);
        }
    }

    /// The active client's field was tapped: ask a pull-model host to show
    /// its soft keyboard over it (`TextStoreHost::show_keyboard`), queued
    /// behind the host operations already asked for, as a completion is. A
    /// push-model platform has no such request.
    ///
    /// # Panics
    ///
    /// Resumes the first failure the host call or a failure parked before
    /// it raised, once the queued host operations have run.
    pub(crate) fn show_keyboard(&self) {
        self.gate.owner_entry(|| self.show_keyboard_entered());
    }

    fn show_keyboard_entered(&self) {
        if !self.is_pull() {
            return;
        }
        let mut calls = OwnerCalls::new();
        {
            let mut state = self.state.borrow_mut();
            if state.lifecycle != OwnerLifecycle::Open {
                return;
            }
            let Some(store) = state
                .active
                .as_ref()
                .map(|active| Rc::clone(&active.client.store))
            else {
                return;
            };
            state.host_ops.push_back(HostOp::ShowKeyboard(store));
        }
        self.apply_host_ops(&mut calls, HostTurn::Own);
        calls.resume();
    }

    fn complete_store_composition(&self, store: Rc<dyn TextStore>) {
        let mut calls = OwnerCalls::new();
        if self.is_pull() {
            self.state
                .borrow_mut()
                .host_ops
                .push_back(HostOp::Complete(store));
            self.apply_host_ops(&mut calls, HostTurn::Own);
        } else {
            if !self.is_transaction_open() {
                calls.take_parked(&self.gate);
            }
            self.complete_in_place(store, &mut calls);
        }
        calls.resume();
    }

    /// End the composition of a push or storeless backend's `store`, and release it.
    ///
    /// The platform forgets its preedit first, so its input method never commits again what the store
    /// commits in place, nor sends it to the field that comes next. A platform that panics or reenters
    /// still has the store commit. The call reaches application code whose grants park failures, and
    /// may close this owner: the clone is released inside the scope, not by the commit's unwind.
    fn complete_in_place(&self, store: Rc<dyn TextStore>, calls: &mut OwnerCalls) {
        if let Some(platform) = self.push_platform() {
            let _ = calls.run_parking(&self.gate, || platform.discard_composition());
            release_platform(platform, calls);
        }
        // The commit settles a grant, which may park an owner failure. It is queued behind the shut
        // gate inside a frame, and behind the running grant when asked for from inside one on this
        // store, gate open or not: the store is then owed its anchor, or the close, whichever comes
        // first.
        self.end_composition(&store, calls);
        self.retire_store(store, calls);
    }

    /// End the composition of `store` in place, and owe the store a run of what waits in it then: the
    /// commit, where a grant runs or a frame is open.
    ///
    /// What the store owes from before runs first, each failure of it contained: application code that failed inside
    /// the request would take it down with it.
    fn end_composition(&self, store: &Rc<dyn TextStore>, calls: &mut OwnerCalls) {
        let _serving = CallCounter::enter(&self.serving);
        self.run_ahead(&**store, calls);
        calls.run_parking(&self.gate, || commit_in_place(&**store));
        self.owe_what_waits(store, calls);
    }

    /// Have `host` end the composition of `store`, as [`Self::end_composition`] does in place: a grant the host
    /// queued before would stay in the store with nobody to run it. Answers the store back where what ran ahead
    /// began a frame: the host is asked at the anchor that ends it.
    fn end_composition_through(
        &self,
        host: &dyn TextStoreHost,
        store: Rc<dyn TextStore>,
        calls: &mut OwnerCalls,
    ) -> Option<Rc<dyn TextStore>> {
        let _serving = CallCounter::enter(&self.serving);
        self.run_ahead(&*store, calls);
        let is_open = self.ensure_open().is_ok();
        if is_open && self.is_transaction_open() {
            return Some(store);
        }
        calls.run_parking(&self.gate, || {
            if is_open {
                if let Some(through) = complete_through(host, &store) {
                    if self.ensure_open().is_ok() {
                        self.state.borrow_mut().put_off(&store, &through);
                    } else {
                        // Closed or withdrawn from inside the host's call: it is asked for nothing more, and a
                        // close has taken what was put off before.
                        commit_in_place(&*through);
                    }
                } else {
                    self.state.borrow_mut().ended(&store);
                }
            } else {
                // What ran ahead closed this owner or withdrew it, and a host is asked for nothing more then.
                commit_in_place(&*store);
            }
        });
        self.owe_what_waits(&store, calls);
        // A host call that detached the client left this clone the store's last owner.
        self.retire_store(store, calls);
        None
    }

    /// Retire `store` through `calls`, unless the owner was withdrawn meanwhile:
    /// a withdrawn owner holds stores in `state.retired` so `close_with_mode`
    /// retires them under close-mode containment.
    fn retire_store(&self, store: Rc<dyn TextStore>, calls: &mut OwnerCalls) {
        {
            let mut state = self.state.borrow_mut();
            if state.lifecycle == OwnerLifecycle::Withdrawn {
                let is_active = state
                    .active
                    .as_ref()
                    .is_some_and(|active| Rc::ptr_eq(&active.client.store, &store));
                if !is_active {
                    push_unique(&mut state.retired, store);
                }
                return;
            }
        }
        calls.retire_parking(&self.gate, store);
    }

    /// Retire `client`'s independent owners (store, then session callback),
    /// holding non-active owners while withdrawn until `close_with_mode`.
    fn retire_client(&self, client: TextInputClient, calls: &mut OwnerCalls) {
        let TextInputClient {
            store,
            on_session_start,
        } = client;
        self.retire_store(store, calls);
        if let Some(callback) = on_session_start {
            {
                let mut state = self.state.borrow_mut();
                if state.lifecycle == OwnerLifecycle::Withdrawn {
                    let is_active = state
                        .active
                        .as_ref()
                        .and_then(|active| active.client.on_session_start.as_ref())
                        .is_some_and(|active| Rc::ptr_eq(active, &callback));
                    if !is_active
                        && !state
                            .retired_callbacks
                            .iter()
                            .any(|queued| Rc::ptr_eq(queued, &callback))
                    {
                        state.retired_callbacks.push(callback);
                    }
                    return;
                }
            }
            calls.retire_parking(&self.gate, callback);
        }
    }

    fn run_ahead(&self, store: &dyn TextStore, calls: &mut OwnerCalls) {
        run_through_failures(store, |run| calls.run_parking(&self.gate, run).is_some());
    }

    /// Whether grants wait in `store`. One that fails to say may hold some.
    fn waits(&self, store: &dyn TextStore, calls: &mut OwnerCalls) -> bool {
        let pending = calls.run_parking(&self.gate, || store.pending_grants());
        pending.is_none_or(|pending| pending > 0)
    }

    /// Record that `store` is owed a run where grants wait in it, whoever queued them, for the anchor or the close to
    /// make (whichever comes first). The gate does not tell: a grant ahead of a commit that fails leaves it queued
    /// with the gate open.
    /// An owner withdrawn meanwhile is still to be closed.
    fn owe_what_waits(&self, store: &Rc<dyn TextStore>, calls: &mut OwnerCalls) {
        if !self.waits(&**store, calls) {
            return;
        }
        let mut state = self.state.borrow_mut();
        if state.lifecycle == OwnerLifecycle::Closed {
            // The store's own code closed this owner meanwhile, and the close opened the gate before the commit
            // was recorded: it runs now, inside `self.serving` so `ensure_serving` admits the store's locks.
            drop(state);
            let _serving = CallCounter::enter(&self.serving);
            self.run_ahead(&**store, calls);
        } else {
            push_unique(&mut state.completing, Rc::clone(store));
        }
    }

    /// Apply the queued host operations, oldest first, inside `calls`. They
    /// wait while a host call is running (its return drains them) or the
    /// frame transaction is open (the anchor drains them).
    ///
    /// The host is platform code that reaches application code (a text
    /// service editing a store settles its grant), so each call goes
    /// through `calls` like any owner code: the operation, its store and
    /// the host clone are taken from the queue before the call; on the
    /// owner's own turn ([`HostTurn::Own`]) a failure parked in this
    /// presentation's gate is taken before the call (it came earlier), and
    /// one a grant the call ran parked is taken after it, ahead of the
    /// call's own panic, unless the gate already held one. A failing operation releases its values and the
    /// queue goes on, so a panicking focus change does not strand the
    /// completion behind it; the first failure stays authoritative.
    fn apply_host_ops(&self, calls: &mut OwnerCalls, turn: HostTurn) {
        loop {
            if self.host_depth.get() > 0 || self.is_transaction_open() {
                return;
            }
            let (op, host) = {
                let mut state = self.state.borrow_mut();
                if state.lifecycle != OwnerLifecycle::Open {
                    return;
                }
                let Some(host) = self.pull_host() else {
                    return;
                };
                let Some(op) = state.host_ops.pop_front() else {
                    return;
                };
                if let HostOp::Focus(Some(_)) = &op {
                    state.host_focused = true;
                }
                (op, host)
            };
            {
                let _call = CallCounter::enter(&self.host_depth);
                if turn == HostTurn::Own {
                    calls.take_parked(&self.gate);
                }
                match op {
                    HostOp::Focus(store) => {
                        let unfocusing = store.is_none();
                        self.autofill.store_given();
                        let completed = calls
                            .run_parking(&self.gate, || host.focus_store(store))
                            .is_some();
                        if unfocusing && completed {
                            let mut state = self.state.borrow_mut();
                            if state.lifecycle != OwnerLifecycle::Closed {
                                state.host_focused = false;
                            }
                        }
                    }
                    HostOp::Left(store) => {
                        self.owe_what_waits(&store, calls);
                        self.retire_store(store, calls);
                    }
                    HostOp::Complete(store) => {
                        if let Some(store) = self.end_composition_through(&*host, store, calls) {
                            let op = HostOp::Complete(store);
                            self.state.borrow_mut().host_ops.push_front(op);
                        }
                    }
                    HostOp::ShowKeyboard(store) => {
                        calls.run_parking(&self.gate, || host.show_keyboard(&store));
                        self.retire_store(store, calls);
                    }
                }
            }
            // A host call that closed the owner left this clone the host's
            // last owner: framework-owned, it is released even after a
            // failure, contained.
            release_platform(host, calls);
        }
    }

    /// Deliver a push-model platform event to the active client, if any.
    ///
    /// [`ImeEvent::Enabled`] runs the client's session-start callback and
    /// edits nothing; every other event is projected onto the client's store
    /// ([`project_ime_event`]). A projection the store refuses is logged, at
    /// once or when its queued grant runs,
    /// not propagated: the platform has no one to hand the error back to.
    ///
    /// The client is cloned out before use so the store's grant may
    /// reentrantly attach, detach, or close without colliding with a
    /// `RefCell` borrow.
    ///
    /// # Panics
    ///
    /// Resumes a panic the owner's code raised after a grant (a field's
    /// `on_changed`), which the store parked in this presentation's gate —
    /// during this projection or before the dispatch, whatever path it then
    /// takes — once the event is handled: the grant stands, and the failure
    /// reaches the caller's report. The earliest failure wins: one parked
    /// before the dispatch, then one parked by a grant the session-start
    /// callback or the projection ran, then that callback's or projection's
    /// own panic; later ones are retained.
    pub fn dispatch(&self, event: &ImeEvent) {
        self.gate.owner_entry(|| self.dispatch_entered(event));
    }

    fn dispatch_entered(&self, event: &ImeEvent) {
        if self.lifecycle() == OwnerLifecycle::Withdrawn {
            // Parked failures stay in the gate for `close_with_mode`.
            return;
        }
        let mut calls = OwnerCalls::new();
        // A failure parked by a grant before this dispatch (one the platform
        // requested directly) is this turn's to report, on every path, and it
        // came before anything this dispatch raises.
        calls.take_parked(&self.gate);
        let client = {
            let state = self.state.borrow();
            (state.lifecycle == OwnerLifecycle::Open)
                .then(|| state.active.as_ref().map(|active| active.client.clone()))
                .flatten()
        };
        if let Some(client) = client {
            if matches!(event, ImeEvent::Enabled) {
                if let Some(on_session_start) = &client.on_session_start {
                    calls.run_parking(&self.gate, || on_session_start());
                }
            } else if let Some(Err(error)) = calls.run_parking(&self.gate, || {
                project_ime_event(&*client.store, event, report_refused_ime_event)
            }) {
                // A diagnostic runs a user-installed subscriber.
                calls.run(|| report_refused_ime_event(error));
            }
            // A grant or callback that detached the client left this clone its
            // last owner, and its destruction may settle a grant of its own.
            self.retire_client(client, &mut calls);
        }
        calls.resume();
    }

    /// Open or close this presentation's frame transaction: while it is
    /// open, the gate every attached store follows is shut.
    pub fn set_transaction_open(&self, open: bool) {
        self.gate.set_open(!open);
    }

    /// Whether this presentation's frame transaction is open.
    #[must_use]
    pub fn is_transaction_open(&self) -> bool {
        self.gate.is_shut()
    }

    /// Record whether this presentation's UI runtime is checked out of its
    /// owner's slot: while it is, a store this owner attached admits only
    /// this owner's own calls, and a platform entry reaching it from
    /// elsewhere (a nested message loop) is refused a synchronous lock and
    /// queues an asynchronous one, for the anchor that ends the checkout
    /// (ADR-0142 item 6).
    pub fn set_checked_out(&self, checked_out: bool) {
        self.gate.set_checked_out(checked_out);
    }

    /// Whether a failure owner code raised after a grant waits in this
    /// presentation's gate: a grant the platform asked for outside any
    /// dispatch or anchor parked it, and the next
    /// [`Self::run_deferred_grants`] reports it.
    #[must_use]
    pub fn holds_failure(&self) -> bool {
        self.gate.holds_failure()
    }

    /// Run what waited for the frame to close: first the pull host's queued
    /// operations, then the grants queued while commits were closed — those
    /// of the stores replaced or detached during the frame, in that order,
    /// then the active client's. The composition root calls this once the
    /// frame returns; returns how many grants ran.
    ///
    /// # Panics
    ///
    /// Resumes the first failure, after everything else has run: an owner
    /// panic a store parked in this presentation's gate while settling a
    /// grant since the last anchor, then the host operations' failures (one
    /// a grant settled inside a host call parked before that call's own),
    /// then a grant that panicked, or one parked while settling here. Later
    /// ones are retained. A panicking host operation does not hold the
    /// grants back.
    pub fn run_deferred_grants(&self) -> usize {
        self.gate.owner_entry(|| self.run_deferred_grants_entered())
    }

    fn run_deferred_grants_entered(&self) -> usize {
        if self.is_transaction_open() || self.lifecycle() == OwnerLifecycle::Withdrawn {
            // Nothing could run: retired stores and parked failures wait for
            // the anchor that closes this transaction, or for `close_with_mode`
            // once the owner has been withdrawn.
            return 0;
        }
        // An owner failure parked since the last turn came before anything
        // this anchor runs.
        let mut calls = OwnerCalls::new();
        calls.take_parked(&self.gate);
        self.apply_host_ops(&mut calls, HostTurn::Own);
        let ran = self.run_store_grants(&mut calls);
        self.forget_what_ended(&mut calls);
        self.tell_autofill(&mut calls);
        calls.resume();
        ran
    }

    /// Forget the compositions the host had put off and has ended since. A store that cannot say, as one inside a
    /// grant, is asked again at the next anchor.
    fn forget_what_ended(&self, calls: &mut OwnerCalls) {
        if self.ensure_open().is_err() {
            return;
        }
        let put_off = self.state.borrow().put_off.clone();
        for owed in put_off {
            if self.ensure_open().is_err() {
                break;
            }
            let Some(store) = owed.store.upgrade() else {
                continue;
            };
            let composes = calls.run_parking(&self.gate, || {
                store.read_now(|session| session.composition().is_some())
            });
            if let Some(Ok(false)) = composes {
                let mut state = self.state.borrow_mut();
                state.put_off.retain(|known| known.ticket != owed.ticket);
            }
            self.retire_store(store, calls);
        }
    }

    /// The store half of [`Self::run_deferred_grants`], inside its `calls`.
    fn run_store_grants(&self, calls: &mut OwnerCalls) -> usize {
        let (retired, completing, active) = {
            let mut state = self.state.borrow_mut();
            let active = state
                .active
                .as_ref()
                .map(|active| Rc::clone(&active.client.store));
            (
                std::mem::take(&mut state.retired),
                state.completing.clone(),
                active,
            )
        };
        let mut stores = retired;
        for store in completing.into_iter().chain(active) {
            push_unique(&mut stores, store);
        }
        let mut ran = 0;
        for index in 0..stores.len() {
            if self.is_transaction_open() || self.ensure_open().is_err() {
                self.retain_pending_stores(&mut stores, index);
                break;
            }
            run_through_failures(&*stores[index], |run| {
                let count = calls.run_parking(&self.gate, run);
                ran += count.unwrap_or(0);
                count.is_some() || self.is_transaction_open() || self.ensure_open().is_err()
            });
            if self.is_transaction_open() || self.ensure_open().is_err() {
                // A store may have a tail behind a newly shut gate, and later
                // ones were not run.
                self.retain_pending_stores(&mut stores, index);
                break;
            }
        }
        match self.lifecycle() {
            OwnerLifecycle::Withdrawn => {
                // A grant withdrew the owner mid-loop: keep every store for
                // `close_with_mode` without querying `pending_grants` or
                // dropping user-owned stores early.
                self.retain_pending_stores(&mut stores, 0);
                return ran;
            }
            OwnerLifecycle::Closed => {
                for store in stores {
                    self.retire_store(store, calls);
                }
                return ran;
            }
            OwnerLifecycle::Open => {}
        }
        // Grants still wait in a store that goes on failing, and in one with a grant that runs now, whose code
        // this anchor was called from. The others ran to completion: a commit they owed is done.
        let mut waiting = Vec::new();
        let mut done = Vec::new();
        let mut remaining = stores.into_iter();
        while let Some(store) = remaining.next() {
            if self.waits(&*store, calls) {
                waiting.push(store);
            } else {
                done.push(store);
            }
            match self.lifecycle() {
                OwnerLifecycle::Withdrawn => {
                    let mut all = done;
                    all.append(&mut waiting);
                    all.extend(remaining);
                    self.retain_pending_stores(&mut all, 0);
                    return ran;
                }
                OwnerLifecycle::Closed => {
                    done.extend(remaining);
                    break;
                }
                OwnerLifecycle::Open => {}
            }
        }
        self.state
            .borrow_mut()
            .completing
            .retain(|owed| !done.iter().any(|ran| Rc::ptr_eq(ran, owed)));
        self.retain_pending_stores(&mut waiting, 0);
        // Closed by a store meanwhile, the owner took none of them.
        done.append(&mut waiting);
        for store in done {
            self.retire_store(store, calls);
        }
        ran
    }

    fn retain_pending_stores(&self, stores: &mut Vec<Rc<dyn TextStore>>, from: usize) {
        let mut state = self.state.borrow_mut();
        if state.lifecycle != OwnerLifecycle::Closed {
            // The active store is not requeued: the next anchor runs it as the
            // active client, and listing it twice would run its grants twice.
            // Each dropped handle is a clone the active slot or the queue
            // still holds, so dropping it runs no user code.
            let mut pending = Vec::with_capacity(stores.len() - from + state.retired.len());
            let active = state
                .active
                .as_ref()
                .map(|active| Rc::clone(&active.client.store));
            for store in stores
                .drain(from..)
                .chain(std::mem::take(&mut state.retired))
            {
                if !active
                    .as_ref()
                    .is_some_and(|active| Rc::ptr_eq(active, &store))
                {
                    push_unique(&mut pending, store);
                }
            }
            state.retired = pending;
        }
        // Closing explicitly cancels the tail; its owners retire outside this borrow.
    }

    /// Close this presentation's text-input owner.
    ///
    /// Closing is idempotent. If a client is active, the exact capability
    /// owned by this presentation is disabled once. Existing weak handles
    /// subsequently return [`TextInputError::Closed`].
    ///
    /// The close is the presentation's last turn: it ends a frame
    /// transaction still open, so the completions queued in it commit, through
    /// the host or in place, before their stores are retired. A store that
    /// owes such a commit, or one the host had put off, runs its queued grants first, in request order; the
    /// grants every other store queued behind the frame are cancelled.
    pub fn close(&self) {
        self.close_with_mode(CloseMode::Ordinary);
    }

    pub(crate) fn close_tombstone(&self) -> CloseTombstone {
        self.close_mode.clone()
    }

    pub(crate) fn close_with_mode(&self, mode: CloseMode) {
        self.gate.owner_entry(|| self.close_with_mode_entered(mode));
    }

    fn close_with_mode_entered(&self, mode: CloseMode) {
        let mut failure = ClosePanic::for_close(mode, self.close_mode.clone());
        let (
            retired,
            retired_callbacks,
            completing,
            mut put_off,
            active,
            host_ops,
            host_focused,
            disable_platform,
        ) = {
            let mut state = self.state.borrow_mut();
            if state.lifecycle == OwnerLifecycle::Closed {
                return;
            }
            state.lifecycle = OwnerLifecycle::Closed;
            state.platform_enabled = false;
            state.platform_enable_epoch = None;
            let active = state.active.take();
            let disable_platform =
                active.is_some() || std::mem::replace(&mut state.platform_may_be_enabled, false);
            (
                std::mem::take(&mut state.retired),
                std::mem::take(&mut state.retired_callbacks),
                std::mem::take(&mut state.completing),
                std::mem::take(&mut state.put_off),
                active,
                std::mem::take(&mut state.host_ops),
                std::mem::replace(&mut state.host_focused, false),
                disable_platform,
            )
        };
        // The close is this presentation's last turn, so it ends a frame
        // transaction still open: no anchor follows it. A queued completion
        // then commits through the host or, abandoned, in place now, before
        // its store is retired, instead of queueing a grant no one runs
        // (ADR-0142 items 4 and 6).
        self.gate.set_open(true);
        // A commit a push or storeless backend queued behind the frame is
        // accepted work: the stores that owe one run their queued grants,
        // oldest request first, so the commit lands behind the grants
        // accepted before it. Every other store's queued grants are
        // cancelled with it below. After a failure the rest are retired, as
        // the rest of a failed close is.
        for store in completing {
            // One the host put off is committed right behind what the store runs, whatever fails there.
            let owed = (put_off.iter())
                .position(|owed| std::ptr::addr_eq(owed.store.as_ptr(), Rc::as_ptr(&store)))
                .map(|at| put_off.remove(at));
            if !failure.preserving() {
                self.commit_at_close(&store, &mut failure, || Some(owed?.through(&store)));
            }
            close_retire(&self.gate, &mut failure, store);
        }
        let backend = self.backend.replace(TextInputBackend::Unsupported);
        match &backend {
            TextInputBackend::Push(platform) if disable_platform => {
                close_host_call(&self.gate, &mut failure, || platform.set_ime_allowed(false));
            }
            TextInputBackend::Pull(host) => {
                self.close_host(&**host, host_ops, put_off, host_focused, &mut failure);
                self.close_autofill(&**host, &mut failure);
            }
            _ => {}
        }
        // Framework-owned: released before the clients below, through
        // `close_retire` so a store held by a pull host that parks a failure
        // on drop cannot promote it ahead of an earlier close failure.
        close_retire(&self.gate, &mut failure, backend);
        if let Some(active) = active {
            let TextInputClient {
                store,
                on_session_start,
            } = active.client;
            close_retire(&self.gate, &mut failure, store);
            close_retire(&self.gate, &mut failure, on_session_start);
        }
        for store in retired {
            close_retire(&self.gate, &mut failure, store);
        }
        for callback in retired_callbacks {
            close_retire(&self.gate, &mut failure, callback);
        }
        // A failure a store parked for this presentation's next turn came
        // before the close; this is that turn. One a call of the close parked
        // and then returned came before the close's later failures; one a
        // call's unwind parked was ordered behind that call's panic already
        // ([`close_host_call`]).
        if let Some(parked) = self.gate.take_failure() {
            failure.keep_earlier(parked);
        }
        failure.finish();
    }

    /// End the composition of `store` as this owner closes: what the store owes from before runs first, each
    /// failure of it contained, and then the store `ask` answers, if any, is committed in place. Nothing follows
    /// a close, so nothing is owed for a commit left queued.
    fn commit_at_close(
        &self,
        store: &Rc<dyn TextStore>,
        failure: &mut ClosePanic,
        ask: impl FnOnce() -> Option<Rc<dyn TextStore>>,
    ) {
        let _serving = CallCounter::enter(&self.serving);
        run_through_failures(&**store, |run| {
            close_host_call(&self.gate, failure, run).is_some()
        });
        close_host_call(&self.gate, failure, || {
            if let Some(through) = ask() {
                commit_in_place(&*through);
            }
        });
    }

    /// The pull host's part of a close: the compositions it had put off are
    /// committed in place, then the queued operations run in order
    /// (a close commits what the user typed, in the store it was asked for,
    /// after the focus changes queued before it), and a host left focused on
    /// a store is told `None`. After a failure the rest are retired, not
    /// run, and the final `None` still is. Every host call counts as one, so
    /// anything it reaches that asks for another is refused by the closed
    /// lifecycle instead of nesting.
    fn close_host(
        &self,
        host: &dyn TextStoreHost,
        ops: VecDeque<HostOp>,
        put_off: Vec<PutOff>,
        mut focused: bool,
        failure: &mut ClosePanic,
    ) {
        let _call = CallCounter::enter(&self.host_depth);
        // What was put off was asked for before what still waits.
        for owed in put_off {
            let Some(store) = owed.store.upgrade() else {
                continue;
            };
            if !failure.preserving() {
                self.commit_at_close(&store, failure, || Some(owed.through(&store)));
            }
            close_retire(&self.gate, failure, store);
        }
        for op in ops {
            if failure.preserving() {
                close_retire(&self.gate, failure, op);
                continue;
            }
            match op {
                HostOp::Focus(store) => {
                    let names_store = store.is_some();
                    // An unwind leaves the host's focus unknown: the final
                    // `None` then clears it.
                    focused = close_host_call(&self.gate, failure, || host.focus_store(store))
                        .is_none_or(|()| names_store);
                }
                HostOp::Complete(store) => {
                    // A host that defers it is not waited for.
                    self.commit_at_close(&store, failure, || complete_through(host, &store));
                    close_retire(&self.gate, failure, store);
                }
                // A closing presentation shows no keyboard: the field's
                // focus goes with it.
                HostOp::Left(store) | HostOp::ShowKeyboard(store) => {
                    close_retire(&self.gate, failure, store);
                }
            }
        }
        if focused {
            close_host_call(&self.gate, failure, || host.focus_store(None));
        }
    }

    /// Refuse every later caller without running user code; a later
    /// [`Self::close_with_mode`] still disables the platform and retires the
    /// clients (ADR-0123).
    pub(crate) fn withdraw(&self) {
        let mut state = self.state.borrow_mut();
        if state.lifecycle == OwnerLifecycle::Open {
            state.lifecycle = OwnerLifecycle::Withdrawn;
        }
    }

    /// Whether `token` currently names the active client.
    #[must_use]
    pub fn is_attached(&self, token: ClientToken) -> bool {
        self.state
            .borrow()
            .active
            .as_ref()
            .is_some_and(|client| client.token == token)
    }

    /// Whether a field holds the presentation's text input, so that an event dispatched now
    /// reaches one.
    #[must_use]
    pub fn has_client(&self) -> bool {
        let state = self.state.borrow();
        state.lifecycle == OwnerLifecycle::Open && state.active.is_some()
    }

    /// Ask the active client's field to perform `command`, as the platform's edit menu asks it
    /// ([`TextStore::perform_edit_command`]): whether it did. `false` with no active client.
    ///
    /// The field's own code runs with nothing of this owner borrowed.
    ///
    /// # Panics
    ///
    /// Resumes the first failure: one parked in this presentation's gate before the call, then one
    /// a grant the command ran parked, then the command's own.
    pub fn perform_edit_command(&self, command: EditCommand) -> bool {
        self.gate
            .owner_entry(|| self.perform_edit_command_entered(command))
    }

    fn perform_edit_command_entered(&self, command: EditCommand) -> bool {
        let store = {
            let state = self.state.borrow();
            (state.lifecycle == OwnerLifecycle::Open)
                .then(|| {
                    state
                        .active
                        .as_ref()
                        .map(|active| Rc::clone(&active.client.store))
                })
                .flatten()
        };
        let Some(store) = store else {
            return false;
        };
        let mut calls = OwnerCalls::new();
        calls.take_parked(&self.gate);
        let performed = calls.run_parking(&self.gate, || store.perform_edit_command(command));
        // The command may have detached the client and left this clone the store's last owner.
        self.retire_store(store, &mut calls);
        calls.resume();
        performed == Some(true)
    }
}

impl std::fmt::Debug for TextInputOwner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        #[derive(Debug)]
        enum BackendKind {
            Push,
            Pull,
            Unsupported,
        }

        let (lifecycle, active_token, queued_host_ops) = {
            let state = self.state.borrow();
            (
                state.lifecycle,
                state.active.as_ref().map(|client| client.token),
                state.host_ops.len(),
            )
        };
        let backend = match *self.backend.borrow() {
            TextInputBackend::Push(_) => BackendKind::Push,
            TextInputBackend::Pull(_) => BackendKind::Pull,
            TextInputBackend::Unsupported => BackendKind::Unsupported,
        };
        f.debug_struct("TextInputOwner")
            .field("lifecycle", &lifecycle)
            .field("transaction_open", &!self.gate.is_open())
            .field("active_token", &active_token)
            .field("backend", &backend)
            .field("queued_host_ops", &queued_host_ops)
            .finish_non_exhaustive()
    }
}

impl Drop for TextInputOwner {
    fn drop(&mut self) {
        let mut failure = ClosePanic::for_close(CloseMode::Ordinary, self.close_mode.clone());
        let state = self.state.get_mut();
        let disable = state.lifecycle != OwnerLifecycle::Closed
            && (state.active.is_some()
                || std::mem::replace(&mut state.platform_may_be_enabled, false));
        state.lifecycle = OwnerLifecycle::Closed;
        state.platform_enabled = false;
        state.platform_enable_epoch = None;
        let active = state.active.take();
        let retired = std::mem::take(&mut state.retired);
        let retired_callbacks = std::mem::take(&mut state.retired_callbacks);
        let completing = std::mem::take(&mut state.completing);
        let host_ops = std::mem::take(&mut state.host_ops);
        let host_focused = std::mem::replace(&mut state.host_focused, false);
        // Keep backend custody outside the invocation, including a callback
        // that releases its other last owner before it unwinds.
        let backend = std::mem::replace(self.backend.get_mut(), TextInputBackend::Unsupported);
        // An owner dropped without a close runs no queued completion; it
        // only takes its store away from the host. Each operation and store
        // retires on its own, as a close retires them: one collection
        // dropped whole would destroy the rest during the first's unwind,
        // and a second panicking destructor would abort. After a failure
        // the tail is still destroyed, each contained (ADR-0281).
        for op in host_ops {
            close_retire(&self.gate, &mut failure, op);
        }
        for store in completing {
            close_retire(&self.gate, &mut failure, store);
        }
        match &backend {
            TextInputBackend::Push(platform) if disable => {
                close_host_call(&self.gate, &mut failure, || platform.set_ime_allowed(false));
            }
            TextInputBackend::Pull(host) if host_focused => {
                close_host_call(&self.gate, &mut failure, || host.focus_store(None));
            }
            _ => {}
        }
        if let TextInputBackend::Pull(host) = &backend {
            self.close_autofill(&**host, &mut failure);
        }
        close_retire(&self.gate, &mut failure, backend);
        if let Some(active) = active {
            let TextInputClient {
                store,
                on_session_start,
            } = active.client;
            close_retire(&self.gate, &mut failure, store);
            close_retire(&self.gate, &mut failure, on_session_start);
        }
        for store in retired {
            close_retire(&self.gate, &mut failure, store);
        }
        for callback in retired_callbacks {
            close_retire(&self.gate, &mut failure, callback);
        }
        if let Some(parked) = self.gate.take_failure() {
            failure.keep_earlier(parked);
        }
        failure.finish_contained();
    }
}
/// Weak, owner-local text-input capability stored by mounted widgets.
#[derive(Clone)]
pub struct TextInputHandle {
    owner: Weak<TextInputOwner>,
    close_mode: CloseTombstone,
}

impl TextInputHandle {
    fn owner(&self) -> Result<Rc<TextInputOwner>, TextInputError> {
        self.owner.upgrade().ok_or(TextInputError::OwnerGone)
    }

    /// Attach `client` as this presentation's active IME client, installing
    /// the presentation's commit gate into its store.
    ///
    /// Once the client is active the token is returned: a failure after that
    /// point (enabling the platform, retiring the client it replaced, telling
    /// a pull host the store) waits
    /// in the presentation's gate for its next dispatch, anchor or close.
    ///
    /// # Panics
    ///
    /// Resumes a failure that rejects the client before it is active (its
    /// store failing to take the gate, or a closed owner's retirement of
    /// it), and one after it when the owner closed meanwhile.
    ///
    /// # Errors
    ///
    /// [`TextInputError::Closed`] or [`TextInputError::OwnerGone`] once the
    /// presentation is closing or gone, [`TextInputError::Unsupported`]
    /// when it has no platform text input, and [`TextInputError::Superseded`]
    /// when a re-entrant `attach` admits a newer client first.
    pub fn attach(&self, client: TextInputClient) -> Result<ClientToken, TextInputError> {
        match self.owner() {
            Ok(owner) => owner.attach(client),
            Err(error) => {
                let mut failure = ClosePanic::for_rejection(self.close_mode.mode());
                retire_rejected(&mut failure, client);
                failure.finish();
                Err(error)
            }
        }
    }

    /// Whether a store of the presentation still takes locks: while the presentation does
    /// ([`Self::ensure_open`]), and once it is closed for its owner's own run of the work accepted by then, such as a
    /// composition's commit queued behind the frame the close cut short.
    ///
    /// # Errors
    ///
    /// [`TextInputError::Closed`] or [`TextInputError::OwnerGone`]: a store refuses every lock.
    pub fn ensure_serving(&self) -> Result<(), TextInputError> {
        self.owner()?.ensure_serving()
    }

    /// Whether the presentation still takes text input.
    ///
    /// # Errors
    ///
    /// [`TextInputError::Closed`] or [`TextInputError::OwnerGone`] once the
    /// presentation is closing or gone.
    pub fn ensure_open(&self) -> Result<(), TextInputError> {
        self.owner()?.ensure_open()
    }

    /// Detach `token` if it still names the active client.
    ///
    /// # Errors
    ///
    /// [`TextInputError::Closed`] or [`TextInputError::OwnerGone`] once the
    /// presentation is closing or gone, and [`TextInputError::Unsupported`]
    /// when it has no platform text input.
    pub fn detach(&self, token: ClientToken) -> Result<DetachOutcome, TextInputError> {
        self.owner()?.detach(token)
    }

    /// Update the platform IME candidate/composition area. A pull platform
    /// reads geometry from the store instead, so there it does nothing.
    ///
    /// # Errors
    ///
    /// [`TextInputError::Closed`] or [`TextInputError::OwnerGone`] once the
    /// presentation is closing or gone, and [`TextInputError::Unsupported`]
    /// when it has no platform text input.
    pub fn set_cursor_area(&self, area: Bounds<f64>) -> Result<(), TextInputError> {
        self.owner()?.set_cursor_area(area)
    }

    /// Commit `token`'s composition, keeping its text, as
    /// [`TextInputOwner::complete_composition`] does for the active client;
    /// a stale token is a no-op. What a field does before blur, paste or
    /// undo (ADR-0142 item 4).
    ///
    /// # Errors
    ///
    /// [`TextInputError::Closed`] or [`TextInputError::OwnerGone`] once the
    /// presentation is closing or gone.
    pub fn complete_composition(&self, token: ClientToken) -> Result<(), TextInputError> {
        let owner = self.owner()?;
        owner.ensure_open()?;
        if owner.is_attached(token) {
            owner.complete_composition();
        }
        Ok(())
    }

    /// `token`'s field was tapped while it holds the input: show the soft
    /// keyboard over it through the window's text-store host, for the
    /// active client; a stale token is a no-op. What a field does on its own
    /// tap, so a keyboard the user put away returns.
    ///
    /// # Errors
    ///
    /// [`TextInputError::Closed`] or [`TextInputError::OwnerGone`] once the
    /// presentation is closing or gone.
    pub fn show_keyboard(&self, token: ClientToken) -> Result<(), TextInputError> {
        let owner = self.owner()?;
        owner.ensure_open()?;
        if owner.is_attached(token) {
            owner.show_keyboard();
        }
        Ok(())
    }

    /// Who draws the selection UI of `token`'s field while it holds the
    /// input: the pull host's answer ([`TextStoreHost::selection_ui`]) for
    /// the active client, the field itself for a push platform, a stale
    /// token or a closing presentation.
    #[must_use]
    pub fn selection_ui(&self, token: ClientToken) -> SelectionUi {
        let Ok(owner) = self.owner() else {
            return SelectionUi::Field;
        };
        if owner.ensure_open().is_err() || !owner.is_attached(token) {
            return SelectionUi::Field;
        }
        owner
            .pull_host()
            .map_or(SelectionUi::Field, |host| host.selection_ui())
    }
}

impl std::fmt::Debug for TextInputHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TextInputHandle")
            .field("owner_alive", &self.owner.strong_count().gt(&0))
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {

    use crate::testing::InMemoryTextStore;

    use super::*;

    static_assertions::assert_not_impl_any!(TextInputHandle: Send, Sync);
    static_assertions::assert_not_impl_any!(TextInputOwner: Send, Sync);

    #[derive(Debug, Clone, PartialEq)]
    enum PlatformCall {
        Allowed(bool),
        CursorArea(Bounds<f64>),
        Discard,
    }

    #[derive(Default)]
    struct RecordingTextInput {
        calls: RefCell<Vec<PlatformCall>>,
    }

    impl RecordingTextInput {
        fn calls(&self) -> Vec<PlatformCall> {
            self.calls.borrow().clone()
        }
    }

    impl PlatformTextInput for RecordingTextInput {
        fn set_ime_allowed(&self, allowed: bool) {
            self.calls.borrow_mut().push(PlatformCall::Allowed(allowed));
        }

        fn set_ime_cursor_area(&self, area: Bounds<f64>) {
            self.calls.borrow_mut().push(PlatformCall::CursorArea(area));
        }

        fn set_field_status(&self, _status: flui_platform::text::store::TextStoreStatus) {}

        fn discard_composition(&self) {
            self.calls.borrow_mut().push(PlatformCall::Discard);
        }
    }

    fn owner_with_recorder() -> (Rc<TextInputOwner>, Rc<RecordingTextInput>) {
        let recorder = Rc::new(RecordingTextInput::default());
        let capability: Rc<dyn PlatformTextInput> = recorder.clone(); // test exercises the real erased OS-capability boundary.
        (
            TextInputOwner::new(TextInputBackend::Push(capability)),
            recorder,
        )
    }

    fn client(store: &Rc<InMemoryTextStore>) -> TextInputClient {
        let store: Rc<dyn TextStore> = store.clone(); // the owner holds the field's store through the erased contract.
        TextInputClient::new(store)
    }

    fn empty_client() -> TextInputClient {
        client(&InMemoryTextStore::new(""))
    }

    #[test]
    fn stale_detach_cannot_disable_the_replacement_connection() {
        let (owner, platform) = owner_with_recorder();
        let handle = owner.handle();
        let first = handle.attach(empty_client()).expect("first connection");
        let second = handle
            .attach(empty_client())
            .expect("replacement connection");

        assert_eq!(
            handle.detach(first).expect("owner open"),
            DetachOutcome::Stale
        );
        assert!(owner.is_attached(second));
        assert_eq!(
            platform.calls(),
            [PlatformCall::Allowed(true), PlatformCall::Discard],
            "the replaced field's preedit goes, and the input method stays on"
        );

        assert_eq!(
            handle.detach(second).expect("owner open"),
            DetachOutcome::Detached
        );
        assert_eq!(
            platform.calls(),
            [
                PlatformCall::Allowed(true),
                PlatformCall::Discard,
                PlatformCall::Allowed(false)
            ]
        );
    }
}
