//! Values an element of any kind publishes to its subtree (ADR-0322 §5).
//!
//! An [`InheritedView`](crate::InheritedView) is an element whose only job is
//! to publish itself. A view or a state that already has an element publishes
//! from it instead: its `provide` hook writes each value into a [`ProvidedSlot`]
//! sink, the element registers the values' types in its node's inherited
//! scope, and a descendant's `ctx.depend_on::<T, _>(..)` resolves the nearest
//! provider of `T` whichever kind of element it is.
//!
//! The element is a source of the reactive graph's ledger from the first
//! `provide` that stages a value on (ADR-0549 §3), and who looked it up is that
//! source's edges. Each published type owns one bit of the reader's
//! [`FieldSet`], so a value that changes wakes only the elements that read
//! that value.

use std::any::{Any, TypeId};

use flui_foundation::ElementId;
use flui_foundation::panic::FirstPanic;
use smallvec::SmallVec;

use crate::view::FieldSet;

/// A value an element publishes to its subtree.
///
/// Descendants read it with `ctx.depend_on::<T, _>(..)` and rebuild when a
/// later value answers `true` here.
#[diagnostic::on_unimplemented(
    message = "`{Self}` cannot be published to a subtree",
    label = "a published value says when its dependents rebuild",
    note = "implement `ProvidedValue`: `fn update_should_notify(&self, old: &Self) -> bool`"
)]
pub trait ProvidedValue: 'static {
    /// Whether the elements that read `old` must rebuild now that the value
    /// is `self`.
    fn update_should_notify(&self, old: &Self) -> bool;
}

/// The object-safe face of one published value's slot: an `Option<T>`, so a
/// replaced value drops while its allocation waits, empty, for the next value
/// of its type.
trait ErasedValue: Any {
    /// The type of the value, `T`.
    fn value_type(&self) -> TypeId;

    /// `old` is the published slot of the same type. Both hold their values.
    fn should_notify(&self, old: &dyn ErasedValue) -> bool;

    /// The value a published or staged slot holds.
    fn get(&self) -> &dyn Any;

    /// Drop the value and keep the allocation.
    fn clear(&mut self);
}

impl<T: ProvidedValue> ErasedValue for Option<T> {
    fn value_type(&self) -> TypeId {
        TypeId::of::<T>()
    }

    fn should_notify(&self, old: &dyn ErasedValue) -> bool {
        let new = self.as_ref().expect("BUG: a staged slot holds its value");
        // A slot is replaced only by a value of its own type: the caller pairs
        // values by `TypeId`.
        old.get()
            .downcast_ref::<T>()
            .is_none_or(|old| new.update_should_notify(old))
    }

    fn get(&self) -> &dyn Any {
        self.as_ref()
            .expect("BUG: a published slot holds its value")
    }

    fn clear(&mut self) {
        *self = None;
    }
}

/// One value's slot. Its type is asked of the value rather than kept beside
/// it: a publishing element holds two lists of slots (its values and its
/// spares), and a `TypeId` is as wide as the box.
struct Slot(Box<dyn ErasedValue>);

impl Slot {
    fn value_type(&self) -> TypeId {
        self.0.value_type()
    }

    /// The slot as the `Option<T>` its type names.
    fn typed_mut<T: ProvidedValue>(&mut self) -> &mut Option<T> {
        let value: &mut dyn Any = &mut *self.0;
        value
            .downcast_mut::<Option<T>>()
            .expect("BUG: a slot holds a value of the type it names")
    }
}

/// The emptied slots of the values an element's last commit replaced, which
/// its next `provide` fills before it allocates. Two cover the elements that
/// publish one type or two; a slot past them drops.
type Spares = [Option<Slot>; 2];

/// Where a `provide` hook writes the values its element publishes.
///
/// Publishing two values of one type keeps the last.
pub struct ProvidedSlot<'a> {
    staged: &'a mut SmallVec<[Slot; 2]>,
    /// The emptied slots of the values the element's last commit replaced: a
    /// value of a type found here takes its allocation.
    spares: &'a mut Spares,
}

