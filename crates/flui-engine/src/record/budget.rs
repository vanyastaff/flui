//! Bounds requested `DrawSegment` arena capacity and live element count only.
//! Allocator slack, `DrawItem` metadata, caches, and tessellator output are excluded,
//! and so is the replay copy of a supersampled path ([`RecordingBudget::replaying`]):
//! the path was charged when it was recorded.

use crate::record::command_ir::RecordError;

/// Single-thread recording quota owned directly by the active `DrawSegment`
/// (`Send + Sync` value type with zero atomics and zero locks).
#[derive(Debug, Clone)]
pub(crate) struct RecordingBudget {
    used_bytes: usize,
    used_elements: usize,
    error: Option<RecordError>,
    bytes: usize,
    elements: usize,
}

impl RecordingBudget {
    #[must_use]
    pub(crate) fn new(bytes: usize, elements: usize) -> Self {
        Self {
            used_bytes: 0,
            used_elements: 0,
            error: None,
            bytes,
            elements,
        }
    }

    #[must_use]
    pub(crate) fn default_frame() -> Self {
        Self::new(128 * 1024 * 1024, 1_000_000)
    }

    /// The budget of a replay-side copy of content a recording charged
    /// already: it admits whatever the copy holds and fails only with the
    /// recording's own failure, `recorded`.
    #[must_use]
    pub(crate) fn replaying(recorded: Option<RecordError>) -> Self {
        Self {
            error: recorded,
            ..Self::new(usize::MAX, usize::MAX)
        }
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

    pub(crate) fn record_error(&mut self, error: RecordError) {
        if self.error.is_none() {
            self.error = Some(error);
        }
    }

    pub(crate) fn adopt_error_from(&mut self, child: &Self) {
        if self.error.is_none()
            && let Some(err) = &child.error
        {
            self.error = Some(err.clone());
        }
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
    }

    fn allocation_failed(&mut self) {
        self.record_error(RecordError::Limit {
            resource: "recorded arena allocation",
            requested: usize::MAX,
            limit: self.bytes,
        });
    }
}

#[derive(Debug, Clone)]
pub(crate) struct BudgetVec<T> {
    values: Vec<T>,
    charged_bytes: usize,
    charged_elements: usize,
}

impl<T> BudgetVec<T> {
    #[must_use]
    pub(crate) fn new() -> Self {
        Self {
            values: Vec::new(),
            charged_bytes: 0,
            charged_elements: 0,
        }
    }

    #[must_use]
    pub(crate) fn unbounded_capacity(capacity: usize) -> Self {
        Self {
            values: Vec::with_capacity(capacity),
            charged_bytes: 0,
            charged_elements: 0,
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

    /// Unbudgeted push for replay-side scratch buffers (`GpuReplay::texture_batch`).
    pub(crate) fn push_unbounded(&mut self, value: T) {
        self.values.push(value);
    }

    pub(crate) fn extend_from_slice(&mut self, budget: &mut RecordingBudget, values: &[T])
    where
        T: Clone,
    {
        if self.admit(budget, values.len()) {
            self.values.extend_from_slice(values);
        }
    }

    pub(crate) fn extend<I: IntoIterator<Item = T>>(
        &mut self,
        budget: &mut RecordingBudget,
        values: I,
    ) {
        let mut values = values.into_iter();
        let (lower, upper) = values.size_hint();
        if upper == Some(lower) {
            if !self.admit(budget, lower) {
                return;
            }
            self.values.extend(values.by_ref().take(lower));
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

    /// Clear elements while retaining heap capacity for reuse under `budget`.
    /// Oversized arenas (> 512 KiB) are shrunk so transient spikes do not pin memory.
    pub(crate) fn reset_with_budget(&mut self, budget: &mut RecordingBudget) {
        self.values.clear();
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
    }

    /// Clear elements while keeping retained heap capacity (shrinks oversized
    /// buffers > 512 KiB), returning the retained byte capacity to charge on
    /// the reset frame budget.
    pub(crate) fn clear_for_new_frame(&mut self) -> usize {
        self.values.clear();
        self.charged_elements = 0;
        let element_size = std::mem::size_of::<T>();
        const MAX_RETAINED_BYTES: usize = 512 * 1024;
        if let Some(raw_max) = MAX_RETAINED_BYTES.checked_div(element_size) {
            let max_cap = raw_max.max(16);
            if self.values.capacity() > max_cap {
                self.values.shrink_to(max_cap);
            }
        }
        self.charged_bytes = self.values.capacity().saturating_mul(element_size);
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
}
