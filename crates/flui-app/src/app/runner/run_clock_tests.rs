//! The runner reads time from its run's clock: a read of the system clock under
//! `src/app/runner/` outside test code carries a `// wall clock:` comment on its line or the
//! line above, naming the wait it bounds.

use std::path::{Path, PathBuf};

/// The mark a wall-clock read carries.
const WALL_CLOCK_MARK: &str = "// wall clock:";

/// The forms that read the system clock or hand it to something that reads it.
const SYSTEM_CLOCK_READS: [&str; 4] = [
    "Instant::now",
    "SystemTime::now",
    "SystemClock",
    "ClockSource::Platform",
];

/// A source line: its code, with string and char literals and comments left out, and where its
/// wall-clock mark applies.
struct Line {
    code: String,
    /// A mark at the end of the line, after its code.
    marks_itself: bool,
    /// A mark alone on the line, for the line below.
    marks_below: bool,
}

/// The lines of `source`, a string literal running on across lines.
fn lines(source: &str) -> Vec<Line> {
    let mut in_string = false;
    source
        .lines()
        .map(|line| {
            let chars: Vec<char> = line.chars().collect();
            let mut code = String::new();
            let mut index = 0;
            while index < chars.len() {
                let char = chars[index];
                if in_string {
                    match char {
                        '\\' => index += 1,
                        '"' => in_string = false,
                        _ => {}
                    }
                    index += 1;
                    continue;
                }
                match char {
                    '"' => in_string = true,
                    '/' if chars.get(index + 1) == Some(&'/') => break,
                    // A char literal: 'x' or '\x'; a lifetime has no closing quote.
                    '\'' if chars.get(index + 2) == Some(&'\'') => index += 2,
                    '\'' if chars.get(index + 1) == Some(&'\\') => {
                        while index + 1 < chars.len() && chars[index + 1] != '\'' {
                            index += 1;
                        }
                        index += 1;
                    }
                    _ => code.push(char),
                }
                index += 1;
            }
            let alone = line.trim_start().starts_with(WALL_CLOCK_MARK);
            Line {
                code,
                marks_itself: !alone && line.contains(&format!(" {WALL_CLOCK_MARK}")),
                marks_below: alone,
            }
        })
        .collect()
}

/// Whether the attribute `text` compiles its item into tests only: `#[cfg(test)]`, or an `all`
/// that names `test` among its predicates (`#[cfg(all(not(windows), test))]`).
fn is_test_only(text: &str) -> bool {
    let text: String = text.chars().filter(|char| !char.is_whitespace()).collect();
    let Some(predicates) = text
        .strip_prefix("#[cfg(all(")
        .and_then(|rest| rest.strip_suffix("))]"))
    else {
        return text == "#[cfg(test)]";
    };
    let mut depth = 0_i64;
    predicates
        .split(|char| {
            match char {
                '(' => depth += 1,
                ')' => depth -= 1,
                _ => {}
            }
            char == ',' && depth == 0
        })
        .any(|predicate| predicate == "test")
}

/// Opening braces minus closing ones in `code`.
fn brace_balance(code: &str) -> i64 {
    code.chars().fold(0_i64, |balance, char| match char {
        '{' => balance + 1,
        '}' => balance - 1,
        _ => balance,
    })
}

/// Where the scan is.
enum State {
    Production,
    /// Inside an attribute that may continue on the next lines.
    Attribute(String),
    /// After a test-only attribute, before its item's first line.
    TestItemAhead,
    /// Inside a test-only item's signature, before it opens a brace or ends with `;`.
    TestItemOpening,
    /// Inside a test-only item, at this brace depth.
    TestItem(i64),
}

/// The 1-based lines of `source` that read the system clock outside test code and carry no
/// wall-clock mark, at the end of their line or alone on the line above. An item under a
/// test-only `cfg` is test code; comments and string literals are not code.
fn unmarked_reads(source: &str) -> Vec<usize> {
    let lines = lines(source);
    let mut unmarked = Vec::new();
    let mut state = State::Production;
    for (index, line) in lines.iter().enumerate() {
        let (next, production) = step(state, line.code.trim());
        state = next;
        let reads = SYSTEM_CLOCK_READS
            .iter()
            .any(|read| production.contains(read));
        let above = index.checked_sub(1).map(|above| &lines[above]);
        if reads && !line.marks_itself && !above.is_some_and(|above| above.marks_below) {
            unmarked.push(index + 1);
        }
    }
    unmarked
}

/// The state after the line of code `code` read in `state`, and the part of it that is
/// production code.
fn step(state: State, code: &str) -> (State, &str) {
    match state {
        State::TestItem(depth) => {
            let depth = depth + brace_balance(code);
            let next = if depth > 0 {
                State::TestItem(depth)
            } else {
                State::Production
            };
            (next, "")
        }
        State::TestItemAhead => (item_ahead(code), ""),
        State::TestItemOpening => (item_opening(code), ""),
        State::Attribute(text) => attribute(text, code),
        State::Production if code.starts_with("#[") => attribute(String::new(), code),
        State::Production => (State::Production, code),
    }
}

