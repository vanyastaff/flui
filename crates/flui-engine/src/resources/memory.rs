//! The engine's one book of memory (ADR-0461).
//!
//! Every byte the engine keeps is counted here in one of four
//! [`MemoryClass`]es, and one budget bounds them together: the ledger evicts
//! the cache and transient classes in one order across every holder
//! (transient before cache, the entry the oldest draw used first, never one
//! the current draw used) until the whole fits.
//!
//! A holder keeps its own running count of what it holds, which it changes
//! when it makes or evicts an entry, and the ledger reads every holder's
//! count wherever it is read ([`MemoryLedger::measure`]): it keeps no copy
//! that could lag. What a holder cannot count is charged here as a
//! [`Charge`]: a window's retained images and an offscreen slot's target,
//! and the bytes of every GPU object a holder dropped while submitted work
//! may still read it, retired until that submission completes.
//!
//! The ledger is a plain value the owner thread keeps in
//! [`GpuResources`](crate::resources::GpuResources). A [`Charge`] is a token
//! handed back through [`MemoryLedger::release`], or through
//! [`MemoryLedger::retire`] while submitted work may still read the object.
//! Nothing releases on drop: a lost charge stays counted and shows in every
//! report, where a release of memory that is still alive would hide it.

use flui_foundation::{EngineMemory, MemoryHolderKind};

use crate::device::domain::SubmissionSerial;

/// One mebibyte.
const MIB: u64 = 1024 * 1024;

/// The least budget the windows derive, whatever they show: what the device can spare.
///
/// The kind of the device stands for its memory, whose size wgpu does not tell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct BudgetFloor(u64);

impl BudgetFloor {
    /// A phone or a tablet, whose GPU shares the memory every application lives in. Android's own
    /// renderer keeps to twelve images of the screen, which are 119 MiB of 1080 by 2400.
    const HANDHELD: Self = Self(128 * MIB);
    /// A GPU inside a computer's memory, one that draws on the processor and one that does not say
    /// what it is: Skia's default.
    const SHARED: Self = Self(256 * MIB);
    /// A card with memory of its own, gigabytes of it that nothing but drawing takes.
    const DISCRETE: Self = Self(512 * MIB);

    /// The floor on a device of `device_type`.
    pub(crate) const fn on(device_type: wgpu::DeviceType) -> Self {
        Self::of(
            device_type,
            cfg!(any(target_os = "android", target_os = "ios")),
        )
    }

    const fn of(device_type: wgpu::DeviceType, is_handheld: bool) -> Self {
        match device_type {
            _ if is_handheld => Self::HANDHELD,
            wgpu::DeviceType::DiscreteGpu => Self::DISCRETE,
            _ => Self::SHARED,
        }
    }

    /// The floor in bytes.
    pub(crate) const fn bytes(self) -> u64 {
        self.0
    }
}

/// How many images of a shown window's size the window-derived budget allows.
const IMAGES_PER_WINDOW: u64 = 12;

/// How many budgets, counted from [`BudgetFloor::SHARED`] on every device, the
/// engine's whole memory may reach before an allocation the open frame asks for
/// is refused with a typed error.
///
/// The budget is twelve images of each shown window; a frame whose working
/// set passes forty-eight of them (1 GiB where the windows ask for little) is a
/// degenerate scene, nested masks or filters over the whole window, and refusing
/// its frame is what the device's 256 MiB prepared cap did before, scaled to the
/// windows so that a 4K float window is never refused.
pub(crate) const HARD_LIMIT_BUDGETS: u64 = 4;

/// Which part of the budget a charge's bytes take, and whether the ledger
/// may evict them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MemoryClass {
    /// Read by the open frame: counted, never evicted.
    Pinned,
    /// Reused by a later frame and rebuilt at a cost when evicted.
    Cache,
    /// Only saves an allocation: the first evicted.
    Transient,
    /// Each window's single retained image and each offscreen slot's target:
    /// counted, released by its window or slot (ADR-0464 §1).
    Retained,
}

impl MemoryClass {
    const ALL: [Self; 4] = [Self::Pinned, Self::Cache, Self::Transient, Self::Retained];

    const fn index(self) -> usize {
        match self {
            Self::Pinned => 0,
            Self::Cache => 1,
            Self::Transient => 2,
            Self::Retained => 3,
        }
    }
}

/// The bytes of one object a holder cannot count itself, charged to a
/// [`MemoryLedger`].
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

/// What one eviction step released. A kept recording over an evicted image
/// or glyph is not dropped with it: the entry's generation tells its next
/// splice (ADR-0461 §3).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct EvictionResult {
    pub(crate) bytes: u64,
}

impl std::ops::AddAssign for EvictionResult {
    fn add_assign(&mut self, rhs: Self) {
        self.bytes = self.bytes.saturating_add(rhs.bytes);
    }
}

/// The bytes of the GPU objects a holder dropped since it last reported,
/// by class: submitted work may still read them, so the ledger retires them
/// at the holder's next report.
#[derive(Debug, Default)]
pub(crate) struct DroppedBytes([u64; 4]);

impl DroppedBytes {
    /// Notes `bytes` of `class` dropped.
    pub(crate) fn add(&mut self, class: MemoryClass, bytes: u64) {
        let slot = &mut self.0[class.index()];
        *slot = slot.saturating_add(bytes);
    }

