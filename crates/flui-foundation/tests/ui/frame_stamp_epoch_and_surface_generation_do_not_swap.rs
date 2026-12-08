//! The epoch and the surface generation do not swap.

fn main() {
    use flui_foundation::{
        FrameEpoch, FrameStamp, PresentationAddress, PresentationId, UiRuntimeId,
        SurfaceGeneration,
    };

    let address = PresentationAddress {
        ui_runtime_id: UiRuntimeId::new(1),
        presentation_id: PresentationId::new(1),
    };
    let stamp = FrameStamp::new(address, SurfaceGeneration::ZERO, FrameEpoch::ZERO);

    assert_eq!(stamp.epoch, FrameEpoch::ZERO);
}
