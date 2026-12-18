//! The engine's one book of memory (ADR-0461).
//!
//! Every byte a holder keeps for later is charged here when it is made, in
//! one of four [`MemoryClass`]es, and the budget on the cache and transient
//! classes is held in one order across every holder: transient before cache,
//! the entry the oldest draw used first, never one the current draw used.
//!
//! The ledger is a plain value the owner thread keeps in
//! [`GpuResources`](crate::resources::GpuResources). A [`Charge`] is a token
//! the holder keeps beside what it charged and hands back through
//! [`MemoryLedger::release`], or through [`MemoryLedger::retire`] while
//! submitted work may still read the object. Nothing releases on drop: a lost
//! charge stays counted and shows in every report, where a release of memory
//! that is still alive would hide it.

use flui_foundation::{EngineMemory, MemoryHolderKind};

use crate::device::domain::SubmissionSerial;

/// One mebibyte.
const MIB: u64 = 1024 * 1024;

/// The least budget the ledger holds, whatever the windows show.
pub(crate) const MIN_BUDGET_BYTES: u64 = 256 * MIB;

/// How many images of a shown window's size the window-derived budget allows.
const IMAGES_PER_WINDOW: u64 = 12;

/// Which bound a charge's bytes answer to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MemoryClass {
    /// Read by the open frame, or bound by every frame (the glyph atlas's
    /// first pages): outside the budget, never evicted.
    Pinned,
    /// Reused by a later frame and rebuilt at a cost when evicted.
    Cache,
    /// Only saves an allocation: the first evicted.
    Transient,
    /// A window's committed image and its spare: outside the budget.
    Retained,
}

/// The bytes one holder's entry keeps, charged to a [`MemoryLedger`].
///
/// A token, not a guard: it is handed back through
/// [`MemoryLedger::release`] or [`MemoryLedger::retire`], and one dropped
/// without that leaves its bytes counted.
#[must_use = "a charge goes back through its ledger; dropped, its bytes stay counted"]
#[derive(Debug)]
pub(crate) struct Charge {
    holder: MemoryHolderKind,
    class: MemoryClass,
    bytes: u64,
}

impl Charge {
    /// The bytes charged.
    #[cfg(test)]
    pub(crate) fn bytes(&self) -> u64 {
        self.bytes
    }

    /// Drops a charge of a ledger that is gone with its device: the new
    /// device's ledger never counted it.
    pub(crate) fn forget(self) {
        let Self {
            holder: _,
            class: _,
            bytes: _,
        } = self;
    }
}

/// The count of draw turns the ledger has seen; the age of an entry is the
/// tick of the draw that last used it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub(crate) struct DrawTick(u64);

impl DrawTick {
    /// The tick `ticks` draws before this one, or the first.
    pub(crate) fn before(self, ticks: u64) -> Self {
        Self(self.0.saturating_sub(ticks))
    }

    /// The tick after this one: as an eviction's `before`, every entry up
    /// to this tick's.
    pub(crate) fn next(self) -> Self {
        Self(self.0.saturating_add(1))
    }

    /// The draws counted before this one: the form a holder that keeps its
    /// entries' ages in a packed `u64` stores.
    pub(crate) const fn count(self) -> u64 {
        self.0
    }

    /// The tick `count` draws counted.
    pub(crate) const fn from_count(count: u64) -> Self {
        Self(count)
    }
}

/// What one eviction step released: the bytes, and whether a recording
/// that drew an evicted entry must be recorded again.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Evicted {
    pub(crate) bytes: u64,
    pub(crate) invalidates: bool,
}

impl std::ops::AddAssign for Evicted {
    fn add_assign(&mut self, rhs: Self) {
        self.bytes = self.bytes.saturating_add(rhs.bytes);
        if rhs.invalidates {
            self.invalidates = true;
        }
    }
}

/// One holder's bytes of one class, charged as one [`Charge`] set to the
/// holder's figure at each point the ledger is read or the budget held.
///
/// The form of a holder whose entries are made where the ledger cannot be
/// reached (a pool lent through a hundred call sites in the middle of a
/// replay): its entries carry their bytes and draw tick, and the holder's
/// [`MemoryHolder::settle`] sets this charge to their sum.
#[derive(Debug)]
pub(crate) struct HeldBytes {
    holder: MemoryHolderKind,
    class: MemoryClass,
    charge: Option<Charge>,
}

impl HeldBytes {
    /// No bytes of `holder` in `class` charged yet.
    pub(crate) const fn new(holder: MemoryHolderKind, class: MemoryClass) -> Self {
        Self {
            holder,
            class,
            charge: None,
        }
    }

