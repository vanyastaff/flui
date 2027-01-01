//! The read side of a model, a source whose fields are its bits (ADR-0549 §2): [`Model`], one
//! [`Field`] of it, and [`ReadSignal`], something to read a `T` from that cannot be written.
//!
//! A model is created and written through the graph's crate (`flui-view`); here it is only
//! read. A read of a field records that field's bit, and `Model::read` records the fields its
//! closure asked for through [`Fields::get`], after the closure returned or unwound.

use std::cell::Cell;
use std::fmt;
use std::marker::PhantomData;

use super::observable::{FieldOf, Fields, Observable, Projection, Whole};
use super::{FieldSet, Lens, ReadGraph, ReadScope, Signal, SignalError, SignalSlot, read_typed};

/// A `Copy` handle to a model in a reactive graph: one source whose fields are its bits.
///
/// `!Send + !Sync`, as a [`Signal`] is; [`Model::detach`] gives the form that crosses a thread.
pub struct Model<M: Observable> {
    slot: SignalSlot,
    _m: PhantomData<fn() -> M>,
    _local: PhantomData<*const ()>,
}

const _: () = assert!(size_of::<Model<Unit>>() == 12);

impl<M: Observable> Clone for Model<M> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<M: Observable> Copy for Model<M> {}

impl<M: Observable> PartialEq for Model<M> {
    fn eq(&self, other: &Self) -> bool {
        self.slot == other.slot
    }
}
impl<M: Observable> Eq for Model<M> {}

impl<M: Observable> fmt::Debug for Model<M> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Model").field("slot", &self.slot).finish()
    }
}

/// Copies the fields a read's closure asked for out of its [`Fields`] when the closure returns
/// or unwinds, so a read that panicked is recorded with what it read so far.
struct NoteAsked<'a, 'v, M: 'static> {
    fields: &'a Fields<'v, M>,
    into: &'a Cell<FieldSet>,
}

impl<M: 'static> Drop for NoteAsked<'_, '_, M> {
    fn drop(&mut self) {
        self.into.set(self.fields.asked());
    }
}

impl<M: Observable> Model<M> {
    /// A typed handle over `slot`, for the graph that minted it with a value of type `M`.
    #[doc(hidden)]
    #[must_use]
    pub const fn from_slot(slot: SignalSlot) -> Self {
        Self {
            slot,
            _m: PhantomData,
            _local: PhantomData,
        }
    }

    /// The arena slot behind this handle.
    #[must_use]
    pub const fn slot(self) -> SignalSlot {
        self.slot
    }

    /// One field of the model.
    #[must_use]
    pub const fn field<T: 'static>(self, field: &'static FieldOf<M, T>) -> Field<M, T> {
        Field { model: self, field }
    }

    /// The `Send + Sync` form of this handle, as [`Signal::detach`] gives a `SignalSender`.
    #[must_use]
    pub const fn detach(self) -> ModelSender<M> {
        ModelSender {
            slot: self.slot,
            _m: PhantomData,
        }
    }

    /// Reads the fields `f` asks for through [`Fields::get`]; during `build` the building element
    /// depends on those, recorded when `f` returns or unwinds. A closure that asks for no field
    /// records nothing.
    ///
    /// # Errors
    ///
    /// As [`Signal::try_with`].
    pub fn try_read<S: ReadScope + ?Sized, R>(
        self,
        ctx: &S,
        mut f: impl FnMut(&Fields<'_, M>) -> R,
    ) -> Result<R, SignalError> {
        let scope = ctx.scope();
        let asked = Cell::new(FieldSet::NONE);
        let lens = Lens::erased(Whole::<M>::PROJECTION, &asked);
        read_typed(lens, scope.graph, scope.sink, self.slot, |model: &M| {
            let fields = Fields::new(model);
            let _note = NoteAsked {
                fields: &fields,
                into: &asked,
            };
            f(&fields)
        })
    }

    /// [`Model::try_read`].
    ///
    /// # Panics
    ///
    /// As [`Signal::with`].
    pub fn read<S: ReadScope + ?Sized, R>(self, ctx: &S, f: impl FnMut(&Fields<'_, M>) -> R) -> R {
        match self.try_read(ctx, f) {
            Ok(result) => result,
            Err(error) => panic!("Model::read: {error} (use try_read for a fallible read)"),
        }
    }

    /// Reads the whole value; during `build` the building element depends on every field.
    ///
    /// # Errors
    ///
    /// As [`Signal::try_with`].
    pub fn try_with<S: ReadScope + ?Sized, R>(
        self,
        ctx: &S,
        f: impl FnMut(&M) -> R,
    ) -> Result<R, SignalError> {
        let scope = ctx.scope();
        let fields = Cell::new(FieldSet::ALL);
        read_typed(
            Lens::erased(Whole::<M>::PROJECTION, &fields),
            scope.graph,
            scope.sink,
            self.slot,
            f,
        )
    }

    /// [`Model::try_with`].
    ///
    /// # Panics
    ///
    /// As [`Signal::with`].
    pub fn with<S: ReadScope + ?Sized, R>(self, ctx: &S, f: impl FnMut(&M) -> R) -> R {
        match self.try_with(ctx, f) {
            Ok(result) => result,
            Err(error) => panic!("Model::with: {error} (use try_with for a fallible read)"),
        }
    }

    /// Reads the whole value without subscribing anyone.
    ///
    /// # Errors
    ///
    /// As [`Signal::try_with`].
    pub fn peek<R>(self, graph: &dyn ReadGraph, f: impl FnMut(&M) -> R) -> Result<R, SignalError> {
        let fields = Cell::new(FieldSet::ALL);
        read_typed(
            Lens::erased(Whole::<M>::PROJECTION, &fields),
            graph,
            None,
            self.slot,
            f,
        )
    }
}

/// The `Send + Sync` form of a [`Model`]: the slot, and nothing to read or write with.
pub struct ModelSender<M: Observable> {
    slot: SignalSlot,
    _m: PhantomData<fn() -> M>,
}

const _: () = assert!(size_of::<ModelSender<Unit>>() == 12);

impl<M: Observable> Clone for ModelSender<M> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<M: Observable> Copy for ModelSender<M> {}

impl<M: Observable> fmt::Debug for ModelSender<M> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ModelSender")
            .field("slot", &self.slot)
            .finish()
    }
}

