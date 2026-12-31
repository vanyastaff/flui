//! The write side of a model (ADR-0549 §2): a write of a field marks that field's bit, and a
//! write of the whole value marks the fields it changed or every field.
//!
//! A write runs inside the graph's write loan, as a signal's does: the type is checked before
//! anything changes, the source is marked once the closure returned or unwound, and a value a
//! write replaces is destroyed after the mark, outside the loan.

use std::cell::Cell;
use std::ops::Deref;

use flui_foundation::CreationSite;

use super::writer::sealed::Token;
use super::{FirstPanic, Reactive, WriteTarget, raise};
use crate::view::{FieldMask, FieldOf, FieldSet, Observable};
use crate::{Field, Model, SignalError};

/// The bit of `field`, as the untyped set a mark carries.
fn bit_of<M: 'static, T: 'static>(field: &FieldOf<M, T>) -> FieldSet {
    erase(field.mask())
}

fn erase<M>(mask: FieldMask<M>) -> FieldSet {
    #[expect(
        clippy::disallowed_methods,
        reason = "ADR-0549 §2: a write marks the fields of the model its handle names"
    )]
    mask.erase()
}

mod sealed {
    /// Only the model handles of this graph take the model write extensions.
    pub trait Sealed {}
}

impl<M: Observable> sealed::Sealed for Model<M> {}
impl<M: Observable, T: 'static> sealed::Sealed for Field<M, T> {}

/// A model under a write: it reads as `M`, and lends a field mutably only through that field's
/// [`FieldOf`], which marks the field. There is no `DerefMut`, so no field changes unmarked.
pub struct Tracked<'a, M> {
    value: &'a mut M,
    marks: &'a Cell<FieldSet>,
}

impl<M: 'static> Tracked<'_, M> {
    /// The field `field` names, mutably; the field is marked whether it changes or not.
    pub fn get_mut<T: 'static>(&mut self, field: &FieldOf<M, T>) -> &mut T {
        self.marks.set(self.marks.get().union(bit_of(field)));
        field.of_mut(self.value)
    }

    /// Replaces the field `field` names with `value` and marks it.
    pub fn set<T: 'static>(&mut self, field: &FieldOf<M, T>, value: T) {
        *self.get_mut(field) = value;
    }
}

impl<M> Deref for Tracked<'_, M> {
    type Target = M;

    fn deref(&self) -> &M {
        self.value
    }
}

impl<M: std::fmt::Debug> std::fmt::Debug for Tracked<'_, M> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Tracked")
            .field("value", &self.value)
            .field("marked", &format_args!("{:#x}", self.marks.get().bits()))
            .finish()
    }
}

/// The write side of a [`Field`]: `set`, `update` and `set_if_changed` against the graph that
/// minted its model, through a [`WriteTarget`] (ADR-0086). Each marks the field alone.
///
/// Sealed: the field handles of this graph are the only implementors. It is in
/// [`crate::prelude`]; without the prelude, import `flui_view::FieldWriteExt`.
pub trait FieldWriteExt<T: 'static>: Copy + sealed::Sealed {
    /// Replace the field's value and mark the field, equal or not. The replaced value is
    /// destroyed after the mark, outside the write.
    ///
    /// # Errors
    ///
    /// [`SignalError::WrittenDuringBuild`] from inside a `build`, plus the handle errors of
    /// [`Field::try_with`].
    #[track_caller]
    fn set<W: WriteTarget + ?Sized>(self, w: &W, value: T) -> Result<(), SignalError>;

    /// Mutate the field in place and mark it. If `f` panics after changing it, the change
    /// stays, the field is marked, and the panic resumes.
    ///
    /// # Errors
    ///
    /// As [`FieldWriteExt::set`].
    #[track_caller]
    fn update<W: WriteTarget + ?Sized, R>(
        self,
        w: &W,
        f: impl FnMut(&mut T) -> R,
    ) -> Result<R, SignalError>;

    /// Replace the field's value only if it differs; an equal write marks nothing. Returns
    /// whether a write happened.
    ///
    /// # Errors
    ///
    /// As [`FieldWriteExt::set`].
    #[track_caller]
    fn set_if_changed<W: WriteTarget + ?Sized>(self, w: &W, value: T) -> Result<bool, SignalError>
    where
        T: PartialEq;
}

