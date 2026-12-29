//! What a looping wheel's copies of one item share, and what tells them apart (ADR-0544 §3).

use std::any::Any;
use std::fmt;
use std::hash::{Hash as _, Hasher as _};
use std::rc::Rc;

use flui_foundation::ViewKey;
use flui_view::element::SemanticSetMapping;
use flui_view::prelude::StatelessView;
use flui_view::{BoxedView, BuildContext, IntoView, View as _, ViewExt as _};
use rustc_hash::FxHasher;

use super::run::WheelRun;

type ItemBuilder = Rc<dyn Fn(usize) -> Option<BoxedView>>;
type FindIndex = Rc<dyn Fn(&dyn ViewKey) -> Option<usize>>;

/// The key of an item in one turn of the wheel: two copies in sight are two children, each with
/// a state of its own.
#[derive(Debug)]
struct TurnKey {
    turn: i64,
    item: Box<dyn ViewKey>,
}

impl Clone for TurnKey {
    fn clone(&self) -> Self {
        Self {
            turn: self.turn,
            item: self.item.clone_key(),
        }
    }
}

impl ViewKey for TurnKey {
    fn key_eq(&self, other: &dyn ViewKey) -> bool {
        let other: &dyn Any = other;
        other
            .downcast_ref::<Self>()
            .is_some_and(|other| self.turn == other.turn && self.item.key_eq(&*other.item))
    }

    fn key_hash(&self) -> u64 {
        let mut hasher = FxHasher::default();
        (self.turn, self.item.key_hash()).hash(&mut hasher);
        hasher.finish()
    }

    fn clone_key(&self) -> Box<dyn ViewKey> {
        Box::new(self.clone())
    }

    fn debug_fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?} in turn {}", &*self.item, self.turn)
    }
}

/// An item with a key, under its key in one turn.
#[derive(Clone, StatelessView)]
struct KeyedCopy {
    child: BoxedView,
    #[view(key)]
    key: TurnKey,
}

impl StatelessView for KeyedCopy {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        self.child.clone()
    }
}

/// Builds the item each slot of `run` shows.
pub(super) fn by_slot(run: WheelRun, build: &ItemBuilder) -> ItemBuilder {
    let build = Rc::clone(build);
    Rc::new(move |slot| {
        let (turn, item) = run.place(slot);
        let child = build(item)?;
        let key = child.key().map(|key| TurnKey {
            turn,
            item: key.clone_key(),
        });
        Some(match key {
            Some(key) => KeyedCopy { child, key }.boxed(),
            None => child,
        })
    })
}

/// Finds the slot of `run` that shows a copy now, from what finds an item.
pub(super) fn find_slot(run: WheelRun, find: FindIndex) -> FindIndex {
    Rc::new(move |key| {
        let key: &dyn Any = key;
        let copy = key.downcast_ref::<TurnKey>()?;
        run.slot_in(copy.turn, find(&*copy.item)?)
    })
}

/// A slot is announced as its item, one of `count`.
pub(super) fn semantics(run: WheelRun, count: usize) -> SemanticSetMapping {
    SemanticSetMapping::interleaved(Rc::new(move |slot| Some(run.place(slot).1)), count)
}