    /// Sets the charge to `bytes`.
    pub(crate) fn set(&mut self, ledger: &mut MemoryLedger, bytes: u64) {
        match self.charge.as_mut() {
            Some(charge) => ledger.resize(charge, bytes),
            None => self.charge = Some(ledger.charge(self.holder, self.class, bytes)),
        }
    }
}

/// A holder whose entries the ledger's one order evicts.
pub(crate) trait MemoryHolder {
    /// Sets its charges to the bytes its entries hold now.
    fn settle(&mut self, ledger: &mut MemoryLedger);

    /// A draw begins at `now`: the entries it uses are stamped with it.
    fn begin_draw(&mut self, now: DrawTick) {
        let _ = now;
    }

    /// The tick of its oldest entry of `class` last used before `now`;
    /// `None` when it holds none.
    fn oldest(&self, class: MemoryClass, now: DrawTick) -> Option<DrawTick>;

    /// Evicts its entries of `class` last used before `before`, oldest
    /// first, until `need` bytes are released or none that old is left, and
    /// settles its charges into `ledger`.
    fn evict_oldest(
        &mut self,
        ledger: &mut MemoryLedger,
        class: MemoryClass,
        before: DrawTick,
        need: u64,
    ) -> Evicted;

    /// How many draws an entry of `class` may go unused before the memory
    /// pass evicts it whatever the budget; `None` keeps it until the budget
    /// needs it.
    fn max_age(&self, class: MemoryClass) -> Option<u64> {
        let _ = class;
        None
    }
}

/// The engine's book of memory: every holder's charges, the budget on the
/// cache and transient classes, and the draw tick entries are aged by.
#[derive(Debug, Default)]
pub(crate) struct MemoryLedger {
    totals: EngineMemory,
    explicit_budget: Option<u64>,
    window_budget: u64,
    tick: DrawTick,
    /// Charges of objects that submitted work may still read, each released
    /// once the submission it waits on completes.
    retiring: Vec<(SubmissionSerial, Charge)>,
    /// The most budgeted bytes a chunk boundary of a frame left, and the
    /// boundaries noted.
    #[cfg(test)]
    held_peak: (u64, u64),
}

#[cfg(test)]
impl MemoryLedger {
    /// Notes the budgeted bytes a chunk boundary left.
    pub(crate) fn note_held(&mut self) {
        self.held_peak.0 = self.held_peak.0.max(self.budgeted());
        self.held_peak.1 += 1;
    }

    /// The most budgeted bytes a chunk boundary left since the last call,
    /// and the boundaries noted.
    #[cfg(feature = "testing")]
    pub(crate) fn take_held_peak(&mut self) -> (u64, u64) {
        std::mem::take(&mut self.held_peak)
    }
}

impl MemoryLedger {
    /// An empty ledger whose budget is `explicit` when given.
    pub(crate) fn new(explicit: Option<u64>) -> Self {
        Self {
            explicit_budget: explicit,
            ..Self::default()
        }
    }

    /// Charges `bytes` of `holder` in `class`.
    pub(crate) fn charge(
        &mut self,
        holder: MemoryHolderKind,
        class: MemoryClass,
        bytes: u64,
    ) -> Charge {
        self.add(holder, class, bytes);
        Charge {
            holder,
            class,
            bytes,
        }
    }

