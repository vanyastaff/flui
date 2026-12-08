//! An edit inside a read lock does not compile.

fn main() {
    use flui_platform::text::store::LockGrant;
    use flui_platform::text::store::utf16::{Utf16Offset, Utf16Range};

    let _ = LockGrant::read(|session| {
        let _ = session.replace(Utf16Range::collapsed(Utf16Offset::ZERO), "x");
    });
}
