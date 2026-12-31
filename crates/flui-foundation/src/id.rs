//! Type-safe IDs for all tree levels using marker trait pattern.
//!
//! This module provides a generic `Id<T>` type with marker traits for type-safe
//! identification across different subsystems. Inspired by wgpu's ID system.
//!
//! # Architecture
//!
//! ```text
//! RawId (NonZeroUsize) ─► Id<T: Marker> ─► ViewId, RenderId, etc.
//! ElementId (NonZeroU64, packs u32 index + 31-bit Generation) ─► generational arena key
//! ```
//!
//! # Design Notes
//!
//! - `Id<T>` uses `NonZeroUsize` for niche optimization (`Option<Id<T>>` = `Id<T>` size)
//! - `ElementId` is a DISTINCT generational type: packs `(generation << 32) | index` into a
//!   `NonZeroU64`. The all-zero pattern stays forbidden, so `Option<ElementId>` niche is preserved.
//! - `ElementId` does NOT implement `Identifier` (which exposes `get()->Index`, stripping the
//!   generation). Use `.index()` + `.generation()` for arena operations.
//! - Marker traits provide type safety between different ID domains
//! - Non-element IDs are indices into `Slab` collections (valid until item removed)
//!
//! # Examples
//!
//! ```rust
//! use flui_foundation::generation::Generation;
//! use flui_foundation::{ElementId, RenderId, ViewId};
//!
//! // ElementId niche optimization: Option<ElementId> == size of ElementId
//! assert_eq!(
//!     std::mem::size_of::<ElementId>(),
//!     std::mem::size_of::<Option<ElementId>>()
//! );
//!
//! // Create ElementId from 1-based index (preserves legacy call sites)
//! let element = ElementId::new(1);
//! assert_eq!(element.index(), 0); // 0-based slab index
//!
//! // Create from explicit slot + generation
//! let generation = Generation::FIRST;
//! let element = ElementId::new_gen(0, generation);
//! assert_eq!(element.index(), 0);
//! assert_eq!(element.generation(), generation);
//!
//! // Other IDs create from usize (panics if 0)
//! let render = RenderId::new(2);
//!
//! // Safe creation that returns Option
//! let maybe_id = ViewId::new_checked(0); // None
//! let valid_id = ViewId::new_checked(1); // Some(ViewId(1))
//! ```

use core::{
    cmp::Ordering,
    fmt::{self, Debug, Display},
    hash::{Hash, Hasher},
    marker::PhantomData,
    num::NonZeroUsize,
};

use crate::generation::sealed::{LAST_SEALED_SLOT, SEAL_SHIFT, SEALED_SLOT_MASK};
use crate::generation::{
    ArenaSeal, COUNT_BITS, Count, DOMAIN_BIT, Generation, SEALED_SLOT_BITS, SealPool, SealedCount,
    SlotName,
};

// =========================================================================
// Compile-time size assertions
// =========================================================================

const _: () = {
    // RawId must be pointer-sized for efficient passing
    assert!(size_of::<RawId>() == size_of::<usize>());
};

const _: () = {
    // Option<RawId> must have same size (niche optimization)
    assert!(size_of::<RawId>() == size_of::<Option<RawId>>());
};

// =========================================================================
// Index type alias (for slab indices)
// =========================================================================

/// Index type for slab-based storage.
///
/// This is the raw index value before being wrapped in `RawId`.
pub(crate) type Index = usize;

// =========================================================================
// RawId - The underlying representation
// =========================================================================

/// The raw underlying representation of an identifier.
///
/// Uses `NonZeroUsize` for niche optimization - `Option<RawId>` has the same
/// size as `RawId` because the compiler uses 0 as the `None` representation.
///
/// `RawId` stays part of the public surface (downgrading it to
/// `pub(crate)` was considered but rejected): `Id::from_raw(raw: RawId)` is a
/// safe public constructor with a public doc-test, and downstream tests round-
/// trip through `Id::into_raw() -> RawId` + `RawId::unzip`. The internal
/// `Index` alias has no downstream consumers and remains the only part
/// considered for narrowing.
#[repr(transparent)]
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RawId(NonZeroUsize);

impl RawId {
    /// Zip an index into a `RawId`.
    ///
    /// # Panics
    ///
    /// Panics if `index` is 0 (reserved for sentinel/None).
    #[inline]
    #[track_caller]
    #[must_use]
    pub fn zip(index: Index) -> Self {
        Self(NonZeroUsize::new(index).expect("ID index must be non-zero"))
    }

    /// Unzip a `RawId` back to its index.
    #[inline]
    #[must_use]
    pub const fn unzip(self) -> Index {
        self.0.get()
    }

    /// Creates a `RawId`, returning `None` if index is 0.
    #[inline]
    #[must_use]
    pub const fn try_zip(index: Index) -> Option<Self> {
        match NonZeroUsize::new(index) {
            Some(nz) => Some(Self(nz)),
            None => None,
        }
    }
}

impl Debug for RawId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "RawId({})", self.unzip())
    }
}

impl Display for RawId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.unzip())
    }
}

impl From<NonZeroUsize> for RawId {
    #[inline]
    fn from(value: NonZeroUsize) -> Self {
        Self(value)
    }
}

impl From<RawId> for Index {
    #[inline]
    fn from(id: RawId) -> Self {
        id.unzip()
    }
}

// =========================================================================
// Marker trait
// =========================================================================

/// Marker trait for ID type discrimination.
///
/// Each resource type defines its own marker, ensuring that IDs for different
/// resources cannot be confused. The marker is a zero-sized type that exists
/// only at compile time.
///
/// # Example
///
/// ```rust
/// use flui_foundation::Marker;
///
/// // Define a custom marker for a new resource type
/// #[derive(Debug)]
/// pub enum CustomMarker {}
/// impl Marker for CustomMarker {}
/// ```
pub trait Marker: 'static + Debug {}

// =========================================================================
// Id<T> - The generic typed identifier
// =========================================================================

/// A type-safe identifier for a specific resource type.
///
/// `Id<T>` wraps a `RawId` with a marker type `T` that ensures IDs for
/// different resource types cannot be mixed up at compile time.
///
/// # Type Safety
///
/// `tests/ui/view_id_is_not_an_element_id.rs` pins the diagnostic (`tests/compiler_guards.rs`).
///
/// Keeping the identifier in its own domain compiles:
///
/// ```
/// use flui_foundation::{ViewId, ElementId};
///
/// let view_id = ViewId::new(1);
/// let id: ViewId = view_id;
/// ```
///
/// # Examples
///
/// ```rust
/// use flui_foundation::{ElementId, ViewId};
///
/// let view = ViewId::zip(1);
/// // ElementId is a distinct generational type — no zip/unzip.
/// let element = ElementId::new(1); // 1-based: index() == 0
///
/// // Different types; the compiler prevents mixing them.
/// // assert_eq!(view, element); // Would not compile!
/// assert_eq!(element.index(), 0);
/// ```
// The marker `T` appears only as a compile-time domain tag, never
// behind a reference or owned by the id. `PhantomData<fn() -> T>` makes
// `Id<T>` *invariant*-free over `T` while still requiring `T`, and —
// crucially — keeps `Id<T>: Send + Sync` regardless of `T`'s own auto
// traits (a `fn() -> T` pointer is always `Send + Sync`). A bare
// `PhantomData<T>` would instead make `Id<T>` covariant in `T` and leak
// `T`'s thread-safety, which is wrong for a zero-sized phantom tag.
#[repr(transparent)]
pub struct Id<T: Marker>(RawId, PhantomData<fn() -> T>);

