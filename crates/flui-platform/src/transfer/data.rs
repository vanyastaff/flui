//! Data-transfer vocabulary and the drag-and-drop transport (ADR-0312).
//!
//! System drag-and-drop runs one seven-stage transport: offer → negotiation →
//! request → async delivery → decoding → drop action →
//! completion/cancellation. The clipboard is not on it: it reads plain text
//! through `ClipboardHandle`, and a richer read, when a widget needs one,
//! names its formats in this module's payload vocabulary rather than polling
//! an offer (ADR-0312 §6, §7). This module defines the stage artifacts:
//!
//! - [`DataTransferOffer`] — stage 1, metadata only, never bytes;
//! - [`RepresentationDescriptor`] / [`TransferFormat`] / [`Mime`] — stage 2
//!   negotiation vocabulary, plus [`DropFeedback`], the DnD reply half;
//! - [`TransferLimits`] — stage-3 resource bounds;
//! - [`TransferRequest`] / [`TransferCompleter`] — stage 4, a request/reply
//!   pair over the foundation claim slot, polled on the frame-driven
//!   `AsyncDriver` (no second async mechanism, no runtime dependency);
//! - [`TransferPayload`] / [`TransferError`] — stage 5 outcomes;
//! - [`DragTransport`] — the platform-side trait tying the stages
//!   together, with [`NullDragTransport`] as the honest inert
//!   implementation for backends that have no drag transport yet.
//!
//! Each platform instance mints [`DataTransferId`]s in one table inside its
//! one [`DragTransport`], so every id the app can observe is redeemable
//! at `OwnerPlatform::data_transfer()` and a stale id fails the generation check
//! instead of aliasing a later offer. The table is the host's.

use std::sync::Arc;

use flui_foundation::{ClaimHandle, ClaimOutcome, ClaimSlot, DataTransferId, claim_slot};

// ============================================================================
// MIME + formats
// ============================================================================

/// A MIME type. Construction normalizes the type/subtype and parameter
/// *attribute names* to ASCII-lowercase; parameter *values* are preserved
/// byte-for-byte (RFC 2045 — e.g. `boundary` values are case-sensitive).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Mime(Arc<str>);

impl Mime {
    /// Normalize `s` into a canonical MIME string.
    ///
    /// `type/subtype` and every parameter attribute name are lowercased and
    /// trimmed of surrounding whitespace; everything after a parameter's `=`
    /// is kept exactly as written.
    #[must_use]
    pub fn new(s: &str) -> Self {
        let mut out = String::with_capacity(s.len());
        let mut parts = s.split(';');
        if let Some(essence) = parts.next() {
            out.push_str(&essence.trim().to_ascii_lowercase());
        }
        for parameter in parts {
            out.push(';');
            match parameter.split_once('=') {
                Some((attribute, value)) => {
                    out.push_str(&attribute.trim().to_ascii_lowercase());
                    out.push('=');
                    out.push_str(value);
                }
                None => out.push_str(&parameter.trim().to_ascii_lowercase()),
            }
        }
        Self(Arc::from(out))
    }

    /// The normalized MIME string.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The `type/subtype` alone, lowercased, without parameters.
    #[must_use]
    pub fn essence(&self) -> &str {
        self.0
            .split_once(';')
            .map_or(&self.0, |(essence, _)| essence)
    }
}

impl std::fmt::Display for Mime {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// The typed format of one representation a source offers.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[expect(
    clippy::exhaustive_enums,
    reason = "the transport names the formats it decodes; any other media type is `Custom`"
)]
pub enum TransferFormat {
    /// Plain UTF-8 text (`text/plain`).
    Text,
    /// HTML markup (`text/html`). Delivered raw; sanitization is the
    /// consumer's duty.
    Html,
    /// URIs, a local file as a `file:` URI (`text/uri-list`, RFC 2483).
    /// Delivered as [`TransferPayload::Custom`] of that type: one URI per
    /// CRLF-terminated line.
    UriList,
    /// An encoded image in the container named by `mime` (e.g. `image/png`).
    /// Delivered as [`TransferPayload::Custom`] of `mime`, the bytes as the
    /// source provided them; pixel decoding is the consumer's.
    Image {
        /// Container format of the encoded bytes.
        mime: Mime,
    },
    /// Any other MIME type, delivered as raw bytes.
    Custom {
        /// The exact MIME type the source declared.
        mime: Mime,
    },
}

