//! The outgoing half of drag-and-drop: what a window's OS drag session is asked
//! to do, and how a session names itself to targets (ADR-0211).
//!
//! A drag starts inside its window on pointer capture. When the pointer leaves
//! the window (or at the start, on the web and iOS) and the session may reach
//! beyond the window, the runtime hands the OS an [`OsDragRequest`] through the
//! window's [`PlatformDragSource`]. The OS then offers the drag to every target
//! it finds, FLUI windows included, as [`DragDropEvent`](crate::DragDropEvent)s
//! whose offer carries the session's private identity ([`DragSessionKey`]).
//!
//! The Rust value of a drag never crosses this boundary: an offer names the
//! session, and only the source's own runtime redeems the name for the value.

use flui_foundation::ShortSort as _;
use std::fmt;
use std::num::{NonZeroU32, NonZeroU64};

use flui_foundation::generation::Generation;
use flui_foundation::geometry::Rect;
use flui_foundation::{DragSessionId, IdExhausted, PressId, UiRuntimeId};

use crate::transfer::data::{
    DataTransferOffer, Mime, RepresentationDescriptor, RepresentationIndex, TransferActions,
    TransferError, TransferFormat, TransferPayload,
};
use crate::{Unsupported, UnsupportedReason};

/// Why a drag could not start, or could not continue as asked (ADR-0211 §6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum DragError {
    /// The runtime's session identities are used up. Permanent.
    #[error("the drag session identity space is exhausted")]
    IdExhausted,
    /// Both `within_app` and `outside_app` are empty, so no target could ever
    /// accept the drag and no OS session may advertise an empty action mask.
    #[error("the drag allows no actions inside or outside the app")]
    NoAllowedActions,
    /// The session reaches the system but `outside_app` is empty.
    #[error("the drag reaches the system but allows no actions outside the app")]
    NoOutsideActions,
    /// `outside_app` is non-empty but no item carries a serialized
    /// representation, so no target outside the runtime could redeem it.
    #[error("the drag allows actions outside the app but offers nothing serialized")]
    NoSerializedRepresentation,
    /// The session already concluded, or its owner is gone.
    #[error("the drag session is closed")]
    SessionClosed,
    /// This backend cannot start an OS drag session (a window without a
    /// drag source), or not for this contact. The session stays in-window.
    #[error("no OS drag session can start: {0}")]
    Unsupported(#[from] Unsupported),
    /// What the drag offers cannot be offered to the OS. The session stays
    /// in-window.
    #[error(transparent)]
    Terms(#[from] DragRequestError),
}

impl DragError {
    /// What is not here, when that is why the drag could not reach the OS.
    #[must_use]
    pub const fn unsupported(&self) -> Option<Unsupported> {
        match self {
            Self::Unsupported(unsupported) => Some(*unsupported),
            Self::IdExhausted
            | Self::NoAllowedActions
            | Self::NoOutsideActions
            | Self::NoSerializedRepresentation
            | Self::SessionClosed
            | Self::Terms(_) => None,
        }
    }
}

impl From<IdExhausted> for DragError {
    fn from(IdExhausted: IdExhausted) -> Self {
        Self::IdExhausted
    }
}

/// A random identity of one platform instance, so that a session id from
/// another process can never be mistaken for one of this process's.
///
/// Minted once per platform instance by its host and shared by every UI runtime
/// the host runs; never a `static`.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct ProcessNonce(NonZeroU64);

impl ProcessNonce {
    /// A nonce no other call to this function, in this process or another,
    /// returns with overwhelming probability.
    #[must_use]
    pub fn mint() -> Self {
        use std::hash::{BuildHasher, Hasher};
        // `RandomState` is seeded per instance from the OS where there is one;
        // the address of a local adds entropy where ASLR is the only source.
        let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
        let local = 0_u8;
        hasher.write_usize(std::ptr::from_ref(&local) as usize);
        // A browser page has neither: its std seeds `RandomState` with fixed
        // keys and lays out the same stack, so two pages would mint one nonce
        // and take each other's drags for their own. The page's generator is
        // seeded per page.
        #[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
        for _ in 0..2 {
            hasher.write_u64(js_sys::Math::random().to_bits());
        }
        Self(NonZeroU64::new(hasher.finish()).unwrap_or(NonZeroU64::MIN))
    }

    /// A nonce with a chosen value, for a test that needs two hosts to differ
    /// or to agree.
    #[must_use]
    pub const fn from_raw(raw: NonZeroU64) -> Self {
        Self(raw)
    }

    /// The raw value, for the private identity representation.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0.get()
    }
}