impl<T: Marker> Id<T> {
    /// Creates an ID from a raw ID.
    ///
    /// This is a safe operation: every `RawId` already encodes a valid,
    /// non-zero index, and the marker type `T` carries no runtime
    /// invariant beyond compile-time domain tagging. Re-tagging a
    /// `RawId` under a different marker is a logic concern, not a memory-
    /// safety one, so no `unsafe` contract is required.
    ///
    /// ```rust
    /// use flui_foundation::{ViewId, RawId};
    ///
    /// // This must compile without an `unsafe` block.
    /// let raw = RawId::zip(1);
    /// let _id: ViewId = ViewId::from_raw(raw);
    /// ```
    #[inline]
    #[must_use]
    pub const fn from_raw(raw: RawId) -> Self {
        Self(raw, PhantomData)
    }

    /// Coerce the identifier into its raw underlying representation.
    #[inline]
    #[must_use]
    pub const fn into_raw(self) -> RawId {
        self.0
    }

    /// Zip an index into an Id.
    ///
    /// # Panics
    ///
    /// Panics if `index` is 0.
    #[inline]
    #[track_caller]
    #[must_use]
    pub fn zip(index: Index) -> Self {
        Self(RawId::zip(index), PhantomData)
    }

    /// Unzip an Id back to its index.
    #[inline]
    #[must_use]
    pub const fn unzip(self) -> Index {
        self.0.unzip()
    }

    /// Creates an ID, returning `None` if index is 0.
    #[inline]
    #[must_use]
    pub const fn try_zip(index: Index) -> Option<Self> {
        match RawId::try_zip(index) {
            Some(raw) => Some(Self(raw, PhantomData)),
            None => None,
        }
    }

    // =========================================================================
    // Convenience aliases (for easier migration from old API)
    // =========================================================================

    /// Alias for `zip` - creates an ID from an index.
    ///
    /// # Panics
    ///
    /// Panics if `index` is 0, as [`zip`](Self::zip) does.
    #[inline]
    #[track_caller]
    #[must_use]
    pub fn new(index: Index) -> Self {
        Self::zip(index)
    }

    /// Alias for `unzip` - returns the index.
    #[inline]
    #[must_use]
    pub const fn get(self) -> Index {
        self.unzip()
    }

    /// Alias for `try_zip` - creates an ID if index is non-zero.
    #[inline]
    #[must_use]
    pub const fn new_checked(index: Index) -> Option<Self> {
        Self::try_zip(index)
    }
}

// Manual trait implementations to avoid requiring T: Trait bounds

impl<T: Marker> Copy for Id<T> {}

impl<T: Marker> Clone for Id<T> {
    #[inline]
    fn clone(&self) -> Self {
        *self
    }
}

impl<T: Marker> Debug for Id<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let type_name = core::any::type_name::<T>();
        let marker_name = type_name.rsplit("::").next().unwrap_or(type_name);
        write!(f, "Id<{}>({})", marker_name, self.unzip())
    }
}

impl<T: Marker> Display for Id<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let type_name = core::any::type_name::<T>();
        let marker_name = type_name.rsplit("::").next().unwrap_or(type_name);
        write!(f, "{}({})", marker_name, self.unzip())
    }
}

impl<T: Marker> Hash for Id<T> {
    #[inline]
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.hash(state);
    }
}

impl<T: Marker> PartialEq for Id<T> {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}

impl<T: Marker> Eq for Id<T> {}

impl<T: Marker> PartialOrd for Id<T> {
    #[inline]
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl<T: Marker> Ord for Id<T> {
    #[inline]
    fn cmp(&self, other: &Self) -> Ordering {
        self.0.cmp(&other.0)
    }
}

// Conversions

impl<T: Marker> From<NonZeroUsize> for Id<T> {
    #[inline]
    fn from(value: NonZeroUsize) -> Self {
        Self(RawId::from(value), PhantomData)
    }
}

impl<T: Marker> From<Id<T>> for Index {
    #[inline]
    fn from(id: Id<T>) -> Self {
        id.unzip()
    }
}

impl<T: Marker> From<Id<T>> for RawId {
    #[inline]
    fn from(id: Id<T>) -> Self {
        id.0
    }
}

// Arithmetic operations (for bitmap indexing in dirty tracking)

impl<T: Marker> core::ops::Sub<Index> for Id<T> {
    type Output = Index;

    #[inline]
    fn sub(self, rhs: Index) -> Index {
        self.unzip() - rhs
    }
}

impl<T: Marker> core::ops::Add<Index> for Id<T> {
    type Output = Self;

