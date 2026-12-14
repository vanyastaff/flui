//! Detachment is unavailable during a frame phase.

fn main() {
    use flui_foundation::RenderId;
    use flui_rendering::pipeline::{FramePass, Layout};
    fn cannot_detach_during_layout(layout: &mut FramePass<'_, Layout>) {
        layout.detach_render_subtrees(&[RenderId::new(1)]);
    }
}
