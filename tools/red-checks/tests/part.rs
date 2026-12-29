//! Runners that share the breaks run each of them once.

use red_checks::Part;

#[test]
fn the_parts_hold_each_break_once() {
    for (count, of) in [(0, 3), (2, 3), (7, 3), (240, 7), (5, 1)] {
        let mut held = Vec::new();
        for number in 1..=of {
            let part: Part = format!("{number}/{of}").parse().expect("a part");
            held.extend(part.of(count));
        }
        assert_eq!(held, (0..count).collect::<Vec<_>>(), "{count} in {of}");
    }
}

#[test]
fn a_part_that_is_none_is_refused() {
    for said in ["0/3", "4/3", "1/0", "2", "a/b", "1/101"] {
        let refused = said.parse::<Part>().expect_err(said);
        assert!(refused.contains(said), "{refused}");
    }
}
