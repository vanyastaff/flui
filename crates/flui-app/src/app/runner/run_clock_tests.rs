//! The runner reads time from its run's clock: a read of the system clock under
//! `src/app/runner/` outside test code carries a `// wall clock:` comment on its line or the
//! line above, naming the wait it bounds.

use std::path::{Path, PathBuf};

/// The mark a wall-clock read carries.
const WALL_CLOCK_MARK: &str = "// wall clock:";

/// A read of the system clock.
const SYSTEM_CLOCK_READ: &str = "Instant::now(";

/// The 1-based lines of `source` that read the system clock outside test code and carry no
/// wall-clock mark. A top-level `mod …tests {` block is test code; doc and line comments are
/// skipped.
fn unmarked_reads(source: &str) -> Vec<usize> {
    let mut unmarked = Vec::new();
    let mut previous = "";
    // The brace depth inside a test module, `None` outside one.
    let mut test_depth: Option<i64> = None;
    for (index, line) in source.lines().enumerate() {
        let trimmed = line.trim_start();
        if let Some(depth) = test_depth.as_mut() {
            *depth += brace_balance(line);
            if *depth <= 0 {
                test_depth = None;
            }
            previous = trimmed;
            continue;
        }
        if is_test_module_start(trimmed) {
            let depth = brace_balance(line);
            test_depth = (depth > 0).then_some(depth);
            previous = trimmed;
            continue;
        }
        let code = trimmed.split("//").next().unwrap_or_default();
        if code.contains(SYSTEM_CLOCK_READ)
            && !line.contains(WALL_CLOCK_MARK)
            && !previous.starts_with(WALL_CLOCK_MARK)
        {
            unmarked.push(index + 1);
        }
        previous = trimmed;
    }
    unmarked
}

/// Whether `line` opens a module of tests: `mod tests {`, `mod frame_tests {`.
fn is_test_module_start(line: &str) -> bool {
    let Some(rest) = line.strip_prefix("mod ") else {
        return false;
    };
    rest.split_whitespace()
        .next()
        .is_some_and(|name| name.ends_with("tests"))
        && rest.contains('{')
}

/// Opening braces minus closing ones on `line`.
fn brace_balance(line: &str) -> i64 {
    line.chars().fold(0_i64, |balance, char| match char {
        '{' => balance + 1,
        '}' => balance - 1,
        _ => balance,
    })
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
    let source = "\
fn frame() {
    let now = std::time::Instant::now();
    // wall clock: bounds the join.
    let bound = Instant::now() + JOIN;
    let other = Instant::now(); // wall clock: the same join.
    // Instant::now() named in a comment is no read.
    let late = web_time::Instant::now();
}

#[cfg(test)]
mod frame_tests {
    fn at() {
        let _ = Instant::now();
    }
}

fn after() {
    let _ = Instant::now();
}
";
    assert_eq!(unmarked_reads(source), [2, 7, 18]);
}
