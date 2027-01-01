//! An object that does not outlive its seam record is refused.

fn main() {
    use flui_foundation::inspect::{Fields, Inspect};
    use flui_foundation::testing::seam::{NodeDetails, Record};

    struct Gap;
    impl Inspect for Gap {
        fn kind(&self) -> &'static str {
            "Gap"
        }
        fn inspect(&self, _: &mut Fields<'_>) {}
    }

    let mut record = Record::new();
    {
        let gap = Gap;
        record.node(0, &gap, NodeDetails::kind());
    }
    record.finish();
}
