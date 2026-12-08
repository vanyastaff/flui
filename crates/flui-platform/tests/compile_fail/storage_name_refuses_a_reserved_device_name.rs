//! A name Windows reserves for a device is refused at compile time.

fn main() {
    use flui_platform::StorageName;

    const CONSOLE: StorageName = StorageName::from_static("con");
}
