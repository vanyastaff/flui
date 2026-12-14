//! An upper-case storage name is refused at compile time.

fn main() {
    use flui_platform::StorageName;

    const NOTES: StorageName = StorageName::from_static("Notes");
}