impl fmt::Debug for ProcessNonce {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ProcessNonce({:016x})", self.0)
    }
}

/// The name of one drag session across presentations and processes:
/// `(ProcessNonce, UiRuntimeId, DragSessionId)` (ADR-0211 §3).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct DragSessionKey {
    nonce: ProcessNonce,
    runtime: UiRuntimeId,
    session: DragSessionId,
}

/// The media type of the FLUI-private identity representation.
pub const IDENTITY_ESSENCE: &str = "application/x-flui-drag-session";

impl DragSessionKey {
    /// Name the session `session` of `runtime` in the process `nonce`.
    #[must_use]
    pub const fn new(nonce: ProcessNonce, runtime: UiRuntimeId, session: DragSessionId) -> Self {
        Self {
            nonce,
            runtime,
            session,
        }
    }

    /// The process this session lives in.
    #[must_use]
    pub const fn nonce(&self) -> ProcessNonce {
        self.nonce
    }

    /// The runtime whose session table holds the session's value.
    #[must_use]
    pub const fn runtime(&self) -> UiRuntimeId {
        self.runtime
    }

    /// The session within its runtime.
    #[must_use]
    pub const fn session(&self) -> DragSessionId {
        self.session
    }

    /// The private representation that carries this identity in an offer.
    ///
    /// The identity rides in the media type's parameters, so a window reads it
    /// from the offer's descriptors during hover, when the OS wants an answer
    /// at once and no payload could be fetched yet. A backend whose OS cannot
    /// register a type per session may carry the identity natively (Win32's
    /// own data object, UIKit's local context) and still announces this
    /// descriptor.
    #[must_use]
    pub fn representation(&self) -> RepresentationDescriptor {
        let mime = Mime::new(&format!(
            "{IDENTITY_ESSENCE};process={};runtime={}.{};session={}",
            self.nonce.get(),
            self.runtime.index(),
            self.runtime.generation(),
            self.session.get(),
        ));
        RepresentationDescriptor {
            format: TransferFormat::Custom { mime },
            declared_len: Some(0),
        }
    }

    /// The identity an offer carries, if it carries a well-formed one. A
    /// malformed or absent identity reads as a foreign drag.
    #[must_use]
    pub fn from_offer(offer: &DataTransferOffer) -> Option<Self> {
        offer
            .representations()
            .iter()
            .find_map(|descriptor| match &descriptor.format {
                TransferFormat::Custom { mime } => Self::from_mime(mime),
                TransferFormat::Text
                | TransferFormat::Html
                | TransferFormat::UriList
                | TransferFormat::Image { .. } => None,
            })
    }

    fn from_mime(mime: &Mime) -> Option<Self> {
        let mut parts = mime.as_str().split(';');
        if parts.next()? != IDENTITY_ESSENCE {
            return None;
        }
        let (mut process, mut runtime, mut session) = (None, None, None);
        for part in parts {
            let (name, value) = part.split_once('=')?;
            match name {
                "process" => process = value.parse::<u64>().ok().and_then(NonZeroU64::new),
                "runtime" => {
                    let (index, generation) = value.split_once('.')?;
                    runtime = Some((
                        index.parse::<u32>().ok()?,
                        Generation::try_from(NonZeroU32::new(generation.parse::<u32>().ok()?)?)
                            .ok()?,
                    ));
                }
                "session" => session = value.parse::<u64>().ok().and_then(NonZeroU64::new),
                _ => {}
            }
        }
        let (index, generation) = runtime?;
        Some(Self {
            nonce: ProcessNonce(process?),
            runtime: UiRuntimeId::new_gen(index, generation),
            session: DragSessionId::from_wire(session?),
        })
    }
}