impl TransferFormat {
    /// The media type a transport offers this format under, without
    /// parameters: `text/plain`, `text/html`, `text/uri-list`, or the
    /// essence of an image's or a custom format's MIME.
    #[must_use]
    pub fn essence(&self) -> &str {
        match self {
            Self::Text => "text/plain",
            Self::Html => "text/html",
            Self::UriList => "text/uri-list",
            Self::Image { mime } | Self::Custom { mime } => mime.essence(),
        }
    }

    /// Whether this format is offered under FLUI's private drag-session
    /// identity media type
    /// ([`DragSessionKey::representation`](crate::transfer::drag::DragSessionKey::representation)),
    /// whatever its parameters and whichever variant carries it.
    #[must_use]
    pub fn is_drag_identity(&self) -> bool {
        self.essence() == crate::transfer::drag::IDENTITY_ESSENCE
    }
}

/// Stage-1/2 descriptor of one representation: format + size hint, no
/// payload.
#[derive(Debug, Clone)]
pub struct RepresentationDescriptor {
    /// Typed format of this representation.
    pub format: TransferFormat,
    /// Size in bytes if the source declared it; `None` = unknown until
    /// delivery.
    pub declared_len: Option<u64>,
}

/// Index of a representation within one offer, assigned by the source.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RepresentationIndex(pub u16);

// ============================================================================
// Actions + feedback
// ============================================================================

crate::flag_set::flag_set! {
    /// Drop effects a DnD source permits / a target accepts. The empty set
    /// permits or accepts nothing: a target replying with it refuses the drop.
    pub struct TransferActions: u8 {
        /// Copy the data; the source keeps its copy.
        const COPY = 1;
        /// Move the data; the source is expected to remove its copy.
        const MOVE = 1 << 1;
        /// Link to the data rather than transferring it.
        const LINK = 1 << 2;
    }
}

/// Stage-2 reply half (DnD): the target's current answer to "what would you
/// do if the user dropped now". Sent via
/// [`DragTransport::update_drop_feedback`]; the backend caches the
/// latest value per session and answers the OS's synchronous hover queries
/// from that cache. `accept: None` (the default) means reject.
///
/// `accept` should name a single action; the backend intersects it with the
/// source's permitted set and maps it to the protocol's single effect value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DropFeedback {
    /// The action the target would take on a drop right now, or `None` to
    /// reject.
    pub accept: Option<TransferActions>,
}

impl DropFeedback {
    /// The one action this answer takes while the source permits `allowed`:
    /// the accepted actions the source permits, narrowed to one (copy, then
    /// move, then link), since every drag protocol reports a single effect.
    /// `None` refuses the drop.
    #[must_use]
    pub fn resolve(self, allowed: TransferActions) -> Option<TransferActions> {
        let permitted = self.accept? & allowed;
        [
            TransferActions::COPY,
            TransferActions::MOVE,
            TransferActions::LINK,
        ]
        .into_iter()
        .find(|action| permitted.contains(*action))
    }
}

// ============================================================================
// Offer
// ============================================================================

/// Stage-1 artifact: what a source announces. Metadata only. Cheap to clone
/// (`Arc`-backed), immutable after mint.
#[derive(Debug, Clone)]
pub struct DataTransferOffer {
    id: DataTransferId,
    representations: Arc<[RepresentationDescriptor]>,
}

impl DataTransferOffer {
    /// Assemble an offer from its minted id and announced representations.
    ///
    /// Backends call this right after minting `id` in their offer table; the
    /// offer shares the table's representation slice, so the two can never
    /// disagree.
    #[must_use]
    pub fn new(id: DataTransferId, representations: Arc<[RepresentationDescriptor]>) -> Self {
        Self {
            id,
            representations,
        }
    }

    /// The generational id redeemable at the minting source.
    #[must_use]
    pub fn id(&self) -> DataTransferId {
        self.id
    }

    /// Representations in the source's declared order, which every platform
    /// convention (X11 TARGETS, Wayland offer order, NSPasteboard types)
    /// treats as the source's preference ranking — index 0 is what the
    /// source considers its best fidelity.
    #[must_use]
    pub fn representations(&self) -> &[RepresentationDescriptor] {
        &self.representations
    }

