//! A frame pass cannot attach detached render subtrees.

fn main() {
    use flui_rendering::pipeline::{DetachedRenderSubtrees, FramePass, Layout};
    fn cannot_attach_during_layout(
        layout: &mut FramePass<'_, Layout>,
        token: DetachedRenderSubtrees,
    ) {
        layout.attach_render_subtrees(token);
    }
}
