//! Bounds requested `DrawSegment` arena capacity and live element count only.
//! Allocator slack, `DrawItem` metadata, caches, and tessellator output are excluded.

use crate::record::command_ir::RecordError;

/// Single-thread recording quota owned directly by the active `DrawSegment`
/// (`Send + Sync` value type with zero atomics and zero locks).
#[derive(Debug, Clone)]
pub(crate) struct RecordingBudget {
    used_bytes: usize,
    used_elements: usize,
    error: Option<RecordError>,
    /// Where a layer-local error goes while a chunk or an effect's entry
    /// records (ADR-0463 §1): never into `error`, whose first failure every
    /// later charge refuses, so a fault of one list leaves its siblings free
    /// to record.
    faults: FaultSlot,
    bytes: usize,
    elements: usize,
}

/// What a [`RecordingBudget`] has charged: requested arena capacity in bytes
/// and live elements.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Charges {
    pub(crate) bytes: usize,
    pub(crate) elements: usize,
}

impl Charges {
    /// What is left of these without `earlier`.
    pub(crate) fn since(self, earlier: Self) -> Self {
        Self {
            bytes: self.bytes.saturating_sub(earlier.bytes),
            elements: self.elements.saturating_sub(earlier.elements),
        }
    }
}

/// The fault of an open [`crate::painter::ChunkScope`]: its kind and, when
/// an unregistered external texture caused it, that texture's id so the
/// registry can owe its bounds to the slot's damage tracker once the texture
/// registers (ADR-0463 §3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ScopeFault {
    pub(crate) kind: flui_foundation::LayerFault,
    pub(crate) missing_texture: Option<flui_painting::paint::TextureId>,
}

/// The fault slot of an open [`crate::painter::ChunkScope`], carried by
/// every segment the scope's recording branches off, so a fault raised in a
/// layer's segment reaches the scope that owns it.
#[derive(Debug, Clone)]
enum FaultSlot {
    /// No scope is open: a layer-local error is the frame's.
    Closed,
    /// A scope is open and nothing of it has faulted.
    Open,
    /// The scope's first fault.
    Held(ScopeFault),
}

impl RecordingBudget {
    #[must_use]
    pub(crate) fn new(bytes: usize, elements: usize) -> Self {
        Self {
            used_bytes: 0,
            used_elements: 0,
            error: None,
            faults: FaultSlot::Closed,
            bytes,
            elements,
        }
    }

    #[must_use]
    pub(crate) fn default_frame() -> Self {
        Self::new(128 * 1024 * 1024, 1_000_000)
    }

    /// Live elements charged so far.
    #[cfg(all(test, feature = "testing"))]
    #[must_use]
    pub(crate) const fn used_elements(&self) -> usize {
        self.used_elements
    }

    #[must_use]
    pub(crate) fn error(&self) -> Option<RecordError> {
        self.error.clone()
    }

    #[must_use]
    pub(crate) fn has_failed(&self) -> bool {
        self.error.is_some()
    }

    /// Keeps `error` as the first failure of the frame, or, while a scope's
    /// fault slot is open and `error` is a fault of the layer being recorded
    /// ([`RecordError::scope`]), as the scope's first fault: the frame's
    /// latch never sees it, not even until the scope closes.
    pub(crate) fn record_error(&mut self, error: RecordError) {
        if let crate::record::fault::ErrorScope::Layer(kind) = error.scope() {
            match self.faults {
                FaultSlot::Open => {
                    tracing::debug!(?error, "a recording scope left out for its own fault");
                    let missing_texture = match &error {
                        RecordError::External(crate::error::ExternalTextureError::Unknown {
                            id,
                        }) => Some(flui_painting::paint::TextureId::new(*id)),
                        _ => None,
                    };
                    self.faults = FaultSlot::Held(ScopeFault {
                        kind,
                        missing_texture,
                    });
                    return;
                }
                FaultSlot::Held(_) => return,
                FaultSlot::Closed => {}
            }
        }
        if self.error.is_none() {
            self.error = Some(error);
        }
    }