    /// Takes the bytes of `class` noted so far.
    pub(crate) fn take(&mut self, class: MemoryClass) -> u64 {
        std::mem::take(&mut self.0[class.index()])
    }

    /// The bytes noted so far, of every class.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn total(&self) -> u64 {
        self.0.iter().sum()
    }
}

/// What the holders tell the ledger at one reading: the bytes each keeps,
/// and the GPU objects each dropped.
#[derive(Debug)]
pub(crate) struct HolderReport<'a> {
    ledger: &'a mut MemoryLedger,
}

impl HolderReport<'_> {
    /// `holder` keeps `bytes` of `class` now.
    pub(crate) fn held(&mut self, holder: MemoryHolderKind, class: MemoryClass, bytes: u64) {
        let slot = &mut self.ledger.held.0[kind_index(holder)][class.index()];
        *slot = slot.saturating_add(bytes);
    }

    /// `holder` dropped `dropped` since its last report: each class is
    /// retired until the last submission the ledger saw completes.
    pub(crate) fn dropped(&mut self, holder: MemoryHolderKind, dropped: &mut DroppedBytes) {
        self.ledger.retire_dropped(holder, dropped);
    }
}

/// The bytes the holders reported at one reading, by holder and class.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct HeldBytes([[u64; 4]; MemoryHolderKind::COUNT]);

impl HeldBytes {
    /// The bytes of every holder and class.
    fn total(&self) -> u64 {
        self.0
            .as_flattened()
            .iter()
            .fold(0, |total, bytes| total.saturating_add(*bytes))
    }

    /// Adds every holder's bytes to `memory`.
    fn add_into(&self, memory: &mut EngineMemory) {
        for (kind, classes) in MemoryHolderKind::ALL.into_iter().zip(&self.0) {
            let mut bytes = memory.holder(kind);
            for class in MemoryClass::ALL {
                let held = classes[class.index()];
                add_class(memory, class, held);
                bytes = bytes.saturating_add(held);
            }
            *memory = memory.with_holder(kind, bytes);
        }
    }
}

/// Where `kind` stands in [`MemoryHolderKind::ALL`].
fn kind_index(kind: MemoryHolderKind) -> usize {
    MemoryHolderKind::ALL
        .iter()
        .position(|held| *held == kind)
        .expect("BUG: every holder kind is listed in ALL")
}

/// A holder whose entries the ledger counts and its one order evicts.
pub(crate) trait MemoryHolder {
    /// Reports the bytes it keeps now, from its own running counts, and the
    /// GPU objects it dropped since its last report.
    fn report(&mut self, report: &mut HolderReport<'_>);

    /// A draw begins at `now`: the entries it uses are stamped with it.
    fn begin_draw(&mut self, now: DrawTick) {
        let _ = now;
    }

    /// The tick of its oldest entry of `class` last used before `now`;
    /// `None` when it holds none.
    fn oldest(&self, class: MemoryClass, now: DrawTick) -> Option<DrawTick>;

    /// Evicts its entries of `class` last used before `before`, oldest
    /// first, until `need` bytes are released or none that old is left.
    fn evict_oldest(&mut self, class: MemoryClass, before: DrawTick, need: u64) -> EvictionResult;

    /// How many draws an entry of `class` stays after its last use though a
    /// frame's budget asks for its bytes; the host's notice of memory
    /// pressure takes it all the same.
    fn spares(&self, class: MemoryClass) -> u64 {
        let _ = class;
        0
    }

    /// How many draws an entry of `class` may go unused before the memory
    /// pass evicts it whatever the budget; `None` keeps it until the budget
    /// needs it.
    fn max_age(&self, class: MemoryClass) -> Option<u64> {
        let _ = class;
        None
    }
}

/// The engine's book of memory: the charges no holder counts itself, the
/// budget, the draw tick entries are aged by, and the submission the
/// holders' dropped objects wait on. A ledger is a device's ([`Self::on`]):
/// only a test makes one without.
#[derive(Debug)]
pub(crate) struct MemoryLedger {
    /// The charges: retained images, offscreen targets and retiring bytes.
    charged: EngineMemory,
    explicit_budget: Option<u64>,
    floor: BudgetFloor,
    window_budget: u64,
    tick: DrawTick,
    /// Charges of objects that submitted work may still read, each released
    /// once the submission it waits on completes.
    retiring: Vec<(SubmissionSerial, Charge)>,
    /// The bytes of [`Self::retiring`].
    retiring_bytes: u64,
    /// The offscreen slots' targets, which their context reports.
    offscreen: Option<Charge>,
    /// The last submission the device admitted, as of the last sweep.
    last_submitted: SubmissionSerial,
    /// The last submission the device completed, as of the last sweep.
    last_completed: SubmissionSerial,
    /// The whole as of the last [`Self::measure`].
    measured: u64,
    /// What the holders reported at the last [`Self::measure`].
    held: HeldBytes,
    /// The bytes [`Self::admit`] let the open frame ask for since then.
    admitted: u64,
    /// The bytes [`Self::admit_spare`] let the open frame make since then.
    spared: u64,
    /// The most bytes past the budget the current draw held.
    overrun: u64,
    /// The most bytes the whole held once the budget was held before a list, and how often it was.
    #[cfg(test)]
    held_peak: (u64, u64),
}

#[cfg(test)]
impl Default for MemoryLedger {
    fn default() -> Self {
        Self::new(None)
    }
}

#[cfg(test)]
impl MemoryLedger {
    /// An empty ledger of no device, whose budget is `explicit` when given.
    pub(crate) fn new(explicit: Option<u64>) -> Self {
        Self::empty(BudgetFloor::SHARED, explicit)
    }