impl std::fmt::Debug for ProvidedSlot<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProvidedSlot")
            .field("values", &self.staged.len())
            .finish_non_exhaustive()
    }
}

impl ProvidedSlot<'_> {
    /// Publish `value` to the subtree under this element.
    pub fn value<T: ProvidedValue>(&mut self, value: T) {
        let type_id = TypeId::of::<T>();
        if let Some(slot) = self
            .staged
            .iter_mut()
            .find(|slot| slot.value_type() == type_id)
        {
            *slot.typed_mut::<T>() = Some(value);
            return;
        }
        let mut slot = self
            .spares
            .iter_mut()
            .find(|spare| {
                spare
                    .as_ref()
                    .is_some_and(|spare| spare.value_type() == type_id)
            })
            .and_then(Option::take)
            .unwrap_or_else(|| Slot(Box::new(None::<T>)));
        *slot.typed_mut::<T>() = Some(value);
        self.staged.push(slot);
    }
}

/// What a run of `provide` changed, for the element that ran it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ProvideOutcome {
    /// The fields of the values whose dependents must rebuild.
    changed: FieldSet,
    /// A type appeared or went: the subtree's scope is stale.
    set_changed: bool,
}

/// The values one element publishes.
///
/// A behavior holds it behind an `Option<Box<_>>`, so an element that
/// publishes nothing pays one null pointer.
#[derive(Default)]
pub(crate) struct ProvidedValues {
    slots: SmallVec<[Slot; 2]>,
    /// The bit each type owns in a dependent's field set. A type keeps its bit
    /// for the element's life, so a lifecycle read recorded before the type
    /// went and came back still names it.
    bits: SmallVec<[TypeId; 2]>,
    /// The emptied slots of the values the last commit replaced, which the
    /// next `provide` fills before it allocates (see [`ProvidedSlot`]).
    spares: Spares,
    /// The element's source in the reactive graph, minted by the first
    /// `provide` that staged a value and released with the element.
    source: Option<crate::reactive::SignalSlot>,
}

impl std::fmt::Debug for ProvidedValues {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProvidedValues")
            .field("values", &self.slots.len())
            .finish_non_exhaustive()
    }
}

impl ProvidedValues {
    /// The field a dependent of `type_id` records.
    ///
    /// The first 64 types an element ever publishes own a bit each; later
    /// ones share the whole set, so their dependents rebuild on any change.
    #[expect(
        clippy::disallowed_methods,
        reason = "ADR-0549: the bit of a published type, which no typed mask names"
    )]
    fn field_of(&mut self, type_id: TypeId) -> FieldSet {
        let index = self
            .bits
            .iter()
            .position(|known| *known == type_id)
            .unwrap_or_else(|| {
                self.bits.push(type_id);
                self.bits.len() - 1
            });
        u32::try_from(index)
            .ok()
            .and_then(|index| 1u64.checked_shl(index))
            .map_or(FieldSet::ALL, FieldSet::from_bits)
    }

    #[expect(
        clippy::disallowed_methods,
        reason = "ADR-0549: the bit of a published type, which no typed mask names"
    )]
    fn known_field_of(&self, type_id: TypeId) -> FieldSet {
        self.bits
            .iter()
            .position(|known| *known == type_id)
            .and_then(|index| u32::try_from(index).ok())
            .and_then(|index| 1u64.checked_shl(index))
            .map_or(FieldSet::ALL, FieldSet::from_bits)
    }

    /// Compare `staged` with the published values, then publish it.
    ///
    /// Every `update_should_notify` runs before anything is replaced: a panic
    /// in one leaves the published values as they were. Returns the slots it
    /// replaced, whose values the caller drops before it keeps the slots.
    fn commit(&mut self, staged: SmallVec<[Slot; 2]>) -> (ProvideOutcome, SmallVec<[Slot; 2]>) {
        for slot in &staged {
            // Mint the bit of a type seen for the first time.
            let _: FieldSet = self.field_of(slot.value_type());
        }
        let mut changed = FieldSet::NONE;
        let mut set_changed = staged.len() != self.slots.len();
        for slot in &staged {
            match self
                .slots
                .iter()
                .find(|old| old.value_type() == slot.value_type())
            {
                Some(old) => {
                    if slot.0.should_notify(&*old.0) {
                        changed |= self.known_field_of(slot.value_type());
                    }
                }
                None => set_changed = true,
            }
        }
        // The readers of a type that went are not in `changed`: a changed set
        // marks the scope stale, and its refresh wakes every reader below
        // (`BuildOwner::refresh_provided_scope`).
        // The replaced values go back to the caller: their `Drop` is user
        // code and runs after what this commit owes is on record.
        let replaced = std::mem::replace(&mut self.slots, staged);
        (
            ProvideOutcome {
                changed,
                set_changed,
            },
            replaced,
        )
    }
}