    #[inline]
    fn add(self, rhs: Index) -> Self {
        Self::zip(self.unzip() + rhs)
    }
}

// `From<Index> for Id<T>` is always available (it used to be gated
// behind `#[cfg(test)]`). The conversion is safe — `Id::zip` wraps a
// 1-based usize and the niche-optimised `NonZeroUsize` guarantees zero
// is rejected at the `From<RawId> for Index` step upstream. Production
// callers gain `Id::from(some_index)` for ergonomics; the
// explicit-conversion path via `Id::zip(idx)` remains for callers that
// prefer the named constructor.
impl<T: Marker> From<Index> for Id<T> {
    fn from(index: Index) -> Self {
        Self::zip(index)
    }
}

// =========================================================================
// TreeId trait — minimal bound for tree-structure generics
// =========================================================================

/// Minimal bound for ID types usable in tree structure generics
/// (such as [`IndexedSlot<I>`](crate::IndexedSlot)).
///
/// This trait bundles the properties tree generics actually need:
/// `Copy`, `Eq`, `Hash`, `Debug`, `Display`, and thread-safety. It does **not**
/// expose `get() -> Index` — exposing the raw slab index would strip the
/// generation from generational IDs such as `ElementId`, making staleness
/// detection impossible at call sites outside `ElementTree`.
///
/// `Identifier` is a supertrait of `TreeId` that additionally provides
/// `get/zip/try_zip` for the non-generational `Id<T: Marker>` family
/// (`ViewId`, `RenderId`, `LayerId`, `SemanticsId`, …).
///
/// `ElementId` implements `TreeId` but **not** `Identifier`, so it can be
/// used as the `I` type parameter in `IndexedSlot<I>` without accidentally exposing an index-only accessor.
///
/// # Example
///
/// ```rust
/// use flui_foundation::{ElementId, TreeId, ViewId};
///
/// fn accepts_any_tree_id<I: TreeId>(id: I) {
///     // Can use Debug/Display, Copy, Eq — but not .get()
///     let _ = format!("{id}");
///     let id2 = id;
///     assert_eq!(id, id2);
/// }
///
/// accepts_any_tree_id(ElementId::new(1));
/// accepts_any_tree_id(ViewId::new(1));
/// ```
pub trait TreeId:
    Copy + Clone + Eq + PartialEq + Ord + PartialOrd + Hash + Debug + Display + 'static
{
    /// A diagnostic value identifying this id in error messages and logs.
    ///
    /// For plain ids this is the slab index; for generational ids it is the
    /// packed `(generation << 32) | index` value. **Diagnostic only** — it
    /// must never be used to index storage (that would strip the generation
    /// and reintroduce ABA).
    fn debug_value(self) -> u64;
}

// Blanket: every Identifier is automatically a TreeId.
impl<T: Identifier> TreeId for T {
    #[inline]
    fn debug_value(self) -> u64 {
        self.get() as u64
    }
}

// =========================================================================
// Identifier trait — index-based ids (the non-generational family)
// =========================================================================

/// Trait alias for index-based ID types usable in tree structures.
///
/// This provides a convenient bound for generic tree algorithms that need
/// to work with the non-generational `Id<T: Marker>` family
/// (`ViewId`, `RenderId`, `LayerId`, `SemanticsId`, …).
///
/// **Do not implement this for `ElementId`**: `Identifier::get()` returns the
/// raw slab index without the generation, making every call site ABA-unsafe.
/// Use `TreeId` as the generic bound where `ElementId` must be accepted.
///
/// # Example
///
/// ```rust
/// use flui_foundation::{Identifier, ViewId};
///
/// fn process_id<I: Identifier>(id: I) -> usize {
///     id.get()
/// }
///
/// assert_eq!(process_id(ViewId::zip(99)), 99);
/// ```
pub trait Identifier: TreeId {
    /// Returns the underlying index value.
    fn get(self) -> Index;

    /// Creates an ID from an index, panics if zero.
    fn zip(index: Index) -> Self;

    /// Creates an ID from an index, returns None if zero.
    fn try_zip(index: Index) -> Option<Self>;
}

// Blanket implementation for all Id<T> types
impl<T: Marker> Identifier for Id<T> {
    #[inline]
    fn get(self) -> Index {
        self.unzip()
    }

    #[inline]
    fn zip(index: Index) -> Self {
        Id::zip(index)
    }

    #[inline]
    fn try_zip(index: Index) -> Option<Self> {
        Id::try_zip(index)
    }
}

// =========================================================================
// Marker types and type aliases
// =========================================================================

/// Define marker types and ID type aliases.
///
/// Two sections:
/// - `plain:` → slab-index ids (`Id<markers::Marker>`, expose `get()`)
/// - `generational:` → ABA-safe arena keys (`GenId<markers::Marker>`,
///   no bare-index accessor)
macro_rules! ids {
    (
        plain: {
            $(
                $(#[$pmeta:meta])*
                pub type $pname:ident $pmarker:ident;
            )*
        }
        generational: {
            $(
                $(#[$gmeta:meta])*
                pub type $gname:ident $gmarker:ident: $gform:ident;
            )*
        }
    ) => {
        /// Marker types for each resource.
        ///
        /// These are zero-sized enum types that exist only at compile time
        /// to provide type safety between different ID domains.
        pub mod markers {
            $(
                #[doc = concat!("Marker type for [`", stringify!($pname), "`](super::", stringify!($pname), ").")]
                #[derive(Debug)]
#[expect(clippy::exhaustive_enums, reason = "an uninhabited id marker has no variants")]
                pub enum $pmarker {}
                impl super::Marker for $pmarker {}
            )*
            $(
                #[doc = concat!("Marker type for [`", stringify!($gname), "`](super::", stringify!($gname), ").")]
                #[derive(Debug)]
#[expect(clippy::exhaustive_enums, reason = "an uninhabited id marker has no variants")]
                pub enum $gmarker {}
                impl super::Marker for $gmarker {}
                impl super::GenDomain for $gmarker {
                    type Key = super::$gform;
                }
            )*
        }

        $(
            $(#[$pmeta])*
            pub type $pname = Id<markers::$pmarker>;
        )*
        $(
            $(#[$gmeta])*
            pub type $gname = GenId<markers::$gmarker>;
        )*
    }
}

ids! {
    plain: {
        /// View ID - index into the View tree.
        ///
        /// Views are immutable configuration objects.
        /// They describe what the UI should look like but don't contain mutable state.
        pub type ViewId View;

        // NOTE: ElementId is NOT generated by this macro.
        // It is a distinct generational type defined below — see `ElementId`.

        /// Layer ID - index into the Layer tree.
        ///
        /// Layers handle compositing and GPU optimization. Created at repaint
        /// boundaries and cached for efficient rendering.
        pub type LayerId Layer;

        /// Semantics ID - index into the Semantics tree.
        ///
        /// `SemanticsNode`s provide accessibility information for screen readers
        /// and other assistive technologies.
        pub type SemanticsId Semantics;
    }
    generational: {
        /// Render ID - a **sealed** key into the `RenderObject` tree of one owner.
        ///
        /// `RenderObject`s handle layout and painting. They form a separate tree
        /// optimized for performance-critical operations.
        ///
        /// Sealed ([`GenId`] of [`SealedKey`], ADR-0565): the render slab
        /// reuses slots, and any id-keyed retained cache or async repaint wake
        /// would otherwise alias a freed-and-reused slot (ABA — stale pixels
        /// under a different node). `RenderTree` accessors compare the
        /// seal and count the id carries with the slot's, so a stale id and an id of
        /// another owner both miss; there is no bare-index `get()`.
        pub type RenderId Render: SealedKey;

        /// Runtime ID - **generational** key identifying one `UiRuntime`
        /// incarnation.
        ///
        /// Generational so a recreated UI runtime never compares equal to its
        /// predecessor: closing and reopening a UI runtime's window mints a fresh
        /// generation at the same (or a reused) slot, and any stale id held
        /// by a worker or cache fails the generation check instead of
        /// silently addressing the new incarnation (ABA).
        ///
        /// Minted by the process composition root (`AppRuntime`). This is a
        /// distinct type from `flui_platform::WindowId`, the identity a
        /// platform host issues each window it opens from its own mint —
        /// the two are not interchangeable and neither converts to the
        /// other.
        pub type UiRuntimeId Runtime: PlainKey;

        /// Data-transfer ID - **generational** key identifying one live
        /// transfer offer: a clipboard snapshot or an in-progress system
        /// drag session (ADR-0312).
        ///
        /// Generational ([`GenId`]): offers are short-lived and their slots
        /// are reused; a stale id held by a widget across a drag-cancel or a
        /// clipboard change must fail the generation check instead of
        /// silently addressing the next offer (ABA). Minted exclusively by
        /// the one offer table inside a platform's single
        /// `DragTransport` instance, so every observable id is
        /// redeemable at the place it was minted.
        pub type DataTransferId DataTransfer: PlainKey;
    }
}

// =========================================================================
// GenId<T> — generic generational arena key
// =========================================================================

/// The form a generational domain's packed key takes: the slot bits it gives
/// a key and what sits above them. Two forms exist, [`PlainKey`] and
/// [`SealedKey`]; the private supertrait keeps a third out of every crate.
pub trait KeyForm: form::Closed {
    /// The low bits of a key that hold its slot.
    const SLOT_BITS: u32;
}

/// What the two key forms do differently in the code they share.
mod form {
    use core::fmt;
    use core::num::NonZeroU64;

    pub trait Closed: 'static {
        /// The word of the 0-based `slot`'s first key that no arena minted:
        /// `GenId::new`'s.
        #[track_caller]
        fn first_word(slot: u32) -> NonZeroU64;
        fn fmt_debug(word: u64, marker: &str, f: &mut fmt::Formatter<'_>) -> fmt::Result;
        fn fmt_display(word: u64, marker: &str, f: &mut fmt::Formatter<'_>) -> fmt::Result;
        /// What `TreeId::debug_value` answers for a key of this form.
        fn debug_value(word: u64) -> u64;
    }
}

/// A plain key: a 32-bit slot with a [`Generation`] above it,
/// `(generation << 32) | slot` (ADR-0320 §1).
#[derive(Debug)]
#[expect(
    clippy::exhaustive_enums,
    reason = "an uninhabited key form has no variants"
)]
pub enum PlainKey {}

/// A sealed key: a 26-bit slot, a [`Count`] above it and the arena's
/// [`ArenaSeal`] above that, `seal << 51 | count << 26 | slot` (ADR-0565 §1).
#[derive(Debug)]
#[expect(
    clippy::exhaustive_enums,
    reason = "an uninhabited key form has no variants"
)]
pub enum SealedKey {}

impl KeyForm for PlainKey {
    const SLOT_BITS: u32 = 32;
}

impl KeyForm for SealedKey {
    const SLOT_BITS: u32 = SEALED_SLOT_BITS;
}

impl form::Closed for PlainKey {
    #[track_caller]
    fn first_word(slot: u32) -> core::num::NonZeroU64 {
        pack_generational(slot, Generation::FIRST)
    }

    fn fmt_debug(word: u64, marker: &str, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "GenId<{marker}>(index={}, generation={})",
            word as u32,
            word >> 32
        )
    }

    fn fmt_display(word: u64, marker: &str, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{marker}({}:{})", word as u32, word >> 32)
    }

    fn debug_value(word: u64) -> u64 {
        word
    }
}

impl form::Closed for SealedKey {
    #[track_caller]
    fn first_word(slot: u32) -> core::num::NonZeroU64 {
        pack_sealed(0, Count::FIRST, slot)
    }

