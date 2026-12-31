//! `catalog!` and `pack!` through rustc (ADR-0550 Confirmation): each case
//! under `fail/` breaks one rule of §1 to §3 or §7 and is refused with the
//! diagnostic beside it, naming file, key and locale; each under `pass/`
//! compiles. Every case reads the locale files in the directory beside it.
//!
//! Regenerate the `.stderr` files after an intentional diagnostic change with
//! `TRYBUILD=overwrite cargo test -p flui-widgets --test message_catalog_ui`.

#[test]
fn message_catalog_ui() {
    let t = trybuild::TestCases::new();
    t.pass("tests/message_catalog_ui/pass/*.rs");
    t.compile_fail("tests/message_catalog_ui/fail/*.rs");
}