    /// Releases `charge`: the object it charged is gone.
    #[expect(
        clippy::needless_pass_by_value,
        reason = "the token is taken by value so that a charge is released once"
    )]
    pub(crate) fn release(&mut self, charge: Charge) {
        self.subtract(charge.holder, charge.class, charge.bytes);
    }

    /// Releases `charge` once submission `after` completes: work submitted
    /// until then may still read its object, so its bytes stay counted.
    pub(crate) fn retire(&mut self, charge: Charge, after: SubmissionSerial) {
        self.retiring.push((after, charge));
    }

    /// Releases every retired charge whose submission is at or before
    /// `completed`.
    pub(crate) fn sweep(&mut self, completed: SubmissionSerial) {
        let mut index = 0;
        while index < self.retiring.len() {
            if self.retiring[index].0 <= completed {
                let (_, charge) = self.retiring.swap_remove(index);
                self.release(charge);
            } else {
                index += 1;
            }
        }
    }

    /// Sets `charge` to `bytes`.
    pub(crate) fn resize(&mut self, charge: &mut Charge, bytes: u64) {
        self.subtract(charge.holder, charge.class, charge.bytes);
        self.add(charge.holder, charge.class, bytes);
        charge.bytes = bytes;
    }

    /// The current draw tick.
    pub(crate) fn tick(&self) -> DrawTick {
        self.tick
    }

    /// A draw turn begins: entries used from now on are newer than every
    /// entry used before.
    pub(crate) fn advance_tick(&mut self) {
        self.tick = self.tick.next();
    }

    /// The bound on cache and transient bytes: the application's, or the
    /// larger of [`MIN_BUDGET_BYTES`] and the shown windows' share.
    pub(crate) fn budget(&self) -> u64 {
        self.explicit_budget
            .unwrap_or_else(|| self.window_budget.max(MIN_BUDGET_BYTES))
    }

    /// The application's budget; `None` derives it from the windows.
    pub(crate) fn set_explicit_budget(&mut self, budget: Option<u64>) {
        self.explicit_budget = budget;
    }

    /// Derives the budget from the shown windows' sizes in device pixels and
    /// their bytes per pixel: twelve images of each.
    pub(crate) fn set_window_budget(&mut self, shown: impl IntoIterator<Item = (u32, u32, u32)>) {
        self.window_budget = shown.into_iter().fold(0u64, |sum, (w, h, b)| {
            sum.saturating_add(
                u64::from(w)
                    .saturating_mul(u64::from(h))
                    .saturating_mul(u64::from(b))
                    .saturating_mul(IMAGES_PER_WINDOW),
            )
        });
    }

    /// The bytes the budget bounds.
    pub(crate) fn budgeted(&self) -> u64 {
        self.totals.budgeted()
    }

    /// The bytes of `class`.
    #[cfg(test)]
    pub(crate) fn class_bytes(&self, class: MemoryClass) -> u64 {
        match class {
            MemoryClass::Pinned => self.totals.pinned,
            MemoryClass::Cache => self.totals.cache,
            MemoryClass::Transient => self.totals.transient,
            MemoryClass::Retained => self.totals.retained,
        }
    }

    /// The ledger as the reports carry it.
    pub(crate) fn snapshot(&self) -> EngineMemory {
        let mut memory = self.totals;
        memory.budget = self.budget();
        memory
    }

    /// The ledger that survives its painter, dropped after a panic: the
    /// retained images' charges, the budget and the tick. The painter's
    /// holders went with it, and so did what they charged.
    pub(crate) fn survivor(self) -> Self {
        let mut totals = EngineMemory::default();
        totals.retained = self.totals.retained;
        let held = self.totals.holder(MemoryHolderKind::RetainedImages);
        totals = totals.with_holder(MemoryHolderKind::RetainedImages, held);
        let retiring = self
            .retiring
            .into_iter()
            .filter(|(_, charge)| charge.class == MemoryClass::Retained)
            .collect();
        Self {
            totals,
            explicit_budget: self.explicit_budget,
            window_budget: self.window_budget,
            tick: self.tick,
            retiring,
            #[cfg(test)]
            held_peak: (0, 0),
        }
    }

    fn add(&mut self, holder: MemoryHolderKind, class: MemoryClass, bytes: u64) {
        let slot = self.class_mut(class);
        *slot = slot.saturating_add(bytes);
        let held = self.totals.holder(holder).saturating_add(bytes);
        self.totals = self.totals.with_holder(holder, held);
    }

    fn subtract(&mut self, holder: MemoryHolderKind, class: MemoryClass, bytes: u64) {
        let slot = self.class_mut(class);
        debug_assert!(*slot >= bytes, "BUG: a {class:?} charge released twice");
        *slot = slot.saturating_sub(bytes);
        let held = self.totals.holder(holder).saturating_sub(bytes);
        self.totals = self.totals.with_holder(holder, held);
    }

    fn class_mut(&mut self, class: MemoryClass) -> &mut u64 {
        match class {
            MemoryClass::Pinned => &mut self.totals.pinned,
            MemoryClass::Cache => &mut self.totals.cache,
            MemoryClass::Transient => &mut self.totals.transient,
            MemoryClass::Retained => &mut self.totals.retained,
        }
    }
}