    fn fmt_debug(word: u64, marker: &str, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (seal, count, slot) = unpack_sealed(word);
        write!(
            f,
            "GenId<{marker}>(index={slot}, seal={seal}, count={count})"
        )
    }

    fn fmt_display(word: u64, marker: &str, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (seal, count, slot) = unpack_sealed(word);
        write!(f, "{marker}({slot}:{count}@{seal})")
    }

    fn debug_value(word: u64) -> u64 {
        let (_, count, slot) = unpack_sealed(word);
        (count << 32) | slot
    }
}

/// The marker of a generational domain, and the one form its keys take.
pub trait GenDomain: Marker {
    /// The form of this domain's packed key.
    type Key: KeyForm;
}

/// A generational domain whose arenas each lease a seal from the domain's one
/// table, so an id of one arena resolves in no other (ADR-0565).
pub trait SealedDomain: GenDomain<Key = SealedKey> + Sized {
    /// The domain's table in this image.
    fn seals() -> &'static SealPool<Self>;
}

/// The seal table of the render id domain: one per image, 16 KiB of zeroed
/// data. Permanent process state that ADR-0097 §2 lists (ADR-0565 §3).
static RENDER_SEALS: SealPool<markers::Render> = SealPool::new();

impl SealedDomain for markers::Render {
    fn seals() -> &'static SealPool<Self> {
        &RENDER_SEALS
    }
}

/// A type-safe **generational** identifier for slab/arena-backed trees.
///
/// A domain's marker names the form of its key ([`GenDomain::Key`]):
///
/// - a [`PlainKey`] packs a 32-bit slot index and a non-zero [`Generation`]
///   as `(generation << 32) | index`, the scheme of [`ElementId`];
/// - a [`SealedKey`], the form of [`RenderId`], packs a 26-bit slot, its
///   [`Count`] and the [`ArenaSeal`] its arena leased, so an id of one arena
///   resolves in no other (ADR-0565). A sealed key gives no integer that holds
///   its seal: outside its owner it is named by its [`SlotName`].
///
/// # Why generational
///
/// A bare slab index is reused after removal: a stale id minted against the
/// old occupant silently addresses the new one (ABA). Any id-keyed cache,
/// async wake, or cross-frame reference then targets the wrong node. The
/// generation or count makes staleness detectable: the owning tree steps the
/// slot's value on free, and its accessors compare before exposing the slot.
///
/// # No `Identifier` impl
///
/// Like [`ElementId`], `GenId<T>` deliberately does **not** implement
/// [`Identifier`]: `Identifier::get()` would strip the generation and make
/// every `id.get() - 1` call site ABA-unsafe again. Use [`Self::index`]
/// inside the owning tree's accessors only.
///
/// `tests/ui/render_id_has_no_bare_index.rs` pins the diagnostic (`tests/compiler_guards.rs`).
///
/// The owner's slot accessor compiles:
///
/// ```
/// use flui_foundation::{Identifier, RenderId};
/// let id = RenderId::new(1);
/// let _ = id.index();
/// ```
///
/// # Niche optimisation
///
/// A generation or a count is at least 1, so the all-zero pattern is free
/// for `Option<GenId<T>>` (same size as `GenId<T>`).
///
/// # Reserved domain bit
///
/// Neither form reaches the top bit ([`DOMAIN_BIT`]). A domain that publishes
/// its ids next to another's sets the bit on its own published form (a
/// synthetic semantics identity does), and the raw decoders refuse such a
/// value.
#[repr(transparent)]
pub struct GenId<T: GenDomain>(core::num::NonZeroU64, PhantomData<fn() -> T>);