    /// Takes `child`'s first failure, and its scope's first fault, when this
    /// budget holds neither: a layer's segment hands
    /// both back to the segment it branched off.
    pub(crate) fn adopt_error_from(&mut self, child: &Self) {
        if self.error.is_none()
            && let Some(err) = &child.error
        {
            self.error = Some(err.clone());
        }
        if let (FaultSlot::Open, FaultSlot::Held(fault)) = (&self.faults, &child.faults) {
            self.faults = FaultSlot::Held(*fault);
        }
    }

    /// Opens the fault slot a [`crate::painter::ChunkScope`] owns.
    pub(crate) fn open_faults(&mut self) {
        debug_assert!(
            matches!(self.faults, FaultSlot::Closed),
            "BUG: a chunk scope opened inside another"
        );
        self.faults = FaultSlot::Open;
    }

    /// Closes the fault slot and answers the first fault it held.
    pub(crate) fn close_faults(&mut self) -> Option<ScopeFault> {
        match std::mem::replace(&mut self.faults, FaultSlot::Closed) {
            FaultSlot::Held(fault) => Some(fault),
            FaultSlot::Closed | FaultSlot::Open => None,
        }
    }

    /// Whether the open scope has faulted: its list records nothing more.
    pub(crate) fn has_fault(&self) -> bool {
        matches!(self.faults, FaultSlot::Held(_))
    }

    /// Whether half of the elements a frame may record are free after `elements` more: what has a
    /// shorter form takes the longer one only then.
    pub(crate) const fn has_half_left_after(&self, elements: usize) -> bool {
        self.used_elements.saturating_add(elements) <= self.elements / 2
    }

    /// The bytes and elements charged so far, which a scope's rewind gives
    /// back to.
    pub(crate) fn charges(&self) -> Charges {
        Charges {
            bytes: self.used_bytes,
            elements: self.used_elements,
        }
    }

    /// Sets the charges to `to`, keeping the first failure and the fault
    /// slot: a closed layer hands on what it charged beside all before it, and a scope's rewind gives
    /// back what everything recorded since it began charged, the layers in it included.
    pub(crate) fn set_charges(&mut self, to: Charges) {
        self.used_bytes = to.bytes;
        self.used_elements = to.elements;
    }

    pub(crate) fn charge_elements(&mut self, elements: usize) -> bool {
        if self.error.is_some() {
            return false;
        }
        if elements == 0 {
            return true;
        }
        match self.used_elements.checked_add(elements) {
            Some(next) if next <= self.elements => {
                self.used_elements = next;
                true
            }
            _ => {
                self.record_error(RecordError::Limit {
                    resource: "recorded arena live elements",
                    requested: self.used_elements.saturating_add(elements),
                    limit: self.elements,
                });
                false
            }
        }
    }

    /// Whether `elements` more live elements fit, without charging them: a
    /// caller checks a count before it builds what the count describes. When
    /// they do not fit the recording fails with a `Limit` on `resource`.
    pub(crate) fn admits_elements(&mut self, resource: &'static str, elements: usize) -> bool {
        if self.error.is_some() {
            return false;
        }
        if self
            .used_elements
            .checked_add(elements)
            .is_some_and(|next| next <= self.elements)
        {
            return true;
        }
        self.record_error(RecordError::Limit {
            resource,
            requested: self.used_elements.saturating_add(elements),
            limit: self.elements,
        });
        false
    }

