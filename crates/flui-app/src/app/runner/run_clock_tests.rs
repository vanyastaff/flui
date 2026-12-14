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

/// A source line split into its code, string and char literals and comments left out, and
/// whether it carries the wall-clock mark.
struct Line {
    code: String,
    marked: bool,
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
            Line {
                code,
                marked: line.trim_start().starts_with(WALL_CLOCK_MARK)
                    || line.contains(&format!(" {WALL_CLOCK_MARK}")),
            }
        })
        .collect()
}

/// Whether the attribute `text` compiles its item into tests only: `#[cfg(test)]`,
/// `#[cfg(all(test, …))]`.
fn is_test_only(text: &str) -> bool {
    let text: String = text.chars().filter(|char| !char.is_whitespace()).collect();
    text.starts_with("#[cfg(test)]") || text.starts_with("#[cfg(all(test,")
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
    /// After a test-only attribute, before its item opens a brace or ends with `;`.
    TestItemAhead,
    /// Inside a test-only item, at this brace depth.
    TestItem(i64),
}

/// The 1-based lines of `source` that read the system clock outside test code and carry no
/// wall-clock mark on their line or the line above. An item under a test-only `cfg` is test
/// code; comments and string literals are not code.
fn unmarked_reads(source: &str) -> Vec<usize> {
    let lines = lines(source);
    let mut unmarked = Vec::new();
    let mut state = State::Production;
    for (index, line) in lines.iter().enumerate() {
        let code = line.code.trim();
        state = match state {
            State::TestItem(depth) => {
                let depth = depth + brace_balance(code);
                if depth > 0 {
                    State::TestItem(depth)
                } else {
                    State::Production
                }
            }
            State::TestItemAhead if code.starts_with("#[") || code.is_empty() => {
                State::TestItemAhead
            }
            State::TestItemAhead => {
                let depth = brace_balance(code);
                if depth > 0 {
                    State::TestItem(depth)
                } else if code.contains('{') || code.ends_with(';') {
                    State::Production
                } else {
                    State::TestItemAhead
                }
            }
            State::Attribute(text) => attribute_state(text + code),
            State::Production if code.starts_with("#[") => attribute_state(code.to_owned()),
            State::Production => {
                let reads = SYSTEM_CLOCK_READS.iter().any(|read| code.contains(read));
                let above = index.checked_sub(1).map(|above| &lines[above]);
                if reads && !line.marked && !above.is_some_and(|above| above.marked) {
                    unmarked.push(index + 1);
                }
                State::Production
            }
        };
    }
    unmarked
}

/// The state after the attribute text read so far.
fn attribute_state(text: String) -> State {
    if text.matches('[').count() > text.matches(']').count() {
        State::Attribute(text)
    } else if is_test_only(&text) {
        State::TestItemAhead
    } else {
        State::Production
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
    // Instant::now() named in a comment is no read.
    let late = web_time::Instant::now();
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
    test,
    not(target_os = "android")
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

#[cfg(test)]
mod declared_tests;

#[cfg(any(test, feature = "testing"))]
fn kit() -> Instant {
    Instant::now()
}

fn after() {
    let _ = Instant::now();
}
"#;
    assert_eq!(unmarked_reads(source), [2, 7, 8, 9, 10, 11, 45, 49]);
}