impl<M: Observable> ModelSender<M> {
    /// Re-attach on the owner thread.
    #[must_use]
    pub const fn attach(self) -> Model<M> {
        Model::from_slot(self.slot)
    }

    /// The arena slot behind this handle, readable on any thread.
    #[must_use]
    pub const fn slot(self) -> SignalSlot {
        self.slot
    }
}

/// One field of one model. `Copy`, `!Send`.
pub struct Field<M: Observable, T: 'static> {
    model: Model<M>,
    field: &'static FieldOf<M, T>,
}

const _: () = assert!(size_of::<Field<Unit, ()>>() <= 24);

impl<M: Observable, T: 'static> Clone for Field<M, T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<M: Observable, T: 'static> Copy for Field<M, T> {}

/// The same field of the same model: by the slot and the field's bit, never by the address of
/// the `FieldOf`, which a `const` of reference type does not keep the same across crates.
impl<M: Observable, T: 'static> PartialEq for Field<M, T> {
    fn eq(&self, other: &Self) -> bool {
        self.model == other.model && self.field.mask() == other.field.mask()
    }
}
impl<M: Observable, T: 'static> Eq for Field<M, T> {}

impl<M: Observable, T: 'static> fmt::Debug for Field<M, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Field")
            .field("slot", &self.model.slot)
            .field("field", self.field)
            .finish()
    }
}

impl<M: Observable, T: 'static> Field<M, T> {
    /// The model the field is of.
    #[must_use]
    pub const fn model(self) -> Model<M> {
        self.model
    }

    /// The field's constant.
    #[must_use]
    pub const fn field(self) -> &'static FieldOf<M, T> {
        self.field
    }

    /// The arena slot of the model.
    #[must_use]
    pub const fn slot(self) -> SignalSlot {
        self.model.slot
    }

    fn lens(self, fields: &Cell<FieldSet>) -> Lens<'_, T> {
        Lens::erased(self.field.projection(), fields)
    }

    /// Borrowed read of the field; during `build` the building element depends on this field.
    ///
    /// # Errors
    ///
    /// As [`Signal::try_with`].
    pub fn try_with<S: ReadScope + ?Sized, R>(
        self,
        ctx: &S,
        f: impl FnMut(&T) -> R,
    ) -> Result<R, SignalError> {
        let scope = ctx.scope();
        let fields = Cell::new(self.field.mask().set());
        read_typed(self.lens(&fields), scope.graph, scope.sink, self.slot(), f)
    }

    /// [`Field::try_with`], cloning the value.
    ///
    /// # Errors
    ///
    /// As [`Signal::try_with`].
    pub fn try_get<S: ReadScope + ?Sized>(self, ctx: &S) -> Result<T, SignalError>
    where
        T: Clone,
    {
        self.try_with(ctx, T::clone)
    }

    /// [`Field::try_with`].
    ///
    /// # Panics
    ///
    /// As [`Signal::with`].
    pub fn with<S: ReadScope + ?Sized, R>(self, ctx: &S, f: impl FnMut(&T) -> R) -> R {
        match self.try_with(ctx, f) {
            Ok(result) => result,
            Err(error) => panic!("Field::with: {error} (use try_with for a fallible read)"),
        }
    }

    /// [`Field::with`], cloning the value.
    ///
    /// # Panics
    ///
    /// As [`Signal::with`].
    #[must_use]
    pub fn get<S: ReadScope + ?Sized>(self, ctx: &S) -> T
    where
        T: Clone,
    {
        self.with(ctx, T::clone)
    }

    /// Reads the field without subscribing anyone.
    ///
    /// # Errors
    ///
    /// As [`Signal::try_with`].
    pub fn peek<R>(self, graph: &dyn ReadGraph, f: impl FnMut(&T) -> R) -> Result<R, SignalError> {
        let fields = Cell::new(self.field.mask().set());
        read_typed(self.lens(&fields), graph, None, self.slot(), f)
    }
}

