//! Bounds requested DrawSegment arena capacity and live element count only.
//! Allocator slack, DrawItem metadata, caches, and tessellator output are excluded.
use crate::record::command_ir::RecordError;
use std::sync::{
    Arc, OnceLock,
    atomic::{AtomicUsize, Ordering},
};

// Recording has one mutator per painter. Immutable segments may cross threads,
// so atomic counters preserve Send without a lock in draw admission. The sticky
// diagnostic is initialized only on rejection, never on the successful hot path.
#[derive(Debug)]
pub(crate) struct RecordingBudget {
    used_bytes: AtomicUsize,
    used_elements: AtomicUsize,
    clip_work: AtomicUsize,
    effect_work: AtomicUsize,
    error: OnceLock<RecordError>,
    bytes: usize,
    elements: usize,
}
impl RecordingBudget {
    pub(crate) fn new(bytes: usize, elements: usize) -> Arc<Self> {
        Arc::new(Self {
            used_bytes: AtomicUsize::new(0),
            used_elements: AtomicUsize::new(0),
            clip_work: AtomicUsize::new(0),
            effect_work: AtomicUsize::new(0),
            error: OnceLock::new(),
            bytes,
            elements,
        })
    }
    pub(crate) fn default_frame() -> Arc<Self> {
        Self::new(128 * 1024 * 1024, 1_000_000)
    }
    pub(crate) fn error(&self) -> Option<RecordError> {
        self.error.get().cloned()
    }
    pub(crate) fn record_error(&self, error: RecordError) {
        let _ = self.error.set(error);
    }
    pub(crate) fn charge_elements(&self, elements: usize) -> bool {
        if self.error.get().is_some() {
            return false;
        }
        if elements == 0 {
            return true;
        }
        let prev = self.used_elements.fetch_add(elements, Ordering::Relaxed);
        match prev.checked_add(elements) {
            Some(next) if next <= self.elements => true,
            _ => {
                self.used_elements.fetch_sub(elements, Ordering::Relaxed);
                let _ = self.error.set(RecordError::Limit {
                    resource: "recorded arena live elements",
                    requested: prev.saturating_add(elements),
                    limit: self.elements,
                });
                false
            }
        }
    }
    pub(crate) fn charge(&self, bytes: usize, elements: usize) -> bool {
        if bytes == 0 {
            return self.charge_elements(elements);
        }
        if self.error.get().is_some() {
            return false;
        }
        if let Err(used) =
            self.used_bytes
                .try_update(Ordering::Relaxed, Ordering::Relaxed, |used| {
                    used.checked_add(bytes).filter(|next| *next <= self.bytes)
                })
        {
            let _ = self.error.set(RecordError::Limit {
                resource: "recorded arena requested capacity bytes",
                requested: used.saturating_add(bytes),
                limit: self.bytes,
            });
            return false;
        }
        if let Err(used) =
            self.used_elements
                .try_update(Ordering::Relaxed, Ordering::Relaxed, |used| {
                    used.checked_add(elements)
                        .filter(|next| *next <= self.elements)
                })
        {
            self.used_bytes.fetch_sub(bytes, Ordering::Relaxed);
            let _ = self.error.set(RecordError::Limit {
                resource: "recorded arena live elements",
                requested: used.saturating_add(elements),
                limit: self.elements,
            });
            return false;
        }
        true
    }
    /// Charges retained buffer capacity against `self.bytes` without latching
    /// `self.error` if the new budget is tighter than the retained allocation.
    pub(crate) fn try_charge_retained_bytes(&self, bytes: usize) -> bool {
        if self.error.get().is_some() {
            return false;
        }
        self.used_bytes
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |used| {
                used.checked_add(bytes).filter(|next| *next <= self.bytes)
            })
            .is_ok()
    }
    /// Work is cumulative for a frame: restore and dropping masks do not refund it.
    pub(crate) fn admit_clip_work(&self, work: usize) -> crate::error::Result<()> {
        const LIMIT: usize = 1_000_000_000;
        self.clip_work
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |used| {
                used.checked_add(work).filter(|next| *next <= LIMIT)
            })
            .map(|_| ())
            .map_err(|used| crate::error::Error::PreparedResourceLimit {
                resource: "cumulative clip membership work",
                requested: used.saturating_add(work),
                limit: LIMIT,
            })
    }
    /// Bound cumulative texture sampling work before encoding filter passes.
    pub(crate) fn admit_effect_work(&self, work: usize) -> crate::error::Result<()> {
        const LIMIT: usize = 1_000_000_000;
        self.effect_work
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |used| {
                used.checked_add(work).filter(|next| *next <= LIMIT)
            })
            .map(|_| ())
            .map_err(|used| crate::error::Error::PreparedResourceLimit {
                resource: "cumulative effect sampling work",
                requested: used.saturating_add(work),
                limit: LIMIT,
            })
    }
    fn available_bytes(&self) -> usize {
        self.bytes
            .saturating_sub(self.used_bytes.load(Ordering::Relaxed))
    }
    pub(crate) fn release(&self, bytes: usize, elements: usize) {
        self.used_bytes.fetch_sub(bytes, Ordering::Relaxed);
        self.used_elements.fetch_sub(elements, Ordering::Relaxed);
    }
    /// Reset cumulative per-frame work and element counters when this budget is
    /// exclusively owned by a single segment being recycled for a new frame.
    pub(crate) fn reset_for_new_frame(&self) {
        self.used_elements.store(0, Ordering::Relaxed);
        self.clip_work.store(0, Ordering::Relaxed);
        self.effect_work.store(0, Ordering::Relaxed);
    }
    fn allocation_failed(&self) {
        let _ = self.error.set(RecordError::Limit {
            resource: "recorded arena allocation",
            requested: usize::MAX,
            limit: self.bytes,
        });
    }
}

