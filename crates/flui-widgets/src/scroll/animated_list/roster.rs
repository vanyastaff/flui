//! The keyed diff the animated lists share: which entries a new item list
//! keeps, which it adds, and where the ones it dropped stay while they leave.

use flui_foundation::Subscription;
use std::cell::{Cell, OnceCell, RefCell};
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::hash::Hash;
use std::rc::Rc;
use std::time::Duration;

use flui_animation::{
    Animation, AnimationController, AnimationError, AnimationRegistry, AnimationRunFuture,
    AnimationStatus, CurvedAnimation, DrivenController, SharedCurve,
};
use flui_foundation::RebuildReason;
use flui_objects::PlacementSlot;
use flui_view::{BoxedView, RebuildHandle};

use crate::motion::Transition;
use crate::retirement::Terminal;

/// Builds the view of one item.
pub(super) type ItemBuilder<T> = Rc<dyn Fn(&T) -> BoxedView>;

/// The items one configuration of a list shows, in order, each with its key.
#[expect(
    clippy::disallowed_types,
    reason = "keys are the application's item keys"
)]
pub(super) struct Items<T, K> {
    entries: Vec<(K, Rc<T>)>,
    keys: HashSet<K>,
}

impl<T, K> Items<T, K>
where
    K: Clone + Eq + Hash + fmt::Debug,
{
    /// Key every item.
    ///
    /// # Panics
    ///
    /// When two items share a key: the list could not tell which one an
    /// entry, its state and its animation belong to.
    pub(super) fn new(items: impl IntoIterator<Item = T>, key: impl Fn(&T) -> K) -> Self {
        let entries: Vec<(K, Rc<T>)> = items
            .into_iter()
            .map(|item| (key(&item), Rc::new(item)))
            .collect();
        #[expect(
            clippy::disallowed_types,
            reason = "keys are the application's item keys"
        )]
        let mut keys = HashSet::with_capacity(entries.len());
        for (key, _) in &entries {
            assert!(
                keys.insert(key.clone()),
                "BUG: animated list item key {key:?} appears twice; every item needs its own key"
            );
        }
        Self { entries, keys }
    }

    fn contains(&self, key: &K) -> bool {
        self.keys.contains(key)
    }
}

impl<T, K> Items<T, K> {
    pub(super) fn len(&self) -> usize {
        self.entries.len()
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = &(K, Rc<T>)> {
        self.entries.iter()
    }
}

/// Where a key of the merged roster comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Source {
    /// The new items' entry at this index.
    Item(usize),
    /// An entry the new items dropped, kept while it leaves.
    Ghost,
}

/// The next roster: every new item in its new order, and each key of `old`
/// the new items dropped, kept right after the key that preceded it in `old`
/// (at the start when nothing did), so a leaving entry stays beside its
/// neighbour wherever that neighbour moves.
pub(super) fn merge<T, K>(old: &[K], new: &Items<T, K>) -> Vec<(K, Source)>
where
    K: Clone + Eq + Hash + fmt::Debug,
{
    // Each dropped key, filed under the key just before it in `old`.
    let mut leading: Vec<&K> = Vec::new();
    #[expect(
        clippy::disallowed_types,
        reason = "keys are the application's item keys"
    )]
    let mut after: HashMap<&K, Vec<&K>> = HashMap::new();
    let mut previous: Option<&K> = None;
    for key in old {
        if !new.contains(key) {
            match previous {
                Some(anchor) => after.entry(anchor).or_default().push(key),
                None => leading.push(key),
            }
        }
        previous = Some(key);
    }

    let mut merged = Vec::with_capacity(new.len() + old.len());
    // Ghosts chain after ghosts: a stack, so a long run of them cannot
    // recurse deeply.
    let mut emit_ghosts = |anchor: Option<&K>, merged: &mut Vec<(K, Source)>| {
        let mut pending: Vec<&K> = match anchor {
            Some(anchor) => after.remove(anchor).unwrap_or_default(),
            None => std::mem::take(&mut leading),
        };
        pending.reverse();
        while let Some(ghost) = pending.pop() {
            merged.push((ghost.clone(), Source::Ghost));
            if let Some(mut chained) = after.remove(ghost) {
                chained.reverse();
                pending.extend(chained);
            }
        }
    };
    emit_ghosts(None, &mut merged);
    for (index, (key, _)) in new.iter().enumerate() {
        merged.push((key.clone(), Source::Item(index)));
        emit_ghosts(Some(key), &mut merged);
    }
    merged
}

