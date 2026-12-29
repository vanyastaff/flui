//! A value whose fields are bits of its source (ADR-0549 §2): [`Observable`], which says which
//! fields changed, and [`FieldOf`], one field named by type, through which the only reads of a
//! field that record it go.

use std::any::Any;
use std::cell::Cell;
use std::fmt;

use super::fields::{FieldMask, FieldSet};

/// A value that says which of its fields differ from an older one.
///
/// `#[derive(Observable)]` (`flui-macros`, re-exported by `flui-view`) writes it, with one
/// `FIELD_<NAME>` constant of type `&'static FieldOf<Self, T>` per field.
pub trait Observable: Sized + 'static {
    /// The fields whose values differ between `self` and `old`.
    fn changed_fields(&self, old: &Self) -> FieldMask<Self>;
}

/// How a `T` is reached in a source's value with the value's type erased: the fields a read
/// through it names, the accessor, and the type the accessor expects of the value, which a read
/// whose accessor finds nothing names in [`SignalError::TypeMismatch`](super::SignalError).
pub(super) struct Projection<T: 'static> {
    pub(super) fields: FieldSet,
    pub(super) get: fn(&dyn Any) -> Option<&T>,
    pub(super) expected: fn() -> &'static str,
}

impl<T: 'static> Projection<T> {
    /// The projection of a whole value of type `T`, which names every field.
    pub(super) const WHOLE: Self = Self {
        fields: FieldSet::ALL,
        get: whole::<T>,
        expected: std::any::type_name::<T>,
    };
}

fn whole<T: 'static>(value: &dyn Any) -> Option<&T> {
    value.downcast_ref::<T>()
}

/// A projection that names every field of a whole `T`: a `'static` constant for every `T`.
pub(super) struct Whole<T>(std::marker::PhantomData<fn() -> T>);

impl<T: 'static> Whole<T> {
    pub(super) const PROJECTION: &'static Projection<T> = &Projection::WHOLE;
}

/// One field of `M`: its bit and how to reach it. Made by `#[derive(Observable)]`, whose
/// `FIELD_<NAME>` constants are the only values of this type an application names.
pub struct FieldOf<M: 'static, T: 'static> {
    get: fn(&M) -> &T,
    get_mut: fn(&mut M) -> &mut T,
    projection: Projection<T>,
}

impl<M: 'static, T: 'static> FieldOf<M, T> {
    /// For the derive: the field's index in declaration order, its two accessors, and the erased
    /// one, `|any| any.downcast_ref::<M>().map(|model| &model.field)`.
    ///
    /// # Panics
    ///
    /// At compile time, in the derive's `const`, for an index of 64 or more: a field set
    /// carries 64 fields.
    #[doc(hidden)]
    #[must_use]
    pub const fn new(
        index: u32,
        get: fn(&M) -> &T,
        get_mut: fn(&mut M) -> &mut T,
        erased: fn(&dyn Any) -> Option<&T>,
    ) -> Self {
        Self {
            get,
            get_mut,
            projection: Projection {
                fields: FieldMask::<M>::bit(index).set(),
                get: erased,
                expected: std::any::type_name::<M>,
            },
        }
    }

    /// The field's bit, as a mask of `M`.
    #[must_use]
    pub const fn mask(&self) -> FieldMask<M> {
        FieldMask::from_set(self.projection.fields)
    }

    /// The field of `value`. For the graph's crate, which hands it to a read that recorded the
    /// field; a plain `&M` read through it records nothing.
    #[doc(hidden)]
    #[must_use]
    pub fn of<'a>(&self, value: &'a M) -> &'a T {
        (self.get)(value)
    }

    /// The field of `value`, mutably. For the graph's crate, whose `Tracked` marks the field it
    /// lends.
    #[doc(hidden)]
    #[must_use]
    pub fn of_mut<'a>(&self, value: &'a mut M) -> &'a mut T {
        (self.get_mut)(value)
    }

    /// How the field is reached through its source's erased value.
    pub(super) fn projection(&'static self) -> &'static Projection<T> {
        &self.projection
    }
}

impl<M: 'static, T: 'static> fmt::Debug for FieldOf<M, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FieldOf")
            .field("model", &std::any::type_name::<M>())
            .field("bit", &format_args!("{:#x}", self.projection.fields.bits()))
            .finish_non_exhaustive()
    }
}

/// A value whose fields are reached through [`FieldOf`] alone: it notes each one asked for, and
/// the read that lent it records those.
pub struct Fields<'a, M> {
    value: &'a M,
    asked: Cell<FieldSet>,
}

impl<'a, M: 'static> Fields<'a, M> {
    /// Lends `value` to a read. For the graph's crate, which records [`Self::asked`] when the
    /// read's closure returns or unwinds.
    #[doc(hidden)]
    #[must_use]
    pub const fn new(value: &'a M) -> Self {
        Self {
            value,
            asked: Cell::new(FieldSet::NONE),
        }
    }

    /// The field `field` names; the read depends on it.
    #[must_use]
    pub fn get<T: 'static>(&self, field: &FieldOf<M, T>) -> &'a T {
        self.asked.set(self.asked.get() | field.projection.fields);
        (field.get)(self.value)
    }

    /// The fields asked for so far.
    #[doc(hidden)]
    #[must_use]
    pub fn asked(&self) -> FieldSet {
        self.asked.get()
    }
}

impl<M> fmt::Debug for Fields<'_, M> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Fields")
            .field("asked", &format_args!("{:#x}", self.asked.get().bits()))
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Form {
        name: String,
        agree: bool,
    }

    const NAME: &FieldOf<Form, String> = &FieldOf::new(
        0,
        |form| &form.name,
        |form| &mut form.name,
        |any| any.downcast_ref::<Form>().map(|form| &form.name),
    );
    const AGREE: &FieldOf<Form, bool> = &FieldOf::new(
        1,
        |form| &form.agree,
        |form| &mut form.agree,
        |any| any.downcast_ref::<Form>().map(|form| &form.agree),
    );

    #[test]
    fn fields_note_each_field_asked_for() {
        let form = Form {
            name: "a".to_owned(),
            agree: false,
        };
        let fields = Fields::new(&form);
        assert!(fields.asked().is_empty());
        assert_eq!(fields.get(NAME), "a");
        assert_eq!(fields.asked(), NAME.mask().set());
        assert!(!*fields.get(AGREE));
        assert_eq!(fields.asked(), NAME.mask().union(AGREE.mask()).set());
    }

    #[test]
    fn a_projection_reaches_its_field_through_the_erased_value() {
        let mut form = Form {
            name: "a".to_owned(),
            agree: false,
        };
        let projection = NAME.projection();
        assert_eq!(
            (projection.get)(&form as &dyn Any).map(String::as_str),
            Some("a")
        );
        assert_eq!(
            (projection.get)(&3_u8 as &dyn Any),
            None,
            "another type is no field"
        );
        assert_eq!(
            (projection.expected)(),
            std::any::type_name::<Form>(),
            "a mismatch names the model"
        );
        *AGREE.of_mut(&mut form) = true;
        assert!(form.agree);
        let whole = Whole::<Form>::PROJECTION;
        assert_eq!(whole.fields, FieldSet::ALL);
        assert!((whole.get)(&form as &dyn Any).is_some());
    }
}
