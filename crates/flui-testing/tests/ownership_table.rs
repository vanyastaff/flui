//! The ownership table (ADR-0208 §1) holds for touch and mouse contacts.

/// The exact count, twice the private table's rows, is held by
/// `the_table_runs_each_of_its_rows_for_a_touch_and_a_mouse_contact` in
/// `src/ownership.rs`.
#[test]
fn ownership_table_holds_for_touch_and_mouse() {
    let contacts = flui_testing::ownership::assert_ownership_table();
    assert!(
        contacts > 2 && contacts.is_multiple_of(2),
        "every row runs for a touch and a mouse contact, {contacts} ran"
    );
}
