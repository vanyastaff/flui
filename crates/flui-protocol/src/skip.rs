//! What serde leaves out of a reply: a field at its default costs the reader nothing.

/// Whether `value` is its type's default, for `skip_serializing_if`.
pub(crate) fn is_default<T: Default + PartialEq>(value: &T) -> bool {
    *value == T::default()
}

/// Whether `count` is one: what a reader takes an absent count for.
pub(crate) fn is_one<T: PartialEq + From<u8>>(count: &T) -> bool {
    *count == T::from(1)
}