    /// Notes the bytes left once the budget was held before a list.
    pub(crate) fn note_held(&mut self, held: u64) {
        self.held_peak.0 = self.held_peak.0.max(held);
        self.held_peak.1 += 1;
    }

    /// The most bytes noted since the last call, and how many were.
    #[cfg(feature = "testing")]
    pub(crate) fn take_held_peak(&mut self) -> (u64, u64) {
        std::mem::take(&mut self.held_peak)
    }

    /// The charged bytes of `class`: what no holder counts itself.
    pub(crate) fn class_bytes(&self, class: MemoryClass) -> u64 {
        class_of(&self.charged, class)
    }
}

impl MemoryLedger {
    /// An empty ledger of `device`, whose budget is `explicit` when given and otherwise the larger
    /// of the shown windows' share and what a device of its kind can spare.
    pub(crate) fn on(device: &wgpu::Device, explicit: Option<u64>) -> Self {
        Self::empty(BudgetFloor::on(device.adapter_info().device_type), explicit)
    }

    fn empty(floor: BudgetFloor, explicit_budget: Option<u64>) -> Self {
        Self {
            charged: EngineMemory::default(),
            explicit_budget,
            floor,
            window_budget: 0,
            tick: DrawTick::default(),
            retiring: Vec::new(),
            retiring_bytes: 0,
            offscreen: None,
            last_submitted: SubmissionSerial::default(),
            last_completed: SubmissionSerial::default(),
            measured: 0,
            held: HeldBytes::default(),
            admitted: 0,
            spared: 0,
            overrun: 0,
            #[cfg(test)]
            held_peak: (0, 0),
        }
    }

    /// Charges `bytes` of `holder` in `class`.
    pub(crate) fn charge(
        &mut self,
        holder: MemoryHolderKind,
        class: MemoryClass,
        bytes: u64,
    ) -> Charge {
        add_to(&mut self.charged, holder, class, bytes);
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
        subtract_from(&mut self.charged, charge.holder, charge.class, charge.bytes);
    }

    /// Releases `charge` once submission `after` completes: work submitted
    /// until then may still read its object, so its bytes stay counted.
    pub(crate) fn retire(&mut self, charge: Charge, after: SubmissionSerial) {
        self.retiring_bytes = self.retiring_bytes.saturating_add(charge.bytes);
        if let Some((serial, last)) = self.retiring.last_mut()
            && *serial == after
            && last.holder == charge.holder
            && last.class == charge.class
        {
            last.bytes = last.bytes.saturating_add(charge.bytes);
            return;
        }
        self.retiring.push((after, charge));
    }

    /// Retires `dropped`, the GPU objects `holder` let go of, until the last
    /// submission the ledger saw completes; when every submission it saw has
    /// completed, nothing reads them and nothing is charged.
    pub(crate) fn retire_dropped(&mut self, holder: MemoryHolderKind, dropped: &mut DroppedBytes) {
        let idle = self.last_submitted <= self.last_completed;
        for class in MemoryClass::ALL {
            let bytes = std::mem::take(&mut dropped.0[class.index()]);
            if bytes > 0 && !idle {
                let charge = self.charge(holder, class, bytes);
                let after = self.last_submitted;
                self.retire(charge, after);
            }
        }
    }

    /// Releases every retired charge whose submission is at or before
    /// `completed`, and notes `submitted`, the last submission the device
    /// admitted, for the objects the holders drop from now on.
    pub(crate) fn sweep(&mut self, completed: SubmissionSerial, submitted: SubmissionSerial) {
        self.last_submitted = self.last_submitted.max(submitted);
        self.last_completed = self.last_completed.max(completed);
        let mut index = 0;
        while index < self.retiring.len() {
            if self.retiring[index].0 <= completed {
                let (_, charge) = self.retiring.swap_remove(index);
                self.retiring_bytes = self.retiring_bytes.saturating_sub(charge.bytes);
                self.release(charge);
            } else {
                index += 1;
            }
        }
        if self.retiring.is_empty() {
            self.retiring.shrink_to_fit();
        }
    }

    /// Sets `charge` to `bytes`.
    pub(crate) fn resize(&mut self, charge: &mut Charge, bytes: u64) {
        subtract_from(&mut self.charged, charge.holder, charge.class, charge.bytes);
        add_to(&mut self.charged, charge.holder, charge.class, bytes);
        charge.bytes = bytes;
    }

    /// The current draw tick.
    pub(crate) fn tick(&self) -> DrawTick {
        self.tick
    }

    /// A draw turn begins: entries used from now on are newer than every
    /// entry used before, and the overrun counts again from nothing.
    pub(crate) fn advance_tick(&mut self) {
        self.tick = self.tick.next();
        self.overrun = 0;
    }

    /// The bound on the four classes together: the application's, or the
    /// larger of the device's [`BudgetFloor`] and the shown windows' share.
    pub(crate) fn budget(&self) -> u64 {
        self.explicit_budget
            .unwrap_or_else(|| self.window_budget.max(self.floor.bytes()))
    }

