//! The write side of a [`SelectedKey`] (ADR-0640 §4): a change marks the bits of the key that
//! was selected and the one that is, and of no other.

use std::cell::Cell;
use std::hash::Hash;

use flui_foundation::read_scope::{FieldSet, SelectedKey, SignalError};
use flui_foundation::{CreationSite, ElementId};

use super::writer::sealed::Token;
use super::{Reactive, WriteTarget};

mod sealed {
    /// Only the handles of this graph take the write extension.
    pub trait Sealed {}
}

impl<K: Hash + Eq + 'static> sealed::Sealed for SelectedKey<K> {}

/// The write side of a [`SelectedKey`]: `select` and `deselect` against the graph that minted
/// it, through a [`WriteTarget`].
///
/// Sealed: the handles of this graph are the only implementors. It is in [`crate::prelude`];
/// without the prelude, import `flui_view::SelectedKeyWriteExt`.
pub trait SelectedKeyWriteExt<K>: Copy + sealed::Sealed {
    /// Selects `key` in place of what was selected. Returns whether that changed anything; a
    /// key that is selected already marks nobody.
    ///
    /// # Errors
    ///
    /// As [`SignalWriteExt::set`](super::SignalWriteExt::set).
    #[track_caller]
    fn select<W: WriteTarget + ?Sized>(self, w: &W, key: K) -> Result<bool, SignalError>;

    /// Selects nothing. Returns whether a key was selected.
    ///
    /// # Errors
    ///
    /// As [`SignalWriteExt::set`](super::SignalWriteExt::set).
    #[track_caller]
    fn deselect<W: WriteTarget + ?Sized>(self, w: &W) -> Result<bool, SignalError>;
}

impl<K: Hash + Eq + 'static> SelectedKeyWriteExt<K> for SelectedKey<K> {
    fn select<W: WriteTarget + ?Sized>(self, w: &W, key: K) -> Result<bool, SignalError> {
        replace(self, w, Some(key), CreationSite::here())
    }

    fn deselect<W: WriteTarget + ?Sized>(self, w: &W) -> Result<bool, SignalError> {
        replace(self, w, None, CreationSite::here())
    }
}

fn replace<K: Hash + Eq + 'static, W: WriteTarget + ?Sized>(
    selected: SelectedKey<K>,
    w: &W,
    key: Option<K>,
    site: CreationSite,
) -> Result<bool, SignalError> {
    let graph = w.graph(Token::new());
    let marks = Cell::new(FieldSet::NONE);
    let marking = &marks;
    let mut pending = Some(key);
    // The key that leaves travels out of the write, so its destructor runs after the mark.
    let (changed, retired) = graph.write_marking(
        selected.slot(),
        site,
        &marks,
        move |held: &mut Option<K>| {
            let Some(key) = pending.take() else {
                return (false, None);
            };
            if *held == key {
                return (false, Some(key));
            }
            let bit = |key: &Option<K>| key.as_ref().map_or(FieldSet::NONE, SelectedKey::bit_of);
            let moved = bit(held).union(bit(&key));
            let retired = std::mem::replace(held, key);
            marking.set(moved);
            (true, Some(retired))
        },
    )?;
    drop(retired);
    Ok(changed)
}

impl Reactive {
    /// Create the selection of one key among many, `selected` at first. It lives as long as the
    /// graph; widget-level state belongs to its element: use
    /// [`Reactive::selected_key_owned_by`], or `ctx.selected_key(..)` from `create_state`.
    ///
    /// # Errors
    ///
    /// As [`Reactive::try_signal`].
    pub fn try_selected_key<K: Hash + Eq + 'static>(
        &self,
        selected: Option<K>,
    ) -> Result<SelectedKey<K>, SignalError> {
        self.alloc(selected, None)
            .map(SelectedKey::from_slot)
            .map_err(|refused| self.refuse(refused))
    }

    /// [`Reactive::try_selected_key`], panicking on refusal.
    ///
    /// # Panics
    ///
    /// As [`Reactive::signal`].
    #[must_use]
    pub fn selected_key<K: Hash + Eq + 'static>(&self, selected: Option<K>) -> SelectedKey<K> {
        match self.try_selected_key(selected) {
            Ok(selected) => selected,
            Err(error) => panic!(
                "Reactive::selected_key: {error} (use try_selected_key for a fallible creation)"
            ),
        }
    }

    /// [`Reactive::try_selected_key`], released when `owner` unmounts.
    ///
    /// # Errors
    ///
    /// As [`Reactive::try_signal_owned_by`].
    pub fn try_selected_key_owned_by<K: Hash + Eq + 'static>(
        &self,
        owner: ElementId,
        selected: Option<K>,
    ) -> Result<SelectedKey<K>, SignalError> {
        self.alloc(selected, Some(owner))
            .map(SelectedKey::from_slot)
            .map_err(|refused| self.refuse(refused))
    }

    /// [`Reactive::try_selected_key_owned_by`], panicking on refusal.
    ///
    /// # Panics
    ///
    /// As [`Reactive::signal_owned_by`].
    #[must_use]
    pub fn selected_key_owned_by<K: Hash + Eq + 'static>(
        &self,
        owner: ElementId,
        selected: Option<K>,
    ) -> SelectedKey<K> {
        match self.try_selected_key_owned_by(owner, selected) {
            Ok(selected) => selected,
            Err(error) => panic!(
                "Reactive::selected_key_owned_by: {error} (use try_selected_key_owned_by for a fallible creation)"
            ),
        }
    }
}
