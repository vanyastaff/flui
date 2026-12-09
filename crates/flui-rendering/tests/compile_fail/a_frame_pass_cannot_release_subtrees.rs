//! A frame pass cannot release detached render subtrees.

fn main() {
    use flui_rendering::pipeline::{DetachedRenderSubtrees, FramePass, PaintPhase};
    fn cannot_release_during_paint(
        paint: &mut FramePass<'_, PaintPhase>,
        token: DetachedRenderSubtrees,
    ) {
        paint.release_detached_render_subtrees_for_finalization(token);
    }
}