/// When a backend can start an OS drag session (ADR-0211 §11, ADR-0586 §1).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a session leaves its window as the pointer does, as the system lifts its press, or as the drag starts"
)]
pub enum OsDragStart {
    /// Any time: the session starts in-window and escalates when the pointer
    /// leaves the window (Win32, AppKit, Android, Wayland).
    OnLeavingWindow,
    /// When the system's own drag gesture lifts the press the drag is on, and
    /// at no other time: UIKit asks for the items then and offers no call
    /// that starts a drag.
    AtLift,
    /// Only at the start of the drag, never mid-gesture, with its
    /// representations made then: HTML drag on the web, where the browser
    /// allows no lazy data.
    AtStart,
}

/// How an OS drag session ended, as the source sees it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a session ends with a drop a target took, or with none"
)]
pub enum OsDragEnd {
    /// A target took the drop with this action.
    Dropped(TransferActions),
    /// No target took it, the user cancelled, or the target that took it did not get the data
    /// ([`DropConclusion::Failed`](super::data::DropConclusion::Failed)): the source keeps what it
    /// offered.
    Cancelled,
}

/// Serves the data of a started OS drag session, on the owner thread, when the
/// OS (or a target in another process) asks for a representation.
pub type OsDragProvider =
    Box<dyn FnMut(RepresentationIndex) -> Result<TransferPayload, TransferError>>;

/// Told once, on the owner thread, how the OS session ended.
pub type OsDragEndHook = Box<dyn FnOnce(OsDragEnd)>;

/// Told once the platform carries a lifted item away from its place, before the
/// session's [`OsDragEndHook`]. A lift that ends where it began never calls it.
pub type OsDragBeginHook = Box<dyn FnOnce()>;

/// Why the terms of an OS drag session could not be built.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum DragRequestError {
    /// No action is advertised: no OS session may announce an empty mask.
    #[error("an OS drag session advertises no action")]
    NoActions,
    /// More representations than a [`RepresentationIndex`] names, counting
    /// the identity representation the terms add last.
    #[error("an OS drag session offers more representations than an index names")]
    TooManyRepresentations,
    /// A serialized representation is offered under the identity's media
    /// type ([`IDENTITY_ESSENCE`]), whichever format variant carries it: a
    /// target reading the first identity in the offer would take the drag
    /// for another session.
    #[error("a serialized representation claims the drag identity's media type")]
    ClaimsIdentity,
    /// Two serialized representations are offered under one media type
    /// ([`TransferFormat::essence`]): a transport offers each type once, so
    /// one of them could never be read.
    #[error("two serialized representations share one media type")]
    DuplicateFormat,
}

/// What an OS drag session offers and allows, checked as it is built: at
/// least one action, every representation addressable by a
/// [`RepresentationIndex`], each media type once, and the session's identity
/// representation last and only there.
#[derive(Clone, Debug)]
pub struct OsDragTerms {
    key: DragSessionKey,
    representations: Vec<RepresentationDescriptor>,
    allowed: TransferActions,
}

impl OsDragTerms {
    /// The terms of `key`'s session: `serialized`, in the source's preference
    /// order, followed by the identity representation of `key`, under the
    /// advertised actions `allowed`.
    ///
    /// # Errors
    ///
    /// [`DragRequestError::NoActions`] when `allowed` is empty,
    /// [`DragRequestError::TooManyRepresentations`] when `serialized` and the
    /// identity together pass the last index,
    /// [`DragRequestError::ClaimsIdentity`] when a serialized representation
    /// is offered under the identity's media type, and
    /// [`DragRequestError::DuplicateFormat`] when two are offered under one
    /// media type.
    pub fn try_new(
        key: DragSessionKey,
        mut serialized: Vec<RepresentationDescriptor>,
        allowed: TransferActions,
    ) -> Result<Self, DragRequestError> {
        if allowed.is_empty() {
            return Err(DragRequestError::NoActions);
        }
        // The identity takes the last index, so the serialized ones end one
        // short of the index space.
        if serialized.len() > usize::from(u16::MAX) {
            return Err(DragRequestError::TooManyRepresentations);
        }
        if serialized
            .iter()
            .any(|descriptor| descriptor.format.is_drag_identity())
        {
            return Err(DragRequestError::ClaimsIdentity);
        }
        let mut offered: Vec<&str> = serialized
            .iter()
            .map(|descriptor| descriptor.format.essence())
            .collect();
        offered.sort_short();
        if offered.windows(2).any(|pair| pair[0] == pair[1]) {
            return Err(DragRequestError::DuplicateFormat);
        }
        serialized.push(key.representation());
        Ok(Self {
            key,
            representations: serialized,
            allowed,
        })
    }