/// `(generation << 32) | index`: non-zero because a generation is, with the
/// [`DOMAIN_BIT`] clear because a generation is at most [`Generation::LAST`].
fn pack_generational(index: u32, generation: Generation) -> core::num::NonZeroU64 {
    let packed = (u64::from(generation.as_u32()) << 32) | u64::from(index);
    debug_assert_eq!(packed & DOMAIN_BIT, 0, "BUG: a Generation is at most LAST");
    core::num::NonZeroU64::new(packed)
        .expect("BUG: a Generation is non-zero, so the packed value's high bits are non-zero")
}

/// `seal << 51 | count << 26 | slot`, below the [`DOMAIN_BIT`].
///
/// # Panics
///
/// When `slot` is past the sealed key's slot width.
#[track_caller]
const fn pack_sealed(seal: u16, count: Count, slot: u32) -> core::num::NonZeroU64 {
    assert!(
        slot <= LAST_SEALED_SLOT,
        "a sealed key's slot is at most 2^26 - 1"
    );
    let packed =
        ((seal as u64) << SEAL_SHIFT) | ((count.get() as u64) << SEALED_SLOT_BITS) | slot as u64;
    match core::num::NonZeroU64::new(packed) {
        Some(packed) => packed,
        None => panic!("BUG: a count is non-zero"),
    }
}

/// The seal, count and slot of a sealed key's word.
const fn unpack_sealed(word: u64) -> (u64, u64, u64) {
    (
        word >> SEAL_SHIFT,
        (word >> SEALED_SLOT_BITS) & ((1 << COUNT_BITS) - 1),
        word & SEALED_SLOT_MASK,
    )
}

/// The generation a packed value read back from a wire or a trace carries,
/// or `None` when it carries none (high bits zero) or sets the
/// [`DOMAIN_BIT`].
fn decode_generational(packed: u64) -> Option<core::num::NonZeroU64> {
    let generation = core::num::NonZeroU32::new((packed >> 32) as u32)?;
    Generation::try_from(generation).ok()?;
    core::num::NonZeroU64::new(packed)
}

/// The generation in the high bits of a value [`pack_generational`] or
/// [`decode_generational`] admitted.
fn packed_generation(packed: core::num::NonZeroU64) -> Generation {
    core::num::NonZeroU32::new((packed.get() >> 32) as u32)
        .and_then(|generation| Generation::try_from(generation).ok())
        .expect("BUG: every packed generational key is admitted by pack_generational or decode_generational")
}

impl<T: GenDomain> GenId<T> {
    /// Convenience constructor preserving the 1-based `n` convention:
    /// `GenId::new(1).index() == 0`, at the first generation of a plain key
    /// and at seal 0 and the first count of a sealed one. For tests and
    /// fixtures: a sealed `new` names no node of any arena, since no arena
    /// leases seal 0.
    ///
    /// # Panics
    ///
    /// Panics if `n == 0` (1-based invariant) or `n - 1` is past the form's
    /// slot width.
    #[inline]
    #[track_caller]
    #[must_use]
    pub fn new(n: usize) -> Self {
        assert!(n >= 1, "GenId::new requires n >= 1 (1-based index); got 0");
        let index = u32::try_from(n - 1)
            .expect("GenId::new index overflows u32; tree exceeds u32::MAX slots");
        Self(<T::Key as form::Closed>::first_word(index), PhantomData)
    }

    /// The 0-based slab slot index packed into this id.
    ///
    /// For the owning tree's internal slot resolution only — every external
    /// access must go through the tree's checked accessors.
    #[inline]
    #[must_use]
    pub fn index(self) -> u32 {
        (self.0.get() & ((1u64 << T::Key::SLOT_BITS) - 1)) as u32
    }

    /// The whole word, for the crate's ledgers.
    #[inline]
    pub(crate) const fn word(self) -> u64 {
        self.0.get()
    }
}

impl<T: GenDomain<Key = PlainKey>> GenId<T> {
    /// Construct from explicit slab slot index and generation.
    ///
    /// A [`Generation`] is at most [`Generation::LAST`], so the id never
    /// carries the [`DOMAIN_BIT`]; a raw generation enters through
    /// `Generation::try_from`, which refuses that bit.
    #[inline]
    #[must_use]
    pub fn new_gen(index: u32, generation: Generation) -> Self {
        Self(pack_generational(index, generation), PhantomData)
    }

    /// The generation packed into this id.
    #[inline]
    #[must_use]
    pub fn generation(self) -> Generation {
        packed_generation(self.0)
    }

    /// The raw packed `NonZeroU64` value (tracing/logging).
    #[inline]
    #[must_use]
    pub fn as_u64(self) -> u64 {
        self.0.get()
    }

    /// The id whose [`Self::as_u64`] is `packed`, or `None` when `packed` has no generation
    /// (its high 32 bits are zero) or sets the reserved [`DOMAIN_BIT`], which no id minted
    /// by `new`/`new_gen` has.
    ///
    /// For a value read back from a trace field or a wire message. It proves the value is
    /// well-formed, not that the slot is live: resolving it still goes through the owner's
    /// generation check.
    #[inline]
    #[must_use]
    pub fn from_u64(packed: u64) -> Option<Self> {
        decode_generational(packed).map(|packed| Self(packed, PhantomData))
    }
}

impl<T: GenDomain<Key = SealedKey>> GenId<T> {
    /// The seal of the arena that minted this id, or `None` for a fixture id,
    /// whose seal 0 no arena leases.
    #[inline]
    #[must_use]
    pub fn seal(self) -> Option<ArenaSeal> {
        let (seal, _, _) = unpack_sealed(self.0.get());
        u16::try_from(seal).ok().and_then(ArenaSeal::new)
    }

    /// The seal and the count: what a table indexed by slot stores to tell
    /// this occupant from every other.
    #[inline]
    #[must_use]
    pub fn sealed_count(self) -> SealedCount {
        let (seal, _, _) = unpack_sealed(self.0.get());
        SealedCount::new(
            u16::try_from(seal).expect("BUG: a seal is 12 bits"),
            self.count(),
        )
    }

    /// The name of this occupant outside its owner: its slot and count, with
    /// no seal (ADR-0565 §4).
    #[inline]
    #[must_use]
    pub fn name(self) -> SlotName {
        SlotName::new(self.index(), self.count())
            .expect("BUG: a sealed key's slot is within the sealed slot width")
    }

    /// A fixture id at seal 0: it names no node of any arena.
    ///
    /// # Panics
    ///
    /// When `slot` is past the sealed key's slot width.
    #[inline]
    #[track_caller]
    #[must_use]
    pub fn fixture(slot: u32, count: Count) -> Self {
        Self(pack_sealed(0, count, slot), PhantomData)
    }

    /// The id of `slot` at `count` in the arena of `seal`.
    #[inline]
    pub(crate) const fn sealed(seal: u16, count: Count, slot: u32) -> Self {
        Self(pack_sealed(seal, count, slot), PhantomData)
    }

