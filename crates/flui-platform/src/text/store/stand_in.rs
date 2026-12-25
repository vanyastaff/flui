//! A store of a host's own, standing before the one the presentation focused.

use std::cell::RefCell;
use std::rc::Rc;

use super::contract::TextStore;

/// A store the presentation focused, and its stand-in.
type Pair<S> = (Rc<dyn TextStore>, Rc<S>);

/// The store the presentation focused last, and the one a [`TextStoreHost`](super::TextStoreHost)
/// that wraps another serves in its place.
///
/// The presentation names a store by identity in every later request (`Rc::ptr_eq`), and the
/// wrapped host knows the stand-in alone: [`Self::serving`] turns one into the other. The
/// presentation's store is held strongly, so it cannot be freed and another allocated at its
/// address while the pair stands.
pub struct StandIn<S> {
    pair: RefCell<Option<Pair<S>>>,
}

impl<S> Default for StandIn<S> {
    fn default() -> Self {
        Self {
            pair: RefCell::new(None),
        }
    }
}

impl<S> std::fmt::Debug for StandIn<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StandIn")
            .field("is_focused", &self.is_focused())
            .finish()
    }
}

impl<S: TextStore + 'static> StandIn<S> {
    /// The stand-in of `store`, while it is the store focused last.
    #[must_use]
    pub fn of(&self, store: &Rc<dyn TextStore>) -> Option<Rc<S>> {
        self.pair
            .borrow()
            .as_ref()
            .filter(|(focused, _)| Rc::ptr_eq(focused, store))
            .map(|(_, stand_in)| Rc::clone(stand_in))
    }

    /// The store the wrapped host knows `store` as: its stand-in, or itself when it has none.
    #[must_use]
    pub fn serving(&self, store: &Rc<dyn TextStore>) -> Rc<dyn TextStore> {
        match self.of(store) {
            Some(stand_in) => stand_in,
            None => Rc::clone(store),
        }
    }
}

impl<S> StandIn<S> {
    /// Whether a store with a stand-in is focused.
    #[must_use]
    pub fn is_focused(&self) -> bool {
        self.pair.borrow().is_some()
    }

    /// Keeps `pair`, the store focused now and its stand-in, and answers the one before it. Its
    /// drop may run a field's code: the caller lets it go where a panic of it is contained.
    #[must_use = "dropping the pair before may run a field's code"]
    pub fn focus(&self, pair: Option<Pair<S>>) -> Option<Pair<S>> {
        self.pair.replace(pair)
    }
}
