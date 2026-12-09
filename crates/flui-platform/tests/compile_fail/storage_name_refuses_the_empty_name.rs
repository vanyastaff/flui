//! The empty storage name is refused at compile time.

fn main() {
    use flui_platform::StorageName;

    const EMPTY: StorageName = StorageName::from_static("");
}
