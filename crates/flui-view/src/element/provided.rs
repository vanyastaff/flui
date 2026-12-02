//! Values an element of any kind publishes to its subtree (ADR-0322 §5).
//!
//! An [`InheritedView`](crate::InheritedView) is an element whose only job is
//! to publish itself. A view or a state that already has an element publishes
//! from it instead: its `provide` hook writes each value into a [`Provided`]
//! sink, the element registers the values' types in its node's inherited
//! scope, and a descendant's `ctx.depend_on::<T, _>(..)` resolves the nearest
//! provider of `T` whichever kind of element it is.
//!
//! Dependents live in the same [`Dependents`] ledger an inherited element
//! keeps. Each published type owns one bit of the dependent's
//! [`FieldSet`], so a value that changes notifies only
//! the elements that read that value.

use std::any::{Any, TypeId};
use std::hash::BuildHasher as _;

use flui_foundation::ElementId;
use hashbrown::HashTable;
use rustc_hash::FxBuildHasher;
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
pub struct Provided<'a> {
    staged: &'a mut SmallVec<[Slot; 2]>,
    /// The emptied slots of the values the element's last commit replaced: a
    /// value of a type found here takes its allocation.
    spares: &'a mut Spares,
}

impl std::fmt::Debug for Provided<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Provided")
            .field("values", &self.staged.len())
            .finish_non_exhaustive()
    }
}

impl Provided<'_> {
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

/// One dependent of a provider: where it sits and what it read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct DependentEntry {
    /// The dependent's depth in the element tree, for the dirty heap.
    pub depth: usize,
    /// The fields read in the dependent's latest build.
    pub(crate) mask: FieldSet,
    /// The fields read in a lifecycle hook, kept until the dependent unmounts.
    pub(crate) lifecycle_mask: FieldSet,
}

impl DependentEntry {
    /// Every field this dependent is notified for: build reads plus
    /// lifecycle reads.
    #[must_use]
    pub(crate) fn fields(&self) -> FieldSet {
        self.mask | self.lifecycle_mask
    }
}

/// How many dependents a provider finds by scanning its list. Past this it
/// keeps an index from element to position.
const SCANNED_DEPENDENTS: usize = 8;

/// The slots of a provider's dependents, in registration order. The first
/// stays inline, so a provider with one dependent allocates nothing for them;
/// the inline slot costs 16 bytes over a `Vec` on every provider.
type Slots = SmallVec<[Option<(ElementId, DependentEntry)>; 1]>;

/// `position` as the index stores it.
fn index_position(position: usize) -> u32 {
    u32::try_from(position).expect("BUG: a provider holds fewer than u32::MAX dependents")
}

/// The hash a dependent is indexed under.
fn hash_of(element: ElementId) -> u64 {
    FxBuildHasher.hash_one(element)
}

/// The hash of the dependent at `position`, which the index names only while
/// the slot is live.
fn hash_at(slots: &Slots, position: u32) -> u64 {
    let (id, _) = slots[position as usize].expect("BUG: the dependents' index names live slots");
    hash_of(id)
}

/// The forward half of the dependency ledger: who reads this provider.
///
/// One per provider element, whatever it publishes. The reverse half is
/// `BuildOwner`'s `InheritedDependencies`.
///
/// The list keeps registration order (the dependents' first build order), so
/// a notification schedules same-depth dependents in the same order every
/// time without sorting. A removed dependent leaves a hole the next
/// compaction closes; holes never outnumber the live entries.
#[derive(Debug, Default)]
pub(crate) struct Dependents {
    entries: Slots,
    live: usize,
    /// Position of each live dependent in `entries`, once the list outgrows
    /// [`SCANNED_DEPENDENTS`]. The table holds positions alone, four bytes a
    /// bucket: the id each one is found by is the one in `entries`.
    index: Option<Box<HashTable<u32>>>,
}

impl Dependents {
    fn position(&self, element: ElementId) -> Option<usize> {
        match &self.index {
            Some(index) => index
                .find(hash_of(element), |&position| {
                    self.entries[position as usize].is_some_and(|(id, _)| id == element)
                })
                .map(|&position| position as usize),
            None => self
                .entries
                .iter()
                .position(|slot| slot.is_some_and(|(id, _)| id == element)),
        }
    }

