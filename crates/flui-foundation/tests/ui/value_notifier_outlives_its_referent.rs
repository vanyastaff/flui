//! A notifier cannot outlive the value it borrows.

fn main() {
    use flui_foundation::ValueNotifier;
    let _notifier;
    {
        let message = String::from("temporary");
        _notifier = ValueNotifier::new(message.as_str());
    }
}