    /// First representation matching `format` in source-preference order.
    /// A consumer with its own cross-format ranking (e.g. prefer any `Image`
    /// over `Html`) iterates [`Self::representations`] itself.
    #[must_use]
    pub fn find(&self, format: &TransferFormat) -> Option<RepresentationIndex> {
        self.representations
            .iter()
            .position(|descriptor| descriptor.format == *format)
            .map(|index| {
                RepresentationIndex(
                    u16::try_from(index)
                        .expect("BUG: offer holds more than u16::MAX representations"),
                )
            })
    }
}

// ============================================================================
// Payload
// ============================================================================

/// Stage-5 artifact: a decoded, typed payload.
///
/// The transport decodes text and markup; a URI list, an image and any other
/// media type arrive as the bytes of their type ([`TransferFormat::UriList`],
/// [`TransferFormat::Image`]).
#[derive(Debug, Clone, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "the transport decodes text and markup; every other media type is `Custom`"
)]
pub enum TransferPayload {
    /// Plain UTF-8 text.
    Text(String),
    /// Raw HTML markup (unsanitized — the consumer's duty).
    Html(String),
    /// The bytes of any other media type, undecoded.
    Custom {
        /// The media type of `bytes`: `text/uri-list` for a URI list, the
        /// container of an image, the type the source declared otherwise.
        mime: Mime,
        /// The undecoded payload bytes.
        bytes: Arc<[u8]>,
    },
}

impl TransferPayload {
    /// Actual in-memory payload size in bytes, for limit enforcement against
    /// already-materialized data ([`TransferLimits::max_bytes`]).
    #[must_use]
    pub fn byte_len(&self) -> u64 {
        match self {
            Self::Text(text) | Self::Html(text) => text.len() as u64,
            Self::Custom { bytes, .. } => bytes.len() as u64,
        }
    }
}

// ============================================================================
// Limits + errors
// ============================================================================

/// Stage-3 resource bounds, enforced by the transport before and during
/// delivery. `#[non_exhaustive]`: deferred timeout work may add a field;
/// construct via `Default` + `with_*`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct TransferLimits {
    /// Deliveries larger than this fail with [`TransferError::TooLarge`].
    /// Checked against [`RepresentationDescriptor::declared_len`] at request
    /// time when known, and against actual accumulated bytes during delivery
    /// regardless.
    pub max_bytes: u64,
}

impl TransferLimits {
    /// Replace the byte ceiling.
    #[must_use]
    pub fn with_max_bytes(mut self, max_bytes: u64) -> Self {
        self.max_bytes = max_bytes;
        self
    }

    /// Admit a delivery of `actual` bytes, or refuse one past
    /// [`max_bytes`](Self::max_bytes) with [`TransferError::TooLarge`]. A
    /// delivery of exactly `max_bytes` is admitted.
    ///
    /// This is the one size predicate of the transport. `DragView::request` in
    /// `flui-interaction` applies it to every delivery it hands a target, in
    /// process or from the OS, so a backend that forgets the check still cannot
    /// pass an oversized payload through. A backend calls it too, before it
    /// copies: with a declared length, while bytes accumulate, and on the
    /// decoded payload, so it stops reading as soon as the limit is passed. A
    /// length measured in `usize` saturates into `u64` at the call site.
    ///
    /// # Errors
    ///
    /// [`TransferError::TooLarge`] with `actual` and this limit when `actual`
    /// is greater than [`max_bytes`](Self::max_bytes).
    pub fn enforce(self, actual: u64) -> Result<(), TransferError> {
        if actual > self.max_bytes {
            return Err(TransferError::TooLarge {
                actual,
                limit: self.max_bytes,
            });
        }
        Ok(())
    }
}

impl Default for TransferLimits {
    /// 16 MiB — generous for text/uri-list, deliberately small for images;
    /// consumers expecting large payloads must opt in explicitly.
    fn default() -> Self {
        Self {
            max_bytes: 16 * 1024 * 1024,
        }
    }
}