impl<M: Observable, T: 'static> FieldWriteExt<T> for Field<M, T> {
    fn set<W: WriteTarget + ?Sized>(self, w: &W, value: T) -> Result<(), SignalError> {
        let graph = w.graph(Token::new());
        let field = self.field();
        let marks = Cell::new(bit_of(field));
        let mut pending = Some(value);
        // The proposed value travels inside the updater, so a failure before the write is
        // destroyed with the updater, under the write's containment.
        let retired = graph.write_marking(
            self.slot(),
            CreationSite::here(),
            &marks,
            move |model: &mut M| {
                pending
                    .take()
                    .map(|value| std::mem::replace(field.of_mut(model), value))
            },
        )?;
        drop(retired);
        Ok(())
    }

    fn update<W: WriteTarget + ?Sized, R>(
        self,
        w: &W,
        mut f: impl FnMut(&mut T) -> R,
    ) -> Result<R, SignalError> {
        let graph = w.graph(Token::new());
        let field = self.field();
        graph.write_marking(
            self.slot(),
            CreationSite::here(),
            &Cell::new(bit_of(field)),
            move |model: &mut M| f(field.of_mut(model)),
        )
    }

    fn set_if_changed<W: WriteTarget + ?Sized>(self, w: &W, value: T) -> Result<bool, SignalError>
    where
        T: PartialEq,
    {
        let graph = w.graph(Token::new());
        let field = self.field();
        let mut pending = Some(value);
        // A comparison's panic leaves no loan held, and the proposed value is destroyed after
        // the panic is caught.
        let mut first = FirstPanic::new();
        let Some(compared) = first.contain(|| {
            graph.refuse_if_building(self.slot())?;
            graph.read(self.slot(), |model: &M| {
                field.of(model)
                    == pending
                        .as_ref()
                        .expect("BUG: comparison does not consume the proposed value")
            })
        }) else {
            crate::drop_contained(pending.take());
            raise(first);
        };
        if compared? {
            return Ok(false);
        }
        self.set(
            w,
            pending
                .take()
                .expect("BUG: a field replacement is consumed only once"),
        )
        .map(|()| true)
    }
}

/// The write side of a [`Model`]: a whole value replaced, compared, or changed field by field
/// through [`Tracked`], against the graph that minted it, through a [`WriteTarget`].
///
/// Sealed: the model handles of this graph are the only implementors. It is in
/// [`crate::prelude`]; without the prelude, import `flui_view::ModelWriteExt`.
pub trait ModelWriteExt<M: Observable>: Copy + sealed::Sealed {
    /// Replace the value and mark every field.
    ///
    /// # Errors
    ///
    /// [`SignalError::WrittenDuringBuild`] from inside a `build`, plus the handle errors of
    /// [`Model::try_with`].
    #[track_caller]
    fn set<W: WriteTarget + ?Sized>(self, w: &W, value: M) -> Result<(), SignalError>;

    /// Replace the value and mark the fields `value.changed_fields(old)` names, which it
    /// returns. A value with no changed field is not stored and marks nothing.
    ///
    /// # Errors
    ///
    /// As [`ModelWriteExt::set`].
    #[track_caller]
    fn set_if_changed<W: WriteTarget + ?Sized>(
        self,
        w: &W,
        value: M,
    ) -> Result<FieldMask<M>, SignalError>;

