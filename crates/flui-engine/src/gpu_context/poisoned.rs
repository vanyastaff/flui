//! A slot's frame drawn again at once without the display list or effect layer whose recording
//! panicked in it (ADR-0540 §3), and who hears of that panic and of one of a tessellation (§4, §5).

use flui_foundation::panic::{CaughtPanic, FirstPanic};
use flui_layer::SceneVersion;

use super::{GpuContext, draw::SlotDraw};
use crate::executor::SlotId;
use crate::painter::FramePainter;
use crate::painter::poisoned::{EntryKind, PoisonOutcome};

impl GpuContext {
    /// Swaps the entries `slot` leaves out with what `painter` holds of them: in for a draw of
    /// one of the slot's frames, and out after it on every exit.
    pub(super) fn swap_poisoned(&mut self, slot: SlotId, painter: &mut FramePainter) {
        if let Some(record) = self.slots.get_mut(slot) {
            painter.swap_poisoned(&mut record.poisoned);
        }
    }

    /// Holds the entry a draw of `scene` into `slot` unwound in, and takes the draw's panic out
    /// of `caught`: the slot's next draw leaves the entry out. Answers whether there is one, so
    /// that the frame is drawn again; a panic without an entry stays the frame's.
    ///
    /// The panic of an entry the slot did not hold is kept for the executor, and told of once;
    /// one held that was tried again and panicked was told of then.
    pub(super) fn leave_out_poisoned(
        &mut self,
        slot: SlotId,
        scene: &SceneVersion,
        caught: &mut FirstPanic,
    ) -> bool {
        let Some(record) = self.slots.get_mut(slot) else {
            return false;
        };
        let Some(poison_outcome) = record.poisoned.poison(scene) else {
            return false;
        };
        let unwound = std::mem::replace(caught, FirstPanic::new())
            .into_caught()
            .expect("BUG: a draw that unwound left its panic");
        let text = unwound.text().map(str::to_owned);
        let panic_location = unwound.location().cloned();
        let unheld = match poison_outcome {
            PoisonOutcome::New(_) => record.left_out_panic.hold(unwound),
            PoisonOutcome::Again(_) => Some(unwound),
        };
        drop(unheld);
        // Last: a subscriber is user code, and its panic is the frame's.
        match poison_outcome {
            PoisonOutcome::New(place) => tracing::error!(
                event = "entry_poisoned",
                %slot,
                render_object = ?place.owner,
                node = ?place.node,
                ordinal = place.ordinal,
                entry = entry_name(place.kind),
                panic = text.as_deref(),
                panic_location = ?panic_location,
                "recording a display list or an effect layer panicked; the slot's frames leave it out"
            ),
            PoisonOutcome::Again(place) => tracing::debug!(
                event = "entry_still_poisoned",
                %slot,
                render_object = ?place.owner,
                panic = text.as_deref(),
                panic_location = ?panic_location,
                "a display list or an effect layer that was left out panicked again"
            ),
        }
        true
    }

    /// Takes the panic of a tessellation that `painter`'s draw did without (§4). A frame's is
    /// kept for the executor; a capture's or a lent scene's caller gets it, from `caught`.
    pub(super) fn hold_cut_panic(
        &mut self,
        slot: SlotId,
        draw: SlotDraw,
        painter: &mut FramePainter,
        caught: &mut FirstPanic,
    ) {
        let Some(cut) = painter.take_cut_panic().into_caught() else {
            return;
        };
        let text = cut.text().map(str::to_owned);
        let panic_location = cut.location().cloned();
        match (draw, self.slots.get_mut(slot)) {
            (SlotDraw::Frame { .. }, Some(record)) => {
                let later = record.left_out_panic.hold(cut);
                drop(later);
            }
            // The caller's: it keeps where the cut was raised (ADR-0537).
            _ => caught.absorb(FirstPanic::from(cut)),
        }
        let _told = caught.contain(|| {
            tracing::error!(
                event = "tessellation_panicked",
                %slot,
                panic = text.as_deref(),
                panic_location = ?panic_location,
                "cutting a fill into triangles panicked; it is drawn from its tiles"
            );
        });
    }

    /// The first panic `slot`'s frames were drawn without since the last one was taken.
    pub(super) fn take_slot_left_out_panic(&mut self, slot: SlotId) -> Option<CaughtPanic> {
        self.slots.get_mut(slot)?.left_out_panic.take()
    }
}

const fn entry_name(kind: EntryKind) -> &'static str {
    match kind {
        EntryKind::List => "display list",
        EntryKind::Effect => "effect layer",
    }
}