/// What the lazy item builder reads of an entry. One build hands the sliver
/// closures holding these, so they outlive the entry's place in the roster
/// until the sliver's next update.
pub(super) struct BuilderEntry<T> {
    item: RefCell<Terminal<Rc<T>>>,
    builder: RefCell<Terminal<ItemBuilder<T>>>,
    /// The entry's presence, eased by the transition's curve (`0` absent,
    /// `1` present), or `None` while the entry rests at `1.0` without an
    /// active controller.
    progress: RefCell<Option<Rc<dyn Animation<f64>>>>,
    /// Where the sliver last laid the entry out, allocated on demand only for
    /// entries that actually enter the sliver's laid-out band.
    slot: OnceCell<Rc<PlacementSlot>>,
    /// The entry's place in the batch the list mounted with, for a
    /// staggered entrance.
    pub(super) entrance: Option<(usize, usize)>,
}

impl<T> BuilderEntry<T> {
    /// The item's view. The item and builder are cloned out before the
    /// builder runs, so it may reach this entry again.
    pub(super) fn view(&self) -> BoxedView {
        let item = Rc::clone(&self.item.borrow());
        let builder = Rc::clone(&self.builder.borrow());
        builder(&item)
    }

    /// The entry's live transition progress, if an enter or exit driver has
    /// been materialized for it.
    pub(super) fn progress(&self) -> Option<Rc<dyn Animation<f64>>> {
        self.progress.borrow().clone()
    }

    /// The placement slot of this entry, created lazily when layout places it.
    pub(super) fn slot(&self) -> Rc<PlacementSlot> {
        Rc::clone(self.slot.get_or_init(|| Rc::new(PlacementSlot::new())))
    }

    /// Show `item` through `builder` from now on. The outgoing values retire
    /// after both slots hold the new ones.
    fn show(&self, item: Rc<T>, builder: ItemBuilder<T>) {
        let item = self.item.replace(Terminal::new(item));
        let builder = self.builder.replace(Terminal::new(builder));
        drop(item);
        drop(builder);
    }
}

/// Active transition driver materialized only for entries that enter after
/// mount or leave when dropped.
struct EntryDriver {
    driver: DrivenController,
    status: Option<Subscription>,
    dismissed: Rc<Cell<bool>>,
}

impl EntryDriver {
    fn watch(&mut self, rebuild: RebuildHandle) {
        let dismissed = Rc::clone(&self.dismissed);
        let subscription =
            self.driver
                .controller()
                .listen_status(Rc::new(move |status: AnimationStatus| {
                    if status == AnimationStatus::ReverseSettled {
                        dismissed.set(true);
                        rebuild.schedule(RebuildReason::AnimationTick);
                    }
                }));
        drop(self.status.replace(subscription));
    }
}

/// One keyed entry of an animated list: present, or leaving after its key
/// was dropped.
pub(super) struct Entry<T, K> {
    pub(super) key: K,
    pub(super) contents: Rc<BuilderEntry<T>>,
    /// Drives `contents.progress`; `None` while a mount-time entry rests at `1.0`.
    driver: Option<EntryDriver>,
    duration: Duration,
    curve: SharedCurve,
    leaving: bool,
}

impl<T, K> Entry<T, K> {
    /// A present entry: at rest when `entering` is false (the list's first
    /// items), otherwise entering from absent.
    pub(super) fn new(
        key: K,
        item: Rc<T>,
        builder: ItemBuilder<T>,
        transition: &Transition,
        entering: bool,
        entrance: Option<(usize, usize)>,
        animation_registry: Option<&AnimationRegistry>,
    ) -> Self {
        let duration = transition.run_duration();
        let curve = transition.run_curve();
        let mut entry = Self {
            key,
            contents: Rc::new(BuilderEntry {
                item: RefCell::new(Terminal::new(item)),
                builder: RefCell::new(Terminal::new(builder)),
                progress: RefCell::new(None),
                slot: OnceCell::new(),
                entrance,
            }),
            driver: None,
            duration,
            curve,
            leaving: false,
        };
        if entering {
            let run = entry
                .ensure_driver(0.0, animation_registry, None)
                .driver
                .controller()
                .forward();
            entry.admit("enter", run);
        }
        entry
    }

