//! `app.process`'s state keeps a bounded tail of the process's standard error.

use flui_protocol::process::{MAX_LINE_BYTES, MAX_STDERR_LINES, ProcessState};

#[test]
fn the_tail_keeps_the_newest_lines_and_counts_the_ones_it_dropped() {
    let mut state = ProcessState::running();
    for line in 0..MAX_STDERR_LINES + 3 {
        state.push_stderr(&line.to_string());
    }
    assert_eq!(state.stderr.len(), MAX_STDERR_LINES);
    assert_eq!(state.dropped, 3);
    assert_eq!(state.stderr.front().map(String::as_str), Some("3"));
    assert_eq!(
        state.stderr.back(),
        Some(&(MAX_STDERR_LINES + 2).to_string())
    );
}

#[test]
fn a_long_line_is_cut_at_a_character_boundary() {
    let mut state = ProcessState::running();
    // One ASCII byte, then two-byte characters: the limit falls inside one.
    let line = format!("a{}", "é".repeat(MAX_LINE_BYTES));
    state.push_stderr(&line);
    let kept = &state.stderr[0];
    assert_eq!(kept.len(), MAX_LINE_BYTES - 1);
    assert!(line.starts_with(kept.as_str()));

    state.push_stderr(&"x".repeat(MAX_LINE_BYTES + 5));
    assert_eq!(
        state.stderr[1].len(),
        MAX_LINE_BYTES,
        "an ASCII line keeps the whole bound"
    );

    state.push_stderr("short");
    assert_eq!(state.stderr[2], "short");
}

#[test]
fn an_ended_process_reports_how_it_ended_and_keeps_its_lines() {
    let mut state = ProcessState::running();
    state.push_stderr("thread 'main' panicked");
    state.end(None, Some(6));
    assert_eq!(
        (state.running, state.code, state.signal),
        (false, None, Some(6))
    );
    assert_eq!(state.stderr, ["thread 'main' panicked"]);
    assert_eq!(
        serde_json::to_value(&state).ok(),
        Some(serde_json::json!({
            "running": false,
            "signal": 6,
            "stderr": ["thread 'main' panicked"],
        }))
    );
}