/// Transport-stage failure. `#[non_exhaustive]`: deferred timeout/streaming
/// work implies new variants.
#[derive(Debug, Clone, thiserror::Error)]
#[non_exhaustive]
pub enum TransferError {
    /// The offer id does not name a live offer (superseded, completed, or
    /// cancelled).
    #[error("offer {0} is stale (superseded, completed, or cancelled)")]
    StaleOffer(DataTransferId),
    /// The representation index is out of range for the offer.
    #[error("representation {index:?} out of range for offer {id}")]
    UnknownRepresentation {
        /// The offer that was addressed.
        id: DataTransferId,
        /// The out-of-range representation index.
        index: RepresentationIndex,
    },
    /// The payload exceeds the requested [`TransferLimits::max_bytes`].
    #[error("payload exceeds limit: {actual} > {limit} bytes")]
    TooLarge {
        /// Declared or accumulated payload size in bytes.
        actual: u64,
        /// The limit the request set.
        limit: u64,
    },
    /// The payload bytes failed to decode as the announced format.
    #[error("payload failed to decode as {format:?}")]
    Decode {
        /// The format the representation announced.
        format: TransferFormat,
    },
    /// The producing side vanished mid-transfer (window closed, client
    /// exited, completer dropped without completing).
    #[error("source vanished mid-transfer (window closed, client exited)")]
    SourceGone,
    /// The transfer was cancelled by the consumer.
    #[error("transfer cancelled")]
    Cancelled,
    /// The transport refused the request: as many requests as it holds
    /// already wait for a read to end. Asking again once one ends may
    /// succeed.
    #[error("too many transfer requests are waiting")]
    Busy,
    /// The source took longer than the transport gives a delivery.
    #[error("transfer timed out")]
    TimedOut,
}

// ============================================================================
// TransferRequest — the stage-4 consumer half
// ============================================================================

#[derive(Debug)]
enum RequestState {
    Ready(Option<Result<TransferPayload, TransferError>>),
    Pending(ClaimHandle<Result<TransferPayload, TransferError>>),
}

/// Stage-4 artifact, consumer half: one in-flight delivery. A `Send` future
/// polled by the frame-driven async driver. Dropping it before completion
/// cancels the delivery, observed by [`TransferCompleter::is_cancelled`].
///
/// Executor clone, wake and retirement run outside the claim slot's locks.
/// Caught wake failures preserve the delivery; the withdrawn executor
/// envelope is still destroyed under containment (ADR-0281).
#[must_use = "dropping a TransferRequest cancels the delivery"]
#[derive(Debug)]
pub struct TransferRequest {
    state: RequestState,
    resolved: bool,
}

impl TransferRequest {
    /// A pending delivery and the completer that resolves it: the backend
    /// keeps the completer and returns the request from
    /// [`DragTransport::request`]. The two are made together, so no
    /// other party can claim the delivery first:
    ///
    /// `tests/compile_fail/transfer_request_is_made_with_its_completer.rs` pins the diagnostic (`tests/compile_fail.rs`).
    #[must_use = "dropping the pair immediately resolves it as cancelled"]
    pub fn pending() -> (Self, TransferCompleter) {
        // A transfer's producer is consumed by completion; unlike a window
        // request, it has no owner-side resource registry to wake on
        // abandonment.
        let (slot, handle) = claim_slot(Arc::new(|| {}));
        (
            Self {
                state: RequestState::Pending(handle),
                resolved: false,
            },
            TransferCompleter { slot },
        )
    }

    /// An already-resolved request, for data that is genuinely in memory.
    /// Polling this path does not clone or register an executor waker.
    pub fn ready(result: Result<TransferPayload, TransferError>) -> Self {
        Self {
            state: RequestState::Ready(Some(result)),
            resolved: false,
        }
    }

    /// The answer of a request made with it ([`ready`](Self::ready)), until it is polled.
    #[must_use]
    pub fn answer(&self) -> Option<&Result<TransferPayload, TransferError>> {
        match &self.state {
            RequestState::Ready(answer) => answer.as_ref(),
            RequestState::Pending(_) => None,
        }
    }
}

impl std::future::Future for TransferRequest {
    type Output = Result<TransferPayload, TransferError>;

