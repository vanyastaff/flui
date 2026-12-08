//! The ownership table (ADR-0208 §1) holds for touch and mouse contacts.

#[test]
fn ownership_table_holds_for_touch_and_mouse() {
    let contacts = flui_testing::ownership::assert_ownership_table();
    assert!(
        contacts > 2 && contacts.is_multiple_of(2),
        "every row runs for a touch and a mouse contact, {contacts} ran"
    );
}