    fn entry(&mut self, element: ElementId, depth: usize) -> &mut DependentEntry {
        let position = match self.position(element) {
            Some(position) => position,
            None => self.push(element, depth),
        };
        let (_, entry) = self.entries[position]
            .as_mut()
            .expect("BUG: a dependent's position names a live entry");
        entry.depth = depth;
        entry
    }

    fn push(&mut self, element: ElementId, depth: usize) -> usize {
        let position = self.entries.len();
        if position == self.entries.inline_size() && !self.entries.spilled() {
            // The second dependent spills to the heap at the first capacity a
            // `Vec` takes, so the list grows from there as a `Vec` would.
            self.entries.grow(4);
        }
        self.entries.push(Some((
            element,
            DependentEntry {
                depth,
                mask: FieldSet::NONE,
                lifecycle_mask: FieldSet::NONE,
            },
        )));
        self.live += 1;
        match &mut self.index {
            Some(index) => {
                let entries = &self.entries;
                index.insert_unique(hash_of(element), index_position(position), |&at| {
                    hash_at(entries, at)
                });
            }
            None if self.live > SCANNED_DEPENDENTS => self.rebuild_index(),
            None => {}
        }
        position
    }

    fn rebuild_index(&mut self) {
        let index = self.index.get_or_insert_with(Box::default);
        index.clear();
        let entries = &self.entries;
        for (position, slot) in entries.iter().enumerate() {
            if let Some((id, _)) = slot {
                index.insert_unique(hash_of(*id), index_position(position), |&at| {
                    hash_at(entries, at)
                });
            }
        }
    }

    /// Record a read made in `build`. Re-registering overwrites the depth and
    /// unions the fields.
    pub(crate) fn add(&mut self, element: ElementId, depth: usize, mask: FieldSet) {
        self.entry(element, depth).mask |= mask;
    }

    /// Record a read made in a lifecycle hook: kept until the dependent
    /// unmounts.
    pub(crate) fn add_lifecycle(&mut self, element: ElementId, depth: usize, mask: FieldSet) {
        self.entry(element, depth).lifecycle_mask |= mask;
    }

    pub(crate) fn reset_mask(&mut self, element: ElementId) {
        if let Some(position) = self.position(element)
            && let Some((_, entry)) = &mut self.entries[position]
        {
            entry.mask = FieldSet::NONE;
        }
    }

    /// Drop `element` if it no longer reads any field. Returns whether an
    /// entry was removed.
    pub(crate) fn prune_unread(&mut self, element: ElementId) -> bool {
        match self.get(element) {
            Some(entry) if entry.fields().is_empty() => {
                self.remove(element);
                true
            }
            _ => false,
        }
    }