    /// The session these terms start.
    #[must_use]
    pub const fn key(&self) -> DragSessionKey {
        self.key
    }

    /// Every representation offered, in the source's preference order, the
    /// identity representation last.
    #[must_use]
    pub fn representations(&self) -> &[RepresentationDescriptor] {
        &self.representations
    }

    /// Each representation with the index its provider serves it under.
    pub fn indexed(
        &self,
    ) -> impl ExactSizeIterator<Item = (RepresentationIndex, &RepresentationDescriptor)> {
        self.representations
            .iter()
            .enumerate()
            .map(|(index, descriptor)| {
                let index = u16::try_from(index)
                    .expect("BUG: OsDragTerms::try_new keeps every index within u16");
                (RepresentationIndex(index), descriptor)
            })
    }

    /// The actions advertised to the OS; never empty.
    #[must_use]
    pub const fn allowed(&self) -> TransferActions {
        self.allowed
    }

    /// The representations, the identity last, for a backend that keeps
    /// them past the terms.
    #[must_use]
    pub fn into_representations(self) -> Vec<RepresentationDescriptor> {
        self.representations
    }
}

/// A premultiplied RGBA8 bitmap and hotspot attached to an [`OsDragRequest`]
/// for the operating system's drag preview (`IDragSourceHelper`,
/// `NSDraggingItem`, `DragShadowBuilder`, Wayland icon
/// surface). iOS lifts a picture of the window instead ([`OsDragRequest::bounds`]).
#[derive(Clone, Debug, PartialEq)]
pub struct DragImage {
    rgba: std::sync::Arc<[u8]>,
    width: u32,
    height: u32,
    hotspot_x: f32,
    hotspot_y: f32,
}

/// Why a [`DragImage`] could not be built.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, thiserror::Error)]
#[non_exhaustive]
pub enum DragImageError {
    /// Width or height is zero.
    #[error("drag image dimensions must be non-zero")]
    ZeroDimension,
    /// `rgba.len()` does not match `width * height * 4`.
    #[error("drag image byte length does not match width * height * 4")]
    LengthMismatch,
    /// Hotspot coordinates are non-finite (`NaN` or infinite).
    #[error("drag image hotspot coordinates must be finite")]
    NonFiniteHotspot,
}

impl DragImage {
    /// Validate and construct a premultiplied RGBA8 drag preview image.
    ///
    /// # Errors
    ///
    /// Returns [`DragImageError`] if dimensions are zero, byte length does not
    /// equal `width * height * 4`, or hotspot coordinates are non-finite.
    pub fn try_new(
        rgba: impl Into<std::sync::Arc<[u8]>>,
        width: u32,
        height: u32,
        hotspot_x: f32,
        hotspot_y: f32,
    ) -> Result<Self, DragImageError> {
        if width == 0 || height == 0 {
            return Err(DragImageError::ZeroDimension);
        }
        if !hotspot_x.is_finite() || !hotspot_y.is_finite() {
            return Err(DragImageError::NonFiniteHotspot);
        }
        let expected = (width as usize)
            .checked_mul(height as usize)
            .and_then(|px| px.checked_mul(4))
            .ok_or(DragImageError::LengthMismatch)?;
        let rgba = rgba.into();
        if rgba.len() != expected {
            return Err(DragImageError::LengthMismatch);
        }
        Ok(Self {
            rgba,
            width,
            height,
            hotspot_x,
            hotspot_y,
        })
    }

    /// Premultiplied RGBA8 pixel buffer.
    #[must_use]
    pub fn rgba(&self) -> &[u8] {
        &self.rgba
    }

    /// Image width in pixels.
    #[must_use]
    pub const fn width(&self) -> u32 {
        self.width
    }

    /// Image height in pixels.
    #[must_use]
    pub const fn height(&self) -> u32 {
        self.height
    }

    /// Horizontal hotspot offset from the top-left corner, in pixels.
    #[must_use]
    pub const fn hotspot_x(&self) -> f32 {
        self.hotspot_x
    }