    fn count(self) -> Count {
        let (_, count, _) = unpack_sealed(self.0.get());
        core::num::NonZeroU32::new(count as u32)
            .and_then(|count| Count::try_from(count).ok())
            .expect("BUG: every sealed key carries a count of 1..=Count::LAST")
    }
}

// Manual impls so `T` needs no bounds beyond `GenDomain` (same rationale as `Id<T>`).
impl<T: GenDomain> Copy for GenId<T> {}
impl<T: GenDomain> Clone for GenId<T> {
    #[inline]
    fn clone(&self) -> Self {
        *self
    }
}
impl<T: GenDomain> PartialEq for GenId<T> {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}
impl<T: GenDomain> Eq for GenId<T> {}
impl<T: GenDomain> PartialOrd for GenId<T> {
    #[inline]
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl<T: GenDomain> Ord for GenId<T> {
    #[inline]
    fn cmp(&self, other: &Self) -> Ordering {
        self.0.cmp(&other.0)
    }
}
impl<T: GenDomain> Hash for GenId<T> {
    #[inline]
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.hash(state);
    }
}

/// The marker's own name, without its module path.
fn marker_name<T>() -> &'static str {
    let type_name = core::any::type_name::<T>();
    type_name.rsplit("::").next().unwrap_or(type_name)
}

impl<T: GenDomain> Debug for GenId<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        <T::Key as form::Closed>::fmt_debug(self.0.get(), marker_name::<T>(), f)
    }
}

impl<T: GenDomain> Display for GenId<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        <T::Key as form::Closed>::fmt_display(self.0.get(), marker_name::<T>(), f)
    }
}

// TreeId directly (NOT via the Identifier blanket — GenId must not expose get()).
impl<T: GenDomain> TreeId for GenId<T> {
    #[inline]
    fn debug_value(self) -> u64 {
        <T::Key as form::Closed>::debug_value(self.0.get())
    }
}

const _: () = assert!(
    core::mem::size_of::<GenId<markers::Render>>()
        == core::mem::size_of::<Option<GenId<markers::Render>>>(),
    "GenId niche invariant broken: a count must be non-zero"
);

const _: () = assert!(
    core::mem::size_of::<RenderId>() == 8,
    "a render id is 64 bits (ADR-0565)"
);

// =========================================================================
// PresentationId — one presentation-runtime incarnation
// =========================================================================

#[derive(Debug)]
enum PresentationMarker {}

impl Marker for PresentationMarker {}
impl GenDomain for PresentationMarker {
    type Key = PlainKey;
}

/// Generational identity of one presentation-runtime incarnation.
///
/// A presentation owns the window/surface-facing state for one mounted UI:
/// input routing, frame scheduling, and the render pipeline. Its identity is
/// deliberately distinct from both [`UiRuntimeId`] and a platform-native window
/// handle. A UI runtime may own multiple presentations, and replacing a native
/// window does not make those identity domains interchangeable.
///
/// The low 32 bits store a zero-based owner slot and the high 32 bits store a
/// non-zero generation. Reusing a released slot therefore mints a different
/// identity, so a stale frame, input event, or worker result cannot address a
/// later presentation incarnation by accident.
///
/// `PresentationId` is a nominal newtype, not a type alias or a conversion
/// layer around [`UiRuntimeId`]:
///
/// `tests/ui/ui_runtime_id_is_not_a_presentation_id.rs` pins the diagnostic (`tests/compiler_guards.rs`).
///
/// Keeping the UI runtime's own type compiles:
///
/// ```
/// use flui_foundation::{PresentationId, UiRuntimeId};
///
/// let ui_runtime = UiRuntimeId::new(1);
/// let id: UiRuntimeId = ui_runtime;
/// ```
///
/// Like [`GenId`] and [`ElementId`], this type intentionally does not
/// implement [`Identifier`]. Owner storage must validate both the slot and
/// generation instead of indexing through a generation-erasing `get()`.
///
/// `tests/ui/presentation_id_has_no_bare_index.rs` pins the diagnostic (`tests/compiler_guards.rs`).
///
/// The owner's slot accessor compiles:
///
/// ```
/// use flui_foundation::{Identifier, PresentationId};
///
/// let presentation = PresentationId::new(1);
/// let _ = presentation.index();
/// ```
///
/// The non-zero generation preserves the null niche, so
/// `Option<PresentationId>` occupies the same eight bytes as
/// `PresentationId`.
#[repr(transparent)]
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PresentationId(GenId<PresentationMarker>);

const _: () = assert!(
    core::mem::size_of::<PresentationId>() == core::mem::size_of::<Option<PresentationId>>(),
    "PresentationId niche invariant broken: Option<PresentationId> must remain eight bytes"
);

impl PresentationId {
    /// Constructs an identity from a zero-based owner slot and its generation.
    #[inline]
    #[must_use]
    pub fn new_gen(index: u32, generation: Generation) -> Self {
        Self(GenId::new_gen(index, generation))
    }

    /// Constructs a first-generation identity from a one-based slot number.
    ///
    /// `new(1)` addresses owner slot `0` with generation `1`. Production
    /// identities should be minted by the presentation owner so slot reuse
    /// advances the generation.
    ///
    /// # Panics
    ///
    /// Panics if `n == 0` or if `n - 1` exceeds `u32::MAX`.
    #[inline]
    #[track_caller]
    #[must_use]
    pub fn new(n: usize) -> Self {
        Self(GenId::new(n))
    }

    /// Returns the zero-based owner slot encoded in this identity.
    ///
    /// Only the owning presentation registry should use this value to resolve
    /// storage, and it must validate [`Self::generation`] before exposing a
    /// slot occupant.
    #[inline]
    #[must_use]
    pub fn index(self) -> u32 {
        self.0.index()
    }

    /// Returns the incarnation generation encoded in this identity.
    #[inline]
    #[must_use]
    pub fn generation(self) -> Generation {
        self.0.generation()
    }

    /// Returns the packed identity value for diagnostics and tracing.
    ///
    /// This value must not be used as a storage index.
    #[inline]
    #[must_use]
    pub fn as_u64(self) -> u64 {
        self.0.as_u64()
    }

    /// The identity whose [`Self::as_u64`] is `packed`, or `None` for a value no identity has.
    ///
    /// For a value read back from a trace field; it does not prove the slot is live.
    #[inline]
    #[must_use]
    pub fn from_u64(packed: u64) -> Option<Self> {
        GenId::from_u64(packed).map(Self)
    }
}

impl Debug for PresentationId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "PresentationId(index={}, generation={})",
            self.index(),
            self.generation()
        )
    }
}

impl Display for PresentationId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Presentation({}:{})", self.index(), self.generation())
    }
}

impl TreeId for PresentationId {
    #[inline]
    fn debug_value(self) -> u64 {
        self.as_u64()
    }
}

