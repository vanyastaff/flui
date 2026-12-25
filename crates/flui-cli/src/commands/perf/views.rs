//! `flui perf views`: which views of a running app built over a [`span`](super::span), how often,
//! for how long, and what asked for it.
//!
//! A view that builds with its parent though nothing it shows changed is named with the field
//! that keeps it from being compared, so the table says what to change.

use std::fmt::Write as _;
use std::io::Write as _;

use flui_protocol::perf::ViewCost;
use serde_json::json;

use super::span::{SpanTarget, measure};
use crate::error::CliResult;
use crate::ui;

/// What `flui perf views` was asked for.
#[derive(Debug)]
pub(crate) struct ViewsArgs {
    /// The window measured.
    pub(crate) target: SpanTarget,
    /// The most views named; the app names 64 at most.
    pub(crate) top: u32,
}

/// Measures from now until standard input gives a line or ends, and prints the views that built.
///
/// # Errors
///
/// The window handle does not parse or is of another run of the app; the app cannot be reached or
/// refuses the span; the table cannot be written.
pub(crate) fn execute_views(args: ViewsArgs) -> CliResult<()> {
    let report = measure(&args.target, "what each view builds", args.top)?;
    ui::emit(
        "perf.views",
        &json!({ "frames": report.frames, "views": report.views }),
    );
    if ui::is_json() {
        return Ok(());
    }
    if report.views.is_empty() {
        return Ok(ui::success(format!(
            "No view built; the window presented {} frames",
            report.frames
        ))?);
    }
    std::io::stdout().write_all(table(&report.views).as_bytes())?;
    if let Some(advice) = advice(&report.views) {
        ui::remark(advice)?;
    }
    Ok(())
}

/// How the views of `views` that build with their parent for want of a comparison get one.
fn advice(views: &[ViewCost]) -> Option<String> {
    let mut ways = Vec::new();
    for (reason, way) in [
        (
            "hand_written",
            "a `hand_written` view overrides `should_skip_rebuild` and `uncompared`",
        ),
        ("enum", "an `enum` derives `PartialEq`"),
    ] {
        if views
            .iter()
            .any(|view| view.uncompared.as_deref() == Some(reason))
        {
            ways.push(way);
        }
    }
    let names_a_field = |view: &ViewCost| {
        view.uncompared
            .as_deref()
            .is_some_and(|reason| !["hand_written", "enum", "always_rebuild"].contains(&reason))
    };
    if views.iter().any(names_a_field) {
        ways.insert(
            0,
            "where a field is named, its type derives `ViewValue` or the view `PartialEq`",
        );
    }
    (!ways.is_empty()).then(|| {
        format!(
            "A view that is not compared builds whenever its parent does. To compare it: {}.",
            ways.join("; ")
        )
    })
}

/// The heads of the table's columns; the last is as long as its text, the others are padded.
const HEADS: [&str; 7] = [
    "View",
    "Builds",
    "Skips",
    "Own ms",
    "Why",
    "Not compared",
    "Created at",
];

/// `views` as columns of plain text, one line each, numbers to the right.
fn table(views: &[ViewCost]) -> String {
    let rows = views.iter().map(cells).collect::<Vec<[String; 7]>>();
    let mut widths = HEADS.map(|head| head.chars().count());
    for row in &rows {
        for (width, cell) in widths.iter_mut().zip(row) {
            *width = (*width).max(cell.chars().count());
        }
    }
    let mut table = String::new();
    for row in std::iter::once(HEADS.map(str::to_owned)).chain(rows) {
        let mut line = String::new();
        for (column, (cell, width)) in row.iter().zip(widths).enumerate() {
            let _ = match column {
                1..=3 => write!(line, "{cell:>width$}  "),
                _ => write!(line, "{cell:<width$}  "),
            };
        }
        table.push_str(line.trim_end());
        table.push('\n');
    }
    table
}

fn cells(view: &ViewCost) -> [String; 7] {
    let why = view
        .causes
        .iter()
        .map(|cause| format!("{} {}", cause.cause.name(), cause.builds))
        .collect::<Vec<String>>();
    [
        view.view.clone(),
        view.builds.to_string(),
        view.skips.to_string(),
        format!("{:.2}", view.ms),
        why.join(", "),
        view.uncompared.clone().unwrap_or_default(),
        view.created_at.clone().unwrap_or_default(),
    ]
}

#[cfg(test)]
mod tests {
    use flui_protocol::perf::{BuildCause, CauseCount};

    use super::*;

    #[test]
    fn the_table_lines_its_columns_up_and_leaves_out_what_a_view_does_not_say() {
        let mut row = ViewCost::new("TodoRow", "todo::TodoRow");
        row.builds = 40;
        row.ms = 12.345;
        row.causes = vec![
            CauseCount::new(BuildCause::InitialMount, 20),
            CauseCount::new(BuildCause::ParentUpdate, 20),
        ];
        row.uncompared = Some("on_open".to_owned());
        row.created_at = Some("src/list.rs:41:9".to_owned());
        let mut page = ViewCost::new("Page", "todo::Page");
        page.builds = 1;
        page.skips = 3;
        page.ms = 0.5;
        page.causes = vec![CauseCount::new(BuildCause::SignalChange, 1)];
        assert_eq!(
            table(&[row, page]),
            "View     Builds  Skips  Own ms  Why                                 Not compared  Created at\n\
             TodoRow      40      0   12.35  initial_mount 20, parent_update 20  on_open       src/list.rs:41:9\n\
             Page          1      3    0.50  signal_change 1\n"
        );
    }

    #[test]
    fn the_advice_is_for_the_reasons_the_views_have() {
        let views = |reasons: &[&str]| -> Vec<ViewCost> {
            let mut views = vec![ViewCost::new("Compared", "app::Compared")];
            views.extend(reasons.iter().map(|reason| {
                let mut view = ViewCost::new("View", "app::View");
                view.uncompared = Some((*reason).to_owned());
                view
            }));
            views
        };
        assert_eq!(advice(&views(&[])), None);
        assert_eq!(advice(&views(&["always_rebuild"])), None, "it declined");
        for (reasons, says, leaves_out) in [
            (&["on_open"][..], &["`ViewValue`"][..], "hand_written"),
            (&["hand_written"], &["`should_skip_rebuild`"], "ViewValue"),
            (&["enum"], &["an `enum` derives `PartialEq`"], "ViewValue"),
            (
                &["hand_written", "on_open"],
                &["`ViewValue`", "`should_skip_rebuild`"],
                "`enum`",
            ),
        ] {
            let advice = advice(&views(reasons)).expect("there is a way");
            for says in says {
                assert!(advice.contains(says), "{reasons:?}: {advice}");
            }
            assert!(!advice.contains(leaves_out), "{reasons:?}: {advice}");
        }
    }
}
