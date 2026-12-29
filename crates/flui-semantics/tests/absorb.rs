//! What a node keeps of the configurations folded into it.

use flui_semantics::{NumericRange, SemanticsConfiguration};

fn valued(value: &str) -> SemanticsConfiguration {
    let mut config = SemanticsConfiguration::new();
    config.set_value(value);
    config
}

/// An empty value is no claim: two configurations of which one says `""` are compatible, and the
/// node they form carries the other's value, whichever way they are folded.
#[test]
fn an_empty_value_does_not_stand_in_the_way_of_a_real_one() {
    type Fold = fn(&mut SemanticsConfiguration, &SemanticsConfiguration);
    let folds: [(&str, Fold); 3] = [
        ("absorb", |node, part| node.absorb(part)),
        ("absorb_enclosing", |node, part| node.absorb_enclosing(part)),
        ("forced_merge", |node, part| {
            let mut merge = node.forced_merge(std::iter::once(part));
            merge.absorb(part);
            merge.finish();
        }),
    ];
    for (fold, run) in folds {
        for (node, part, kept) in [("", "50%", "50%"), ("50%", "", "50%"), ("", "", "")] {
            let (mut merged, part) = (valued(node), valued(part));
            assert!(merged.can_absorb(&part, false), "{fold}: {node:?}");
            run(&mut merged, &part);
            assert_eq!(merged.value(), Some(kept), "{fold} into {node:?}");
        }
        let mut merged = valued("");
        run(&mut merged, &SemanticsConfiguration::new());
        assert_eq!(merged.value(), Some(""), "{fold} of a part with no value");
    }
}

/// A range is one control's: a node without one takes it from the part folded into it, and two
/// that each have one do not combine.
#[test]
fn a_numeric_range_is_taken_once_and_two_do_not_combine() {
    let range = |max| NumericRange::try_new(1.0, 0.0, max, 1.0).expect("a finite range");
    let ranged = |max| {
        let mut config = SemanticsConfiguration::new();
        config.set_numeric_range(range(max));
        config
    };
    let mut node = SemanticsConfiguration::new();
    assert!(node.can_absorb(&ranged(5.0), false));
    node.absorb(&ranged(5.0));
    assert_eq!(node.numeric_range(), Some(range(5.0)));
    assert!(!node.can_absorb(&ranged(9.0), false));
    assert!(node.can_absorb(&SemanticsConfiguration::new(), false));
    node.absorb(&ranged(9.0));
    assert_eq!(node.numeric_range(), Some(range(5.0)), "the first stays");
}