impl crate::element::InheritedElementAccess for ProvidedValues {
    fn provided_types(&self, visit: &mut dyn FnMut(TypeId)) {
        for slot in &self.slots {
            visit(slot.value_type());
        }
    }

    fn provided(&self, type_id: TypeId) -> Option<crate::element::ProvidedRef<'_>> {
        let slot = self
            .slots
            .iter()
            .find(|slot| slot.value_type() == type_id)?;
        Some(crate::element::ProvidedRef {
            value: slot.0.get(),
            field: Some(self.known_field_of(type_id)),
            source: self.source,
        })
    }
}

/// What a behavior keeps for the values its element publishes.
///
/// An element that publishes nothing pays one null pointer and a flag.
#[derive(Debug, Default)]
pub(crate) struct Publication {
    values: Option<Box<ProvidedValues>>,
    /// The set of published types changed since the tree last read it: the
    /// node's inherited scope, and its subtree's, are stale.
    scope_stale: bool,
}

impl Publication {
    /// Run a `provide` hook and publish what it wrote.
    ///
    /// The hook writes into a staging list, so a panic in it, or in an
    /// `update_should_notify` it leads to, leaves the published values as they
    /// were. The first run that stages a value mints the element's source,
    /// inside the armed build (ADR-0549 §3); the fields of the values that
    /// changed are marked on it after the commit, and the drain's fan-out wakes
    /// their readers.
    pub(crate) fn publish(
        &mut self,
        provider: Option<ElementId>,
        owner: &mut crate::ElementOwner<'_>,
        provide: impl FnOnce(&mut ProvidedSlot<'_>),
    ) {
        let mut staged: SmallVec<[Slot; 2]> = SmallVec::new();
        let mut spares = self
            .values
            .as_mut()
            .map_or_else(Spares::default, |values| std::mem::take(&mut values.spares));
        provide(&mut ProvidedSlot {
            staged: &mut staged,
            spares: &mut spares,
        });
        let values = match &mut self.values {
            Some(values) => values,
            None if staged.is_empty() => return,
            None => {
                let values = self.values.insert(Box::default());
                values.source =
                    provider.and_then(|element| owner.reactive.publishing_source(element));
                values
            }
        };
        let (outcome, mut replaced) = values.commit(staged);
        self.scope_stale |= outcome.set_changed;
        if let Some(source) = values.source {
            owner.mark_published(source, outcome.changed);
        }
        // A value's `Drop` that panics unwinds from here with the new values
        // published, the scope marked and the source marked; the replaced
        // slots not yet emptied drop their values with it.
        for slot in &mut replaced {
            slot.0.clear();
        }
        let mut emptied = replaced.into_iter();
        values.spares = std::array::from_fn(|_| emptied.next());
    }

    /// Whether the published types changed since the last call.
    pub(crate) fn take_scope_stale(&mut self) -> bool {
        std::mem::take(&mut self.scope_stale)
    }

    pub(crate) fn access(&self) -> Option<&dyn crate::element::InheritedElementAccess> {
        self.values
            .as_deref()
            .map(|values| values as &dyn crate::element::InheritedElementAccess)
    }

    /// Drops the values, each on its own: one whose destructor panics leaves the rest to drop
    /// outside its unwind.
    pub(crate) fn retire(&mut self, failure: &mut FirstPanic) {
        if let Some(values) = std::mem::take(self).values {
            for slot in values.slots {
                failure.retire(slot);
            }
        }
    }
}