    /// The whole past which an allocation the open frame asks for is
    /// refused: [`HARD_LIMIT_BUDGETS`] times the application's budget, or times the larger of
    /// [`BudgetFloor::SHARED`] and the windows' share.
    ///
    /// The kind of the device moves the budget and not this: a card may keep
    /// more between frames, and one frame may ask for the same on any device.
    pub(crate) fn hard_limit(&self) -> u64 {
        self.explicit_budget
            .unwrap_or_else(|| self.window_budget.max(BudgetFloor::SHARED.bytes()))
            .saturating_mul(HARD_LIMIT_BUDGETS)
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

    /// What the shown windows derive of the budget, for a test to read.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) const fn window_budget(&self) -> u64 {
        self.window_budget
    }

    /// The offscreen slots' targets hold `bytes` now: what they dropped since
    /// the last call retires until the last submission, which may read it,
    /// completes.
    pub(crate) fn hold_offscreen_targets(&mut self, bytes: u64) {
        let held = self.offscreen.as_ref().map_or(0, |charge| charge.bytes);
        if held == bytes {
            return;
        }
        let mut charge = self.offscreen.take().unwrap_or_else(|| {
            self.charge(MemoryHolderKind::OffscreenTargets, MemoryClass::Retained, 0)
        });
        if bytes < held {
            let dropped = self.charge(
                MemoryHolderKind::OffscreenTargets,
                MemoryClass::Retained,
                held - bytes,
            );
            let after = self.last_submitted;
            self.retire(dropped, after);
        }
        self.resize(&mut charge, bytes);
        self.offscreen = Some(charge);
    }

    /// Reads every holder's count and adds the charges: the engine's memory
    /// now. The GPU objects the holders dropped since their last report are
    /// retired here.
    pub(crate) fn measure(&mut self, holders: &mut [&mut dyn MemoryHolder]) -> EngineMemory {
        let _ = self.read(holders);
        self.snapshot()
    }

    /// Reads the holders as [`Self::measure`] does and answers the bytes the
    /// budget bounds: the whole without the retired charges, which no
    /// eviction can hurry. It runs before each list a frame records,
    /// so it builds no report.
    pub(crate) fn read(&mut self, holders: &mut [&mut dyn MemoryHolder]) -> u64 {
        self.held = HeldBytes::default();
        let mut report = HolderReport { ledger: self };
        for holder in holders.iter_mut() {
            holder.report(&mut report);
        }
        self.measured = self.charged.total().saturating_add(self.held.total());
        self.admitted = 0;
        self.spared = 0;
        self.measured.saturating_sub(self.retiring_bytes)
    }

    /// The charges and what the holders reported at the last
    /// [`Self::measure`], without asking them again: a report of a ledger
    /// whose holders are out of reach.
    pub(crate) fn snapshot(&self) -> EngineMemory {
        let mut memory = self.charged;
        self.held.add_into(&mut memory);
        memory.budget = self.budget();
        memory.overrun = self.overrun;
        memory
    }

    /// Lets the open frame make `bytes` for `resource`, or refuses its frame
    /// when the engine's whole would pass [`Self::hard_limit`]. Below the
    /// limit nothing the frame needs is refused.
    pub(crate) fn admit(&mut self, resource: &'static str, bytes: u64) -> crate::error::Result<()> {
        let requested = self
            .measured
            .saturating_add(self.admitted)
            .saturating_add(bytes);
        let limit = self.hard_limit();
        if requested > limit {
            return Err(crate::error::Error::PreparedResourceLimit {
                resource,
                requested: usize::try_from(requested).unwrap_or(usize::MAX),
                limit: usize::try_from(limit).unwrap_or(usize::MAX),
            });
        }
        self.admitted = self.admitted.saturating_add(bytes);
        Ok(())
    }

    /// Lets the open frame make `bytes` it can do without, where they fit under
    /// the hard limit beside the rest, and answers whether it may. The next such
    /// request is weighed with them and [`Self::admit`] is not: the frame can
    /// pass the limit by what it was spared, and has what it cannot do without.
    #[must_use]
    pub(crate) fn admit_spare(&mut self, bytes: u64) -> bool {
        let spared = self.spared.saturating_add(bytes);
        let fits = self.has_room(spared);
        if fits {
            self.spared = spared;
        }
        fits
    }

    /// Whether [`Self::admit`] would let the open frame make `bytes`.
    pub(crate) fn has_room(&self, bytes: u64) -> bool {
        let whole = self.measured.saturating_add(self.admitted);
        whole.saturating_add(bytes) <= self.hard_limit()
    }

    /// Notes that `held` bytes stayed after the order evicted all it could
    /// without the current draw's entries.
    pub(crate) fn note_overrun(&mut self, held: u64) {
        self.overrun = self.overrun.max(held.saturating_sub(self.budget()));
    }

    /// Takes out of a painter dropped after a panic the ledger that survives
    /// it: its charges, the retiring ones of every class included, the budget
    /// and the tick. The painter's holders go with it, and what they last
    /// reported retires until the last submission, which may read their
    /// objects, completes.
    pub(crate) fn take_survivor(&mut self) -> Self {
        let left = Self::empty(self.floor, self.explicit_budget);
        std::mem::replace(self, left).survivor()
    }