// =========================================================================
// PresentationAddress — the full routable identity of one presentation
// =========================================================================

/// The full routable identity of one presentation: which UI runtime incarnation
/// owns it, and which presentation incarnation within that UI runtime.
///
/// `UiRuntimeId` and `PresentationId` are each independently generational, but
/// neither alone is a safe cross-thread address: two different UI runtime
/// incarnations can mint an identical `PresentationId` (same slot, same
/// generation) if their presentation counters happen to align, so a
/// protocol that carries only `PresentationId` cannot distinguish "the
/// right presentation in UI runtime A" from "a same-numbered presentation in
/// unrelated UI runtime B." Every protocol that crosses a thread or owner
/// boundary and needs to address one exact presentation — the raster
/// mailbox, the platform-to-UI runtime dispatch table, the single native-window
/// map — carries this full pair, never `PresentationId` alone.
///
/// Promoted here (rule of three): `flui-app`, `flui-layer`, and
/// `flui-engine` each need this exact pair, so it lives in `flui-foundation`
/// alongside the ids it pairs rather than as a private duplicate in any one
/// of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PresentationAddress {
    /// Which `UiRuntime` incarnation owns this presentation.
    pub ui_runtime_id: UiRuntimeId,
    /// Which presentation incarnation, within that UI runtime, this address
    /// names.
    pub presentation_id: PresentationId,
}

const _: () = {
    const fn assert_send_sync_copy<T: Send + Sync + Copy>() {}
    assert_send_sync_copy::<PresentationAddress>();
};

// =========================================================================
// ElementId — generational arena key for the element tree
// =========================================================================

/// Generational arena key for the element tree.
///
/// Packs a 32-bit slab slot index and a 32-bit non-zero generation into a
/// single `NonZeroU64` using the layout `(generation << 32) | index`.
///
/// # Niche optimisation
///
/// The all-zero bit pattern is unreachable: `generation` is a non-zero `Generation`,
/// so the high 32 bits are never zero. `Option<ElementId>` therefore has the
/// same size as `ElementId` — the compiler uses 0 as the `None` sentinel.
///
/// ```rust
/// assert_eq!(
///     std::mem::size_of::<flui_foundation::ElementId>(),
///     std::mem::size_of::<Option<flui_foundation::ElementId>>(),
/// );
/// ```
///
/// # Staleness detection
///
/// Each slab slot carries a parallel generation counter. When a slot is freed
/// (eager remove or finalize), its generation is bumped. Any id that was minted
/// against the old generation now carries a stale generation value and will not
/// match the slot's current counter, causing all `ElementTree` accessors to
/// return `None`.
///
/// The staleness compare lives **only** inside `ElementTree`'s accessors —
/// `get` / `get_mut` / `contains` / `remove` / `remove_finalized` all route
/// through one private `resolve_index`. Call sites outside `ElementTree` must
/// go through those accessors; they must not call `id.index()` and index the
/// slab directly.
///
/// # No `Identifier` impl
///
/// `ElementId` does **not** implement `Identifier`. `Identifier::get()` returns
/// the raw slab index, stripping the generation and making every `id.get()-1`
/// call ABA-unsafe. Use `.index()` (0-based slab index) and `.generation()` for
/// all internal operations; external consumers use the `ElementTree` accessors.
///
/// The absence of a bare-index accessor is enforced at compile time: the
/// generational id has no `get()` (nor `Identifier::zip`/`unzip`):
///
/// `tests/ui/element_id_has_no_bare_index.rs` pins the diagnostic (`tests/compiler_guards.rs`).
///
/// The owner's slot accessor compiles:
///
/// ```
/// use flui_foundation::{ElementId, Identifier};
/// let id = ElementId::new(1);
/// let _ = id.index();
/// ```
///
/// # Wire format
///
/// `ElementId` serialises as a `u64` (the packed `NonZeroU64` value). This is a
/// **wire-format break** from the old `Id<Element>` which serialised as a
/// `usize`. Element IDs are not persisted in any protocol, so this is acceptable.
#[repr(transparent)]
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ElementId(core::num::NonZeroU64);

// Compile-time niche assertion: must hold before any production code runs.
const _: () = assert!(
    core::mem::size_of::<ElementId>() == core::mem::size_of::<Option<ElementId>>(),
    "ElementId niche invariant broken: Option<ElementId> is larger than ElementId. \
     Generation field must be NonZeroU32 so the high 32 bits are never all-zero."
);

impl ElementId {
    /// Construct from explicit slab slot index and generation.
    ///
    /// The packed value is `(generation << 32) | index`. A [`Generation`] is
    /// non-zero and at most [`Generation::LAST`], so the value is non-zero and
    /// its reserved [`DOMAIN_BIT`] is clear.
    ///
    /// # Index cap
    ///
    /// `index` occupies the low 32 bits, so any value `0..=u32::MAX` packs
    /// losslessly (`u32::MAX + 1` addressable slots). `ElementTree` enforces
    /// the bound earlier — `alloc_id` narrows the `usize` slab index via
    /// `u32::try_from` and panics if a tree ever exceeds `u32::MAX` slots.
    #[inline]
    #[must_use]
    pub fn new_gen(index: u32, generation: Generation) -> Self {
        Self(pack_generational(index, generation))
    }

    /// Convenience constructor preserving the 1-based `n` convention used by
    /// existing call sites: `new(n)` is equivalent to
    /// `new_gen((n - 1) as u32, Generation::FIRST)`.
    ///
    /// This maps 1-based indices to 0-based slab slots with generation = 1
    /// so that `ElementId::new(1).index() == 0`.
    ///
    /// # Panics
    ///
    /// Panics if `n` is 0 — the 1-based invariant requires `n >= 1`.
    /// Panics if `n - 1` overflows `u32` (more than `u32::MAX` elements).
    #[inline]
    #[track_caller]
    #[must_use]
    pub fn new(n: usize) -> Self {
        assert!(
            n >= 1,
            "ElementId::new requires n >= 1 (1-based index); got 0"
        );
        let index = u32::try_from(n - 1)
            .expect("ElementId::new index overflows u32; tree exceeds u32::MAX elements");
        Self::new_gen(index, Generation::FIRST)
    }

    /// The 0-based slab slot index packed into this id.
    ///
    /// Use this (not a missing `.get()`) when you need the raw slab index for
    /// `ElementTree`-internal operations. All external consumers must go through
    /// `ElementTree`'s accessors (`get` / `get_mut` / `contains` / `remove` /
    /// `remove_finalized`), which perform the generation check before exposing
    /// the slot.
    #[inline]
    #[must_use]
    pub fn index(self) -> u32 {
        // The low 32 bits hold the index.
        (self.0.get() & 0xFFFF_FFFF) as u32
    }

