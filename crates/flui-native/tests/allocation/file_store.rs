//! A stored value is compared and copied a piece at a time: neither holds it
//! whole, however long it is. Native only: on wasm32 the store is the page's
//! IndexedDB.
#![cfg(not(target_arch = "wasm32"))]

use flui_foundation::testing::heap::{CountingAllocator, peak_live_bytes_during};
use flui_native::storage::{DataDirs, FileStore};
use flui_platform::{StorageError, StorageName, StoredVersion, WriteMode};

const NOTES: StorageName = StorageName::from_static("notes");

/// The stored value, far longer than the bound the store is held to.
const VALUE: usize = 8 << 20;

/// What comparing or copying a value may hold at once.
const BOUND: u64 = 128 << 10;

#[test]
fn a_long_value_is_compared_and_copied_without_being_held_whole() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path().join("app");
    let store = FileStore::new(DataDirs {
        roaming: root.clone(),
        local: root.clone(),
    });
    let mut value: Vec<u8> = (0..VALUE).map(|at| (at % 251) as u8).collect();
    let version = store
        .write(&NOTES, &value, WriteMode::Replace)
        .expect("the value is stored");

    assert!(CountingAllocator::is_installed(), "the heap is counted");
    let (held, copied) = peak_live_bytes_during(|| store.copy_aside(&NOTES));
    let copied = copied.expect("the value is copied");
    assert!(held <= BOUND, "a copy held {held} bytes at once");
    assert_eq!(copied.version, version, "the version of the bytes copied");
    assert!(
        std::fs::read(root.join(&copied.kept_as)).expect("the copy reads") == value,
        "the copy is the value"
    );

    // Of the stored length, so only reading it tells it from the base.
    value[VALUE - 1] ^= 1;
    let stale = StoredVersion::of_bytes(&value);
    let (held, refused) =
        peak_live_bytes_during(|| store.write(&NOTES, b"new", WriteMode::IfUnchanged(stale)));
    assert_eq!(refused, Err(StorageError::Conflict));
    assert!(held <= BOUND, "a comparison held {held} bytes at once");

    let (held, written) =
        peak_live_bytes_during(|| store.write(&NOTES, b"new", WriteMode::IfUnchanged(version)));
    written.expect("the base is the stored value");
    assert!(held <= BOUND, "a based write held {held} bytes at once");
}