    /// Vertical hotspot offset from the top-left corner, in pixels.
    #[must_use]
    pub const fn hotspot_y(&self) -> f32 {
        self.hotspot_y
    }
}

/// What the runtime asks a window's OS drag session to do. Neither `Send` nor
/// `Sync`: the provider holds owner-thread state, and the backend keeps the
/// request on the owner thread.
///
/// Its terms were checked as they were built ([`OsDragTerms::try_new`]); a
/// backend takes the request apart with [`Self::into_parts`].
#[must_use = "an OS drag request does nothing until a drag source starts it"]
pub struct OsDragRequest {
    terms: OsDragTerms,
    press: Option<PressId>,
    provider: OsDragProvider,
    on_end: OsDragEndHook,
    image: Option<DragImage>,
    bounds: Option<Rect>,
    on_begin: Option<OsDragBeginHook>,
}

/// An [`OsDragRequest`] taken apart by the backend that starts it.
#[non_exhaustive]
pub struct OsDragParts {
    /// What the session offers and allows.
    pub terms: OsDragTerms,
    /// The press sequence that began the drag, as its host minted it; `None`
    /// for a drag no decoded press began.
    pub press: Option<PressId>,
    /// Serves a representation by its index in the terms.
    pub provider: OsDragProvider,
    /// Told once how the session ended.
    pub on_end: OsDragEndHook,
    /// Optional RGBA8 drag preview image and hotspot for the OS drag session.
    pub image: Option<DragImage>,
    /// Where the item is in its window ([`OsDragRequest::bounds`]).
    pub bounds: Option<Rect>,
    /// Told that the platform began to carry a lifted item. `None` for a session a
    /// [`PlatformDragSource`] starts: that item has left its place already.
    pub on_begin: Option<OsDragBeginHook>,
}

impl OsDragRequest {
    /// A request to start the session of `terms`, begun by the press sequence
    /// `press`, serving its representations from `provider` and telling
    /// `on_end` once how it ended.
    pub fn new(
        terms: OsDragTerms,
        press: Option<PressId>,
        provider: OsDragProvider,
        on_end: OsDragEndHook,
    ) -> Self {
        Self {
            terms,
            press,
            provider,
            on_end,
            image: None,
            bounds: None,
            on_begin: None,
        }
    }

    /// Attach an optional RGBA8 preview image and hotspot to the OS drag
    /// session.
    pub fn with_image(mut self, image: DragImage) -> Self {
        self.image = Some(image);
        self
    }

    /// Say where the item is in its window.
    pub const fn with_bounds(mut self, bounds: Rect) -> Self {
        self.bounds = Some(bounds);
        self
    }

    /// Tell `on_begin` when the platform begins to carry the item it lifted.
    pub fn with_begin_hook(mut self, on_begin: OsDragBeginHook) -> Self {
        self.on_begin = Some(on_begin);
        self
    }

    /// Where the item is in its window, for a platform that lifts a picture of it;
    /// `None` when its source did not say.
    #[must_use]
    pub const fn bounds(&self) -> Option<Rect> {
        self.bounds
    }

    /// The optional drag preview image attached to this request.
    #[must_use]
    pub const fn image(&self) -> Option<&DragImage> {
        self.image.as_ref()
    }

    /// What the session offers and allows.
    #[must_use]
    pub const fn terms(&self) -> &OsDragTerms {
        &self.terms
    }

    /// The press sequence that began the drag. A backend whose start call
    /// needs that press's native event (AppKit's mouse event, Wayland's grab
    /// serial, the contact Win32 reads) resolves it by this id, and refuses
    /// the request when the window no longer holds that press, rather than
    /// start from a later press of the same contact.
    #[must_use]
    pub const fn press(&self) -> Option<PressId> {
        self.press
    }

    /// The request's parts, for the backend that starts it.
    pub fn into_parts(self) -> OsDragParts {
        let Self {
            terms,
            press,
            provider,
            on_end,
            image,
            bounds,
            on_begin,
        } = self;
        OsDragParts {
            terms,
            press,
            provider,
            on_end,
            image,
            bounds,
            on_begin,
        }
    }
}

impl fmt::Debug for OsDragRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OsDragRequest")
            .field("terms", &self.terms)
            .field("press", &self.press)
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for OsDragParts {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OsDragParts")
            .field("terms", &self.terms)
            .field("press", &self.press)
            .finish_non_exhaustive()
    }
}

