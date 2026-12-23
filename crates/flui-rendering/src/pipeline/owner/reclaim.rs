//! What the owner gives back when the system asks for memory
//! (ADR-0237 decision 9).
//!
//! A queue keeps the room its largest frame grew, so a later frame of that
//! size does not grow it again: a frame that marks every row of a long table
//! leaves its queues that wide for the owner's life. Under memory pressure that
//! room is the easy memory, and the next burst of marks grows it back.

use flui_foundation::memory::MemoryPressureLevel;

use super::PipelineOwner;

impl PipelineOwner {
    /// Gives back memory for `level`: the room the dirty queues grew beyond
    /// the work they hold now, at every level, since a later burst of marks
    /// rebuilds it. Pending work stays queued, so the next frame does what it
    /// would have done.
    ///
    /// Inside a frame phase the queues are being iterated and keep their
    /// room; the next notice frees it.
    pub fn reclaim(&mut self, _level: MemoryPressureLevel) {
        self.scheduler.release_room();
    }

    /// The bytes the dirty queues hold, used or not.
    #[must_use]
    pub fn dirty_queue_room_bytes(&self) -> usize {
        self.scheduler.room_bytes()
    }
}

#[cfg(test)]
mod tests {
    use flui_foundation::RenderId;
    use flui_foundation::memory::MemoryPressureLevel;

    use crate::TextContextHandle;
    use crate::pipeline::{PipelineCell, PipelineOwner};

    fn grown_owner() -> PipelineOwner {
        let mut owner = PipelineOwner::new(TextContextHandle::standalone());
        for raw in 1..=1_000 {
            owner
                .scheduler
                .add_node_needing_layout(RenderId::new(raw), 0);
        }
        owner
    }

    /// What the 1 000 queued marks need once the burst's room is gone.
    fn needed() -> usize {
        1_000 * std::mem::size_of::<crate::pipeline::dirty::DirtyNode>()
            + (RenderId::new(1_000).index() as usize + 1) * std::mem::size_of::<u32>()
    }

    #[test]
    fn the_owner_reports_and_gives_back_its_queues_room_at_every_level() {
        for level in [MemoryPressureLevel::Moderate, MemoryPressureLevel::Critical] {
            let mut owner = grown_owner();
            let grown = owner.dirty_queue_room_bytes();
            assert_eq!(grown, owner.scheduler.room_bytes());
            assert!(grown > needed());
            owner.reclaim(level);
            assert_eq!(owner.dirty_queue_room_bytes(), needed(), "{level:?}");
            assert_eq!(
                owner.queued_for_layout().len(),
                1_000,
                "the queued work stays"
            );
        }
    }

    #[test]
    fn a_cell_reclaims_unless_its_owner_is_checked_out() {
        let cell = PipelineCell::new(grown_owner());
        let grown = cell.with(PipelineOwner::dirty_queue_room_bytes);
        let reclaimed = cell.with(|_| cell.reclaim(MemoryPressureLevel::Critical));
        assert!(
            !reclaimed,
            "a checked-out owner is left for the next notice"
        );
        assert_eq!(cell.with(PipelineOwner::dirty_queue_room_bytes), grown);
        assert!(grown > needed());
        assert!(cell.reclaim(MemoryPressureLevel::Critical));
        assert_eq!(cell.with(PipelineOwner::dirty_queue_room_bytes), needed());
    }
}
