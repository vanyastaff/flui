//! A pending transfer request is made only with its completer.

fn main() {
    let (_slot, handle) = flui_foundation::claim_slot(std::sync::Arc::new(|| {}));
    let _ = flui_platform::transfer::data::TransferRequest::pending(handle);
}