    pub(crate) fn charge(&mut self, bytes: usize, elements: usize) -> bool {
        if bytes == 0 {
            return self.charge_elements(elements);
        }
        if self.error.is_some() {
            return false;
        }
        let Some(next_bytes) = self
            .used_bytes
            .checked_add(bytes)
            .filter(|&next| next <= self.bytes)
        else {
            self.record_error(RecordError::Limit {
                resource: "recorded arena requested capacity bytes",
                requested: self.used_bytes.saturating_add(bytes),
                limit: self.bytes,
            });
            return false;
        };
        let Some(next_elements) = self
            .used_elements
            .checked_add(elements)
            .filter(|&next| next <= self.elements)
        else {
            self.record_error(RecordError::Limit {
                resource: "recorded arena live elements",
                requested: self.used_elements.saturating_add(elements),
                limit: self.elements,
            });
            return false;
        };
        self.used_bytes = next_bytes;
        self.used_elements = next_elements;
        true
    }

    /// Charges retained buffer capacity against `self.bytes` without latching
    /// `self.error` if the new budget is tighter than the retained allocation.
    pub(crate) fn try_charge_retained_bytes(&mut self, bytes: usize) -> bool {
        if self.error.is_some() {
            return false;
        }
        let Some(next) = self
            .used_bytes
            .checked_add(bytes)
            .filter(|&next| next <= self.bytes)
        else {
            return false;
        };
        self.used_bytes = next;
        true
    }

    fn available_bytes(&self) -> usize {
        self.bytes.saturating_sub(self.used_bytes)
    }

    pub(crate) fn release(&mut self, bytes: usize, elements: usize) {
        self.used_bytes = self.used_bytes.saturating_sub(bytes);
        self.used_elements = self.used_elements.saturating_sub(elements);
    }

    /// Reset per-frame element counters while setting `used_bytes` to the
    /// surviving segment's retained byte capacity.
    pub(crate) fn reset_for_new_frame(&mut self, retained_bytes: usize) {
        self.used_bytes = retained_bytes;
        self.used_elements = 0;
        self.error = None;
        self.faults = FaultSlot::Closed;
    }

    fn allocation_failed(&mut self) {
        self.record_error(RecordError::Limit {
            resource: "recorded arena allocation",
            requested: usize::MAX,
            limit: self.bytes,
        });
    }
}

/// Working-set byte threshold above which idle arenas shrink after
/// [`SHRINK_HYSTERESIS_FRAMES`] consecutive low-usage frames.
const SOFT_RETAINED_BYTES: usize = 512 * 1024;

/// Hard byte ceiling above which transient spikes shrink immediately on frame
/// reset so one-off huge frames never pin tens of megabytes.
const HARD_RETAINED_BYTES: usize = 4 * 1024 * 1024;

/// Consecutive frames using at most [`SOFT_RETAINED_BYTES`] before shrinking
/// an arena that grew past the soft threshold, matching `UniformPool`.
const SHRINK_HYSTERESIS_FRAMES: u16 = 120;

#[derive(Debug, Clone)]
pub(crate) struct BudgetVec<T> {
    values: Vec<T>,
    charged_bytes: usize,
    charged_elements: usize,
    low_usage_frames: u16,
}

impl<T> BudgetVec<T> {
    #[must_use]
    pub(crate) fn new() -> Self {
        Self {
            values: Vec::new(),
            charged_bytes: 0,
            charged_elements: 0,
            low_usage_frames: 0,
        }
    }

    #[must_use]
    pub(crate) fn unbounded_capacity(capacity: usize) -> Self {
        Self {
            values: Vec::with_capacity(capacity),
            charged_bytes: 0,
            charged_elements: 0,
            low_usage_frames: 0,
        }
    }

    #[must_use]
    pub(crate) fn charged_footprint(&self) -> (usize, usize) {
        (self.charged_bytes, self.charged_elements)
    }

