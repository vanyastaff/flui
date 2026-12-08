//! A storage name longer than 64 bytes is refused at compile time.

fn main() {
    use flui_platform::StorageName;

    const LONG: StorageName = StorageName::from_static(
        "a1234567890123456789012345678901234567890123456789012345678901234",
    );
}