    fn ensure_driver(
        &mut self,
        initial_value: f64,
        animation_registry: Option<&AnimationRegistry>,
        rebuild: Option<RebuildHandle>,
    ) -> &mut EntryDriver {
        if self.driver.is_none() {
            let driver = AnimationController::builder(self.duration)
                .debug_label("AnimatedList.item")
                .build_on(animation_registry);
            if initial_value != 0.0 {
                let _ = driver.controller().set_value(initial_value);
            }
            let linear: Rc<dyn Animation<f64>> = Rc::new(driver.controller().clone());
            let progress: Rc<dyn Animation<f64>> =
                Rc::new(CurvedAnimation::new(linear, self.curve.clone()));
            *self.contents.progress.borrow_mut() = Some(progress);
            let mut active = EntryDriver {
                driver,
                status: None,
                dismissed: Rc::new(Cell::new(false)),
            };
            if let Some(rebuild) = rebuild {
                active.watch(rebuild);
            }
            self.driver = Some(active);
        }
        self.driver
            .as_mut()
            .expect("BUG: ensure_driver initialized self.driver")
    }

    /// Ask `rebuild` for a build once this entry's exit runs out, so the
    /// build drops it. Resting entries attach lazily when they start leaving.
    pub(super) fn watch(&mut self, rebuild: RebuildHandle) {
        if let Some(active) = &mut self.driver {
            active.watch(rebuild);
        }
    }

    pub(super) fn active_driver_mut(&mut self) -> Option<&mut DrivenController> {
        self.driver.as_mut().map(|active| &mut active.driver)
    }

    /// Show the item's latest value.
    pub(super) fn show(&self, item: Rc<T>, builder: ItemBuilder<T>) {
        self.contents.show(item, builder);
    }

    /// Runs of this entry take the transition's duration (and curve, if not
    /// yet started).
    pub(super) fn retime(&mut self, transition: &Transition) {
        self.duration = transition.run_duration();
        if let Some(active) = &self.driver {
            active.driver.controller().set_duration(self.duration);
        } else {
            self.curve = transition.run_curve();
        }
    }

    /// Present again: a leaving entry turns back from where its exit got to.
    pub(super) fn enter(&mut self) {
        if self.leaving {
            self.leaving = false;
            if let Some(active) = &self.driver {
                active.dismissed.set(false);
                let run = active.driver.controller().forward();
                self.admit("re-enter", run);
            }
        }
    }

    /// Leave: play the exit from where the entry is. An entry with nothing
    /// to play back, or whose exit is refused, is dismissed at once rather
    /// than left in the roster.
    pub(super) fn leave(
        &mut self,
        animation_registry: Option<&AnimationRegistry>,
        rebuild: RebuildHandle,
    ) {
        if self.leaving {
            return;
        }
        self.leaving = true;
        let active = self.ensure_driver(1.0, animation_registry, Some(rebuild));
        let controller = active.driver.controller();
        if controller.value() <= 0.0 || controller.reverse().is_err() {
            if controller.is_animating() {
                let _ = controller.stop();
            }
            active.dismissed.set(true);
        }
    }

    /// Whether the entry left and its exit ran out.
    pub(super) fn is_gone(&self) -> bool {
        self.leaving
            && self
                .driver
                .as_ref()
                .is_some_and(|active| active.dismissed.get())
    }

    /// An entry whose entrance is refused shows at once instead.
    fn admit(&self, what: &str, run: Result<AnimationRunFuture, AnimationError>) {
        if let Err(error) = run {
            tracing::warn!(%error, what, "an animated list item refused a run; it shows at once");
            if let Some(active) = &self.driver {
                let _ = active.driver.controller().set_value(1.0);
            }
        }
    }
}

impl<T, K> Drop for Entry<T, K> {
    fn drop(&mut self) {
        // Logical cancellation runs even during an incoming unwind; the
        // authored item and builder sit in terminal slots of `contents`.
        if let Some(mut active) = self.driver.take() {
            drop(active.status.take());
            active.driver.dispose();
        }
    }
}

impl<T, K: fmt::Debug> fmt::Debug for Entry<T, K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let dismissed = self
            .driver
            .as_ref()
            .is_some_and(|active| active.dismissed.get());
        f.debug_struct("Entry")
            .field("key", &self.key)
            .field("leaving", &self.leaving)
            .field("dismissed", &dismissed)
            .finish_non_exhaustive()
    }
}