    pub(crate) fn remove(&mut self, element: ElementId) {
        let Some(position) = self.position(element) else {
            return;
        };
        if let Some(index) = &mut self.index {
            // `position` came from this index a line above, under the same hash.
            let found = index
                .find_entry(hash_of(element), |&at| at as usize == position)
                .expect("BUG: an indexed dependent's position is in the index");
            let _: (u32, _) = found.remove();
        }
        self.entries[position] = None;
        self.live -= 1;
        if self.live == 0 {
            self.entries.clear();
            self.index = None;
        } else if self.entries.len() - self.live > self.live {
            self.entries.retain(|slot| slot.is_some());
            if self.index.is_some() {
                self.rebuild_index();
            }
        } else {
            while self.entries.last().is_some_and(Option::is_none) {
                self.entries.pop();
            }
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.live
    }

    pub(crate) fn get(&self, element: ElementId) -> Option<&DependentEntry> {
        let position = self.position(element)?;
        self.entries[position].as_ref().map(|(_, entry)| entry)
    }

    fn iter(&self) -> impl Iterator<Item = (ElementId, &DependentEntry)> {
        self.entries
            .iter()
            .filter_map(|slot| slot.as_ref().map(|(id, entry)| (*id, entry)))
    }

    /// Schedule every dependent that read a field of `changed`, in
    /// registration order, with its `did_change_dependencies` pending.
    pub(crate) fn notify(&self, changed: FieldSet, owner: &mut crate::ElementOwner<'_>) {
        if changed.is_empty() {
            return;
        }
        for (id, entry) in self.iter() {
            if !entry.fields().intersects(changed) {
                continue;
            }
            // The flag is set here and the hook fires inside
            // `BuildOwner::build_scope`, right before the dependent's build:
            // `did_change_dependencies` runs once per change, before the build.
            owner.note_dependency_change(id);
            owner.schedule_build_for(id, entry.depth, crate::RebuildReason::DependencyChange);
        }
    }

    /// The provider is unmounting: drop both halves of every edge.
    pub(crate) fn release(
        &mut self,
        provider: Option<ElementId>,
        owner: &mut crate::ElementOwner<'_>,
    ) {
        if let Some(provider) = provider {
            for (dependent, _) in self.iter() {
                owner.unregister_inherited_dependency(dependent, provider);
            }
        }
        self.entries.clear();
        self.live = 0;
        self.index = None;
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

/// The values one element publishes, and the elements that read them.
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
    dependents: Dependents,
    /// The emptied slots of the values the last commit replaced, which the
    /// next `provide` fills before it allocates (see [`Provided`]).
    spares: Spares,
}

impl std::fmt::Debug for ProvidedValues {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProvidedValues")
            .field("values", &self.slots.len())
            .field("dependents", &self.dependents.len())
            .finish_non_exhaustive()
    }
}

impl ProvidedValues {
    /// The field a dependent of `type_id` records.
    ///
    /// The first 64 types an element ever publishes own a bit each; later
    /// ones share the whole set, so their dependents rebuild on any change.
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
        if set_changed {
            // Readers of a type that went resolve another provider now.
            for old in &self.slots {
                if !staged
                    .iter()
                    .any(|slot| slot.value_type() == old.value_type())
                {
                    changed |= self.known_field_of(old.value_type());
                }
            }
        }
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
        })
    }

    fn dependent_count(&self) -> usize {
        self.dependents.len()
    }

    fn record_dependent(
        &mut self,
        _token: crate::context::CrateToken,
        dependent: ElementId,
        depth: usize,
        mask: FieldSet,
    ) {
        self.dependents.add(dependent, depth, mask);
    }

    fn record_lifecycle_dependent(
        &mut self,
        _token: crate::context::CrateToken,
        dependent: ElementId,
        depth: usize,
        mask: FieldSet,
    ) {
        self.dependents.add_lifecycle(dependent, depth, mask);
    }

    fn reset_dependent_mask(&mut self, _token: crate::context::CrateToken, dependent: ElementId) {
        self.dependents.reset_mask(dependent);
    }

    fn prune_unread_dependent(
        &mut self,
        _token: crate::context::CrateToken,
        dependent: ElementId,
    ) -> bool {
        self.dependents.prune_unread(dependent)
    }

    fn remove_dependent(&mut self, _token: crate::context::CrateToken, dependent: ElementId) {
        self.dependents.remove(dependent);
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
    /// were. Dependents of a value that changed are scheduled after the
    /// commit.
    pub(crate) fn publish(
        &mut self,
        owner: &mut crate::ElementOwner<'_>,
        provide: impl FnOnce(&mut Provided<'_>),
    ) {
        let mut staged: SmallVec<[Slot; 2]> = SmallVec::new();
        let mut spares = self
            .values
            .as_mut()
            .map_or_else(Spares::default, |values| std::mem::take(&mut values.spares));
        provide(&mut Provided {
            staged: &mut staged,
            spares: &mut spares,
        });
        let values = match &mut self.values {
            Some(values) => values,
            None if staged.is_empty() => return,
            None => self.values.insert(Box::default()),
        };
        let (outcome, mut replaced) = values.commit(staged);
        self.scope_stale |= outcome.set_changed;
        values.dependents.notify(outcome.changed, owner);
        // A value's `Drop` that panics unwinds from here with the new values
        // published, the scope marked and the dependents scheduled; the
        // replaced slots not yet emptied drop their values with it.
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

    pub(crate) fn access_mut(&mut self) -> Option<&mut dyn crate::element::InheritedElementAccess> {
        self.values
            .as_deref_mut()
            .map(|values| values as &mut dyn crate::element::InheritedElementAccess)
    }

    /// The element is unmounting: drop both halves of every dependency edge.
    pub(crate) fn release(
        &mut self,
        provider: Option<ElementId>,
        owner: &mut crate::ElementOwner<'_>,
    ) {
        if let Some(values) = &mut self.values {
            values.dependents.release(provider, owner);
        }
    }
}