/// Something to read a `T` from: a signal, or a field of a model. It has no write: a widget
/// input of this type reads its value in `build` and cannot change it.
///
/// `Copy`, `!Send`.
pub struct ReadSignal<T: 'static> {
    slot: SignalSlot,
    projection: &'static Projection<T>,
    _local: PhantomData<*const ()>,
}

const _: () = assert!(size_of::<ReadSignal<()>>() <= 24);

impl<T: 'static> Clone for ReadSignal<T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T: 'static> Copy for ReadSignal<T> {}

/// The same read: by the slot and the fields the projection names, a field's bit or every field
/// for a signal, never by the address of the projection.
impl<T: 'static> PartialEq for ReadSignal<T> {
    fn eq(&self, other: &Self) -> bool {
        self.slot == other.slot && self.projection.fields == other.projection.fields
    }
}
impl<T: 'static> Eq for ReadSignal<T> {}

impl<T: 'static> fmt::Debug for ReadSignal<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ReadSignal")
            .field("slot", &self.slot)
            .field(
                "fields",
                &format_args!("{:#x}", self.projection.fields.bits()),
            )
            .finish()
    }
}

impl<T: 'static> From<Signal<T>> for ReadSignal<T> {
    fn from(signal: Signal<T>) -> Self {
        Self {
            slot: signal.slot(),
            projection: Whole::<T>::PROJECTION,
            _local: PhantomData,
        }
    }
}

impl<M: Observable, T: 'static> From<Field<M, T>> for ReadSignal<T> {
    fn from(field: Field<M, T>) -> Self {
        Self {
            slot: field.slot(),
            projection: field.field.projection(),
            _local: PhantomData,
        }
    }
}

impl<T: 'static> ReadSignal<T> {
    /// The arena slot of the source read.
    #[must_use]
    pub const fn slot(self) -> SignalSlot {
        self.slot
    }

    /// The fields a read names: the field's bit, or every field for a signal. For the
    /// comparison of two handles by what they read.
    #[doc(hidden)]
    #[must_use]
    pub const fn fields(self) -> FieldSet {
        self.projection.fields
    }

    /// Borrowed read; during `build` the building element depends on what the handle names.
    ///
    /// # Errors
    ///
    /// As [`Signal::try_with`].
    pub fn try_with<S: ReadScope + ?Sized, R>(
        self,
        ctx: &S,
        f: impl FnMut(&T) -> R,
    ) -> Result<R, SignalError> {
        let scope = ctx.scope();
        let fields = Cell::new(self.projection.fields);
        read_typed(
            Lens::erased(self.projection, &fields),
            scope.graph,
            scope.sink,
            self.slot,
            f,
        )
    }

    /// [`ReadSignal::try_with`], cloning the value.
    ///
    /// # Errors
    ///
    /// As [`Signal::try_with`].
    pub fn try_get<S: ReadScope + ?Sized>(self, ctx: &S) -> Result<T, SignalError>
    where
        T: Clone,
    {
        self.try_with(ctx, T::clone)
    }

    /// [`ReadSignal::try_with`].
    ///
    /// # Panics
    ///
    /// As [`Signal::with`].
    pub fn with<S: ReadScope + ?Sized, R>(self, ctx: &S, f: impl FnMut(&T) -> R) -> R {
        match self.try_with(ctx, f) {
            Ok(result) => result,
            Err(error) => panic!("ReadSignal::with: {error} (use try_with for a fallible read)"),
        }
    }

    /// [`ReadSignal::with`], cloning the value.
    ///
    /// # Panics
    ///
    /// As [`Signal::with`].
    #[must_use]
    pub fn get<S: ReadScope + ?Sized>(self, ctx: &S) -> T
    where
        T: Clone,
    {
        self.with(ctx, T::clone)
    }

    /// Reads without subscribing anyone: in a callback, a test or a UI runtime command.
    ///
    /// # Errors
    ///
    /// As [`Signal::try_with`].
    pub fn peek<R>(self, graph: &dyn ReadGraph, f: impl FnMut(&T) -> R) -> Result<R, SignalError> {
        let fields = Cell::new(self.projection.fields);
        read_typed(
            Lens::erased(self.projection, &fields),
            graph,
            None,
            self.slot,
            f,
        )
    }
}

/// A model with no field, for the size assertions.
struct Unit;

impl Observable for Unit {
    fn changed_fields(&self, _old: &Self) -> super::FieldMask<Self> {
        super::FieldMask::NONE
    }
}