    fn admit(&mut self, budget: &mut RecordingBudget, count: usize) -> bool {
        let len = self.values.len();
        let Some(new_len) = len.checked_add(count) else {
            budget.allocation_failed();
            return false;
        };
        let capacity = self.values.capacity();
        if new_len <= capacity {
            if !budget.charge_elements(count) {
                return false;
            }
            self.charged_elements += count;
            return true;
        }
        // Geometric growth avoids reallocating/copying on every append. Clamp the
        // requested capacity to the currently available shared payload allowance.
        let element_size = std::mem::size_of::<T>();
        let min_initial = if element_size <= 64 { 16 } else { 8 };
        let desired = capacity.saturating_mul(2).max(new_len).max(min_initial);
        let available_elements = budget
            .available_bytes()
            .checked_div(element_size)
            .unwrap_or(usize::MAX);
        let affordable = capacity.saturating_add(available_elements);
        let target = desired.min(affordable).max(new_len);
        let extra = target.saturating_sub(capacity);
        let Some(bytes) = extra.checked_mul(element_size) else {
            budget.allocation_failed();
            return false;
        };
        if !budget.charge(bytes, count) {
            return false;
        }
        if extra > 0 && self.values.try_reserve_exact(target - len).is_err() {
            budget.release(bytes, count);
            budget.allocation_failed();
            return false;
        }
        self.charged_bytes += bytes;
        self.charged_elements += count;
        true
    }

    pub(crate) fn push(&mut self, budget: &mut RecordingBudget, value: T) {
        if self.admit(budget, 1) {
            self.values.push(value);
        }
    }

    /// Unbudgeted push, for the scratch of replay and for the quads a lowering adds, whose operations
    /// recording charged.
    pub(crate) fn push_unbounded(&mut self, value: T) {
        self.values.push(value);
    }

    /// [`Self::push_unbounded`] of each of `values`, for elements recording charged elsewhere.
    pub(crate) fn extend_unbounded(&mut self, values: impl IntoIterator<Item = T>) {
        self.values.extend(values);
    }

    /// Takes back what [`Self::push_unbounded`] added past `len`.
    pub(crate) fn truncate_unbounded(&mut self, len: usize) {
        self.values.truncate(len);
    }

    #[inline]
    pub(crate) fn extend_from_slice(&mut self, budget: &mut RecordingBudget, values: &[T])
    where
        T: Clone,
    {
        if !values.is_empty() && self.admit(budget, values.len()) {
            self.values.extend_from_slice(values);
        }
    }

    #[inline]
    pub(crate) fn extend<I: IntoIterator<Item = T>>(
        &mut self,
        budget: &mut RecordingBudget,
        values: I,
    ) {
        let values = values.into_iter();
        let (lower, upper) = values.size_hint();
        if upper == Some(lower) {
            // A chunk spliced from the cache offers every arena what it holds of it, mostly nothing.
            if lower == 0 {
                return;
            }
            if !self.admit(budget, lower) {
                return;
            }
            // Passing `values` by value (rather than `by_ref()`) preserves
            // `TrustedLen` for slice/map iterators so `Vec::extend` writes into
            // the pre-admitted buffer without per-element capacity checks.
            self.values.extend(values.take(lower));
            return;
        }
        for value in values {
            if budget.has_failed() {
                break;
            }
            self.push(budget, value);
        }
    }

    /// Unbudgeted clear for replay-side scratch buffers.
    pub(crate) fn clear_unbounded(&mut self) {
        self.values.clear();
        self.charged_elements = 0;
    }

    pub(crate) fn truncate(&mut self, budget: &mut RecordingBudget, len: usize) {
        if len < self.values.len() {
            let removed = self.values.len() - len;
            self.values.truncate(len);
            let element_size = std::mem::size_of::<T>();
            const MAX_RETAINED_BYTES: usize = 512 * 1024;
            let mut released_bytes = 0;
            if let Some(raw_max) = MAX_RETAINED_BYTES.checked_div(element_size) {
                let max_cap = raw_max.max(16).max(len);
                if self.values.capacity() > max_cap {
                    self.values.shrink_to(max_cap);
                    let new_bytes = self.values.capacity().saturating_mul(element_size);
                    if new_bytes < self.charged_bytes {
                        released_bytes = self.charged_bytes - new_bytes;
                        self.charged_bytes = new_bytes;
                    }
                }
            }
            let released_elems = removed.min(self.charged_elements);
            budget.release(released_bytes, released_elems);
            self.charged_elements -= released_elems;
        }
    }

