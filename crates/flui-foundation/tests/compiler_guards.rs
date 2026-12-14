//! The guards the foundation's types hold at compile time, each pinned by the
//! exact diagnostic in `tests/ui/`: a `compile_fail` doctest passes on any
//! error, a typo or a moved path included, since stable rustdoc does not check
//! its error code.

mod trybuild_ui {
    #[test]
    fn ui_tests() {
        trybuild::TestCases::new().compile_fail("tests/ui/*.rs");
    }
}