    /// Change the value through `f` and mark the fields it borrowed mutably, as one mark. If
    /// `f` panics, the fields it borrowed before the panic are marked and the panic resumes.
    ///
    /// # Errors
    ///
    /// As [`ModelWriteExt::set`].
    #[track_caller]
    fn update<W: WriteTarget + ?Sized, R>(
        self,
        w: &W,
        f: impl FnMut(&mut Tracked<'_, M>) -> R,
    ) -> Result<R, SignalError>;
}

impl<M: Observable> ModelWriteExt<M> for Model<M> {
    fn set<W: WriteTarget + ?Sized>(self, w: &W, value: M) -> Result<(), SignalError> {
        let graph = w.graph(Token::new());
        let mut pending = Some(value);
        let retired = graph.write_marking(
            self.slot(),
            CreationSite::here(),
            &Cell::new(FieldSet::ALL),
            move |model: &mut M| pending.take().map(|value| std::mem::replace(model, value)),
        )?;
        drop(retired);
        Ok(())
    }

    fn set_if_changed<W: WriteTarget + ?Sized>(
        self,
        w: &W,
        value: M,
    ) -> Result<FieldMask<M>, SignalError> {
        let graph = w.graph(Token::new());
        let marks = Cell::new(FieldSet::NONE);
        let marking = &marks;
        let mut pending = Some(value);
        let (changed, retired) = graph.write_marking(
            self.slot(),
            CreationSite::here(),
            &marks,
            move |model: &mut M| {
                let Some(value) = pending.take() else {
                    return (FieldMask::NONE, None);
                };
                let changed = value.changed_fields(model);
                if changed.is_empty() {
                    // Not stored: destroyed after the write, as a replaced value is.
                    return (changed, Some(value));
                }
                marking.set(erase(changed));
                (changed, Some(std::mem::replace(model, value)))
            },
        )?;
        drop(retired);
        Ok(changed)
    }

    fn update<W: WriteTarget + ?Sized, R>(
        self,
        w: &W,
        mut f: impl FnMut(&mut Tracked<'_, M>) -> R,
    ) -> Result<R, SignalError> {
        let graph = w.graph(Token::new());
        let marks = Cell::new(FieldSet::NONE);
        let marking = &marks;
        graph.write_marking(
            self.slot(),
            CreationSite::here(),
            &marks,
            move |model: &mut M| {
                f(&mut Tracked {
                    value: model,
                    marks: marking,
                })
            },
        )
    }
}

impl Reactive {
    /// Create a model that lives as long as the graph: one source whose fields are its bits
    /// (ADR-0549 §2). Widget-level state belongs to its element: use
    /// [`Reactive::model_owned_by`], or `ctx.model(..)` from `create_state`.
    ///
    /// # Errors
    ///
    /// As [`Reactive::try_signal`].
    pub fn try_model<M: Observable>(&self, value: M) -> Result<Model<M>, SignalError> {
        self.alloc(value, None)
            .map(Model::from_slot)
            .map_err(|refused| self.refuse(refused))
    }

    /// [`Reactive::try_model`], panicking on refusal.
    ///
    /// # Panics
    ///
    /// As [`Reactive::signal`].
    #[must_use]
    pub fn model<M: Observable>(&self, value: M) -> Model<M> {
        match self.try_model(value) {
            Ok(model) => model,
            Err(error) => {
                panic!("Reactive::model: {error} (use try_model for a fallible creation)")
            }
        }
    }

    /// Create a model released when `owner` unmounts, as
    /// [`Reactive::try_signal_owned_by`] does a signal.
    ///
    /// # Errors
    ///
    /// As [`Reactive::try_signal_owned_by`].
    pub fn try_model_owned_by<M: Observable>(
        &self,
        owner: flui_foundation::ElementId,
        value: M,
    ) -> Result<Model<M>, SignalError> {
        self.alloc(value, Some(owner))
            .map(Model::from_slot)
            .map_err(|refused| self.refuse(refused))
    }

    /// [`Reactive::try_model_owned_by`], panicking on refusal.
    ///
    /// # Panics
    ///
    /// As [`Reactive::signal_owned_by`].
    #[must_use]
    pub fn model_owned_by<M: Observable>(
        &self,
        owner: flui_foundation::ElementId,
        value: M,
    ) -> Model<M> {
        match self.try_model_owned_by(owner, value) {
            Ok(model) => model,
            Err(error) => panic!(
                "Reactive::model_owned_by: {error} (use try_model_owned_by for a fallible creation)"
            ),
        }
    }
}