    #[inline]
    fn trim_retained_capacity(&mut self, used_bytes: usize) {
        let element_size = std::mem::size_of::<T>();
        if element_size == 0 {
            return;
        }
        let soft_cap = (SOFT_RETAINED_BYTES / element_size).max(16);
        if self.values.capacity() <= soft_cap {
            self.low_usage_frames = 0;
            return;
        }
        self.trim_oversized_capacity(used_bytes, element_size, soft_cap);
    }

    #[cold]
    #[inline(never)]
    fn trim_oversized_capacity(&mut self, used_bytes: usize, element_size: usize, soft_cap: usize) {
        let hard_cap = (HARD_RETAINED_BYTES / element_size).max(soft_cap);
        if self.values.capacity() > hard_cap {
            self.values.shrink_to(hard_cap);
        }
        if self.values.capacity() > soft_cap {
            if used_bytes <= SOFT_RETAINED_BYTES {
                self.low_usage_frames = self.low_usage_frames.saturating_add(1);
                if self.low_usage_frames >= SHRINK_HYSTERESIS_FRAMES {
                    self.values.shrink_to(soft_cap);
                    self.low_usage_frames = 0;
                }
            } else {
                self.low_usage_frames = 0;
            }
        } else {
            self.low_usage_frames = 0;
        }
    }

    /// Clear elements while retaining heap capacity for reuse under `budget`.
    /// Arenas above [`HARD_RETAINED_BYTES`] shrink immediately; arenas between
    /// [`SOFT_RETAINED_BYTES`] and [`HARD_RETAINED_BYTES`] shrink after
    /// [`SHRINK_HYSTERESIS_FRAMES`] low-usage frames to avoid per-frame
    /// shrink/grow thrashing on steady working sets.
    pub(crate) fn reset_with_budget(&mut self, budget: &mut RecordingBudget) {
        let used_bytes = self.values.len().saturating_mul(std::mem::size_of::<T>());
        self.values.clear();
        self.charged_bytes = 0;
        self.charged_elements = 0;

        self.trim_retained_capacity(used_bytes);
        let cap_bytes = self
            .values
            .capacity()
            .saturating_mul(std::mem::size_of::<T>());
        if cap_bytes > 0 {
            if budget.try_charge_retained_bytes(cap_bytes) {
                self.charged_bytes = cap_bytes;
            } else {
                self.values = Vec::new();
                self.low_usage_frames = 0;
            }
        }
    }

    /// Clear elements while keeping retained heap capacity with shrink
    /// hysteresis, returning the retained byte capacity to charge on the reset
    /// frame budget.
    pub(crate) fn clear_for_new_frame(&mut self) -> usize {
        let used_bytes = self.values.len().saturating_mul(std::mem::size_of::<T>());
        self.values.clear();
        self.charged_elements = 0;
        self.trim_retained_capacity(used_bytes);
        self.charged_bytes = self
            .values
            .capacity()
            .saturating_mul(std::mem::size_of::<T>());
        self.charged_bytes
    }
}

impl<T> Default for BudgetVec<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> std::ops::Deref for BudgetVec<T> {
    type Target = [T];
    fn deref(&self) -> &[T] {
        &self.values
    }
}

impl<T> std::ops::DerefMut for BudgetVec<T> {
    fn deref_mut(&mut self) -> &mut [T] {
        &mut self.values
    }
}

impl<'a, T> IntoIterator for &'a BudgetVec<T> {
    type Item = &'a T;
    type IntoIter = std::slice::Iter<'a, T>;
    fn into_iter(self) -> Self::IntoIter {
        self.values.iter()
    }
}