/// A window's way to start an OS drag session.
///
/// Reached through [`PlatformWindow::drag_source`](crate::PlatformWindow::drag_source);
/// a window whose backend has none answers `None`, and
/// [`InputCapabilities::outgoing_drag`](crate::input::capabilities::InputCapabilities::outgoing_drag)
/// says `Unavailable` for it.
pub trait PlatformDragSource {
    /// When this backend can start a session.
    fn start_timing(&self) -> OsDragStart;

    /// Start the session. Owner thread only, outside any dispatch, borrow or
    /// frame: the host calls it at its outermost quiescent point, because a
    /// backend may run a modal loop inside (`DoDragDrop`).
    ///
    /// # Errors
    ///
    /// [`DragError::Unsupported`] when the OS refuses or cannot;
    /// the session then stays in-window.
    fn start(&self, request: OsDragRequest) -> Result<(), DragError>;
}

/// Whether a session starts as an OS session now (ADR-0211 §2, §9, §11).
///
/// What an OS session offers and advertises, decided from the session's reach
/// and actions: a pure function, so every backend's conformance row and every
/// runtime decide alike.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct OsSessionPlan {
    /// What the session offers the OS.
    pub offer: OsOffer,
    /// What the session advertises to the OS as its allowed operations.
    pub advertised: TransferActions,
}

/// What an OS session offers.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a session offers the OS its representations with the identity, or the identity alone (ADR-0211 §9)"
)]
pub enum OsOffer {
    /// The serialized representations and the identity.
    Full,
    /// Only the private identity: only the source runtime's targets accept it.
    IdentityOnly,
}

/// How far a session may reach, typed in its configuration (ADR-0211 §9).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
#[non_exhaustive]
pub enum DragReach {
    /// Never leaves its window: reorder.
    Window,
    /// Other presentations of its runtime, never another runtime or process.
    Runtime,
    /// Anything the OS can reach.
    System,
}

/// The actions a drag allows inside the app and outside it.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub struct AllowedActions {
    /// What targets in the source's own runtime may do with the drag.
    pub within_app: TransferActions,
    /// What targets elsewhere may do with it.
    pub outside_app: TransferActions,
}

impl AllowedActions {
    /// Both sets given.
    #[must_use]
    pub const fn new(within_app: TransferActions, outside_app: TransferActions) -> Self {
        Self {
            within_app,
            outside_app,
        }
    }

    /// `within_app` only: the drag never offers anything outside the runtime.
    #[must_use]
    pub const fn within(within_app: TransferActions) -> Self {
        Self::new(within_app, TransferActions::empty())
    }

    /// The reach a drag with these actions derives when its source does not
    /// say otherwise: `System` when `outside_app` is non-empty, else `Runtime`.
    #[must_use]
    pub const fn derived_reach(&self) -> DragReach {
        if self.outside_app.is_empty() {
            DragReach::Runtime
        } else {
            DragReach::System
        }
    }

    /// Whether the OS would see an empty mask, or no target could ever accept.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.within_app.is_empty() && self.outside_app.is_empty()
    }

    /// The actions advertised to the OS for a `System` session: what either
    /// scope allows. The scope a recipient is in narrows it at the drop.
    #[must_use]
    pub const fn union(&self) -> TransferActions {
        self.within_app.union(self.outside_app)
    }
}

/// Validate a session's configuration (ADR-0211 §2, §9).
///
/// # Errors
///
/// [`DragError::NoAllowedActions`] when both sets are empty;
/// [`DragError::NoOutsideActions`] for a `System` reach with no outside
/// actions; [`DragError::NoSerializedRepresentation`] when outside actions are
/// allowed, whatever the reach, but `has_serialized` is false.
pub const fn validate_session(
    allowed: AllowedActions,
    reach: DragReach,
    has_serialized: bool,
) -> Result<(), DragError> {
    if allowed.is_empty() {
        return Err(DragError::NoAllowedActions);
    }
    if matches!(reach, DragReach::System) && allowed.outside_app.is_empty() {
        return Err(DragError::NoOutsideActions);
    }
    if !allowed.outside_app.is_empty() && !has_serialized {
        return Err(DragError::NoSerializedRepresentation);
    }
    Ok(())
}

