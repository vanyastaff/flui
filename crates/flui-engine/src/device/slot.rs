//! Generational slot identity shared by device resources, the painter, and the
//! raster executor (ADR-0305 §3).

use flui_foundation::{GenDomain, GenId, Marker, PlainKey};

/// The slot domain of [`SlotId`].
#[derive(Debug)]
#[expect(
    clippy::exhaustive_enums,
    reason = "an uninhabited slot domain marker has no variants"
)]
pub enum SlotDomain {}

impl Marker for SlotDomain {}
impl GenDomain for SlotDomain {
    type Key = PlainKey;
}

/// A presentation's slot in the raster executor: a generational key, so an id
/// kept after its slot detached never names the slot's next occupant.
pub type SlotId = GenId<SlotDomain>;
