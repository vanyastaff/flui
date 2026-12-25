//! A value's version is the same read whole and read in pieces.

use flui_platform::{StoredVersion, StoredVersionBuilder};

#[test]
fn a_value_read_in_pieces_has_the_version_of_its_bytes() {
    let value: Vec<u8> = (0..100).collect();
    let whole = StoredVersion::of_bytes(&value);
    // Lengths around the eight bytes a hash takes at a time.
    for piece in [1, 3, 7, 8, 9, 16, 64, 99, 100, 1000] {
        let mut version = StoredVersionBuilder::default();
        for bytes in value.chunks(piece) {
            version.push(bytes);
            version.push(b"");
        }
        assert_eq!(version.finish(), whole, "pieces of {piece}");
    }

    assert_eq!(
        StoredVersionBuilder::default().finish(),
        StoredVersion::of_bytes(b""),
        "an empty value is a value"
    );
    assert_ne!(
        StoredVersionBuilder::default().finish(),
        StoredVersion::ABSENT
    );
    let mut changed = value;
    changed[99] ^= 1;
    assert_ne!(StoredVersion::of_bytes(&changed), whole);
}