/// The OS session a drag becomes at `moment`, if any.
///
/// `start` is the backend's [`OsDragStart`]; `moment` is
/// [`DragMoment::Start`] when the drag begins, [`DragMoment::Lift`] when the
/// system lifts its press and [`DragMoment::LeavesWindow`]
/// when its pointer leaves the window. `available` is whether the backend can
/// start OS drags at all; `sibling_presentation` whether the source runtime has
/// another open presentation.
///
/// # Errors
///
/// [`DragError::Unsupported`] when the drag needs the OS and the backend has
/// none; the session stays in-window.
pub const fn plan_os_session(
    start: OsDragStart,
    moment: DragMoment,
    reach: DragReach,
    allowed: AllowedActions,
    sibling_presentation: bool,
    available: bool,
) -> Result<Option<OsSessionPlan>, DragError> {
    let now = matches!(
        (start, moment),
        (OsDragStart::OnLeavingWindow, DragMoment::LeavesWindow)
            | (OsDragStart::AtLift, DragMoment::Lift)
            | (OsDragStart::AtStart, DragMoment::Start)
    );
    if !now {
        return Ok(None);
    }
    let plan = match reach {
        DragReach::Window => return Ok(None),
        DragReach::System => OsSessionPlan {
            offer: OsOffer::Full,
            advertised: allowed.union(),
        },
        DragReach::Runtime => {
            if !sibling_presentation || allowed.within_app.is_empty() {
                return Ok(None);
            }
            OsSessionPlan {
                offer: OsOffer::IdentityOnly,
                advertised: allowed.within_app,
            }
        }
    };
    if available {
        Ok(Some(plan))
    } else {
        Err(DragError::Unsupported(Unsupported::new(
            UnsupportedReason::NotOnThisPlatform,
        )))
    }
}

/// When in a drag's life a decision is taken.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[non_exhaustive]
pub enum DragMoment {
    /// The drag begins.
    Start,
    /// The pointer leaves the window the drag began in.
    LeavesWindow,
    /// The system lifts the press the drag is on.
    Lift,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transfer::data::{RepresentationDescriptor, TransferActions, TransferFormat};

    #[test]
    fn drag_image_validates_dimensions_bytes_and_hotspot() {
        assert_eq!(
            DragImage::try_new(vec![0; 4], 0, 1, 0.0, 0.0),
            Err(DragImageError::ZeroDimension)
        );
        assert_eq!(
            DragImage::try_new(vec![0; 4], 1, 0, 0.0, 0.0),
            Err(DragImageError::ZeroDimension)
        );
        assert_eq!(
            DragImage::try_new(vec![0; 3], 1, 1, 0.0, 0.0),
            Err(DragImageError::LengthMismatch)
        );
        assert_eq!(
            DragImage::try_new(vec![0; 4], 1, 1, f32::NAN, 0.0),
            Err(DragImageError::NonFiniteHotspot)
        );
        let img = DragImage::try_new(vec![0xFF; 16], 2, 2, 1.0, 1.5).expect("valid 2x2 image");
        assert_eq!(img.width(), 2);
        assert_eq!(img.height(), 2);
        assert_eq!(img.rgba().len(), 16);
        assert_eq!((img.hotspot_x(), img.hotspot_y()), (1.0, 1.5));
    }

    #[test]
    fn os_drag_request_attaches_optional_image() {
        let key = DragSessionKey::new(
            ProcessNonce::mint(),
            UiRuntimeId::new(1),
            DragSessionId::from_wire(std::num::NonZeroU64::MIN),
        );
        let terms = OsDragTerms::try_new(
            key,
            vec![RepresentationDescriptor {
                format: TransferFormat::Text,
                declared_len: None,
            }],
            TransferActions::COPY,
        )
        .expect("valid terms");
        let img = DragImage::try_new(vec![0; 4], 1, 1, 0.5, 0.5).expect("valid image");
        let req = OsDragRequest::new(
            terms,
            None,
            Box::new(|_| Ok(crate::transfer::data::TransferPayload::Text("x".into()))),
            Box::new(|_| {}),
        )
        .with_image(img.clone());
        assert_eq!(req.image(), Some(&img));
        let parts = req.into_parts();
        assert_eq!(parts.image, Some(img));
    }
}