/// An attribute read so far as `text`, continued by `code`: the state after it, and the code
/// after its closing bracket when the item starts on the same line.
fn attribute(mut text: String, code: &str) -> (State, &str) {
    let mut depth = text.matches('[').count() as i64 - text.matches(']').count() as i64;
    for (at, char) in code.char_indices() {
        text.push(char);
        match char {
            '[' => depth += 1,
            ']' => depth -= 1,
            _ => {}
        }
        if depth == 0 && char == ']' {
            let rest = code[at + 1..].trim();
            return if !is_test_only(&text) {
                step(State::Production, rest)
            } else if rest.is_empty() {
                (State::TestItemAhead, "")
            } else {
                (item_ahead(rest), "")
            };
        }
    }
    (State::Attribute(text), "")
}

/// The state after `code`, the first line of a test-only item or of what the attribute is on.
fn item_ahead(code: &str) -> State {
    if code.is_empty() || code.starts_with("#[") {
        State::TestItemAhead
    } else if brace_balance(code) < 0 || code.ends_with(',') {
        // A field, variant or arm the attribute was on, or the end of its parent.
        State::Production
    } else {
        item_opening(code)
    }
}

/// The state after `code`, a line of a test-only item's signature.
fn item_opening(code: &str) -> State {
    let depth = brace_balance(code);
    if depth > 0 {
        State::TestItem(depth)
    } else if code.contains('{') || code.ends_with(';') {
        State::Production
    } else {
        State::TestItemOpening
    }
}

/// Whether `path` is a file of tests: `tests.rs`, `*_tests.rs`.
fn is_test_file(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name == "tests.rs" || name.ends_with("_tests.rs"))
}

/// Every `.rs` file under `dir`, test files left out.
fn runner_sources(dir: &Path, found: &mut Vec<PathBuf>) {
    let entries = std::fs::read_dir(dir).expect("the runner's sources are readable");
    for entry in entries {
        let path = entry.expect("a directory entry").path();
        if path.is_dir() {
            runner_sources(&path, found);
        } else if path.extension().is_some_and(|extension| extension == "rs")
            && !is_test_file(&path)
        {
            found.push(path);
        }
    }
}

#[test]
fn the_runner_reads_the_run_clock() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/app/runner");
    let mut sources = Vec::new();
    runner_sources(&root, &mut sources);
    assert!(
        sources.iter().any(|path| path.ends_with("host.rs")),
        "the scan reached the runner's sources under {}",
        root.display()
    );
    let unmarked: Vec<String> = sources
        .iter()
        .flat_map(|path| {
            let source = std::fs::read_to_string(path).expect("a runner source reads");
            unmarked_reads(&source)
                .into_iter()
                .map(move |line| format!("{}:{line}", path.display()))
        })
        .collect();
    assert!(
        unmarked.is_empty(),
        "the runner reads the system clock where its run's clock belongs \
         (`run_now()` or `run_clock()`; a bound on a wait marks the line above \
         `{WALL_CLOCK_MARK} <the wait>`): {unmarked:#?}"
    );
}

#[test]
fn the_scan_refuses_an_unmarked_read_and_takes_marked_and_test_ones() {
    let source = r#"fn frame() {
    let now = std::time::Instant::now();
    // wall clock: bounds the join.
    let bound = Instant::now() + JOIN;
    let other = Instant::now(); // wall clock: the same join.
    let next = Instant::now();
    // Instant::now() named in a comment is no read.
    let url = "http://host"; let at = Instant::now();
    let read = deadline.unwrap_or_else(Instant::now);
    let clock = Rc::new(flui_foundation::SystemClock);
    let source = ClockSource::Platform;
    let text = "Instant::now()";
}

#[cfg(test)]
mod frame_tests {
    const OPEN: &str = "{";
    const CLOSE: char = '}';
    fn at() {
        let _ = Instant::now();
    }
}

#[cfg(all(
    not(target_os = "android"),
    test
))]
pub(crate) mod pacing_tests
{
    fn at() {
        let _ = SystemTime::now();
    }
}

#[cfg(test)]
fn helper() -> Instant {
    Instant::now()
}

#[cfg(test)] mod declared_tests;

#[cfg(any(test, feature = "testing"))]
fn kit() -> Instant {
    Instant::now()
}

struct Sizing {
    #[cfg(test)]
    sampler: Option<Sampler>,
}

impl Sizing {
    fn at(&self) -> Instant {
        match self {
            #[cfg(test)]
            Self::Probe => Instant::now(),
            _ => Instant::now(),
        }
    }
}

#[inline] fn inline_at() -> Instant { Instant::now() }

fn after() {
    let _ = Instant::now();
}
"#;
    assert_eq!(unmarked_reads(source), [2, 6, 8, 9, 10, 11, 44, 57, 62, 65]);
}