    fn survivor(mut self) -> Self {
        let held = std::mem::take(&mut self.held);
        let after = self.last_submitted;
        for (kind, classes) in MemoryHolderKind::ALL.into_iter().zip(held.0) {
            for class in MemoryClass::ALL {
                let bytes = classes[class.index()];
                if bytes > 0 {
                    let charge = self.charge(kind, class, bytes);
                    self.retire(charge, after);
                }
            }
        }
        Self {
            measured: 0,
            admitted: 0,
            spared: 0,
            overrun: 0,
            #[cfg(test)]
            held_peak: (0, 0),
            ..self
        }
    }
}

#[cfg(test)]
fn class_of(memory: &EngineMemory, class: MemoryClass) -> u64 {
    match class {
        MemoryClass::Pinned => memory.pinned,
        MemoryClass::Cache => memory.cache,
        MemoryClass::Transient => memory.transient,
        MemoryClass::Retained => memory.retained,
    }
}

fn add_class(memory: &mut EngineMemory, class: MemoryClass, bytes: u64) {
    let slot = match class {
        MemoryClass::Pinned => &mut memory.pinned,
        MemoryClass::Cache => &mut memory.cache,
        MemoryClass::Transient => &mut memory.transient,
        MemoryClass::Retained => &mut memory.retained,
    };
    *slot = slot.saturating_add(bytes);
}

fn add_to(memory: &mut EngineMemory, holder: MemoryHolderKind, class: MemoryClass, bytes: u64) {
    add_class(memory, class, bytes);
    *memory = memory.with_holder(holder, memory.holder(holder).saturating_add(bytes));
}

fn subtract_from(
    memory: &mut EngineMemory,
    holder: MemoryHolderKind,
    class: MemoryClass,
    bytes: u64,
) {
    let slot = match class {
        MemoryClass::Pinned => &mut memory.pinned,
        MemoryClass::Cache => &mut memory.cache,
        MemoryClass::Transient => &mut memory.transient,
        MemoryClass::Retained => &mut memory.retained,
    };
    debug_assert!(*slot >= bytes, "BUG: a {class:?} charge released twice");
    *slot = slot.saturating_sub(bytes);
    *memory = memory.with_holder(holder, memory.holder(holder).saturating_sub(bytes));
}

/// Evicts across `holders` in the ledger's one order until the bytes still
/// held, the retiring ones aside, are at most `target`: transient before
/// cache, and within a class the entry the oldest draw used first, never
/// one the current draw used, nor one its holder still
/// [spares](MemoryHolder::spares). An eviction of texels a kept recording
/// samples leaves the recording: its next splice finds the entry's
/// generation changed and records again (ADR-0461 §3). Stops when no holder
/// has an entry left to evict.
pub(crate) fn evict_to(
    ledger: &mut MemoryLedger,
    holders: &mut [&mut dyn MemoryHolder],
    target: u64,
) -> EvictionResult {
    evict_in_order(ledger, holders, target, |holder, class| {
        holder.spares(class)
    })
}

/// [`evict_to`] for the host's notice of memory pressure, between frames:
/// what the holders spare from a frame's budget goes too.
pub(crate) fn evict_under_pressure(
    ledger: &mut MemoryLedger,
    holders: &mut [&mut dyn MemoryHolder],
    target: u64,
) -> EvictionResult {
    evict_in_order(ledger, holders, target, |_, _| 0)
}

fn evict_in_order(
    ledger: &mut MemoryLedger,
    holders: &mut [&mut dyn MemoryHolder],
    target: u64,
    spared: impl Fn(&dyn MemoryHolder, MemoryClass) -> u64,
) -> EvictionResult {
    debug_assert!(
        holders.len() <= 64,
        "BUG: more holders than the stall mask has bits"
    );
    let mut eviction_result = EvictionResult::default();
    let now = ledger.tick();
    for class in [MemoryClass::Transient, MemoryClass::Cache] {
        // The holders that reported an entry they then could not evict: a
        // second try would answer the same, so the order goes on without them.
        let mut stalled = 0_u64;
        loop {
            let held = ledger.read(holders);
            if held <= target {
                break;
            }
            let oldest = holders
                .iter()
                .enumerate()
                .filter(|(index, _)| stalled & (1 << index) == 0)
                .filter_map(|(index, holder)| {
                    let before = now.before(spared(&**holder, class));
                    let tick = holder.oldest(class, now)?;
                    (tick < before).then_some((tick, index))
                })
                .min();
            let Some((tick, index)) = oldest else {
                break;
            };
            let step = holders[index].evict_oldest(class, tick.next(), held - target);
            if step.bytes == 0 {
                stalled |= 1 << index;
            }
            eviction_result += step;
        }
    }
    eviction_result
}

/// Evicts every entry each holder keeps past its age.
pub(crate) fn evict_aged(
    ledger: &MemoryLedger,
    holders: &mut [&mut dyn MemoryHolder],
) -> EvictionResult {
    let mut eviction_result = EvictionResult::default();
    let now = ledger.tick();
    for holder in holders.iter_mut() {
        for class in [MemoryClass::Transient, MemoryClass::Cache] {
            let Some(age) = holder.max_age(class) else {
                continue;
            };
            eviction_result += holder.evict_oldest(class, now.before(age), u64::MAX);
        }
    }
    eviction_result
}

/// Evicts every entry of `class` each holder keeps, the current draw's
/// included: the pressure levels, called between frames, after the last
/// submit.
pub(crate) fn evict_class(
    ledger: &MemoryLedger,
    holders: &mut [&mut dyn MemoryHolder],
    class: MemoryClass,
) -> EvictionResult {
    let mut eviction_result = EvictionResult::default();
    let after = ledger.tick().next();
    for holder in holders.iter_mut() {
        eviction_result += holder.evict_oldest(class, after, u64::MAX);
    }
    eviction_result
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
        ledger.sweep(SubmissionSerial::new(2), SubmissionSerial::new(3));
        assert_eq!(ledger.class_bytes(MemoryClass::Retained), 4096);
        ledger.sweep(SubmissionSerial::new(3), SubmissionSerial::new(3));
        assert_eq!(ledger.class_bytes(MemoryClass::Retained), 0);
        assert_eq!(
            ledger.snapshot().holder(MemoryHolderKind::RetainedImages),
            0
        );
    }

