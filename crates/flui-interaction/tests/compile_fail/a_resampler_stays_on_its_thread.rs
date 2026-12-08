use flui_interaction::pointer::PointerEventResampler;

fn assert_send<T: Send>() {}

fn main() {
    assert_send::<PointerEventResampler>();
}
