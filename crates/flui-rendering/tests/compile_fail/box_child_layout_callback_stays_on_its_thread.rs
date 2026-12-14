//! A child-layout callback cannot cross a thread.

fn main() {
    use flui_foundation::RenderId;
    use flui_rendering::constraints::BoxConstraints;
    use flui_rendering::protocol::BoxChildLayoutCallback;
    use flui_foundation::geometry::Size;

    fn callback(_id: RenderId, _constraints: BoxConstraints) -> flui_rendering::RenderResult<Size> {
        Ok(Size::ZERO)
    }

    let cb: BoxChildLayoutCallback<'_> = &callback;
    std::thread::spawn(move || { let _ = cb(RenderId::new(1), BoxConstraints::tight(Size::ZERO)); });
}