/// Evicts across `holders` in the ledger's one order until the budgeted
/// bytes are at most `target`: transient before cache, and within a class
/// the entry the oldest draw used first, never one the current draw used.
/// Stops when no holder has an entry left to evict.
pub(crate) fn evict_to(
    ledger: &mut MemoryLedger,
    holders: &mut [&mut dyn MemoryHolder],
    target: u64,
) -> Evicted {
    debug_assert!(
        holders.len() <= 64,
        "BUG: more holders than the stall mask has bits"
    );
    let mut evicted = Evicted::default();
    let now = ledger.tick();
    for class in [MemoryClass::Transient, MemoryClass::Cache] {
        // The holders that reported an entry they then could not evict: a
        // second try would answer the same, so the order goes on without them.
        let mut stalled = 0_u64;
        while ledger.budgeted() > target {
            let oldest = holders
                .iter()
                .enumerate()
                .filter(|(index, _)| stalled & (1 << index) == 0)
                .filter_map(|(index, holder)| Some((holder.oldest(class, now)?, index)))
                .filter(|(tick, _)| *tick < now)
                .min();
            let Some((tick, index)) = oldest else {
                break;
            };
            let need = ledger.budgeted() - target;
            let step = holders[index].evict_oldest(ledger, class, tick.next(), need);
            if step.bytes == 0 {
                stalled |= 1 << index;
            }
            evicted += step;
        }
    }
    evicted
}

/// Evicts every entry each holder keeps past its age.
pub(crate) fn evict_aged(
    ledger: &mut MemoryLedger,
    holders: &mut [&mut dyn MemoryHolder],
) -> Evicted {
    let mut evicted = Evicted::default();
    let now = ledger.tick();
    for holder in holders.iter_mut() {
        for class in [MemoryClass::Transient, MemoryClass::Cache] {
            let Some(age) = holder.max_age(class) else {
                continue;
            };
            evicted += holder.evict_oldest(ledger, class, now.before(age), u64::MAX);
        }
    }
    evicted
}