    #[test]
    fn the_budget_is_the_applications_or_the_larger_of_the_floor_and_the_windows() {
        let mut ledger = MemoryLedger::new(None);
        assert_eq!(ledger.budget(), BudgetFloor::SHARED.bytes());
        // A 4K window of eight-byte pixels: 3840 * 2160 * 8 * 12 bytes.
        ledger.set_window_budget([(3840, 2160, 8)]);
        assert_eq!(ledger.budget(), 3840 * 2160 * 8 * 12);
        ledger.set_window_budget([(100, 100, 4)]);
        assert_eq!(ledger.budget(), BudgetFloor::SHARED.bytes());
        ledger.set_explicit_budget(Some(MIB));
        assert_eq!(ledger.budget(), MIB);
        assert_eq!(ledger.snapshot().budget, MIB);
        assert_eq!(ledger.hard_limit(), 4 * MIB);
    }

    /// What a device can spare follows its kind, and a window that asks for more still gets it.
    ///
    /// Red-check: leave the floor of the device's kind out of `budget` and a card of
    /// its own memory gets the shared one.
    /// ```diff
    /// src/resources/memory.rs
    /// -            .unwrap_or_else(|| self.window_budget.max(self.floor.bytes()))
    /// +            .unwrap_or_else(|| self.window_budget.max(BudgetFloor::SHARED.bytes()))
    /// ```
    #[test]
    fn the_floor_of_the_budget_follows_the_kind_of_the_device() {
        use wgpu::DeviceType::{Cpu, DiscreteGpu, IntegratedGpu, Other, VirtualGpu};
        let on = |device_type, is_handheld| {
            let floor = BudgetFloor::of(device_type, is_handheld);
            let mut ledger = MemoryLedger {
                floor,
                ..MemoryLedger::default()
            };
            let spared = ledger.budget();
            assert_eq!(
                ledger.hard_limit(),
                1024 * MIB,
                "a frame may ask for as much on any"
            );
            ledger.set_window_budget([(3840, 2160, 8)]);
            assert_eq!(ledger.budget(), spared.max(3840 * 2160 * 8 * 12));
            spared / MIB
        };
        assert_eq!(on(DiscreteGpu, false), 512);
        assert_eq!(on(DiscreteGpu, true), 128, "whatever its driver says");
        for device_type in [IntegratedGpu, VirtualGpu, Cpu, Other] {
            assert_eq!(on(device_type, false), 256, "{device_type:?}");
            assert_eq!(on(device_type, true), 128, "{device_type:?}, in a hand");
        }
    }

    /// A holder of entries `(tick, bytes)` of one class, under `kind`; its
    /// evictions are GPU objects when `gpu`, which the ledger retires.
    struct Holder {
        class: MemoryClass,
        kind: MemoryHolderKind,
        gpu: bool,
        entries: Vec<(DrawTick, u64)>,
        dropped: DroppedBytes,
    }

    impl Holder {
        fn new(class: MemoryClass, kind: MemoryHolderKind) -> Self {
            Self {
                class,
                kind,
                gpu: false,
                entries: Vec::new(),
                dropped: DroppedBytes::default(),
            }
        }
    }

    impl MemoryHolder for Holder {
        fn report(&mut self, report: &mut HolderReport<'_>) {
            let held = self.entries.iter().map(|(_, bytes)| bytes).sum();
            report.held(self.kind, self.class, held);
            report.dropped(self.kind, &mut self.dropped);
        }

        fn oldest(&self, class: MemoryClass, now: DrawTick) -> Option<DrawTick> {
            (class == self.class)
                .then(|| {
                    self.entries
                        .iter()
                        .map(|(tick, _)| *tick)
                        .filter(|t| *t < now)
                        .min()
                })
                .flatten()
        }

        fn evict_oldest(
            &mut self,
            class: MemoryClass,
            before: DrawTick,
            need: u64,
        ) -> EvictionResult {
            let mut eviction_result = EvictionResult::default();
            if class != self.class {
                return eviction_result;
            }
            self.entries.sort_by_key(|(tick, _)| *tick);
            while eviction_result.bytes < need
                && self.entries.first().is_some_and(|(t, _)| *t < before)
            {
                let (_, bytes) = self.entries.remove(0);
                eviction_result.bytes += bytes;
                if self.gpu {
                    self.dropped.add(self.class, bytes);
                }
            }
            eviction_result
        }
    }