    /// The generation packed into this id.
    ///
    /// A stale id (pointing at a freed-and-reused slot) will have a generation
    /// that no longer matches the slot's current generation in `ElementTree`.
    #[inline]
    #[must_use]
    pub fn generation(self) -> Generation {
        packed_generation(self.0)
    }

    /// The raw packed `NonZeroU64` value. Useful for tracing / logging.
    #[inline]
    #[must_use]
    pub fn as_u64(self) -> u64 {
        self.0.get()
    }
}

impl core::fmt::Debug for ElementId {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(
            f,
            "ElementId(index={}, generation={})",
            self.index(),
            self.generation()
        )
    }
}

impl core::fmt::Display for ElementId {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "Element({}:{})", self.index(), self.generation())
    }
}

// `ElementId` is `Copy` + `Send` + `Sync` (all fields are plain integers).
// `TreeId` is auto-satisfied via the blanket `impl<T: Identifier> TreeId for T`
// (but ElementId does NOT implement Identifier — it implements TreeId directly).
impl TreeId for ElementId {
    #[inline]
    fn debug_value(self) -> u64 {
        self.as_u64()
    }
}

// =========================================================================
// Serde support
// =========================================================================

#[cfg(feature = "serde")]
mod serde_impl {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    use super::{ElementId, Id, Index, Marker, RawId};

    impl Serialize for RawId {
        fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            self.unzip().serialize(serializer)
        }
    }

    impl<'de> Deserialize<'de> for RawId {
        fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
            let index = Index::deserialize(deserializer)?;
            RawId::try_zip(index)
                .ok_or_else(|| serde::de::Error::custom("ID index must be non-zero"))
        }
    }

    impl<T: Marker> Serialize for Id<T> {
        fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            self.0.serialize(serializer)
        }
    }

    impl<'de, T: Marker> Deserialize<'de> for Id<T> {
        fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
            let raw = RawId::deserialize(deserializer)?;
            // `from_raw` is infallible and safe: the deserialized
            // `RawId` already upholds the non-zero niche invariant.
            Ok(Self::from_raw(raw))
        }
    }

    /// `ElementId` serialises as a `u64` (the packed `NonZeroU64` value).
    ///
    /// Wire-format note: this differs from the old `Id<Element>` which
    /// serialised as a `usize`. Element IDs are not persisted in any external
    /// protocol, so this break is acceptable.
    impl Serialize for ElementId {
        fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            self.as_u64().serialize(serializer)
        }
    }

    impl<'de> Deserialize<'de> for ElementId {
        fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
            let packed = u64::deserialize(deserializer)?;
            super::decode_generational(packed)
                .map(ElementId)
                .ok_or_else(|| {
                    serde::de::Error::custom(
                        "ElementId generation field (high 32 bits) must be non-zero \
                     and leave the reserved domain bit clear",
                    )
                })
        }
    }
}

// =========================================================================
// Tests
// =========================================================================

#[cfg(test)]
mod tests {
    use core::num::NonZeroU32;

    use super::*;

    #[test]
    fn a_packed_value_read_back_from_a_trace_field_names_the_same_identity() {
        let presentation = PresentationId::new_gen(
            7,
            Generation::try_from(NonZeroU32::new(3).unwrap()).unwrap(),
        );
        assert_eq!(
            PresentationId::from_u64(presentation.as_u64()),
            Some(presentation)
        );
        let runtime = UiRuntimeId::new_gen(0, Generation::FIRST);
        assert_eq!(UiRuntimeId::from_u64(runtime.as_u64()), Some(runtime));
        // No minted identity has a zero generation, so such a value is not an identity.
        assert_eq!(PresentationId::from_u64(0), None);
        assert_eq!(PresentationId::from_u64(41), None);
    }

    // -----------------------------------------------------------------------
    // RawId tests
    // -----------------------------------------------------------------------

    // -----------------------------------------------------------------------
    // Id<T> tests
    // -----------------------------------------------------------------------

    // -----------------------------------------------------------------------
    // GenId (generational, RenderId) tests
    // -----------------------------------------------------------------------

    /// ABA safety: same slot, different count → distinct ids.
    fn gen_id_stale_generation_is_distinct() {
        let first = crate::generation::Count::FIRST;
        let second = first.next().expect("a count after the first");
        let live = RenderId::fixture(5, second);
        let stale = RenderId::fixture(5, first);
        assert_ne!(
            stale, live,
            "a stale RenderId must never compare equal to the slot's live id"
        );
    }

    // -----------------------------------------------------------------------
    // PresentationId tests
    // -----------------------------------------------------------------------

    // -----------------------------------------------------------------------
    // ElementId (generational) tests
    // -----------------------------------------------------------------------

    /// Niche/size: `Option<ElementId>` must have the same size as `ElementId`.
    /// The all-zero bit pattern is unreachable because generation >= 1.
    fn element_id_niche_size() {
        assert_eq!(
            size_of::<ElementId>(),
            size_of::<Option<ElementId>>(),
            "Option<ElementId> niche invariant: must equal size_of::<ElementId>()"
        );
        assert_eq!(
            size_of::<ElementId>(),
            size_of::<u64>(),
            "ElementId must be 8 bytes (NonZeroU64)"
        );
    }

    /// Zero input panics with a helpful message.
    fn element_id_new_zero_panics() {
        let payload =
            crate::panic::catch(|| ElementId::new(0)).expect_err("ElementId::new(0) must panic");
        let message = payload
            .payload()
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| payload.payload().downcast_ref::<&str>().copied())
            .unwrap_or_default();
        assert!(
            message.contains("ElementId::new requires n >= 1"),
            "unexpected panic message: {message}"
        );
    }

    /// The deserialiser rejects a packed `u64` whose high 32 bits
    /// (generation) are zero — a tampered/foreign value that could otherwise
    /// fabricate a generation-0 id that no live slot ever mints.
    #[cfg(feature = "serde")]
    fn element_id_serde_rejects_zero_generation() {
        // index=1, generation=0 → high 32 bits clear.
        let tampered = 0x0000_0000_0000_0001u64;
        let err = serde_json::from_str::<ElementId>(&tampered.to_string())
            .expect_err("generation==0 must be rejected");
        assert!(
            err.to_string().contains("generation"),
            "rejection must cite the generation invariant, got: {err}"
        );

        // A fully-zero packed value (the `Option` niche / None sentinel) is
        // likewise not a valid `ElementId`.
        assert!(serde_json::from_str::<ElementId>("0").is_err());
    }

    #[test]
    fn id_contract() {
        crate::test_cases::run_cases(&[
            (
                "a stale generation is distinct",
                gen_id_stale_generation_is_distinct,
            ),
            ("Option<ElementId> keeps the niche", element_id_niche_size),
            ("ElementId::new(0) panics", element_id_new_zero_panics),
            #[cfg(feature = "serde")]
            (
                "serde rejects a zero generation",
                element_id_serde_rejects_zero_generation,
            ),
        ]);
    }
}