impl<'a, T> IntoIterator for &'a mut BudgetVec<T> {
    type Item = &'a mut T;
    type IntoIter = std::slice::IterMut<'a, T>;
    fn into_iter(self) -> Self::IntoIter {
        self.values.iter_mut()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncate_handles_unbudgeted_and_budgeted_vecs_and_shrinks_oversized_spikes() {
        let mut unbudgeted = BudgetVec::<u64>::new();
        for idx in 0..8_u64 {
            unbudgeted.push_unbounded(idx);
        }
        assert_eq!(unbudgeted.len(), 8);
        let mut dummy = RecordingBudget::default_frame();
        unbudgeted.truncate(&mut dummy, 3);
        assert_eq!(&*unbudgeted, &[0, 1, 2]);
        unbudgeted.truncate(&mut dummy, 0);
        assert!(unbudgeted.is_empty());

        let mut small_budget = RecordingBudget::new(64 * 1024, 5);
        let mut budgeted = BudgetVec::<u64>::new();
        for idx in 0..4_u64 {
            budgeted.push(&mut small_budget, idx);
        }
        assert_eq!(budgeted.len(), 4);
        budgeted.truncate(&mut small_budget, 1);
        assert_eq!(budgeted.len(), 1);
        assert!(small_budget.error().is_none());
        for idx in 10..14_u64 {
            budgeted.push(&mut small_budget, idx);
        }
        assert!(small_budget.error().is_none());
        assert_eq!(&*budgeted, &[0, 10, 11, 12, 13]);

        let mut spike_budget = RecordingBudget::new(2 * 1024 * 1024, 100_000);
        let mut spike = BudgetVec::<[u8; 256]>::new();
        for _ in 0..6_000 {
            spike.push(&mut spike_budget, [0_u8; 256]);
        }
        assert_eq!(spike.len(), 6_000);
        spike.truncate(&mut spike_budget, 0);
        assert!(spike.is_empty());

        let mut sibling = BudgetVec::<[u8; 256]>::new();
        for _ in 0..4_000 {
            sibling.push(&mut spike_budget, [1_u8; 256]);
        }
        assert!(
            spike_budget.error().is_none(),
            "oversized rollback must release transient byte capacity above 512 KiB"
        );
        assert_eq!(sibling.len(), 4_000);
    }

    #[test]
    fn clear_for_new_frame_uses_hysteresis_before_shrinking_active_working_set() {
        let mut budget = RecordingBudget::default_frame();
        let mut arena = BudgetVec::<[u8; 256]>::new();

        // Populate a 768 KiB working set (above SOFT_RETAINED_BYTES = 512 KiB,
        // below HARD_RETAINED_BYTES = 4 MiB).
        let active_elems = (768 * 1024) / 256;
        for _ in 0..active_elems {
            arena.push(&mut budget, [0_u8; 256]);
        }
        let warm_cap = arena.values.capacity();
        assert!(warm_cap * 256 >= 768 * 1024);

        // Steady frames at 768 KiB must retain capacity without shrink/grow thrash.
        for _ in 0..5 {
            let _ = arena.clear_for_new_frame();
            assert_eq!(arena.values.capacity(), warm_cap);
            let mut frame_budget = RecordingBudget::default_frame();
            for _ in 0..active_elems {
                arena.push(&mut frame_budget, [1_u8; 256]);
            }
            assert_eq!(arena.values.capacity(), warm_cap);
        }

        // Finish the last active frame, then run SHRINK_HYSTERESIS_FRAMES
        // consecutive low-usage frames; capacity shrinks back down to
        // SOFT_RETAINED_BYTES.
        let _ = arena.clear_for_new_frame();
        assert_eq!(arena.values.capacity(), warm_cap);
        let soft_cap = SOFT_RETAINED_BYTES / 256;
        for _ in 0..SHRINK_HYSTERESIS_FRAMES {
            let _ = arena.clear_for_new_frame();
        }
        assert!(
            arena.values.capacity() <= soft_cap,
            "idle arena must shrink after hysteresis window (cap={}, soft={soft_cap})",
            arena.values.capacity()
        );
    }
}