    fn poll(
        mut self: std::pin::Pin<&mut Self>,
        ctx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Self::Output> {
        use std::task::Poll;
        assert!(
            !self.resolved,
            "BUG: TransferRequest polled again after it resolved"
        );
        let outcome = match &mut self.state {
            RequestState::Ready(result) => {
                result.take().expect("BUG: ready transfer lost its result")
            }
            RequestState::Pending(handle) => match std::pin::Pin::new(handle).poll(ctx) {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(ClaimOutcome::Delivered(result)) => result,
                Poll::Ready(ClaimOutcome::OwnerGone) => Err(TransferError::SourceGone),
                Poll::Ready(ClaimOutcome::AlreadyClaimed) => {
                    panic!("BUG: TransferRequest polled again after it resolved")
                }
            },
        };
        self.resolved = true;
        Poll::Ready(outcome)
    }
}

/// Stage-4 artifact, producer half, which the source keeps while it reads the
/// payload ([`TransferRequest::pending`]). `Send`: complete it from any
/// thread. Completing after the consumer dropped its request discards the
/// result; dropping it without completing resolves the request with
/// [`TransferError::SourceGone`].
///
/// The claim slot preserves an existing unwind if executor delivery also
/// panics, discarding the later failure; the executor envelope is still
/// destroyed (ADR-0281).
#[derive(Debug)]
pub struct TransferCompleter {
    slot: ClaimSlot<Result<TransferPayload, TransferError>>,
}

impl TransferCompleter {
    /// Resolve the paired request; a no-op once the consumer dropped it.
    pub fn complete(self, result: Result<TransferPayload, TransferError>) {
        // A rejected result holds only the transport vocabulary, no
        // caller-supplied destructor. Consuming self retires the producer.
        drop(self.slot.deliver(result));
    }

    /// True once the consumer dropped its request. A long-running producer
    /// checks it to abandon work early; a blocking read already in progress
    /// is not interrupted, and its result is discarded.
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.slot.is_abandoned()
    }
}

// ============================================================================
// DragTransport
// ============================================================================

/// What became of a drop, as its target tells it to the source
/// ([`DragTransport::conclude_drop`]). The source of a move deletes its original on
/// this word.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a target has all it asked for or it does not"
)]
pub enum DropConclusion {
    /// The target has everything it asked the offer for: the drop had the action it
    /// was answered with.
    Taken,
    /// Something it asked for never reached it, it failed, or nobody took the drop: the
    /// drop did nothing, and the source of a move keeps its original.
    Failed,
}

/// The platform-side drag-and-drop transport: stages 2 (reply half), 3 and 6
/// in one object-safe trait. Stage 1 is pushed by the OS
/// (`DragDropEvent::Entered`), never polled. Exactly one instance per
/// platform instance (ADR-0312 §2, §4). No method blocks; no method is
/// `async fn` — the sync-pipeline rule is honored by returning a pollable
/// value instead.
///
/// The clipboard is not on this trait: a widget reads and writes it through
/// `ClipboardHandle`, with no offer to poll (ADR-0312 §6).
///
/// `tests/compile_fail/drag_transport_has_no_clipboard.rs` pins the diagnostic (`tests/compile_fail.rs`).
pub trait DragTransport {
    /// Stage 3: request one representation of a live offer. Returns
    /// immediately; delivery completes through the returned future. A
    /// backend whose data is already in memory returns
    /// [`TransferRequest::ready`].
    fn request(
        &self,
        id: DataTransferId,
        representation: RepresentationIndex,
        limits: TransferLimits,
    ) -> TransferRequest;

    /// Stage 2, reply half: the target's current hover answer. The backend
    /// caches the latest value per session and answers the OS's synchronous
    /// hover queries from the cache. Stale ids are a no-op.
    fn update_drop_feedback(&self, id: DataTransferId, feedback: DropFeedback);

    /// Stage 6: the target is done with the drop, with `conclusion`. The backend tells
    /// the source which action it had, if any (Wayland `wl_data_offer.finish`, X11
    /// `XdndFinished`, the effect of Win32's `Drop`), releases the protocol's resources
    /// and retires the offer. Idempotent; stale ids are a no-op.
    fn conclude_drop(&self, id: DataTransferId, conclusion: DropConclusion);
}

/// The inert transport: [`request`](DragTransport::request) →
/// `TransferRequest::ready(Err(TransferError::StaleOffer(id)))`; feedback and
/// conclusion are no-ops. For backends with no drag transport yet — honest
/// absence, not fake success.
#[derive(Debug, Default, Clone, Copy)]
pub struct NullDragTransport;

impl DragTransport for NullDragTransport {
    fn request(
        &self,
        id: DataTransferId,
        _representation: RepresentationIndex,
        _limits: TransferLimits,
    ) -> TransferRequest {
        // This source mints no offers, so every id presented to it is by
        // definition not one of ours — stale, honestly.
        TransferRequest::ready(Err(TransferError::StaleOffer(id)))
    }

    fn update_drop_feedback(&self, _id: DataTransferId, _feedback: DropFeedback) {}

    fn conclude_drop(&self, _id: DataTransferId, _conclusion: DropConclusion) {}
}
