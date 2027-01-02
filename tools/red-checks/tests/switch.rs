//! Which breaks one build holds, each behind its switch, and what the text then says.

use red_checks::SwitchedFile;

const CODE: &str = "\
const LIMIT: u32 = 4;

/// One line of words, with \"a string\".
pub fn double(of: u32) -> u32 {
    // Twice.
    let twice = of * 2;
    twice.min(LIMIT)
}

pub const fn half(of: u32) -> u32 {
    of / 2
}

struct Row(Vec<u32>);

impl Row {
    fn cells(&self) -> impl Iterator<Item = &u32> {
        self.0.iter()
    }

    fn len(&self) -> usize {
        fn count(cells: &[u32]) -> usize {
            cells.len()
        }
        count(&self.0)
    }
}
";

/// `CODE` with `old` in place of `new`, as the break of that number leaves it.
fn broken(number: usize, old: &str, new: &str) -> (usize, String) {
    assert_eq!(CODE.matches(old).count(), 1, "{old}");
    (number, CODE.replace(old, new))
}

#[test]
fn a_break_inside_functions_is_held_and_any_other_is_not() {
    let given = [
        broken(3, "of * 2", "of"),
        broken(4, "= 4;", "= 5;"),
        broken(5, "of / 2", "of"),
        broken(6, "self.0.iter()", "self.0[1..].iter()"),
        broken(7, "cells.len()", "0"),
        broken(8, "twice.min(LIMIT)", "twice"),
        broken(
            9,
            "(of: u32) -> u32 {\n    //",
            "(of: u16) -> u32 {\n    //",
        ),
        broken(
            10,
            "    twice.min(LIMIT)\n}",
            "    twice.min(LIMIT)\n}\nfn more() {}",
        ),
    ];
    let switched_file = SwitchedFile::of(CODE, &given);
    assert_eq!(switched_file.held, [3, 7, 8]);
    syn::parse_file(&switched_file.text).expect("it is Rust");

    let own: Vec<&str> = CODE.lines().collect();
    let now: Vec<&str> = switched_file.text.lines().collect();
    assert_eq!(now.len(), own.len(), "a line keeps its number");
    let moved = own.iter().zip(&now).filter(|(own, now)| own != now).count();
    assert_eq!(moved, 4, "the first and the last line of each function");
}

#[test]
fn a_text_without_a_held_break_stays_as_it_is() {
    for (code, given) in [
        (CODE, vec![]),
        (CODE, vec![broken(1, "= 4;", "= 5;")]),
        ("fn main() -> vec4f {", vec![(1, "fn main() {".to_owned())]),
    ] {
        let switched_file = SwitchedFile::of(code, &given);
        assert_eq!(switched_file.text, code);
        assert_eq!(switched_file.held, [0_usize; 0]);
    }
}

#[test]
fn an_error_is_the_breaks_whose_body_holds_it() {
    let given = [
        broken(3, "of * 2", "of.first"),
        broken(7, "cells.len()", "0"),
        broken(8, "twice.min(LIMIT)", "twice.last"),
    ];
    let switched_file = SwitchedFile::of(CODE, &given);
    let at = |code: &str| {
        let start = switched_file.text.find(code).expect(code);
        switched_file.at_fault(&(start..start + code.len()))
    };
    // As tokens print.
    assert_eq!(at("first"), [3]);
    assert_eq!(at("last"), [8]);
    assert_eq!(at("// Twice."), [3, 8], "either may have moved it there");
    assert_eq!(at("struct Row"), [3, 7, 8]);
}
