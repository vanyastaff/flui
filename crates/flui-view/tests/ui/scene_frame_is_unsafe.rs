//! Calling DevReloadHook::scene_frame needs an unsafe block.

fn main() {
    use flui_view::dev_reload::DevReloadHook;
    fn render_frame(hook: &mut dyn DevReloadHook) {
        // SAFETY: this callback retains no plugin-backed data.
        hook.scene_frame(100.0, 100.0, &mut |_scene, _reset_fonts| true);
    }
}
