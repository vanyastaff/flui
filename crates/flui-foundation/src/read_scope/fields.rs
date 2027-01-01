//! The fields a read names: [`FieldSet`], untyped, and [`FieldMask<D>`], typed by the data
//! whose fields it names (ADR-0549 §1). A signal read names [`FieldSet::ALL`].

use std::marker::PhantomData;

/// An **untyped** set of fields: the type-erased form of [`FieldMask<D>`] that a
/// read records and a reactive graph's ledger carries (ADR-0549 §1).
///
/// Application code cannot build one with specific fields (only `NONE` and
/// `ALL`): it passes a typed [`FieldMask<D>`], which the graph's crate lowers once
/// the data type has been checked. `ALL` is what a whole read names.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub struct FieldSet(u64);

impl FieldSet {
    /// No field.
    pub const NONE: Self = Self(0);
    /// Every field, including ones a future derive adds.
    pub const ALL: Self = Self(u64::MAX);

    /// Both sets.
    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// Whether the two sets share at least one field.
    #[must_use]
    pub const fn intersects(self, other: Self) -> bool {
        self.0 & other.0 != 0
    }

    /// Whether no field is set.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// The set that holds bit `index` alone, for the keys a [`SelectedKey`](super::SelectedKey)
    /// spreads over the bits of its source.
    pub(super) const fn bit(index: u32) -> Self {
        Self(1 << (index % u64::BITS))
    }

    /// The set with exactly the bits of `bits`. For the graph's crate, which
    /// keeps one bit for each type an element publishes; `clippy.toml` refuses it
    /// anywhere else, since an untyped set recorded as a dependency names no data.
    #[doc(hidden)]
    #[must_use]
    pub const fn from_bits(bits: u64) -> Self {
        Self(bits)
    }

    /// The raw bits (diagnostics).
    #[must_use]
    pub const fn bits(self) -> u64 {
        self.0
    }
}

impl std::ops::BitOr for FieldSet {
    type Output = Self;
    fn bitor(self, rhs: Self) -> Self {
        self.union(rhs)
    }
}

impl std::ops::BitOrAssign for FieldSet {
    fn bitor_assign(&mut self, rhs: Self) {
        *self = self.union(rhs);
    }
}

/// Which fields of the data type `D` a reader read, or a write changed: one bit
/// per field (ADR-0549 §1).
///
/// The data type is part of the mask's type, so a mask cannot be passed where
/// another type's fields are named. A mask of another data type is a compile
/// error: `wants_size(FieldMask::<Size>::bit(0))` compiles, and the same call
/// with a `Theme` mask does not (`flui-view`'s
/// `tests/ui/field_mask_of_another_type_is_refused.rs`):
///
/// ```
/// use flui_foundation::read_scope::FieldMask;
///
/// struct Size;
///
/// fn wants_size(_mask: FieldMask<Size>) {}
/// wants_size(FieldMask::<Size>::bit(0));
/// ```
pub struct FieldMask<D> {
    set: FieldSet,
    // `fn(D) -> D`: INVARIANT in `D` (a covariant marker would let subtyping
    // coerce e.g. `FieldMask<for<'a> fn(&'a str)>` into
    // `FieldMask<fn(&'static str)>`, two distinct data types), and
    // Send/Sync/Copy regardless of `D`.
    data: PhantomData<fn(D) -> D>,
}

impl<D> FieldMask<D> {
    /// No field.
    pub const NONE: Self = Self::from_set(FieldSet::NONE);
    /// Every field, including ones a future derive adds: the whole-type
    /// dependency.
    pub const ALL: Self = Self::from_set(FieldSet::ALL);

    pub(super) const fn from_set(set: FieldSet) -> Self {
        Self {
            set,
            data: PhantomData,
        }
    }

    /// The mask of field number `index` (0-based, in declaration order).
    ///
    /// # Panics
    ///
    /// At compile time (in a `const`) or at run time if `index >= 64`; the
    /// derive refuses structs with more fields than the mask carries.
    #[must_use]
    pub const fn bit(index: u32) -> Self {
        assert!(
            index < 64,
            "FieldMask carries 64 fields; the derive refuses larger structs"
        );
        Self::from_set(FieldSet(1u64 << index))
    }

    /// Both sets.
    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self::from_set(self.set.union(other.set))
    }

    /// Whether the two sets share at least one field.
    #[must_use]
    pub const fn intersects(self, other: Self) -> bool {
        self.set.intersects(other.set)
    }

    /// Whether no field is set.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.set.is_empty()
    }

    /// The raw bits (diagnostics).
    #[must_use]
    pub const fn bits(self) -> u64 {
        self.set.bits()
    }

    /// Lower to the untyped [`FieldSet`] a ledger carries, once the data type
    /// has been checked. For the graph's crate; `clippy.toml` refuses it anywhere
    /// else, since a lowered mask handed to another source names fields of no
    /// data it reads.
    #[doc(hidden)]
    #[must_use]
    pub const fn erase(self) -> FieldSet {
        self.set
    }

    /// The untyped set, inside `read_scope`, whose types check what it names.
    pub(super) const fn set(self) -> FieldSet {
        self.set
    }
}

// Manual impls: a derive would demand `D: Clone`/`D: PartialEq`/…, but the
// data type is only a marker here.
impl<D> Clone for FieldMask<D> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<D> Copy for FieldMask<D> {}

impl<D> PartialEq for FieldMask<D> {
    fn eq(&self, other: &Self) -> bool {
        self.set == other.set
    }
}

impl<D> Eq for FieldMask<D> {}

impl<D> std::hash::Hash for FieldMask<D> {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.set.hash(state);
    }
}

impl<D> std::fmt::Debug for FieldMask<D> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("FieldMask")
            .field(&format_args!("{:#x}", self.set.bits()))
            .finish()
    }
}

impl<D> Default for FieldMask<D> {
    fn default() -> Self {
        Self::NONE
    }
}

impl<D> std::ops::BitOr for FieldMask<D> {
    type Output = Self;
    fn bitor(self, rhs: Self) -> Self {
        self.union(rhs)
    }
}

impl<D> std::ops::BitOrAssign for FieldMask<D> {
    fn bitor_assign(&mut self, rhs: Self) {
        *self = self.union(rhs);
    }
}