/// Evicts every entry of `class` each holder keeps, the current draw's
/// included: the pressure levels, called between frames, after the last
/// submit.
pub(crate) fn evict_class(
    ledger: &mut MemoryLedger,
    holders: &mut [&mut dyn MemoryHolder],
    class: MemoryClass,
) -> Evicted {
    let mut evicted = Evicted::default();
    let after = ledger.tick().next();
    for holder in holders.iter_mut() {
        evicted += holder.evict_oldest(ledger, class, after, u64::MAX);
    }
    evicted
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_retired_charge_stays_counted_until_its_submission_completes() {
        let mut ledger = MemoryLedger::new(None);
        let charge = ledger.charge(
            MemoryHolderKind::RetainedImages,
            MemoryClass::Retained,
            4096,
        );
        ledger.retire(charge, SubmissionSerial::new(3));
        ledger.sweep(SubmissionSerial::new(2));
        assert_eq!(ledger.class_bytes(MemoryClass::Retained), 4096);
        ledger.sweep(SubmissionSerial::new(3));
        assert_eq!(ledger.class_bytes(MemoryClass::Retained), 0);
        assert_eq!(
            ledger.snapshot().holder(MemoryHolderKind::RetainedImages),
            0
        );
    }

    #[test]
    fn the_budget_is_the_applications_or_the_larger_of_the_floor_and_the_windows() {
        let mut ledger = MemoryLedger::new(None);
        assert_eq!(ledger.budget(), MIN_BUDGET_BYTES);
        // A 4K window of eight-byte pixels: 3840 * 2160 * 8 * 12 bytes.
        ledger.set_window_budget([(3840, 2160, 8)]);
        assert_eq!(ledger.budget(), 3840 * 2160 * 8 * 12);
        ledger.set_window_budget([(100, 100, 4)]);
        assert_eq!(ledger.budget(), MIN_BUDGET_BYTES);
        ledger.set_explicit_budget(Some(MIB));
        assert_eq!(ledger.budget(), MIB);
        assert_eq!(ledger.snapshot().budget, MIB);
    }

    /// A holder of entries `(tick, bytes, charge)` of one class.
    struct Entries(MemoryClass, Vec<(DrawTick, Charge)>);

    impl MemoryHolder for Entries {
        fn settle(&mut self, _ledger: &mut MemoryLedger) {}

        fn oldest(&self, class: MemoryClass, now: DrawTick) -> Option<DrawTick> {
            (class == self.0)
                .then(|| {
                    self.1
                        .iter()
                        .map(|(tick, _)| *tick)
                        .filter(|t| *t < now)
                        .min()
                })
                .flatten()
        }

        fn evict_oldest(
            &mut self,
            ledger: &mut MemoryLedger,
            class: MemoryClass,
            before: DrawTick,
            need: u64,
        ) -> Evicted {
            let mut evicted = Evicted::default();
            if class != self.0 {
                return evicted;
            }
            self.1.sort_by_key(|(tick, _)| *tick);
            while evicted.bytes < need && self.1.first().is_some_and(|(t, _)| *t < before) {
                let (_, charge) = self.1.remove(0);
                evicted.bytes += charge.bytes();
                ledger.release(charge);
            }
            evicted
        }
    }

    #[test]
    fn eviction_takes_transient_before_cache_and_the_oldest_first() {
        let mut ledger = MemoryLedger::new(Some(300));
        let mut cache = Entries(MemoryClass::Cache, Vec::new());
        let mut transient = Entries(MemoryClass::Transient, Vec::new());
        for tick in 0..3 {
            let charge = ledger.charge(MemoryHolderKind::Paths, MemoryClass::Cache, 100);
            cache.1.push((DrawTick(tick), charge));
            let charge = ledger.charge(MemoryHolderKind::Buffers, MemoryClass::Transient, 100);
            transient.1.push((DrawTick(5 + tick), charge));
            ledger.advance_tick();
        }
        // Every entry is older than the current tick; 600 bytes over a 300 budget.
        for _ in 0..5 {
            ledger.advance_tick();
        }
        let evicted = evict_to(&mut ledger, &mut [&mut cache, &mut transient], 300);
        assert_eq!(evicted.bytes, 300);
        assert!(transient.1.is_empty(), "transient goes first");
        assert_eq!(cache.1.len(), 3);
        let evicted = evict_to(&mut ledger, &mut [&mut cache, &mut transient], 100);
        assert_eq!(evicted.bytes, 200);
        assert_eq!(cache.1.len(), 1);
        assert_eq!(
            cache.1[0].0,
            DrawTick(2),
            "the oldest cache entries go first"
        );
    }

    #[test]
    fn eviction_never_takes_an_entry_the_current_draw_used() {
        let mut ledger = MemoryLedger::new(Some(0));
        let mut cache = Entries(MemoryClass::Cache, Vec::new());
        let charge = ledger.charge(MemoryHolderKind::Paths, MemoryClass::Cache, 100);
        cache.1.push((ledger.tick(), charge));
        let evicted = evict_to(&mut ledger, &mut [&mut cache], 0);
        assert_eq!(evicted, Evicted::default());
        assert_eq!(ledger.budgeted(), 100);
    }

    /// A holder that reports an old entry and evicts nothing.
    struct Stuck;

    impl MemoryHolder for Stuck {
        fn settle(&mut self, _ledger: &mut MemoryLedger) {}

        fn oldest(&self, class: MemoryClass, _now: DrawTick) -> Option<DrawTick> {
            (class == MemoryClass::Cache).then_some(DrawTick(0))
        }

        fn evict_oldest(
            &mut self,
            _ledger: &mut MemoryLedger,
            _class: MemoryClass,
            _before: DrawTick,
            _need: u64,
        ) -> Evicted {
            Evicted::default()
        }
    }

    #[test]
    fn a_holder_that_evicts_nothing_leaves_the_order_to_the_others() {
        let mut ledger = MemoryLedger::new(Some(0));
        let mut cache = Entries(MemoryClass::Cache, Vec::new());
        let charge = ledger.charge(MemoryHolderKind::Paths, MemoryClass::Cache, 100);
        cache.1.push((DrawTick(1), charge));
        ledger.advance_tick();
        ledger.advance_tick();
        // `Stuck` reports the oldest entry, tick 0, and gives back nothing.
        let evicted = evict_to(&mut ledger, &mut [&mut Stuck, &mut cache], 0);
        assert_eq!(evicted.bytes, 100);
        assert_eq!(ledger.budgeted(), 0);
    }

    #[test]
    fn a_pressure_class_eviction_takes_the_current_draws_entries_too() {
        let mut ledger = MemoryLedger::new(None);
        let mut cache = Entries(MemoryClass::Cache, Vec::new());
        let mut transient = Entries(MemoryClass::Transient, Vec::new());
        let charge = ledger.charge(MemoryHolderKind::Paths, MemoryClass::Cache, 100);
        cache.1.push((ledger.tick(), charge));
        let charge = ledger.charge(MemoryHolderKind::Buffers, MemoryClass::Transient, 50);
        transient.1.push((ledger.tick(), charge));
        let evicted = evict_class(
            &mut ledger,
            &mut [&mut cache, &mut transient],
            MemoryClass::Transient,
        );
        assert_eq!(evicted.bytes, 50);
        assert_eq!(ledger.class_bytes(MemoryClass::Cache), 100);
        assert_eq!(ledger.class_bytes(MemoryClass::Transient), 0);
    }
}