    #[test]
    fn a_read_counts_every_holder_and_leaves_out_what_is_retired() {
        let mut ledger = MemoryLedger::new(None);
        let _window = ledger.charge(
            MemoryHolderKind::RetainedImages,
            MemoryClass::Retained,
            1000,
        );
        let retired = ledger.charge(
            MemoryHolderKind::RetainedImages,
            MemoryClass::Retained,
            4096,
        );
        ledger.retire(retired, SubmissionSerial::new(3));
        let mut paths = Holder::new(MemoryClass::Cache, MemoryHolderKind::Paths);
        let mut images = Holder::new(MemoryClass::Retained, MemoryHolderKind::RetainedImages);
        let mut buffers = Holder::new(MemoryClass::Transient, MemoryHolderKind::Buffers);
        paths.entries.push((DrawTick(0), 100));
        images.entries.push((DrawTick(0), 20));
        buffers.entries.push((DrawTick(0), 3));
        for _ in 0..2 {
            let holders: &mut [&mut dyn MemoryHolder] =
                &mut [&mut paths, &mut images, &mut buffers];
            assert_eq!(ledger.read(holders), 1123);
        }

        let memory = ledger.snapshot();
        assert_eq!(memory.total(), 1123 + 4096);
        assert_eq!(
            (memory.cache, memory.retained, memory.transient),
            (100, 1000 + 4096 + 20, 3)
        );
        assert_eq!(memory.holder(MemoryHolderKind::Paths), 100);
        assert_eq!(
            memory.holder(MemoryHolderKind::RetainedImages),
            1000 + 4096 + 20,
            "a holder's charges and its own bytes are one figure"
        );
        assert_eq!(memory.holder(MemoryHolderKind::Buffers), 3);
    }

    #[test]
    fn eviction_takes_transient_before_cache_and_the_oldest_first() {
        let mut ledger = MemoryLedger::new(Some(300));
        let mut cache = Holder::new(MemoryClass::Cache, MemoryHolderKind::Paths);
        let mut transient = Holder::new(MemoryClass::Transient, MemoryHolderKind::Buffers);
        for tick in 0..3 {
            cache.entries.push((DrawTick(tick), 100));
            transient.entries.push((DrawTick(5 + tick), 100));
            ledger.advance_tick();
        }
        // Every entry is older than the current tick; 600 bytes over a 300 budget.
        for _ in 0..5 {
            ledger.advance_tick();
        }
        let eviction_result = evict_to(&mut ledger, &mut [&mut cache, &mut transient], 300);
        assert_eq!(eviction_result.bytes, 300);
        assert!(transient.entries.is_empty(), "transient goes first");
        assert_eq!(cache.entries.len(), 3);
        let eviction_result = evict_to(&mut ledger, &mut [&mut cache, &mut transient], 100);
        assert_eq!(eviction_result.bytes, 200);
        assert_eq!(cache.entries.len(), 1);
        assert_eq!(
            cache.entries[0].0,
            DrawTick(2),
            "the oldest cache entries go first"
        );
    }

    #[test]
    fn eviction_never_takes_an_entry_the_current_draw_used() {
        let mut ledger = MemoryLedger::new(Some(0));
        let mut cache = Holder::new(MemoryClass::Cache, MemoryHolderKind::Paths);
        cache.entries.push((ledger.tick(), 100));
        let eviction_result = evict_to(&mut ledger, &mut [&mut cache], 0);
        assert_eq!(eviction_result, EvictionResult::default());
        assert_eq!(ledger.measure(&mut [&mut cache]).total(), 100);
    }

    /// A holder that reports an old entry and evicts nothing.
    struct Stuck;

    impl MemoryHolder for Stuck {
        fn report(&mut self, _report: &mut HolderReport<'_>) {}

        fn oldest(&self, class: MemoryClass, _now: DrawTick) -> Option<DrawTick> {
            (class == MemoryClass::Cache).then_some(DrawTick(0))
        }

        fn evict_oldest(
            &mut self,
            _class: MemoryClass,
            _before: DrawTick,
            _need: u64,
        ) -> EvictionResult {
            EvictionResult::default()
        }
    }

    #[test]
    fn a_holder_that_evicts_nothing_leaves_the_order_to_the_others() {
        let mut ledger = MemoryLedger::new(Some(0));
        let mut cache = Holder::new(MemoryClass::Cache, MemoryHolderKind::Paths);
        cache.entries.push((DrawTick(1), 100));
        ledger.advance_tick();
        ledger.advance_tick();
        // `Stuck` reports the oldest entry, tick 0, and gives back nothing.
        let eviction_result = evict_to(&mut ledger, &mut [&mut Stuck, &mut cache], 0);
        assert_eq!(eviction_result.bytes, 100);
        assert_eq!(ledger.measure(&mut [&mut Stuck, &mut cache]).total(), 0);
    }

    #[test]
    fn a_pressure_class_eviction_takes_the_current_draws_entries_too() {
        let mut ledger = MemoryLedger::new(None);
        let mut cache = Holder::new(MemoryClass::Cache, MemoryHolderKind::Paths);
        let mut transient = Holder::new(MemoryClass::Transient, MemoryHolderKind::Buffers);
        cache.entries.push((ledger.tick(), 100));
        transient.entries.push((ledger.tick(), 50));
        let eviction_result = evict_class(
            &ledger,
            &mut [&mut cache, &mut transient],
            MemoryClass::Transient,
        );
        assert_eq!(eviction_result.bytes, 50);
        let memory = ledger.measure(&mut [&mut cache, &mut transient]);
        assert_eq!((memory.cache, memory.transient), (100, 0));
    }

