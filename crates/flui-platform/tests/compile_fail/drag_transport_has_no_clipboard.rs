//! The clipboard is not on the drag transport (ADR-0312 §6).

fn main() {
    fn poll(transport: &dyn flui_platform::transfer::data::DragTransport) {
        let _ = transport.clipboard_offer();
    }
}