#[derive(Debug)]
pub(crate) struct BudgetVec<T> {
    values: Vec<T>,
    budget: Option<Arc<RecordingBudget>>,
    charged_bytes: usize,
    charged_elements: usize,
}
impl<T> BudgetVec<T> {
    pub(crate) fn new() -> Self {
        Self {
            values: Vec::new(),
            budget: None,
            charged_bytes: 0,
            charged_elements: 0,
        }
    }
    pub(crate) fn with_budget(budget: &Arc<RecordingBudget>) -> Self {
        Self {
            budget: Some(Arc::clone(budget)),
            values: Vec::new(),
            charged_bytes: 0,
            charged_elements: 0,
        }
    }
    pub(crate) fn unbounded_capacity(capacity: usize) -> Self {
        Self {
            values: Vec::with_capacity(capacity),
            budget: None,
            charged_bytes: 0,
            charged_elements: 0,
        }
    }
    fn admit(&mut self, count: usize) -> bool {
        let Some(budget) = &self.budget else {
            return true;
        };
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
    pub(crate) fn push(&mut self, value: T) {
        if self.admit(1) {
            self.values.push(value);
        }
    }
    pub(crate) fn extend_from_slice(&mut self, values: &[T])
    where
        T: Clone,
    {
        if self.admit(values.len()) {
            self.values.extend_from_slice(values);
        }
    }
    pub(crate) fn has_failed(&self) -> bool {
        self.budget.as_ref().is_some_and(|b| b.error().is_some())
    }
    pub(crate) fn clear(&mut self) {
        self.values.clear();
        if let Some(budget) = &self.budget {
            budget.release(0, self.charged_elements);
        }
        self.charged_elements = 0;
    }

    pub(crate) fn truncate(&mut self, len: usize) {
        if len < self.values.len() {
            let removed = self.values.len() - len;
            self.values.truncate(len);
            if let Some(budget) = &self.budget {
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
                budget.release(released_bytes, removed);
                self.charged_elements = self.charged_elements.saturating_sub(removed);
            }
        }
    }

    /// Clear elements while retaining heap capacity for reuse under `budget`.
    /// Oversized arenas (> 512 KiB) are shrunk so transient spikes do not pin memory.
    pub(crate) fn reset_with_budget(&mut self, budget: &Arc<RecordingBudget>) {
        self.values.clear();
        if let Some(old_budget) = &self.budget {
            old_budget.release(self.charged_bytes, self.charged_elements);
        }
        self.charged_bytes = 0;
        self.charged_elements = 0;

        let element_size = std::mem::size_of::<T>();
        const MAX_RETAINED_BYTES: usize = 512 * 1024;
        if let Some(raw_max) = MAX_RETAINED_BYTES.checked_div(element_size) {
            let max_cap = raw_max.max(16);
            if self.values.capacity() > max_cap {
                self.values.shrink_to(max_cap);
            }
            let cap_bytes = self.values.capacity().saturating_mul(element_size);
            if cap_bytes > 0 {
                if budget.try_charge_retained_bytes(cap_bytes) {
                    self.charged_bytes = cap_bytes;
                } else {
                    self.values = Vec::new();
                }
            }
        }
        self.budget = Some(Arc::clone(budget));
    }

    /// Clear elements while keeping the existing `Arc<RecordingBudget>` and
    /// retained heap capacity (shrinks oversized buffers > 512 KiB).
    pub(crate) fn clear_for_new_frame_same_budget(&mut self) {
        self.values.clear();
        self.charged_elements = 0;
        let element_size = std::mem::size_of::<T>();
        const MAX_RETAINED_BYTES: usize = 512 * 1024;
        if let Some(raw_max) = MAX_RETAINED_BYTES.checked_div(element_size) {
            let max_cap = raw_max.max(16);
            if self.values.capacity() > max_cap {
                self.values.shrink_to(max_cap);
                let new_bytes = self.values.capacity().saturating_mul(element_size);
                if new_bytes < self.charged_bytes {
                    if let Some(budget) = &self.budget {
                        budget.release(self.charged_bytes - new_bytes, 0);
                    }
                    self.charged_bytes = new_bytes;
                }
            }
        }
    }
}
impl<T> Default for BudgetVec<T> {
    fn default() -> Self {
        Self::new()
    }
}
impl<T: Clone> Clone for BudgetVec<T> {
    fn clone(&self) -> Self {
        let mut cloned = self
            .budget
            .as_ref()
            .map_or_else(Self::new, Self::with_budget);
        cloned.extend_from_slice(&self.values);
        cloned
    }
}
impl<T> Extend<T> for BudgetVec<T> {
    fn extend<I: IntoIterator<Item = T>>(&mut self, values: I) {
        let mut values = values.into_iter();
        let (lower, upper) = values.size_hint();
        if upper == Some(lower) {
            if !self.admit(lower) {
                return;
            }
            // Size hints are not a trusted length contract: cap the admitted
            // batch and account any unexpected trailing elements individually.
            self.values.extend(values.by_ref().take(lower));
        }
        // Unknown-length sources remain bounded; exact-size tessellation/index
        // iterators above charge and reserve once for their whole batch.
        for value in values {
            if self.has_failed() {
                break;
            }
            self.push(value);
        }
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
impl<T> Drop for BudgetVec<T> {
    fn drop(&mut self) {
        if (self.charged_bytes != 0 || self.charged_elements != 0)
            && let Some(budget) = &self.budget
        {
            budget.release(self.charged_bytes, self.charged_elements);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncate_handles_unbudgeted_and_budgeted_vecs_and_shrinks_oversized_spikes() {
        // 1. Unbudgeted `BudgetVec`: `charged_elements` stays 0, so `truncate` must not underflow.
        let mut unbudgeted = BudgetVec::<u64>::new();
        for idx in 0..8_u64 {
            unbudgeted.push(idx);
        }
        assert_eq!(unbudgeted.len(), 8);
        unbudgeted.truncate(3);
        assert_eq!(&*unbudgeted, &[0, 1, 2]);
        unbudgeted.truncate(0);
        assert!(unbudgeted.is_empty());

        // 2. Budgeted `BudgetVec`: `truncate` releases element quota so subsequent pushes succeed.
        let small_budget = RecordingBudget::new(64 * 1024, 5);
        let mut budgeted = BudgetVec::<u64>::with_budget(&small_budget);
        for idx in 0..4_u64 {
            budgeted.push(idx);
        }
        assert_eq!(budgeted.len(), 4);
        budgeted.truncate(1);
        assert_eq!(budgeted.len(), 1);
        assert!(small_budget.error().is_none());
        for idx in 10..14_u64 {
            budgeted.push(idx);
        }
        assert!(small_budget.error().is_none());
        assert_eq!(&*budgeted, &[0, 10, 11, 12, 13]);

        // 3. Oversized transient capacity (> 512 KiB) shrinks on rollback so sibling arenas can allocate.
        let spike_budget = RecordingBudget::new(2 * 1024 * 1024, 100_000);
        let mut spike = BudgetVec::<[u8; 256]>::with_budget(&spike_budget);
        for _ in 0..6_000 {
            spike.push([0_u8; 256]);
        }
        assert_eq!(spike.len(), 6_000);
        spike.truncate(0);
        assert!(spike.is_empty());

        let mut sibling = BudgetVec::<[u8; 256]>::with_budget(&spike_budget);
        for _ in 0..4_000 {
            sibling.push([1_u8; 256]);
        }
        assert!(
            spike_budget.error().is_none(),
            "oversized rollback must release transient byte capacity above 512 KiB"
        );
        assert_eq!(sibling.len(), 4_000);
    }
}