    /// Pinned and retained bytes take their part of the budget: the order
    /// evicts the caches until the whole fits.
    ///
    /// Red-check: bound only cache and transient bytes, and the cache keeps all 300
    /// bytes beside the 250 pinned ones.
    /// ```diff
    /// src/resources/memory.rs
    /// -        self.measured.saturating_sub(self.retiring_bytes)
    /// +        let whole = self.snapshot();
    /// +        whole.cache.saturating_add(whole.transient)
    /// ```
    #[test]
    fn pinned_and_retained_bytes_leave_the_caches_less_room() {
        let mut ledger = MemoryLedger::new(Some(400));
        let mut cache = Holder::new(MemoryClass::Cache, MemoryHolderKind::Images);
        let mut pinned = Holder::new(MemoryClass::Pinned, MemoryHolderKind::LayerTextures);
        cache
            .entries
            .extend([(DrawTick(0), 100), (DrawTick(1), 100), (DrawTick(2), 100)]);
        pinned.entries.push((DrawTick(0), 200));
        let retained = ledger.charge(MemoryHolderKind::RetainedImages, MemoryClass::Retained, 50);
        for _ in 0..3 {
            ledger.advance_tick();
        }
        let eviction_result = evict_to(&mut ledger, &mut [&mut cache, &mut pinned], 400);
        assert_eq!(
            eviction_result.bytes, 200,
            "the cache gives room for the pinned and retained"
        );
        let memory = ledger.measure(&mut [&mut cache, &mut pinned]);
        assert_eq!(
            (memory.cache, memory.pinned, memory.retained),
            (100, 200, 50)
        );
        ledger.release(retained);
    }

    /// A GPU object a holder evicts stays counted until the submission that
    /// may read it completes, and the order counts it on its way out rather
    /// than evicting more for it.
    ///
    /// Red-check: release the dropped bytes at the report, and the evicted texture is
    /// no longer counted before the submission completes; count the retiring bytes
    /// against the target, and the order evicts every entry.
    /// ```diff
    /// src/resources/memory.rs
    /// -            if bytes > 0 && !idle {
    /// +            if false {
    /// ```
    /// ```diff
    /// src/resources/memory.rs
    /// -        self.measured.saturating_sub(self.retiring_bytes)
    /// +        self.measured
    /// ```
    #[test]
    fn an_evicted_gpu_object_stays_counted_until_its_submission_completes() {
        let mut ledger = MemoryLedger::new(Some(100));
        ledger.sweep(SubmissionSerial::default(), SubmissionSerial::new(7));
        let mut pool = Holder::new(MemoryClass::Transient, MemoryHolderKind::LayerTextures);
        pool.gpu = true;
        pool.entries
            .extend([(DrawTick(0), 100), (DrawTick(1), 100)]);
        ledger.advance_tick();
        ledger.advance_tick();
        let eviction_result = evict_to(&mut ledger, &mut [&mut pool], 100);
        assert_eq!(
            eviction_result.bytes, 100,
            "one entry goes, the other stays"
        );
        assert_eq!(pool.entries.len(), 1);
        let memory = ledger.measure(&mut [&mut pool]);
        assert_eq!(
            (
                memory.transient,
                memory.holder(MemoryHolderKind::LayerTextures)
            ),
            (200, 200),
            "the evicted texture is counted until submission 7 completes"
        );
        ledger.sweep(SubmissionSerial::new(6), SubmissionSerial::new(7));
        assert_eq!(ledger.measure(&mut [&mut pool]).transient, 200);
        ledger.sweep(SubmissionSerial::new(7), SubmissionSerial::new(7));
        assert_eq!(ledger.measure(&mut [&mut pool]).transient, 100);
    }

    /// A painter dropped after a panic takes its holders along: what they
    /// last reported retires with the submissions that may read it.
    ///
    /// Red-check: let `survivor` drop the held bytes, and the snapshot reads 0 while
    /// submission 2 is in flight.
    /// ```diff
    /// src/resources/memory.rs
    ///                  let bytes = classes[class.index()];
    /// -                if bytes > 0 {
    /// +                if false {
    /// ```
    #[test]
    fn the_survivor_of_a_panicked_painter_retires_what_its_holders_held() {
        let mut ledger = MemoryLedger::new(None);
        ledger.sweep(SubmissionSerial::default(), SubmissionSerial::new(2));
        let mut pool = Holder::new(MemoryClass::Transient, MemoryHolderKind::Buffers);
        pool.entries.push((DrawTick(0), 64));
        let _ = ledger.measure(&mut [&mut pool]);
        drop(pool);
        ledger.admit("a target", 1).expect("fits");
        assert!(ledger.admit_spare(1));
        let mut survivor = ledger.take_survivor();
        assert!(
            survivor.has_room(survivor.hard_limit()) && survivor.admit_spare(survivor.hard_limit()),
            "what the painter made went with it"
        );
        assert_eq!(survivor.snapshot().holder(MemoryHolderKind::Buffers), 64);
        survivor.sweep(SubmissionSerial::new(2), SubmissionSerial::new(2));
        assert_eq!(survivor.snapshot().total(), 0);
    }

    #[test]
    fn the_whole_past_the_hard_limit_refuses_the_frame() {
        let mut ledger = MemoryLedger::new(Some(100));
        assert!(ledger.admit("layer targets", 300).is_ok());
        assert!(ledger.admit("layer targets", 100).is_ok());
        assert!(matches!(
            ledger.admit("layer targets", 1),
            Err(crate::error::Error::PreparedResourceLimit {
                requested: 401,
                limit: 400,
                ..
            })
        ));
    }
}
